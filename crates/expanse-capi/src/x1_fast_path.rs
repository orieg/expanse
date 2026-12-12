//! X1 small-array fast path (R3 of the expanse validation program).
//!
//! Gated behind the `small-array-fast-path` cargo feature: with the feature
//! off, none of this module compiles and every `JudyL*` symbol is the
//! mainline body in [`crate::compat`], unchanged. With the feature on, the
//! 14 `JudyL*` entry points in `compat.rs` dispatch here instead.
//!
//! # Mechanism (the preregistered X1)
//!
//! **Leaf-root state machine.** Below a size threshold, an array's root is
//! NOT a trie: it is a flat, sorted key/value mini-array held inline in the
//! boxed root object (`X1Map`), searched with a branchless binary search
//! (conditional-move form — the search's data-dependent branch compiles to
//! `cmov`/`csel`, so a miss probe pays the same shape as a hit). The trie
//! (the mainline `ExpanseMap`) materializes only when a *new* key arrives
//! while the population is at the threshold — the first split. After that
//! every entry point delegates to the mainline `ExpanseMap` methods, so
//! behavior above the threshold is mainline behavior by construction.
//!
//! **Size-classed slab pooling (the memory half of #1742).** The measured
//! ~20 KB/array resident floor of the many-small regime is per-array
//! allocator state: each distinct node size class a small array touches
//! carves its own 4 KiB slab page in that array's own `NodeAlloc` (5-6
//! classes x 4 KiB ≈ the floor). The flat root removes the cause for the
//! regime it targets: below the threshold an array performs **zero** node
//! allocations — the inline arrays are the storage — so the per-array floor
//! drops to the one boxed root object. Cross-array sharing of the slab
//! pages arrays above the threshold still allocate is deliberately out of
//! scope here: a pool shared across per-tree `NodeAlloc` handles needs a
//! concurrency-safe freelist (single-writer today by design) and is
//! recorded as follow-up work; this slice validates the mechanism without
//! it.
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
use core::ffi::{c_int, c_void};
use core::ptr::{NonNull, null_mut};

#[cfg(not(feature = "std"))]
use crate::core_alloc::boxed::Box;

/// Inline capacity of the flat root: the same population the engine's root
/// leaf holds before it leaves the root state (`crate::set::ROOT_LEAF_CAP`),
/// so the flat root covers every array the mainline root leaf would have
/// covered and the materialization threshold only moves within that band.
pub(crate) const X1_INLINE_CAP: usize = 31;

/// Default materialization threshold: the largest inline population a flat
/// root keeps before the trie materializes. Measured sweep (R3, this
/// program): on the #1742 shapes the flat root wins the WHOLE inline band —
/// materializing earlier (8, 16, 24) pays trie slab pages plus a
/// mid-workload build on the over-threshold fraction and lost to cap 31 on
/// every measured cell (s1 insert 170/123/66 ns at cap 8/16/24 vs 41 at
/// cap 31; anchor default-leak 1116/857/190 MB vs 46) — so the default is
/// the band edge itself, and the flat root covers exactly the population
/// the mainline root leaf covered. `EXPANSE_X1_FLAT_CAP` (1..=31) can pull
/// it down for ablation.
const X1_FLAT_CAP_DEFAULT: usize = 31;

/// The active threshold, fixed once per process.
///
/// `EXPANSE_X1_FLAT_CAP` (1..=31) overrides it for the measured sweep; the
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
/// makes; `keys`/`vals` are the storage itself. Field order pins the
/// materialized tag to the first word (one load decides every dispatch).
#[repr(C)]
pub(crate) struct X1Map {
    /// `1` once the root is a materialized trie (`tree` valid); `0` while
    /// the root is the inline flat arrays (`tree` is `None` — the shape
    /// invariant [`X1Map::assert_shape`] checks in debug builds).
    materialized: u32,
    /// Flat-state population; stale (and unused) in the tree state.
    pop: u32,
    /// Sorted keys of the flat root, `pop` valid entries.
    keys: [u64; X1_INLINE_CAP],
    /// Value slots of the flat root, `pop` valid entries, parallel to
    /// `keys`. A returned slot pointer points here.
    vals: [u64; X1_INLINE_CAP],
    /// The materialized trie. `None` in the flat state.
    tree: Option<Box<ExpanseMap>>,
}

// The flat root object is one 512-byte allocation (two u32 state words,
// two 31-entry u64 arrays, one boxed-tree word), which is the memory
// claim's basis.
const _: () = {
    assert!(core::mem::size_of::<X1Map>() == 4 + 4 + 8 * 2 * X1_INLINE_CAP + 8);
};

impl X1Map {
    fn new() -> Self {
        X1Map {
            materialized: 0,
            pop: 0,
            keys: [0; X1_INLINE_CAP],
            vals: [0; X1_INLINE_CAP],
            tree: None,
        }
    }

    /// The flat root's live population (0 in the tree state).
    #[inline(always)]
    fn flat_pop(&self) -> usize {
        self.pop as usize
    }

    /// Debug shape invariant: the tag and the option agree.
    #[inline(always)]
    fn assert_shape(&self) {
        debug_assert_eq!(
            self.materialized != 0,
            self.tree.is_some(),
            "X1Map tag/option disagree"
        );
        debug_assert!(self.flat_pop() <= X1_INLINE_CAP);
    }

    /// Branchless binary search over `keys[0..pop]`: the smallest index
    /// whose key is `>= k` (the lower bound), with every data-dependent
    /// branch in conditional-move form. The window invariant `base + len
    /// <= pop` bounds every index; `len == 0` (empty root) skips the read.
    #[inline(always)]
    fn lower_bound(&self, k: u64) -> usize {
        let pop = self.flat_pop();
        let mut base = 0usize;
        let mut len = pop;
        while len > 1 {
            let half = len / 2;
            base += ((self.keys[base + half - 1] < k) as usize) * half;
            len -= half;
        }
        if len == 1 && self.keys[base] < k {
            base + 1
        } else {
            base
        }
    }

    /// Branchless binary search for the upper bound (smallest index whose
    /// key is `> k`), the mirror of [`Self::lower_bound`].
    #[inline(always)]
    fn upper_bound(&self, k: u64) -> usize {
        let pop = self.flat_pop();
        let mut base = 0usize;
        let mut len = pop;
        while len > 1 {
            let half = len / 2;
            base += ((self.keys[base + half - 1] <= k) as usize) * half;
            len -= half;
        }
        if len == 1 && self.keys[base] <= k {
            base + 1
        } else {
            base
        }
    }

    /// Insert-if-absent returning the writable value slot (`None` when a
    /// new key at the threshold must materialize the trie). A present key
    /// returns its existing slot unchanged; a new key shifts the sorted
    /// arrays up one slot and zero-fills its slot — that shift is the
    /// structural mutation the slot-validity contract speaks of.
    fn ins_slot_ptr(&mut self, k: u64, cap: usize) -> Option<NonNull<u64>> {
        self.assert_shape();
        let pop = self.flat_pop();
        let p = self.lower_bound(k);
        if p < pop && self.keys[p] == k {
            return Some(NonNull::from(&mut self.vals[p]));
        }
        if pop >= cap {
            return None;
        }
        self.keys.copy_within(p..pop, p + 1);
        self.vals.copy_within(p..pop, p + 1);
        self.keys[p] = k;
        self.vals[p] = 0;
        self.pop += 1;
        Some(NonNull::from(&mut self.vals[p]))
    }

    /// The value slot of `k`, or `None` when absent.
    fn get_slot_ptr(&self, k: u64) -> Option<NonNull<u64>> {
        let pop = self.flat_pop();
        let p = self.lower_bound(k);
        if p < pop && self.keys[p] == k {
            Some(NonNull::from(&self.vals[p]))
        } else {
            None
        }
    }

    /// Removes `k`; `true` when it was present (the sorted arrays shift
    /// down one slot — a structural mutation).
    fn remove(&mut self, k: u64) -> bool {
        self.assert_shape();
        let pop = self.flat_pop();
        let p = self.lower_bound(k);
        if p >= pop || self.keys[p] != k {
            return false;
        }
        self.keys.copy_within(p + 1..pop, p);
        self.vals.copy_within(p + 1..pop, p);
        self.pop -= 1;
        true
    }

    /// Smallest key `>= k` with its slot.
    fn first_at_or_after(&self, k: u64) -> Option<(u64, NonNull<u64>)> {
        let pop = self.flat_pop();
        let p = self.lower_bound(k);
        if p < pop {
            Some((self.keys[p], NonNull::from(&self.vals[p])))
        } else {
            None
        }
    }

    /// Smallest key `> k`. `k == u64::MAX` has no such key (the mainline
    /// engine walks the same domain; the caller wraps `*pindex` on a miss).
    fn next_after(&self, k: u64) -> Option<(u64, NonNull<u64>)> {
        self.first_at_or_after(k.checked_add(1)?)
    }

    /// Largest key `<= k` with its slot.
    fn last_at_or_before(&self, k: u64) -> Option<(u64, NonNull<u64>)> {
        let ub = self.upper_bound(k);
        if ub == 0 {
            None
        } else {
            let p = ub - 1;
            Some((self.keys[p], NonNull::from(&self.vals[p])))
        }
    }

    /// Largest key `< k`. `k == 0` has no such key.
    fn prev_before(&self, k: u64) -> Option<(u64, NonNull<u64>)> {
        self.last_at_or_before(k.checked_sub(1)?)
    }

    /// Count of keys in the inclusive range; a reversed range counts 0.
    fn count_range(&self, lo: u64, hi: u64) -> u64 {
        if lo > hi {
            return 0;
        }
        let ub = self.upper_bound(hi);
        let lb = self.lower_bound(lo);
        (ub - lb) as u64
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
            if self.keys[p] != k {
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
            if self.keys[ub - 1] != k {
                return Some(k);
            }
            k = k.checked_sub(1)?;
            ub -= 1;
        }
        Some(k)
    }

    /// Materializes the trie from the flat root's sorted arrays (ascending
    /// insert — the mainline engine's sequential-run fast path), leaving
    /// the triggering key to the caller, which inserts it through the tree
    /// state next. Flat state is not recoverable afterwards; that is the
    /// preregistered state machine (leaf-root -> trie, one way).
    fn materialize(&mut self) {
        self.assert_shape();
        debug_assert!(self.tree.is_none());
        let mut map = Box::new(ExpanseMap::new());
        for i in 0..self.flat_pop() {
            // SAFETY: the returned slot is a live value slot of `map`; the
            // write is the same value-store the C contract performs.
            unsafe {
                *map.ins_slot_plain(self.keys[i]).as_ptr() = self.vals[i];
            }
        }
        self.tree = Some(map);
        self.materialized = 1;
        self.pop = 0;
    }

    /// Heap bytes this array accounts for (the `JudyLMemUsed` /
    /// `JudyLFreeArray` basis). Flat: the one boxed root (its inline arrays
    /// included). Tree: the mainline figure plus this wrapper's frame.
    fn mem_used(&self) -> Word {
        match &self.tree {
            None => core::mem::size_of::<X1Map>() as Word,
            Some(map) => {
                (map.mem_used()
                    + core::mem::size_of::<ExpanseMap>()
                    + core::mem::size_of::<X1Map>()) as Word
            }
        }
    }
}

/// # Safety
///
/// Per the `JudyL*` contract: `pparray` null or a valid pointer to the
/// caller's array word, which is null or a handle these entry points
/// produced; `pj` null or a valid `JError`.
#[inline(always)]
unsafe fn x1_handle_mut<'a>(pparray: *mut *mut c_void) -> &'a mut X1Map {
    // SAFETY: per this function's contract; creates the root on demand,
    // exactly as the mainline `map_handle_mut` does for `ExpanseMap`.
    unsafe {
        let arr = *pparray;
        if !arr.is_null() {
            &mut *arr.cast::<X1Map>()
        } else {
            let boxed = Box::into_raw(Box::new(X1Map::new())).cast();
            *pparray = boxed;
            &mut *boxed.cast::<X1Map>()
        }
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

/// The delegated bodies, for the materialized state: one call each into
/// the mainline `ExpanseMap` methods the compat bodies used, so a tree
/// state behaves mainline by construction.
impl X1Map {
    fn tree_ins_slot(&mut self, k: u64) -> NonNull<u64> {
        self.tree.as_mut().expect("materialized").ins_slot_plain(k)
    }
    fn tree_get_slot(&self, k: u64) -> Option<NonNull<u64>> {
        self.tree.as_ref().expect("materialized").get_slot_ptr(k)
    }
    fn tree_remove(&mut self, k: u64) -> Option<u64> {
        self.tree.as_mut().expect("materialized").remove_plain(k)
    }
    fn tree_is_empty(&self) -> bool {
        self.tree.as_ref().expect("materialized").is_empty()
    }
    fn tree_ref(&self) -> &ExpanseMap {
        self.tree.as_ref().expect("materialized")
    }
}

// ---------------------------------------------------------------------
// The 14 JudyL entry points (mirrors of the compat bodies)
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
        let h = x1_handle_mut(pparray);
        if h.materialized != 0 {
            return h.tree_ins_slot(index as u64).as_ptr().cast();
        }
        let cap = flat_cap();
        match h.ins_slot_ptr(index as u64, cap) {
            Some(slot) => slot.as_ptr().cast(),
            None => {
                h.materialize();
                h.tree_ins_slot(index as u64).as_ptr().cast()
            }
        }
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
        let h = &mut *(*pparray).cast::<X1Map>();
        if h.materialized != 0 {
            let removed = h.tree_remove(index as u64).is_some();
            let emptied = removed && h.tree_is_empty();
            if emptied {
                drop(Box::from_raw((*pparray).cast::<X1Map>()));
                *pparray = null_mut();
            }
            return c_int::from(removed);
        }
        let removed = h.remove(index as u64);
        if removed && h.flat_pop() == 0 {
            drop(Box::from_raw((*pparray).cast::<X1Map>()));
            *pparray = null_mut();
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
        let slot = if h.materialized != 0 {
            h.tree_get_slot(index as u64)
        } else {
            h.get_slot_ptr(index as u64)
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
        let n = x1_handle(parray).map_or(0, |h| {
            if h.materialized != 0 {
                h.tree_ref().count_range(index1 as u64..=index2 as u64)
            } else {
                h.count_range(index1 as u64, index2 as u64)
            }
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
        let found = if h.materialized != 0 {
            h.tree_ref().by_count_slot(nth as u64 - 1)
        } else if nth as u64 > h.flat_pop() as u64 {
            None
        } else {
            Some((h.keys[nth - 1], NonNull::from(&h.vals[nth - 1])))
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
        let found = if h.materialized != 0 {
            let map = h.tree_ref();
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
                if h.materialized != 0 {
                    let map = h.tree_ref();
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
