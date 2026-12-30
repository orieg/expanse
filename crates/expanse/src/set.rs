//! Phase 6: `ExpanseSet`, the public set-flavor tree (compat: Judy1).
//!
//! Root organization follows the original's economy: populations up to
//! [`ROOT_LEAF_CAP`] live in a **root leaf** — one sorted array of full
//! 8-byte keys — and only past that does a real level-8 trie exist (whose
//! total population this struct tracks, the original's JPM role). The
//! tree condenses back into a root leaf when its population falls one
//! below the promotion boundary (1-index hysteresis, as everywhere).

use crate::alloc::NodeAlloc;
#[cfg(feature = "std")]
use crate::bits::shared_word;
use crate::get;
use crate::map::{by_mode, noting_root_rewrite};
use crate::mutate;
use crate::node::Edge;
use crate::set32::{set_algebra_operators, set_len_identities};
#[cfg(all(target_pointer_width = "64", feature = "std"))]
use crate::sync::RootSnapshot;
use crate::types::Key;
use crate::validate::ExpanseStats;
use core::ptr::NonNull;
#[cfg(not(feature = "std"))]
use core_alloc::format;
#[cfg(not(feature = "std"))]
use core_alloc::string::String;
#[cfg(not(feature = "std"))]
use core_alloc::vec::Vec;

pub use crate::types::ROOT_LEAF_CAP;

/// Allocation size of a root leaf holding `pop` keys. Class-sized (like
/// the trie's linear leaves) so consecutive inserts and deletes shift in
/// place instead of reallocating on every operation.
fn root_leaf_size(pop: usize) -> usize {
    8 * crate::leaf::cap_class(pop)
}

#[derive(Clone, Copy)]
enum Root {
    Empty,
    /// Sorted full-width keys, `pop` of them, in one allocation.
    Leaf {
        keys: NonNull<u8>,
        pop: usize,
    },
    /// A level-8 trie; the population lives beside the root in
    /// `ExpanseSet::tree_pop` (the JPM role) so the enum stays a plain
    /// `Copy` word pair — an atomic inside it would make every read of the
    /// root reload through memory.
    Tree {
        top: Edge,
    },
}

/// A sparse, dynamic set of `u64` keys (compat: Judy1).
///
/// Adaptive expanse-partitioned trie: memory stays near-proportional to
/// population across sequential, random, clustered, and sparse key
/// distributions, and membership tests run in at most eight digit steps.
pub struct ExpanseSet {
    root: Root,
    /// Total population while `root` is a `Tree` (the JPM role). A plain
    /// word, and on an unshared tree the population itself. A shared tree
    /// counts in its wrapper's sharded counter (`sync::ShardedTreePop`),
    /// which optimistic writers bump directly; a covered write folds the
    /// change it makes here back into that counter, so on a shared tree this
    /// field lags the population between covered writes.
    tree_pop: u64,
    alloc: NodeAlloc,
    path: core::cell::UnsafeCell<crate::mutate::InsertPath>,
}

// SAFETY: the tree exclusively owns every allocation reachable from its
// root (raw pointers are the only reason the impl is not automatic);
// moving it to another thread moves that ownership wholesale. It is
// deliberately NOT `Sync` — shared access goes through `SyncExpanseSet`.
unsafe impl Send for ExpanseSet {}

/// The tree arm of insert, per sharing mode: the engine call and a plain
/// bump of `tree_pop` (on a shared tree the covered write folds it into the
/// wrapper's counter).
#[inline(always)]
fn tree_insert<const OCC: bool, const NESTED: bool>(
    alloc: &NodeAlloc,
    tree_pop: &mut u64,
    path: &mut crate::mutate::InsertPath,
    top: &mut Edge,
    key: Key,
) -> bool {
    // SAFETY: trie maintained/owned by this set's engine.
    let inserted = unsafe {
        mutate::insert_with_path::<OCC, NESTED>(alloc, top, key, 8, path, crate::occ::Cover::Tree)
    };
    if inserted {
        *tree_pop += 1;
    }
    inserted
}

/// The tree arm of remove, per sharing mode: `(removed, population after)`,
/// `u64::MAX` when nothing was removed.
#[inline(always)]
fn tree_remove<const OCC: bool, const NESTED: bool>(
    alloc: &NodeAlloc,
    tree_pop: &mut u64,
    top: &mut Edge,
    key: Key,
) -> (bool, u64) {
    // SAFETY: trie maintained/owned by this set's engine.
    // A shared tree's removal is the raw-pointer copy (#1086), chosen here
    // rather than inside the plain body, which serves every plain tree.
    let removed = unsafe {
        if OCC {
            mutate::remove_occ::<true, NESTED>(
                alloc,
                &raw mut *top,
                key,
                8,
                crate::occ::Cover::Tree,
            )
        } else {
            mutate::remove::<false, NESTED>(alloc, top, key, 8, crate::occ::Cover::Tree)
        }
    };
    let now = if !removed {
        u64::MAX
    } else {
        *tree_pop -= 1;
        *tree_pop
    };
    (removed, now)
}

/// The root-leaf promotion, per sharing mode: builds the level-8 trie for
/// `slice` plus `key` on a private edge. On a shared tree the wrapper holds
/// the tree bracket for this root-state change and the build brackets a
/// scratch word — never the tree word (a nested `begin` would make it even
/// mid-write), never a node's own (an upgrade inside the build marks that
/// node obsolete, which needs it even).
#[inline(always)]
fn promote_leaf<const OCC: bool, const NESTED: bool>(
    alloc: &NodeAlloc,
    slice: &[u64],
    key: Key,
    path: &mut crate::mutate::InsertPath,
) -> Edge {
    let mut top = Edge::NULL;
    let mut scratch = 0u32;
    let cover = if OCC {
        crate::occ::Cover::Node(&raw mut scratch)
    } else {
        crate::occ::Cover::Tree
    };
    for &k in slice {
        // SAFETY: trie built and owned by `alloc`.
        let ins = unsafe { mutate::insert::<OCC, NESTED>(alloc, &mut top, k, 8, cover) };
        debug_assert!(ins);
    }
    // SAFETY: same trie; populate path for subsequent sequential/clustered inserts.
    let ins =
        unsafe { mutate::insert_with_path::<OCC, NESTED>(alloc, &mut top, key, 8, path, cover) };
    debug_assert!(ins);
    top
}

impl ExpanseSet {
    /// Creates an empty set.
    #[must_use]
    pub fn new() -> Self {
        Self {
            root: Root::Empty,
            tree_pop: 0,
            alloc: NodeAlloc::new(),
            path: core::cell::UnsafeCell::new(crate::mutate::InsertPath::empty()),
        }
    }

    #[inline(always)]
    fn flush_path(&self) {
        // SAFETY: path is an internal cursor whose state is flushed through UnsafeCell.
        unsafe {
            (*self.path.get()).flush();
        }
    }

    #[inline(always)]
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    pub(crate) fn clear_path(&self) {
        // SAFETY: path is an internal cursor whose state is reset through UnsafeCell.
        unsafe {
            (*self.path.get()).clear();
        }
    }

    /// Number of keys in the set.
    #[must_use]
    pub fn len(&self) -> u64 {
        match &self.root {
            Root::Empty => 0,
            Root::Leaf { pop, .. } => *pop as u64,
            Root::Tree { .. } => self.tree_pop,
        }
    }

    /// True when no keys are present.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline(always)]
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    pub(crate) fn set_tree_pop(&mut self, pop: u64) {
        self.tree_pop = pop;
    }

    /// The allocator, reached from a raw pointer to the set without forming
    /// a reference to the whole set (#1086). A wrapper's optimistic writers
    /// take it while other optimistic writers run; a `&` to the whole set
    /// would also cover the root state, which the covered writer owns.
    ///
    /// # Safety
    ///
    /// `this` points to a live set for `'a`, and no `&mut` to it exists
    /// meanwhile (the wrapper's optimistic writers are quiesced before any
    /// covered writer takes one).
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    #[inline(always)]
    pub(crate) unsafe fn alloc_of<'a>(this: *const Self) -> &'a NodeAlloc {
        // SAFETY: caller contract; the place is projected through the raw
        // pointer, so no reference to the whole set is formed.
        unsafe { &*core::ptr::addr_of!((*this).alloc) }
    }

    #[inline(always)]
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    pub(crate) fn alloc(&self) -> &NodeAlloc {
        &self.alloc
    }

    /// Heap bytes currently used by the set's nodes and leaves.
    #[must_use]
    pub fn mem_used(&self) -> usize {
        self.alloc.bytes_in_use()
    }

    /// Number of live allocations in this set's allocator (diagnostics / testing).
    #[doc(hidden)]
    #[must_use]
    #[inline(always)]
    pub fn live_allocs(&self) -> usize {
        self.alloc.live_allocs()
    }

    /// Heap bytes the set holds from the system allocator: [`Self::mem_used`]
    /// plus the freed blocks its allocator keeps on per-tree freelists for
    /// reuse and the unused part of the slab pages small nodes are carved
    /// from. Those blocks go back to the system only when the set is
    /// dropped or cleared, or on [`Self::shrink_to_fit`], so `malloc_trim`
    /// cannot recover them before then; this is the figure to
    /// compare with resident memory. The system allocator's own
    /// per-allocation overhead (chunk headers, size-class rounding) is
    /// allocator-specific and not included; the `allocator_overhead`
    /// example measures it.
    ///
    /// Computed on demand by walking the allocator's slab pages and
    /// freelists (O(pages + free blocks)); no counter is kept on the
    /// allocation path.
    #[must_use]
    pub fn mem_held(&self) -> usize {
        self.alloc.bytes_held()
    }

    /// Returns memory the set holds but does not use to the system
    /// allocator: freed blocks of the larger size classes, and slab pages
    /// with no live node on them. Returns the bytes released; afterwards
    /// [`Self::mem_held`] is lower by exactly that much and
    /// [`Self::mem_used`] is unchanged. Nothing moves, so no key, value or
    /// value pointer is affected.
    ///
    /// The set keeps freed blocks for reuse, so this pays off after a
    /// build or a burst of removals that leaves many blocks idle; it costs a
    /// walk of the allocator's pages and freelists. A no-op on a set
    /// shared through a concurrent wrapper, whose freed blocks go to its
    /// epoch collector: [`crate::sync::SyncExpanseSet::shrink_to_fit`] returns those.
    pub fn shrink_to_fit(&mut self) -> usize {
        self.alloc.release_free()
    }

    /// Rebuilds the set's keys into freshly allocated nodes and frees the old
    /// tree, returning to the system allocator every page and block the old
    /// tree held. Use it after deleting most of a set's keys: removals leave
    /// the surviving nodes spread over slab pages that
    /// [`Self::shrink_to_fit`] cannot return, because each still holds a
    /// live node. After `compact` the set holds what a set built from its
    /// keys by [`Self::from_sorted_iter`] holds.
    ///
    /// **Every node moves.** Unlike [`Self::shrink_to_fit`], which moves
    /// nothing, this invalidates every pointer derived from the set's nodes.
    ///
    /// **Cost.** O(n) in the population: one ordered walk of the old tree,
    /// one bottom-up build of the new one, and the old tree's drop. While it
    /// runs, the old tree, the new tree and a buffer of the keys (8 bytes per
    /// key) are all allocated, so the transient peak is about the old
    /// [`Self::mem_held`] plus the new one plus the buffer.
    ///
    /// A no-op on a set shared through a concurrent wrapper, whose readers
    /// may hold the old nodes.
    pub fn compact(&mut self) {
        if self.alloc.occ_enabled() {
            return;
        }
        let mut keys = Vec::with_capacity(self.len() as usize);
        keys.extend(self.iter());
        // Ascending by construction, so the builder's sort check is skipped.
        let compacted = Self::from_sorted_keys(keys);
        // Nothing the build allocated was freed: the peak of the new tree's
        // held bytes is its final `mem_held`.
        debug_assert_eq!(
            compacted.alloc.live_allocs(),
            compacted.alloc.total_allocs()
        );
        // The old tree is dropped only once the new one is complete.
        drop(core::mem::replace(self, compacted));
    }

    /// A read-only census of the allocator's slab pages and freelists, for
    /// the remove-retention instrument (`examples/remove_retention.rs`).
    /// Not a stable API.
    #[doc(hidden)]
    #[must_use]
    pub fn alloc_census(&self) -> crate::alloc::AllocCensus {
        self.alloc.census()
    }

    /// Cumulative node/leaf allocations made by this container since it
    /// was created (diagnostics; see `tests/no_heap_churn.rs`, which
    /// subtracts these from the process-wide count to isolate
    /// incidental scratch allocation).
    #[must_use]
    pub fn total_node_allocs(&self) -> usize {
        self.alloc.total_allocs()
    }

    fn root_leaf_keys(&self) -> &[u64] {
        match &self.root {
            Root::Leaf { keys, pop } => {
                // SAFETY: the root leaf holds `pop` u64 keys, 8-aligned
                // (allocations are cache-line aligned).
                unsafe { core::slice::from_raw_parts(keys.as_ptr().cast::<u64>(), *pop) }
            }
            _ => &[],
        }
    }

    /// Membership test.
    #[inline(always)]
    #[must_use]
    pub fn contains(&self, key: Key) -> bool {
        match &self.root {
            Root::Empty => false,
            Root::Leaf { keys, pop } => {
                descent_visit!(Leaf);
                let pop = *pop;
                let kptr = keys.as_ptr().cast::<u64>();
                if pop <= 4 {
                    // SAFETY: root leaf holds `pop` valid u64 keys.
                    unsafe {
                        if pop >= 1 && *kptr == key {
                            return true;
                        }
                        if pop >= 2 && *kptr.add(1) == key {
                            return true;
                        }
                        if pop >= 3 && *kptr.add(2) == key {
                            return true;
                        }
                        if pop >= 4 && *kptr.add(3) == key {
                            return true;
                        }
                    }
                    false
                } else if pop <= 8 {
                    // SAFETY: root leaf holds `pop` valid u64 keys.
                    unsafe {
                        if *kptr == key
                            || *kptr.add(1) == key
                            || *kptr.add(2) == key
                            || *kptr.add(3) == key
                        {
                            return true;
                        }
                        if pop >= 5 && *kptr.add(4) == key {
                            return true;
                        }
                        if pop >= 6 && *kptr.add(5) == key {
                            return true;
                        }
                        if pop >= 7 && *kptr.add(6) == key {
                            return true;
                        }
                        if pop >= 8 && *kptr.add(7) == key {
                            return true;
                        }
                    }
                    false
                } else {
                    self.root_leaf_keys().binary_search(&key).is_ok()
                }
            }
            // SAFETY: the trie is maintained by the mutation engine and satisfies the lookup contract.
            Root::Tree { top, .. } => unsafe { get::test_set(top, key, 8) },
        }
    }

    /// Returns the deterministic dependent-node-visits count for probing `key`
    /// in this set, mirroring the descent of [`Self::contains`].
    ///
    /// Diagnostic instrument (issue #1249); outside the hot path. Not a stable API.
    #[doc(hidden)]
    #[must_use]
    pub fn probe_visits(&self, key: Key) -> crate::validate::ProbeVisits {
        self.flush_path();
        match &self.root {
            Root::Empty => crate::validate::ProbeVisits {
                edges_followed: 0,
                branch_b_subarrays: 0,
                leaf_loads: 0,
                found: false,
                value: None,
            },
            Root::Leaf { keys, pop } => {
                let pop = *pop;
                let kptr = keys.as_ptr().cast::<u64>();
                let found = if pop <= 4 {
                    // SAFETY: root leaf holds `pop` valid u64 keys.
                    unsafe {
                        (pop >= 1 && *kptr == key)
                            || (pop >= 2 && *kptr.add(1) == key)
                            || (pop >= 3 && *kptr.add(2) == key)
                            || (pop >= 4 && *kptr.add(3) == key)
                    }
                } else if pop <= 8 {
                    // SAFETY: root leaf holds `pop` valid u64 keys.
                    unsafe {
                        *kptr == key
                            || *kptr.add(1) == key
                            || *kptr.add(2) == key
                            || *kptr.add(3) == key
                            || (pop >= 5 && *kptr.add(4) == key)
                            || (pop >= 6 && *kptr.add(5) == key)
                            || (pop >= 7 && *kptr.add(6) == key)
                            || (pop >= 8 && *kptr.add(7) == key)
                    }
                } else {
                    self.root_leaf_keys().binary_search(&key).is_ok()
                };
                crate::validate::ProbeVisits {
                    edges_followed: 0,
                    branch_b_subarrays: 0,
                    leaf_loads: 1,
                    found,
                    value: None,
                }
            }
            // SAFETY: `top` is a valid root edge of a live trie.
            Root::Tree { top, .. } => unsafe {
                crate::validate::walk_set_probe_visits(top, key, 8)
            },
        }
    }

    /// Structural census oracle for dependent node visits across all present keys.
    ///
    /// Diagnostic instrument (issue #1249); outside the hot path. Not a stable API.
    #[doc(hidden)]
    #[must_use]
    pub fn probe_visits_census(&self) -> crate::validate::ProbeVisitsCensus {
        self.flush_path();
        match &self.root {
            Root::Empty => crate::validate::ProbeVisitsCensus::default(),
            Root::Leaf { pop, .. } => crate::validate::ProbeVisitsCensus {
                sum_edges_followed: 0,
                sum_branch_b_subarrays: 0,
                sum_leaf_loads: *pop,
                total_keys: *pop,
            },
            // SAFETY: `top` is a valid root edge of a live trie.
            Root::Tree { top, .. } => unsafe {
                crate::validate::walk_set_probe_visits_census(top, 8, 0, 0)
            },
        }
    }

    /// Performs batched membership queries for a slice of `keys`, writing boolean presence
    /// flags into `out`. Returns the number of found keys.
    ///
    /// Results are identical to calling [`ExpanseSet::contains`] on each key.
    /// When the root is a multi-level digital trie, slices shorter than
    /// [`get::LOCKSTEP_MIN_KEYS`] advance [`get::BATCH_WIDTH`] round-robin
    /// lanes, while slices of [`get::LOCKSTEP_MIN_KEYS`] or more keys run the
    /// level-synchronous [`ExpanseSet::contains_batch_lockstep`] descent so
    /// large batches overlap dependent DRAM misses without paying the 64-lane
    /// group setup on tiny slices. Nothing in either path is shared with the
    /// single-key walk.
    #[inline]
    pub fn contains_batch(&self, keys: &[Key], out: &mut [bool]) -> usize {
        assert_eq!(
            keys.len(),
            out.len(),
            "keys and out slices must have equal length"
        );
        if keys.is_empty() {
            return 0;
        }
        match &self.root {
            Root::Empty => {
                out.fill(false);
                0
            }
            Root::Leaf { .. } => {
                let mut count = 0;
                for (k, o) in keys.iter().zip(out.iter_mut()) {
                    let hit = self.contains(*k);
                    *o = hit;
                    count += usize::from(hit);
                }
                count
            }
            Root::Tree { top, .. } => {
                // SAFETY: tree satisfies lookup invariants.
                unsafe {
                    get::test_set_batch(top, keys, out, 8);
                }
                out.iter().filter(|&&b| b).count()
            }
        }
    }

    /// [`ExpanseSet::contains_batch`] at an explicit interleave width.
    ///
    /// Which width overlaps the most misses without exceeding the core's
    /// outstanding-miss budget is a wall-clock question, so this entry exists
    /// for `benches/batch_lookup.rs` to sweep `W` against one build. Not a
    /// stable API: use [`ExpanseSet::contains_batch`].
    #[doc(hidden)]
    #[inline]
    pub fn contains_batch_width<const W: usize>(&self, keys: &[Key], out: &mut [bool]) -> usize {
        assert_eq!(
            keys.len(),
            out.len(),
            "keys and out slices must have equal length"
        );
        if keys.is_empty() {
            return 0;
        }
        match &self.root {
            Root::Empty => {
                out.fill(false);
                0
            }
            Root::Leaf { .. } => {
                let mut count = 0;
                for (k, o) in keys.iter().zip(out.iter_mut()) {
                    let hit = self.contains(*k);
                    *o = hit;
                    if hit {
                        count += 1;
                    }
                }
                count
            }
            Root::Tree { top, .. } => {
                // SAFETY: tree satisfies lookup invariants.
                unsafe {
                    get::test_set_batch_w::<W>(top, keys, out, 8);
                }
                out.iter().filter(|&&b| b).count()
            }
        }
    }

    /// Test membership for a batch of `keys` unconditionally through the
    /// no-hint level-synchronous driver (groups of [`get::LOCKSTEP_GROUP`]
    /// keys; groups whose first and last keys share their upper six bytes
    /// short-circuit to the single-key walk). Returns the count of present
    /// keys.
    ///
    /// Results are identical to [`ExpanseSet::contains_batch`], which
    /// dispatches to this driver automatically when
    /// `keys.len() >= get::LOCKSTEP_MIN_KEYS`. On short slices (for example 8
    /// keys per call, where `switch_calls_8` measured `1.111–1.113×` the
    /// latency of `batch/8` on the reference host; `docs/BENCHMARKING.md`,
    /// *Result: switching the shipped batch entries*), prefer
    /// [`ExpanseSet::contains_batch`].
    #[inline]
    pub fn contains_batch_lockstep(&self, keys: &[Key], out: &mut [bool]) -> usize {
        self.contains_batch_lockstep_with::<{ get::LOCKSTEP_GROUP }, { get::PF_SCALAR_NOHINT }>(
            keys, out,
        )
    }

    /// [`ExpanseSet::contains_batch`] through the level-synchronous driver at
    /// an explicit group size `G` and read-hint mode `PF` (`get::PF_*`).
    ///
    /// Exists so `benches/batch_lookup.rs` can sweep the driver against the
    /// round-robin one in one build. Not a stable API: use
    /// [`ExpanseSet::contains_batch`] or
    /// [`ExpanseSet::contains_batch_lockstep`].
    #[doc(hidden)]
    #[inline]
    pub fn contains_batch_lockstep_with<const G: usize, const PF: u8>(
        &self,
        keys: &[Key],
        out: &mut [bool],
    ) -> usize {
        assert_eq!(
            keys.len(),
            out.len(),
            "keys and out slices must have equal length"
        );
        if keys.is_empty() {
            return 0;
        }
        match &self.root {
            Root::Empty => {
                out.fill(false);
                0
            }
            Root::Leaf { .. } => {
                let mut count = 0;
                for (k, o) in keys.iter().zip(out.iter_mut()) {
                    let hit = self.contains(*k);
                    *o = hit;
                    count += usize::from(hit);
                }
                count
            }
            Root::Tree { top, .. } => {
                // SAFETY: tree satisfies lookup invariants.
                unsafe {
                    get::test_set_batch_lockstep::<G, PF>(top, keys, out, 8);
                }
                out.iter().filter(|&&b| b).count()
            }
        }
    }

    /// Membership test returning `c_int` (1 or 0).
    #[inline(always)]
    #[must_use]
    pub fn contains_c_int(&self, key: Key) -> core::ffi::c_int {
        self.contains(key) as core::ffi::c_int
    }

    /// Inserts `key`; returns 1 if newly inserted, 0 if already present.
    #[inline(always)]
    pub fn insert_c_int(&mut self, key: Key) -> core::ffi::c_int {
        self.insert_plain(key) as core::ffi::c_int
    }

    /// The root state that a tree-level bracket must cover, as a value:
    /// variant, allocation address and the top edge's two words. Population
    /// is deliberately excluded — a `pop` bump alone is not a root rewrite.
    #[cfg(feature = "occ-stats")]
    fn root_fingerprint(&self) -> (u8, u64, u64) {
        match &self.root {
            Root::Empty => (0, 0, 0),
            Root::Leaf { keys, .. } => (1, keys.as_ptr() as u64, 0),
            Root::Tree { top, .. } => (2, top.word0(), top.aux_word()),
        }
    }

    /// Inserts `key`; returns `true` if it was newly inserted.
    #[inline(always)]
    pub fn insert(&mut self, key: Key) -> bool {
        noting_root_rewrite!(self, t => t.insert_checked(key))
    }

    /// [`Self::insert`]'s body: the plain insert, with the sharing mode
    /// tested only where a shared set would take another path, and the
    /// out-of-line [`Self::insert_deferred`] taken there. An unshared set's
    /// inline code then holds no shared arm (#1086, AGENTS.md §2.1
    /// invariant 5).
    ///
    /// A tree root is tested first, and its warm path, which most inserts of
    /// a clustered load take, runs before any test of the mode: the shared
    /// engine never arms it (#1191). A root leaf or an empty root tests the
    /// mode once, before anything else, as every insert did before.
    #[inline(always)]
    fn insert_checked(&mut self, key: Key) -> bool {
        if let Root::Tree { .. } = self.root {
            return self.insert_tree::<true>(key);
        }
        #[cfg(feature = "std")]
        if self.alloc.occ_enabled() {
            return self.insert_deferred(key);
        }
        // SAFETY: the root was tested not to be a tree above, and the test of
        // the mode reads only the allocator.
        unsafe { self.insert_root_leaf(key) }
    }

    /// [`Self::insert`] on a set whose allocator defers to a collector,
    /// from the first point at which the plain body would diverge from it.
    /// The caller has changed nothing, so the body starts over.
    #[cfg(feature = "std")]
    #[inline(never)]
    fn insert_deferred(&mut self, key: Key) -> bool {
        self.insert_inner(key)
    }

    /// Single-threaded insert, bypassing OCC checks.
    #[doc(hidden)]
    #[inline(always)]
    pub fn insert_plain(&mut self, key: Key) -> bool {
        noting_root_rewrite!(self, t => t.insert_inner_plain(key))
    }

    /// [`Self::insert`] for the concurrent wrapper, whose readers load the
    /// root leaf while this stores to it (#1086): [`Self::insert_inner_shared`].
    #[cfg(feature = "std")]
    #[inline(always)]
    pub(crate) fn insert_shared(&mut self, key: Key) -> bool {
        noting_root_rewrite!(self, t => t.insert_inner_shared(key))
    }

    #[cfg(feature = "std")]
    #[inline(always)]
    fn insert_inner(&mut self, key: Key) -> bool {
        match &mut self.root {
            Root::Empty => {
                let keys = self.alloc.alloc_bytes(root_leaf_size(1));
                // SAFETY: fresh 8-byte allocation, cache-line aligned.
                unsafe { keys.as_ptr().cast::<u64>().write(key) };
                self.root = Root::Leaf { keys, pop: 1 };
                true
            }
            Root::Leaf { keys, pop } => {
                let (keys, pop) = (*keys, *pop);
                // SAFETY: root leaf holds `pop` keys.
                let slice =
                    unsafe { core::slice::from_raw_parts(keys.as_ptr().cast::<u64>(), pop) };
                let at = if pop > 0 {
                    // SAFETY: pop > 0 guarantees slot pop - 1 is in-bounds.
                    let last = unsafe { *keys.as_ptr().cast::<u64>().add(pop - 1) };
                    if key > last {
                        pop
                    } else if key == last {
                        return false;
                    } else {
                        let Err(at) = slice.binary_search(&key) else {
                            return false;
                        };
                        at
                    }
                } else {
                    0
                };
                if pop < ROOT_LEAF_CAP {
                    if root_leaf_size(pop + 1) == root_leaf_size(pop) {
                        // Spare class capacity: shift in place, no
                        // allocation. Without this every insert into a
                        // small array — i.e. every array a C caller keeps
                        // under 32 entries — paid a malloc, a full copy
                        // and a free (issue #1).
                        // SAFETY: the allocation holds the same class of
                        // slots for `pop + 1` as for `pop`.
                        unsafe {
                            let base = keys.as_ptr().cast::<u64>();
                            core::ptr::copy(base.add(at), base.add(at + 1), pop - at);
                            base.add(at).write(key);
                        }
                        self.root = Root::Leaf { keys, pop: pop + 1 };
                        return true;
                    }
                    let new = self.alloc.alloc_bytes(root_leaf_size(pop + 1));
                    // SAFETY: copy `pop` keys around the insertion point
                    // into the fresh (pop + 1)-slot allocation.
                    unsafe {
                        let dst = new.as_ptr().cast::<u64>();
                        dst.copy_from_nonoverlapping(slice.as_ptr(), at);
                        dst.add(at).write(key);
                        dst.add(at + 1)
                            .copy_from_nonoverlapping(slice.as_ptr().add(at), pop - at);
                        self.alloc.free_bytes(keys, root_leaf_size(pop));
                    }
                    self.root = Root::Leaf {
                        keys: new,
                        pop: pop + 1,
                    };
                } else {
                    // Root leaf overflow: build the level-8 trie. The build
                    // is private until `self.root` is set; on a shared tree
                    // the wrapper holds the tree bracket for this root-state
                    // change (`sync::Shared::write_root_covered`) and the
                    // shared engine builds under a scratch word — never the
                    // tree word (a nested `begin` would make it even
                    // mid-write), never a node's own (an upgrade inside the
                    // build marks that node obsolete, which needs it even).
                    let top = by_mode!(
                        self.alloc,
                        promote_leaf(&self.alloc, slice, key, self.path.get_mut())
                    );
                    // SAFETY: old root leaf no longer referenced.
                    unsafe { self.alloc.free_bytes(keys, root_leaf_size(pop)) };
                    self.tree_pop = pop as u64 + 1;
                    self.root = Root::Tree { top };
                }
                true
            }
            Root::Tree { top } => {
                let prefix = key >> 8;
                let path = self.path.get_mut();
                // A warm path never exists on a shared tree: the shared engine
                // clears the cache on entry and records nothing, so this bypass
                // is structurally cold there (AGENTS.md §2.1.5); the assert is
                // the tripwire, not the guard.
                if path.prefix == prefix {
                    self.alloc.assert_bracketed();
                    if let Some(mut leaf_ptr) = core::ptr::NonNull::new(path.leaf) {
                        let d = (key & 0xFF) as u8;
                        // SAFETY: path holds valid live LeafBitmap1 pointer.
                        let leaf = unsafe { leaf_ptr.as_mut() };
                        if leaf.bitmap.set(d) {
                            path.pending_pop += 1;
                            path.terminal_pop += 1;
                            debug_assert!(!path.edges[0].is_null());
                            // SAFETY: keep terminal edge pop0 up to date. The warm path is
                            // armed only where `edges[0]` is set beside `prefix`,
                            // `leaf`/`leaf1` and `depth` (mutate_map.rs:742, 821, 860, 922);
                            // `clear()` resets `prefix` to `u64::MAX`, which matches no
                            // `key >> 8`, so a cleared path never reaches here.
                            unsafe {
                                core::ptr::NonNull::new_unchecked(path.edges[0])
                                    .as_mut()
                                    .set_pop0(1, (path.terminal_pop - 1) as u64);
                            }
                            if path.terminal_pop == 256 {
                                // SAFETY: terminal edge is valid and rewritten to FullExpanse.
                                unsafe {
                                    path.flush();
                                    let ptr = core::ptr::NonNull::new(leaf);
                                    self.alloc.free_node(ptr.expect("leaf ptr"));
                                    debug_assert!(!path.edges[0].is_null());
                                    // SAFETY: the warm path is armed only where `edges[0]` is set beside
                                    // `prefix`, `leaf`/`leaf1` and `depth` (mutate_map.rs:742, 821, 860,
                                    // 922); `clear()` resets `prefix` to `u64::MAX`, which matches no
                                    // `key >> 8`, so a cleared path never reaches here.
                                    let terminal_edge =
                                        core::ptr::NonNull::new_unchecked(path.edges[0]).as_mut();
                                    *terminal_edge = Edge::NULL;
                                    terminal_edge
                                        .set_tag(crate::types::EdgeType::FullExpanse.as_u8());
                                    terminal_edge.set_pop0(1, 255);
                                    path.clear();
                                }
                            }
                            self.tree_pop += 1;
                            return true;
                        } else {
                            return false;
                        }
                    } else if let Some(leaf1_ptr) = core::ptr::NonNull::new(path.leaf1) {
                        let d = (key & 0xFF) as u8;
                        let cur_pop = path.terminal_pop as usize;
                        let leaf1 = leaf1_ptr.as_ptr();
                        // SAFETY: cur_pop >= 1 when leaf1 is active, so cur_pop - 1 is in bounds.
                        let last = unsafe { *leaf1.add(cur_pop - 1) };
                        if d > last {
                            if cur_pop < crate::mutate::LEAF1_CAP
                                && crate::leaf::cap_class(cur_pop + 1)
                                    == crate::leaf::cap_class(cur_pop)
                            {
                                // SAFETY: spare class capacity in the live Leaf1 allocation.
                                unsafe {
                                    *leaf1.add(cur_pop) = d;
                                    debug_assert!(!path.edges[0].is_null());
                                    // SAFETY: the warm path is armed only where `edges[0]` is set beside
                                    // `prefix`, `leaf`/`leaf1` and `depth` (mutate_map.rs:742, 821, 860,
                                    // 922); `clear()` resets `prefix` to `u64::MAX`, which matches no
                                    // `key >> 8`, so a cleared path never reaches here.
                                    core::ptr::NonNull::new_unchecked(path.edges[0])
                                        .as_mut()
                                        .set_pop0(1, cur_pop as u64);
                                }
                                path.terminal_pop += 1;
                                path.pending_pop += 1;
                                self.tree_pop += 1;
                                return true;
                            }
                        } else if d == last {
                            return false;
                        }
                    }
                }
                path.clear();
                // One OCC check per operation, where the runtime dispatch
                // always sat; the shared monomorph brackets every store by the
                // node that holds it and bumps the population atomically.
                by_mode!(
                    self.alloc,
                    tree_insert(&self.alloc, &mut self.tree_pop, path, top, key)
                )
            }
        }
    }

    /// [`Self::insert_inner`] for a shared set: the stores into a live root
    /// leaf are atomic words (`bits::shared_word`). A copy of the
    /// plain body, not a generic one: making the plain body generic over the
    /// access mode changed the plain callers' register allocation (#1086).
    #[cfg(feature = "std")]
    #[inline(always)]
    fn insert_inner_shared(&mut self, key: Key) -> bool {
        match &mut self.root {
            Root::Empty => {
                let keys = self.alloc.alloc_bytes(root_leaf_size(1));
                // SAFETY: fresh 8-byte allocation, cache-line aligned.
                unsafe { keys.as_ptr().cast::<u64>().write(key) };
                self.root = Root::Leaf { keys, pop: 1 };
                true
            }
            Root::Leaf { keys, pop } => {
                let (keys, pop) = (*keys, *pop);
                // SAFETY: root leaf holds `pop` keys.
                let slice =
                    unsafe { core::slice::from_raw_parts(keys.as_ptr().cast::<u64>(), pop) };
                let at = if pop > 0 {
                    // SAFETY: pop > 0 guarantees slot pop - 1 is in-bounds.
                    let last = unsafe { *keys.as_ptr().cast::<u64>().add(pop - 1) };
                    if key > last {
                        pop
                    } else if key == last {
                        return false;
                    } else {
                        let Err(at) = slice.binary_search(&key) else {
                            return false;
                        };
                        at
                    }
                } else {
                    0
                };
                if pop < ROOT_LEAF_CAP {
                    if root_leaf_size(pop + 1) == root_leaf_size(pop) {
                        // Spare class capacity: shift in place, no
                        // allocation. Without this every insert into a
                        // small array — i.e. every array a C caller keeps
                        // under 32 entries — paid a malloc, a full copy
                        // and a free (issue #1).
                        // SAFETY: the allocation holds the same class of
                        // slots for `pop + 1` as for `pop`.
                        unsafe {
                            let base = keys.as_ptr().cast::<u64>();
                            shared_word::shift_up::<true>(base, at, pop - at);
                            shared_word::store::<true>(base.add(at), key);
                        }
                        self.root = Root::Leaf { keys, pop: pop + 1 };
                        return true;
                    }
                    let new = self.alloc.alloc_bytes(root_leaf_size(pop + 1));
                    // SAFETY: copy `pop` keys around the insertion point
                    // into the fresh (pop + 1)-slot allocation.
                    unsafe {
                        let dst = new.as_ptr().cast::<u64>();
                        dst.copy_from_nonoverlapping(slice.as_ptr(), at);
                        dst.add(at).write(key);
                        dst.add(at + 1)
                            .copy_from_nonoverlapping(slice.as_ptr().add(at), pop - at);
                        self.alloc.free_bytes(keys, root_leaf_size(pop));
                    }
                    self.root = Root::Leaf {
                        keys: new,
                        pop: pop + 1,
                    };
                } else {
                    // Root leaf overflow: build the level-8 trie. The build
                    // is private until `self.root` is set; on a shared tree
                    // the wrapper holds the tree bracket for this root-state
                    // change (`sync::Shared::write_root_covered`) and the
                    // shared engine builds under a scratch word — never the
                    // tree word (a nested `begin` would make it even
                    // mid-write), never a node's own (an upgrade inside the
                    // build marks that node obsolete, which needs it even).
                    let top = by_mode!(
                        self.alloc,
                        promote_leaf(&self.alloc, slice, key, self.path.get_mut())
                    );
                    // SAFETY: old root leaf no longer referenced.
                    unsafe { self.alloc.free_bytes(keys, root_leaf_size(pop)) };
                    self.tree_pop = pop as u64 + 1;
                    self.root = Root::Tree { top };
                }
                true
            }
            Root::Tree { top } => {
                let prefix = key >> 8;
                let path = self.path.get_mut();
                // A warm path never exists on a shared tree: the shared engine
                // clears the cache on entry and records nothing, so this bypass
                // is structurally cold there (AGENTS.md §2.1.5); the assert is
                // the tripwire, not the guard.
                if path.prefix == prefix {
                    self.alloc.assert_bracketed();
                    if let Some(mut leaf_ptr) = core::ptr::NonNull::new(path.leaf) {
                        let d = (key & 0xFF) as u8;
                        // SAFETY: path holds valid live LeafBitmap1 pointer.
                        let leaf = unsafe { leaf_ptr.as_mut() };
                        if leaf.bitmap.set(d) {
                            path.pending_pop += 1;
                            path.terminal_pop += 1;
                            debug_assert!(!path.edges[0].is_null());
                            // SAFETY: keep terminal edge pop0 up to date. The warm path is
                            // armed only where `edges[0]` is set beside `prefix`,
                            // `leaf`/`leaf1` and `depth` (mutate_map.rs:742, 821, 860, 922);
                            // `clear()` resets `prefix` to `u64::MAX`, which matches no
                            // `key >> 8`, so a cleared path never reaches here.
                            unsafe {
                                core::ptr::NonNull::new_unchecked(path.edges[0])
                                    .as_mut()
                                    .set_pop0(1, (path.terminal_pop - 1) as u64);
                            }
                            if path.terminal_pop == 256 {
                                // SAFETY: terminal edge is valid and rewritten to FullExpanse.
                                unsafe {
                                    path.flush();
                                    let ptr = core::ptr::NonNull::new(leaf);
                                    self.alloc.free_node(ptr.expect("leaf ptr"));
                                    debug_assert!(!path.edges[0].is_null());
                                    // SAFETY: the warm path is armed only where `edges[0]` is set beside
                                    // `prefix`, `leaf`/`leaf1` and `depth` (mutate_map.rs:742, 821, 860,
                                    // 922); `clear()` resets `prefix` to `u64::MAX`, which matches no
                                    // `key >> 8`, so a cleared path never reaches here.
                                    let terminal_edge =
                                        core::ptr::NonNull::new_unchecked(path.edges[0]).as_mut();
                                    *terminal_edge = Edge::NULL;
                                    terminal_edge
                                        .set_tag(crate::types::EdgeType::FullExpanse.as_u8());
                                    terminal_edge.set_pop0(1, 255);
                                    path.clear();
                                }
                            }
                            self.tree_pop += 1;
                            return true;
                        } else {
                            return false;
                        }
                    } else if let Some(leaf1_ptr) = core::ptr::NonNull::new(path.leaf1) {
                        let d = (key & 0xFF) as u8;
                        let cur_pop = path.terminal_pop as usize;
                        let leaf1 = leaf1_ptr.as_ptr();
                        // SAFETY: cur_pop >= 1 when leaf1 is active, so cur_pop - 1 is in bounds.
                        let last = unsafe { *leaf1.add(cur_pop - 1) };
                        if d > last {
                            if cur_pop < crate::mutate::LEAF1_CAP
                                && crate::leaf::cap_class(cur_pop + 1)
                                    == crate::leaf::cap_class(cur_pop)
                            {
                                // SAFETY: spare class capacity in the live Leaf1 allocation.
                                unsafe {
                                    *leaf1.add(cur_pop) = d;
                                    debug_assert!(!path.edges[0].is_null());
                                    // SAFETY: the warm path is armed only where `edges[0]` is set beside
                                    // `prefix`, `leaf`/`leaf1` and `depth` (mutate_map.rs:742, 821, 860,
                                    // 922); `clear()` resets `prefix` to `u64::MAX`, which matches no
                                    // `key >> 8`, so a cleared path never reaches here.
                                    core::ptr::NonNull::new_unchecked(path.edges[0])
                                        .as_mut()
                                        .set_pop0(1, cur_pop as u64);
                                }
                                path.terminal_pop += 1;
                                path.pending_pop += 1;
                                self.tree_pop += 1;
                                return true;
                            }
                        } else if d == last {
                            return false;
                        }
                    }
                }
                path.clear();
                // One OCC check per operation, where the runtime dispatch
                // always sat; the shared monomorph brackets every store by the
                // node that holds it and bumps the population atomically.
                by_mode!(
                    self.alloc,
                    tree_insert(&self.alloc, &mut self.tree_pop, path, top, key)
                )
            }
        }
    }

    #[inline(always)]
    fn insert_inner_plain(&mut self, key: Key) -> bool {
        if let Root::Tree { .. } = self.root {
            return self.insert_tree::<false>(key);
        }
        // SAFETY: the root was just tested not to be a tree.
        unsafe { self.insert_root_leaf(key) }
    }

    /// The empty and root-leaf arms of [`Self::insert_inner_plain`].
    ///
    /// # Safety
    ///
    /// The root is not a tree. The arms then match on two states, where a
    /// test of the mode between the caller's test and this one would
    /// otherwise make the match test for a tree again (#1191).
    #[inline(always)]
    unsafe fn insert_root_leaf(&mut self, key: Key) -> bool {
        match &mut self.root {
            Root::Empty => {
                let keys = self.alloc.alloc_bytes_plain(root_leaf_size(1));
                // SAFETY: fresh 8-byte allocation, cache-line aligned.
                unsafe { keys.as_ptr().cast::<u64>().write(key) };
                self.root = Root::Leaf { keys, pop: 1 };
                true
            }
            Root::Leaf { keys, pop } => {
                let (keys, pop) = (*keys, *pop);
                // SAFETY: root leaf holds `pop` keys.
                let slice =
                    unsafe { core::slice::from_raw_parts(keys.as_ptr().cast::<u64>(), pop) };
                let at = if pop > 0 {
                    // SAFETY: pop > 0 guarantees slot pop - 1 is in-bounds.
                    let last = unsafe { *keys.as_ptr().cast::<u64>().add(pop - 1) };
                    if key > last {
                        pop
                    } else if key == last {
                        return false;
                    } else {
                        let Err(at) = slice.binary_search(&key) else {
                            return false;
                        };
                        at
                    }
                } else {
                    0
                };
                if pop < ROOT_LEAF_CAP {
                    if root_leaf_size(pop + 1) == root_leaf_size(pop) {
                        // Spare class capacity: shift in place, no
                        // allocation. Without this every insert into a
                        // small array — i.e. every array a C caller keeps
                        // under 32 entries — paid a malloc, a full copy
                        // and a free (issue #1).
                        // SAFETY: the allocation holds the same class of
                        // slots for `pop + 1` as for `pop`.
                        unsafe {
                            let base = keys.as_ptr().cast::<u64>();
                            core::ptr::copy(base.add(at), base.add(at + 1), pop - at);
                            base.add(at).write(key);
                        }
                        self.root = Root::Leaf { keys, pop: pop + 1 };
                        return true;
                    }
                    let new = self.alloc.alloc_bytes_plain(root_leaf_size(pop + 1));
                    // SAFETY: copy `pop` keys around the insertion point
                    // into the fresh (pop + 1)-slot allocation.
                    unsafe {
                        let dst = new.as_ptr().cast::<u64>();
                        dst.copy_from_nonoverlapping(slice.as_ptr(), at);
                        dst.add(at).write(key);
                        dst.add(at + 1)
                            .copy_from_nonoverlapping(slice.as_ptr().add(at), pop - at);
                        self.alloc.free_bytes_plain(keys, root_leaf_size(pop));
                    }
                    self.root = Root::Leaf {
                        keys: new,
                        pop: pop + 1,
                    };
                } else {
                    let top =
                        promote_leaf::<false, false>(&self.alloc, slice, key, self.path.get_mut());
                    // SAFETY: old root leaf no longer referenced.
                    unsafe { self.alloc.free_bytes_plain(keys, root_leaf_size(pop)) };
                    self.tree_pop = pop as u64 + 1;
                    self.root = Root::Tree { top };
                }
                true
            }
            // SAFETY: the caller's contract.
            Root::Tree { .. } => unsafe { core::hint::unreachable_unchecked() },
        }
    }

    /// The tree arm of [`Self::insert_inner_plain`]. With `CHECK` (from
    /// [`Self::insert_checked`]), it tests the sharing mode where the shared
    /// body would do something else: after the warm path, which the shared
    /// engine never arms, and before the tree walk; and it frees through
    /// the allocator's dispatch, as [`Self::insert_inner`] does.
    #[inline(always)]
    fn insert_tree<const CHECK: bool>(&mut self, key: Key) -> bool {
        // Leaves for the shared body when `CHECK` and the set is shared.
        macro_rules! divert_if_shared {
            () => {
                #[cfg(feature = "std")]
                if CHECK && self.alloc.occ_enabled() {
                    return self.insert_deferred(key);
                }
            };
        }
        let Root::Tree { top } = &mut self.root else {
            unreachable!("insert_tree on a root that is not a tree")
        };
        let prefix = key >> 8;
        let path = self.path.get_mut();
        if path.prefix == prefix {
            self.alloc.assert_bracketed();
            if let Some(mut leaf_ptr) = core::ptr::NonNull::new(path.leaf) {
                let d = (key & 0xFF) as u8;
                // SAFETY: path holds valid live LeafBitmap1 pointer.
                let leaf = unsafe { leaf_ptr.as_mut() };
                if leaf.bitmap.set(d) {
                    path.pending_pop += 1;
                    path.terminal_pop += 1;
                    debug_assert!(!path.edges[0].is_null());
                    // SAFETY: keep terminal edge pop0 up to date. The warm path is
                    // armed only where `edges[0]` is set beside `prefix`,
                    // `leaf`/`leaf1` and `depth` (mutate_map.rs:742, 821, 860, 922);
                    // `clear()` resets `prefix` to `u64::MAX`, which matches no
                    // `key >> 8`, so a cleared path never reaches here.
                    unsafe {
                        core::ptr::NonNull::new_unchecked(path.edges[0])
                            .as_mut()
                            .set_pop0(1, (path.terminal_pop - 1) as u64);
                    }
                    if path.terminal_pop == 256 {
                        // SAFETY: terminal edge is valid and rewritten to FullExpanse.
                        unsafe {
                            path.flush();
                            let ptr = core::ptr::NonNull::new(leaf);
                            // `free_node` dispatches on the mode
                            // itself, as `insert_inner` frees here.
                            if CHECK {
                                self.alloc.free_node(ptr.expect("leaf ptr"));
                            } else {
                                self.alloc.free_node_plain(ptr.expect("leaf ptr"));
                            }
                            debug_assert!(!path.edges[0].is_null());
                            // SAFETY: the warm path is armed only where `edges[0]` is set beside
                            // `prefix`, `leaf`/`leaf1` and `depth` (mutate_map.rs:742, 821, 860,
                            // 922); `clear()` resets `prefix` to `u64::MAX`, which matches no
                            // `key >> 8`, so a cleared path never reaches here.
                            let terminal_edge =
                                core::ptr::NonNull::new_unchecked(path.edges[0]).as_mut();
                            *terminal_edge = Edge::NULL;
                            terminal_edge.set_tag(crate::types::EdgeType::FullExpanse.as_u8());
                            terminal_edge.set_pop0(1, 255);
                            path.clear();
                        }
                    }
                    self.tree_pop += 1;
                    return true;
                } else {
                    return false;
                }
            } else if let Some(leaf1_ptr) = core::ptr::NonNull::new(path.leaf1) {
                let d = (key & 0xFF) as u8;
                let cur_pop = path.terminal_pop as usize;
                let leaf1 = leaf1_ptr.as_ptr();
                // SAFETY: cur_pop >= 1 when leaf1 is active, so cur_pop - 1 is in bounds.
                let last = unsafe { *leaf1.add(cur_pop - 1) };
                if d > last {
                    if cur_pop < crate::mutate::LEAF1_CAP
                        && crate::leaf::cap_class(cur_pop + 1) == crate::leaf::cap_class(cur_pop)
                    {
                        // SAFETY: spare class capacity in the live Leaf1 allocation.
                        unsafe {
                            *leaf1.add(cur_pop) = d;
                            debug_assert!(!path.edges[0].is_null());
                            // SAFETY: the warm path is armed only where `edges[0]` is set beside
                            // `prefix`, `leaf`/`leaf1` and `depth` (mutate_map.rs:742, 821, 860,
                            // 922); `clear()` resets `prefix` to `u64::MAX`, which matches no
                            // `key >> 8`, so a cleared path never reaches here.
                            core::ptr::NonNull::new_unchecked(path.edges[0])
                                .as_mut()
                                .set_pop0(1, cur_pop as u64);
                        }
                        path.terminal_pop += 1;
                        path.pending_pop += 1;
                        self.tree_pop += 1;
                        return true;
                    }
                } else if d == last {
                    return false;
                }
            }
        }
        path.clear();
        divert_if_shared!();
        tree_insert::<false, false>(&self.alloc, &mut self.tree_pop, path, top, key)
    }

    /// Whether the root is a level-8 trie (#568 PR 3): on a shared tree the
    /// wrapper brackets a root-leaf-state operation with the tree word
    /// itself, since every store then is a root-state write, and leaves a
    /// tree-state operation to the engine's per-node brackets.
    #[inline(always)]
    #[cfg(feature = "std")]
    pub(crate) fn root_is_tree(&self) -> bool {
        matches!(self.root, Root::Tree { .. })
    }

    #[inline(always)]
    #[cfg(feature = "std")]
    pub(crate) unsafe fn root_top_ptr(&self) -> *mut Edge {
        match &self.root {
            Root::Tree { top } => (top as *const Edge).cast_mut(),
            _ => core::ptr::null_mut(),
        }
    }

    /// Phase 7 (occ): a by-value snapshot of the root state plus the
    /// allocation handle, for the validated concurrent read walk. The
    /// snapshot may be torn mid-mutation; `sync` validates before use.
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    pub(crate) fn occ_root(&self) -> (RootSnapshot, &NodeAlloc) {
        // A plain read of the root state that races a covered writer's
        // stores. The reader validates the tree word before acting on the
        // value, which makes it safe to discard, not the read race-free
        // (#1086, class 1).
        let snap = match &self.root {
            Root::Empty => RootSnapshot::Empty,
            Root::Leaf { keys, pop } => RootSnapshot::Leaf {
                ptr: keys.as_ptr(),
                pop: *pop,
            },
            Root::Tree { top } => RootSnapshot::Tree { top: *top },
        };
        (snap, &self.alloc)
    }

    /// Test helper: whether the inner allocator is deferred to a concurrent epoch collector.
    #[doc(hidden)]
    pub fn is_occ_enabled(&self) -> bool {
        self.alloc.occ_enabled()
    }

    /// Test helper: whether the inner allocator's engine covers the root.
    #[doc(hidden)]
    pub fn is_engine_covers_root(&self) -> bool {
        self.alloc.engine_covers_root()
    }

    /// Test helper: creates an `ExpanseSet` deferred to a fresh `Collector`,
    /// configured for OCC testing in either covering mode (`engine_covers_root`).
    #[cfg(all(feature = "std", target_pointer_width = "64"))]
    #[doc(hidden)]
    pub fn deferred_for_test(engine_covers_root: bool) -> crate::occ::DeferredTestTree<Self> {
        let word = core_alloc::boxed::Box::new(crate::occ::SeqVersion::new());
        let s = Self::new();
        let collector = std::sync::Arc::new(crate::occ::Collector::new());
        s.alloc.defer_to(std::sync::Arc::clone(&collector));
        // SAFETY: `word` is heap-pinned by the Box moved into DeferredTestTree with
        // `s`. The holder's fields are private and it has no `DerefMut`, so `s`
        // cannot leave it, and its field order drops `s` before `word`.
        unsafe { s.alloc.bind_tree_word(core::ptr::from_ref(&*word)) };
        if engine_covers_root {
            s.alloc.cover_root();
        } else {
            #[cfg(debug_assertions)]
            crate::alloc::bracket_stack::enter(core::ptr::without_provenance(usize::MAX));
        }
        crate::occ::DeferredTestTree::new(s, collector, word, engine_covers_root)
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn path_mut(&mut self) -> &mut crate::mutate::InsertPath {
        self.path.get_mut()
    }

    /// Removes `key`; returns `true` if it was present.
    ///
    /// The blocks a removal frees stay with the set for reuse, including
    /// after the last key is removed; call [`Self::shrink_to_fit`] (or
    /// [`Self::clear`]) to return them to the system allocator after a
    /// drain.
    #[inline(always)]
    pub fn remove(&mut self, key: Key) -> bool {
        // As `insert`: the plain body alone on an unshared set.
        #[cfg(feature = "std")]
        if self.alloc.occ_enabled() {
            return self.remove_deferred(key);
        }
        noting_root_rewrite!(self, t => t.remove_inner_plain(key))
    }

    /// [`Self::remove`] on a set whose allocator defers to a collector.
    #[cfg(feature = "std")]
    #[inline(never)]
    fn remove_deferred(&mut self, key: Key) -> bool {
        noting_root_rewrite!(self, t => t.remove_inner(key))
    }

    /// Single-threaded remove, bypassing OCC checks.
    #[doc(hidden)]
    #[inline(always)]
    pub fn remove_plain(&mut self, key: Key) -> bool {
        noting_root_rewrite!(self, t => t.remove_inner_plain(key))
    }

    /// [`Self::remove`] for the concurrent wrapper; as [`Self::insert_shared`].
    #[cfg(feature = "std")]
    #[inline(always)]
    pub(crate) fn remove_shared(&mut self, key: Key) -> bool {
        noting_root_rewrite!(self, t => t.remove_inner_shared(key))
    }

    #[cfg(feature = "std")]
    #[inline(always)]
    fn remove_inner(&mut self, key: Key) -> bool {
        self.path.get_mut().clear();
        match &mut self.root {
            Root::Empty => false,
            Root::Leaf { keys, pop } => {
                let (keys, pop) = (*keys, *pop);
                // SAFETY: root leaf holds `pop` keys.
                let slice =
                    unsafe { core::slice::from_raw_parts(keys.as_ptr().cast::<u64>(), pop) };
                let Ok(at) = slice.binary_search(&key) else {
                    return false;
                };
                if pop == 1 {
                    // SAFETY: last key removed; free the leaf.
                    unsafe { self.alloc.free_bytes(keys, root_leaf_size(1)) };
                    self.root = Root::Empty;
                } else if crate::leaf::cap_class(pop - 1) == crate::leaf::cap_class(pop) {
                    // Fast path: capacity class unchanged — shift surviving keys in-place.
                    // SAFETY: in-place shift inside class-sized buffer.
                    unsafe {
                        let ptr = keys.as_ptr().cast::<u64>();
                        core::ptr::copy(ptr.add(at + 1), ptr.add(at), pop - 1 - at);
                    }
                    self.root = Root::Leaf { keys, pop: pop - 1 };
                } else {
                    let new = self.alloc.alloc_bytes(root_leaf_size(pop - 1));
                    // SAFETY: copy the surviving keys into the smaller
                    // allocation.
                    unsafe {
                        let dst = new.as_ptr().cast::<u64>();
                        dst.copy_from_nonoverlapping(slice.as_ptr(), at);
                        dst.add(at)
                            .copy_from_nonoverlapping(slice.as_ptr().add(at + 1), pop - 1 - at);
                        self.alloc.free_bytes(keys, root_leaf_size(pop));
                    }
                    self.root = Root::Leaf {
                        keys: new,
                        pop: pop - 1,
                    };
                }
                true
            }
            Root::Tree { top } => {
                // One OCC check per operation, where the runtime dispatch
                // always sat (see `insert_inner`).
                let (removed, now) = by_mode!(
                    self.alloc,
                    tree_remove(&self.alloc, &mut self.tree_pop, top, key)
                );
                if removed {
                    if now == 0 {
                        debug_assert!(top.is_null());
                        // A root-state change: on a shared tree whose engine
                        // covers the root, the tree word brackets it (a no-op
                        // elsewhere; one load on this rare path).
                        crate::occ::tree_begin_if::<true>(&self.alloc);
                        self.root = Root::Empty;
                        crate::occ::tree_end_if::<true>(&self.alloc);
                    } else if now < ROOT_LEAF_CAP as u64 {
                        // Hysteresis: condense back to a root leaf one
                        // index below the promotion boundary (promote at
                        // CAP + 1, condense at CAP - 1; CAP is stable in
                        // both forms). A root-state change, as above.
                        crate::occ::tree_begin_if::<true>(&self.alloc);
                        by_mode!(self.alloc, 1 self.condense_to_root_leaf());
                        crate::occ::tree_end_if::<true>(&self.alloc);
                    }
                }
                removed
            }
        }
    }

    /// [`Self::remove_inner`] for a shared set; as
    /// [`Self::insert_inner_shared`].
    #[cfg(feature = "std")]
    #[inline(always)]
    fn remove_inner_shared(&mut self, key: Key) -> bool {
        self.path.get_mut().clear();
        match &mut self.root {
            Root::Empty => false,
            Root::Leaf { keys, pop } => {
                let (keys, pop) = (*keys, *pop);
                // SAFETY: root leaf holds `pop` keys.
                let slice =
                    unsafe { core::slice::from_raw_parts(keys.as_ptr().cast::<u64>(), pop) };
                let Ok(at) = slice.binary_search(&key) else {
                    return false;
                };
                if pop == 1 {
                    // SAFETY: last key removed; free the leaf.
                    unsafe { self.alloc.free_bytes(keys, root_leaf_size(1)) };
                    self.root = Root::Empty;
                } else if crate::leaf::cap_class(pop - 1) == crate::leaf::cap_class(pop) {
                    // Fast path: capacity class unchanged — shift surviving keys in-place.
                    // SAFETY: in-place shift inside class-sized buffer.
                    unsafe {
                        let ptr = keys.as_ptr().cast::<u64>();
                        shared_word::shift_down::<true>(ptr, at, pop - 1 - at);
                    }
                    self.root = Root::Leaf { keys, pop: pop - 1 };
                } else {
                    let new = self.alloc.alloc_bytes(root_leaf_size(pop - 1));
                    // SAFETY: copy the surviving keys into the smaller
                    // allocation.
                    unsafe {
                        let dst = new.as_ptr().cast::<u64>();
                        dst.copy_from_nonoverlapping(slice.as_ptr(), at);
                        dst.add(at)
                            .copy_from_nonoverlapping(slice.as_ptr().add(at + 1), pop - 1 - at);
                        self.alloc.free_bytes(keys, root_leaf_size(pop));
                    }
                    self.root = Root::Leaf {
                        keys: new,
                        pop: pop - 1,
                    };
                }
                true
            }
            Root::Tree { top } => {
                // One OCC check per operation, where the runtime dispatch
                // always sat (see `insert_inner`).
                let (removed, now) = by_mode!(
                    self.alloc,
                    tree_remove(&self.alloc, &mut self.tree_pop, top, key)
                );
                if removed {
                    if now == 0 {
                        debug_assert!(top.is_null());
                        // A root-state change: on a shared tree whose engine
                        // covers the root, the tree word brackets it (a no-op
                        // elsewhere; one load on this rare path).
                        crate::occ::tree_begin_if::<true>(&self.alloc);
                        self.root = Root::Empty;
                        crate::occ::tree_end_if::<true>(&self.alloc);
                    } else if now < ROOT_LEAF_CAP as u64 {
                        // Hysteresis: condense back to a root leaf one
                        // index below the promotion boundary (promote at
                        // CAP + 1, condense at CAP - 1; CAP is stable in
                        // both forms). A root-state change, as above.
                        crate::occ::tree_begin_if::<true>(&self.alloc);
                        by_mode!(self.alloc, 1 self.condense_to_root_leaf());
                        crate::occ::tree_end_if::<true>(&self.alloc);
                    }
                }
                removed
            }
        }
    }

    #[inline(always)]
    fn remove_inner_plain(&mut self, key: Key) -> bool {
        self.remove_inner_dispatch::<false, false>(key)
    }

    #[inline(always)]
    fn remove_inner_dispatch<const OCC: bool, const NESTED: bool>(&mut self, key: Key) -> bool {
        self.path.get_mut().clear();
        match &mut self.root {
            Root::Empty => false,
            Root::Leaf { keys, pop } => {
                let (keys, pop) = (*keys, *pop);
                // SAFETY: root leaf holds `pop` keys.
                let slice =
                    unsafe { core::slice::from_raw_parts(keys.as_ptr().cast::<u64>(), pop) };
                let Ok(at) = slice.binary_search(&key) else {
                    return false;
                };
                if pop == 1 {
                    // SAFETY: last key removed; free the leaf.
                    unsafe {
                        self.alloc
                            .free_bytes_dispatch::<OCC>(keys, root_leaf_size(1))
                    };
                    self.root = Root::Empty;
                } else if crate::leaf::cap_class(pop - 1) == crate::leaf::cap_class(pop) {
                    // Fast path: capacity class unchanged — shift surviving keys in-place.
                    // SAFETY: in-place shift inside class-sized buffer.
                    unsafe {
                        let ptr = keys.as_ptr().cast::<u64>();
                        core::ptr::copy(ptr.add(at + 1), ptr.add(at), pop - 1 - at);
                    }
                    self.root = Root::Leaf { keys, pop: pop - 1 };
                } else {
                    let new = self
                        .alloc
                        .alloc_bytes_dispatch::<OCC>(root_leaf_size(pop - 1));
                    // SAFETY: copy the surviving keys into the smaller
                    // allocation.
                    unsafe {
                        let dst = new.as_ptr().cast::<u64>();
                        dst.copy_from_nonoverlapping(slice.as_ptr(), at);
                        dst.add(at)
                            .copy_from_nonoverlapping(slice.as_ptr().add(at + 1), pop - 1 - at);
                        self.alloc
                            .free_bytes_dispatch::<OCC>(keys, root_leaf_size(pop));
                    }
                    self.root = Root::Leaf {
                        keys: new,
                        pop: pop - 1,
                    };
                }
                true
            }
            Root::Tree { top } => {
                // One OCC check per operation, where the runtime dispatch
                // always sat (see `insert_inner`).
                let (removed, now) =
                    tree_remove::<OCC, NESTED>(&self.alloc, &mut self.tree_pop, top, key);
                if removed {
                    if now == 0 {
                        debug_assert!(top.is_null());
                        // A root-state change: on a shared tree whose engine
                        // covers the root, the tree word brackets it (a no-op
                        // elsewhere; one load on this rare path).
                        crate::occ::tree_begin_if::<OCC>(&self.alloc);
                        self.root = Root::Empty;
                        crate::occ::tree_end_if::<OCC>(&self.alloc);
                    } else if now < ROOT_LEAF_CAP as u64 {
                        // Hysteresis: condense back to a root leaf one
                        // index below the promotion boundary (promote at
                        // CAP + 1, condense at CAP - 1; CAP is stable in
                        // both forms). A root-state change, as above.
                        crate::occ::tree_begin_if::<OCC>(&self.alloc);
                        self.condense_to_root_leaf::<OCC>();
                        crate::occ::tree_end_if::<OCC>(&self.alloc);
                    }
                }
                removed
            }
        }
    }

    /// Removes every key, and returns the blocks the set's allocator kept
    /// for reuse to the system allocator, so the set holds what a new one
    /// does ([`Self::mem_held`] is 0). It keeps no capacity: a set refilled
    /// after `clear` starts cold. Not on a set shared through a concurrent
    /// wrapper, whose blocks belong to its collector.
    pub fn clear(&mut self) {
        self.clear_entries();
        self.alloc.release_free();
    }

    /// [`Self::clear`] without the release, for `Drop`, where a release
    /// would only walk the blocks the allocator's own `Drop` frees.
    fn clear_entries(&mut self) {
        by_mode!(self.alloc, 1 self.clear_dispatch());
        debug_assert_eq!(self.alloc.bytes_in_use(), 0);
    }

    /// Single-threaded clear, bypassing OCC checks. Unlike [`Self::clear`]
    /// it keeps the allocator's freed blocks: the C ABI's `*FreeArray`
    /// drops the tree straight after, which returns them anyway.
    #[doc(hidden)]
    #[inline(always)]
    pub fn clear_plain(&mut self) {
        self.clear_dispatch::<false>();
        debug_assert_eq!(self.alloc.bytes_in_use(), 0);
    }

    #[inline(always)]
    fn clear_dispatch<const OCC: bool>(&mut self) {
        self.path.get_mut().clear();
        match &mut self.root {
            Root::Empty => {}
            Root::Leaf { keys, pop } => {
                // SAFETY: freeing the root leaf exactly once.
                unsafe {
                    self.alloc
                        .free_bytes_dispatch::<OCC>(*keys, root_leaf_size(*pop))
                };
            }
            Root::Tree { top, .. } => {
                // SAFETY: freeing the whole owned trie exactly once.
                unsafe { mutate::free_subtree::<OCC, false>(&self.alloc, top) };
            }
        }
        self.root = Root::Empty;
    }

    /// Walks the whole structure, panicking on any violated invariant
    /// (`docs/TESTING.md`, "Structural invariant validator"). Debug/test
    /// aid; cost is a full tree walk.
    pub fn validate(&self) {
        if let Err(err) = self.validate_defensive() {
            panic!("{err}");
        }
    }

    /// Defensive trie structure validator that does not panic.
    ///
    /// Returns `Ok(())` if the trie invariants are fully met, or `Err(reason)`
    /// indicating what structural corruption was detected.
    pub fn validate_defensive(&self) -> Result<(), String> {
        match &self.root {
            Root::Empty => Ok(()),
            Root::Leaf { pop, .. } => {
                if *pop < 1 || *pop > ROOT_LEAF_CAP {
                    return Err(format!("root leaf pop {pop} out of range"));
                }
                let keys = self.root_leaf_keys();
                if !keys.windows(2).all(|w| w[0] < w[1]) {
                    return Err("root leaf keys unsorted".into());
                }
                Ok(())
            }
            Root::Tree { top } => {
                if top.is_null() {
                    return Err("tree root with null top".into());
                }
                self.flush_path();
                let mut stats = ExpanseStats::default();
                let counted =
                    crate::validate::expanse_validate_and_stats::<false>(top, 8, &mut stats, 0)?;
                let pop = self.tree_pop;
                if counted != pop {
                    return Err(format!(
                        "total population {pop} disagrees with tree {counted}"
                    ));
                }
                Ok(())
            }
        }
    }

    /// Gathers structural statistics of the trie.
    #[must_use]
    pub fn stats(&self) -> ExpanseStats {
        let mut stats = ExpanseStats::default();
        match &self.root {
            Root::Empty => {}
            Root::Leaf { pop, .. } => {
                stats.depth_histogram[0] = 1;
                stats.leaf_pop_histogram[*pop] = 1;
                stats.node_counts.leaf_linear = 1;
                stats.leaf_depth_histogram[0] = 1;
                stats.node_bytes.leaf_linear =
                    crate::alloc::accounted_size(root_leaf_size(*pop), crate::types::RAW_ALIGN);
            }
            Root::Tree { top, .. } => {
                self.flush_path();
                let _ = crate::validate::expanse_validate_and_stats::<false>(top, 8, &mut stats, 0);
            }
        }
        stats
    }

    /// Decomposes [`Self::mem_used`] into allocation shapes and, given a
    /// rule, the branches a low-cardinality leaf form would absorb. A
    /// diagnostic for layout studies (feature `layout-census`, Refs #1257);
    /// not a stability surface.
    #[cfg(feature = "layout-census")]
    #[must_use]
    pub fn layout_census(
        &self,
        rule: Option<crate::census::MergeRule>,
    ) -> crate::census::LayoutCensus {
        let mut c = crate::census::LayoutCensus::default();
        match &self.root {
            Root::Empty => {}
            Root::Leaf { pop, .. } => crate::census::root_leaf(&mut c, *pop, root_leaf_size(*pop)),
            Root::Tree { top, .. } => {
                self.flush_path();
                // SAFETY: the live top edge of a set-flavor tree; `&self`
                // rules out a concurrent writer on an unshared set.
                unsafe { crate::census::tree::<false>(&mut c, top, rule) };
            }
        }
        c
    }
}

impl ExpanseSet {
    /// Smallest key in the set.
    #[must_use]
    pub fn first(&self) -> Option<u64> {
        self.next_at_or_after(0)
    }

    /// Largest key in the set.
    #[must_use]
    pub fn last(&self) -> Option<u64> {
        self.prev_at_or_before(u64::MAX)
    }

    /// Smallest key `>= key` (compat: `Judy1First`).
    #[must_use]
    pub fn next_at_or_after(&self, key: Key) -> Option<u64> {
        match &self.root {
            Root::Empty => None,
            Root::Leaf { .. } => {
                let keys = self.root_leaf_keys();
                keys.get(keys.partition_point(|&k| k < key)).copied()
            }
            Root::Tree { top, .. } => {
                // SAFETY: trie maintained/owned by this set's engine.
                unsafe { crate::nav::next::<false>(top, key, 8) }.map(|e| e.0)
            }
        }
    }

    /// Smallest key `> key` (compat: `Judy1Next`).
    #[must_use]
    pub fn next_after(&self, key: Key) -> Option<u64> {
        let key = key.checked_add(1)?;
        // A tree first: it falls through to the walk on the target's path.
        if let Root::Tree { top, .. } = &self.root {
            // SAFETY: top is the live root edge of this set's tree.
            return unsafe { crate::nav::next_key_entry(&raw const *top, key) };
        }
        self.next_at_or_after(key)
    }

    /// Largest key `<= key` (compat: `Judy1Last`).
    #[must_use]
    pub fn prev_at_or_before(&self, key: Key) -> Option<u64> {
        match &self.root {
            Root::Empty => None,
            Root::Leaf { .. } => {
                let keys = self.root_leaf_keys();
                let i = keys.partition_point(|&k| k <= key).checked_sub(1)?;
                Some(keys[i])
            }
            Root::Tree { top, .. } => {
                // SAFETY: trie maintained/owned by this set's engine.
                unsafe { crate::nav::prev::<false>(top, key, 8) }.map(|e| e.0)
            }
        }
    }

    /// Largest key `< key` (compat: `Judy1Prev`).
    #[must_use]
    pub fn prev_before(&self, key: Key) -> Option<u64> {
        self.prev_at_or_before(key.checked_sub(1)?)
    }

    /// Number of keys strictly below `key` (rank).
    #[must_use]
    pub fn count_below(&self, key: Key) -> u64 {
        self.flush_path();
        match &self.root {
            Root::Empty => 0,
            Root::Leaf { .. } => self.root_leaf_keys().partition_point(|&k| k < key) as u64,
            // SAFETY: trie maintained/owned by this set's engine.
            Root::Tree { top, .. } => unsafe {
                crate::nav::count_below::<false>(top, key, 8, self.tree_pop)
            },
        }
    }

    /// Number of keys in the inclusive range (compat: `Judy1Count`).
    #[must_use]
    pub fn count_range(&self, range: core::ops::RangeInclusive<u64>) -> u64 {
        let (a, b) = (*range.start(), *range.end());
        if a > b {
            return 0;
        }
        self.flush_path();
        match &self.root {
            Root::Empty => 0,
            Root::Leaf { .. } => {
                let keys = self.root_leaf_keys();
                (keys.partition_point(|&k| k <= b) - keys.partition_point(|&k| k < a)) as u64
            }
            // SAFETY: trie maintained/owned by this set's engine.
            Root::Tree { top, .. } => unsafe {
                crate::nav::count_range::<false>(top, a, b, 8, self.tree_pop)
            },
        }
    }

    /// Smallest absent key `>= from`, reading at most `steps` present keys
    /// or in-leaf runs (compat: `Judy1FirstEmpty`). `Ok(None)` means every
    /// key from `from` through `u64::MAX` is present; `Err(resume)` means
    /// the budget ran out with `from..resume` all present.
    ///
    /// The `libexpanse` `Judy*Empty` shim's search; not a stable API.
    #[doc(hidden)]
    #[inline(always)]
    pub fn first_absent_within(&self, from: Key, steps: usize) -> Result<Option<Key>, Key> {
        let found = match &self.root {
            // SAFETY: trie maintained/owned by this set's engine.
            Root::Tree { top, .. } => unsafe { Self::tree_gap::<true>(top, from, steps) },
            _ => self.untreed_gap::<true>(from, steps),
        };
        Self::gap_result(found)
    }

    /// Largest absent key `<= upto` (compat: `Judy1LastEmpty`; mirror of
    /// [`first_absent_within`](Self::first_absent_within)).
    ///
    /// The `libexpanse` `Judy*Empty` shim's search; not a stable API.
    #[doc(hidden)]
    #[inline(always)]
    pub fn last_absent_within(&self, upto: Key, steps: usize) -> Result<Option<Key>, Key> {
        let found = match &self.root {
            // SAFETY: trie maintained/owned by this set's engine.
            Root::Tree { top, .. } => unsafe { Self::tree_gap::<false>(top, upto, steps) },
            _ => self.untreed_gap::<false>(upto, steps),
        };
        Self::gap_result(found)
    }

    /// The tree half of [`first_absent_within`](Self::first_absent_within)
    /// (`FWD`) and [`last_absent_within`](Self::last_absent_within): one
    /// descent that reads only the path to `start` and the children next to
    /// it, a terminal read being one of the `steps`.
    ///
    /// # Safety
    ///
    /// `top` is this set's live level-8 root edge.
    #[inline(always)]
    unsafe fn tree_gap<const FWD: bool>(top: &Edge, start: Key, steps: usize) -> crate::gap::Gap {
        let mut budget = steps;
        // SAFETY: forwarded contract.
        unsafe { crate::gap::gap::<FWD>(top, start, 8, &mut budget) }
    }

    /// The root-leaf and empty half of the same search, by the ordered
    /// cursor. Out of line, so the tree half inlines into its caller without
    /// the cursor. It answers in [`Gap`](crate::gap::Gap) form, which the
    /// x86-64 build returns in registers where it returns the `Result`
    /// through memory, so both halves hand their answer over without a
    /// stack round trip.
    #[inline(never)]
    fn untreed_gap<const FWD: bool>(&self, start: Key, steps: usize) -> crate::gap::Gap {
        let found = if FWD {
            self.range_fwd_raw(start).first_gap(start, steps)
        } else {
            self.range_rev_raw(start).last_gap(start, steps)
        };
        match found {
            Ok(Some(k)) => crate::gap::Gap::At(k),
            Ok(None) => crate::gap::Gap::Full,
            Err(k) => crate::gap::Gap::Budget(k),
        }
    }

    /// A search outcome in the `*_absent_within` form.
    #[inline(always)]
    fn gap_result(found: crate::gap::Gap) -> Result<Option<Key>, Key> {
        match found {
            crate::gap::Gap::At(k) => Ok(Some(k)),
            crate::gap::Gap::Full => Ok(None),
            crate::gap::Gap::Budget(k) => Err(k),
        }
    }

    /// The key with `n` keys below it — 0-based select (compat:
    /// `Judy1ByCount`, which is 1-based).
    #[must_use]
    pub fn by_count(&self, n: u64) -> Option<u64> {
        if n >= self.len() {
            return None;
        }
        self.flush_path();
        match &self.root {
            Root::Empty => None,
            Root::Leaf { .. } => self.root_leaf_keys().get(n as usize).copied(),
            Root::Tree { top, .. } => {
                // SAFETY: trie maintained/owned by this set's engine; n is
                // below the population, which `tree_pop` holds.
                Some(unsafe { crate::nav::by_count::<false>(top, n, 8, self.tree_pop) }.0)
            }
        }
    }

    /// Builds a forward (ascending) raw cursor over all keys.
    fn iter_fwd_raw(&self) -> crate::iter::RawIter<false> {
        match &self.root {
            Root::Empty => crate::iter::RawIter::new(),
            Root::Leaf { pop, .. } => {
                let keys_ptr = self.root_leaf_keys().as_ptr();
                crate::iter::RawIter::from_root_leaf(keys_ptr, core::ptr::null(), *pop)
            }
            // SAFETY: tree maintained by set engine per invariants.
            Root::Tree { top, .. } => unsafe { crate::iter::RawIter::from_tree(top) },
        }
    }

    /// Builds the forward-only run walker that
    /// [`SetIterBatched`](crate::iter_batch::SetIterBatched) refills from: the
    /// stack walk of [`iter_fwd_raw`](Self::iter_fwd_raw) plus in-place runs
    /// of single-key immediates (#1697, #1871).
    fn iter_runs_raw(&self) -> crate::iter_runs::RunIter<false> {
        match &self.root {
            Root::Empty => crate::iter_runs::RunIter::new(),
            Root::Leaf { pop, .. } => {
                let keys_ptr = self.root_leaf_keys().as_ptr();
                crate::iter_runs::RunIter::from_root_leaf(keys_ptr, core::ptr::null(), *pop)
            }
            // SAFETY: tree maintained by set engine per invariants.
            Root::Tree { top, .. } => unsafe { crate::iter_runs::RunIter::from_tree(top) },
        }
    }

    /// Builds a forward (ascending) raw cursor over keys `>= start`.
    fn range_fwd_raw(&self, start: Key) -> crate::iter::RawIter<false> {
        match &self.root {
            Root::Empty => crate::iter::RawIter::new(),
            Root::Leaf { pop, .. } => {
                let keys_ptr = self.root_leaf_keys().as_ptr();
                // SAFETY: root leaf contains valid keys array of length pop.
                unsafe {
                    crate::iter::RawIter::from_root_leaf_range(
                        keys_ptr,
                        core::ptr::null(),
                        *pop,
                        start,
                    )
                }
            }
            // SAFETY: tree maintained by set engine per invariants.
            Root::Tree { top, .. } => unsafe { crate::iter::RawIter::from_tree_range(top, start) },
        }
    }

    /// The trie root edge when the root is a level-8 trie, or `None` if flat leaf/empty.
    #[inline]
    pub(crate) fn root_tree_edge(&self) -> Option<Edge> {
        self.flush_path();
        match &self.root {
            Root::Tree { top, .. } => Some(*top),
            _ => None,
        }
    }

    /// The trie root edge for cursor seeks, or `Edge::NULL` when the root is a
    /// flat leaf / empty (cursor seeks then stay leaf-local).
    #[inline]
    fn cursor_top(&self) -> Edge {
        self.root_tree_edge().unwrap_or(Edge::NULL)
    }

    /// Creates a stateful forward [`SetCursor`](crate::cursor::SetCursor) for
    /// monotone skip-scans (WAND / block-max, merge-joins), positioned before
    /// the first key.
    ///
    /// Unlike the stateless [`next_at_or_after`](Self::next_at_or_after), which
    /// re-descends from the root on every call, the cursor keeps its descent
    /// path and re-descends only from the deepest ancestor whose expanse still
    /// covers the next target (issue #340; docs/ALGORITHMS.md §3.5).
    #[must_use]
    pub fn cursor(&self) -> crate::cursor::SetCursor<'_> {
        crate::cursor::SetCursor::new(self.iter_fwd_raw(), self.cursor_top())
    }

    /// Creates a [`SetCursor`](crate::cursor::SetCursor) positioned at the
    /// smallest key `>= start`.
    #[must_use]
    pub fn cursor_from(&self, start: Key) -> crate::cursor::SetCursor<'_> {
        crate::cursor::SetCursor::new(self.range_fwd_raw(start), self.cursor_top())
    }

    /// Ascending iterator over the keys.
    #[must_use]
    pub fn iter(&self) -> SetIter<'_> {
        SetIter {
            _set: core::marker::PhantomData,
            raw: self.iter_fwd_raw(),
        }
    }

    /// Ascending iterator over the keys that yields from an inline buffer of
    /// [`DEFAULT_BATCH`](crate::iter_batch::DEFAULT_BATCH) keys, refilled out
    /// of line (#1871, a candidate). Yields the same sequence as
    /// [`iter`](Self::iter).
    #[must_use]
    pub fn iter_batched(&self) -> crate::iter_batch::SetIterBatched<'_> {
        crate::iter_batch::SetIterBatched::new(self.iter_runs_raw())
    }

    /// [`iter_batched`](Self::iter_batched) with a batch of `N` keys.
    #[must_use]
    pub fn iter_batched_n<const N: usize>(&self) -> crate::iter_batch::SetIterBatched<'_, N> {
        crate::iter_batch::SetIterBatched::new(self.iter_runs_raw())
    }

    /// Returns an iterator over keys in the inclusive range `[start, end]`.
    #[must_use]
    pub fn range(&self, range: core::ops::RangeInclusive<Key>) -> SetRange<'_> {
        let (start, end) = (*range.start(), *range.end());
        let raw = if start > end {
            crate::iter::RawIter::new()
        } else {
            self.range_fwd_raw(start)
        };
        SetRange {
            _set: core::marker::PhantomData,
            raw,
            end,
        }
    }

    /// Builds a reverse (descending) raw cursor over all keys.
    fn iter_rev_raw(&self) -> crate::iter::RawIter<false> {
        match &self.root {
            Root::Empty => crate::iter::RawIter::new(),
            Root::Leaf { pop, .. } => {
                let keys_ptr = self.root_leaf_keys().as_ptr();
                crate::iter::RawIter::from_root_leaf_rev(keys_ptr, core::ptr::null(), *pop)
            }
            // SAFETY: tree maintained by set engine per invariants.
            Root::Tree { top, .. } => unsafe { crate::iter::RawIter::from_tree_rev(top) },
        }
    }

    /// Builds a reverse (descending) raw cursor over keys `<= end`.
    fn range_rev_raw(&self, end: Key) -> crate::iter::RawIter<false> {
        match &self.root {
            Root::Empty => crate::iter::RawIter::new(),
            Root::Leaf { pop, .. } => {
                let keys_ptr = self.root_leaf_keys().as_ptr();
                // SAFETY: root leaf contains valid keys array of length pop.
                unsafe {
                    crate::iter::RawIter::from_root_leaf_range_rev(
                        keys_ptr,
                        core::ptr::null(),
                        *pop,
                        end,
                    )
                }
            }
            // SAFETY: tree maintained by set engine per invariants.
            Root::Tree { top, .. } => unsafe {
                crate::iter::RawIter::from_tree_range_rev(top, end)
            },
        }
    }

    /// Descending (double-ended) iterator over the keys.
    #[must_use]
    pub fn iter_rev(&self) -> SetIterRev<'_> {
        SetIterRev {
            set: self,
            raw: self.iter_rev_raw(),
            front: None,
            lo: 0,
            hi: Key::MAX,
            done: self.is_empty(),
        }
    }

    /// Returns a descending (double-ended) iterator over keys in the inclusive
    /// range `[start, end]`.
    #[must_use]
    pub fn range_rev(&self, range: core::ops::RangeInclusive<Key>) -> SetRangeRev<'_> {
        let (start, end) = (*range.start(), *range.end());
        let (raw, done) = if start > end {
            (crate::iter::RawIter::new(), true)
        } else {
            (self.range_rev_raw(end), false)
        };
        SetRangeRev {
            set: self,
            raw,
            front: None,
            lo: start,
            hi: end,
            done,
        }
    }
}

/// Ascending key iterator over an [`ExpanseSet`].
///
/// Forward-only by design: the deterministic-Callgrind zero-regression gate
/// (`AGENTS.md` §5) forbids adding any per-element work to this hot path, so
/// reverse iteration lives on the dedicated [`SetIterRev`] / [`SetRangeRev`]
/// types (`iter_rev` / `range_rev`), which are themselves double-ended.
pub struct SetIter<'a> {
    _set: core::marker::PhantomData<&'a ExpanseSet>,
    raw: crate::iter::RawIter<false>,
}

impl Iterator for SetIter<'_> {
    type Item = u64;

    #[inline(always)]
    fn next(&mut self) -> Option<u64> {
        self.raw.next().map(|(k, _)| k)
    }
}

/// Ascending key iterator over a range in an [`ExpanseSet`].
pub struct SetRange<'a> {
    _set: core::marker::PhantomData<&'a ExpanseSet>,
    raw: crate::iter::RawIter<false>,
    end: Key,
}

impl Iterator for SetRange<'_> {
    type Item = u64;

    #[inline(always)]
    fn next(&mut self) -> Option<u64> {
        let (k, _) = self.raw.next()?;
        if k > self.end {
            return None;
        }
        Some(k)
    }
}

/// Double-ended key iterator over an [`ExpanseSet`], descending by default.
///
/// `next` streams descending from the largest key; `next_back` streams
/// ascending from the smallest. The two ends share an inclusive `[lo, hi]`
/// window so interleaved calls never cross: `next` lowers `hi`, `next_back`
/// raises `lo`. The ascending cursor is built lazily.
pub struct SetIterRev<'a> {
    set: &'a ExpanseSet,
    raw: crate::iter::RawIter<false>,
    front: Option<crate::iter::RawIter<false>>,
    lo: Key,
    hi: Key,
    done: bool,
}

impl Iterator for SetIterRev<'_> {
    type Item = u64;

    #[inline]
    fn next(&mut self) -> Option<u64> {
        if self.done {
            return None;
        }
        let (k, _) = self.raw.next_back()?;
        if k < self.lo {
            self.done = true;
            return None;
        }
        if k == self.lo {
            self.done = true;
        } else {
            self.hi = k - 1;
        }
        Some(k)
    }
}

impl DoubleEndedIterator for SetIterRev<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<u64> {
        if self.done {
            return None;
        }
        if self.front.is_none() {
            self.front = Some(self.set.iter_fwd_raw());
        }
        let (k, _) = self.front.as_mut().unwrap().next()?;
        if k > self.hi {
            self.done = true;
            return None;
        }
        if k == self.hi {
            self.done = true;
        } else {
            self.lo = k + 1;
        }
        Some(k)
    }
}

/// Double-ended key iterator over a range in an [`ExpanseSet`], descending by
/// default. See [`SetIterRev`] for the shared-window discipline.
pub struct SetRangeRev<'a> {
    set: &'a ExpanseSet,
    raw: crate::iter::RawIter<false>,
    front: Option<crate::iter::RawIter<false>>,
    lo: Key,
    hi: Key,
    done: bool,
}

impl Iterator for SetRangeRev<'_> {
    type Item = u64;

    #[inline]
    fn next(&mut self) -> Option<u64> {
        if self.done {
            return None;
        }
        let (k, _) = self.raw.next_back()?;
        if k < self.lo {
            self.done = true;
            return None;
        }
        if k == self.lo {
            self.done = true;
        } else {
            self.hi = k - 1;
        }
        Some(k)
    }
}

impl DoubleEndedIterator for SetRangeRev<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<u64> {
        if self.done {
            return None;
        }
        if self.front.is_none() {
            // At first `next_back`, `lo` still equals the original range start.
            self.front = Some(self.set.range_fwd_raw(self.lo));
        }
        let (k, _) = self.front.as_mut().unwrap().next()?;
        if k > self.hi {
            self.done = true;
            return None;
        }
        if k == self.hi {
            self.done = true;
        } else {
            self.lo = k + 1;
        }
        Some(k)
    }
}

impl<'a> IntoIterator for &'a ExpanseSet {
    type Item = u64;
    type IntoIter = SetIter<'a>;

    fn into_iter(self) -> SetIter<'a> {
        self.iter()
    }
}
/// Mutation of the OCC parity holder. Forwarded rather than reached through
/// `DerefMut`, which would let safe code move the tree away from the version
/// word its allocator points at (see [`crate::occ::DeferredTestTree`]).
#[cfg(all(feature = "std", target_pointer_width = "64"))]
#[doc(hidden)]
impl crate::occ::DeferredTestTree<ExpanseSet> {
    /// [`ExpanseSet::insert`] on the held tree.
    #[inline(always)]
    pub fn insert(&mut self, key: Key) -> bool {
        self.tree.insert(key)
    }

    /// [`ExpanseSet::remove`] on the held tree.
    #[inline(always)]
    pub fn remove(&mut self, key: Key) -> bool {
        self.tree.remove(key)
    }
}

/// A deep copy: a new set holding the same keys and sharing no node with
/// this one, so later writes to either are invisible to the other. This is
/// the supported way to keep a point-in-time snapshot of a set.
///
/// Built by [`ExpanseSet::from_sorted_iter`] over the set's own ascending
/// iteration: O(n) time, one full tree of memory, and a result never less
/// compact than the insert path's. Copying a root edge out of a set's
/// internals is *not* a snapshot (`docs/ARCHITECTURE.md`, "Snapshots").
impl Clone for ExpanseSet {
    fn clone(&self) -> Self {
        Self::from_sorted_iter(self.iter())
    }
}

impl FromIterator<Key> for ExpanseSet {
    fn from_iter<I: IntoIterator<Item = Key>>(iter: I) -> Self {
        let mut set = Self::new();
        set.extend(iter);
        set
    }
}

impl Extend<Key> for ExpanseSet {
    fn extend<I: IntoIterator<Item = Key>>(&mut self, iter: I) {
        for k in iter {
            self.insert(k);
        }
    }
}

impl ExpanseSet {
    /// Bulk-builds a set from an ascending iterator of keys, emitting the trie
    /// bottom-up in one pass (issue #348) rather than inserting key by key.
    ///
    /// The fast path expects **strictly ascending** input; equal adjacent keys
    /// are collapsed. Any out-of-order input is sorted and deduplicated first,
    /// so the result is always correct, but callers get the direct-emission
    /// speed only when the input is already sorted (e.g. a posting list, an
    /// image key stream, or the output of a set-algebra merge).
    ///
    /// The result is content-equivalent to the insert path's tree, canonical,
    /// and holds the same node census (`mem_used`) as a key-by-key build of the
    /// same keys in any order, so it composes with every later
    /// `insert`/`remove`/query unchanged.
    #[must_use]
    pub fn from_sorted_iter<I: IntoIterator<Item = Key>>(iter: I) -> Self {
        let mut keys: Vec<u64> = iter.into_iter().collect();
        // Fast path leaves an already-sorted, deduplicated stream untouched.
        if !keys.is_empty() {
            let sorted = keys.windows(2).all(|w| w[0] < w[1]);
            if !sorted {
                keys.sort_unstable();
                keys.dedup();
            }
        }
        Self::from_sorted_keys(keys)
    }

    fn from_sorted_keys_dispatch<const OCC: bool>(mut out: Self, keys: &[u64]) -> Self {
        debug_assert!(
            keys.windows(2).all(|w| w[0] < w[1]),
            "keys must be ascending"
        );
        let n = keys.len();
        if n == 0 {
            return out;
        }
        if n <= ROOT_LEAF_CAP {
            let leaf = out.alloc.alloc_bytes_dispatch::<OCC>(root_leaf_size(n));
            // SAFETY: `leaf` holds `n` u64 slots (class-sized); write each key.
            unsafe {
                let dst = leaf.as_ptr().cast::<u64>();
                for (i, &k) in keys.iter().enumerate() {
                    dst.add(i).write(k);
                }
            }
            out.root = Root::Leaf { keys: leaf, pop: n };
            return out;
        }
        // SAFETY: `keys` is sorted/distinct; `out.alloc` owns the built trie.
        let top = unsafe { crate::algebra_build::build_subtree::<OCC>(&out.alloc, keys, 8) };
        out.root = Root::Tree { top };
        out.tree_pop = n as u64;
        out
    }

    /// Builds a set from ascending distinct keys into a provided empty set,
    /// preserving any pre-configured allocator state (e.g. deferred collector
    /// binding and root cover).
    #[cfg(feature = "std")]
    pub(crate) fn from_sorted_keys_into(out: Self, keys: &[u64]) -> Self {
        if out.alloc.occ_enabled() {
            Self::from_sorted_keys_dispatch::<true>(out, keys)
        } else {
            Self::from_sorted_keys_dispatch::<false>(out, keys)
        }
    }

    /// Builds a set from a `Vec` of strictly ascending, distinct keys, choosing
    /// the root-leaf or trie representation by population exactly as the insert
    /// ladder would. Consumes the vector. Pure `<false>` instantiation with no runtime OCC branch.
    pub(crate) fn from_sorted_keys(keys: Vec<u64>) -> Self {
        Self::from_sorted_keys_dispatch::<false>(Self::new(), &keys)
    }
}

impl ExpanseSet {
    /// Rebuilds the flat sorted root leaf from a small tree (the shrink
    /// twin of the root-leaf → trie promotion).
    fn condense_to_root_leaf<const OCC: bool>(&mut self) {
        self.path.get_mut().clear();
        let Root::Tree { top } = &mut self.root else {
            unreachable!("condense outside tree state")
        };
        let n = self.tree_pop as usize;
        debug_assert!((1..ROOT_LEAF_CAP).contains(&n));
        let leaf = self.alloc.alloc_bytes_dispatch::<OCC>(root_leaf_size(n));
        let mut written = 0usize;
        let mut from = Some(0u64);
        // SAFETY: engine-maintained trie per this type's invariants.
        while let Some((k, _)) = from.and_then(|f| unsafe { crate::nav::next::<false>(top, f, 8) })
        {
            debug_assert!(written < n);
            // SAFETY: in-bounds write of the fresh n-key leaf.
            unsafe { leaf.as_ptr().cast::<u64>().add(written).write(k) };
            written += 1;
            from = k.checked_add(1);
        }
        debug_assert_eq!(written, n);
        // SAFETY: whole trie owned by this set; freed exactly once.
        unsafe { mutate::free_subtree::<OCC, false>(&self.alloc, top) };
        self.root = Root::Leaf { keys: leaf, pop: n };
    }
}

/// Counts the keys common to two ascending, deduplicated `u64` slices via a
/// lockstep merge (the small root-leaf intersection path).
fn sorted_intersection_count(a: &[u64], b: &[u64]) -> u64 {
    let (mut i, mut j) = (0usize, 0usize);
    let mut count = 0u64;
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            core::cmp::Ordering::Equal => {
                count += 1;
                i += 1;
                j += 1;
            }
            core::cmp::Ordering::Less => i += 1,
            core::cmp::Ordering::Greater => j += 1,
        }
    }
    count
}

/// Native set algebra (issue #339). The cardinality variants are computed
/// structurally over both tries (`crate::algebra`, `docs/ALGORITHMS.md`);
/// only [`Self::intersection_len`] walks the structure — the other three
/// cardinalities derive from it and the two populations, all `O(1)` given the
/// walk. The result-materializing variants merge the two ordered iterators.
impl ExpanseSet {
    /// Number of keys present in **both** sets (`|A ∩ B|`), computed by
    /// descending both tries in lockstep: whole subtrees absent on one side
    /// are skipped, whole subtrees under a full expanse are counted from the
    /// sibling's `pop0` in `O(1)`, and aligned bitmap leaves are `AND`-ed
    /// word-parallel with `popcnt`. No result is materialized.
    #[must_use]
    pub fn intersection_len(&self, other: &ExpanseSet) -> u64 {
        match (&self.root, &other.root) {
            (Root::Empty, _) | (_, Root::Empty) => 0,
            (Root::Leaf { .. }, Root::Leaf { .. }) => {
                sorted_intersection_count(self.root_leaf_keys(), other.root_leaf_keys())
            }
            (Root::Leaf { .. }, Root::Tree { .. }) => self
                .root_leaf_keys()
                .iter()
                .filter(|&&k| other.contains(k))
                .count() as u64,
            (Root::Tree { .. }, Root::Leaf { .. }) => other
                .root_leaf_keys()
                .iter()
                .filter(|&&k| self.contains(k))
                .count() as u64,
            (Root::Tree { top: ta, .. }, Root::Tree { top: tb, .. }) => {
                // Deferred ancestor pops must be settled before the walk reads
                // `pop0` (the full-expanse shortcut); both cursors are flushed
                // exactly as `validate`/`count_below` do.
                self.flush_path();
                other.flush_path();
                // Pass the smaller side second so the lockstep probes it first
                // and a sparse operand short-circuits each digit.
                let (big, small) = if self.len() >= other.len() {
                    (ta, tb)
                } else {
                    (tb, ta)
                };
                // SAFETY: both trees are live and maintained by the set engine,
                // rooted at level 8.
                unsafe { crate::algebra::intersection_len(big, small, 8) }
            }
        }
    }

    set_len_identities!(ExpanseSet, u64);

    /// The set of keys present in **both** sets (`A ∩ B`).
    #[must_use]
    pub fn intersection(&self, other: &ExpanseSet) -> ExpanseSet {
        self.materialize_op(other, crate::algebra_build::Op::And)
    }

    /// The set of keys present in **either** set (`A ∪ B`).
    #[must_use]
    pub fn union(&self, other: &ExpanseSet) -> ExpanseSet {
        self.materialize_op(other, crate::algebra_build::Op::Or)
    }

    /// The set of keys in `self` but not `other` (`A \ B`).
    #[must_use]
    pub fn difference(&self, other: &ExpanseSet) -> ExpanseSet {
        self.materialize_op(other, crate::algebra_build::Op::Diff)
    }

    /// The set of keys in exactly one of the two sets (`A △ B`).
    #[must_use]
    pub fn symmetric_difference(&self, other: &ExpanseSet) -> ExpanseSet {
        self.materialize_op(other, crate::algebra_build::Op::Xor)
    }

    /// Number of keys in the intersection of `sets` (`|⋂ S_i|`), without
    /// materializing the result (#610).
    #[must_use]
    pub fn intersection_len_many(sets: &[&ExpanseSet]) -> u64 {
        if sets.is_empty() {
            return 0;
        }
        if sets.len() == 1 {
            return sets[0].len();
        }
        if sets.len() == 2 {
            return sets[0].intersection_len(sets[1]);
        }
        for s in sets {
            if s.is_empty() {
                return 0;
            }
        }

        // Check if any set is a Root::Leaf
        if let Some(min_idx) = sets
            .iter()
            .enumerate()
            .filter(|(_, s)| matches!(s.root, Root::Leaf { .. }))
            .min_by_key(|(_, s)| s.len())
            .map(|(i, _)| i)
        {
            let driver = sets[min_idx];
            let keys = driver.root_leaf_keys();
            let mut count = 0u64;
            'key_loop: for &k in keys {
                for (i, s) in sets.iter().enumerate() {
                    if i == min_idx {
                        continue;
                    }
                    if !s.contains(k) {
                        continue 'key_loop;
                    }
                }
                count += 1;
            }
            return count;
        }

        // All sets are Root::Tree!
        for s in sets {
            s.flush_path();
        }
        let mut edges_buf: [crate::node::Edge; 16] = [crate::node::Edge::NULL; 16];
        let edges_vec: Vec<crate::node::Edge>;
        let edges: &[crate::node::Edge] = if sets.len() <= 16 {
            for (i, s) in sets.iter().enumerate() {
                match &s.root {
                    Root::Tree { top, .. } => edges_buf[i] = *top,
                    _ => unreachable!(),
                }
            }
            &edges_buf[..sets.len()]
        } else {
            edges_vec = sets
                .iter()
                .map(|s| match &s.root {
                    Root::Tree { top, .. } => *top,
                    _ => unreachable!(),
                })
                .collect();
            &edges_vec
        };

        // SAFETY: All trees are live and flushed, rooted at level 8.
        unsafe { crate::algebra::intersection_len_many(edges, 8) }
    }

    /// Number of keys in the union of `sets` (`|⋃ S_i|`), without
    /// materializing the result (#610).
    #[must_use]
    pub fn union_len_many(sets: &[&ExpanseSet]) -> u64 {
        if sets.is_empty() {
            return 0;
        }
        let active: Vec<&ExpanseSet> = sets.iter().copied().filter(|s| !s.is_empty()).collect();
        if active.is_empty() {
            return 0;
        }
        if active.len() == 1 {
            return active[0].len();
        }
        if active.len() == 2 {
            return active[0].union_len(active[1]);
        }

        // If any set is Root::Leaf, extract its keys and probe against remaining sets.
        for (i, s) in active.iter().enumerate() {
            if matches!(s.root, Root::Leaf { .. }) {
                let keys = s.root_leaf_keys();
                let remaining: Vec<&ExpanseSet> = active
                    .iter()
                    .enumerate()
                    .filter(|&(idx, _)| idx != i)
                    .map(|(_, &set)| set)
                    .collect();
                let mut solo_count = 0u64;
                for &k in keys {
                    let mut in_other = false;
                    for other in &remaining {
                        if other.contains(k) {
                            in_other = true;
                            break;
                        }
                    }
                    if !in_other {
                        solo_count += 1;
                    }
                }
                return solo_count + Self::union_len_many(&remaining);
            }
        }

        // All active sets are Root::Tree.
        for s in &active {
            s.flush_path();
        }
        let mut edges_buf: [crate::node::Edge; 16] = [crate::node::Edge::NULL; 16];
        let edges_vec: Vec<crate::node::Edge>;
        let edges: &[crate::node::Edge] = if active.len() <= 16 {
            for (i, s) in active.iter().enumerate() {
                match &s.root {
                    Root::Tree { top, .. } => edges_buf[i] = *top,
                    _ => unreachable!(),
                }
            }
            &edges_buf[..active.len()]
        } else {
            edges_vec = active
                .iter()
                .map(|s| match &s.root {
                    Root::Tree { top, .. } => *top,
                    _ => unreachable!(),
                })
                .collect();
            &edges_vec
        };

        // SAFETY: All trees are live and flushed, rooted at level 8.
        unsafe { crate::algebra::union_len_many(edges, 8) }
    }

    /// The set of keys present in **all** `sets` (`⋂ S_i`), built in a single
    /// pass with zero intermediate trie allocations (#610).
    #[must_use]
    pub fn intersection_many(sets: &[&ExpanseSet]) -> ExpanseSet {
        if sets.is_empty() {
            return ExpanseSet::new();
        }
        if sets.len() == 1 {
            return Self::from_sorted_iter(sets[0].iter());
        }
        if sets.len() == 2 {
            return sets[0].intersection(sets[1]);
        }
        for s in sets {
            if s.is_empty() {
                return ExpanseSet::new();
            }
        }
        if Self::intersection_len_many(sets) == 0 {
            return ExpanseSet::new();
        }

        let mut sorted: Vec<&ExpanseSet> = sets.to_vec();
        sorted.sort_by_key(|s| s.len());

        let driver = sorted[0];
        let others = &sorted[1..];

        let mut out_keys = Vec::new();
        let mut cur = driver.first();

        while let Some(candidate) = cur {
            let mut match_count = 1usize;
            let mut next_cand = candidate;
            for &other in others {
                match other.next_at_or_after(next_cand) {
                    Some(found) if found == next_cand => {
                        match_count += 1;
                    }
                    Some(found) => {
                        next_cand = found;
                        break;
                    }
                    None => {
                        return Self::from_sorted_iter(out_keys);
                    }
                }
            }
            if match_count == sorted.len() {
                out_keys.push(candidate);
                cur = candidate
                    .checked_add(1)
                    .and_then(|k| driver.next_at_or_after(k));
            } else {
                cur = driver.next_at_or_after(next_cand);
            }
        }

        Self::from_sorted_iter(out_keys)
    }

    /// The set of keys present in **any** of `sets` (`⋃ S_i`), built in a single
    /// pass with zero intermediate trie allocations (#610).
    #[must_use]
    pub fn union_many(sets: &[&ExpanseSet]) -> ExpanseSet {
        if sets.is_empty() {
            return ExpanseSet::new();
        }
        let active: Vec<&ExpanseSet> = sets.iter().copied().filter(|s| !s.is_empty()).collect();
        if active.is_empty() {
            return ExpanseSet::new();
        }
        if active.len() == 1 {
            return Self::from_sorted_iter(active[0].iter());
        }
        if active.len() == 2 {
            return active[0].union(active[1]);
        }

        let k = active.len();
        let mut out_keys = Vec::new();

        if k <= 8 {
            let mut cursors: [Option<u64>; 8] = [None; 8];
            for i in 0..k {
                cursors[i] = active[i].first();
            }

            loop {
                let mut min_val: Option<u64> = None;
                for &c in &cursors[..k] {
                    if let Some(v) = c {
                        min_val = Some(match min_val {
                            Some(mv) => mv.min(v),
                            None => v,
                        });
                    }
                }
                let Some(mv) = min_val else {
                    break;
                };
                out_keys.push(mv);
                let next_search = mv.checked_add(1);
                for i in 0..k {
                    if cursors[i] == Some(mv) {
                        cursors[i] = next_search.and_then(|ns| active[i].next_at_or_after(ns));
                    }
                }
            }
        } else {
            use core::cmp::Reverse;
            #[cfg(not(feature = "std"))]
            use core_alloc::collections::BinaryHeap;
            #[cfg(feature = "std")]
            use std::collections::BinaryHeap;

            let mut heap = BinaryHeap::with_capacity(k);
            for (idx, &s) in active.iter().enumerate() {
                if let Some(first) = s.first() {
                    heap.push((Reverse(first), idx));
                }
            }

            while let Some((Reverse(min_val), idx)) = heap.pop() {
                if out_keys.last().copied() != Some(min_val) {
                    out_keys.push(min_val);
                }
                if let Some(ns) = min_val.checked_add(1)
                    && let Some(next_val) = active[idx].next_at_or_after(ns)
                {
                    heap.push((Reverse(next_val), idx));
                }
            }
        }

        Self::from_sorted_iter(out_keys)
    }

    /// Direct-emission set algebra (issue #348): when both operands are level-8
    /// tries the result is emitted structurally by the lockstep walk
    /// ([`crate::algebra_build::materialize`]) — bitmap leaves combined word-parallel,
    /// full expanses resolved without enumeration, branches assembled
    /// bottom-up — instead of re-inserting each surviving key. Any other root
    /// combination (empty / small root leaf) merges the two ordered streams and
    /// bulk-builds the result, which is already cheap.
    fn materialize_op(&self, other: &ExpanseSet, op: crate::algebra_build::Op) -> ExpanseSet {
        if let (Root::Tree { top: ta, .. }, Root::Tree { top: tb, .. }) = (&self.root, &other.root)
        {
            // Deferred ancestor pops must be settled before the walk reads
            // `pop0` (the full-expanse shortcut / structural clone).
            self.flush_path();
            other.flush_path();
            let mut out = ExpanseSet::new();
            // SAFETY: both tries are live, engine-maintained, rooted at level 8;
            // the result is built in `out.alloc`.
            let built = unsafe { crate::algebra_build::materialize(&out.alloc, ta, tb, 8, op) };
            let Some(top) = built else {
                return out;
            };
            // SAFETY: `top` is a live level-8 branch built just now.
            let pop = unsafe { crate::algebra_build::tree_pop(&top) };
            if pop as usize <= ROOT_LEAF_CAP {
                // A tiny result belongs in a root leaf, not a trie: drain the
                // built subtree in order, then free it.
                out.condense_built_tree(top, pop as usize);
            } else {
                out.root = Root::Tree { top };
                out.tree_pop = pop;
            }
            return out;
        }
        // Empty / root-leaf operands: merge the ordered streams and bulk-build.
        ExpanseSet::from_sorted_keys(merge_sorted(self, other, op))
    }

    /// Installs a freshly-materialized `top` (a level-8 trie of `n` keys, with
    /// `n <= ROOT_LEAF_CAP`) as a root leaf, draining it in order and freeing
    /// the trie. `self` is a fresh set whose allocator owns `top`.
    fn condense_built_tree(&mut self, top: Edge, n: usize) {
        debug_assert!(n <= ROOT_LEAF_CAP);
        if n == 0 {
            let mut t = top;
            // SAFETY: `top` is an empty live subtree owned by this allocator.
            unsafe { mutate::free_subtree::<false, false>(&self.alloc, &mut t) };
            self.root = Root::Empty;
            return;
        }
        let leaf = self.alloc.alloc_bytes_plain(root_leaf_size(n));
        let mut written = 0usize;
        let mut from = Some(0u64);
        // SAFETY: `top` is a live, engine-maintained level-8 trie.
        while let Some((k, _)) = from.and_then(|f| unsafe { crate::nav::next::<false>(&top, f, 8) })
        {
            debug_assert!(written < n);
            // SAFETY: in-bounds write of the fresh n-key leaf.
            unsafe { leaf.as_ptr().cast::<u64>().add(written).write(k) };
            written += 1;
            from = k.checked_add(1);
        }
        debug_assert_eq!(written, n);
        let mut t = top;
        // SAFETY: the built trie is owned by this allocator; freed exactly once.
        unsafe { mutate::free_subtree::<false, false>(&self.alloc, &mut t) };
        self.root = Root::Leaf { keys: leaf, pop: n };
    }
}

/// Merges the two sets' ordered key streams under `op` into a sorted, distinct
/// key vector (the root-leaf / empty-operand materialization path).
fn merge_sorted(a: &ExpanseSet, b: &ExpanseSet, op: crate::algebra_build::Op) -> Vec<u64> {
    use crate::algebra_build::Op;
    let mut out = Vec::new();
    let (mut ia, mut ib) = (a.iter(), b.iter());
    let (mut x, mut y) = (ia.next(), ib.next());
    loop {
        let (in_a, in_b, v) = match (x, y) {
            (Some(xv), Some(yv)) => match xv.cmp(&yv) {
                core::cmp::Ordering::Less => {
                    x = ia.next();
                    (true, false, xv)
                }
                core::cmp::Ordering::Greater => {
                    y = ib.next();
                    (false, true, yv)
                }
                core::cmp::Ordering::Equal => {
                    x = ia.next();
                    y = ib.next();
                    (true, true, xv)
                }
            },
            (Some(xv), None) => {
                x = ia.next();
                (true, false, xv)
            }
            (None, Some(yv)) => {
                y = ib.next();
                (false, true, yv)
            }
            (None, None) => break,
        };
        let keep = match op {
            Op::And => in_a && in_b,
            Op::Or => true,
            Op::Diff => in_a && !in_b,
            Op::Xor => in_a != in_b,
        };
        if keep {
            out.push(v);
        }
    }
    out
}

set_algebra_operators!(ExpanseSet);

impl Default for ExpanseSet {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for ExpanseSet {
    fn drop(&mut self) {
        self.clear_entries();
    }
}

#[cfg(all(test, feature = "std", target_pointer_width = "64"))]
mod diag_colour_top;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    struct XorShift(u64);
    impl XorShift {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
    }

    /// Set twin of `map::tests::occ_engine_single_thread_under_miri` (#568
    /// PR 3): the shared-tree engine on one thread, every node form, under
    /// Miri's borrow tracking.
    #[test]
    fn occ_engine_single_thread_under_miri() {
        // Both sharing modes: the engine covering the root (brief per-node
        // brackets) and the wrapper holding the tree word (nested brackets).
        occ_engine_drive(true);
        occ_engine_drive(false);
    }

    fn occ_engine_drive(engine_covers_root: bool) {
        // The wrapper would own the tree word beside the tree; the drive
        // declares it first so it outlives the tree.
        let word = crate::occ::SeqVersion::new();
        let mut s = ExpanseSet::new();
        let collector = std::sync::Arc::new(crate::occ::Collector::new());
        s.occ_root().1.defer_to(collector);
        // SAFETY: `word` is declared before the tree, so it drops after it.
        unsafe { s.occ_root().1.bind_tree_word(core::ptr::from_ref(&word)) };
        if engine_covers_root {
            s.occ_root().1.cover_root();
        } else {
            // The wrapper would hold the tree word; here the drive does.
            #[cfg(debug_assertions)]
            s.occ_root().1.bracket_enter_any();
        }
        let mut model = BTreeSet::new();
        let mut keys: Vec<u64> = Vec::new();
        keys.extend(0..600u64);
        keys.extend((0..200u64).map(|i| (i + 1) << 8));
        let mut rng = XorShift(0x9E37_79B9_7F4A_7C15);
        for _ in 0..40 {
            keys.push(rng.next());
        }
        for &k in &keys {
            assert_eq!(s.insert(k), model.insert(k), "insert {k:#x}");
        }
        assert_eq!(s.len(), model.len() as u64);
        s.validate();
        for &k in &keys {
            assert_eq!(s.contains(k), model.contains(&k), "contains {k:#x}");
        }
        for &k in keys.iter().rev() {
            assert_eq!(s.remove(k), model.remove(&k), "remove {k:#x}");
        }
        assert!(s.is_empty());
        s.validate();
        if !engine_covers_root {
            #[cfg(debug_assertions)]
            s.occ_root().1.bracket_leave_any();
        }
        #[cfg(debug_assertions)]
        assert!(crate::alloc::bracket_stack::open().is_empty());
    }

    /// Key shapes for the `compact_` tests, each reaching a different form of
    /// the bulk builder at a size Miri runs: random 64-bit keys, a dense run
    /// (bitmap leaves and a full expanse), 250 runs of two keys under one
    /// skipped prefix (a `BranchU` wrapped under a narrow `BranchL3`), 40
    /// keys differing only in their final byte behind a skip (a bitmap leaf
    /// with decode bytes), and sparse high-digit keys (single-key chains).
    fn compact_shapes() -> Vec<Vec<u64>> {
        let mut rng = XorShift(0x0DDB_1A5E_5EED_0001);
        let random: Vec<u64> = (0..600).map(|_| rng.next()).collect();
        let dense: Vec<u64> = (0..600u64).collect();
        let wrapped: Vec<u64> = (0..250u64)
            .flat_map(|d| [(0x42u64 << 56) | (d << 8), (0x42u64 << 56) | (d << 8) | 1])
            .collect();
        let mut skipped: Vec<u64> = (0..40u64).map(|i| 0x1234_5678_9ABC_DE00 | i).collect();
        skipped.extend((0..40u64).map(|i| (i + 1) << 56));
        let sparse: Vec<u64> = (0..300u64).map(|i| i << 40).collect();
        vec![random, dense, wrapped, skipped, sparse]
    }

    /// Builds `keys`, removes all but every `stride`-th, compacts, and checks
    /// the result against the model, the validator, a `from_sorted_iter`
    /// build of the survivors (same bytes) and a fresh insert build (never
    /// fewer bytes), and that the build freed nothing.
    fn compact_check(keys: &[u64], stride: usize) {
        let mut s = ExpanseSet::new();
        let mut model = BTreeSet::new();
        for &k in keys {
            s.insert(k);
            model.insert(k);
        }
        for (i, &k) in keys.iter().enumerate() {
            if i % stride != 0 {
                assert_eq!(s.remove(k), model.remove(&k));
            }
        }
        s.compact();
        s.validate();
        assert_eq!(s.len(), model.len() as u64);
        assert!(s.iter().eq(model.iter().copied()), "contents after compact");
        let built = ExpanseSet::from_sorted_iter(model.iter().copied());
        assert_eq!(
            s.mem_used(),
            built.mem_used(),
            "compact vs from_sorted_iter"
        );
        let mut fresh = ExpanseSet::new();
        for &k in &model {
            fresh.insert(k);
        }
        assert!(
            s.mem_used() <= fresh.mem_used(),
            "compact vs fresh insert build"
        );
        assert_eq!(
            s.alloc.live_allocs(),
            s.alloc.total_allocs(),
            "no free during the build"
        );
        // A freshly compacted allocator holds exactly the pages its live
        // blocks fit on: nothing idle for `shrink_to_fit` to return.
        assert_eq!(s.shrink_to_fit(), 0);
        // The compacted set keeps working: remove the rest, then refill.
        let survivors: Vec<u64> = model.iter().copied().collect();
        for &k in &survivors {
            assert!(s.remove(k), "remove {k:#x} after compact");
        }
        assert!(s.is_empty());
        assert_eq!(s.mem_used(), 0);
        for &k in &survivors {
            assert!(s.insert(k));
        }
        s.validate();
    }

    /// Keep every `stride`-th key: all of them (a `BranchU` survives in the
    /// wrapped shape), a third, and a seventeenth (drained expanses). Miri
    /// runs the first two, sized for the Tier-1 lane.
    #[cfg(not(miri))]
    const COMPACT_STRIDES: &[usize] = &[1, 3, 17];
    #[cfg(miri)]
    const COMPACT_STRIDES: &[usize] = &[1, 3];

    #[test]
    fn compact_matches_a_sorted_build() {
        for keys in compact_shapes() {
            for &stride in COMPACT_STRIDES {
                compact_check(&keys, stride);
            }
        }
    }

    /// The empty set, a root leaf, and a tree drained back below the
    /// root-leaf boundary: compact keeps each correct and holds no more than
    /// the set's own `from_sorted_iter` build.
    #[test]
    fn compact_small_and_empty() {
        let mut s = ExpanseSet::new();
        s.compact();
        assert!(s.is_empty());
        assert_eq!(s.mem_used(), 0);
        assert_eq!(s.mem_held(), 0);
        for k in 0..(ROOT_LEAF_CAP as u64) {
            s.insert(k * 3);
        }
        s.compact();
        s.validate();
        assert_eq!(s.len(), ROOT_LEAF_CAP as u64);
        let mut t = ExpanseSet::new();
        for k in 0..(4 * ROOT_LEAF_CAP as u64) {
            t.insert(k << 20);
        }
        for k in ROOT_LEAF_CAP as u64..(4 * ROOT_LEAF_CAP as u64) {
            assert!(t.remove(k << 20));
        }
        t.compact();
        t.validate();
        assert!(t.iter().eq((0..ROOT_LEAF_CAP as u64).map(|k| k << 20)));
        let built = ExpanseSet::from_sorted_iter(t.iter());
        assert_eq!(t.mem_used(), built.mem_used());
    }

    /// On a set whose allocator is deferred to a collector (a shared tree),
    /// compact does nothing: readers may hold the old nodes.
    #[test]
    fn compact_is_a_no_op_on_a_shared_tree() {
        // The wrapper would own the tree word beside the tree; declared first
        // so it outlives the tree.
        let word = crate::occ::SeqVersion::new();
        let mut s = ExpanseSet::new();
        let collector = std::sync::Arc::new(crate::occ::Collector::new());
        s.occ_root().1.defer_to(collector);
        // SAFETY: `word` is declared before the tree, so it drops after it.
        unsafe { s.occ_root().1.bind_tree_word(core::ptr::from_ref(&word)) };
        s.occ_root().1.cover_root();
        for k in 0..200u64 {
            s.insert(k << 12);
        }
        let used = s.mem_used();
        let allocs = s.alloc.total_allocs();
        s.compact();
        assert_eq!(s.mem_used(), used);
        assert_eq!(s.alloc.total_allocs(), allocs, "nothing rebuilt");
        assert!(s.iter().eq((0..200u64).map(|k| k << 12)));
        s.validate();
        #[cfg(debug_assertions)]
        assert!(crate::alloc::bracket_stack::open().is_empty());
    }

    /// The insert-path cache records the root edge slot among a warm
    /// terminal's ancestors, and that slot lives in the set, not in a trie
    /// node: once the set moves, the entry names memory the set has left. It
    /// is never dereferenced, because the root is always a level-8 branch (so
    /// the entry is recorded at level 8) and `bump_pop0` ignores levels above
    /// 7. The cache is warmed in a helper whose frame then ends, and the set
    /// is moved into a `Box` and later out of it, which frees the box. Flushes
    /// then run with the stale entry recorded — select and the bitmap leaf's
    /// conversion to a full expanse inside the bypass after the first move, a
    /// removal after the second — and population, select and the validator
    /// are checked against a model. Miri reports a dereference of the stale
    /// entry as a use-after-free; natively the test pins the recorded levels
    /// and the results. Sized for Miri.
    #[test]
    fn warm_insert_path_across_a_move() {
        /// Address of the root edge slot while the root is a tree.
        fn root_slot(s: &ExpanseSet) -> *const Edge {
            match &s.root {
                Root::Tree { top } => core::ptr::from_ref(top),
                _ => panic!("root must be a tree"),
            }
        }
        /// The cache's one level-8 entry; every other ancestor must sit at a
        /// level in `2..=7`.
        fn root_entry(p: &crate::mutate::InsertPath) -> *const Edge {
            assert!(
                p.depth >= 2,
                "the cache must hold a terminal and its ancestors"
            );
            let (edges, levels) = (&p.edges[1..p.depth], &p.levels[1..p.depth]);
            assert!(
                levels.iter().all(|l| (2..=8).contains(l)),
                "ancestor levels {levels:?}"
            );
            let mut at_8 = edges.iter().zip(levels).filter(|&(_, &l)| l == 8);
            let (&root, _) = at_8
                .next()
                .expect("the root slot must be recorded at level 8");
            assert!(at_8.next().is_none(), "only the root slot sits at level 8");
            root.cast_const()
        }
        /// Population, select over every rank, and the validator. Select reads
        /// the ancestors' `pop0`, so its first call flushes the cache.
        fn check(s: &ExpanseSet, model: &BTreeSet<u64>) {
            for (n, &k) in model.iter().enumerate() {
                assert_eq!(s.by_count(n as u64), Some(k), "by_count({n})");
            }
            assert_eq!(s.by_count(model.len() as u64), None);
            assert_eq!(s.len(), model.len() as u64);
            s.validate();
        }
        /// Inserts `keys`, each of which must take the bypass: it is the only
        /// path that adds to `pending_pop` without flushing it.
        fn insert_warm(
            s: &mut ExpanseSet,
            model: &mut BTreeSet<u64>,
            keys: impl Iterator<Item = u64>,
        ) {
            for k in keys {
                let pending = s.path_mut().pending_pop;
                assert!(s.insert(k));
                model.insert(k);
                assert_eq!(
                    s.path_mut().pending_pop,
                    pending + 1,
                    "insert({k:#x}) left the warm path"
                );
            }
        }
        fn warmed() -> (ExpanseSet, BTreeSet<u64>, *const Edge) {
            let mut s = ExpanseSet::new();
            let mut model = BTreeSet::new();
            // Blocks 0 and 1 in full, past ROOT_LEAF_CAP, so the root is a
            // tree; then 32 even digits of block 2, past LEAF1_CAP, which
            // leave the cache on block 2's bitmap leaf.
            for k in (0..0x200u64).chain((0x200..0x240).step_by(2)) {
                assert!(s.insert(k));
                model.insert(k);
            }
            let root = root_slot(&s);
            let p = s.path_mut();
            assert_eq!(p.prefix, 2, "insert must leave the cache on block 2");
            assert!(!p.leaf.is_null(), "block 2 must be cached as a bitmap leaf");
            assert!(
                core::ptr::eq(root_entry(p), root),
                "the level-8 entry is the root slot"
            );
            (s, model, root)
        }

        // The frame that recorded the root slot has ended, and the box moves
        // the set again.
        let (s, mut model, recorded) = warmed();
        let mut s = Box::new(s);
        assert!(!core::ptr::eq(root_slot(&s), recorded));
        assert!(core::ptr::eq(root_entry(s.path_mut()), recorded));
        insert_warm(&mut s, &mut model, (0x201..0x240).step_by(2));
        check(&s, &model);
        assert_eq!(s.path_mut().pending_pop, 0, "select must flush the cache");
        assert!(core::ptr::eq(root_entry(s.path_mut()), recorded));
        // The rest of block 2 through the bypass; the key that completes it
        // turns the bitmap leaf into a full expanse, which flushes the cache
        // before freeing the leaf and clears it after.
        insert_warm(&mut s, &mut model, 0x240..0x2FF);
        assert!(s.insert(0x2FF));
        model.insert(0x2FF);
        assert_eq!(
            s.path_mut().prefix,
            u64::MAX,
            "the full expanse must clear the cache"
        );
        check(&s, &model);

        // A cold descent records the root slot inside the box; moving the set
        // out frees the box with the entry still naming it.
        for k in (0x300..0x340u64).step_by(2) {
            assert!(s.insert(k));
            model.insert(k);
        }
        let recorded = root_slot(&s);
        assert!(core::ptr::eq(root_entry(s.path_mut()), recorded));
        let mut s = {
            let boxed = s;
            *boxed
        };
        assert!(!core::ptr::eq(root_slot(&s), recorded));
        assert!(core::ptr::eq(root_entry(s.path_mut()), recorded));
        insert_warm(&mut s, &mut model, (0x301..0x340).step_by(2));
        // A removal clears the cache, flushing it first.
        assert!(s.remove(0x301));
        model.remove(&0x301);
        assert_eq!(s.path_mut().prefix, u64::MAX, "remove must clear the cache");
        check(&s, &model);
    }

    #[cfg(miri)]
    const OPS: usize = 250;
    #[cfg(not(miri))]
    const OPS: usize = 6000;

    /// `from_sorted_iter` must produce a tree content-equivalent to the insert
    /// path's — identical contents, canonical, and the same node census
    /// (`mem_used()` equal to an ascending key-by-key build's) — and it must
    /// pass the invariants validator.
    #[test]
    fn from_sorted_iter_matches_insert() {
        type Gen = fn(&mut XorShift, usize) -> Vec<u64>;
        let distributions: &[(&str, Gen)] = &[
            ("dense", |_r, n| (0..n as u64).collect()),
            ("clustered", |r, n| {
                let mut v = Vec::new();
                let mut base = 0u64;
                while v.len() < n {
                    base += (r.next() % 4096) + 1;
                    let run = 1 + (r.next() % 64) as usize;
                    for j in 0..run {
                        v.push(base + j as u64);
                    }
                }
                v.truncate(n);
                v
            }),
            ("sparse", |r, n| {
                let mut s = BTreeSet::new();
                while s.len() < n {
                    s.insert(r.next());
                }
                s.into_iter().collect()
            }),
            ("byte-skewed", |r, n| {
                let mut s = BTreeSet::new();
                while s.len() < n {
                    s.insert(r.next() & 0x0003_03FF_00FF_03FF);
                }
                s.into_iter().collect()
            }),
        ];
        for &(name, genf) in distributions {
            // The 20,000-key cell is the bulk of this test under Miri (four
            // distributions, builder plus insert plus two validator walks);
            // every node form it reaches also appears by 2,000, so the
            // interpreter stops there and the native job runs the full list.
            let sizes: &[usize] = if cfg!(miri) {
                &[0, 1, 5, 15, 16, 25, 26, 31, 32, 33, 200, 300, 2000]
            } else {
                &[0, 1, 5, 15, 16, 25, 26, 31, 32, 33, 200, 300, 2000, 20_000]
            };
            for &n in sizes {
                let mut rng = XorShift(0x51ED_0000 ^ n as u64);
                let mut keys = genf(&mut rng, n);
                keys.sort_unstable();
                keys.dedup();

                let built = ExpanseSet::from_sorted_iter(keys.iter().copied());
                built
                    .validate_defensive()
                    .unwrap_or_else(|e| panic!("{name} n={n}: builder invalid: {e}"));

                let mut inserted = ExpanseSet::new();
                for &k in &keys {
                    inserted.insert(k);
                }

                assert_eq!(built.len(), keys.len() as u64, "{name} n={n}: len");
                assert_eq!(
                    built.iter().collect::<Vec<_>>(),
                    keys,
                    "{name} n={n}: contents"
                );
                // The builder emits the forms the insert ladder converges to.
                // Equality, not `<=`: an ascending insert once kept a
                // `LeafBitmap1(256)` where the builder emits `FullExpanse`,
                // when the leaf filled while still skipping and was split
                // afterwards (#1918, `mutate::fold_full_split_child`); the
                // `dense` cells at n = 300 and up pin that.
                assert_eq!(
                    built.mem_used(),
                    inserted.mem_used(),
                    "{name} n={n}: builder and ascending insert hold different censuses"
                );

                // Built tree must remain mutable and correct.
                let mut b2 = ExpanseSet::from_sorted_iter(keys.iter().copied());
                if let Some(&first) = keys.first() {
                    assert!(!b2.insert(first), "re-insert of existing key");
                    assert!(b2.remove(first), "remove existing key");
                    assert!(!b2.contains(first), "removed key still present");
                    b2.validate_defensive()
                        .unwrap_or_else(|e| panic!("{name} n={n}: post-mutation invalid: {e}"));
                }
            }
        }
    }

    /// Direct-emission materialization must match `BTreeSet` for all four ops
    /// across the issue's input categories — including full-expanse-heavy and
    /// self-ops — with every result passing the invariants validator.
    #[test]
    fn materialize_differential() {
        // Populations shrink tenfold under Miri (the dense pair alone is
        // 140,000 interpreted inserts plus four materializations); the
        // full-expanse case keeps whole 256-key expanses at either size, and
        // the native job runs the full populations.
        const SCALE: u64 = if cfg!(miri) { 10 } else { 1 };
        const FULL: u64 = if cfg!(miri) { 4_096 } else { 65_536 };
        fn set_of(v: &[u64]) -> ExpanseSet {
            let mut s = ExpanseSet::new();
            for &k in v {
                s.insert(k);
            }
            s
        }
        fn check(a: &[u64], b: &[u64], label: &str) {
            let (sa, sb) = (set_of(a), set_of(b));
            let (ma, mb): (BTreeSet<u64>, BTreeSet<u64>) =
                (a.iter().copied().collect(), b.iter().copied().collect());
            let cases: &[(ExpanseSet, Vec<u64>, &str)] = &[
                (
                    sa.intersection(&sb),
                    ma.intersection(&mb).copied().collect(),
                    "and",
                ),
                (sa.union(&sb), ma.union(&mb).copied().collect(), "or"),
                (
                    sa.difference(&sb),
                    ma.difference(&mb).copied().collect(),
                    "diff",
                ),
                (
                    sa.symmetric_difference(&sb),
                    ma.symmetric_difference(&mb).copied().collect(),
                    "xor",
                ),
            ];
            for (got, want, op) in cases {
                got.validate_defensive()
                    .unwrap_or_else(|e| panic!("{label}/{op}: invalid result: {e}"));
                assert_eq!(
                    got.iter().collect::<Vec<_>>(),
                    *want,
                    "{label}/{op}: contents"
                );
                assert_eq!(got.len(), want.len() as u64, "{label}/{op}: len");
            }
        }

        let mut rng = XorShift(0xA1B2_C3D4);
        // dense contiguous ranges → full level-1 and level-2 expanses.
        let dense_a: Vec<u64> = (0..70_000u64 / SCALE).collect();
        let dense_b: Vec<u64> = (30_000 / SCALE..100_000u64 / SCALE).collect();
        check(&dense_a, &dense_b, "dense-overlap");
        check(&dense_a, &dense_a, "dense-self");
        check(
            &(0..FULL).collect::<Vec<_>>(),
            &[0, FULL - 1, FULL, 200_000],
            "full-l2-vs-sparse",
        );
        check(
            &(0..256u64).collect::<Vec<_>>(),
            &(128..384u64).collect::<Vec<_>>(),
            "full-l1-overlap",
        );

        // clustered runs.
        let clustered = |rng: &mut XorShift, n: usize| -> Vec<u64> {
            let mut v = Vec::new();
            let mut base = 0u64;
            while v.len() < n {
                base += (rng.next() % 8192) + 1;
                for j in 0..(1 + rng.next() % 200) {
                    v.push(base + j);
                }
            }
            v.truncate(n);
            v.sort_unstable();
            v.dedup();
            v
        };
        let ca = clustered(&mut rng, 40_000 / SCALE as usize);
        let cb = clustered(&mut rng, 40_000 / SCALE as usize);
        check(&ca, &cb, "clustered");

        // sparse random (Tree × Tree, little overlap → small AND result).
        let sparse = |rng: &mut XorShift, n: usize| -> Vec<u64> {
            let mut s = BTreeSet::new();
            while s.len() < n {
                s.insert(rng.next());
            }
            s.into_iter().collect()
        };
        let ra = sparse(&mut rng, 5_000 / SCALE as usize);
        let rb = sparse(&mut rng, 5_000 / SCALE as usize);
        check(&ra, &rb, "sparse");

        // zipfian / skewed: many small keys, few large.
        let zipf = |rng: &mut XorShift, n: usize| -> Vec<u64> {
            let mut s = BTreeSet::new();
            while s.len() < n {
                let r = rng.next();
                let k = if r.is_multiple_of(4) { r } else { r % 4096 };
                s.insert(k);
            }
            s.into_iter().collect()
        };
        let za = zipf(&mut rng, 3_000 / SCALE as usize);
        let zb = zipf(&mut rng, 3_000 / SCALE as usize);
        check(&za, &zb, "zipfian");

        // Root-combination coverage: empty, single, small leaf, and big tree.
        let big = sparse(&mut rng, 2_000);
        check(&[], &[], "empty-empty");
        check(&[], &big, "empty-tree");
        check(&big, &[], "tree-empty");
        check(&[42], &big, "single-tree");
        check(&[1, 2, 3], &[3, 4, 5], "leaf-leaf");
        check(&big, &big, "tree-self");
    }

    /// Materialization with real `FullExpanse` operands. The builder emits a
    /// level-1 `FullExpanse` for a fully-populated final byte under a branch, so
    /// `from_sorted_iter` over contiguous blocks yields operands with actual
    /// `FullExpanse` edges — the only way to reach `algebra_build::complement`
    /// (the `full \ B` / `A △ full` arms). Each op is checked against `BTreeSet`
    /// and the result is invariant-validated.
    #[test]
    fn materialize_full_expanse_operands() {
        // 0..512 = two full level-1 expanses under a level-2 branch → level-1
        // FullExpanse edges (verified: builder emits FullExpanse only at level 1
        // under a branch). Also mix a partial block so not every child is full.
        let a_keys: Vec<u64> = (0..512u64).chain(1024..1100).collect();
        let a = ExpanseSet::from_sorted_iter(a_keys.iter().copied());
        a.validate_defensive().unwrap();
        // Confirm the operand actually contains FullExpanse edges (else this test
        // would not exercise the intended path).
        assert!(
            a.stats().node_counts.full_expanse >= 2,
            "operand should carry level-1 FullExpanse edges: {:?}",
            a.stats().node_counts
        );

        let others: &[(&str, Vec<u64>)] = &[
            ("overlap-block", (100..300).chain(1050..1060).collect()),
            ("full-vs-full", (0..512).collect()),
            ("sparse", vec![5, 200, 511, 1024, 1099, 999_999]),
            ("empty", vec![]),
            ("superset", (0..2000).collect()),
        ];
        let ma: BTreeSet<u64> = a_keys.iter().copied().collect();
        for (label, b_keys) in others {
            let b = ExpanseSet::from_sorted_iter(b_keys.iter().copied());
            let mb: BTreeSet<u64> = b_keys.iter().copied().collect();
            let cases: &[(ExpanseSet, Vec<u64>, &str)] = &[
                (
                    a.intersection(&b),
                    ma.intersection(&mb).copied().collect(),
                    "and",
                ),
                (a.union(&b), ma.union(&mb).copied().collect(), "or"),
                (
                    a.difference(&b),
                    ma.difference(&mb).copied().collect(),
                    "diff",
                ),
                (
                    a.symmetric_difference(&b),
                    ma.symmetric_difference(&mb).copied().collect(),
                    "xor",
                ),
            ];
            for (got, want, op) in cases {
                got.validate_defensive()
                    .unwrap_or_else(|e| panic!("{label}/{op}: invalid: {e}"));
                assert_eq!(got.iter().collect::<Vec<_>>(), *want, "{label}/{op}");
            }
        }
    }

    /// Explicitly exercises branch form pairings (Linear × Linear, Linear ×
    /// BranchU, Linear × BranchB, BranchB × BranchB, BranchU × BranchU) across
    /// all four set-algebra materialization operators.
    #[test]
    fn test_materialize_branch_form_combinations() {
        let make_set = |digits: &[u64]| -> (ExpanseSet, BTreeSet<u64>) {
            let mut keys = Vec::new();
            for &d in digits {
                // Multi-key child at level 6 so the tree creates real branches.
                for j in 0..10u64 {
                    keys.push((d << 48) | (j << 8) | 1);
                }
            }
            keys.sort_unstable();
            let mut s = ExpanseSet::new();
            let mut m = BTreeSet::new();
            for &k in &keys {
                s.insert(k);
                m.insert(k);
            }
            s.validate_defensive().unwrap();
            (s, m)
        };

        let l3_a_digits = [2u64, 5, 9];
        let l3_b_digits = [5u64, 9, 12];
        let l7_digits: Vec<u64> = (1..=7).map(|i| i * 4).collect();
        let b_digits: Vec<u64> = (0..25).map(|i| i * 6).collect();
        let u_digits: Vec<u64> = (0..195).collect();

        let (s_l3a, m_l3a) = make_set(&l3_a_digits);
        let (s_l3b, m_l3b) = make_set(&l3_b_digits);
        let (s_l7, m_l7) = make_set(&l7_digits);
        let (s_b, m_b) = make_set(&b_digits);
        let (s_u, m_u) = make_set(&u_digits);

        let pairs = [
            (&s_l3a, &m_l3a, &s_l3b, &m_l3b, "L3 x L3"),
            (&s_l3a, &m_l3a, &s_l7, &m_l7, "L3 x L7"),
            (&s_l7, &m_l7, &s_l7, &m_l7, "L7 x L7"),
            (&s_l3a, &m_l3a, &s_u, &m_u, "L3 x BranchU"),
            (&s_u, &m_u, &s_l3a, &m_l3a, "BranchU x L3"),
            (&s_l7, &m_l7, &s_u, &m_u, "L7 x BranchU"),
            (&s_u, &m_u, &s_l7, &m_l7, "BranchU x L7"),
            (&s_l3a, &m_l3a, &s_b, &m_b, "L3 x BranchB"),
            (&s_b, &m_b, &s_l3a, &m_l3a, "BranchB x L3"),
            (&s_b, &m_b, &s_b, &m_b, "BranchB x BranchB"),
            (&s_u, &m_u, &s_u, &m_u, "BranchU x BranchU"),
        ];

        for (sa, ma, sb, mb, label) in pairs {
            let ops = [
                (
                    sa.intersection(sb),
                    ma.intersection(mb).copied().collect::<Vec<_>>(),
                    "and",
                ),
                (
                    sa.union(sb),
                    ma.union(mb).copied().collect::<Vec<_>>(),
                    "or",
                ),
                (
                    sa.difference(sb),
                    ma.difference(mb).copied().collect::<Vec<_>>(),
                    "diff",
                ),
                (
                    sa.symmetric_difference(sb),
                    ma.symmetric_difference(mb).copied().collect::<Vec<_>>(),
                    "xor",
                ),
            ];
            for (got, want, op) in ops {
                got.validate_defensive()
                    .unwrap_or_else(|e| panic!("{label}/{op}: defensive validation failed: {e}"));
                assert_eq!(got.len(), want.len() as u64, "{label}/{op}: len mismatch");
                assert_eq!(
                    got.iter().collect::<Vec<_>>(),
                    want,
                    "{label}/{op}: contents mismatch"
                );
            }
        }
    }

    /// Unsorted / duplicate input is corrected, not trusted.
    #[test]
    fn from_sorted_iter_tolerates_unsorted() {
        let raw = [9u64, 3, 3, 7, 1, 1, 9, 100, 50, 50];
        let built = ExpanseSet::from_sorted_iter(raw);
        built.validate_defensive().unwrap();
        assert_eq!(built.iter().collect::<Vec<_>>(), vec![1, 3, 7, 9, 50, 100]);
    }

    /// Runs an op sequence differentially against `BTreeSet`, validating
    /// invariants as it goes, and drains the set at the end.
    fn model_run(seed: u64, gen_key: impl Fn(&mut XorShift) -> u64) {
        let mut rng = XorShift(seed);
        let mut set = ExpanseSet::new();
        let mut model = BTreeSet::new();
        for op in 0..OPS {
            let key = gen_key(&mut rng);
            match rng.next() % 3 {
                0 => assert_eq!(set.insert(key), model.insert(key), "insert {key:#x}"),
                1 => assert_eq!(set.remove(key), model.remove(&key), "remove {key:#x}"),
                _ => assert_eq!(set.contains(key), model.contains(&key), "contains {key:#x}"),
            }
            assert_eq!(set.len(), model.len() as u64);
            if op % 64 == 0 {
                set.validate();
            }
        }
        set.validate();
        // Membership sweep over everything the model holds plus misses.
        for &k in &model {
            assert!(set.contains(k), "model key missing {k:#x}");
        }
        // Drain and confirm all memory returns.
        for &k in &model {
            assert!(set.remove(k));
        }
        set.validate();
        assert!(set.is_empty());
        assert_eq!(set.mem_used(), 0);
    }

    #[test]
    fn model_sequential() {
        model_run(0xA1, |rng| rng.next() % 4096);
    }

    #[test]
    fn model_random_full_width() {
        model_run(0xB2, |rng| rng.next());
    }

    #[test]
    fn model_clustered() {
        // Dense runs at a handful of random 64-bit bases.
        let bases = [
            0u64,
            0xDEAD_BEEF_0000,
            0xFFFF_FFFF_FFFF_FF00,
            0x1234_5678_9ABC_0000,
        ];
        model_run(0xC3, move |rng| {
            let base = bases[(rng.next() % 4) as usize];
            base.wrapping_add(rng.next() % 512)
        });
    }

    #[test]
    fn model_sparse_high_bytes() {
        // Keys differing only in high bytes: one key per deep subexpanse.
        model_run(0xD4, |rng| (rng.next() % 4096) << 48);
    }

    #[test]
    fn model_boundary_keys() {
        model_run(0xE5, |rng| {
            let picks = [
                0u64,
                1,
                255,
                256,
                u64::MAX,
                u64::MAX - 1,
                1 << 32,
                (1 << 32) - 1,
            ];
            match rng.next() % 3 {
                0 => picks[(rng.next() % 8) as usize],
                1 => 1u64 << (rng.next() % 64),
                _ => rng.next() % 300,
            }
        });
    }

    #[test]
    fn ladder_full_climb_and_descend() {
        // 0..=255 under one byte: exercises immed → leaf1 → bitmap leaf →
        // full expanse on the way up and every hysteresis step down.
        // Full validation per op is an O(n) walk; under Miri's interpreter
        // that dominates the whole suite, so sample it there.
        let stride = if cfg!(miri) { 32 } else { 1 };
        let mut set = ExpanseSet::new();
        for k in 0u64..=255 {
            assert!(set.insert(k), "insert {k}");
            if k % stride == 0 {
                set.validate();
            }
        }
        assert_eq!(set.len(), 256);
        for k in 0u64..=255 {
            assert!(set.contains(k));
        }
        assert!(!set.contains(256));
        // Delete out of a full expanse (forces materialization), then all.
        for k in (0u64..=255).rev() {
            assert!(set.remove(k), "remove {k}");
            if k % stride == 0 {
                set.validate();
            }
        }
        assert!(set.is_empty());
        assert_eq!(set.mem_used(), 0);
    }

    #[test]
    fn wide_fanout_reaches_uncompressed_branch() {
        // 4096 keys spread over 256 second-level digits × 16 low digits:
        // the level-2 branch climbs L3 → L7 → B → U.
        let mut set = ExpanseSet::new();
        let mut model = BTreeSet::new();
        for hi in 0u64..256 {
            for lo in 0u64..16 {
                let k = (hi << 8) | lo;
                assert!(set.insert(k));
                model.insert(k);
            }
        }
        set.validate();
        assert_eq!(set.len(), 4096);
        for &k in &model {
            assert!(set.contains(k));
        }
        // Remove most digits to walk back down U → B → L7 → L3.
        for hi in 8u64..256 {
            for lo in 0u64..16 {
                assert!(set.remove((hi << 8) | lo));
            }
            if hi % 32 == 0 {
                set.validate();
            }
        }
        set.validate();
        assert_eq!(set.len(), 8 * 16);
        for hi in 0u64..8 {
            for lo in 0u64..16 {
                assert!(set.contains((hi << 8) | lo));
            }
        }
        set.clear();
        assert_eq!(set.mem_used(), 0);
    }

    #[test]
    fn boundary_thrash_does_not_churn() {
        // Alternate insert/delete across each conversion boundary; the
        // 1-index hysteresis band must keep every op correct (and the
        // validator holds the band's floors/ceilings throughout).
        let mut set = ExpanseSet::new();
        // Sit exactly at the immediate→leaf boundary for 1-byte remainders
        // (15 keys), then oscillate the 16th.
        for k in 0u64..47 {
            set.insert(k * 3);
        }
        for _ in 0..64 {
            assert!(set.insert(1000));
            set.validate();
            assert!(set.remove(1000));
            set.validate();
        }
        set.clear();
        assert_eq!(set.mem_used(), 0);
    }

    #[test]
    fn root_leaf_to_tree_transition() {
        let mut set = ExpanseSet::new();
        for k in 0..=ROOT_LEAF_CAP as u64 {
            assert!(set.insert(k * 0x0101_0101_0101));
            set.validate();
        }
        assert_eq!(set.len(), ROOT_LEAF_CAP as u64 + 1);
        for k in 0..=ROOT_LEAF_CAP as u64 {
            assert!(set.contains(k * 0x0101_0101_0101));
        }
        set.clear();
        assert_eq!(set.mem_used(), 0);
    }

    fn nav_differential(set: &ExpanseSet, model: &BTreeSet<u64>, probes: &BTreeSet<u64>) {
        assert_eq!(set.first(), model.first().copied());
        assert_eq!(set.last(), model.last().copied());
        assert!(set.iter().eq(model.iter().copied()), "iterator order");
        for &k in probes {
            assert_eq!(
                set.next_at_or_after(k),
                model.range(k..).next().copied(),
                "next>={k:#x}"
            );
            assert_eq!(
                set.prev_at_or_before(k),
                model.range(..=k).next_back().copied(),
                "prev<={k:#x}"
            );
            if k < u64::MAX {
                assert_eq!(set.next_after(k), model.range(k + 1..).next().copied());
            }
            if k > 0 {
                assert_eq!(set.prev_before(k), model.range(..k).next_back().copied());
            }
            assert_eq!(
                set.count_below(k),
                model.range(..k).count() as u64,
                "rank {k:#x}"
            );
        }
        for n in 0..model.len().min(64) as u64 {
            assert_eq!(set.by_count(n), model.iter().nth(n as usize).copied());
        }
        assert_eq!(set.by_count(model.len() as u64), None);
        let mut ps = probes.iter();
        while let (Some(&a), Some(&b)) = (ps.next(), ps.next()) {
            let (a, b) = (a.min(b), a.max(b));
            assert_eq!(
                set.count_range(a..=b),
                model.range(a..=b).count() as u64,
                "count {a:#x}..={b:#x}"
            );
        }
    }

    #[test]
    fn navigation_matches_model() {
        let n_rand = if cfg!(miri) { 30 } else { 1500 };
        let mut rng = XorShift(0xFACE_0FF5_1234_5678);
        let mut set = ExpanseSet::new();
        let mut model = BTreeSet::new();
        // Mixed distributions: dense byte run (bitmap leaf → full expanse),
        // sequential, random, clustered, sparse-high, boundary.
        for k in 0u64..=255 {
            set.insert(k);
            model.insert(k);
        }
        for k in 0u64..40 {
            set.insert(0x4000 + k);
            model.insert(0x4000 + k);
        }
        for _ in 0..n_rand {
            let k = match rng.next() % 3 {
                0 => rng.next(),
                1 => 0xAA_BB00_0000 + (rng.next() % 300),
                _ => (rng.next() % 2048) << 48,
            };
            set.insert(k);
            model.insert(k);
        }
        for k in [0u64, 1, u64::MAX, u64::MAX - 1] {
            set.insert(k);
            model.insert(k);
        }
        set.validate();
        let mut probes: BTreeSet<u64> = if cfg!(miri) {
            model.iter().copied().step_by(16).collect()
        } else {
            model.iter().copied().collect()
        };
        for &k in model.iter().take(if cfg!(miri) { 10 } else { 200 }) {
            probes.insert(k.wrapping_add(1));
            probes.insert(k.wrapping_sub(1));
        }
        for _ in 0..if cfg!(miri) { 10 } else { 400 } {
            probes.insert(rng.next());
        }
        nav_differential(&set, &model, &probes);
        set.clear();
    }

    /// Populations that between them put every node form under a count:
    /// a root leaf, single-key immediates, linear and bitmap leaves, runs of
    /// two full 256-key expanses, a 256-child top branch, narrow linear and bitmap
    /// branches below one top digit, and a random mix, each holding the
    /// boundary keys `0` and `u64::MAX` (#1749).
    fn count_form_populations() -> Vec<Vec<u64>> {
        let mut rng = XorShift(0xC0DE_C0FF_EE00_1749);
        let mut pops: Vec<Vec<u64>> = vec![
            vec![0, 7, 0x1234, 1 << 40, u64::MAX],
            (0..300u64).map(|i| i << 40).collect(),
            (0..30u64)
                .flat_map(|g| (0..15u64).map(move |j| (g << 32) | (j * 3)))
                .collect(),
            (0..20u64)
                .flat_map(|g| (0..40u64).map(move |j| (g << 24) | (j * 5)))
                .collect(),
            (0..3u64)
                .flat_map(|g| (0..512u64).map(move |j| (g << 20) | j))
                .collect(),
            (0..256u64)
                .flat_map(|d| [(d << 56) | 1, (d << 56) | (d << 8)])
                .collect(),
        ];
        let base = 0x1234_5600_0000_0000u64;
        for children in [2u64, 5, 7, 40, 120] {
            pops.push(
                (0..children)
                    .flat_map(|x| {
                        // Unequal child populations, so a mis-indexed child
                        // changes a sum.
                        (0..20 + (x % 13) * 3).map(move |j| base | ((x * 2) << 24) | (j * 3))
                    })
                    .collect(),
            );
        }
        pops.push((0..2000).map(|_| rng.next()).collect());
        for p in &mut pops {
            p.push(0);
            p.push(u64::MAX);
            p.sort_unstable();
            p.dedup();
        }
        pops
    }

    /// Range ends for `count_form_populations`: present keys, their
    /// neighbours and their digit-boundary neighbours, the boundaries, and a
    /// few random words.
    fn count_probes(sorted: &[u64]) -> Vec<u64> {
        let mut rng = XorShift(0x5EED_0000_1749_0001);
        let step = (sorted.len() / if cfg!(miri) { 4 } else { 24 }).max(1);
        let mut probes = vec![0, 1, u64::MAX - 1, u64::MAX];
        for &k in sorted.iter().step_by(step) {
            probes.extend([
                k,
                k.wrapping_add(1),
                k.wrapping_sub(1),
                k & !0xFF,
                k | 0xFF,
                k & !0xFF_FFFF,
                k | 0xFF_FFFF,
            ]);
        }
        for _ in 0..if cfg!(miri) { 2 } else { 8 } {
            probes.push(rng.next());
        }
        probes.sort_unstable();
        probes.dedup();
        probes
    }

    #[test]
    fn count_range_matches_model_across_forms() {
        let mut seen = crate::validate::NodeCounts::default();
        // Each population inserted key by key, and built by the bulk
        // builder, which emits level-1 full expanses.
        let builds = count_form_populations().into_iter().flat_map(|keys| {
            let mut set = ExpanseSet::new();
            for &k in &keys {
                set.insert(k);
            }
            let built = ExpanseSet::from_sorted_iter(keys.iter().copied());
            [(keys.clone(), set), (keys, built)]
        });
        for (keys, mut set) in builds {
            set.validate();
            let c = set.stats().node_counts;
            seen.immed += c.immed;
            seen.leaf_linear += c.leaf_linear;
            seen.leaf_bitmap += c.leaf_bitmap;
            seen.branch_l3 += c.branch_l3;
            seen.branch_l7 += c.branch_l7;
            seen.branch_b += c.branch_b;
            seen.branch_u += c.branch_u;
            seen.full_expanse += c.full_expanse;
            let probes = count_probes(&keys);
            let rank = |k: u64| keys.partition_point(|&x| x < k) as u64;
            for &a in &probes {
                assert_eq!(set.count_below(a), rank(a), "rank {a:#x}");
                for &b in &probes {
                    let want = if a > b {
                        0
                    } else {
                        keys.partition_point(|&x| x <= b) as u64 - rank(a)
                    };
                    assert_eq!(set.count_range(a..=b), want, "count {a:#x}..={b:#x}");
                }
            }
            assert_eq!(set.count_range(0..=u64::MAX), keys.len() as u64);
            set.clear();
        }
        // Every form the engine builds for a set was counted through.
        for (name, n) in [
            ("immed", seen.immed),
            ("leaf_linear", seen.leaf_linear),
            ("leaf_bitmap", seen.leaf_bitmap),
            ("branch_l3", seen.branch_l3),
            ("branch_l7", seen.branch_l7),
            ("branch_b", seen.branch_b),
            ("branch_u", seen.branch_u),
            ("full_expanse", seen.full_expanse),
        ] {
            assert!(n > 0, "no {name} node in the count populations");
        }
    }

    #[test]
    fn navigation_root_leaf_and_empty() {
        let set = ExpanseSet::new();
        assert_eq!(set.first(), None);
        assert_eq!(set.by_count(0), None);
        assert_eq!(set.count_range(0..=u64::MAX), 0);
        assert!(set.iter().next().is_none());

        let mut set = ExpanseSet::new();
        let mut model = BTreeSet::new();
        for k in [5u64, 100, 7, 0, u64::MAX, 1 << 40] {
            set.insert(k);
            model.insert(k);
        }
        let probes: BTreeSet<u64> = (0..64u64).map(|i| i * 0x0404_0404_0404).collect();
        nav_differential(&set, &model, &probes);
    }

    #[test]
    fn model_prefix_runs() {
        // Dense 256-aligned runs at random bases: the narrow-pointer
        // synthesis path (skip-carrying bitmap leaves) under the full
        // op mix.
        model_run(0xF6, |rng| {
            let base = (rng.next() & !0xFF) >> (rng.next() % 3 * 8) << (rng.next() % 3 * 8);
            (base & !0xFF) | (rng.next() % 256)
        });
    }

    #[test]
    fn narrow_pointer_lifecycle() {
        let mut set = ExpanseSet::new();
        let mut model = BTreeSet::new();
        let base = 0xAABB_CCDD_EEFF_0000u64;
        // Fill one 256-run: cascades into a skip-carrying bitmap leaf
        // instead of a 6-node single-child branch chain.
        for i in 0..256u64 {
            assert!(set.insert(base | i));
            model.insert(base | i);
        }
        set.validate();
        // The measured point of the feature: the whole cluster (plus the
        // top-level path) must cost far less than the ~448 bytes a
        // branch chain + bitmap leaf used to take.
        assert!(
            set.mem_used() <= 192,
            "cluster should collapse to one skip edge, used {}",
            set.mem_used()
        );
        for i in 0..256u64 {
            assert!(set.contains(base | i));
        }
        assert!(!set.contains(base ^ (1 << 40)));
        assert_eq!(set.count_range(base..=base | 0xFF), 256);
        assert_eq!(set.by_count(10), Some(base | 10));
        assert_eq!(set.next_at_or_after(base | 0x80), Some(base | 0x80));
        assert_eq!(set.prev_before(base), None);

        // Diverge inside the skipped prefix at several depths: each
        // insert splits the narrow pointer along its divergence path.
        for (i, div) in [1u64 << 16, 1 << 24, 1 << 40, 1 << 55]
            .into_iter()
            .enumerate()
        {
            let k = (base ^ div) | i as u64;
            assert!(set.insert(k), "diverging insert {k:#x}");
            model.insert(k);
            set.validate();
        }
        for &k in &model {
            assert!(set.contains(k), "{k:#x} after splits");
        }
        assert!(set.iter().eq(model.iter().copied()));

        // Drain the cluster through every shrink conversion (bitmap →
        // linear leaf with decode → immediate absorbing the decode).
        for i in (2..256u64).rev() {
            assert!(set.remove(base | i));
            model.remove(&(base | i));
            if i % 16 == 0 {
                set.validate();
            }
        }
        assert!(set.iter().eq(model.iter().copied()));
        set.clear();
        assert_eq!(set.mem_used(), 0);
    }

    #[test]
    fn branch_skip_clusters() {
        let mut set = ExpanseSet::new();
        let mut model = BTreeSet::new();
        let bases = [0x1122_3344_5566_0000u64, 0x99AA_BBCC_DDEE_0000u64];
        let count = if cfg!(miri) { 64u64 } else { 512u64 };
        for &base in &bases {
            for i in 0..count {
                assert!(set.insert(base | i));
                model.insert(base | i);
            }
            set.validate();
        }
        // Two 512-key clusters: per cluster one skip branch (level 2) and
        // two full-expanse children, plus the shared top branch — far
        // below the ~448 bytes/cluster a per-level chain used to take.
        assert!(
            set.mem_used() <= 320,
            "clusters should collapse to skip branches, used {}",
            set.mem_used()
        );
        assert!(set.iter().eq(model.iter().copied()));
        // Ordered navigation across a skipping branch, from inside and
        // outside the skipped prefix.
        assert_eq!(
            set.next_at_or_after(bases[0] | (count / 2)),
            Some(bases[0] | (count / 2))
        );
        assert_eq!(set.next_at_or_after(bases[0] | count), Some(bases[1]));
        assert_eq!(set.prev_before(bases[1]), Some(bases[0] | (count - 1)));
        assert_eq!(set.count_range(bases[0]..=bases[0] | (count - 1)), count);
        assert_eq!(set.by_count(count), Some(bases[1]));
        // Diverge inside the skipped span between the two byte levels.
        let split = bases[0] ^ (0x31 << 24);
        assert!(set.insert(split));
        model.insert(split);
        set.validate();
        assert!(set.iter().eq(model.iter().copied()));
        // Drain one cluster through every downgrade.
        for i in (0..count).rev() {
            assert!(set.remove(bases[0] | i));
            model.remove(&(bases[0] | i));
            if i % 16 == 0 {
                set.validate();
                assert!(set.iter().eq(model.iter().copied()));
            }
        }
        set.clear();
        assert_eq!(set.mem_used(), 0);
    }

    #[test]
    fn root_condenses_and_regrows() {
        let mut set = ExpanseSet::new();
        let mut model = BTreeSet::new();
        for k in 0u64..120 {
            set.insert(k * 0x0101_0101);
            model.insert(k * 0x0101_0101);
        }
        let stride = if cfg!(miri) { 10 } else { 1 };
        // Shrink through the condensation boundary and keep probing.
        for k in (25u64..120).rev() {
            assert!(set.remove(k * 0x0101_0101));
            model.remove(&(k * 0x0101_0101));
            if k % stride == 0 {
                set.validate();
                assert_eq!(set.len(), model.len() as u64);
                assert!(set.iter().eq(model.iter().copied()), "at {k}");
            }
        }
        assert_eq!(set.count_range(0..=u64::MAX), 25);
        // Regrow across the promotion boundary again.
        for k in 200u64..250 {
            assert!(set.insert(k << 32));
            model.insert(k << 32);
        }
        set.validate();
        assert!(set.iter().eq(model.iter().copied()));
        set.clear();
        assert_eq!(set.mem_used(), 0);
    }

    #[test]
    #[should_panic(expected = "branch pop0 disagrees with subtree")]
    fn negative_control_validator_must_fire() {
        // docs/TESTING.md: an assertion that has never fired is not known
        // to work. Corrupt one pop0 and require the validator to abort.
        let mut set = ExpanseSet::new();
        for k in 0u64..200 {
            set.insert(k * 977);
        }
        let Root::Tree { top, .. } = &mut set.root else {
            panic!("expected a tree root");
        };
        // Corrupt: bump the top branch's first child subtree count.
        // SAFETY: the top is a live BranchL3 (one distinct top digit in
        // this key set); we only rewrite the first child edge's aux bytes.
        unsafe {
            let b = &mut *top.node_ptr().cast::<crate::node::BranchL3>();
            let child = &mut b.edges[0];
            let pop0 = child.pop0(7);
            child.set_pop0(7, pop0 + 1);
        }
        set.validate();
    }

    #[test]
    fn dense_leaf_structure_assertion() {
        struct XorShift(u64);
        impl XorShift {
            fn next(&mut self) -> u64 {
                let mut x = self.0;
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                self.0 = x;
                x
            }
        }
        let mut set = ExpanseSet::new();
        let mut rng = XorShift(0x0DDB_1A5E_5EED_0001);
        let num_runs = 50;
        for _ in 0..num_runs {
            let prefix = rng.next() & !0xFF;
            for j in 0..32 {
                set.insert(prefix | j);
            }
        }
        set.validate();
        let stats = set.stats();
        // Assert that we have linear leaves of population 32, and NO bitmap leaves!
        assert!(stats.leaf_pop_histogram[32] >= num_runs);
        assert_eq!(stats.node_counts.leaf_bitmap, 0);
        assert!(stats.node_counts.leaf_linear >= num_runs);
    }

    #[test]
    fn test_deferred_ancestor_pop_clustered_and_boundary_flush() {
        let mut set = ExpanseSet::new();
        // Insert multiple 200-key clusters into distinct 256-key expanses
        for cluster in 0..10u64 {
            let prefix = (cluster + 1) << 16;
            for i in 0..200u64 {
                assert!(set.insert(prefix | i));
            }
        }
        assert_eq!(set.len(), 2000);
        // Verify membership during and after deferred flushing
        for cluster in 0..10u64 {
            let prefix = (cluster + 1) << 16;
            for i in 0..200u64 {
                assert!(set.contains(prefix | i));
            }
        }
        // Validation performs full recursive pop0 check at all tree levels
        set.validate();
        assert_eq!(set.len(), 2000);
    }

    #[test]
    fn test_sequential_linear_leaf_cursor_bypass_and_upgrade() {
        let mut set = ExpanseSet::new();
        // Push 1000 sequential items across many linear leaves and bitmap upgrades
        for i in 0..1000u64 {
            assert!(set.insert(i));
            assert!(set.contains(i));
            assert_eq!(set.len(), i + 1);
        }
        set.validate();
        for i in 0..1000u64 {
            assert!(set.contains(i));
        }
        for i in 0..1000u64 {
            assert!(set.remove(i));
            assert!(!set.contains(i));
        }
        set.validate();
        assert!(set.is_empty());
        assert_eq!(set.mem_used(), 0);
    }

    #[test]
    fn test_from_iterator_and_extend() {
        let keys: Vec<u64> = (0..500u64).map(|i| i * 17).collect();
        let set: ExpanseSet = keys.iter().copied().collect();
        assert_eq!(set.len(), 500);
        set.validate();
        for &k in &keys {
            assert!(set.contains(k));
        }

        let mut extended = ExpanseSet::new();
        extended.extend(keys.iter().copied());
        assert_eq!(extended.len(), 500);
        extended.validate();
        for &k in &keys {
            assert!(extended.contains(k));
        }
    }

    #[test]
    fn test_fuzz_set_ops_crash_case() {
        let mut set = ExpanseSet::new();
        let k1 = 4268070197446520623u64;
        let k2 = 0xAABB_CCDD_EE00 + 29555u64;
        let k_c = 0x1122_3344_0000 + 37265u64;
        assert!(set.insert(k1));
        assert!(!set.contains(k_c));
        assert!(!set.contains(k_c));
        assert!(set.insert(k2));
        set.validate();
        assert!(set.contains(k1));
        assert!(set.contains(k2));
        assert!(set.remove(k1));
        assert!(set.remove(k2));
        assert!(set.is_empty());
    }

    #[test]
    fn test_contains_batch_against_single_contains() {
        let mut set = ExpanseSet::new();
        let mut all_keys = Vec::new();

        // 1. Empty set batch test
        let mut out = [true; 8];
        assert_eq!(set.contains_batch(&[1, 2, 3, 4, 5, 6, 7, 8], &mut out), 0);
        assert_eq!(out, [false; 8]);

        // 2. Populate diverse keys
        for i in 0..10_000u64 {
            let k = if i % 3 == 0 {
                i
            } else if i % 3 == 1 {
                i * 1000
            } else {
                i.wrapping_mul(0x1122_3344_5566_7788)
            };
            set.insert(k);
            all_keys.push(k);
        }

        let test_batch_sizes = [0, 1, 2, 7, 8, 9, 15, 16, 64, 100, 1000];
        for &size in &test_batch_sizes {
            if size > all_keys.len() {
                continue;
            }
            let query_keys: Vec<u64> = all_keys[..size]
                .iter()
                .enumerate()
                .map(|(idx, &k)| if idx % 3 == 0 { k + 1 } else { k })
                .collect();

            let mut batch_out = vec![false; size];
            let found_count = set.contains_batch(&query_keys, &mut batch_out);

            let mut expected_found = 0;
            for (idx, &k) in query_keys.iter().enumerate() {
                let single = set.contains(k);
                assert_eq!(batch_out[idx], single, "Mismatch for set key {}", k);
                if single {
                    expected_found += 1;
                }
            }
            assert_eq!(found_count, expected_found);
        }
    }

    // ---- Set algebra (issue #339) ----

    fn set_of(keys: &[u64]) -> ExpanseSet {
        let mut s = ExpanseSet::new();
        for &k in keys {
            s.insert(k);
        }
        s
    }

    /// Checks every native set-algebra kernel (cardinality + materializing +
    /// operators) against `BTreeSet`, and validates the invariants of every
    /// materialized result.
    fn check_algebra(a_keys: &[u64], b_keys: &[u64]) {
        let a = set_of(a_keys);
        let b = set_of(b_keys);
        let ma: BTreeSet<u64> = a_keys.iter().copied().collect();
        let mb: BTreeSet<u64> = b_keys.iter().copied().collect();

        let inter: u64 = ma.intersection(&mb).count() as u64;
        let uni: u64 = ma.union(&mb).count() as u64;
        let diff: u64 = ma.difference(&mb).count() as u64;
        let sym: u64 = ma.symmetric_difference(&mb).count() as u64;

        // Cardinality kernels (both directions; intersection/union/xor are
        // symmetric, difference is not).
        assert_eq!(a.intersection_len(&b), inter, "intersection_len");
        assert_eq!(b.intersection_len(&a), inter, "intersection_len rev");
        assert_eq!(a.union_len(&b), uni, "union_len");
        assert_eq!(b.union_len(&a), uni, "union_len rev");
        assert_eq!(a.difference_len(&b), diff, "difference_len");
        assert_eq!(b.difference_len(&a), mb.difference(&ma).count() as u64);
        assert_eq!(
            a.symmetric_difference_len(&b),
            sym,
            "symmetric_difference_len"
        );

        // Materializing ops + operator sugar; validate each result.
        let checks: [(ExpanseSet, Vec<u64>, &str); 4] = [
            (
                &a & &b,
                ma.intersection(&mb).copied().collect(),
                "intersection",
            ),
            (&a | &b, ma.union(&mb).copied().collect(), "union"),
            (&a - &b, ma.difference(&mb).copied().collect(), "difference"),
            (
                &a ^ &b,
                ma.symmetric_difference(&mb).copied().collect(),
                "symmetric_difference",
            ),
        ];
        for (got, expected, name) in checks {
            got.validate();
            assert_eq!(got.len(), expected.len() as u64, "{name} len");
            assert!(got.iter().eq(expected.iter().copied()), "{name} contents");
        }
    }

    fn build_dist(kind: u8, n: usize, seed: u64) -> Vec<u64> {
        let mut rng = XorShift(0x5EED_0000 ^ seed);
        let mut v: Vec<u64> = match kind {
            // dense contiguous run, offset by seed so pairs half-overlap
            0 => {
                let start = (seed % 4) * (n as u64 / 2).max(1);
                (start..start + n as u64).collect()
            }
            // clustered: bursts of 128 contiguous at random bases
            1 => {
                let universe = (n as u64 * 2).max(2);
                let mut out = Vec::new();
                while out.len() < n {
                    let base = (rng.next() % (universe / 128).max(1)) * 128;
                    for j in 0..128 {
                        out.push(base + j);
                    }
                }
                out.truncate(n);
                out
            }
            // sparse: uniform random over a wide universe
            2 => (0..n).map(|_| rng.next() % (n as u64 * 4).max(2)).collect(),
            // power-law-ish: concentrate on low IDs
            3 => (0..n)
                .map(|_| {
                    let r = rng.next() % 1000;
                    if r < 800 {
                        rng.next() % 256
                    } else {
                        rng.next() % (n as u64 * 4).max(2)
                    }
                })
                .collect(),
            // shard layout: (tenant << 40) | doc
            _ => {
                let mut out = Vec::new();
                for t in 0..16u64 {
                    for d in 0..(n as u64).div_ceil(16) {
                        out.push((t << 40) | d);
                    }
                }
                out.truncate(n);
                out
            }
        };
        v.sort_unstable();
        v.dedup();
        v
    }

    #[test]
    fn algebra_edge_cases() {
        check_algebra(&[], &[]);
        check_algebra(&[1], &[]);
        check_algebra(&[], &[1]);
        check_algebra(&[1], &[1]);
        check_algebra(&[1], &[2]);
        check_algebra(&[0, u64::MAX], &[0, u64::MAX]);
        check_algebra(&[0, 1, 2, 3], &[2, 3, 4, 5]);
        // Root-leaf vs tree (one side small, other promoted past 31).
        let big: Vec<u64> = (0..200u64).map(|k| k * 7).collect();
        check_algebra(&[0, 700, 1400], &big);
        check_algebra(&big, &[0, 700, 1400]);
    }

    #[test]
    fn algebra_distributions() {
        let sizes = if cfg!(miri) {
            &[64usize][..]
        } else {
            &[300usize, 4096][..]
        };
        for kind in 0u8..=4 {
            for &n in sizes {
                let a = build_dist(kind, n, 0);
                let b = build_dist(kind, n, 1);
                check_algebra(&a, &b);
            }
        }
    }

    #[test]
    fn algebra_skewed_sizes() {
        // |B| = |A| / 1000: the subtree-skipping case. A dense, B a sparse
        // sample drawn from A's universe (guaranteed partial overlap).
        let n = if cfg!(miri) { 256usize } else { 20_000 };
        for kind in 0u8..=2 {
            let a = build_dist(kind, n, 0);
            let mut rng = XorShift(0xB10B_0007);
            let nb = (n / 1000).max(4);
            let mut b: Vec<u64> = (0..nb)
                .map(|_| {
                    if rng.next().is_multiple_of(2) && !a.is_empty() {
                        a[(rng.next() as usize) % a.len()] // a hit
                    } else {
                        rng.next() % (n as u64 * 4).max(2) // maybe a miss
                    }
                })
                .collect();
            b.sort_unstable();
            b.dedup();
            check_algebra(&a, &b);
        }
    }

    #[test]
    fn algebra_disjoint_high_expanses() {
        // Sets whose keys live under different top-byte expanses: the lockstep
        // must skip the entire non-overlapping subtrees (intersection empty).
        let a: Vec<u64> = (0..500u64).collect();
        let b: Vec<u64> = (0..500u64).map(|k| (1u64 << 56) | k).collect();
        check_algebra(&a, &b);
        assert_eq!(set_of(&a).intersection_len(&set_of(&b)), 0);
    }

    #[test]
    fn kway_algebra_matches_btreeset() {
        use std::collections::BTreeSet;

        // k = 0
        assert_eq!(ExpanseSet::intersection_len_many(&[]), 0);
        assert_eq!(ExpanseSet::union_len_many(&[]), 0);
        assert!(ExpanseSet::intersection_many(&[]).is_empty());
        assert!(ExpanseSet::union_many(&[]).is_empty());

        let mut rng = XorShift(0xCAFE_BABE_0001);
        let k_values = [1, 2, 3, 5, 8];
        let n_values = if cfg!(miri) {
            vec![0, 5, 20]
        } else {
            vec![0, 10, 100, 1_000]
        };

        for &k in &k_values {
            for &n in &n_values {
                let mut btree_sets: Vec<BTreeSet<u64>> = Vec::with_capacity(k);
                let mut expanse_sets: Vec<ExpanseSet> = Vec::with_capacity(k);

                for i in 0..k {
                    let mut bset = BTreeSet::new();
                    let mut eset = ExpanseSet::new();
                    let count = if n == 0 {
                        0
                    } else {
                        (rng.next() as usize % n) + 1
                    };
                    for _ in 0..count {
                        // Mix of shared low range and random high range
                        let val = if rng.next().is_multiple_of(2) {
                            rng.next() % (n as u64 * 3).max(10)
                        } else {
                            rng.next() & 0x0000_FFFF_FFFF_FFFF
                        };
                        bset.insert(val);
                        eset.insert(val);
                    }
                    // Include empty set case occasionally
                    if i == k - 1 && n == 0 {
                        bset.clear();
                        eset = ExpanseSet::new();
                    }
                    btree_sets.push(bset);
                    expanse_sets.push(eset);
                }

                let eset_refs: Vec<&ExpanseSet> = expanse_sets.iter().collect();

                // Compute BTreeSet intersection
                let mut ref_and: BTreeSet<u64> = if btree_sets.is_empty() {
                    BTreeSet::new()
                } else {
                    btree_sets[0].clone()
                };
                for bs in &btree_sets[1..] {
                    ref_and = ref_and.intersection(bs).copied().collect();
                }

                // Compute BTreeSet union
                let mut ref_or: BTreeSet<u64> = BTreeSet::new();
                for bs in &btree_sets {
                    ref_or = ref_or.union(bs).copied().collect();
                }

                // Verify cardinality
                let obs_and_len = ExpanseSet::intersection_len_many(&eset_refs);
                let obs_or_len = ExpanseSet::union_len_many(&eset_refs);
                assert_eq!(
                    obs_and_len,
                    ref_and.len() as u64,
                    "k={} n={} intersection_len_many mismatch",
                    k,
                    n
                );
                assert_eq!(
                    obs_or_len,
                    ref_or.len() as u64,
                    "k={} n={} union_len_many mismatch",
                    k,
                    n
                );

                // Verify materialization
                let obs_and = ExpanseSet::intersection_many(&eset_refs);
                let obs_or = ExpanseSet::union_many(&eset_refs);

                assert_eq!(
                    obs_and.len(),
                    ref_and.len() as u64,
                    "k={} n={} intersection_many len mismatch",
                    k,
                    n
                );
                assert_eq!(
                    obs_or.len(),
                    ref_or.len() as u64,
                    "k={} n={} union_many len mismatch",
                    k,
                    n
                );

                let obs_and_keys: Vec<u64> = obs_and.iter().collect();
                let ref_and_keys: Vec<u64> = ref_and.into_iter().collect();
                assert_eq!(
                    obs_and_keys, ref_and_keys,
                    "k={} n={} intersection_many keys mismatch",
                    k, n
                );

                let obs_or_keys: Vec<u64> = obs_or.iter().collect();
                let ref_or_keys: Vec<u64> = ref_or.into_iter().collect();
                assert_eq!(
                    obs_or_keys, ref_or_keys,
                    "k={} n={} union_many keys mismatch",
                    k, n
                );
            }
        }
    }
}
