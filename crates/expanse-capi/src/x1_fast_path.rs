//! Small-array fast path for the `JudyL*` drop-in.
//!
//! Gated behind the `small-array-fast-path` cargo feature: with the feature
//! off, none of this module compiles and every `JudyL*` symbol is the
//! mainline body in [`crate::compat`], unchanged. With the feature on, the
//! 15 `JudyL*` entry points in `compat.rs` dispatch here instead, and
//! `expanse_validate`/`expanse_stats` read a `JudyL` word through
//! [`validate_word`] and [`stats_word`].
//!
//! # Mechanism
//!
//! **Leaf-root state machine.** Below a size threshold, an array's root is
//! NOT a trie: it is a flat, sorted key/value mini-array held inline in the
//! boxed root object (`X1Map`), searched by binary search. The trie
//! (the mainline `ExpanseMap`) materializes only when a *new* key arrives
//! while the population is at the threshold — the first split. After that
//! every entry point delegates to the mainline `ExpanseMap` methods, so
//! behavior above the threshold is mainline behavior by construction.
//!
//! **Memory.** A mainline small array holds its 712-byte boxed handle plus
//! one 4 KiB slab page per node size class its leaves have touched in its
//! own `NodeAlloc`: 4,808 to 21,704 bytes for 1 to 31 keys, pinned in
//! `tests/test_judyl_small_array_bytes.rs`. Below the threshold a flat root
//! makes no node allocation, so the array holds the one 512-byte boxed
//! root. Arrays above the threshold keep the per-array `NodeAlloc` and add
//! this wrapper's 512 bytes; sharing slab pages across arrays is out of
//! scope (a pool shared across per-tree `NodeAlloc` handles needs a
//! concurrency-safe freelist).
//!
//! # Contract
//!
//! Every `Judy*` observable behavior is preserved: slot pointers are
//! writable and valid until the next structural mutation (a shift on
//! insert/delete or a materialization is exactly that), a new key's slot
//! is zero-initialized, emptied arrays return the word to null, ordered
//! iteration is ascending, and the `*Empty` searches, `Count`, `ByCount`,
//! `MemUsed` and `FreeArray` semantics match the mainline bodies. The C ABI
//! surface is unchanged (`include/Judy.h`); the drop-in guarantees of
//! `docs/COMPAT.md` hold for both feature states.
//!
//! Scope notes (recorded for the patch, not hidden): the flat root lives at
//! the C ABI boundary, not inside the engine's `Root` state machine — that
//! integration (with its `by_mode!` OCC twins per AGENTS.md §2.1) is the
//! upstreamable follow-up this slice de-risks. Handles produced by the
//! `expanse_map_*` modern surface are not `X1Map` objects and must not be
//! mixed onto `JudyL*` words; that was already outside the drop-in
//! contract. Single-threaded per array, as the mainline plain-tree surface.

use crate::compat::{
    EMPTY_WALK_BUDGET, JERR_INT, PJERR, count_result, first_absent, last_absent, set_err,
};
use crate::{ExpanseMap, JError, JU_ERRNO_NULLPINDEX, JU_ERRNO_NULLPPARRAY, Word};
use core::cell::{Cell, UnsafeCell};
use core::ffi::{c_int, c_void};
use core::ptr::{NonNull, null_mut};
use expanse_trie::validate::ExpanseStats;

#[cfg(not(feature = "std"))]
use crate::core_alloc::boxed::Box;

/// Inline capacity of the flat root: the same population the engine's root
/// leaf holds before it leaves the root state
/// (`expanse_trie::types::ROOT_LEAF_CAP`),
/// so the flat root covers every array the mainline root leaf would have
/// covered and the materialization threshold only moves within that band.
pub(crate) const X1_INLINE_CAP: usize = expanse_trie::types::ROOT_LEAF_CAP;

/// Default materialization threshold: the largest inline population a flat
/// root keeps before the trie materializes. The default is the band edge,
/// so the flat root covers exactly the population the mainline root leaf
/// covers. `EXPANSE_X1_FLAT_CAP` (1..=31) can pull it down for ablation.
/// No measurement behind this default is committed to the repository.
const X1_FLAT_CAP_DEFAULT: usize = X1_INLINE_CAP;

/// The active threshold, fixed once per process.
///
/// `EXPANSE_X1_FLAT_CAP` (1..=31) overrides it for a threshold sweep; the
/// default constant rules otherwise. A process-wide constant keeps the hot
/// path free of any per-call configuration read: the value is loaded once
/// and the same threshold decides every materialization in the process,
/// which is also what makes a sweep reproducible.
#[cfg(feature = "std")]
fn flat_cap() -> usize {
    use std::sync::OnceLock;
    static CACHED: OnceLock<usize> = OnceLock::new();
    *CACHED.get_or_init(|| {
        std::env::var("EXPANSE_X1_FLAT_CAP")
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .filter(|&c| (1..=X1_INLINE_CAP).contains(&c))
            .unwrap_or(X1_FLAT_CAP_DEFAULT)
    })
}

/// no_std builds take the compile-time default; the env override is a
/// measurement instrument that needs `std`.
#[cfg(not(feature = "std"))]
fn flat_cap() -> usize {
    X1_FLAT_CAP_DEFAULT
}

/// A `JudyL` array word whose root is the flat mini-array (or, once
/// materialized, the mainline trie behind [`X1Map::tree`]).
///
/// The boxed root object is the ONLY heap allocation a flat-mode array ever
/// makes; `keys`/`vals` are the storage itself.
///
/// # Aliasing
///
/// The value slots handed to C live inside this allocation, so no `&mut
/// X1Map` is ever formed: a fresh unique reference to the whole object
/// would assert exclusive access over every slot and end the validity of
/// slot pointers the caller still holds (Stacked and Tree Borrows alike),
/// even on a `JudyLIns` of a key that is already present, which the C
/// contract does not count as a mutation. Every field is therefore
/// interior-mutable and every operation takes `&self`: slot pointers come
/// from [`UnsafeCell::get`], so writing through them is sound, and a later
/// shared reborrow of the object does not invalidate them. The object is
/// `!Sync`; the `JudyL*` contract is single-threaded per array, as the
/// mainline plain-tree surface is.
#[repr(C)]
pub(crate) struct X1Map {
    /// `1` once the root is a materialized trie (`tree` valid); `0` while
    /// the root is the inline flat arrays (`tree` is `None` — the shape
    /// invariant [`X1Map::assert_shape`] checks in debug builds).
    materialized: Cell<u32>,
    /// Flat-state population; `0` in the tree state.
    pop: Cell<u32>,
    /// Sorted keys of the flat root, `pop` valid entries.
    keys: [Cell<u64>; X1_INLINE_CAP],
    /// Value slots of the flat root, `pop` valid entries, parallel to
    /// `keys`. A returned slot pointer points here.
    vals: [UnsafeCell<u64>; X1_INLINE_CAP],
    /// The materialized trie. `None` in the flat state. Reached only
    /// through [`X1Map::tree`] and [`X1Map::tree_ptr`].
    tree: UnsafeCell<Option<Box<ExpanseMap>>>,
}

// The flat root object is one 512-byte allocation (two u32 state words,
// two 31-entry u64 arrays, one boxed-tree word), which is the memory
// claim's basis. `Cell` and `UnsafeCell` have the layout of their contents.
const _: () = {
    assert!(core::mem::size_of::<X1Map>() == 4 + 4 + 8 * 2 * X1_INLINE_CAP + 8);
};

impl X1Map {
    fn new() -> Self {
        X1Map {
            materialized: Cell::new(0),
            pop: Cell::new(0),
            keys: [const { Cell::new(0) }; X1_INLINE_CAP],
            vals: [const { UnsafeCell::new(0) }; X1_INLINE_CAP],
            tree: UnsafeCell::new(None),
        }
    }

    /// `true` once the trie has materialized.
    #[inline(always)]
    fn is_materialized(&self) -> bool {
        self.materialized.get() != 0
    }

    /// The flat root's live population (0 in the tree state).
    #[inline(always)]
    fn flat_pop(&self) -> usize {
        self.pop.get() as usize
    }

    /// The materialized trie, or `None` in the flat state.
    #[inline(always)]
    fn tree(&self) -> Option<&ExpanseMap> {
        // SAFETY: the only `&mut` to the option is the one `tree_ptr`
        // returns, and no caller holds it across a call to this function
        // (each entry point uses one or the other, never both at once).
        unsafe { (*self.tree.get()).as_deref() }
    }

    /// The materialized trie, for mutation. Panics in the flat state.
    ///
    /// A caller turns it into `&mut ExpanseMap` only while no reference
    /// from [`Self::tree`] is live. The reference covers the boxed
    /// `ExpanseMap` only, never the flat value slots.
    #[inline(always)]
    fn tree_ptr(&self) -> *mut ExpanseMap {
        // SAFETY: the option is read, not borrowed past this call; the
        // flat state never holds a reference into it.
        let tree = unsafe { &mut *self.tree.get() };
        core::ptr::from_mut(tree.as_deref_mut().expect("materialized"))
    }

    /// Writable pointer to value slot `p` (`p < X1_INLINE_CAP`).
    #[inline(always)]
    fn val_ptr(&self, p: usize) -> NonNull<u64> {
        // SAFETY: `UnsafeCell::get` never returns null.
        unsafe { NonNull::new_unchecked(self.vals[p].get()) }
    }

    /// Debug shape invariant: the tag and the option agree.
    #[inline(always)]
    fn assert_shape(&self) {
        debug_assert_eq!(
            self.is_materialized(),
            self.tree().is_some(),
            "X1Map tag/option disagree"
        );
        debug_assert!(self.flat_pop() <= X1_INLINE_CAP);
    }

    /// Binary search over `keys[0..pop]`: the smallest index whose key is
    /// `>= k` (the lower bound). The halving step is written without a
    /// data-dependent branch; whether the compiler emits a conditional move
    /// for it has not been checked. The window invariant `base + len <=
    /// pop` bounds every index; `len == 0` (empty root) skips the read.
    #[inline(always)]
    fn lower_bound(&self, k: u64) -> usize {
        let mut base = 0usize;
        let mut len = self.flat_pop();
        while len > 1 {
            let half = len / 2;
            base += usize::from(self.keys[base + half - 1].get() < k) * half;
            len -= half;
        }
        if len == 1 && self.keys[base].get() < k {
            base + 1
        } else {
            base
        }
    }

    /// The upper bound (smallest index whose key is `> k`), the mirror of
    /// [`Self::lower_bound`].
    #[inline(always)]
    fn upper_bound(&self, k: u64) -> usize {
        let mut base = 0usize;
        let mut len = self.flat_pop();
        while len > 1 {
            let half = len / 2;
            base += usize::from(self.keys[base + half - 1].get() <= k) * half;
            len -= half;
        }
        if len == 1 && self.keys[base].get() <= k {
            base + 1
        } else {
            base
        }
    }

    /// Moves entries `from..pop` of both arrays to `from + 1..pop + 1`
    /// (`pop < X1_INLINE_CAP`), or `from + 1..pop` to `from..pop - 1` when
    /// `up` is false.
    fn shift(&self, from: usize, pop: usize, up: bool) {
        let keys = self.keys.as_ptr().cast::<u64>().cast_mut();
        let vals = UnsafeCell::raw_get(self.vals.as_ptr());
        // SAFETY: both pointers come from a shared reference to the whole
        // array of `Cell`/`UnsafeCell`, so writing through them is allowed;
        // every index stays below `X1_INLINE_CAP` because `pop <
        // X1_INLINE_CAP` when `up` and `from < pop` otherwise; `copy`
        // permits the overlap.
        unsafe {
            if up {
                debug_assert!(pop < X1_INLINE_CAP && from <= pop);
                core::ptr::copy(keys.add(from), keys.add(from + 1), pop - from);
                core::ptr::copy(vals.add(from), vals.add(from + 1), pop - from);
            } else {
                debug_assert!(from < pop && pop <= X1_INLINE_CAP);
                core::ptr::copy(keys.add(from + 1), keys.add(from), pop - from - 1);
                core::ptr::copy(vals.add(from + 1), vals.add(from), pop - from - 1);
            }
        }
    }

    /// Insert-if-absent returning the writable value slot (`None` when a
    /// new key at the threshold must materialize the trie). A present key
    /// returns its existing slot and changes nothing; a new key shifts the
    /// sorted arrays up one slot and zero-fills its slot — that shift is
    /// the structural mutation the slot-validity contract speaks of.
    fn ins_slot_ptr(&self, k: u64, cap: usize) -> Option<NonNull<u64>> {
        self.assert_shape();
        let pop = self.flat_pop();
        let p = self.lower_bound(k);
        if p < pop && self.keys[p].get() == k {
            return Some(self.val_ptr(p));
        }
        if pop >= cap {
            return None;
        }
        self.shift(p, pop, true);
        self.keys[p].set(k);
        let slot = self.val_ptr(p);
        // SAFETY: `slot` points at a live value slot of this object.
        unsafe { slot.as_ptr().write(0) };
        self.pop.set(self.pop.get() + 1);
        Some(slot)
    }

    /// The value slot of `k`, or `None` when absent.
    fn get_slot_ptr(&self, k: u64) -> Option<NonNull<u64>> {
        let p = self.lower_bound(k);
        (p < self.flat_pop() && self.keys[p].get() == k).then(|| self.val_ptr(p))
    }

    /// Removes `k`; `true` when it was present (the sorted arrays shift
    /// down one slot — a structural mutation).
    fn remove(&self, k: u64) -> bool {
        self.assert_shape();
        let pop = self.flat_pop();
        let p = self.lower_bound(k);
        if p >= pop || self.keys[p].get() != k {
            return false;
        }
        self.shift(p, pop, false);
        self.pop.set(self.pop.get() - 1);
        true
    }

    /// Smallest key `>= k` with its slot.
    fn first_at_or_after(&self, k: u64) -> Option<(u64, NonNull<u64>)> {
        let p = self.lower_bound(k);
        (p < self.flat_pop()).then(|| (self.keys[p].get(), self.val_ptr(p)))
    }

    /// Smallest key `> k`. `k == u64::MAX` has no such key (the mainline
    /// engine walks the same domain; the caller wraps `*pindex` on a miss).
    fn next_after(&self, k: u64) -> Option<(u64, NonNull<u64>)> {
        self.first_at_or_after(k.checked_add(1)?)
    }

    /// Largest key `<= k` with its slot.
    fn last_at_or_before(&self, k: u64) -> Option<(u64, NonNull<u64>)> {
        let p = self.upper_bound(k).checked_sub(1)?;
        Some((self.keys[p].get(), self.val_ptr(p)))
    }

    /// Largest key `< k`. `k == 0` has no such key.
    fn prev_before(&self, k: u64) -> Option<(u64, NonNull<u64>)> {
        self.last_at_or_before(k.checked_sub(1)?)
    }

    /// The `n`-th key (0-based) with its slot.
    fn nth(&self, n: usize) -> Option<(u64, NonNull<u64>)> {
        (n < self.flat_pop()).then(|| (self.keys[n].get(), self.val_ptr(n)))
    }

    /// Count of keys in the inclusive range; a reversed range counts 0.
    fn count_range(&self, lo: u64, hi: u64) -> u64 {
        if lo > hi {
            return 0;
        }
        (self.upper_bound(hi) - self.lower_bound(lo)) as u64
    }

    /// Smallest absent key `>= start`, walked over the sorted root
    /// (exact — the flat root's whole population fits the walk budget by
    /// construction). `None` only when every key `>= start` is present,
    /// including the wrap at `u64::MAX`.
    fn first_absent_from(&self, start: u64) -> Option<u64> {
        let pop = self.flat_pop();
        let mut p = self.lower_bound(start);
        let mut k = start;
        while p < pop {
            if self.keys[p].get() != k {
                return Some(k);
            }
            k = k.checked_add(1)?;
            p += 1;
        }
        Some(k)
    }

    /// Largest absent key `<= upto`, the descending mirror.
    fn last_absent_upto(&self, upto: u64) -> Option<u64> {
        let mut ub = self.upper_bound(upto);
        let mut k = upto;
        while ub > 0 {
            if self.keys[ub - 1].get() != k {
                return Some(k);
            }
            k = k.checked_sub(1)?;
            ub -= 1;
        }
        Some(k)
    }

    /// Materializes the trie from the flat root's sorted arrays (ascending
    /// insert), leaving the triggering key to the caller, which inserts it
    /// through the tree state next. Flat state is not recoverable
    /// afterwards: the state machine is one way (flat root -> trie), so an
    /// array that shrinks below the threshold again keeps its trie.
    fn materialize(&self) {
        self.assert_shape();
        debug_assert!(!self.is_materialized());
        let mut map = Box::new(ExpanseMap::new());
        for i in 0..self.flat_pop() {
            // SAFETY: the returned slot is a live value slot of `map`; the
            // read is of a live flat slot of this object.
            unsafe {
                *map.ins_slot_plain(self.keys[i].get()).as_ptr() = *self.vals[i].get();
            }
        }
        // SAFETY: no reference into `tree` is live (the flat state has
        // none to hand out).
        unsafe { *self.tree.get() = Some(map) };
        self.materialized.set(1);
        self.pop.set(0);
    }

    /// Heap bytes this array accounts for (the `JudyLMemUsed` /
    /// `JudyLFreeArray` basis). Flat: the one boxed root (its inline arrays
    /// included). Tree: the mainline figure plus this wrapper's frame.
    fn mem_used(&self) -> Word {
        match self.tree() {
            None => core::mem::size_of::<X1Map>() as Word,
            Some(map) => {
                (map.mem_used()
                    + core::mem::size_of::<ExpanseMap>()
                    + core::mem::size_of::<X1Map>()) as Word
            }
        }
    }

    /// Structural check for `expanse_validate`: the tag and the tree agree,
    /// a flat root holds 1 to `X1_INLINE_CAP` strictly ascending keys, and
    /// a tree passes the mainline validator.
    fn validate(&self) -> bool {
        match (self.is_materialized(), self.tree()) {
            (true, Some(map)) => self.flat_pop() == 0 && map.validate_defensive().is_ok(),
            (false, None) => {
                let pop = self.flat_pop();
                (1..=X1_INLINE_CAP).contains(&pop)
                    && (1..pop).all(|i| self.keys[i - 1].get() < self.keys[i].get())
            }
            _ => false,
        }
    }

    /// Statistics for `expanse_stats`. A flat root reports what the
    /// mainline root leaf of the same population reports (one linear leaf
    /// at depth 0); a tree reports the mainline figures.
    fn stats(&self) -> ExpanseStats {
        if let Some(map) = self.tree() {
            return map.stats();
        }
        let mut stats = ExpanseStats::default();
        let pop = self.flat_pop();
        if pop > 0 {
            stats.depth_histogram[0] = 1;
            stats.leaf_pop_histogram[pop] = 1;
            stats.node_counts.leaf_linear = 1;
            stats.leaf_depth_histogram[0] = 1;
        }
        stats
    }
}

/// The handle behind a non-null array word, creating the root on demand.
///
/// # Safety
///
/// Per the `JudyL*` contract: `pparray` is a valid pointer to the caller's
/// array word, which is null or a handle these entry points produced.
#[inline(always)]
unsafe fn x1_handle_or_create<'a>(pparray: *mut *mut c_void) -> &'a X1Map {
    // SAFETY: per this function's contract; creates the root on demand,
    // exactly as the mainline `map_handle_mut` does for `ExpanseMap`.
    unsafe {
        let mut arr = *pparray;
        if arr.is_null() {
            arr = Box::into_raw(Box::new(X1Map::new())).cast();
            *pparray = arr;
        }
        &*arr.cast::<X1Map>()
    }
}

/// # Safety
///
/// `parray` is null or a handle these entry points produced.
#[inline(always)]
unsafe fn x1_handle<'a>(parray: *const c_void) -> Option<&'a X1Map> {
    // SAFETY: null or a handle produced by these entry points.
    unsafe { parray.cast::<X1Map>().as_ref() }
}

/// Frees the array behind `*pparray` and nulls the word.
///
/// # Safety
///
/// `*pparray` is a non-null handle these entry points produced, and no
/// reference to it is used afterwards.
unsafe fn x1_free(pparray: *mut *mut c_void) {
    // SAFETY: per this function's contract.
    unsafe {
        drop(Box::from_raw((*pparray).cast::<X1Map>()));
        *pparray = null_mut();
    }
}

/// `expanse_validate` for a `JudyL` word under the fast path.
///
/// # Safety
///
/// `parray` is a non-null handle these entry points produced.
pub(crate) unsafe fn validate_word(parray: *const c_void) -> bool {
    // SAFETY: per this function's contract.
    unsafe { x1_handle(parray).is_some_and(X1Map::validate) }
}

/// `expanse_stats` for a `JudyL` word under the fast path.
///
/// # Safety
///
/// `parray` is a non-null handle these entry points produced.
pub(crate) unsafe fn stats_word(parray: *const c_void) -> ExpanseStats {
    // SAFETY: per this function's contract.
    unsafe { x1_handle(parray).map(X1Map::stats).unwrap_or_default() }
}

// ---------------------------------------------------------------------
// The 15 JudyL entry points (mirrors of the compat bodies)
// ---------------------------------------------------------------------

/// `JudyLIns` under the fast path.
///
/// # Safety
/// Forwarded C contract (`pparray`/`pj` as the mainline body documents).
pub unsafe fn judy_l_ins(pparray: *mut *mut c_void, index: Word, pj: *mut JError) -> *mut c_void {
    // SAFETY: forwarded C contract.
    unsafe {
        if pparray.is_null() {
            set_err(pj, JU_ERRNO_NULLPPARRAY);
            return PJERR;
        }
        let h = x1_handle_or_create(pparray);
        if !h.is_materialized() {
            if let Some(slot) = h.ins_slot_ptr(index as u64, flat_cap()) {
                return slot.as_ptr().cast();
            }
            h.materialize();
        }
        (*h.tree_ptr()).ins_slot_plain(index as u64).as_ptr().cast()
    }
}

/// `JudyLDel` under the fast path.
///
/// # Safety
/// Forwarded C contract.
pub unsafe fn judy_l_del(pparray: *mut *mut c_void, index: Word, pj: *mut JError) -> c_int {
    // SAFETY: forwarded C contract.
    unsafe {
        if pparray.is_null() {
            set_err(pj, JU_ERRNO_NULLPPARRAY);
            return JERR_INT;
        }
        if (*pparray).is_null() {
            return 0;
        }
        let h = &*(*pparray).cast::<X1Map>();
        let (removed, emptied) = if h.is_materialized() {
            let map = &mut *h.tree_ptr();
            let removed = map.remove_plain(index as u64).is_some();
            (removed, removed && map.is_empty())
        } else {
            let removed = h.remove(index as u64);
            (removed, removed && h.flat_pop() == 0)
        };
        if emptied {
            x1_free(pparray);
        }
        c_int::from(removed)
    }
}

/// `JudyLGet` under the fast path.
///
/// # Safety
/// Forwarded C contract.
pub unsafe fn judy_l_get(parray: *const c_void, index: Word, _pj: *mut JError) -> *mut c_void {
    // SAFETY: forwarded C contract.
    unsafe {
        if parray.is_null() {
            return null_mut();
        }
        let h = &*parray.cast::<X1Map>();
        let slot = match h.tree() {
            Some(map) => map.get_slot_ptr(index as u64),
            None => h.get_slot_ptr(index as u64),
        };
        slot.map_or(null_mut(), |p| p.as_ptr().cast())
    }
}

/// `JudyLCount` under the fast path.
///
/// # Safety
/// Forwarded C contract.
pub unsafe fn judy_l_count(
    parray: *const c_void,
    index1: Word,
    index2: Word,
    pj: *mut JError,
) -> Word {
    // SAFETY: forwarded C contract.
    unsafe {
        let n = x1_handle(parray).map_or(0, |h| match h.tree() {
            Some(map) => map.count_range(index1 as u64..=index2 as u64),
            None => h.count_range(index1 as u64, index2 as u64),
        });
        count_result(n, pj)
    }
}

/// `JudyLByCount` under the fast path.
///
/// # Safety
/// Forwarded C contract.
pub unsafe fn judy_l_by_count(
    parray: *const c_void,
    nth: Word,
    pindex: *mut Word,
    pj: *mut JError,
) -> *mut c_void {
    // SAFETY: forwarded C contract.
    unsafe {
        if pindex.is_null() {
            set_err(pj, JU_ERRNO_NULLPINDEX);
            return PJERR;
        }
        let Some(h) = x1_handle(parray) else {
            return null_mut();
        };
        if nth == 0 {
            return null_mut();
        }
        let found = match h.tree() {
            Some(map) => map.by_count_slot(nth as u64 - 1),
            None => h.nth(nth - 1),
        };
        match found {
            Some((k, slot)) => {
                *pindex = k as Word;
                slot.as_ptr().cast()
            }
            None => null_mut(),
        }
    }
}

/// Search direction of a `JudyL` ordered walk.
#[derive(Clone, Copy)]
enum NavDir {
    /// `JudyLFirst`: at or after.
    AtOrAfter,
    /// `JudyLNext`: strictly after.
    After,
    /// `JudyLLast`: at or before.
    AtOrBefore,
    /// `JudyLPrev`: strictly before.
    Before,
}

/// The shared body of the four ordered `JudyL` searches under the fast
/// path (the compat `judyl_nav!` macro's semantics: found -> key + slot;
/// miss -> the index steps one past the probe, wrapping).
///
/// # Safety
/// Forwarded C contract.
unsafe fn judy_l_nav(
    parray: *const c_void,
    pindex: *mut Word,
    pj: *mut JError,
    dir: NavDir,
) -> *mut c_void {
    // SAFETY: forwarded C contract.
    unsafe {
        if pindex.is_null() {
            set_err(pj, JU_ERRNO_NULLPINDEX);
            return PJERR;
        }
        let Some(h) = x1_handle(parray) else {
            return null_mut();
        };
        let probe = *pindex as u64;
        let found = if let Some(map) = h.tree() {
            match dir {
                NavDir::AtOrAfter => map.next_at_or_after_slot(probe),
                NavDir::After => map.next_after_slot(probe),
                NavDir::AtOrBefore => map.prev_at_or_before_slot(probe),
                NavDir::Before => map.prev_before_slot(probe),
            }
        } else {
            match dir {
                NavDir::AtOrAfter => h.first_at_or_after(probe),
                NavDir::After => h.next_after(probe),
                NavDir::AtOrBefore => h.last_at_or_before(probe),
                NavDir::Before => h.prev_before(probe),
            }
        };
        match found {
            Some((k, slot)) => {
                *pindex = k as Word;
                slot.as_ptr().cast()
            }
            None => {
                match dir {
                    NavDir::AtOrAfter | NavDir::After => *pindex = (*pindex).wrapping_add(1),
                    NavDir::AtOrBefore | NavDir::Before => *pindex = (*pindex).wrapping_sub(1),
                }
                null_mut()
            }
        }
    }
}

/// `JudyLFirst` under the fast path.
///
/// # Safety
/// Forwarded C contract.
pub unsafe fn judy_l_first(
    parray: *const c_void,
    pindex: *mut Word,
    pj: *mut JError,
) -> *mut c_void {
    // SAFETY: forwarded C contract.
    unsafe { judy_l_nav(parray, pindex, pj, NavDir::AtOrAfter) }
}

/// `JudyLNext` under the fast path.
///
/// # Safety
/// Forwarded C contract.
pub unsafe fn judy_l_next(
    parray: *const c_void,
    pindex: *mut Word,
    pj: *mut JError,
) -> *mut c_void {
    // SAFETY: forwarded C contract.
    unsafe { judy_l_nav(parray, pindex, pj, NavDir::After) }
}

/// `JudyLLast` under the fast path.
///
/// # Safety
/// Forwarded C contract.
pub unsafe fn judy_l_last(
    parray: *const c_void,
    pindex: *mut Word,
    pj: *mut JError,
) -> *mut c_void {
    // SAFETY: forwarded C contract.
    unsafe { judy_l_nav(parray, pindex, pj, NavDir::AtOrBefore) }
}

/// `JudyLPrev` under the fast path.
///
/// # Safety
/// Forwarded C contract.
pub unsafe fn judy_l_prev(
    parray: *const c_void,
    pindex: *mut Word,
    pj: *mut JError,
) -> *mut c_void {
    // SAFETY: forwarded C contract.
    unsafe { judy_l_nav(parray, pindex, pj, NavDir::Before) }
}

/// Empty-index search direction of a `JudyL` `*Empty` walk.
#[derive(Clone, Copy)]
enum EmptyDir {
    /// `JudyLFirstEmpty`: the boundary itself included, ascending.
    From,
    /// `JudyLNextEmpty`: strictly above.
    FromNext,
    /// `JudyLLastEmpty`: the boundary itself included, descending.
    Upto,
    /// `JudyLPrevEmpty`: strictly below.
    UptoPrev,
}

/// The shared body of the four `*Empty` searches under the fast path
/// (the compat `judyl_empty!` macro's semantics, with the flat root's
/// exact walk standing in for the budgeted engine walk).
///
/// # Safety
/// Forwarded C contract.
unsafe fn judy_l_empty(
    parray: *const c_void,
    pindex: *mut Word,
    pj: *mut JError,
    dir: EmptyDir,
) -> c_int {
    // SAFETY: forwarded C contract.
    unsafe {
        if pindex.is_null() {
            set_err(pj, JU_ERRNO_NULLPINDEX);
            return JERR_INT;
        }
        let start: Option<u64> = match dir {
            EmptyDir::From | EmptyDir::Upto => Some(*pindex as u64),
            EmptyDir::FromNext => (*pindex as u64).checked_add(1),
            EmptyDir::UptoPrev => (*pindex as u64).checked_sub(1),
        };
        let Some(start) = start else {
            return 0;
        };
        let found = match x1_handle(parray) {
            None => Some(start),
            Some(h) => {
                if let Some(map) = h.tree() {
                    match dir {
                        EmptyDir::From | EmptyDir::FromNext => first_absent(
                            map.first_absent_within(start, EMPTY_WALK_BUDGET),
                            |k| map.contains_key(k),
                            |a, b| map.count_range(a..=b),
                        ),
                        EmptyDir::Upto | EmptyDir::UptoPrev => last_absent(
                            map.last_absent_within(start, EMPTY_WALK_BUDGET),
                            |k| map.contains_key(k),
                            |a, b| map.count_range(a..=b),
                        ),
                    }
                } else {
                    match dir {
                        EmptyDir::From | EmptyDir::FromNext => h.first_absent_from(start),
                        EmptyDir::Upto | EmptyDir::UptoPrev => h.last_absent_upto(start),
                    }
                }
            }
        };
        match found {
            Some(k) => {
                *pindex = k as Word;
                1
            }
            None => 0,
        }
    }
}

/// `JudyLFirstEmpty` under the fast path.
///
/// # Safety
/// Forwarded C contract.
pub unsafe fn judy_l_first_empty(
    parray: *const c_void,
    pindex: *mut Word,
    pj: *mut JError,
) -> c_int {
    // SAFETY: forwarded C contract.
    unsafe { judy_l_empty(parray, pindex, pj, EmptyDir::From) }
}

/// `JudyLNextEmpty` under the fast path.
///
/// # Safety
/// Forwarded C contract.
pub unsafe fn judy_l_next_empty(
    parray: *const c_void,
    pindex: *mut Word,
    pj: *mut JError,
) -> c_int {
    // SAFETY: forwarded C contract.
    unsafe { judy_l_empty(parray, pindex, pj, EmptyDir::FromNext) }
}

/// `JudyLLastEmpty` under the fast path.
///
/// # Safety
/// Forwarded C contract.
pub unsafe fn judy_l_last_empty(
    parray: *const c_void,
    pindex: *mut Word,
    pj: *mut JError,
) -> c_int {
    // SAFETY: forwarded C contract.
    unsafe { judy_l_empty(parray, pindex, pj, EmptyDir::Upto) }
}

/// `JudyLPrevEmpty` under the fast path.
///
/// # Safety
/// Forwarded C contract.
pub unsafe fn judy_l_prev_empty(
    parray: *const c_void,
    pindex: *mut Word,
    pj: *mut JError,
) -> c_int {
    // SAFETY: forwarded C contract.
    unsafe { judy_l_empty(parray, pindex, pj, EmptyDir::UptoPrev) }
}

/// `JudyLFreeArray` under the fast path.
///
/// # Safety
/// Forwarded C contract.
pub unsafe fn judy_l_free_array(pparray: *mut *mut c_void, pj: *mut JError) -> Word {
    // SAFETY: forwarded C contract.
    unsafe {
        if pparray.is_null() {
            set_err(pj, JU_ERRNO_NULLPPARRAY);
            return 0;
        }
        if (*pparray).is_null() {
            return 0;
        }
        let boxed = Box::from_raw((*pparray).cast::<X1Map>());
        // A materialized wrapper's `ExpanseMap` drops with the wrapper; the
        // flat state has nothing further to release.
        let bytes = boxed.mem_used();
        drop(boxed);
        *pparray = null_mut();
        bytes
    }
}

/// `JudyLMemUsed` under the fast path.
///
/// # Safety
/// Forwarded C contract.
pub unsafe fn judy_l_mem_used(parray: *const c_void) -> Word {
    // SAFETY: forwarded C contract.
    unsafe { x1_handle(parray).map_or(0, |h| h.mem_used()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        CExpanseStats, JudyLByCount, JudyLCount, JudyLDel, JudyLFirst, JudyLFirstEmpty,
        JudyLFreeArray, JudyLGet, JudyLIns, JudyLLast, JudyLLastEmpty, JudyLMemUsed, JudyLNext,
        JudyLNextEmpty, JudyLPrev, JudyLPrevEmpty, expanse_stats, expanse_validate,
    };
    use std::collections::BTreeMap;

    fn ins(a: &mut *mut c_void, k: u64) -> *mut u64 {
        // SAFETY: `a` is a JudyL word these entry points own.
        let p = unsafe { JudyLIns(a, k as Word, null_mut()) };
        assert!(!p.is_null() && p != PJERR);
        p.cast()
    }

    fn get(a: *mut c_void, k: u64) -> *mut u64 {
        // SAFETY: as in `ins`.
        unsafe { JudyLGet(a, k as Word, null_mut()) }.cast()
    }

    /// A slot pointer stays writable across reads and across a `JudyLIns`
    /// of a key that is already present: neither is a mutation. Under Miri
    /// this fails if an entry point forms a unique reference over the slots.
    #[test]
    fn slots_stay_writable_across_reads_and_present_key_inserts() {
        let mut a: *mut c_void = null_mut();
        for k in [5u64, 9, 1] {
            ins(&mut a, k);
        }
        let p = get(a, 9);
        let q = ins(&mut a, 9);
        assert_eq!(p, q);
        let mut idx: Word = 0;
        // SAFETY: as in `ins`; `idx` is a live index.
        let r: *mut u64 = unsafe { JudyLFirst(a, &mut idx, null_mut()) }.cast();
        assert_eq!(idx, 1);
        let s = get(a, 5);
        // SAFETY: every pointer is a live slot of `a`, and no mutation has
        // happened since any of them was returned.
        unsafe {
            *p = 90;
            *r = 10;
            *q += 1;
            *s = 50;
            assert_eq!(*get(a, 9), 91);
            assert_eq!(*get(a, 1), 10);
            assert_eq!(*get(a, 5), 50);
        }
        // SAFETY: as in `ins`.
        unsafe { JudyLFreeArray(&mut a, null_mut()) };
        assert!(a.is_null());
    }

    /// `expanse_validate` and `expanse_stats` read a fast-path word as one,
    /// in both states.
    #[test]
    fn validate_and_stats_read_the_word_in_both_states() {
        let mut a: *mut c_void = null_mut();
        for k in 0..10u64 {
            ins(&mut a, k * 3);
        }
        let mut st = core::mem::MaybeUninit::<CExpanseStats>::zeroed();
        // SAFETY: `a` is a live JudyL word; `st` is writable.
        unsafe {
            assert_eq!(expanse_validate(a, 1), 1);
            assert_eq!(expanse_stats(a, 1, st.as_mut_ptr()), 1);
            let st = st.assume_init_ref();
            assert_eq!(st.node_counts.leaf_linear, 1);
            assert_eq!(st.leaf_pop_histogram[10], 1);
            assert_eq!(st.depth_histogram[0], 1);
        }
        for k in 10..200u64 {
            ins(&mut a, k * 3);
        }
        // SAFETY: as above.
        unsafe {
            assert_eq!(expanse_validate(a, 1), 1);
            let mut st = core::mem::MaybeUninit::<CExpanseStats>::zeroed();
            assert_eq!(expanse_stats(a, 1, st.as_mut_ptr()), 1);
            let total: u64 = st.assume_init_ref().leaf_pop_histogram.iter().sum();
            assert!(total > 0);
            JudyLFreeArray(&mut a, null_mut());
        }
    }

    /// Every entry point against a `BTreeMap` model, over a key space small
    /// enough that arrays fill, cross the threshold and empty again.
    #[test]
    fn matches_a_btreemap_model_across_the_threshold() {
        let rounds = if cfg!(miri) { 300 } else { 20_000 };
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        // Near both ends of the key space as well as in the middle.
        let key = |r: u64| match r % 3 {
            0 => r % 48,
            1 => u64::MAX - r % 6,
            _ => 1000 + r % 6,
        };
        let mut a: *mut c_void = null_mut();
        let mut m: BTreeMap<u64, u64> = BTreeMap::new();
        for _ in 0..rounds {
            let r = next();
            let k = key(next());
            // SAFETY: `a` is a JudyL word these entry points own; every
            // pointer argument is live.
            unsafe {
                match r % 10 {
                    0..=3 => {
                        let v = next();
                        *ins(&mut a, k) = v;
                        m.insert(k, v);
                    }
                    4 | 5 => {
                        let got = JudyLDel(&mut a, k as Word, null_mut());
                        assert_eq!(got == 1, m.remove(&k).is_some());
                        assert_eq!(a.is_null(), m.is_empty());
                    }
                    6 => {
                        let p = get(a, k);
                        assert_eq!(p.as_ref().copied(), m.get(&k).copied());
                    }
                    7 => {
                        let (lo, hi) = (k, key(next()));
                        let want = if lo > hi { 0 } else { m.range(lo..=hi).count() };
                        assert_eq!(JudyLCount(a, lo as Word, hi as Word, null_mut()), want);
                        let n = (next() % 40) as Word;
                        let mut idx: Word = 7;
                        let p: *mut u64 = JudyLByCount(a, n, &mut idx, null_mut()).cast();
                        match n.checked_sub(1).and_then(|i| m.iter().nth(i)) {
                            Some((&kk, &vv)) => assert_eq!((idx as u64, *p), (kk, vv)),
                            None => assert!(p.is_null()),
                        }
                    }
                    8 => {
                        type Nav = unsafe extern "C" fn(
                            *const c_void,
                            *mut Word,
                            *mut JError,
                        ) -> *mut c_void;
                        let navs: [(Nav, Option<(&u64, &u64)>); 4] = [
                            (JudyLFirst, m.range(k..).next()),
                            (
                                JudyLNext,
                                k.checked_add(1).and_then(|s| m.range(s..).next()),
                            ),
                            (JudyLLast, m.range(..=k).next_back()),
                            (JudyLPrev, m.range(..k).next_back()),
                        ];
                        for (i, (f, want)) in navs.into_iter().enumerate() {
                            let mut idx = k as Word;
                            let p: *mut u64 = f(a, &mut idx, null_mut()).cast();
                            match want {
                                Some((&kk, &vv)) => assert_eq!((idx as u64, *p), (kk, vv)),
                                None => {
                                    assert!(p.is_null());
                                    if !a.is_null() {
                                        let moved = if i < 2 {
                                            k.wrapping_add(1)
                                        } else {
                                            k.wrapping_sub(1)
                                        };
                                        assert_eq!(idx as u64, moved);
                                    }
                                }
                            }
                        }
                    }
                    _ => {
                        type Empty =
                            unsafe extern "C" fn(*const c_void, *mut Word, *mut JError) -> c_int;
                        let up = |s: Option<u64>| {
                            let mut c = s?;
                            while m.contains_key(&c) {
                                c = c.checked_add(1)?;
                            }
                            Some(c)
                        };
                        let down = |s: Option<u64>| {
                            let mut c = s?;
                            while m.contains_key(&c) {
                                c = c.checked_sub(1)?;
                            }
                            Some(c)
                        };
                        let empties: [(Empty, Option<u64>); 4] = [
                            (JudyLFirstEmpty, up(Some(k))),
                            (JudyLNextEmpty, up(k.checked_add(1))),
                            (JudyLLastEmpty, down(Some(k))),
                            (JudyLPrevEmpty, down(k.checked_sub(1))),
                        ];
                        for (f, want) in empties {
                            let mut idx = k as Word;
                            let rc = f(a, &mut idx, null_mut());
                            match want {
                                Some(e) => assert_eq!((rc, idx as u64), (1, e)),
                                None => assert_eq!(rc, 0),
                            }
                        }
                    }
                }
                if !a.is_null() {
                    let h = &*a.cast::<X1Map>();
                    assert!(h.validate());
                    assert_eq!(JudyLMemUsed(a), h.mem_used());
                }
            }
        }
        // SAFETY: as above.
        unsafe { JudyLFreeArray(&mut a, null_mut()) };
    }
}
