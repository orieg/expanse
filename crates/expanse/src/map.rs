//! Phase 6b: `ExpanseMap`, the public map-flavor tree (compat: JudyL).
//!
//! Root organization mirrors `ExpanseSet`: populations up to
//! [`crate::set::ROOT_LEAF_CAP`] live in a root leaf — here parallel
//! sorted-key and value arrays in one allocation — before a level-8 trie
//! exists. The tree condenses back into a root
//! leaf when its population falls one below the promotion boundary.

use crate::alloc::NodeAlloc;
#[cfg(feature = "std")]
use crate::bits::shared_word;
use crate::get;
use crate::mutate;
use crate::mutate_map;
use crate::node::{BranchL3, Edge};
use crate::set::ROOT_LEAF_CAP;
#[cfg(all(target_pointer_width = "64", feature = "std"))]
use crate::sync::RootSnapshot;
use crate::types::EdgeType;
use crate::types::Key;
use crate::validate::ExpanseStats;
use core::ptr::NonNull;
#[cfg(not(feature = "std"))]
use core_alloc::format;
#[cfg(not(feature = "std"))]
use core_alloc::string::String;
#[cfg(not(feature = "std"))]
use core_alloc::vec::Vec;

/// `repr(u64)` fixes the layout the concurrent string paths read through a
/// raw pointer (`MapCore::occ_snapshot_of`, #1086): a tag word, then the
/// variant's fields as a `repr(C)` struct. Same size and field offsets as
/// the default representation gave (24 bytes, fields at 8).
#[derive(Clone, Copy)]
#[repr(u64)]
enum Root {
    Empty = ROOT_EMPTY,
    /// One allocation: `pop` sorted keys, then `pop` values.
    ///
    /// A leaf never holds zero keys (that is [`Root::Empty`]), so `pop == 0`
    /// is the **hinted tree** (#1682): a tree whose keys all share their top
    /// byte, with `ptr` its top node, a level-8 `BranchL3` with exactly one
    /// child. The top edge is [`Root::hint_top`] of `ptr`, and the population
    /// lives in `MapCore::tree_pop` as for [`Root::Tree`]. The lookup, insert
    /// and removal entry points test the key's top byte against the child's
    /// digit ([`Root::hint_entry`]) and enter the walk at the child edge with
    /// seven undecoded bytes, without the top node's step. Every arm that
    /// matches a leaf handles `pop: 0` first.
    ///
    /// Held only by a tree whose allocator was never shared
    /// ([`Root::tree_of`]), so no concurrent reader or writer meets it. It is
    /// exact, not a cached guess: while a root is hinted the only walks that
    /// mutate the tree enter at the child, which cannot change the top node,
    /// and every other mutation first stores the [`Root::Tree`] the hint
    /// stands for.
    Leaf {
        ptr: NonNull<u8>,
        pop: usize,
    } = ROOT_LEAF,
    /// A level-8 trie; the population lives beside the root in
    /// `MapCore::tree_pop` (the JPM role) so the enum stays a plain `Copy`
    /// word pair — an atomic inside it would make every read of the root
    /// reload through memory.
    Tree {
        top: Edge,
    } = ROOT_TREE,
}

const ROOT_EMPTY: u64 = 0;
const ROOT_LEAF: u64 = 1;
const ROOT_TREE: u64 = 2;

impl Root {
    /// The `aux`/tag word of the top edge a hinted root stands for: a
    /// `BranchL3` tag over zero `aux` bytes.
    const HINT_AUX: u64 = (EdgeType::BranchL3.as_u8() as u64) << 56;

    /// The root for a tree whose top edge is `top`: the hinted form (see
    /// [`Root::Leaf`]) when the tree's allocator was never shared and `top`
    /// is a level-8 `BranchL3` with one child, [`Root::Tree`] otherwise.
    /// Called where a tree root is built, never on a lookup or mutation path.
    #[inline]
    fn tree_of(alloc: &NodeAlloc, top: Edge) -> Self {
        if !alloc.occ_enabled() && top.aux_word() == Self::HINT_AUX {
            // SAFETY: a BranchL3-tagged top edge references a live BranchL3.
            let hdr = unsafe { &(*top.node_ptr().cast::<BranchL3>()).hdr };
            if hdr.num == 1 && hdr.level == 8 {
                // SAFETY: a pointer edge's node pointer is not null.
                let ptr = unsafe { NonNull::new_unchecked(top.node_ptr()) };
                return Root::Leaf { ptr, pop: 0 };
            }
        }
        Root::Tree { top }
    }

    /// The top edge a hinted root stands for; `node` is its `ptr`.
    #[inline(always)]
    fn hint_top(node: NonNull<u8>) -> Edge {
        Edge::from_words(node.as_ptr(), Self::HINT_AUX)
    }

    /// The edge to enter a walk for `key` at, with seven undecoded bytes, on
    /// a hinted root whose `ptr` is `node`: the top node's one child, when
    /// its digit is `key`'s top byte. `None`: the tree holds no key with that
    /// top byte.
    ///
    /// # Safety
    /// `node` is the `ptr` of a hinted root: a live level-8 `BranchL3` with
    /// exactly one child.
    #[inline(always)]
    unsafe fn hint_entry(node: NonNull<u8>, key: Key) -> Option<*mut Edge> {
        let b = node.as_ptr().cast::<BranchL3>();
        // SAFETY: caller contract.
        unsafe {
            debug_assert!((*b).hdr.num == 1 && (*b).hdr.level == 8);
            if (*b).hdr.digits[0] == (key >> 56) as u8 {
                Some(&raw mut (*b).edges[0])
            } else {
                None
            }
        }
    }
}

/// `Root::Leaf` and `Root::Tree` as the primitive representation lays them
/// out: the tag word, then the variant's fields in declaration order.
#[repr(C)]
struct RootLeafLayout {
    tag: u64,
    ptr: *mut u8,
    pop: usize,
}

#[repr(C)]
struct RootTreeLayout {
    tag: u64,
    top: Edge,
}

const _: () = {
    assert!(core::mem::size_of::<Root>() == 24);
    assert!(core::mem::size_of::<Root>() == core::mem::size_of::<RootTreeLayout>());
    assert!(core::mem::size_of::<Root>() == core::mem::size_of::<RootLeafLayout>());
    assert!(core::mem::offset_of!(RootLeafLayout, ptr) == 8);
    assert!(core::mem::offset_of!(RootLeafLayout, pop) == 16);
    assert!(core::mem::offset_of!(RootTreeLayout, top) == 8);
};

/// A string node's sub-map root, read by readers while the node's lock
/// holder stores it (#1086, class 1): the three words of `Root`, and the
/// population word beside it, as atomics. Word 1 carries a pointer in both
/// variants that use it (the leaf's allocation, the top edge's word 0) and
/// is always accessed as an `AtomicPtr`; the others as `AtomicU64`.
///
/// The tag is stored last with `Release` and loaded with `Acquire`, so a
/// reader that sees a variant's tag sees the words that variant wrote
/// before it: an empty root leaves words 1 and 2 uninitialised, and without
/// the pairing a relaxed reader could load them. Every value read here is
/// still discarded unless the node's cover word validates afterwards.
#[cfg(all(target_pointer_width = "64", feature = "std"))]
mod root_word {
    use super::{ROOT_EMPTY, ROOT_LEAF, ROOT_TREE, Root};
    use core::sync::atomic::{
        AtomicPtr, AtomicU64,
        Ordering::{Acquire, Relaxed, Release},
    };

    /// # Safety
    /// `r` points to a live `Root`, with write permission (a pointer from
    /// the node, never from `&Root`): every load forms an atomic reference.
    #[inline(always)]
    pub(super) unsafe fn tag(r: *mut Root) -> u64 {
        // SAFETY: caller contract; the tag is word 0.
        unsafe { AtomicU64::from_ptr(r.cast::<u64>()).load(Acquire) }
    }

    /// Word 1: the leaf's allocation or the top edge's word 0.
    ///
    /// # Safety
    /// As [`tag`], and the caller loaded a tag that is not `ROOT_EMPTY`.
    #[inline(always)]
    pub(super) unsafe fn ptr(r: *mut Root) -> *mut u8 {
        // SAFETY: caller contract; word 1, 8-aligned inside `Root`.
        unsafe { AtomicPtr::from_ptr(r.cast::<u64>().add(1).cast::<*mut u8>()).load(Relaxed) }
    }

    /// Word 2: the leaf's population or the top edge's aux word.
    ///
    /// # Safety
    /// As [`ptr`].
    #[inline(always)]
    pub(super) unsafe fn third(r: *mut Root) -> u64 {
        // SAFETY: caller contract; word 2.
        unsafe { AtomicU64::from_ptr(r.cast::<u64>().add(2)).load(Relaxed) }
    }

    /// Stores `root` at `r`, its tag last.
    ///
    /// # Safety
    /// As [`tag`], and the caller holds the lock that makes it the root's
    /// one writer.
    #[inline(always)]
    pub(super) unsafe fn store(r: *mut Root, root: Root) {
        let w = r.cast::<u64>();
        let (t, words) = match root {
            Root::Empty => (ROOT_EMPTY, None),
            Root::Leaf { ptr, pop } => {
                // A hinted tree (#1682) is never shared, and this store is a
                // shared tree's.
                debug_assert!(pop != 0, "hinted root stored through a shared root word");
                (ROOT_LEAF, Some((ptr.as_ptr(), pop as u64)))
            }
            Root::Tree { top } => (ROOT_TREE, Some((top.node_ptr(), top.aux_word()))),
        };
        // SAFETY: caller contract; words 1 and 2, then word 0.
        unsafe {
            if let Some((p, x)) = words {
                AtomicPtr::from_ptr(w.add(1).cast::<*mut u8>()).store(p, Relaxed);
                AtomicU64::from_ptr(w.add(2)).store(x, Relaxed);
            }
            AtomicU64::from_ptr(w).store(t, Release);
        }
    }

    /// # Safety
    /// `p` points to a live core's `tree_pop`, with write permission.
    #[inline(always)]
    pub(super) unsafe fn tree_pop(p: *const u64) -> u64 {
        // SAFETY: caller contract.
        unsafe { AtomicU64::from_ptr(p.cast_mut()).load(Relaxed) }
    }

    /// # Safety
    /// As [`tree_pop`], and the caller is the one writer.
    #[inline(always)]
    pub(super) unsafe fn store_tree_pop(p: *mut u64, v: u64) {
        // SAFETY: caller contract.
        unsafe { AtomicU64::from_ptr(p).store(v, Relaxed) }
    }
}

/// The map engine core: root organization plus every walk and mutation,
/// with **no owned allocator and no owned insert-path cache** — both are
/// passed in per call (issue #363 Step A).
///
/// [`ExpanseMap`] wraps one core with its own [`NodeAlloc`] and path
/// cache, forwarding through `#[inline(always)]` shims so the compiled
/// public paths are identical to the pre-split layout. `ExpanseStrMap`
/// embeds a bare core per sub-trie node and passes the **one allocator
/// shared across the whole string map**, which is what shrinks a
/// `StrNode` from ~700 bytes (embedded allocator + path cache) to the
/// size of this struct.
///
/// A core frees nothing on drop — it cannot, without its allocator — so
/// every owner must route teardown through [`Self::clear`] (or the
/// pathless twin) with the allocator that produced the core's nodes.
pub(crate) struct MapCore {
    root: Root,
    /// Total population while `root` is a `Tree` (the JPM role). A plain
    /// word, and on an unshared tree the population itself. A shared tree
    /// counts in its wrapper's sharded counter (`sync::ShardedTreePop`),
    /// which optimistic writers bump directly; a covered write folds the
    /// change it makes here back into that counter, so on a shared tree this
    /// field lags the population between covered writes.
    tree_pop: u64,
}

/// A sparse, dynamic map from `u64` keys to `u64` values (compat: JudyL).
///
/// Adaptive expanse-partitioned trie: memory stays near-proportional to
/// population across sequential, random, clustered, and sparse key
/// distributions, and lookups run in at most eight digit steps.
pub struct ExpanseMap {
    core: MapCore,
    alloc: NodeAlloc,
    path: core::cell::UnsafeCell<crate::mutate_map::InsertPathMap>,
}

// SAFETY: as for `ExpanseSet` — exclusive ownership of all reachable
// allocations; not `Sync`, shared access goes through `SyncExpanseMap`.
unsafe impl Send for ExpanseMap {}

// SAFETY: Scaffolding for Stage B multi-writer OLC (PR #815 engine prep).
// The OlcEngine contract specifies the protocol invariants that the PR 5 engine
// implementation fulfils; no multi-writer mutations are executed or bounded by
// this marker trait yet.
#[cfg(feature = "std")]
unsafe impl crate::occ::OlcEngine for ExpanseMap {}

/// Allocation size of a root leaf holding `pop` entries: a class-sized
/// key area followed by a class-sized value area. Class-sizing (as the
/// trie's linear leaves already do) means consecutive inserts and
/// deletes shift in place instead of reallocating on every operation —
/// without it, every map a C caller keeps under 32 entries paid a
/// malloc, a full copy and a free per insert (issue #1).
fn leaf_size(pop: usize) -> usize {
    16 * crate::leaf::cap_class(pop)
}

/// Offset of the value area inside a root leaf of `pop` entries. Keyed
/// to the capacity class, not the population, so it does not move when
/// the population changes within a class.
///
/// **This is the single definition of the root-leaf layout.** It is
/// `pub(crate)` because the concurrent read path in `sync` must use the
/// same rule: when this was duplicated there, the two copies drifted the
/// moment capacity classes arrived and readers returned a neighbouring
/// key's value (caught by `sync::tests::concurrent_readers_under_churn`
/// on aarch64). Anything that needs the value area asks here.
pub(crate) fn leaf_values_offset(pop: usize) -> usize {
    8 * crate::leaf::cap_class(pop)
}

/// Evaluates `$op` with `$this` bound to `$m`, and counts a root-state
/// change (diagnostic builds only). A macro rather than a method taking a
/// closure: the plain insert and remove bodies then reach their callers
/// through `#[inline(always)]` functions alone, and never through a closure
/// call whose inlining LLVM decides by heuristic, a decision that moves with
/// the size of unrelated code in the crate (Refs #1086).
macro_rules! noting_root_rewrite {
    ($this:expr, $m:ident => $op:expr) => {{
        let $m = $this;
        #[cfg(feature = "occ-stats")]
        let before = $m.root_fingerprint();
        let r = $op;
        #[cfg(feature = "occ-stats")]
        if $m.root_fingerprint() != before {
            crate::occ_stats::note_root_rewrite();
        }
        r
    }};
}

/// The three sharing modes an engine call is monomorphized for (#568 PR 3):
/// unshared; shared with the engine covering the root (`SyncExpanseSet`,
/// `SyncExpanseMap`: brief per-node brackets); shared with the wrapper
/// holding the tree word for the whole operation (the string, bytes and
/// blob wrappers' inner trees: nested brackets, the protocol their readers
/// are built for). Decided once per operation, exactly where the runtime
/// dispatch always sat, so the unshared path pays one load and one branch.
macro_rules! by_mode {
    ($alloc:expr, $obj:ident . $field:ident . $method:ident $args:tt) => {
        if $alloc.occ_enabled() {
            if $alloc.engine_covers_root() {
                $obj.$field.$method::<true, false> $args
            } else {
                $obj.$field.$method::<true, true> $args
            }
        } else {
            $obj.$field.$method::<false, false> $args
        }
    };
    ($alloc:expr, 1 $obj:ident . $field:ident . $method:ident $args:tt) => {
        if $alloc.occ_enabled() {
            $obj.$field.$method::<true> $args
        } else {
            $obj.$field.$method::<false> $args
        }
    };
    ($alloc:expr, $obj:ident . $method:ident $args:tt) => {
        if $alloc.occ_enabled() {
            if $alloc.engine_covers_root() {
                $obj.$method::<true, false> $args
            } else {
                $obj.$method::<true, true> $args
            }
        } else {
            $obj.$method::<false, false> $args
        }
    };
    ($alloc:expr, 1 $obj:ident . $method:ident $args:tt) => {
        if $alloc.occ_enabled() {
            $obj.$method::<true> $args
        } else {
            $obj.$method::<false> $args
        }
    };
    // With a leading const argument of the call's own (`KEEP`).
    ($alloc:expr, $call:ident::<$k:literal> $args:tt) => {
        if $alloc.occ_enabled() {
            if $alloc.engine_covers_root() {
                $call::<$k, true, false> $args
            } else {
                $call::<$k, true, true> $args
            }
        } else {
            $call::<$k, false, false> $args
        }
    };
    ($alloc:expr, $call:ident $args:tt) => {
        if $alloc.occ_enabled() {
            if $alloc.engine_covers_root() {
                $call::<true, false> $args
            } else {
                $call::<true, true> $args
            }
        } else {
            $call::<false, false> $args
        }
    };
}

// One definition for the set and map engines (`set.rs` imports both).
pub(crate) use {by_mode, noting_root_rewrite};

/// The tree arm of insert, per sharing mode: the engine call and a plain
/// bump of `tree_pop` (on a shared tree the covered write folds it into the
/// wrapper's counter).
#[inline(always)]
fn tree_insert<const KEEP: bool, const OCC: bool, const NESTED: bool>(
    alloc: &NodeAlloc,
    tree_pop: &mut u64,
    path: &mut crate::mutate_map::InsertPathMap,
    top: &mut Edge,
    key: Key,
    val: u64,
    level: u8,
) -> (Option<u64>, *mut u64) {
    // SAFETY: trie maintained/owned by this map's engine.
    let r = unsafe {
        mutate_map::map_insert_with_path::<KEEP, OCC, NESTED>(
            alloc,
            top,
            key,
            val,
            level,
            path,
            crate::occ::Cover::Tree,
        )
    };
    if r.0.is_none() {
        *tree_pop += 1;
    }
    r
}

/// The tree arm of insert on a hinted root (#1682) whose top node is `node`:
/// the walk enters at the top node's one child with seven undecoded bytes
/// when `key`'s top byte is that child's digit. Otherwise the key opens a
/// second top-level expanse: the root becomes the [`Root::Tree`] the hint
/// stands for, and the walk starts at its top edge.
///
/// One engine call for both, on an edge and a level chosen first, so the
/// hinted arm adds one call site to its caller and not two.
#[inline(always)]
fn hinted_insert<const KEEP: bool, const NESTED: bool>(
    alloc: &NodeAlloc,
    root: &mut Root,
    tree_pop: &mut u64,
    path: &mut crate::mutate_map::InsertPathMap,
    node: NonNull<u8>,
    key: Key,
    val: u64,
) -> (Option<u64>, *mut u64) {
    // SAFETY: `node` is a hinted root's top node, per the caller.
    let (edge, level): (&mut Edge, u8) = match unsafe { Root::hint_entry(node, key) } {
        // SAFETY: the top node's one child slot, live while the tree is, and
        // reached by this exclusive borrow of the root alone.
        Some(child) => (unsafe { &mut *child }, 7),
        None => {
            *root = Root::Tree {
                top: Root::hint_top(node),
            };
            let Root::Tree { top } = root else {
                unreachable!()
            };
            (top, 8)
        }
    };
    tree_insert::<KEEP, false, NESTED>(alloc, tree_pop, path, edge, key, val, level)
}

/// The tree arm of remove, per sharing mode: `(removed value, population
/// after)`, `u64::MAX` when nothing was removed.
#[inline(always)]
fn tree_remove<const OCC: bool, const NESTED: bool>(
    alloc: &NodeAlloc,
    tree_pop: &mut u64,
    top: &mut Edge,
    key: Key,
    level: u8,
) -> (Option<u64>, u64) {
    // SAFETY: trie maintained/owned by this map's engine.
    // A shared tree's removal is the raw-pointer copy (#1086), chosen here
    // rather than inside the plain body, which serves every plain tree.
    let old = unsafe {
        if OCC {
            mutate_map::map_remove_occ::<true, NESTED>(
                alloc,
                &raw mut *top,
                key,
                level,
                crate::occ::Cover::Tree,
            )
        } else {
            mutate_map::map_remove::<false, NESTED>(alloc, top, key, level, crate::occ::Cover::Tree)
        }
    };
    let now = if old.is_none() {
        u64::MAX
    } else {
        *tree_pop -= 1;
        *tree_pop
    };
    (old, now)
}

/// [`MapCore::root_fingerprint`] of a root value.
#[cfg(feature = "occ-stats")]
fn root_fingerprint_of(root: &Root) -> (u8, u64, u64) {
    match root {
        Root::Empty => (0, 0, 0),
        Root::Leaf { ptr, .. } => (1, ptr.as_ptr() as u64, 0),
        Root::Tree { top, .. } => (2, top.word0(), top.aux_word()),
    }
}

/// What an insert into a root in leaf or empty state decided: the value it
/// replaced, and the root and tree population to store (`None`: unchanged).
struct LeafStateInsert {
    old: Option<u64>,
    root: Option<Root>,
    tree_pop: Option<u64>,
}

/// The insert of `key → val` into `root`, which is empty or a root leaf, as
/// a value: it allocates, frees and writes the leaf's heap areas, and returns
/// the root to store rather than storing it. One body for the owner's
/// `&mut MapCore` path and for a string node's cover holder, which stores
/// through a raw pointer because readers copy the core meanwhile (#1086).
#[inline(always)]
fn leaf_state_insert<const OCC: bool, const NESTED: bool>(
    root: Root,
    alloc: &NodeAlloc,
    key: Key,
    val: u64,
    path: &mut crate::mutate_map::InsertPathMap,
) -> LeafStateInsert {
    match root {
        Root::Empty => {
            let ptr = alloc.alloc_bytes_dispatch::<OCC>(leaf_size(1));
            // SAFETY: fresh allocation: key slot then value slot.
            unsafe {
                ptr.as_ptr().cast::<u64>().write(key);
                ptr.as_ptr()
                    .add(leaf_values_offset(1))
                    .cast::<u64>()
                    .write(val);
            }
            LeafStateInsert {
                old: None,
                root: Some(Root::Leaf { ptr, pop: 1 }),
                tree_pop: None,
            }
        }
        Root::Leaf { ptr, pop } => {
            // A hinted tree (#1682) is routed before any leaf-state call.
            debug_assert!(pop != 0, "hinted root in a leaf-state call");
            let (keys, vals) = MapCore::leaf_parts(ptr, pop);
            let (hit, at) = if pop > 0 {
                let last = keys[pop - 1];
                if key > last {
                    (false, pop)
                } else if key == last {
                    (true, pop - 1)
                } else {
                    match keys.binary_search(&key) {
                        Ok(pos) => (true, pos),
                        Err(pos) => (false, pos),
                    }
                }
            } else {
                (false, 0)
            };
            if hit {
                // SAFETY: in-place value swap.
                unsafe {
                    let slot = vals.add(at);
                    let old = *slot;
                    slot.write(val);
                    return LeafStateInsert {
                        old: Some(old),
                        root: None,
                        tree_pop: None,
                    };
                }
            }
            if pop < ROOT_LEAF_CAP {
                if leaf_size(pop + 1) == leaf_size(pop) {
                    // Spare class capacity: shift both areas in
                    // place, no allocation and no copy of the
                    // whole leaf.
                    // SAFETY: same class, so the areas keep their
                    // offsets and the extra slot is in bounds.
                    unsafe {
                        let base = ptr.as_ptr().cast::<u64>();
                        core::ptr::copy(base.add(at), base.add(at + 1), pop - at);
                        base.add(at).write(key);
                        let v = ptr.as_ptr().add(leaf_values_offset(pop)).cast::<u64>();
                        core::ptr::copy(v.add(at), v.add(at + 1), pop - at);
                        v.add(at).write(val);
                    }
                    return LeafStateInsert {
                        old: None,
                        root: Some(Root::Leaf { ptr, pop: pop + 1 }),
                        tree_pop: None,
                    };
                }
                let new = alloc.alloc_bytes_dispatch::<OCC>(leaf_size(pop + 1));
                // SAFETY: copy keys and values around the insertion
                // point into the fresh (pop + 1)-entry leaf.
                unsafe {
                    let nk = new.as_ptr().cast::<u64>();
                    nk.copy_from_nonoverlapping(keys.as_ptr(), at);
                    nk.add(at).write(key);
                    nk.add(at + 1)
                        .copy_from_nonoverlapping(keys.as_ptr().add(at), pop - at);
                    let nv = new.as_ptr().add(leaf_values_offset(pop + 1)).cast::<u64>();
                    nv.copy_from_nonoverlapping(vals, at);
                    nv.add(at).write(val);
                    nv.add(at + 1)
                        .copy_from_nonoverlapping(vals.add(at), pop - at);
                    alloc.free_bytes_dispatch::<OCC>(ptr, leaf_size(pop));
                }
                LeafStateInsert {
                    old: None,
                    root: Some(Root::Leaf {
                        ptr: new,
                        pop: pop + 1,
                    }),
                    tree_pop: None,
                }
            } else {
                let top = promote_leaf::<OCC, NESTED>(alloc, keys, vals, key, val, path);
                // SAFETY: old root leaf no longer referenced.
                unsafe { alloc.free_bytes_dispatch::<OCC>(ptr, leaf_size(pop)) };
                LeafStateInsert {
                    old: None,
                    root: Some(Root::Tree { top }),
                    tree_pop: Some(pop as u64 + 1),
                }
            }
        }
        Root::Tree { .. } => unreachable!("leaf_state_insert on a tree root"),
    }
}

/// The slot of `key` among a root leaf's sorted `keys`: the search
/// `<[u64]>::binary_search` runs, written out so that it is always inlined.
/// The library's is an ordinary `#[inline]` function whose inlining LLVM
/// decides by the size of the caller; inside the string map's plain removal
/// it was outlined once that body changed, and the call cost the
/// `strmap_oscillate` arm instructions on every removal (#1191).
#[inline(always)]
fn root_leaf_find(keys: &[u64], key: Key) -> Option<usize> {
    let mut size = keys.len();
    if size == 0 {
        return None;
    }
    let mut base = 0usize;
    while size > 1 {
        let half = size / 2;
        let mid = base + half;
        // SAFETY: `mid < base + size <= keys.len()`.
        if unsafe { *keys.get_unchecked(mid) } <= key {
            base = mid;
        }
        size -= half;
    }
    // SAFETY: `base < keys.len()`, which is not 0.
    (unsafe { *keys.get_unchecked(base) } == key).then_some(base)
}

/// The removal of `key` from `root`, which is empty or a root leaf, as a
/// value: the value removed, and the root to store (`None`: unchanged). The
/// twin of [`leaf_state_insert`].
#[inline(always)]
fn leaf_state_remove<const OCC: bool>(
    root: Root,
    alloc: &NodeAlloc,
    key: Key,
) -> (Option<u64>, Option<Root>) {
    match root {
        Root::Empty => (None, None),
        Root::Leaf { ptr, pop } => {
            // A hinted tree (#1682) is routed before any leaf-state call.
            debug_assert!(pop != 0, "hinted root in a leaf-state call");
            let (keys, vals) = MapCore::leaf_parts(ptr, pop);
            let Some(at) = root_leaf_find(keys, key) else {
                return (None, None);
            };
            // SAFETY: in-bounds value read.
            let old = unsafe { *vals.add(at) };
            if pop == 1 {
                // SAFETY: last entry removed; free the leaf.
                unsafe { alloc.free_bytes_dispatch::<OCC>(ptr, leaf_size(1)) };
                (Some(old), Some(Root::Empty))
            } else if crate::leaf::cap_class(pop - 1) == crate::leaf::cap_class(pop) {
                // Fast path: capacity class unchanged — shift surviving entries in-place.
                // SAFETY: in-place shift inside class-sized buffer.
                unsafe {
                    let nk = ptr.as_ptr().cast::<u64>();
                    core::ptr::copy(nk.add(at + 1), nk.add(at), pop - 1 - at);
                    core::ptr::copy(vals.add(at + 1), vals.add(at), pop - 1 - at);
                }
                (Some(old), Some(Root::Leaf { ptr, pop: pop - 1 }))
            } else {
                let new = alloc.alloc_bytes_dispatch::<OCC>(leaf_size(pop - 1));
                // SAFETY: copy the surviving keys/values into the
                // smaller leaf.
                unsafe {
                    let nk = new.as_ptr().cast::<u64>();
                    nk.copy_from_nonoverlapping(keys.as_ptr(), at);
                    nk.add(at)
                        .copy_from_nonoverlapping(keys.as_ptr().add(at + 1), pop - 1 - at);
                    let nv = new.as_ptr().add(leaf_values_offset(pop - 1)).cast::<u64>();
                    nv.copy_from_nonoverlapping(vals, at);
                    nv.add(at)
                        .copy_from_nonoverlapping(vals.add(at + 1), pop - 1 - at);
                    alloc.free_bytes_dispatch::<OCC>(ptr, leaf_size(pop));
                }
                (
                    Some(old),
                    Some(Root::Leaf {
                        ptr: new,
                        pop: pop - 1,
                    }),
                )
            }
        }
        Root::Tree { .. } => unreachable!("leaf_state_remove on a tree root"),
    }
}

/// [`leaf_state_insert`] for a string node's cover holder, whose readers
/// load the root leaf while it stores (#1086): the stores into a live leaf
/// are atomic words (`bits::shared_word`). A copy rather than the generic
/// body's `OCC = true` instance, because `by_mode!` compiles that instance
/// into plain callers and changing it moved their code generation.
///
/// The insert of `key → val` into `root`, which is empty or a root leaf, as
/// a value: it allocates, frees and writes the leaf's heap areas, and returns
/// the root to store rather than storing it. One body for the owner's
/// `&mut MapCore` path and for a string node's cover holder, which stores
/// through a raw pointer because readers copy the core meanwhile (#1086).
#[cfg(all(target_pointer_width = "64", feature = "std"))]
#[inline(always)]
fn leaf_state_insert_shared(
    root: Root,
    alloc: &NodeAlloc,
    key: Key,
    val: u64,
    path: &mut crate::mutate_map::InsertPathMap,
) -> LeafStateInsert {
    match root {
        Root::Empty => {
            let ptr = alloc.alloc_bytes_dispatch::<true>(leaf_size(1));
            // SAFETY: fresh allocation: key slot then value slot.
            unsafe {
                ptr.as_ptr().cast::<u64>().write(key);
                ptr.as_ptr()
                    .add(leaf_values_offset(1))
                    .cast::<u64>()
                    .write(val);
            }
            LeafStateInsert {
                old: None,
                root: Some(Root::Leaf { ptr, pop: 1 }),
                tree_pop: None,
            }
        }
        Root::Leaf { ptr, pop } => {
            // A hinted tree (#1682) is routed before any leaf-state call.
            debug_assert!(pop != 0, "hinted root in a leaf-state call");
            let (keys, vals) = MapCore::leaf_parts(ptr, pop);
            let (hit, at) = if pop > 0 {
                let last = keys[pop - 1];
                if key > last {
                    (false, pop)
                } else if key == last {
                    (true, pop - 1)
                } else {
                    match keys.binary_search(&key) {
                        Ok(pos) => (true, pos),
                        Err(pos) => (false, pos),
                    }
                }
            } else {
                (false, 0)
            };
            if hit {
                // SAFETY: in-place value swap.
                unsafe {
                    let slot = vals.add(at);
                    let old = *slot;
                    shared_word::store::<true>(slot, val);
                    return LeafStateInsert {
                        old: Some(old),
                        root: None,
                        tree_pop: None,
                    };
                }
            }
            if pop < ROOT_LEAF_CAP {
                if leaf_size(pop + 1) == leaf_size(pop) {
                    // Spare class capacity: shift both areas in
                    // place, no allocation and no copy of the
                    // whole leaf.
                    // SAFETY: same class, so the areas keep their
                    // offsets and the extra slot is in bounds.
                    unsafe {
                        let base = ptr.as_ptr().cast::<u64>();
                        shared_word::shift_up::<true>(base, at, pop - at);
                        shared_word::store::<true>(base.add(at), key);
                        let v = ptr.as_ptr().add(leaf_values_offset(pop)).cast::<u64>();
                        shared_word::shift_up::<true>(v, at, pop - at);
                        shared_word::store::<true>(v.add(at), val);
                    }
                    return LeafStateInsert {
                        old: None,
                        root: Some(Root::Leaf { ptr, pop: pop + 1 }),
                        tree_pop: None,
                    };
                }
                let new = alloc.alloc_bytes_dispatch::<true>(leaf_size(pop + 1));
                // SAFETY: copy keys and values around the insertion
                // point into the fresh (pop + 1)-entry leaf.
                unsafe {
                    let nk = new.as_ptr().cast::<u64>();
                    nk.copy_from_nonoverlapping(keys.as_ptr(), at);
                    nk.add(at).write(key);
                    nk.add(at + 1)
                        .copy_from_nonoverlapping(keys.as_ptr().add(at), pop - at);
                    let nv = new.as_ptr().add(leaf_values_offset(pop + 1)).cast::<u64>();
                    nv.copy_from_nonoverlapping(vals, at);
                    nv.add(at).write(val);
                    nv.add(at + 1)
                        .copy_from_nonoverlapping(vals.add(at), pop - at);
                    alloc.free_bytes_dispatch::<true>(ptr, leaf_size(pop));
                }
                LeafStateInsert {
                    old: None,
                    root: Some(Root::Leaf {
                        ptr: new,
                        pop: pop + 1,
                    }),
                    tree_pop: None,
                }
            } else {
                let top = promote_leaf::<true, true>(alloc, keys, vals, key, val, path);
                // SAFETY: old root leaf no longer referenced.
                unsafe { alloc.free_bytes_dispatch::<true>(ptr, leaf_size(pop)) };
                LeafStateInsert {
                    old: None,
                    root: Some(Root::Tree { top }),
                    tree_pop: Some(pop as u64 + 1),
                }
            }
        }
        Root::Tree { .. } => unreachable!("leaf_state_insert on a tree root"),
    }
}

/// [`leaf_state_remove`] for a string node's cover holder; as
/// [`leaf_state_insert_shared`].
///
/// The removal of `key` from `root`, which is empty or a root leaf, as a
/// value: the value removed, and the root to store (`None`: unchanged). The
/// twin of [`leaf_state_insert`].
#[cfg(all(target_pointer_width = "64", feature = "std"))]
#[inline(always)]
fn leaf_state_remove_shared(
    root: Root,
    alloc: &NodeAlloc,
    key: Key,
) -> (Option<u64>, Option<Root>) {
    match root {
        Root::Empty => (None, None),
        Root::Leaf { ptr, pop } => {
            // A hinted tree (#1682) is routed before any leaf-state call.
            debug_assert!(pop != 0, "hinted root in a leaf-state call");
            let (keys, vals) = MapCore::leaf_parts(ptr, pop);
            let Ok(at) = keys.binary_search(&key) else {
                return (None, None);
            };
            // SAFETY: in-bounds value read.
            let old = unsafe { *vals.add(at) };
            if pop == 1 {
                // SAFETY: last entry removed; free the leaf.
                unsafe { alloc.free_bytes_dispatch::<true>(ptr, leaf_size(1)) };
                (Some(old), Some(Root::Empty))
            } else if crate::leaf::cap_class(pop - 1) == crate::leaf::cap_class(pop) {
                // Fast path: capacity class unchanged — shift surviving entries in-place.
                // SAFETY: in-place shift inside class-sized buffer.
                unsafe {
                    let nk = ptr.as_ptr().cast::<u64>();
                    shared_word::shift_down::<true>(nk, at, pop - 1 - at);
                    shared_word::shift_down::<true>(vals, at, pop - 1 - at);
                }
                (Some(old), Some(Root::Leaf { ptr, pop: pop - 1 }))
            } else {
                let new = alloc.alloc_bytes_dispatch::<true>(leaf_size(pop - 1));
                // SAFETY: copy the surviving keys/values into the
                // smaller leaf.
                unsafe {
                    let nk = new.as_ptr().cast::<u64>();
                    nk.copy_from_nonoverlapping(keys.as_ptr(), at);
                    nk.add(at)
                        .copy_from_nonoverlapping(keys.as_ptr().add(at + 1), pop - 1 - at);
                    let nv = new.as_ptr().add(leaf_values_offset(pop - 1)).cast::<u64>();
                    nv.copy_from_nonoverlapping(vals, at);
                    nv.add(at)
                        .copy_from_nonoverlapping(vals.add(at + 1), pop - 1 - at);
                    alloc.free_bytes_dispatch::<true>(ptr, leaf_size(pop));
                }
                (
                    Some(old),
                    Some(Root::Leaf {
                        ptr: new,
                        pop: pop - 1,
                    }),
                )
            }
        }
        Root::Tree { .. } => unreachable!("leaf_state_remove on a tree root"),
    }
}

/// The root-leaf promotion, per sharing mode (see `set::promote_leaf`).
#[inline(always)]
fn promote_leaf<const OCC: bool, const NESTED: bool>(
    alloc: &NodeAlloc,
    keys: &[u64],
    vals: *const u64,
    key: Key,
    val: u64,
    path: &mut crate::mutate_map::InsertPathMap,
) -> Edge {
    let mut top = Edge::NULL;
    let mut scratch = 0u32;
    let cover = if OCC {
        crate::occ::Cover::Node(&raw mut scratch)
    } else {
        crate::occ::Cover::Tree
    };
    for (at, &k) in keys.iter().enumerate() {
        // SAFETY: trie built and owned by `alloc`; values read in-bounds.
        let prev = unsafe {
            mutate_map::map_insert::<false, OCC, NESTED>(
                alloc,
                &mut top,
                k,
                *vals.add(at),
                8,
                cover,
            )
        };
        debug_assert!(prev.0.is_none());
    }
    // SAFETY: same trie; populate path for subsequent sequential/clustered inserts.
    let prev = unsafe {
        mutate_map::map_insert_with_path::<false, OCC, NESTED>(
            alloc, &mut top, key, val, 8, path, cover,
        )
    };
    debug_assert!(prev.0.is_none());
    top
}

impl MapCore {
    /// An empty core.
    pub(crate) const fn new() -> Self {
        Self {
            root: Root::Empty,
            tree_pop: 0,
        }
    }

    /// The offsets, and the values, of the two words [`Self::new`] writes:
    /// the root's tag (word 0 of the `repr(u64)` `Root`) and the population.
    /// An empty root leaves its payload words unwritten. For tests that check
    /// a core written over a block that was not zeroed
    /// (`strmap::tests::shell_is_fully_written_over_a_stale_block`).
    #[cfg(test)]
    pub(crate) const NEW_WORDS: [(usize, u64); 2] = [
        (core::mem::offset_of!(MapCore, root), ROOT_EMPTY),
        (core::mem::offset_of!(MapCore, tree_pop), 0),
    ];

    /// Number of keys in the map.
    #[inline(always)]
    #[must_use]
    pub(crate) fn len(&self) -> u64 {
        match &self.root {
            Root::Empty => 0,
            // A hinted tree (#1682) counts as a tree does.
            Root::Leaf { pop: 0, .. } | Root::Tree { .. } => self.tree_pop,
            Root::Leaf { pop, .. } => *pop as u64,
        }
    }

    /// True when the root is a hinted tree (#1682); see [`Root::Leaf`].
    #[cfg(test)]
    pub(crate) fn root_is_hinted(&self) -> bool {
        matches!(self.root, Root::Leaf { pop: 0, .. })
    }

    /// True when no keys are present.
    #[inline(always)]
    #[must_use]
    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn leaf_parts(ptr: NonNull<u8>, pop: usize) -> (&'static [u64], *mut u64) {
        // SAFETY: the root leaf holds `pop` keys in a class-sized area,
        // then `pop` values in a second class-sized area, both 8-aligned
        // (allocations are cache-line aligned). The lifetime is scoped by
        // callers to the borrow of self.
        unsafe {
            (
                core::slice::from_raw_parts(ptr.as_ptr().cast::<u64>(), pop),
                ptr.as_ptr().add(leaf_values_offset(pop)).cast::<u64>(),
            )
        }
    }

    /// The slot of `key` in a root leaf of `pop` sorted keys at `kptr`, for
    /// [`Self::get_near`]: the search [`Self::get`] inlines, kept as a copy
    /// so `get` compiles exactly as it does without `get_near`.
    ///
    /// # Safety
    ///
    /// `kptr` points to a live root leaf's `pop` keys.
    #[inline(always)]
    unsafe fn root_leaf_slot(kptr: *const u64, pop: usize, key: Key) -> Option<usize> {
        let at = if pop <= 4 {
            // SAFETY: root leaf holds `pop` keys.
            unsafe {
                if pop >= 1 && *kptr == key {
                    0
                } else if pop >= 2 && *kptr.add(1) == key {
                    1
                } else if pop >= 3 && *kptr.add(2) == key {
                    2
                } else if pop >= 4 && *kptr.add(3) == key {
                    3
                } else {
                    return None;
                }
            }
        } else if pop <= 8 {
            // SAFETY: root leaf holds `pop` keys.
            unsafe {
                if *kptr == key {
                    0
                } else if *kptr.add(1) == key {
                    1
                } else if *kptr.add(2) == key {
                    2
                } else if *kptr.add(3) == key {
                    3
                } else if pop >= 5 && *kptr.add(4) == key {
                    4
                } else if pop >= 6 && *kptr.add(5) == key {
                    5
                } else if pop >= 7 && *kptr.add(6) == key {
                    6
                } else if pop >= 8 && *kptr.add(7) == key {
                    7
                } else {
                    return None;
                }
            }
        } else {
            // SAFETY: root leaf holds `pop` keys.
            let keys = unsafe { core::slice::from_raw_parts(kptr, pop) };
            keys.binary_search(&key).ok()?
        };
        Some(at)
    }

    /// [`Self::get`] that also hands the found key's leaf position to
    /// `found`, whose result it returns: the ordered string searches use it
    /// to take the found key's neighbour without a second descent
    /// ([`get::LeafPos::neighbour`]); `miss` when `key` is absent. Nothing
    /// is read for the position unless `found` uses it.
    #[inline(always)]
    pub(crate) fn get_near<R: Copy, F: get::OnFound<R>>(&self, key: Key, miss: R, found: F) -> R {
        match &self.root {
            Root::Empty => miss,
            // A hinted tree (#1682): the walk starts at the top edge the hint
            // stands for.
            Root::Leaf { ptr, pop: 0 } => {
                let top = &Root::hint_top(*ptr);
                // SAFETY: the top edge of this map's live hinted tree; as the
                // tree arm below.
                unsafe { get::get_map_near(top, key, 8, miss, found) }
            }
            Root::Leaf { ptr, pop } => {
                let pop = *pop;
                let kptr = ptr.as_ptr().cast::<u64>();
                // SAFETY: root leaf holds `pop` keys.
                let Some(at) = (unsafe { Self::root_leaf_slot(kptr, pop, key) }) else {
                    return miss;
                };
                // SAFETY: root leaf values live at values offset.
                let vptr = unsafe { ptr.as_ptr().add(leaf_values_offset(pop)).cast::<u64>() };
                // SAFETY: `at < pop` values live behind the keys.
                let v = unsafe { *vptr.add(at) };
                found.found(
                    v,
                    get::LeafPos {
                        keys: kptr.cast_const().cast::<u8>(),
                        vals: vptr.cast_const(),
                        slot: at,
                        pop,
                        kb: 8,
                    },
                )
            }
            // SAFETY: the trie is maintained by the map mutation engine
            // and satisfies the lookup contract.
            Root::Tree { top, .. } => unsafe { get::get_map_near(top, key, 8, miss, found) },
        }
    }

    /// Returns the value stored for `key`.
    #[inline(always)]
    #[must_use]
    pub(crate) fn get(&self, key: Key) -> Option<u64> {
        match &self.root {
            Root::Empty => None,
            Root::Leaf { ptr, pop } => {
                let pop = *pop;
                let kptr = ptr.as_ptr().cast::<u64>();
                let at = if pop <= 4 {
                    // SAFETY: root leaf holds `pop` keys.
                    unsafe {
                        // A leaf holds a key, so this is the test a leaf's
                        // first compare always made; zero keys is the hinted
                        // tree (#1682), entered at its top node's one child.
                        if pop == 0 {
                            return match Root::hint_entry(*ptr, key) {
                                Some(child) => get::get_map(&*child, key, 7),
                                None => None,
                            };
                        }
                        if *kptr == key {
                            0
                        } else if pop >= 2 && *kptr.add(1) == key {
                            1
                        } else if pop >= 3 && *kptr.add(2) == key {
                            2
                        } else if pop >= 4 && *kptr.add(3) == key {
                            3
                        } else {
                            return None;
                        }
                    }
                } else if pop <= 8 {
                    // SAFETY: root leaf holds `pop` keys.
                    unsafe {
                        if *kptr == key {
                            0
                        } else if *kptr.add(1) == key {
                            1
                        } else if *kptr.add(2) == key {
                            2
                        } else if *kptr.add(3) == key {
                            3
                        } else if pop >= 5 && *kptr.add(4) == key {
                            4
                        } else if pop >= 6 && *kptr.add(5) == key {
                            5
                        } else if pop >= 7 && *kptr.add(6) == key {
                            6
                        } else if pop >= 8 && *kptr.add(7) == key {
                            7
                        } else {
                            return None;
                        }
                    }
                } else {
                    // SAFETY: root leaf holds `pop` keys.
                    let keys = unsafe { core::slice::from_raw_parts(kptr, pop) };
                    keys.binary_search(&key).ok()?
                };
                // SAFETY: root leaf values live at values offset.
                let vptr = unsafe { ptr.as_ptr().add(leaf_values_offset(pop)).cast::<u64>() };
                // SAFETY: `at < pop` values live behind the keys.
                Some(unsafe { *vptr.add(at) })
            }
            // SAFETY: the trie is maintained by the map mutation engine
            // and satisfies the lookup contract.
            Root::Tree { top, .. } => unsafe { get::get_map(top, key, 8) },
        }
    }

    /// Returns the deterministic dependent-node-visits count for probing `key` in this map.
    #[must_use]
    pub(crate) fn probe_visits(&self, key: Key) -> crate::validate::ProbeVisits {
        match &self.root {
            Root::Empty => crate::validate::ProbeVisits {
                edges_followed: 0,
                branch_b_subarrays: 0,
                leaf_loads: 0,
                found: false,
                value: None,
            },
            // A hinted tree (#1682): the walk starts at the top edge the hint
            // stands for.
            Root::Leaf { ptr, pop: 0 } => {
                let top = &Root::hint_top(*ptr);
                // SAFETY: the top edge of this map's live hinted tree; as the
                // tree arm below.
                unsafe { crate::validate::walk_map_probe_visits(top, key, 8) }
            }
            Root::Leaf { ptr, pop } => {
                let pop = *pop;
                let kptr = ptr.as_ptr().cast::<u64>();
                let at = if pop <= 4 {
                    // SAFETY: root leaf holds `pop` keys.
                    unsafe {
                        if pop >= 1 && *kptr == key {
                            Some(0)
                        } else if pop >= 2 && *kptr.add(1) == key {
                            Some(1)
                        } else if pop >= 3 && *kptr.add(2) == key {
                            Some(2)
                        } else if pop >= 4 && *kptr.add(3) == key {
                            Some(3)
                        } else {
                            None
                        }
                    }
                } else if pop <= 8 {
                    // SAFETY: root leaf holds `pop` keys.
                    unsafe {
                        if *kptr == key {
                            Some(0)
                        } else if *kptr.add(1) == key {
                            Some(1)
                        } else if *kptr.add(2) == key {
                            Some(2)
                        } else if *kptr.add(3) == key {
                            Some(3)
                        } else if pop >= 5 && *kptr.add(4) == key {
                            Some(4)
                        } else if pop >= 6 && *kptr.add(5) == key {
                            Some(5)
                        } else if pop >= 7 && *kptr.add(6) == key {
                            Some(6)
                        } else if pop >= 8 && *kptr.add(7) == key {
                            Some(7)
                        } else {
                            None
                        }
                    }
                } else {
                    // SAFETY: root leaf holds `pop` keys.
                    let keys = unsafe { core::slice::from_raw_parts(kptr, pop) };
                    keys.binary_search(&key).ok()
                };
                let val = at.map(|slot| {
                    // SAFETY: `ptr` is a live root leaf allocation with `pop` value slots.
                    let vptr = unsafe { ptr.as_ptr().add(leaf_values_offset(pop)).cast::<u64>() };
                    // SAFETY: `slot < pop` is the verified position of the key.
                    unsafe { *vptr.add(slot) }
                });
                crate::validate::ProbeVisits {
                    edges_followed: 0,
                    branch_b_subarrays: 0,
                    leaf_loads: 1,
                    found: val.is_some(),
                    value: val,
                }
            }
            // SAFETY: `top` is a valid root edge of a live trie.
            Root::Tree { top, .. } => unsafe {
                crate::validate::walk_map_probe_visits(top, key, 8)
            },
        }
    }

    /// Structural census oracle for dependent node visits across all present keys.
    #[must_use]
    pub(crate) fn probe_visits_census(&self) -> crate::validate::ProbeVisitsCensus {
        match &self.root {
            Root::Empty => crate::validate::ProbeVisitsCensus::default(),
            // A hinted tree (#1682): the walk starts at the top edge the hint
            // stands for.
            Root::Leaf { ptr, pop: 0 } => {
                let top = &Root::hint_top(*ptr);
                // SAFETY: the top edge of this map's live hinted tree; as the
                // tree arm below.
                unsafe { crate::validate::walk_map_probe_visits_census(top, 8, 0, 0) }
            }
            Root::Leaf { pop, .. } => crate::validate::ProbeVisitsCensus {
                sum_edges_followed: 0,
                sum_branch_b_subarrays: 0,
                sum_leaf_loads: *pop,
                total_keys: *pop,
            },
            // SAFETY: `top` is a valid root edge of a live trie.
            Root::Tree { top, .. } => unsafe {
                crate::validate::walk_map_probe_visits_census(top, 8, 0, 0)
            },
        }
    }

    /// Look up a batch of `keys` simultaneously, writing values into `out`.
    #[inline]
    pub(crate) fn get_batch(&self, keys: &[Key], out: &mut [Option<u64>]) {
        self.get_batch_width::<{ get::BATCH_WIDTH }>(keys, out);
    }

    /// [`MapCore::get_batch`] at an explicit interleave width.
    #[inline]
    pub(crate) fn get_batch_width<const W: usize>(&self, keys: &[Key], out: &mut [Option<u64>]) {
        assert_eq!(
            keys.len(),
            out.len(),
            "keys and out slices must have equal length"
        );
        if keys.is_empty() {
            return;
        }
        match &self.root {
            Root::Empty => {
                out.fill(None);
            }
            // A hinted tree (#1682): the walk starts at the top edge the hint
            // stands for.
            Root::Leaf { ptr, pop: 0 } => {
                let top = &Root::hint_top(*ptr);
                // SAFETY: tree satisfies lookup invariants.
                unsafe {
                    get::get_map_batch_w::<W>(top, keys, out, 8);
                }
            }
            Root::Leaf { .. } => {
                for (k, o) in keys.iter().zip(out.iter_mut()) {
                    *o = self.get(*k);
                }
            }
            Root::Tree { top, .. } => {
                // SAFETY: tree satisfies lookup invariants.
                unsafe {
                    get::get_map_batch_w::<W>(top, keys, out, 8);
                }
            }
        }
    }

    /// Look up a batch of `keys`, writing found values into `out_values` and presence flags
    /// into `out_found` (when `Some`). Returns the count of found keys.
    #[inline]
    pub(crate) fn get_batch_into(
        &self,
        keys: &[Key],
        out_values: &mut [u64],
        mut out_found: Option<&mut [bool]>,
    ) -> usize {
        assert_eq!(
            keys.len(),
            out_values.len(),
            "keys and out_values must have equal length"
        );
        if let Some(ref found) = out_found {
            assert_eq!(
                keys.len(),
                found.len(),
                "keys and out_found must have equal length"
            );
        }
        if keys.is_empty() {
            return 0;
        }

        let mut found_count = 0;
        // Scratch chunk, not the interleave width: the driver refills a
        // retired lane from the rest of the chunk, so a chunk boundary is
        // where the width has to drain. Sized well above `get::BATCH_WIDTH`
        // so those drains are a small fraction of the work.
        const SCRATCH: usize = 64;
        let mut tmp_opts = [None; SCRATCH];
        let mut offset = 0;

        for (k_chunk, v_chunk) in keys.chunks(SCRATCH).zip(out_values.chunks_mut(SCRATCH)) {
            let chunk_len = k_chunk.len();
            let opt_sub = &mut tmp_opts[..chunk_len];
            self.get_batch(k_chunk, opt_sub);
            for (idx, opt) in opt_sub.iter().enumerate() {
                let is_hit = opt.is_some();
                if let Some(val) = *opt {
                    v_chunk[idx] = val;
                    found_count += 1;
                }
                if let Some(ref mut found_slice) = out_found {
                    found_slice[offset + idx] = is_hit;
                }
            }
            offset += chunk_len;
        }

        found_count
    }

    /// Returns a pointer to `key`'s value slot in the leaf or root leaf, or `None`
    /// if absent.
    #[inline(always)]
    #[must_use]
    pub(crate) fn get_slot_ptr(&self, key: Key) -> Option<core::ptr::NonNull<u64>> {
        match &self.root {
            Root::Empty => None,
            Root::Leaf { ptr, pop } => {
                let pop = *pop;
                let kptr = ptr.as_ptr().cast::<u64>();
                let at = if pop <= 4 {
                    // SAFETY: root leaf holds `pop` keys.
                    unsafe {
                        // A leaf holds a key, so this is the test a leaf's
                        // first compare always made; zero keys is the hinted
                        // tree (#1682), entered at its top node's one child.
                        if pop == 0 {
                            return match Root::hint_entry(*ptr, key) {
                                Some(child) => crate::get::locate_slot(child, key, 7),
                                None => None,
                            };
                        }
                        if *kptr == key {
                            0
                        } else if pop >= 2 && *kptr.add(1) == key {
                            1
                        } else if pop >= 3 && *kptr.add(2) == key {
                            2
                        } else if pop >= 4 && *kptr.add(3) == key {
                            3
                        } else {
                            return None;
                        }
                    }
                } else if pop <= 8 {
                    // SAFETY: root leaf holds `pop` keys.
                    unsafe {
                        if *kptr == key {
                            0
                        } else if *kptr.add(1) == key {
                            1
                        } else if *kptr.add(2) == key {
                            2
                        } else if *kptr.add(3) == key {
                            3
                        } else if pop >= 5 && *kptr.add(4) == key {
                            4
                        } else if pop >= 6 && *kptr.add(5) == key {
                            5
                        } else if pop >= 7 && *kptr.add(6) == key {
                            6
                        } else if pop >= 8 && *kptr.add(7) == key {
                            7
                        } else {
                            return None;
                        }
                    }
                } else {
                    // SAFETY: root leaf holds `pop` keys.
                    let keys = unsafe { core::slice::from_raw_parts(kptr, pop) };
                    keys.binary_search(&key).ok()?
                };
                // SAFETY: root leaf values live at values offset.
                let vptr = unsafe { ptr.as_ptr().add(leaf_values_offset(pop)).cast::<u64>() };
                // SAFETY: `at < pop` values live behind the keys.
                core::ptr::NonNull::new(unsafe { vptr.add(at) })
            }
            Root::Tree { top, .. } => {
                // SAFETY: top is live valid tree root pointer.
                unsafe { crate::get::locate_slot((&raw const *top).cast_mut(), key, 8) }
            }
        }
    }

    /// Returns a **writable pointer to `key`'s value slot**, or `None` if
    /// the key is absent — the compat layer's `JudyLGet`/`JudyLIns` return
    /// convention. The pointer stays valid until the next structural
    /// mutation of the map (the classic JudyL contract); reading or
    /// writing through it after an `insert`/`remove`/`clear` is undefined.
    #[inline(always)]
    #[must_use]
    pub(crate) fn get_value_slot(
        &mut self,
        key: Key,
        path: &mut crate::mutate_map::InsertPathMap,
    ) -> Option<core::ptr::NonNull<u64>> {
        // The tree arm; `$walk` is the walk a key the warm path does not take
        // falls to. A hinted tree (#1682) runs the arm too: the warm path
        // does not read the top node, and its walk enters at the child.
        macro_rules! tree_arm {
            ($walk:expr) => {{
                    let prefix = key >> 8;
                    if path.prefix == prefix {
                        if let Some(leaf) = core::ptr::NonNull::new(path.leaf) {
                            let d = (key & 0xFF) as u8;
                            // SAFETY: path holds valid live LeafBitmapL pointer.
                            let node = unsafe { leaf.as_ref() };
                            let sub = (d >> 5) as usize;
                            if let Some(rank) = node.bitmap.test_and_subexpanse_rank(d) {
                                // SAFETY: sub < 8 accesses valid subarray; rank is in bounds.
                                let slot = unsafe { (*node.values.as_ptr().add(sub)).add(rank) };
                                return core::ptr::NonNull::new(slot);
                            }
                            return None;
                        } else if let Some(leaf1) = core::ptr::NonNull::new(path.leaf1) {
                            let d = (key & 0xFF) as u8;
                            let cur_pop = path.terminal_pop as usize;
                            let base = leaf1.as_ptr();
                            // SAFETY: base points to a live Leaf1 allocation; map_keys_offset is in-bounds.
                            let keys_ptr = unsafe { base.add(crate::leaf::map_keys_offset(cur_pop)) };
                            // SAFETY: keys_ptr holds cur_pop 1-byte keys.
                            let slot = unsafe {
                                crate::leaf::search_fixed_with::<1, false>(keys_ptr, cur_pop, d as u64)
                            };
                            if let Some(slot) = slot {
                                // SAFETY: slot < cur_pop values live behind keys.
                                return core::ptr::NonNull::new(unsafe {
                                    base.cast::<u64>().add(slot)
                                });
                            }
                            return None;
                        }
                    }
                    $walk
            }};
        }
        match &mut self.root {
            Root::Empty => None,
            Root::Leaf { ptr, pop } => {
                let pop = *pop;
                let kptr = ptr.as_ptr().cast::<u64>();
                let at = if pop <= 4 {
                    // A leaf holds a key, so this is the test a leaf's first
                    // compare always made; zero keys is the hinted tree
                    // (#1682), entered at its top node's one child.
                    if pop == 0 {
                        let node = *ptr;
                        // SAFETY: `node` is a hinted root's top node;
                        // `hint_entry` returns its one child only when
                        // `key`'s top byte is its digit.
                        return tree_arm!(unsafe {
                            match Root::hint_entry(node, key) {
                                Some(child) => crate::get::locate_slot(child, key, 7),
                                None => None,
                            }
                        });
                    }
                    // SAFETY: root leaf holds `pop` keys.
                    unsafe {
                        if *kptr == key {
                            0
                        } else if pop >= 2 && *kptr.add(1) == key {
                            1
                        } else if pop >= 3 && *kptr.add(2) == key {
                            2
                        } else if pop >= 4 && *kptr.add(3) == key {
                            3
                        } else {
                            return None;
                        }
                    }
                } else if pop <= 8 {
                    // SAFETY: root leaf holds `pop` keys.
                    unsafe {
                        if *kptr == key {
                            0
                        } else if *kptr.add(1) == key {
                            1
                        } else if *kptr.add(2) == key {
                            2
                        } else if *kptr.add(3) == key {
                            3
                        } else if pop >= 5 && *kptr.add(4) == key {
                            4
                        } else if pop >= 6 && *kptr.add(5) == key {
                            5
                        } else if pop >= 7 && *kptr.add(6) == key {
                            6
                        } else if pop >= 8 && *kptr.add(7) == key {
                            7
                        } else {
                            return None;
                        }
                    }
                } else {
                    // SAFETY: root leaf holds `pop` keys.
                    let keys = unsafe { core::slice::from_raw_parts(kptr, pop) };
                    keys.binary_search(&key).ok()?
                };
                // SAFETY: root leaf values live at values offset.
                let vptr = unsafe { ptr.as_ptr().add(leaf_values_offset(pop)).cast::<u64>() };
                // SAFETY: `at < pop` values live behind the keys.
                core::ptr::NonNull::new(unsafe { vptr.add(at) })
            }
            // SAFETY: trie maintained/owned by this map's engine; the
            // raw walk derives the slot from node pointers only.
            Root::Tree { top, .. } => tree_arm!(
                // SAFETY: top is live valid tree root pointer.
                unsafe { crate::get::locate_slot(&raw mut *top, key, 8) }
            ),
        }
    }

    /// Inserts `key` with value 0 if absent — the existing value is kept
    /// untouched — and returns a **writable pointer to its value slot**:
    /// the compat `JudyLIns` contract, in one tree walk. The pointer stays
    /// valid until the next structural mutation.
    #[inline(always)]
    pub(crate) fn ins_slot(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
        path: &mut crate::mutate_map::InsertPathMap,
    ) -> core::ptr::NonNull<u64> {
        // The tree arm; `$walk` is the walk a key the warm path does not take
        // falls to. A hinted tree (#1682) runs the arm too: the warm path
        // does not read the top node, and its walk enters at the child.
        macro_rules! tree_arm {
            ($walk:expr) => {{
                    let prefix = key >> 8;
                    if path.prefix == prefix {
                        alloc.assert_bracketed();
                        if let Some(mut leaf) = core::ptr::NonNull::new(path.leaf) {
                            let d = (key & 0xFF) as u8;
                            // SAFETY: path holds valid live LeafBitmapL pointer.
                            let node = unsafe { leaf.as_mut() };
                            let sub = (d >> 5) as usize;
                            if let Some(rank) = node.bitmap.test_and_subexpanse_rank(d) {
                                // SAFETY: value subarray holds subexpanse_count values.
                                let slot = unsafe { node.values[sub].add(rank) };
                                return core::ptr::NonNull::new(slot).expect("slot");
                            }
                            let rank = node.bitmap.subexpanse_rank(d) as usize;
                            let old_n = node.bitmap.subexpanse_count(sub) as usize;
                            if old_n > 0
                                && crate::leaf::cap_class(old_n + 1) == crate::leaf::cap_class(old_n)
                            {
                                // Fast path: spare class capacity — shift in place.
                                // SAFETY: the subarray holds cap_class(old_n) slots.
                                unsafe {
                                    let arr = node.values[sub];
                                    core::ptr::copy(arr.add(rank), arr.add(rank + 1), old_n - rank);
                                    arr.add(rank).write(0);
                                }
                            } else {
                                let new = alloc
                                    .alloc_bytes_plain(crate::mutate::sub_vals_size(old_n + 1))
                                    .cast::<u64>();
                                // SAFETY: copy old_n values around the inserted rank.
                                unsafe {
                                    if old_n > 0 {
                                        let old = node.values[sub];
                                        new.as_ptr().copy_from_nonoverlapping(old, rank);
                                        new.as_ptr()
                                            .add(rank + 1)
                                            .copy_from_nonoverlapping(old.add(rank), old_n - rank);
                                        alloc.free_bytes_plain(
                                            core::ptr::NonNull::new(old.cast()).expect("values"),
                                            crate::mutate::sub_vals_size(old_n),
                                        );
                                    }
                                    new.as_ptr().add(rank).write(0);
                                }
                                node.values[sub] = new.as_ptr();
                            }
                            node.bitmap.set(d);
                            path.pending_pop += 1;
                            path.terminal_pop += 1;
                            self.tree_pop += 1;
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
                            // SAFETY: freshly inserted slot.
                            let slot = unsafe { node.values[sub].add(rank) };
                            return core::ptr::NonNull::new(slot).expect("slot");
                        } else if let Some(leaf1) = core::ptr::NonNull::new(path.leaf1) {
                            let d = (key & 0xFF) as u8;
                            let cur_pop = path.terminal_pop as usize;
                            let base = leaf1.as_ptr();
                            // SAFETY: base points to a live Leaf1 allocation; map_keys_offset is in-bounds.
                            let keys_ptr = unsafe { base.add(crate::leaf::map_keys_offset(cur_pop)) };
                            // SAFETY: cur_pop >= 1 when leaf1 is active, so cur_pop - 1 is in bounds.
                            let last = unsafe { *keys_ptr.add(cur_pop - 1) };
                            if d > last {
                                if cur_pop < crate::mutate::LEAF1_CAP
                                    && crate::leaf::cap_class(cur_pop + 1)
                                        == crate::leaf::cap_class(cur_pop)
                                {
                                    // SAFETY: spare class capacity in the live Leaf1 allocation.
                                    unsafe {
                                        *keys_ptr.add(cur_pop) = d;
                                        let vals = base.cast::<u64>();
                                        vals.add(cur_pop).write(0);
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
                                    // SAFETY: freshly written slot in live value area.
                                    let slot = unsafe { base.cast::<u64>().add(cur_pop) };
                                    return core::ptr::NonNull::new(slot).expect("slot");
                                }
                            } else if d == last {
                                // SAFETY: cur_pop - 1 is the existing slot for `last`.
                                let slot = unsafe { base.cast::<u64>().add(cur_pop - 1) };
                                return core::ptr::NonNull::new(slot).expect("slot");
                            }
                        }
                    }
                    path.clear();
                    // SAFETY: trie maintained/owned by this map's engine.
                    // The slot API is not on the shared wrapper; a deferred
                    // tree still dispatches by flag so its stores are bracketed.
                    let (_prev, slot) = $walk;
                    // SAFETY: map_insert always returns a valid, non-null slot pointer.
                    unsafe { core::ptr::NonNull::new_unchecked(slot) }
            }};
        }
        match &mut self.root {
            Root::Tree { top, .. } => tree_arm!(by_mode!(
                alloc,
                tree_insert::<true>(alloc, &mut self.tree_pop, path, top, key, 0, 8)
            )),
            Root::Empty => {
                let ptr = alloc.alloc_bytes(leaf_size(1));
                // SAFETY: fresh allocation: key slot then value slot.
                unsafe {
                    ptr.as_ptr().cast::<u64>().write(key);
                    let vptr = ptr.as_ptr().add(leaf_values_offset(1)).cast::<u64>();
                    vptr.write(0);
                    self.root = Root::Leaf { ptr, pop: 1 };
                    core::ptr::NonNull::new(vptr).expect("slot")
                }
            }
            Root::Leaf { ptr, pop } => {
                let (ptr_val, pop_val) = (*ptr, *pop);
                let (keys, vals) = Self::leaf_parts(ptr_val, pop_val);
                let (hit, at) = if pop_val > 0 {
                    let last = keys[pop_val - 1];
                    if key > last {
                        (false, pop_val)
                    } else if key == last {
                        (true, pop_val - 1)
                    } else if pop_val <= 4 {
                        let k0 = keys[0];
                        if key < k0 {
                            (false, 0)
                        } else if key == k0 {
                            (true, 0)
                        } else if pop_val == 2 {
                            (false, 1)
                        } else {
                            let k1 = keys[1];
                            if key < k1 {
                                (false, 1)
                            } else if key == k1 {
                                (true, 1)
                            } else if pop_val == 3 {
                                (false, 2)
                            } else {
                                let k2 = keys[2];
                                if key < k2 {
                                    (false, 2)
                                } else if key == k2 {
                                    (true, 2)
                                } else {
                                    (false, 3)
                                }
                            }
                        }
                    } else {
                        match keys.binary_search(&key) {
                            Ok(pos) => (true, pos),
                            Err(pos) => (false, pos),
                        }
                    }
                } else {
                    // Zero keys: the hinted tree (#1682), on the test a leaf
                    // insert always made. Its allocator was never shared.
                    return tree_arm!(hinted_insert::<true, false>(
                        alloc,
                        &mut self.root,
                        &mut self.tree_pop,
                        path,
                        ptr_val,
                        key,
                        0
                    ));
                };
                if hit {
                    // SAFETY: vals points to live values array in the root leaf.
                    let slot = unsafe { vals.add(at) };
                    return core::ptr::NonNull::new(slot).expect("slot");
                }
                if pop_val < ROOT_LEAF_CAP {
                    if leaf_size(pop_val + 1) == leaf_size(pop_val) {
                        // Spare class capacity: shift in place, no realloc.
                        // SAFETY: same class, areas keep offsets, slot is in bounds.
                        unsafe {
                            let base = ptr_val.as_ptr().cast::<u64>();
                            core::ptr::copy(base.add(at), base.add(at + 1), pop_val - at);
                            base.add(at).write(key);
                            let v = ptr_val
                                .as_ptr()
                                .add(leaf_values_offset(pop_val))
                                .cast::<u64>();
                            core::ptr::copy(v.add(at), v.add(at + 1), pop_val - at);
                            let slot = v.add(at);
                            slot.write(0);
                            self.root = Root::Leaf {
                                ptr: ptr_val,
                                pop: pop_val + 1,
                            };
                            core::ptr::NonNull::new(slot).expect("slot")
                        }
                    } else {
                        let new = alloc.alloc_bytes(leaf_size(pop_val + 1));
                        // SAFETY: copy keys and values around insertion point into new leaf.
                        unsafe {
                            let nk = new.as_ptr().cast::<u64>();
                            nk.copy_from_nonoverlapping(keys.as_ptr(), at);
                            nk.add(at).write(key);
                            nk.add(at + 1)
                                .copy_from_nonoverlapping(keys.as_ptr().add(at), pop_val - at);
                            let nv = new
                                .as_ptr()
                                .add(leaf_values_offset(pop_val + 1))
                                .cast::<u64>();
                            nv.copy_from_nonoverlapping(vals, at);
                            let slot = nv.add(at);
                            slot.write(0);
                            nv.add(at + 1)
                                .copy_from_nonoverlapping(vals.add(at), pop_val - at);
                            alloc.free_bytes(ptr_val, leaf_size(pop_val));
                            self.root = Root::Leaf {
                                ptr: new,
                                pop: pop_val + 1,
                            };
                            core::ptr::NonNull::new(slot).expect("slot")
                        }
                    }
                } else {
                    self.insert(alloc, key, 0, path);
                    self.get_value_slot(key, path).expect("just-ensured key")
                }
            }
        }
    }

    /// [`Self::ins_slot`] on a tree whose readers run concurrently (#1086):
    /// a copy whose stores into a live root leaf are atomic words, so the
    /// plain body's code generation is not touched by the shared one.
    #[cfg(feature = "std")]
    #[inline(always)]
    pub(crate) fn ins_slot_shared(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
        path: &mut crate::mutate_map::InsertPathMap,
    ) -> core::ptr::NonNull<u64> {
        match &mut self.root {
            Root::Tree { top } => {
                let prefix = key >> 8;
                if path.prefix == prefix {
                    alloc.assert_bracketed();
                    if let Some(mut leaf) = core::ptr::NonNull::new(path.leaf) {
                        let d = (key & 0xFF) as u8;
                        // SAFETY: path holds valid live LeafBitmapL pointer.
                        let node = unsafe { leaf.as_mut() };
                        let sub = (d >> 5) as usize;
                        if let Some(rank) = node.bitmap.test_and_subexpanse_rank(d) {
                            // SAFETY: value subarray holds subexpanse_count values.
                            let slot = unsafe { node.values[sub].add(rank) };
                            return core::ptr::NonNull::new(slot).expect("slot");
                        }
                        let rank = node.bitmap.subexpanse_rank(d) as usize;
                        let old_n = node.bitmap.subexpanse_count(sub) as usize;
                        if old_n > 0
                            && crate::leaf::cap_class(old_n + 1) == crate::leaf::cap_class(old_n)
                        {
                            // Fast path: spare class capacity — shift in place.
                            // SAFETY: the subarray holds cap_class(old_n) slots.
                            unsafe {
                                let arr = node.values[sub];
                                core::ptr::copy(arr.add(rank), arr.add(rank + 1), old_n - rank);
                                arr.add(rank).write(0);
                            }
                        } else {
                            let new = alloc
                                .alloc_bytes_plain(crate::mutate::sub_vals_size(old_n + 1))
                                .cast::<u64>();
                            // SAFETY: copy old_n values around the inserted rank.
                            unsafe {
                                if old_n > 0 {
                                    let old = node.values[sub];
                                    new.as_ptr().copy_from_nonoverlapping(old, rank);
                                    new.as_ptr()
                                        .add(rank + 1)
                                        .copy_from_nonoverlapping(old.add(rank), old_n - rank);
                                    alloc.free_bytes_plain(
                                        core::ptr::NonNull::new(old.cast()).expect("values"),
                                        crate::mutate::sub_vals_size(old_n),
                                    );
                                }
                                new.as_ptr().add(rank).write(0);
                            }
                            node.values[sub] = new.as_ptr();
                        }
                        node.bitmap.set(d);
                        path.pending_pop += 1;
                        path.terminal_pop += 1;
                        self.tree_pop += 1;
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
                        // SAFETY: freshly inserted slot.
                        let slot = unsafe { node.values[sub].add(rank) };
                        return core::ptr::NonNull::new(slot).expect("slot");
                    } else if let Some(leaf1) = core::ptr::NonNull::new(path.leaf1) {
                        let d = (key & 0xFF) as u8;
                        let cur_pop = path.terminal_pop as usize;
                        let base = leaf1.as_ptr();
                        // SAFETY: base points to a live Leaf1 allocation; map_keys_offset is in-bounds.
                        let keys_ptr = unsafe { base.add(crate::leaf::map_keys_offset(cur_pop)) };
                        // SAFETY: cur_pop >= 1 when leaf1 is active, so cur_pop - 1 is in bounds.
                        let last = unsafe { *keys_ptr.add(cur_pop - 1) };
                        if d > last {
                            if cur_pop < crate::mutate::LEAF1_CAP
                                && crate::leaf::cap_class(cur_pop + 1)
                                    == crate::leaf::cap_class(cur_pop)
                            {
                                // SAFETY: spare class capacity in the live Leaf1 allocation.
                                unsafe {
                                    *keys_ptr.add(cur_pop) = d;
                                    let vals = base.cast::<u64>();
                                    vals.add(cur_pop).write(0);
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
                                // SAFETY: freshly written slot in live value area.
                                let slot = unsafe { base.cast::<u64>().add(cur_pop) };
                                return core::ptr::NonNull::new(slot).expect("slot");
                            }
                        } else if d == last {
                            // SAFETY: cur_pop - 1 is the existing slot for `last`.
                            let slot = unsafe { base.cast::<u64>().add(cur_pop - 1) };
                            return core::ptr::NonNull::new(slot).expect("slot");
                        }
                    }
                }
                path.clear();
                // SAFETY: trie maintained/owned by this map's engine.
                // The slot API is not on the shared wrapper; a deferred
                // tree still dispatches by flag so its stores are bracketed.
                let (_prev, slot) = by_mode!(
                    alloc,
                    tree_insert::<true>(alloc, &mut self.tree_pop, path, top, key, 0, 8)
                );
                // SAFETY: map_insert always returns a valid, non-null slot pointer.
                unsafe { core::ptr::NonNull::new_unchecked(slot) }
            }
            Root::Empty => {
                let ptr = alloc.alloc_bytes(leaf_size(1));
                // SAFETY: fresh allocation: key slot then value slot.
                unsafe {
                    ptr.as_ptr().cast::<u64>().write(key);
                    let vptr = ptr.as_ptr().add(leaf_values_offset(1)).cast::<u64>();
                    vptr.write(0);
                    self.root = Root::Leaf { ptr, pop: 1 };
                    core::ptr::NonNull::new(vptr).expect("slot")
                }
            }
            Root::Leaf { ptr, pop } => {
                let (ptr_val, pop_val) = (*ptr, *pop);
                let (keys, vals) = Self::leaf_parts(ptr_val, pop_val);
                let (hit, at) = if pop_val > 0 {
                    let last = keys[pop_val - 1];
                    if key > last {
                        (false, pop_val)
                    } else if key == last {
                        (true, pop_val - 1)
                    } else if pop_val <= 4 {
                        let k0 = keys[0];
                        if key < k0 {
                            (false, 0)
                        } else if key == k0 {
                            (true, 0)
                        } else if pop_val == 2 {
                            (false, 1)
                        } else {
                            let k1 = keys[1];
                            if key < k1 {
                                (false, 1)
                            } else if key == k1 {
                                (true, 1)
                            } else if pop_val == 3 {
                                (false, 2)
                            } else {
                                let k2 = keys[2];
                                if key < k2 {
                                    (false, 2)
                                } else if key == k2 {
                                    (true, 2)
                                } else {
                                    (false, 3)
                                }
                            }
                        }
                    } else {
                        match keys.binary_search(&key) {
                            Ok(pos) => (true, pos),
                            Err(pos) => (false, pos),
                        }
                    }
                } else {
                    // A hinted tree (#1682) is never shared (`Root::tree_of`).
                    debug_assert!(false, "hinted root on a shared tree");
                    (false, 0)
                };
                if hit {
                    // SAFETY: vals points to live values array in the root leaf.
                    let slot = unsafe { vals.add(at) };
                    return core::ptr::NonNull::new(slot).expect("slot");
                }
                if pop_val < ROOT_LEAF_CAP {
                    if leaf_size(pop_val + 1) == leaf_size(pop_val) {
                        // Spare class capacity: shift in place, no realloc.
                        // SAFETY: same class, areas keep offsets, slot is in bounds.
                        unsafe {
                            let base = ptr_val.as_ptr().cast::<u64>();
                            shared_word::shift_up::<true>(base, at, pop_val - at);
                            shared_word::store::<true>(base.add(at), key);
                            let v = ptr_val
                                .as_ptr()
                                .add(leaf_values_offset(pop_val))
                                .cast::<u64>();
                            shared_word::shift_up::<true>(v, at, pop_val - at);
                            let slot = v.add(at);
                            shared_word::store::<true>(slot, 0);
                            self.root = Root::Leaf {
                                ptr: ptr_val,
                                pop: pop_val + 1,
                            };
                            core::ptr::NonNull::new(slot).expect("slot")
                        }
                    } else {
                        let new = alloc.alloc_bytes(leaf_size(pop_val + 1));
                        // SAFETY: copy keys and values around insertion point into new leaf.
                        unsafe {
                            let nk = new.as_ptr().cast::<u64>();
                            nk.copy_from_nonoverlapping(keys.as_ptr(), at);
                            nk.add(at).write(key);
                            nk.add(at + 1)
                                .copy_from_nonoverlapping(keys.as_ptr().add(at), pop_val - at);
                            let nv = new
                                .as_ptr()
                                .add(leaf_values_offset(pop_val + 1))
                                .cast::<u64>();
                            nv.copy_from_nonoverlapping(vals, at);
                            let slot = nv.add(at);
                            slot.write(0);
                            nv.add(at + 1)
                                .copy_from_nonoverlapping(vals.add(at), pop_val - at);
                            alloc.free_bytes(ptr_val, leaf_size(pop_val));
                            self.root = Root::Leaf {
                                ptr: new,
                                pop: pop_val + 1,
                            };
                            core::ptr::NonNull::new(slot).expect("slot")
                        }
                    }
                } else {
                    self.insert_shared(alloc, key, 0, path);
                    self.get_value_slot(key, path).expect("just-ensured key")
                }
            }
        }
    }

    /// Single-threaded insert-if-absent returning slot pointer, bypassing OCC checks.
    #[inline(always)]
    pub(crate) fn ins_slot_plain(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
        path: &mut crate::mutate_map::InsertPathMap,
    ) -> core::ptr::NonNull<u64> {
        // The tree arm; `$walk` is the walk a key the warm path does not take
        // falls to. A hinted tree (#1682) runs the arm too: the warm path
        // does not read the top node, and its walk enters at the child.
        macro_rules! tree_arm {
            ($walk:expr) => {{
                    let prefix = key >> 8;
                    if path.prefix == prefix {
                        alloc.assert_bracketed();
                        if let Some(mut leaf) = core::ptr::NonNull::new(path.leaf) {
                            let d = (key & 0xFF) as u8;
                            // SAFETY: path holds valid live LeafBitmapL pointer.
                            let node = unsafe { leaf.as_mut() };
                            let sub = (d >> 5) as usize;
                            if let Some(rank) = node.bitmap.test_and_subexpanse_rank(d) {
                                // SAFETY: value subarray holds subexpanse_count values.
                                let slot = unsafe { node.values[sub].add(rank) };
                                return core::ptr::NonNull::new(slot).expect("slot");
                            }
                            let rank = node.bitmap.subexpanse_rank(d) as usize;
                            let old_n = node.bitmap.subexpanse_count(sub) as usize;
                            if old_n > 0
                                && crate::leaf::cap_class(old_n + 1) == crate::leaf::cap_class(old_n)
                            {
                                // Fast path: spare class capacity — shift in place.
                                // SAFETY: the subarray holds cap_class(old_n) slots.
                                unsafe {
                                    let arr = node.values[sub];
                                    core::ptr::copy(arr.add(rank), arr.add(rank + 1), old_n - rank);
                                    arr.add(rank).write(0);
                                }
                            } else {
                                let new = alloc
                                    .alloc_bytes_plain(crate::mutate::sub_vals_size(old_n + 1))
                                    .cast::<u64>();
                                // SAFETY: copy old_n values around the inserted rank.
                                unsafe {
                                    if old_n > 0 {
                                        let old = node.values[sub];
                                        new.as_ptr().copy_from_nonoverlapping(old, rank);
                                        new.as_ptr()
                                            .add(rank + 1)
                                            .copy_from_nonoverlapping(old.add(rank), old_n - rank);
                                        alloc.free_bytes_plain(
                                            core::ptr::NonNull::new(old.cast()).expect("values"),
                                            crate::mutate::sub_vals_size(old_n),
                                        );
                                    }
                                    new.as_ptr().add(rank).write(0);
                                }
                                node.values[sub] = new.as_ptr();
                            }
                            node.bitmap.set(d);
                            path.pending_pop += 1;
                            path.terminal_pop += 1;
                            self.tree_pop += 1;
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
                            // SAFETY: freshly inserted slot.
                            let slot = unsafe { node.values[sub].add(rank) };
                            return core::ptr::NonNull::new(slot).expect("slot");
                        } else if let Some(leaf1) = core::ptr::NonNull::new(path.leaf1) {
                            let d = (key & 0xFF) as u8;
                            let cur_pop = path.terminal_pop as usize;
                            let base = leaf1.as_ptr();
                            // SAFETY: base points to a live Leaf1 allocation; map_keys_offset is in-bounds.
                            let keys_ptr = unsafe { base.add(crate::leaf::map_keys_offset(cur_pop)) };
                            // SAFETY: cur_pop >= 1 when leaf1 is active, so cur_pop - 1 is in bounds.
                            let last = unsafe { *keys_ptr.add(cur_pop - 1) };
                            if d > last {
                                if cur_pop < crate::mutate::LEAF1_CAP
                                    && crate::leaf::cap_class(cur_pop + 1)
                                        == crate::leaf::cap_class(cur_pop)
                                {
                                    // SAFETY: spare class capacity in the live Leaf1 allocation.
                                    unsafe {
                                        *keys_ptr.add(cur_pop) = d;
                                        let vals = base.cast::<u64>();
                                        vals.add(cur_pop).write(0);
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
                                    // SAFETY: freshly written slot in live value area.
                                    let slot = unsafe { base.cast::<u64>().add(cur_pop) };
                                    return core::ptr::NonNull::new(slot).expect("slot");
                                }
                            } else if d == last {
                                // SAFETY: cur_pop - 1 is the existing slot for `last`.
                                let slot = unsafe { base.cast::<u64>().add(cur_pop - 1) };
                                return core::ptr::NonNull::new(slot).expect("slot");
                            }
                        }
                    }
                    path.clear();
                    let (_prev, slot) = $walk;
                    // SAFETY: map_insert always returns a valid, non-null slot pointer.
                    unsafe { core::ptr::NonNull::new_unchecked(slot) }
            }};
        }
        match &mut self.root {
            Root::Tree { top } => tree_arm!(tree_insert::<true, false, false>(
                alloc,
                &mut self.tree_pop,
                path,
                top,
                key,
                0,
                8
            )),
            Root::Empty => {
                let ptr = alloc.alloc_bytes_plain(leaf_size(1));
                // SAFETY: fresh allocation: key slot then value slot.
                unsafe {
                    ptr.as_ptr().cast::<u64>().write(key);
                    let vptr = ptr.as_ptr().add(leaf_values_offset(1)).cast::<u64>();
                    vptr.write(0);
                    self.root = Root::Leaf { ptr, pop: 1 };
                    core::ptr::NonNull::new(vptr).expect("slot")
                }
            }
            Root::Leaf { ptr, pop } => {
                let (ptr_val, pop_val) = (*ptr, *pop);
                let (keys, vals) = Self::leaf_parts(ptr_val, pop_val);
                let (hit, at) = if pop_val > 0 {
                    let last = keys[pop_val - 1];
                    if key > last {
                        (false, pop_val)
                    } else if key == last {
                        (true, pop_val - 1)
                    } else if pop_val <= 4 {
                        let k0 = keys[0];
                        if key < k0 {
                            (false, 0)
                        } else if key == k0 {
                            (true, 0)
                        } else if pop_val == 2 {
                            (false, 1)
                        } else {
                            let k1 = keys[1];
                            if key < k1 {
                                (false, 1)
                            } else if key == k1 {
                                (true, 1)
                            } else if pop_val == 3 {
                                (false, 2)
                            } else {
                                let k2 = keys[2];
                                if key < k2 {
                                    (false, 2)
                                } else if key == k2 {
                                    (true, 2)
                                } else {
                                    (false, 3)
                                }
                            }
                        }
                    } else {
                        match keys.binary_search(&key) {
                            Ok(pos) => (true, pos),
                            Err(pos) => (false, pos),
                        }
                    }
                } else {
                    // Zero keys: the hinted tree (#1682), on the test a leaf
                    // insert always made.
                    return tree_arm!(hinted_insert::<true, false>(
                        alloc,
                        &mut self.root,
                        &mut self.tree_pop,
                        path,
                        ptr_val,
                        key,
                        0
                    ));
                };
                if hit {
                    // SAFETY: vals points to live values array in the root leaf.
                    let slot = unsafe { vals.add(at) };
                    return core::ptr::NonNull::new(slot).expect("slot");
                }
                if pop_val < ROOT_LEAF_CAP {
                    if leaf_size(pop_val + 1) == leaf_size(pop_val) {
                        // Spare class capacity: shift in place, no realloc.
                        // SAFETY: same class, areas keep offsets, slot is in bounds.
                        unsafe {
                            let base = ptr_val.as_ptr().cast::<u64>();
                            core::ptr::copy(base.add(at), base.add(at + 1), pop_val - at);
                            base.add(at).write(key);
                            let v = ptr_val
                                .as_ptr()
                                .add(leaf_values_offset(pop_val))
                                .cast::<u64>();
                            core::ptr::copy(v.add(at), v.add(at + 1), pop_val - at);
                            let slot = v.add(at);
                            slot.write(0);
                            self.root = Root::Leaf {
                                ptr: ptr_val,
                                pop: pop_val + 1,
                            };
                            core::ptr::NonNull::new(slot).expect("slot")
                        }
                    } else {
                        let new = alloc.alloc_bytes_plain(leaf_size(pop_val + 1));
                        // SAFETY: copy keys and values around insertion point into new leaf.
                        unsafe {
                            let nk = new.as_ptr().cast::<u64>();
                            nk.copy_from_nonoverlapping(keys.as_ptr(), at);
                            nk.add(at).write(key);
                            nk.add(at + 1)
                                .copy_from_nonoverlapping(keys.as_ptr().add(at), pop_val - at);
                            let nv = new
                                .as_ptr()
                                .add(leaf_values_offset(pop_val + 1))
                                .cast::<u64>();
                            nv.copy_from_nonoverlapping(vals, at);
                            let slot = nv.add(at);
                            slot.write(0);
                            nv.add(at + 1)
                                .copy_from_nonoverlapping(vals.add(at), pop_val - at);
                            alloc.free_bytes_plain(ptr_val, leaf_size(pop_val));
                            self.root = Root::Leaf {
                                ptr: new,
                                pop: pop_val + 1,
                            };
                            core::ptr::NonNull::new(slot).expect("slot")
                        }
                    }
                } else {
                    self.insert_plain(alloc, key, 0, path);
                    self.get_value_slot(key, path).expect("just-ensured key")
                }
            }
        }
    }

    #[inline(always)]
    pub(crate) fn ins_slot_dispatch<const OCC: bool, const NESTED: bool>(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
        path: &mut crate::mutate_map::InsertPathMap,
    ) -> core::ptr::NonNull<u64> {
        match &mut self.root {
            Root::Tree { top } => {
                path.clear();
                let (_prev, slot) = tree_insert::<true, OCC, NESTED>(
                    alloc,
                    &mut self.tree_pop,
                    path,
                    top,
                    key,
                    0,
                    8,
                );
                // SAFETY: map_insert always returns a valid, non-null slot pointer.
                unsafe { core::ptr::NonNull::new_unchecked(slot) }
            }
            Root::Empty => {
                let ptr = alloc.alloc_bytes_dispatch::<OCC>(leaf_size(1));
                // SAFETY: fresh allocation: key slot then value slot.
                unsafe {
                    ptr.as_ptr().cast::<u64>().write(key);
                    let vptr = ptr.as_ptr().add(leaf_values_offset(1)).cast::<u64>();
                    vptr.write(0);
                    self.root = Root::Leaf { ptr, pop: 1 };
                    core::ptr::NonNull::new(vptr).expect("slot")
                }
            }
            Root::Leaf { ptr, pop } => {
                let (ptr_val, pop_val) = (*ptr, *pop);
                let (keys, vals) = Self::leaf_parts(ptr_val, pop_val);
                let (hit, at) = if pop_val > 0 {
                    let last = keys[pop_val - 1];
                    if key > last {
                        (false, pop_val)
                    } else if key == last {
                        (true, pop_val - 1)
                    } else if pop_val <= 4 {
                        let k0 = keys[0];
                        if key < k0 {
                            (false, 0)
                        } else if key == k0 {
                            (true, 0)
                        } else if pop_val == 2 {
                            (false, 1)
                        } else {
                            let k1 = keys[1];
                            if key < k1 {
                                (false, 1)
                            } else if key == k1 {
                                (true, 1)
                            } else if pop_val == 3 {
                                (false, 2)
                            } else {
                                let k2 = keys[2];
                                if key < k2 {
                                    (false, 2)
                                } else if key == k2 {
                                    (true, 2)
                                } else {
                                    (false, 3)
                                }
                            }
                        }
                    } else {
                        match keys.binary_search(&key) {
                            Ok(pos) => (true, pos),
                            Err(pos) => (false, pos),
                        }
                    }
                } else {
                    // Zero keys: the hinted tree (#1682), on the test a leaf
                    // insert always made. Never on a shared tree.
                    debug_assert!(!OCC, "hinted root on a shared tree");
                    if !OCC {
                        path.clear();
                        let (_prev, slot) = hinted_insert::<true, NESTED>(
                            alloc,
                            &mut self.root,
                            &mut self.tree_pop,
                            path,
                            ptr_val,
                            key,
                            0,
                        );
                        // SAFETY: map_insert always returns a valid, non-null slot pointer.
                        return unsafe { core::ptr::NonNull::new_unchecked(slot) };
                    }
                    (false, 0)
                };
                if hit {
                    // SAFETY: vals points to live values array in the root leaf.
                    let slot = unsafe { vals.add(at) };
                    return core::ptr::NonNull::new(slot).expect("slot");
                }
                if pop_val < ROOT_LEAF_CAP {
                    if leaf_size(pop_val + 1) == leaf_size(pop_val) {
                        // SAFETY: same class, areas keep offsets, slot is in bounds.
                        unsafe {
                            let base = ptr_val.as_ptr().cast::<u64>();
                            core::ptr::copy(base.add(at), base.add(at + 1), pop_val - at);
                            base.add(at).write(key);
                            let v = ptr_val
                                .as_ptr()
                                .add(leaf_values_offset(pop_val))
                                .cast::<u64>();
                            core::ptr::copy(v.add(at), v.add(at + 1), pop_val - at);
                            let slot = v.add(at);
                            slot.write(0);
                            self.root = Root::Leaf {
                                ptr: ptr_val,
                                pop: pop_val + 1,
                            };
                            core::ptr::NonNull::new(slot).expect("slot")
                        }
                    } else {
                        let new = alloc.alloc_bytes_dispatch::<OCC>(leaf_size(pop_val + 1));
                        // SAFETY: copy keys and values around insertion point into new leaf.
                        unsafe {
                            let nk = new.as_ptr().cast::<u64>();
                            nk.copy_from_nonoverlapping(keys.as_ptr(), at);
                            nk.add(at).write(key);
                            nk.add(at + 1)
                                .copy_from_nonoverlapping(keys.as_ptr().add(at), pop_val - at);
                            let nv = new
                                .as_ptr()
                                .add(leaf_values_offset(pop_val + 1))
                                .cast::<u64>();
                            nv.copy_from_nonoverlapping(vals, at);
                            let slot = nv.add(at);
                            slot.write(0);
                            nv.add(at + 1)
                                .copy_from_nonoverlapping(vals.add(at), pop_val - at);
                            alloc.free_bytes_dispatch::<OCC>(ptr_val, leaf_size(pop_val));
                            self.root = Root::Leaf {
                                ptr: new,
                                pop: pop_val + 1,
                            };
                            core::ptr::NonNull::new(slot).expect("slot")
                        }
                    }
                } else {
                    self.insert_dispatch::<OCC, NESTED>(alloc, key, 0, path);
                    self.get_value_slot(key, path).expect("just-ensured key")
                }
            }
        }
    }

    /// Whether the root is a level-8 trie (#568 PR 3): on a shared tree the
    /// wrapper brackets a root-leaf-state operation with the tree word
    /// itself, since every store then is a root-state write, and leaves a
    /// tree-state operation to the engine's per-node brackets. `StrCursor`
    /// also reads it to step a root-leaf level positionally rather than build
    /// a sub-map cursor for it.
    #[inline(always)]
    pub(crate) fn root_is_tree(&self) -> bool {
        matches!(self.root, Root::Tree { .. } | Root::Leaf { pop: 0, .. })
    }

    #[inline(always)]
    #[cfg(feature = "std")]
    pub(crate) unsafe fn root_top_ptr(&self) -> *mut Edge {
        match &self.root {
            Root::Tree { top } => (top as *const Edge).cast_mut(),
            _ => core::ptr::null_mut(),
        }
    }

    /// Phase 7 (occ): by-value root snapshot for the validated concurrent
    /// read walk (see `ExpanseSet::occ_root`).
    #[inline(always)]
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    pub(crate) fn occ_snapshot(&self) -> RootSnapshot {
        // A plain read of the root state that races a covered writer's
        // stores. The reader validates the tree word before acting on the
        // value, which makes it safe to discard, not the read race-free
        // (#1086, class 1).
        match &self.root {
            Root::Empty => RootSnapshot::Empty,
            // A hinted tree (#1682): the walk starts at the top edge the hint
            // stands for.
            Root::Leaf { ptr, pop: 0 } => {
                let top = &Root::hint_top(*ptr);
                RootSnapshot::Tree { top: *top }
            }
            Root::Leaf { ptr, pop } => RootSnapshot::Leaf {
                ptr: ptr.as_ptr(),
                pop: *pop,
            },
            Root::Tree { top } => RootSnapshot::Tree { top: *top },
        }
    }

    /// [`Self::occ_snapshot`] through a raw pointer, forming no reference to
    /// the core (#1086): a string node's core is read this way while the
    /// writer holding the node's cover may be storing to it. The tag and the
    /// variant's words are read one word at a time, so a torn read yields a
    /// snapshot the caller's validation discards, never an invalid `Root`.
    ///
    /// # Safety
    ///
    /// `this` points to a live core; the caller validates the result.
    #[inline(always)]
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    pub(crate) unsafe fn occ_snapshot_of(this: *const Self) -> RootSnapshot {
        // SAFETY: caller contract; every read stays inside the 24-byte
        // `Root` at the offsets the layout asserts above pin.
        unsafe {
            let r = (&raw const (*this).root).cast_mut();
            match root_word::tag(r) {
                ROOT_EMPTY => RootSnapshot::Empty,
                ROOT_LEAF => RootSnapshot::Leaf {
                    ptr: root_word::ptr(r).cast_const(),
                    pop: root_word::third(r) as usize,
                },
                _ => RootSnapshot::Tree {
                    top: Edge::from_words(root_word::ptr(r), root_word::third(r)),
                },
            }
        }
    }

    /// [`Self::insert_pathless_dispatch`] for the holder of a string node's cover
    /// lock, through a raw pointer to the node's core (#1086): readers copy
    /// the core while the holder stores to it, so the holder must not hold
    /// `&mut MapCore`. The root must be empty or a root leaf (a tree's
    /// stores are the engine's per-node brackets, not the cover's).
    ///
    /// # Safety
    ///
    /// `this` points to a live core of a deferred, shared tree whose root is
    /// not a tree, and the caller holds the lock that makes it the core's
    /// only writer.
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    #[inline(always)]
    pub(crate) unsafe fn insert_leaf_state_at(
        this: *mut Self,
        alloc: &NodeAlloc,
        key: Key,
        val: u64,
    ) -> Option<u64> {
        debug_assert!(alloc.occ_enabled() && !alloc.engine_covers_root());
        // SAFETY: caller contract; the root is copied and stored by value
        // through field projections, never borrowed.
        unsafe {
            let rp = &raw mut (*this).root;
            let o = leaf_state_insert_shared(
                rp.read(),
                alloc,
                key,
                val,
                &mut crate::mutate_map::InsertPathMap::empty(),
            );
            if let Some(pop) = o.tree_pop {
                root_word::store_tree_pop(&raw mut (*this).tree_pop, pop);
            }
            if let Some(root) = o.root {
                #[cfg(feature = "occ-stats")]
                if root_fingerprint_of(&rp.read()) != root_fingerprint_of(&root) {
                    crate::occ_stats::note_root_rewrite();
                }
                root_word::store(rp, root);
            }
            o.old
        }
    }

    /// [`Self::remove_pathless_dispatch`] for the holder of a string node's cover
    /// lock; the twin of [`Self::insert_leaf_state_at`].
    ///
    /// # Safety
    ///
    /// As [`Self::insert_leaf_state_at`].
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    #[inline(always)]
    pub(crate) unsafe fn remove_leaf_state_at(
        this: *mut Self,
        alloc: &NodeAlloc,
        key: Key,
    ) -> Option<u64> {
        debug_assert!(alloc.occ_enabled() && !alloc.engine_covers_root());
        // SAFETY: as in `insert_leaf_state_at`.
        unsafe {
            let rp = &raw mut (*this).root;
            let (old, root) = leaf_state_remove_shared(rp.read(), alloc, key);
            if let Some(root) = root {
                #[cfg(feature = "occ-stats")]
                if root_fingerprint_of(&rp.read()) != root_fingerprint_of(&root) {
                    crate::occ_stats::note_root_rewrite();
                }
                root_word::store(rp, root);
            }
            old
        }
    }

    /// Whether the root is a tree, through a raw pointer (see
    /// [`Self::occ_snapshot_of`]).
    ///
    /// # Safety
    ///
    /// As [`Self::occ_snapshot_of`].
    #[inline(always)]
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    pub(crate) unsafe fn root_is_tree_of(this: *const Self) -> bool {
        // SAFETY: caller contract; the tag word heads `Root`.
        unsafe { root_word::tag((&raw const (*this).root).cast_mut()) >= ROOT_TREE }
    }

    /// The entry count, through a raw pointer (see
    /// [`Self::occ_snapshot_of`]).
    ///
    /// # Safety
    ///
    /// As [`Self::occ_snapshot_of`].
    #[inline(always)]
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    pub(crate) unsafe fn len_of(this: *const Self) -> u64 {
        // SAFETY: caller contract; offsets as in `occ_snapshot_of`.
        unsafe {
            let r = (&raw const (*this).root).cast_mut();
            match root_word::tag(r) {
                ROOT_EMPTY => 0,
                ROOT_LEAF => root_word::third(r),
                _ => root_word::tree_pop(&raw const (*this).tree_pop),
            }
        }
    }

    /// [`Self::root_top_ptr`] through a raw pointer: the top edge, with the
    /// provenance of `this`, or `None` when the root is not a tree (no null
    /// constant flows towards a dereference; see `ExpanseStrMap::root_raw`).
    ///
    /// # Safety
    ///
    /// As [`Self::occ_snapshot_of`].
    #[inline(always)]
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    pub(crate) unsafe fn root_top_ptr_of(this: *mut Self) -> Option<NonNull<Edge>> {
        // SAFETY: caller contract; the top edge sits at the offset the
        // layout asserts pin.
        unsafe {
            let r = &raw mut (*this).root;
            if root_word::tag(r) >= ROOT_TREE {
                NonNull::new(
                    r.cast::<u8>()
                        .add(core::mem::offset_of!(RootTreeLayout, top))
                        .cast::<Edge>(),
                )
            } else {
                None
            }
        }
    }

    /// Insert for the holder of a string node's cover on the exclusive path,
    /// in any root state, through a raw pointer to the node's core (#1086):
    /// readers copy the core and walk its tree meanwhile, so the holder forms
    /// no `&mut` to the core or to its top edge. A root leaf goes through
    /// [`Self::insert_leaf_state_at`]; a tree through the engine's OCC walk
    /// from the top edge in place.
    ///
    /// # Safety
    ///
    /// As [`Self::insert_leaf_state_at`], except that the root may be in any
    /// state, and every other writer of the core is excluded.
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    pub(crate) unsafe fn insert_covered_at(
        this: *mut Self,
        alloc: &NodeAlloc,
        key: Key,
        val: u64,
    ) -> Option<u64> {
        // SAFETY: caller contract.
        unsafe {
            let Some(top) = Self::root_top_ptr_of(this) else {
                return Self::insert_leaf_state_at(this, alloc, key, val);
            };
            Self::tree_insert_at::<false>(this, alloc, top.as_ptr(), key, val).0
        }
    }

    /// [`Self::insert_covered_at`] as insert-if-absent, returning the value
    /// slot: the `ins_slot` of a string node's sub-map.
    ///
    /// # Safety
    ///
    /// As [`Self::insert_covered_at`].
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    pub(crate) unsafe fn ins_slot_covered_at(
        this: *mut Self,
        alloc: &NodeAlloc,
        key: Key,
    ) -> core::ptr::NonNull<u64> {
        // SAFETY: caller contract.
        unsafe {
            if !Self::root_is_tree_of(this) {
                if let Some(slot) = Self::leaf_slot_of(this, key) {
                    return slot;
                }
                Self::insert_leaf_state_at(this, alloc, key, 0);
                if let Some(slot) = Self::leaf_slot_of(this, key) {
                    return slot;
                }
                // The insert promoted the root leaf to a tree: find the
                // slot the way a tree insert-if-absent does.
            }
            let top = Self::root_top_ptr_of(this).expect("a root that is not a leaf is a tree");
            let (_, slot) = Self::tree_insert_at::<true>(this, alloc, top.as_ptr(), key, 0);
            core::ptr::NonNull::new(slot).expect("insert returns a slot")
        }
    }

    /// Stores the tree population through a raw pointer (see
    /// [`Self::occ_snapshot_of`]).
    ///
    /// # Safety
    ///
    /// As [`Self::insert_covered_at`].
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    #[inline(always)]
    pub(crate) unsafe fn set_tree_pop_at(this: *mut Self, pop: u64) {
        // SAFETY: caller contract.
        unsafe { root_word::store_tree_pop(&raw mut (*this).tree_pop, pop) };
    }

    /// The tree arm of [`Self::insert_covered_at`]: the engine's OCC walk
    /// from `top`, and the population's store.
    ///
    /// # Safety
    ///
    /// As [`Self::insert_covered_at`], and `top` is the core's top edge.
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    #[inline(always)]
    unsafe fn tree_insert_at<const KEEP: bool>(
        this: *mut Self,
        alloc: &NodeAlloc,
        top: *mut Edge,
        key: Key,
        val: u64,
    ) -> (Option<u64>, *mut u64) {
        // SAFETY: caller contract.
        unsafe {
            let r = mutate_map::map_insert_with_path_occ::<KEEP, true, true>(
                alloc,
                top,
                key,
                val,
                8,
                &mut crate::mutate_map::InsertPathMap::empty(),
                crate::occ::Cover::Tree,
            );
            if r.0.is_none() {
                let p = &raw mut (*this).tree_pop;
                root_word::store_tree_pop(p, root_word::tree_pop(p) + 1);
            }
            r
        }
    }

    /// The value slot of `key` in a root leaf, through a raw pointer; `None`
    /// when the root is not a leaf or holds no such key.
    ///
    /// # Safety
    ///
    /// As [`Self::occ_snapshot_of`], and no other thread stores to the core.
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    unsafe fn leaf_slot_of(this: *mut Self, key: Key) -> Option<core::ptr::NonNull<u64>> {
        // SAFETY: caller contract; the leaf is live while the root names it.
        unsafe {
            let RootSnapshot::Leaf { ptr, pop } = Self::occ_snapshot_of(this) else {
                return None;
            };
            let ptr = core::ptr::NonNull::new(ptr.cast_mut())?;
            let (keys, vals) = Self::leaf_parts(ptr, pop);
            let at = keys.binary_search(&key).ok()?;
            core::ptr::NonNull::new(vals.add(at))
        }
    }

    /// [`Self::insert_covered_at`]'s removal twin, including the root-state
    /// changes a removal makes: a tree emptied to nothing, and a tree
    /// condensed back to a root leaf.
    ///
    /// # Safety
    ///
    /// As [`Self::insert_covered_at`].
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    pub(crate) unsafe fn remove_covered_at(
        this: *mut Self,
        alloc: &NodeAlloc,
        key: Key,
    ) -> Option<u64> {
        // SAFETY: caller contract.
        unsafe {
            let Some(top) = Self::root_top_ptr_of(this) else {
                return Self::remove_leaf_state_at(this, alloc, key);
            };
            let top = top.as_ptr();
            let old = mutate_map::map_remove_occ::<true, true>(
                alloc,
                top,
                key,
                8,
                crate::occ::Cover::Tree,
            )?;
            let p = &raw mut (*this).tree_pop;
            let now = root_word::tree_pop(p) - 1;
            root_word::store_tree_pop(p, now);
            let rp = &raw mut (*this).root;
            if now == 0 {
                debug_assert!(Edge::load_at::<true>(top).is_null());
                root_word::store(rp, Root::Empty);
            } else if now < ROOT_LEAF_CAP as u64 {
                let mut local = Edge::load_at::<true>(top);
                let leaf = Self::condensed_leaf(alloc, &local, now as usize);
                root_word::store(rp, leaf);
                mutate::free_subtree::<true, true>(alloc, &mut local);
            }
            Some(old)
        }
    }

    /// Empties the core through a raw pointer: the removal twin of a whole
    /// string node's sub-map, for a node being disposed of while pinned
    /// readers may still read it.
    ///
    /// # Safety
    ///
    /// As [`Self::insert_covered_at`].
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    pub(crate) unsafe fn clear_at(this: *mut Self, alloc: &NodeAlloc) {
        // SAFETY: caller contract; the root is stored before what it named
        // is retired.
        unsafe {
            let rp = &raw mut (*this).root;
            match Self::occ_snapshot_of(this) {
                RootSnapshot::Empty => {}
                RootSnapshot::Leaf { ptr, pop } => {
                    root_word::store(rp, Root::Empty);
                    alloc.free_bytes_dispatch::<true>(
                        core::ptr::NonNull::new(ptr.cast_mut()).expect("leaf"),
                        leaf_size(pop),
                    );
                }
                RootSnapshot::Tree { top } => {
                    let mut local = top;
                    root_word::store(rp, Root::Empty);
                    mutate::free_subtree::<true, true>(alloc, &mut local);
                }
            }
        }
    }

    /// The root leaf holding the `n` entries of the tree under `top`, built
    /// privately: the condense step of a removal.
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    fn condensed_leaf(alloc: &NodeAlloc, top: &Edge, n: usize) -> Root {
        let new = alloc.alloc_bytes_dispatch::<true>(leaf_size(n));
        let mut written = 0usize;
        let mut from = Some(0u64);
        // SAFETY: engine-maintained trie; the caller excludes its writers.
        while let Some((k, v)) = from.and_then(|f| unsafe { crate::nav::next::<true>(top, f, 8) }) {
            debug_assert!(written < n);
            // SAFETY: in-bounds writes to a private allocation.
            unsafe {
                new.as_ptr().cast::<u64>().add(written).write(k);
                new.as_ptr()
                    .add(leaf_values_offset(n))
                    .cast::<u64>()
                    .add(written)
                    .write(v);
            }
            written += 1;
            from = k.checked_add(1);
        }
        debug_assert_eq!(written, n);
        Root::Leaf { ptr: new, pop: n }
    }

    /// Membership test.
    #[inline(always)]
    #[must_use]
    pub(crate) fn contains_key(&self, key: Key) -> bool {
        self.get(key).is_some()
    }

    /// The root state that a tree-level bracket must cover, as a value:
    /// variant, allocation address and the top edge's two words. Population
    /// is deliberately excluded — a `pop` bump alone is not a root rewrite.
    #[cfg(feature = "occ-stats")]
    fn root_fingerprint(&self) -> (u8, u64, u64) {
        root_fingerprint_of(&self.root)
    }

    /// Inserts `key → val`; returns the replaced value if the key was
    /// already present.
    #[inline(always)]
    pub(crate) fn insert(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
        val: u64,
        path: &mut crate::mutate_map::InsertPathMap,
    ) -> Option<u64> {
        noting_root_rewrite!(self, m => m.insert_inner(alloc, key, val, path))
    }

    /// [`Self::insert`] on a tree whose readers run concurrently (#1086):
    /// [`Self::insert_inner_shared`].
    #[cfg(feature = "std")]
    #[inline(always)]
    pub(crate) fn insert_shared(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
        val: u64,
        path: &mut crate::mutate_map::InsertPathMap,
    ) -> Option<u64> {
        noting_root_rewrite!(self, m => m.insert_inner_shared(alloc, key, val, path))
    }

    /// Single-threaded insert, bypassing OCC checks.
    #[inline(always)]
    pub(crate) fn insert_plain(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
        val: u64,
        path: &mut crate::mutate_map::InsertPathMap,
    ) -> Option<u64> {
        noting_root_rewrite!(self, m => m.insert_inner_plain(alloc, key, val, path))
    }

    #[inline(always)]
    pub(crate) fn insert_dispatch<const OCC: bool, const NESTED: bool>(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
        val: u64,
        path: &mut crate::mutate_map::InsertPathMap,
    ) -> Option<u64> {
        noting_root_rewrite!(self, m => m.insert_inner_dispatch::<OCC, NESTED>(alloc, key, val, path))
    }

    #[inline(always)]
    fn insert_inner(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
        val: u64,
        path: &mut crate::mutate_map::InsertPathMap,
    ) -> Option<u64> {
        // The tree arm; `$walk` is the walk a key the warm path does not take
        // falls to. A hinted tree (#1682) runs the arm too: the warm path
        // does not read the top node, and its walk enters at the child.
        macro_rules! tree_arm {
            ($walk:expr) => {{
                    let prefix = key >> 8;
                    // A warm path never exists on a shared tree: the shared engine
                    // clears the cache on entry and records nothing, so this bypass
                    // is structurally cold there (AGENTS.md §2.1.5); the assert is
                    // the tripwire, not the guard.
                    if path.prefix == prefix {
                        alloc.assert_bracketed();
                        if let Some(mut leaf) = core::ptr::NonNull::new(path.leaf) {
                            let d = (key & 0xFF) as u8;
                            // SAFETY: path holds valid live LeafBitmapL pointer.
                            let node = unsafe { leaf.as_mut() };
                            let sub = (d >> 5) as usize;
                            if let Some(rank) = node.bitmap.test_and_subexpanse_rank(d) {
                                // SAFETY: value subarray holds subexpanse_count values; in-place swap.
                                unsafe {
                                    let slot = node.values[sub].add(rank);
                                    let old = *slot;
                                    slot.write(val);
                                    return Some(old);
                                }
                            }
                            let rank = node.bitmap.subexpanse_rank(d) as usize;
                            let old_n = node.bitmap.subexpanse_count(sub) as usize;
                            if old_n > 0
                                && crate::leaf::cap_class(old_n + 1) == crate::leaf::cap_class(old_n)
                            {
                                // Fast path: spare class capacity — shift in place.
                                // SAFETY: the subarray holds cap_class(old_n) slots.
                                unsafe {
                                    let arr = node.values[sub];
                                    core::ptr::copy(arr.add(rank), arr.add(rank + 1), old_n - rank);
                                    arr.add(rank).write(val);
                                }
                            } else {
                                let new = alloc
                                    .alloc_bytes_plain(crate::mutate::sub_vals_size(old_n + 1))
                                    .cast::<u64>();
                                // SAFETY: copy old_n values around the inserted rank.
                                unsafe {
                                    if old_n > 0 {
                                        let old = node.values[sub];
                                        new.as_ptr().copy_from_nonoverlapping(old, rank);
                                        new.as_ptr()
                                            .add(rank + 1)
                                            .copy_from_nonoverlapping(old.add(rank), old_n - rank);
                                        alloc.free_bytes_plain(
                                            core::ptr::NonNull::new(old.cast()).expect("values"),
                                            crate::mutate::sub_vals_size(old_n),
                                        );
                                    }
                                    new.as_ptr().add(rank).write(val);
                                }
                                node.values[sub] = new.as_ptr();
                            }
                            node.bitmap.set(d);
                            path.pending_pop += 1;
                            path.terminal_pop += 1;
                            self.tree_pop += 1;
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
                            return None;
                        } else if let Some(leaf1) = core::ptr::NonNull::new(path.leaf1) {
                            let d = (key & 0xFF) as u8;
                            let cur_pop = path.terminal_pop as usize;
                            let base = leaf1.as_ptr();
                            // SAFETY: base points to a live Leaf1 allocation; map_keys_offset is in-bounds.
                            let keys_ptr = unsafe { base.add(crate::leaf::map_keys_offset(cur_pop)) };
                            // SAFETY: cur_pop >= 1 when leaf1 is active, so cur_pop - 1 is in bounds.
                            let last = unsafe { *keys_ptr.add(cur_pop - 1) };
                            if d > last {
                                if cur_pop < crate::mutate::LEAF1_CAP
                                    && crate::leaf::cap_class(cur_pop + 1)
                                        == crate::leaf::cap_class(cur_pop)
                                {
                                    // SAFETY: spare class capacity in the live Leaf1 allocation.
                                    unsafe {
                                        *keys_ptr.add(cur_pop) = d;
                                        let vals = base.cast::<u64>();
                                        vals.add(cur_pop).write(val);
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
                                    return None;
                                }
                            } else if d == last {
                                // SAFETY: cur_pop - 1 is the existing slot for `last`.
                                unsafe {
                                    let vals = base.cast::<u64>();
                                    let slot = vals.add(cur_pop - 1);
                                    let old = *slot;
                                    slot.write(val);
                                    return Some(old);
                                }
                            }
                        }
                    }
                    path.clear();
                    // One OCC check per operation, where the runtime dispatch
                    // always sat; the shared monomorph brackets every store by the
                    // node that holds it and bumps the population atomically.
                    $walk
            }};
        }
        match &mut self.root {
            Root::Empty => {
                let ptr = alloc.alloc_bytes(leaf_size(1));
                // SAFETY: fresh allocation: key slot then value slot.
                unsafe {
                    ptr.as_ptr().cast::<u64>().write(key);
                    ptr.as_ptr()
                        .add(leaf_values_offset(1))
                        .cast::<u64>()
                        .write(val);
                }
                self.root = Root::Leaf { ptr, pop: 1 };
                None
            }
            Root::Leaf { ptr, pop } => {
                let (ptr, pop) = (*ptr, *pop);
                let (keys, vals) = Self::leaf_parts(ptr, pop);
                let (hit, at) = if pop > 0 {
                    let last = keys[pop - 1];
                    if key > last {
                        (false, pop)
                    } else if key == last {
                        (true, pop - 1)
                    } else {
                        match keys.binary_search(&key) {
                            Ok(pos) => (true, pos),
                            Err(pos) => (false, pos),
                        }
                    }
                } else {
                    // Zero keys: the hinted tree (#1682), on the test a leaf
                    // insert always made.
                    return tree_arm!(
                        hinted_insert::<false, false>(
                            alloc,
                            &mut self.root,
                            &mut self.tree_pop,
                            path,
                            ptr,
                            key,
                            val
                        )
                        .0
                    );
                };
                if hit {
                    // SAFETY: in-place value swap.
                    unsafe {
                        let slot = vals.add(at);
                        let old = *slot;
                        slot.write(val);
                        return Some(old);
                    }
                }
                if pop < ROOT_LEAF_CAP {
                    if leaf_size(pop + 1) == leaf_size(pop) {
                        // Spare class capacity: shift both areas in
                        // place, no allocation and no copy of the
                        // whole leaf.
                        // SAFETY: same class, so the areas keep their
                        // offsets and the extra slot is in bounds.
                        unsafe {
                            let base = ptr.as_ptr().cast::<u64>();
                            core::ptr::copy(base.add(at), base.add(at + 1), pop - at);
                            base.add(at).write(key);
                            let v = ptr.as_ptr().add(leaf_values_offset(pop)).cast::<u64>();
                            core::ptr::copy(v.add(at), v.add(at + 1), pop - at);
                            v.add(at).write(val);
                        }
                        self.root = Root::Leaf { ptr, pop: pop + 1 };
                        return None;
                    }
                    let new = alloc.alloc_bytes(leaf_size(pop + 1));
                    // SAFETY: copy keys and values around the insertion
                    // point into the fresh (pop + 1)-entry leaf.
                    unsafe {
                        let nk = new.as_ptr().cast::<u64>();
                        nk.copy_from_nonoverlapping(keys.as_ptr(), at);
                        nk.add(at).write(key);
                        nk.add(at + 1)
                            .copy_from_nonoverlapping(keys.as_ptr().add(at), pop - at);
                        let nv = new.as_ptr().add(leaf_values_offset(pop + 1)).cast::<u64>();
                        nv.copy_from_nonoverlapping(vals, at);
                        nv.add(at).write(val);
                        nv.add(at + 1)
                            .copy_from_nonoverlapping(vals.add(at), pop - at);
                        alloc.free_bytes(ptr, leaf_size(pop));
                    }
                    self.root = Root::Leaf {
                        ptr: new,
                        pop: pop + 1,
                    };
                    None
                } else {
                    // Root leaf overflow: build the level-8 trie. The build
                    // is private until `self.root` is set; on a shared tree
                    // the wrapper holds the tree bracket for this root-state
                    // change (`sync::Shared::write_root_covered`) and the
                    // shared engine builds under a scratch word — never the
                    // tree word (a nested `begin` would make it even
                    // mid-write), never a node's own (an upgrade inside the
                    // build marks that node obsolete, which needs it even).
                    let top = by_mode!(alloc, promote_leaf(alloc, keys, vals, key, val, path));
                    // SAFETY: old root leaf no longer referenced.
                    unsafe { alloc.free_bytes(ptr, leaf_size(pop)) };
                    self.tree_pop = pop as u64 + 1;
                    self.root = Root::tree_of(alloc, top);
                    None
                }
            }
            Root::Tree { top } => tree_arm!(
                by_mode!(
                    alloc,
                    tree_insert::<false>(alloc, &mut self.tree_pop, path, top, key, val, 8)
                )
                .0
            ),
        }
    }

    /// [`Self::insert_inner`] for a shared tree: the stores into a live root
    /// leaf are atomic words (`bits::shared_word`). A copy of the
    /// plain body, not a generic one: making the plain body generic over the
    /// access mode changed the plain callers' register allocation (#1086).
    #[cfg(feature = "std")]
    #[inline(always)]
    fn insert_inner_shared(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
        val: u64,
        path: &mut crate::mutate_map::InsertPathMap,
    ) -> Option<u64> {
        match &mut self.root {
            Root::Empty => {
                let ptr = alloc.alloc_bytes(leaf_size(1));
                // SAFETY: fresh allocation: key slot then value slot.
                unsafe {
                    ptr.as_ptr().cast::<u64>().write(key);
                    ptr.as_ptr()
                        .add(leaf_values_offset(1))
                        .cast::<u64>()
                        .write(val);
                }
                self.root = Root::Leaf { ptr, pop: 1 };
                None
            }
            Root::Leaf { ptr, pop } => {
                let (ptr, pop) = (*ptr, *pop);
                let (keys, vals) = Self::leaf_parts(ptr, pop);
                let (hit, at) = if pop > 0 {
                    let last = keys[pop - 1];
                    if key > last {
                        (false, pop)
                    } else if key == last {
                        (true, pop - 1)
                    } else {
                        match keys.binary_search(&key) {
                            Ok(pos) => (true, pos),
                            Err(pos) => (false, pos),
                        }
                    }
                } else {
                    // A hinted tree (#1682) is never shared (`Root::tree_of`).
                    debug_assert!(false, "hinted root on a shared tree");
                    (false, 0)
                };
                if hit {
                    // SAFETY: in-place value swap.
                    unsafe {
                        let slot = vals.add(at);
                        let old = *slot;
                        shared_word::store::<true>(slot, val);
                        return Some(old);
                    }
                }
                if pop < ROOT_LEAF_CAP {
                    if leaf_size(pop + 1) == leaf_size(pop) {
                        // Spare class capacity: shift both areas in
                        // place, no allocation and no copy of the
                        // whole leaf.
                        // SAFETY: same class, so the areas keep their
                        // offsets and the extra slot is in bounds.
                        unsafe {
                            let base = ptr.as_ptr().cast::<u64>();
                            shared_word::shift_up::<true>(base, at, pop - at);
                            shared_word::store::<true>(base.add(at), key);
                            let v = ptr.as_ptr().add(leaf_values_offset(pop)).cast::<u64>();
                            shared_word::shift_up::<true>(v, at, pop - at);
                            shared_word::store::<true>(v.add(at), val);
                        }
                        self.root = Root::Leaf { ptr, pop: pop + 1 };
                        return None;
                    }
                    let new = alloc.alloc_bytes(leaf_size(pop + 1));
                    // SAFETY: copy keys and values around the insertion
                    // point into the fresh (pop + 1)-entry leaf.
                    unsafe {
                        let nk = new.as_ptr().cast::<u64>();
                        nk.copy_from_nonoverlapping(keys.as_ptr(), at);
                        nk.add(at).write(key);
                        nk.add(at + 1)
                            .copy_from_nonoverlapping(keys.as_ptr().add(at), pop - at);
                        let nv = new.as_ptr().add(leaf_values_offset(pop + 1)).cast::<u64>();
                        nv.copy_from_nonoverlapping(vals, at);
                        nv.add(at).write(val);
                        nv.add(at + 1)
                            .copy_from_nonoverlapping(vals.add(at), pop - at);
                        alloc.free_bytes(ptr, leaf_size(pop));
                    }
                    self.root = Root::Leaf {
                        ptr: new,
                        pop: pop + 1,
                    };
                    None
                } else {
                    // Root leaf overflow: build the level-8 trie. The build
                    // is private until `self.root` is set; on a shared tree
                    // the wrapper holds the tree bracket for this root-state
                    // change (`sync::Shared::write_root_covered`) and the
                    // shared engine builds under a scratch word — never the
                    // tree word (a nested `begin` would make it even
                    // mid-write), never a node's own (an upgrade inside the
                    // build marks that node obsolete, which needs it even).
                    let top = by_mode!(alloc, promote_leaf(alloc, keys, vals, key, val, path));
                    // SAFETY: old root leaf no longer referenced.
                    unsafe { alloc.free_bytes(ptr, leaf_size(pop)) };
                    self.tree_pop = pop as u64 + 1;
                    self.root = Root::Tree { top };
                    None
                }
            }
            Root::Tree { top } => {
                let prefix = key >> 8;
                // A warm path never exists on a shared tree: the shared engine
                // clears the cache on entry and records nothing, so this bypass
                // is structurally cold there (AGENTS.md §2.1.5); the assert is
                // the tripwire, not the guard.
                if path.prefix == prefix {
                    alloc.assert_bracketed();
                    if let Some(mut leaf) = core::ptr::NonNull::new(path.leaf) {
                        let d = (key & 0xFF) as u8;
                        // SAFETY: path holds valid live LeafBitmapL pointer.
                        let node = unsafe { leaf.as_mut() };
                        let sub = (d >> 5) as usize;
                        if let Some(rank) = node.bitmap.test_and_subexpanse_rank(d) {
                            // SAFETY: value subarray holds subexpanse_count values; in-place swap.
                            unsafe {
                                let slot = node.values[sub].add(rank);
                                let old = *slot;
                                slot.write(val);
                                return Some(old);
                            }
                        }
                        let rank = node.bitmap.subexpanse_rank(d) as usize;
                        let old_n = node.bitmap.subexpanse_count(sub) as usize;
                        if old_n > 0
                            && crate::leaf::cap_class(old_n + 1) == crate::leaf::cap_class(old_n)
                        {
                            // Fast path: spare class capacity — shift in place.
                            // SAFETY: the subarray holds cap_class(old_n) slots.
                            unsafe {
                                let arr = node.values[sub];
                                core::ptr::copy(arr.add(rank), arr.add(rank + 1), old_n - rank);
                                arr.add(rank).write(val);
                            }
                        } else {
                            let new = alloc
                                .alloc_bytes_plain(crate::mutate::sub_vals_size(old_n + 1))
                                .cast::<u64>();
                            // SAFETY: copy old_n values around the inserted rank.
                            unsafe {
                                if old_n > 0 {
                                    let old = node.values[sub];
                                    new.as_ptr().copy_from_nonoverlapping(old, rank);
                                    new.as_ptr()
                                        .add(rank + 1)
                                        .copy_from_nonoverlapping(old.add(rank), old_n - rank);
                                    alloc.free_bytes_plain(
                                        core::ptr::NonNull::new(old.cast()).expect("values"),
                                        crate::mutate::sub_vals_size(old_n),
                                    );
                                }
                                new.as_ptr().add(rank).write(val);
                            }
                            node.values[sub] = new.as_ptr();
                        }
                        node.bitmap.set(d);
                        path.pending_pop += 1;
                        path.terminal_pop += 1;
                        self.tree_pop += 1;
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
                        return None;
                    } else if let Some(leaf1) = core::ptr::NonNull::new(path.leaf1) {
                        let d = (key & 0xFF) as u8;
                        let cur_pop = path.terminal_pop as usize;
                        let base = leaf1.as_ptr();
                        // SAFETY: base points to a live Leaf1 allocation; map_keys_offset is in-bounds.
                        let keys_ptr = unsafe { base.add(crate::leaf::map_keys_offset(cur_pop)) };
                        // SAFETY: cur_pop >= 1 when leaf1 is active, so cur_pop - 1 is in bounds.
                        let last = unsafe { *keys_ptr.add(cur_pop - 1) };
                        if d > last {
                            if cur_pop < crate::mutate::LEAF1_CAP
                                && crate::leaf::cap_class(cur_pop + 1)
                                    == crate::leaf::cap_class(cur_pop)
                            {
                                // SAFETY: spare class capacity in the live Leaf1 allocation.
                                unsafe {
                                    *keys_ptr.add(cur_pop) = d;
                                    let vals = base.cast::<u64>();
                                    vals.add(cur_pop).write(val);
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
                                return None;
                            }
                        } else if d == last {
                            // SAFETY: cur_pop - 1 is the existing slot for `last`.
                            unsafe {
                                let vals = base.cast::<u64>();
                                let slot = vals.add(cur_pop - 1);
                                let old = *slot;
                                slot.write(val);
                                return Some(old);
                            }
                        }
                    }
                }
                path.clear();
                // One OCC check per operation, where the runtime dispatch
                // always sat; the shared monomorph brackets every store by the
                // node that holds it and bumps the population atomically.
                by_mode!(
                    alloc,
                    tree_insert::<false>(alloc, &mut self.tree_pop, path, top, key, val, 8)
                )
                .0
            }
        }
    }

    #[inline(always)]
    fn insert_inner_plain(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
        val: u64,
        path: &mut crate::mutate_map::InsertPathMap,
    ) -> Option<u64> {
        // The tree arm; `$walk` is the walk a key the warm path does not take
        // falls to. A hinted tree (#1682) runs the arm too: the warm path
        // does not read the top node, and its walk enters at the child.
        macro_rules! tree_arm {
            ($walk:expr) => {{
                    let prefix = key >> 8;
                    if path.prefix == prefix {
                        alloc.assert_bracketed();
                        if let Some(mut leaf) = core::ptr::NonNull::new(path.leaf) {
                            let d = (key & 0xFF) as u8;
                            // SAFETY: path holds valid live LeafBitmapL pointer.
                            let node = unsafe { leaf.as_mut() };
                            let sub = (d >> 5) as usize;
                            if let Some(rank) = node.bitmap.test_and_subexpanse_rank(d) {
                                // SAFETY: value subarray holds subexpanse_count values; in-place swap.
                                unsafe {
                                    let slot = node.values[sub].add(rank);
                                    let old = *slot;
                                    slot.write(val);
                                    return Some(old);
                                }
                            }
                            let rank = node.bitmap.subexpanse_rank(d) as usize;
                            let old_n = node.bitmap.subexpanse_count(sub) as usize;
                            if old_n > 0
                                && crate::leaf::cap_class(old_n + 1) == crate::leaf::cap_class(old_n)
                            {
                                // Fast path: spare class capacity — shift in place.
                                // SAFETY: the subarray holds cap_class(old_n) slots.
                                unsafe {
                                    let arr = node.values[sub];
                                    core::ptr::copy(arr.add(rank), arr.add(rank + 1), old_n - rank);
                                    arr.add(rank).write(val);
                                }
                            } else {
                                let new = alloc
                                    .alloc_bytes_plain(crate::mutate::sub_vals_size(old_n + 1))
                                    .cast::<u64>();
                                // SAFETY: copy old_n values around the inserted rank.
                                unsafe {
                                    if old_n > 0 {
                                        let old = node.values[sub];
                                        new.as_ptr().copy_from_nonoverlapping(old, rank);
                                        new.as_ptr()
                                            .add(rank + 1)
                                            .copy_from_nonoverlapping(old.add(rank), old_n - rank);
                                        alloc.free_bytes_plain(
                                            core::ptr::NonNull::new(old.cast()).expect("values"),
                                            crate::mutate::sub_vals_size(old_n),
                                        );
                                    }
                                    new.as_ptr().add(rank).write(val);
                                }
                                node.values[sub] = new.as_ptr();
                            }
                            node.bitmap.set(d);
                            path.pending_pop += 1;
                            path.terminal_pop += 1;
                            self.tree_pop += 1;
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
                            return None;
                        } else if let Some(leaf1) = core::ptr::NonNull::new(path.leaf1) {
                            let d = (key & 0xFF) as u8;
                            let cur_pop = path.terminal_pop as usize;
                            let base = leaf1.as_ptr();
                            // SAFETY: base points to a live Leaf1 allocation; map_keys_offset is in-bounds.
                            let keys_ptr = unsafe { base.add(crate::leaf::map_keys_offset(cur_pop)) };
                            // SAFETY: cur_pop >= 1 when leaf1 is active, so cur_pop - 1 is in bounds.
                            let last = unsafe { *keys_ptr.add(cur_pop - 1) };
                            if d > last {
                                if cur_pop < crate::mutate::LEAF1_CAP
                                    && crate::leaf::cap_class(cur_pop + 1)
                                        == crate::leaf::cap_class(cur_pop)
                                {
                                    // SAFETY: spare class capacity in the live Leaf1 allocation.
                                    unsafe {
                                        *keys_ptr.add(cur_pop) = d;
                                        let vals = base.cast::<u64>();
                                        vals.add(cur_pop).write(val);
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
                                    return None;
                                }
                            } else if d == last {
                                // SAFETY: cur_pop - 1 is the existing slot for `last`.
                                unsafe {
                                    let vals = base.cast::<u64>();
                                    let slot = vals.add(cur_pop - 1);
                                    let old = *slot;
                                    slot.write(val);
                                    return Some(old);
                                }
                            }
                        }
                    }
                    path.clear();
                    $walk
            }};
        }
        match &mut self.root {
            Root::Empty => {
                let ptr = alloc.alloc_bytes_plain(leaf_size(1));
                // SAFETY: fresh allocation: key slot then value slot.
                unsafe {
                    ptr.as_ptr().cast::<u64>().write(key);
                    ptr.as_ptr()
                        .add(leaf_values_offset(1))
                        .cast::<u64>()
                        .write(val);
                }
                self.root = Root::Leaf { ptr, pop: 1 };
                None
            }
            Root::Leaf { ptr, pop } => {
                let (ptr, pop) = (*ptr, *pop);
                let (keys, vals) = Self::leaf_parts(ptr, pop);
                let (hit, at) = if pop > 0 {
                    let last = keys[pop - 1];
                    if key > last {
                        (false, pop)
                    } else if key == last {
                        (true, pop - 1)
                    } else {
                        match keys.binary_search(&key) {
                            Ok(pos) => (true, pos),
                            Err(pos) => (false, pos),
                        }
                    }
                } else {
                    // Zero keys: the hinted tree (#1682), on the test a leaf
                    // insert always made.
                    return tree_arm!(
                        hinted_insert::<false, false>(
                            alloc,
                            &mut self.root,
                            &mut self.tree_pop,
                            path,
                            ptr,
                            key,
                            val
                        )
                        .0
                    );
                };
                if hit {
                    // SAFETY: in-place value swap.
                    unsafe {
                        let slot = vals.add(at);
                        let old = *slot;
                        slot.write(val);
                        return Some(old);
                    }
                }
                if pop < ROOT_LEAF_CAP {
                    if leaf_size(pop + 1) == leaf_size(pop) {
                        // Spare class capacity: shift both areas in
                        // place, no allocation and no copy of the
                        // whole leaf.
                        // SAFETY: same class, so the areas keep their
                        // offsets and the extra slot is in bounds.
                        unsafe {
                            let base = ptr.as_ptr().cast::<u64>();
                            core::ptr::copy(base.add(at), base.add(at + 1), pop - at);
                            base.add(at).write(key);
                            let v = ptr.as_ptr().add(leaf_values_offset(pop)).cast::<u64>();
                            core::ptr::copy(v.add(at), v.add(at + 1), pop - at);
                            v.add(at).write(val);
                        }
                        self.root = Root::Leaf { ptr, pop: pop + 1 };
                        return None;
                    }
                    let new = alloc.alloc_bytes_plain(leaf_size(pop + 1));
                    // SAFETY: copy keys and values around the insertion
                    // point into the fresh (pop + 1)-entry leaf.
                    unsafe {
                        let nk = new.as_ptr().cast::<u64>();
                        nk.copy_from_nonoverlapping(keys.as_ptr(), at);
                        nk.add(at).write(key);
                        nk.add(at + 1)
                            .copy_from_nonoverlapping(keys.as_ptr().add(at), pop - at);
                        let nv = new.as_ptr().add(leaf_values_offset(pop + 1)).cast::<u64>();
                        nv.copy_from_nonoverlapping(vals, at);
                        nv.add(at).write(val);
                        nv.add(at + 1)
                            .copy_from_nonoverlapping(vals.add(at), pop - at);
                        alloc.free_bytes_plain(ptr, leaf_size(pop));
                    }
                    self.root = Root::Leaf {
                        ptr: new,
                        pop: pop + 1,
                    };
                    None
                } else {
                    let top = promote_leaf::<false, false>(alloc, keys, vals, key, val, path);
                    // SAFETY: old root leaf no longer referenced.
                    unsafe { alloc.free_bytes_plain(ptr, leaf_size(pop)) };
                    self.tree_pop = pop as u64 + 1;
                    self.root = Root::tree_of(alloc, top);
                    None
                }
            }
            Root::Tree { top, .. } => tree_arm!(
                tree_insert::<false, false, false>(
                    alloc,
                    &mut self.tree_pop,
                    path,
                    top,
                    key,
                    val,
                    8
                )
                .0
            ),
        }
    }

    #[inline(always)]
    fn insert_inner_dispatch<const OCC: bool, const NESTED: bool>(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
        val: u64,
        path: &mut crate::mutate_map::InsertPathMap,
    ) -> Option<u64> {
        match &mut self.root {
            Root::Tree { top } => {
                path.clear();
                return tree_insert::<false, OCC, NESTED>(
                    alloc,
                    &mut self.tree_pop,
                    path,
                    top,
                    key,
                    val,
                    8,
                )
                .0;
            }
            // A hinted tree (#1682); never on a shared tree.
            Root::Leaf { ptr, pop: 0 } if !OCC => {
                let node = *ptr;
                path.clear();
                return hinted_insert::<false, NESTED>(
                    alloc,
                    &mut self.root,
                    &mut self.tree_pop,
                    path,
                    node,
                    key,
                    val,
                )
                .0;
            }
            _ => {}
        }
        let o = leaf_state_insert::<OCC, NESTED>(self.root, alloc, key, val, path);
        if let Some(pop) = o.tree_pop {
            self.tree_pop = pop;
        }
        if let Some(root) = o.root {
            self.root = root;
        }
        o.old
    }

    /// Removes `key`; returns its value if it was present.
    #[inline(always)]
    pub(crate) fn remove(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
        path: &mut crate::mutate_map::InsertPathMap,
    ) -> Option<u64> {
        noting_root_rewrite!(self, m => m.remove_inner(alloc, key, path))
    }

    /// [`Self::remove`] on a tree whose readers run concurrently; as
    /// [`Self::insert_shared`].
    #[cfg(feature = "std")]
    #[inline(always)]
    pub(crate) fn remove_shared(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
        path: &mut crate::mutate_map::InsertPathMap,
    ) -> Option<u64> {
        noting_root_rewrite!(self, m => m.remove_inner_shared(alloc, key, path))
    }

    /// Single-threaded remove, bypassing OCC checks.
    #[inline(always)]
    pub(crate) fn remove_plain(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
        path: &mut crate::mutate_map::InsertPathMap,
    ) -> Option<u64> {
        noting_root_rewrite!(self, m => m.remove_inner_dispatch::<false, false>(alloc, key, path))
    }

    #[inline(always)]
    pub(crate) fn remove_dispatch<const OCC: bool, const NESTED: bool>(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
        path: &mut crate::mutate_map::InsertPathMap,
    ) -> Option<u64> {
        noting_root_rewrite!(self, m => m.remove_inner_dispatch::<OCC, NESTED>(alloc, key, path))
    }

    /// Removal from a hinted tree (#1682) whose top node is `node`: the walk
    /// enters at the top node's one child with seven undecoded bytes. A key
    /// whose top byte is not that child's digit is absent. The allocator of
    /// a hinted tree was never shared, so this is the plain walk.
    #[inline(always)]
    fn hinted_remove<const NESTED: bool>(
        &mut self,
        alloc: &NodeAlloc,
        node: NonNull<u8>,
        key: Key,
        path: &mut crate::mutate_map::InsertPathMap,
    ) -> Option<u64> {
        // SAFETY: `node` is this hinted root's top node.
        let child = unsafe { Root::hint_entry(node, key) }?;
        let (old, now) = tree_remove::<false, NESTED>(
            alloc,
            &mut self.tree_pop,
            // SAFETY: the top node's one child slot, live while the tree is,
            // and reached by this exclusive borrow of the map alone.
            unsafe { &mut *child },
            key,
            7,
        );
        if old.is_some() && now < ROOT_LEAF_CAP as u64 {
            // The hysteresis twin of the root-leaf promotion, so a tree is
            // condensed long before it can empty. Through `by_mode!`, as the
            // ordinary tree arm: the plain form of this walk is named in one
            // place.
            debug_assert!(now > 0);
            by_mode!(alloc, 1 self.condense_to_root_leaf(alloc, path));
        }
        old
    }

    #[inline(always)]
    fn remove_inner(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
        path: &mut crate::mutate_map::InsertPathMap,
    ) -> Option<u64> {
        path.clear();
        match &mut self.root {
            Root::Empty => None,
            Root::Leaf { ptr, pop } => {
                let (ptr, pop) = (*ptr, *pop);
                if pop == 0 {
                    // The hinted tree (#1682), on the test a leaf's search
                    // always made.
                    return self.hinted_remove::<false>(alloc, ptr, key, path);
                }
                let (keys, vals) = Self::leaf_parts(ptr, pop);
                let at = keys.binary_search(&key).ok()?;
                // SAFETY: in-bounds value read.
                let old = unsafe { *vals.add(at) };
                if pop == 1 {
                    // SAFETY: last entry removed; free the leaf.
                    unsafe { alloc.free_bytes(ptr, leaf_size(1)) };
                    self.root = Root::Empty;
                } else if crate::leaf::cap_class(pop - 1) == crate::leaf::cap_class(pop) {
                    // Fast path: capacity class unchanged — shift surviving entries in-place.
                    // SAFETY: in-place shift inside class-sized buffer.
                    unsafe {
                        let nk = ptr.as_ptr().cast::<u64>();
                        core::ptr::copy(nk.add(at + 1), nk.add(at), pop - 1 - at);
                        core::ptr::copy(vals.add(at + 1), vals.add(at), pop - 1 - at);
                    }
                    self.root = Root::Leaf { ptr, pop: pop - 1 };
                } else {
                    let new = alloc.alloc_bytes(leaf_size(pop - 1));
                    // SAFETY: copy the surviving keys/values into the
                    // smaller leaf.
                    unsafe {
                        let nk = new.as_ptr().cast::<u64>();
                        nk.copy_from_nonoverlapping(keys.as_ptr(), at);
                        nk.add(at)
                            .copy_from_nonoverlapping(keys.as_ptr().add(at + 1), pop - 1 - at);
                        let nv = new.as_ptr().add(leaf_values_offset(pop - 1)).cast::<u64>();
                        nv.copy_from_nonoverlapping(vals, at);
                        nv.add(at)
                            .copy_from_nonoverlapping(vals.add(at + 1), pop - 1 - at);
                        alloc.free_bytes(ptr, leaf_size(pop));
                    }
                    self.root = Root::Leaf {
                        ptr: new,
                        pop: pop - 1,
                    };
                }
                Some(old)
            }
            Root::Tree { top } => {
                // One OCC check per operation, where the runtime dispatch
                // always sat (see `insert_inner`).
                let (old, now) =
                    by_mode!(alloc, tree_remove(alloc, &mut self.tree_pop, top, key, 8));
                if old.is_some() {
                    if now == 0 {
                        debug_assert!(top.is_null());
                        // A root-state change: on a shared tree whose engine
                        // covers the root, the tree word brackets it (a no-op
                        // elsewhere; one load on this rare path).
                        crate::occ::tree_begin_if::<true>(alloc);
                        self.root = Root::Empty;
                        crate::occ::tree_end_if::<true>(alloc);
                    } else if now < ROOT_LEAF_CAP as u64 {
                        // Hysteresis twin of the root-leaf promotion; a
                        // root-state change, as above.
                        crate::occ::tree_begin_if::<true>(alloc);
                        by_mode!(alloc, 1 self.condense_to_root_leaf(alloc, path));
                        crate::occ::tree_end_if::<true>(alloc);
                    }
                }
                old
            }
        }
    }

    /// [`Self::remove_inner`] for a shared tree; as
    /// [`Self::insert_inner_shared`].
    #[cfg(feature = "std")]
    #[inline(always)]
    fn remove_inner_shared(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
        path: &mut crate::mutate_map::InsertPathMap,
    ) -> Option<u64> {
        path.clear();
        match &mut self.root {
            Root::Empty => None,
            Root::Leaf { ptr, pop } => {
                let (ptr, pop) = (*ptr, *pop);
                // A hinted tree (#1682) is never shared (`Root::tree_of`).
                debug_assert!(pop != 0, "hinted root on a shared tree");
                let (keys, vals) = Self::leaf_parts(ptr, pop);
                let at = keys.binary_search(&key).ok()?;
                // SAFETY: in-bounds value read.
                let old = unsafe { *vals.add(at) };
                if pop == 1 {
                    // SAFETY: last entry removed; free the leaf.
                    unsafe { alloc.free_bytes(ptr, leaf_size(1)) };
                    self.root = Root::Empty;
                } else if crate::leaf::cap_class(pop - 1) == crate::leaf::cap_class(pop) {
                    // Fast path: capacity class unchanged — shift surviving entries in-place.
                    // SAFETY: in-place shift inside class-sized buffer.
                    unsafe {
                        let nk = ptr.as_ptr().cast::<u64>();
                        shared_word::shift_down::<true>(nk, at, pop - 1 - at);
                        shared_word::shift_down::<true>(vals, at, pop - 1 - at);
                    }
                    self.root = Root::Leaf { ptr, pop: pop - 1 };
                } else {
                    let new = alloc.alloc_bytes(leaf_size(pop - 1));
                    // SAFETY: copy the surviving keys/values into the
                    // smaller leaf.
                    unsafe {
                        let nk = new.as_ptr().cast::<u64>();
                        nk.copy_from_nonoverlapping(keys.as_ptr(), at);
                        nk.add(at)
                            .copy_from_nonoverlapping(keys.as_ptr().add(at + 1), pop - 1 - at);
                        let nv = new.as_ptr().add(leaf_values_offset(pop - 1)).cast::<u64>();
                        nv.copy_from_nonoverlapping(vals, at);
                        nv.add(at)
                            .copy_from_nonoverlapping(vals.add(at + 1), pop - 1 - at);
                        alloc.free_bytes(ptr, leaf_size(pop));
                    }
                    self.root = Root::Leaf {
                        ptr: new,
                        pop: pop - 1,
                    };
                }
                Some(old)
            }
            Root::Tree { top } => {
                // One OCC check per operation, where the runtime dispatch
                // always sat (see `insert_inner`).
                let (old, now) =
                    by_mode!(alloc, tree_remove(alloc, &mut self.tree_pop, top, key, 8));
                if old.is_some() {
                    if now == 0 {
                        debug_assert!(top.is_null());
                        // A root-state change: on a shared tree whose engine
                        // covers the root, the tree word brackets it (a no-op
                        // elsewhere; one load on this rare path).
                        crate::occ::tree_begin_if::<true>(alloc);
                        self.root = Root::Empty;
                        crate::occ::tree_end_if::<true>(alloc);
                    } else if now < ROOT_LEAF_CAP as u64 {
                        // Hysteresis twin of the root-leaf promotion; a
                        // root-state change, as above.
                        crate::occ::tree_begin_if::<true>(alloc);
                        by_mode!(alloc, 1 self.condense_to_root_leaf(alloc, path));
                        crate::occ::tree_end_if::<true>(alloc);
                    }
                }
                old
            }
        }
    }

    #[inline(always)]
    fn remove_inner_dispatch<const OCC: bool, const NESTED: bool>(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
        path: &mut crate::mutate_map::InsertPathMap,
    ) -> Option<u64> {
        path.clear();
        match &mut self.root {
            // A hinted tree (#1682); never on a shared tree.
            Root::Leaf { ptr, pop: 0 } if !OCC => {
                let node = *ptr;
                self.hinted_remove::<NESTED>(alloc, node, key, path)
            }
            Root::Empty | Root::Leaf { .. } => {
                let (old, root) = leaf_state_remove::<OCC>(self.root, alloc, key);
                if let Some(root) = root {
                    self.root = root;
                }
                old
            }
            Root::Tree { top } => {
                // One OCC check per operation, where the runtime dispatch
                // always sat (see `insert_inner`).
                let (old, now) = tree_remove::<OCC, NESTED>(alloc, &mut self.tree_pop, top, key, 8);
                if old.is_some() {
                    if now == 0 {
                        debug_assert!(top.is_null());
                        // A root-state change: on a shared tree whose engine
                        // covers the root, the tree word brackets it (a no-op
                        // elsewhere; one load on this rare path).
                        crate::occ::tree_begin_if::<OCC>(alloc);
                        self.root = Root::Empty;
                        crate::occ::tree_end_if::<OCC>(alloc);
                    } else if now < ROOT_LEAF_CAP as u64 {
                        // Hysteresis twin of the root-leaf promotion; a
                        // root-state change, as above.
                        crate::occ::tree_begin_if::<OCC>(alloc);
                        self.condense_to_root_leaf::<OCC>(alloc, path);
                        crate::occ::tree_end_if::<OCC>(alloc);
                    }
                }
                old
            }
        }
    }

    /// Removes every entry (frees through `alloc`, which must be the
    /// allocator that produced this core's nodes).
    ///
    /// The caller's accounting invariant (`bytes_in_use == 0` after a
    /// lone map clears) lives with the allocator's owner — a shared
    /// allocator still carries its other cores' bytes here.
    #[inline(always)]
    pub(crate) fn clear<const OCC: bool>(
        &mut self,
        alloc: &NodeAlloc,
        path: &mut crate::mutate_map::InsertPathMap,
    ) {
        path.clear();
        match &mut self.root {
            Root::Empty => {}
            // A hinted tree (#1682): freed from the top edge the hint stands
            // for.
            Root::Leaf { ptr, pop: 0 } => {
                let mut top = Root::hint_top(*ptr);
                // SAFETY: freeing the whole owned trie exactly once.
                unsafe { mutate::free_subtree::<OCC, true>(alloc, &mut top) };
            }
            Root::Leaf { ptr, pop } => {
                // SAFETY: freeing the root leaf exactly once.
                unsafe { alloc.free_bytes_dispatch::<OCC>(*ptr, leaf_size(*pop)) };
            }
            Root::Tree { top, .. } => {
                // SAFETY: freeing the whole owned trie exactly once.
                unsafe { mutate::free_subtree::<OCC, true>(alloc, top) };
            }
        }
        self.root = Root::Empty;
    }

    /// Defensive trie structure validator that does not panic.
    ///
    /// The owner must flush its insert-path cache first (pending
    /// population deltas would otherwise disagree with the tree).
    ///
    /// Returns `Ok(())` if the trie invariants are fully met, or `Err(reason)`
    /// indicating what structural corruption was detected.
    pub(crate) fn validate_defensive(&self) -> Result<(), String> {
        self.validate_with::<true>()
    }

    /// [`Self::validate_defensive`] for a sub-map that optimistic writers
    /// left stale: a string-map node whose dirty flag is set (`StrNode`).
    /// Those writers leave ancestor branch `pop0` and `tree_pop` stale
    /// until a census fold, so this skips both cross-checks against the
    /// counted population; every other check still applies (Refs #1612).
    #[cfg(all(test, feature = "std", not(feature = "ablation-str-serial-writers")))]
    pub(crate) fn validate_stale(&self) -> Result<(), String> {
        self.validate_with::<false>()
    }

    fn validate_with<const EXACT: bool>(&self) -> Result<(), String> {
        match &self.root {
            Root::Empty => Ok(()),
            // A hinted tree (#1682): the walk starts at the top edge the hint
            // stands for.
            Root::Leaf { ptr, pop: 0 } => {
                // SAFETY: a hinted root's `ptr` references a live BranchL3.
                let hdr = unsafe { &(*ptr.as_ptr().cast::<BranchL3>()).hdr };
                if hdr.num != 1 || hdr.level != 8 {
                    return Err(format!(
                        "hinted root over a top node with {} children at level {}",
                        hdr.num, hdr.level
                    ));
                }
                let top = &Root::hint_top(*ptr);
                if top.is_null() {
                    return Err("tree root with null top".into());
                }
                let mut stats = ExpanseStats::default();
                if !EXACT {
                    crate::validate::stats_walk::<true>(top, 8, &mut stats)?;
                    return Ok(());
                }
                let counted =
                    crate::validate::expanse_validate_and_stats::<true>(top, 8, &mut stats, 0)?;
                let pop = self.tree_pop;
                if counted != pop {
                    return Err(format!(
                        "total population {pop} disagrees with tree {counted}"
                    ));
                }
                Ok(())
            }
            Root::Leaf { ptr, pop } => {
                if *pop < 1 || *pop > ROOT_LEAF_CAP {
                    return Err(format!("root leaf pop {pop} out of range"));
                }
                let (keys, _) = Self::leaf_parts(*ptr, *pop);
                if !keys.windows(2).all(|w| w[0] < w[1]) {
                    return Err("root leaf keys unsorted".into());
                }
                Ok(())
            }
            Root::Tree { top } => {
                if top.is_null() {
                    return Err("tree root with null top".into());
                }
                let mut stats = ExpanseStats::default();
                if !EXACT {
                    crate::validate::stats_walk::<true>(top, 8, &mut stats)?;
                    return Ok(());
                }
                let counted =
                    crate::validate::expanse_validate_and_stats::<true>(top, 8, &mut stats, 0)?;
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

    /// Gathers structural statistics of the trie (owner flushes first).
    #[must_use]
    pub(crate) fn stats(&self) -> ExpanseStats {
        let mut stats = ExpanseStats::default();
        match &self.root {
            Root::Empty => {}
            // A hinted tree (#1682): the walk starts at the top edge the hint
            // stands for.
            Root::Leaf { ptr, pop: 0 } => {
                let top = &Root::hint_top(*ptr);
                // Statistics are best-effort on a corrupt tree; `validate`
                // reports the error. Branch `pop0` may be stale on a sub-map
                // optimistic writers touched, so it is not cross-checked
                // here (Refs #1603).
                let _ = crate::validate::stats_walk::<true>(top, 8, &mut stats); // discipline:allow(error-swallowing)
            }
            Root::Leaf { pop, .. } => {
                stats.depth_histogram[0] = 1;
                stats.leaf_pop_histogram[*pop] = 1;
                stats.node_counts.leaf_linear = 1;
                stats.leaf_depth_histogram[0] = 1;
                stats.node_bytes.leaf_linear =
                    crate::alloc::accounted_size(leaf_size(*pop), crate::types::RAW_ALIGN);
            }
            Root::Tree { top, .. } => {
                // Statistics are best-effort on a corrupt tree; `validate`
                // reports the error. Branch `pop0` may be stale on a sub-map
                // optimistic writers touched, so it is not cross-checked
                // here (Refs #1603).
                let _ = crate::validate::stats_walk::<true>(top, 8, &mut stats); // discipline:allow(error-swallowing)
            }
        }
        stats
    }

    /// Adds this sub-map's allocation shapes to `c` (feature `layout-census`).
    #[cfg(feature = "layout-census")]
    pub(crate) fn layout_census_into(
        &self,
        c: &mut crate::census::LayoutCensus,
        rule: Option<crate::census::MergeRule>,
    ) {
        match &self.root {
            Root::Empty => {}
            // A hinted tree (#1682): the walk starts at the top edge the hint
            // stands for.
            Root::Leaf { ptr, pop: 0 } => {
                let top = &Root::hint_top(*ptr);
                // SAFETY: the top edge of this map's live hinted tree; as the
                // tree arm below.
                unsafe { crate::census::tree::<true>(c, top, rule) }
            }
            Root::Leaf { pop, .. } => crate::census::root_leaf(c, *pop, leaf_size(*pop)),
            // SAFETY: the live top edge of a map-flavor tree; `&self` rules
            // out a concurrent writer on an unshared map.
            Root::Tree { top } => unsafe { crate::census::tree::<true>(c, top, rule) },
        }
    }
}

impl MapCore {
    fn leaf_entry(&self, at: usize) -> (u64, u64) {
        let Root::Leaf { ptr, pop } = &self.root else {
            unreachable!("leaf_entry outside root-leaf state")
        };
        let (keys, vals) = Self::leaf_parts(*ptr, *pop);
        // SAFETY: at < pop values live behind the keys.
        (keys[at], unsafe { *vals.add(at) })
    }

    /// [`Self::leaf_entry`] with the value slot in place of the value.
    fn leaf_entry_slot(&self, at: usize) -> (u64, NonNull<u64>) {
        let Root::Leaf { ptr, pop } = &self.root else {
            unreachable!("leaf_entry_slot outside root-leaf state")
        };
        let (keys, vals) = Self::leaf_parts(*ptr, *pop);
        // SAFETY: at < pop values live behind the keys, so the slot is in
        // bounds and non-null; `vals` derives from the stored leaf pointer.
        (keys[at], unsafe { NonNull::new_unchecked(vals.add(at)) })
    }

    /// The root edge as the raw pointer the slot walks start from, as
    /// [`Self::get_slot_ptr`] passes it to `get::locate_slot`.
    #[inline(always)]
    fn top_ptr(top: &Edge) -> *const Edge {
        &raw const *top
    }

    /// [`Self::next_at_or_after`] returning the entry's value slot — the
    /// pointer [`Self::get_slot_ptr`] returns for the found key, valid until
    /// the next structural mutation.
    #[inline(always)]
    #[must_use]
    pub(crate) fn next_at_or_after_slot(&self, key: Key) -> Option<(u64, NonNull<u64>)> {
        match &self.root {
            Root::Empty => None,
            // A hinted tree (#1682): the walk starts at the top edge the hint
            // stands for.
            Root::Leaf { ptr, pop: 0 } => {
                let top = &Root::hint_top(*ptr);
                // SAFETY: trie maintained/owned by this map's engine.
                unsafe { crate::nav::next_slot(Self::top_ptr(top), key, 8) }
                    .and_then(|(k, p)| Some((k, NonNull::new(p)?)))
            }
            Root::Leaf { ptr, pop } => {
                let (keys, _) = Self::leaf_parts(*ptr, *pop);
                let at = keys.partition_point(|&k| k < key);
                (at < *pop).then(|| self.leaf_entry_slot(at))
            }
            // SAFETY: trie maintained/owned by this map's engine.
            Root::Tree { top, .. } => {
                // SAFETY: trie maintained/owned by this map's engine.
                unsafe { crate::nav::next_slot(Self::top_ptr(top), key, 8) }
                    .and_then(|(k, p)| Some((k, NonNull::new(p)?)))
            }
        }
    }

    /// [`Self::prev_at_or_before`] returning the entry's value slot (as
    /// [`Self::next_at_or_after_slot`]).
    #[inline(always)]
    #[must_use]
    pub(crate) fn prev_at_or_before_slot(&self, key: Key) -> Option<(u64, NonNull<u64>)> {
        match &self.root {
            Root::Empty => None,
            // A hinted tree (#1682): the walk starts at the top edge the hint
            // stands for.
            Root::Leaf { ptr, pop: 0 } => {
                let top = &Root::hint_top(*ptr);
                // SAFETY: trie maintained/owned by this map's engine.
                unsafe { crate::nav::prev_slot(Self::top_ptr(top), key, 8) }
                    .and_then(|(k, p)| Some((k, NonNull::new(p)?)))
            }
            Root::Leaf { ptr, pop } => {
                let (keys, _) = Self::leaf_parts(*ptr, *pop);
                let at = keys.partition_point(|&k| k <= key).checked_sub(1)?;
                Some(self.leaf_entry_slot(at))
            }
            // SAFETY: trie maintained/owned by this map's engine.
            Root::Tree { top, .. } => {
                // SAFETY: trie maintained/owned by this map's engine.
                unsafe { crate::nav::prev_slot(Self::top_ptr(top), key, 8) }
                    .and_then(|(k, p)| Some((k, NonNull::new(p)?)))
            }
        }
    }

    /// [`Self::by_count`] returning the entry's value slot (as
    /// [`Self::next_at_or_after_slot`]; owner flushes first).
    #[inline(always)]
    #[must_use]
    pub(crate) fn by_count_slot(&self, n: u64) -> Option<(u64, NonNull<u64>)> {
        if n >= self.len() {
            return None;
        }
        match &self.root {
            Root::Empty => None,
            // A hinted tree (#1682): the walk starts at the top edge the hint
            // stands for.
            Root::Leaf { ptr, pop: 0 } => {
                let top = &Root::hint_top(*ptr);
                // SAFETY: trie maintained/owned by this map's engine; n is
                // below the population.
                let (k, p) =
                    unsafe { crate::nav::by_count_slot(Self::top_ptr(top), n, 8, self.tree_pop) };
                Some((k, NonNull::new(p)?))
            }
            Root::Leaf { .. } => Some(self.leaf_entry_slot(n as usize)),
            Root::Tree { top, .. } => {
                // SAFETY: trie maintained/owned by this map's engine; n is
                // below the population.
                let (k, p) =
                    unsafe { crate::nav::by_count_slot(Self::top_ptr(top), n, 8, self.tree_pop) };
                Some((k, NonNull::new(p)?))
            }
        }
    }

    /// Smallest entry in the map.
    #[inline(always)]
    #[must_use]
    pub(crate) fn first(&self) -> Option<(u64, u64)> {
        self.next_at_or_after(0)
    }

    /// Largest entry in the map.
    #[inline(always)]
    #[must_use]
    pub(crate) fn last(&self) -> Option<(u64, u64)> {
        self.prev_at_or_before(u64::MAX)
    }

    /// Smallest entry with key `>= key` (compat: `JudyLFirst`).
    #[inline(always)]
    #[must_use]
    pub(crate) fn next_at_or_after(&self, key: Key) -> Option<(u64, u64)> {
        match &self.root {
            Root::Empty => None,
            // A hinted tree (#1682): the walk starts at the top edge the hint
            // stands for.
            Root::Leaf { ptr, pop: 0 } => {
                let top = &Root::hint_top(*ptr);
                // SAFETY: the top edge of this map's live hinted tree; as the
                // tree arm below.
                unsafe { crate::nav::next::<true>(top, key, 8) }
            }
            Root::Leaf { ptr, pop } => {
                let (keys, _) = Self::leaf_parts(*ptr, *pop);
                let at = keys.partition_point(|&k| k < key);
                (at < *pop).then(|| self.leaf_entry(at))
            }
            // SAFETY: trie maintained/owned by this map's engine.
            Root::Tree { top, .. } => unsafe { crate::nav::next::<true>(top, key, 8) },
        }
    }

    /// Smallest entry with key `> key` (compat: `JudyLNext`).
    #[inline(always)]
    #[must_use]
    pub(crate) fn next_after(&self, key: Key) -> Option<(u64, u64)> {
        self.next_at_or_after(key.checked_add(1)?)
    }

    /// Largest entry with key `<= key` (compat: `JudyLLast`).
    #[inline(always)]
    #[must_use]
    pub(crate) fn prev_at_or_before(&self, key: Key) -> Option<(u64, u64)> {
        match &self.root {
            Root::Empty => None,
            // A hinted tree (#1682): the walk starts at the top edge the hint
            // stands for.
            Root::Leaf { ptr, pop: 0 } => {
                let top = &Root::hint_top(*ptr);
                // SAFETY: the top edge of this map's live hinted tree; as the
                // tree arm below.
                unsafe { crate::nav::prev::<true>(top, key, 8) }
            }
            Root::Leaf { ptr, pop } => {
                let (keys, _) = Self::leaf_parts(*ptr, *pop);
                let at = keys.partition_point(|&k| k <= key).checked_sub(1)?;
                Some(self.leaf_entry(at))
            }
            // SAFETY: trie maintained/owned by this map's engine.
            Root::Tree { top, .. } => unsafe { crate::nav::prev::<true>(top, key, 8) },
        }
    }

    /// Largest entry with key `< key` (compat: `JudyLPrev`).
    #[inline(always)]
    #[must_use]
    pub(crate) fn prev_before(&self, key: Key) -> Option<(u64, u64)> {
        self.prev_at_or_before(key.checked_sub(1)?)
    }

    /// Number of keys strictly below `key` (rank; owner flushes first).
    #[inline(always)]
    #[must_use]
    pub(crate) fn count_below(&self, key: Key) -> u64 {
        match &self.root {
            Root::Empty => 0,
            // A hinted tree (#1682): the walk starts at the top edge the hint
            // stands for.
            Root::Leaf { ptr, pop: 0 } => {
                let top = &Root::hint_top(*ptr);
                // SAFETY: the top edge of this map's live hinted tree; as the
                // tree arm below.
                unsafe { crate::nav::count_below::<true>(top, key, 8, self.tree_pop) }
            }
            Root::Leaf { ptr, pop } => {
                let (keys, _) = Self::leaf_parts(*ptr, *pop);
                keys.partition_point(|&k| k < key) as u64
            }
            // SAFETY: trie maintained/owned by this map's engine.
            Root::Tree { top, .. } => unsafe {
                crate::nav::count_below::<true>(top, key, 8, self.tree_pop)
            },
        }
    }

    /// Number of keys in the inclusive range (compat: `JudyLCount`;
    /// owner flushes first).
    #[inline(always)]
    #[must_use]
    pub(crate) fn count_range(&self, range: core::ops::RangeInclusive<u64>) -> u64 {
        let (a, b) = (*range.start(), *range.end());
        if a > b {
            return 0;
        }
        match &self.root {
            Root::Empty => 0,
            // A hinted tree (#1682): the walk starts at the top edge the hint
            // stands for.
            Root::Leaf { ptr, pop: 0 } => {
                let top = &Root::hint_top(*ptr);
                // SAFETY: the top edge of this map's live hinted tree; as the
                // tree arm below.
                unsafe { crate::nav::count_range::<true>(top, a, b, 8, self.tree_pop) }
            }
            Root::Leaf { ptr, pop } => {
                let (keys, _) = Self::leaf_parts(*ptr, *pop);
                (keys.partition_point(|&k| k <= b) - keys.partition_point(|&k| k < a)) as u64
            }
            // SAFETY: trie maintained/owned by this map's engine.
            Root::Tree { top, .. } => unsafe {
                crate::nav::count_range::<true>(top, a, b, 8, self.tree_pop)
            },
        }
    }

    /// Smallest absent key `>= from` within `steps` (see
    /// [`RawIter::first_gap`](crate::iter::RawIter::first_gap)).
    pub(crate) fn first_absent_within(&self, from: Key, steps: usize) -> Result<Option<Key>, Key> {
        self.range_fwd_raw(from).first_gap(from, steps)
    }

    /// Largest absent key `<= upto` within `steps` (see
    /// [`RawIter::last_gap`](crate::iter::RawIter::last_gap)).
    pub(crate) fn last_absent_within(&self, upto: Key, steps: usize) -> Result<Option<Key>, Key> {
        self.range_rev_raw(upto).last_gap(upto, steps)
    }

    /// The entry with `n` keys below it — 0-based select (compat:
    /// `JudyLByCount`, which is 1-based; owner flushes first).
    #[inline(always)]
    #[must_use]
    pub(crate) fn by_count(&self, n: u64) -> Option<(u64, u64)> {
        if n >= self.len() {
            return None;
        }
        match &self.root {
            Root::Empty => None,
            // A hinted tree (#1682): the walk starts at the top edge the hint
            // stands for.
            Root::Leaf { ptr, pop: 0 } => {
                let top = &Root::hint_top(*ptr);
                // SAFETY: trie maintained/owned by this map's engine; n is
                // below the population, which `tree_pop` holds.
                Some(unsafe { crate::nav::by_count::<true>(top, n, 8, self.tree_pop) })
            }
            Root::Leaf { .. } => Some(self.leaf_entry(n as usize)),
            Root::Tree { top, .. } => {
                // SAFETY: trie maintained/owned by this map's engine; n is
                // below the population, which `tree_pop` holds.
                Some(unsafe { crate::nav::by_count::<true>(top, n, 8, self.tree_pop) })
            }
        }
    }

    /// Builds a forward (ascending) raw cursor over all entries.
    fn iter_fwd_raw(&self) -> crate::iter::RawIter<true> {
        match &self.root {
            Root::Empty => crate::iter::RawIter::new(),
            // A hinted tree (#1682): the walk starts at the top edge the hint
            // stands for.
            Root::Leaf { ptr, pop: 0 } => {
                let top = &Root::hint_top(*ptr);
                // SAFETY: the top edge of this map's live hinted tree; as the
                // tree arm below.
                unsafe { crate::iter::RawIter::from_tree(top) }
            }
            Root::Leaf { ptr, pop } => {
                let keys_ptr = ptr.as_ptr().cast::<u64>();
                // SAFETY: root leaf holds pop values starting at leaf_values_offset(pop).
                let vals_ptr = unsafe { keys_ptr.add(leaf_values_offset(*pop) / 8) };
                crate::iter::RawIter::from_root_leaf(keys_ptr, vals_ptr, *pop)
            }
            // SAFETY: tree maintained by map engine per invariants.
            Root::Tree { top, .. } => unsafe { crate::iter::RawIter::from_tree(top) },
        }
    }

    /// Builds a forward (ascending) raw cursor over entries with key `>= start`.
    fn range_fwd_raw(&self, start: Key) -> crate::iter::RawIter<true> {
        match &self.root {
            Root::Empty => crate::iter::RawIter::new(),
            // A hinted tree (#1682): the walk starts at the top edge the hint
            // stands for.
            Root::Leaf { ptr, pop: 0 } => {
                let top = &Root::hint_top(*ptr);
                // SAFETY: the top edge of this map's live hinted tree; as the
                // tree arm below.
                unsafe { crate::iter::RawIter::from_tree_range(top, start) }
            }
            Root::Leaf { ptr, pop } => {
                let (keys, values) = Self::leaf_parts(*ptr, *pop);
                // SAFETY: root leaf contains valid keys and values arrays of length pop.
                unsafe {
                    crate::iter::RawIter::from_root_leaf_range(keys.as_ptr(), values, *pop, start)
                }
            }
            // SAFETY: tree maintained by map engine per invariants.
            Root::Tree { top, .. } => unsafe { crate::iter::RawIter::from_tree_range(top, start) },
        }
    }

    /// The trie root edge for cursor seeks, or `Edge::NULL` when the root is a
    /// flat leaf / empty (cursor seeks then stay leaf-local).
    #[inline]
    fn cursor_top(&self) -> Edge {
        match &self.root {
            Root::Tree { top, .. } => *top,
            // A hinted tree (#1682).
            Root::Leaf { ptr, pop: 0 } => Root::hint_top(*ptr),
            _ => Edge::NULL,
        }
    }

    /// Creates a stateful forward [`MapCursor`](crate::cursor::MapCursor) for
    /// monotone skip-scans, positioned before the first entry.
    ///
    /// Unlike the stateless [`next_at_or_after`](Self::next_at_or_after), which
    /// re-descends from the root on every call, the cursor keeps its descent
    /// path and re-descends only from the deepest ancestor whose expanse still
    /// covers the next target (issue #340; docs/ALGORITHMS.md §3.5).
    #[inline(always)]
    #[must_use]
    pub(crate) fn cursor(&self) -> crate::cursor::MapCursor<'_> {
        crate::cursor::MapCursor::new(self.iter_fwd_raw(), self.cursor_top())
    }

    /// Creates a [`MapCursor`](crate::cursor::MapCursor) positioned at the
    /// smallest key `>= start`.
    #[inline(always)]
    #[must_use]
    pub(crate) fn cursor_from(&self, start: Key) -> crate::cursor::MapCursor<'_> {
        crate::cursor::MapCursor::new(self.range_fwd_raw(start), self.cursor_top())
    }

    /// Creates a forward [`MapRangeCursor`](crate::cursor::MapRangeCursor) scanning
    /// entries matching `range`.
    #[inline]
    #[must_use]
    pub(crate) fn range_cursor<R: core::ops::RangeBounds<Key>>(
        &self,
        range: R,
    ) -> crate::cursor::MapRangeCursor<'_> {
        let end = match range.end_bound() {
            core::ops::Bound::Included(&e) => e,
            core::ops::Bound::Excluded(&e) => match e.checked_sub(1) {
                Some(prev) => prev,
                None => return crate::cursor::MapRangeCursor::empty(0),
            },
            core::ops::Bound::Unbounded => Key::MAX,
        };
        let start = match range.start_bound() {
            core::ops::Bound::Included(&s) => s,
            core::ops::Bound::Excluded(&s) => match s.checked_add(1) {
                Some(next) => next,
                None => return crate::cursor::MapRangeCursor::empty(end),
            },
            core::ops::Bound::Unbounded => 0,
        };
        if start > end {
            crate::cursor::MapRangeCursor::empty(end)
        } else {
            let cur = self.cursor_from(start);
            crate::cursor::MapRangeCursor::new(cur, end)
        }
    }

    /// Re-seeds `cursor` in place at the smallest key `>= start` — the state
    /// [`cursor_from`](Self::cursor_from) builds, without constructing and
    /// moving a cursor (#1096). It works on the engine cursor rather than
    /// `MapCursor`, whose `PhantomData<&ExpanseMap>` would make a long-lived
    /// owner such as `StrCursor` `!RefUnwindSafe`, a change to its public API.
    #[inline(always)]
    pub(crate) fn reset_raw_cursor(&self, cursor: &mut crate::cursor::RawCursor<true>, start: Key) {
        let top = self.cursor_top();
        match &self.root {
            Root::Empty => cursor.reset(top, |raw| raw.reset_empty()),
            // A hinted tree (#1682): the walk starts at the top edge the hint
            // stands for.
            Root::Leaf { ptr, pop: 0 } => {
                let edge = &Root::hint_top(*ptr);
                // SAFETY: tree maintained by map engine per invariants, as
                // for `range_fwd_raw`.
                cursor.reset(top, |raw| unsafe {
                    raw.reset_tree_range(edge, start);
                })
            }
            Root::Leaf { ptr, pop } => {
                let (keys, values) = Self::leaf_parts(*ptr, *pop);
                // SAFETY: root leaf contains valid keys and values arrays of
                // length pop, as for `range_fwd_raw`.
                cursor.reset(top, |raw| unsafe {
                    raw.reset_root_leaf_range(keys.as_ptr(), values, *pop, start);
                });
            }
            // SAFETY: tree maintained by map engine per invariants, as for
            // `range_fwd_raw`.
            Root::Tree { top: edge, .. } => {
                // SAFETY: tree maintained by map engine per invariants, as
                // for `range_fwd_raw`.
                cursor.reset(top, |raw| unsafe {
                    raw.reset_tree_range(edge, start);
                })
            }
        }
    }

    /// Ascending iterator over `(key, value)` entries.
    #[inline(always)]
    #[must_use]
    pub(crate) fn iter(&self) -> MapIter<'_> {
        MapIter {
            _map: core::marker::PhantomData,
            raw: self.iter_fwd_raw(),
        }
    }

    /// Returns an iterator over entries in the inclusive range `[start, end]`.
    #[inline(always)]
    #[must_use]
    pub(crate) fn range(&self, range: core::ops::RangeInclusive<Key>) -> MapRange<'_> {
        let (start, end) = (*range.start(), *range.end());
        let raw = if start > end {
            crate::iter::RawIter::new()
        } else {
            self.range_fwd_raw(start)
        };
        MapRange {
            _map: core::marker::PhantomData,
            raw,
            end,
        }
    }

    /// Builds a reverse (descending) raw cursor over all entries.
    fn iter_rev_raw(&self) -> crate::iter::RawIter<true> {
        match &self.root {
            Root::Empty => crate::iter::RawIter::new(),
            // A hinted tree (#1682): the walk starts at the top edge the hint
            // stands for.
            Root::Leaf { ptr, pop: 0 } => {
                let top = &Root::hint_top(*ptr);
                // SAFETY: the top edge of this map's live hinted tree; as the
                // tree arm below.
                unsafe { crate::iter::RawIter::from_tree_rev(top) }
            }
            Root::Leaf { ptr, pop } => {
                let keys_ptr = ptr.as_ptr().cast::<u64>();
                // SAFETY: root leaf holds pop values starting at leaf_values_offset(pop).
                let vals_ptr = unsafe { keys_ptr.add(leaf_values_offset(*pop) / 8) };
                crate::iter::RawIter::from_root_leaf_rev(keys_ptr, vals_ptr, *pop)
            }
            // SAFETY: tree maintained by map engine per invariants.
            Root::Tree { top, .. } => unsafe { crate::iter::RawIter::from_tree_rev(top) },
        }
    }

    /// Builds a reverse (descending) raw cursor over entries with key `<= end`.
    fn range_rev_raw(&self, end: Key) -> crate::iter::RawIter<true> {
        match &self.root {
            Root::Empty => crate::iter::RawIter::new(),
            // A hinted tree (#1682): the walk starts at the top edge the hint
            // stands for.
            Root::Leaf { ptr, pop: 0 } => {
                let top = &Root::hint_top(*ptr);
                // SAFETY: the top edge of this map's live hinted tree; as the
                // tree arm below.
                unsafe { crate::iter::RawIter::from_tree_range_rev(top, end) }
            }
            Root::Leaf { ptr, pop } => {
                let (keys, values) = Self::leaf_parts(*ptr, *pop);
                // SAFETY: root leaf contains valid keys and values arrays of length pop.
                unsafe {
                    crate::iter::RawIter::from_root_leaf_range_rev(keys.as_ptr(), values, *pop, end)
                }
            }
            // SAFETY: tree maintained by map engine per invariants.
            Root::Tree { top, .. } => unsafe {
                crate::iter::RawIter::from_tree_range_rev(top, end)
            },
        }
    }

    /// Descending (double-ended) iterator over `(key, value)` entries.
    #[inline(always)]
    #[must_use]
    pub(crate) fn iter_rev(&self) -> MapIterRev<'_> {
        MapIterRev {
            map: self,
            raw: self.iter_rev_raw(),
            front: None,
            lo: 0,
            hi: Key::MAX,
            done: self.is_empty(),
        }
    }

    /// Returns a descending (double-ended) iterator over entries in the
    /// inclusive range `[start, end]`.
    #[inline(always)]
    #[must_use]
    pub(crate) fn range_rev(&self, range: core::ops::RangeInclusive<Key>) -> MapRangeRev<'_> {
        let (start, end) = (*range.start(), *range.end());
        let (raw, done) = if start > end {
            (crate::iter::RawIter::new(), true)
        } else {
            (self.range_rev_raw(end), false)
        };
        MapRangeRev {
            map: self,
            raw,
            front: None,
            lo: start,
            hi: end,
            done,
        }
    }
}

/// Ascending entry iterator over an [`ExpanseMap`].
///
/// Forward-only by design: the deterministic-Callgrind zero-regression gate
/// (`AGENTS.md` §5) forbids adding any per-element work to this hot path, so
/// reverse iteration lives on the dedicated [`MapIterRev`] / [`MapRangeRev`]
/// types (`iter_rev` / `range_rev`), which are themselves double-ended.
pub struct MapIter<'a> {
    _map: core::marker::PhantomData<&'a MapCore>,
    raw: crate::iter::RawIter<true>,
}

impl Iterator for MapIter<'_> {
    type Item = (u64, u64);

    #[inline(always)]
    fn next(&mut self) -> Option<(u64, u64)> {
        self.raw.next()
    }
}

/// Ascending entry iterator over a key range in an [`ExpanseMap`].
pub struct MapRange<'a> {
    _map: core::marker::PhantomData<&'a MapCore>,
    raw: crate::iter::RawIter<true>,
    end: Key,
}

impl Iterator for MapRange<'_> {
    type Item = (Key, u64);

    #[inline(always)]
    fn next(&mut self) -> Option<(Key, u64)> {
        let (k, v) = self.raw.next()?;
        if k > self.end {
            return None;
        }
        Some((k, v))
    }
}

/// Double-ended entry iterator over an [`ExpanseMap`], descending by default.
///
/// `next` streams descending from the largest key; `next_back` streams
/// ascending from the smallest. The two ends share an inclusive `[lo, hi]`
/// window so interleaved calls never cross: `next` lowers `hi`, `next_back`
/// raises `lo`, and each stops once the window closes. The ascending cursor is
/// built lazily, so a pure-descending walk never pays for it.
pub struct MapIterRev<'a> {
    map: &'a MapCore,
    raw: crate::iter::RawIter<true>,
    front: Option<crate::iter::RawIter<true>>,
    lo: Key,
    hi: Key,
    done: bool,
}

impl Iterator for MapIterRev<'_> {
    type Item = (Key, u64);

    #[inline]
    fn next(&mut self) -> Option<(Key, u64)> {
        if self.done {
            return None;
        }
        let (k, v) = self.raw.next_back()?;
        if k < self.lo {
            self.done = true;
            return None;
        }
        if k == self.lo {
            self.done = true;
        } else {
            self.hi = k - 1;
        }
        Some((k, v))
    }
}

impl DoubleEndedIterator for MapIterRev<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<(Key, u64)> {
        if self.done {
            return None;
        }
        if self.front.is_none() {
            self.front = Some(self.map.iter_fwd_raw());
        }
        let (k, v) = self.front.as_mut().unwrap().next()?;
        if k > self.hi {
            self.done = true;
            return None;
        }
        if k == self.hi {
            self.done = true;
        } else {
            self.lo = k + 1;
        }
        Some((k, v))
    }
}

/// Double-ended entry iterator over a key range in an [`ExpanseMap`],
/// descending by default. See [`MapIterRev`] for the shared-window discipline.
pub struct MapRangeRev<'a> {
    map: &'a MapCore,
    raw: crate::iter::RawIter<true>,
    front: Option<crate::iter::RawIter<true>>,
    lo: Key,
    hi: Key,
    done: bool,
}

impl Iterator for MapRangeRev<'_> {
    type Item = (Key, u64);

    #[inline]
    fn next(&mut self) -> Option<(Key, u64)> {
        if self.done {
            return None;
        }
        let (k, v) = self.raw.next_back()?;
        if k < self.lo {
            self.done = true;
            return None;
        }
        if k == self.lo {
            self.done = true;
        } else {
            self.hi = k - 1;
        }
        Some((k, v))
    }
}

impl DoubleEndedIterator for MapRangeRev<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<(Key, u64)> {
        if self.done {
            return None;
        }
        if self.front.is_none() {
            // At first `next_back`, `lo` still equals the original range start.
            self.front = Some(self.map.range_fwd_raw(self.lo));
        }
        let (k, v) = self.front.as_mut().unwrap().next()?;
        if k > self.hi {
            self.done = true;
            return None;
        }
        if k == self.hi {
            self.done = true;
        } else {
            self.lo = k + 1;
        }
        Some((k, v))
    }
}

impl<'a> IntoIterator for &'a ExpanseMap {
    type Item = (u64, u64);
    type IntoIter = MapIter<'a>;

    fn into_iter(self) -> MapIter<'a> {
        self.iter()
    }
}
/// Mutation of the OCC parity holder. Forwarded rather than reached through
/// `DerefMut`, which would let safe code move the tree away from the version
/// word its allocator points at (see [`crate::occ::DeferredTestTree`]).
#[cfg(all(feature = "std", target_pointer_width = "64"))]
#[doc(hidden)]
impl crate::occ::DeferredTestTree<ExpanseMap> {
    /// [`ExpanseMap::insert`] on the held tree.
    #[inline(always)]
    pub fn insert(&mut self, key: Key, val: u64) -> Option<u64> {
        self.tree.insert(key, val)
    }

    /// [`ExpanseMap::remove`] on the held tree.
    #[inline(always)]
    pub fn remove(&mut self, key: Key) -> Option<u64> {
        self.tree.remove(key)
    }

    /// [`ExpanseMap::ins_slot`] on the held tree.
    #[inline(always)]
    pub fn ins_slot(&mut self, key: Key) -> core::ptr::NonNull<u64> {
        self.tree.ins_slot(key)
    }
}

/// A deep copy: a new map holding the same entries and sharing no node with
/// this one, so later writes to either are invisible to the other. This is
/// the supported way to keep a point-in-time snapshot of a map.
///
/// Built by ordered iteration into a fresh map, so it costs O(n) time and one
/// full tree of memory, and it runs on the sequential-run insert bypass. The
/// copy's node census depends only on the key set (`mem_used` is
/// order-invariant, `tests/test_mem_used_order_invariant.rs`), so it equals
/// that of a map built by inserting the same keys; the copy takes nothing from
/// the original's freelists.
///
/// Copying a root edge out of a map's internals is *not* a snapshot: the
/// engine mutates nodes in place on every insert and remove, including the
/// population counts in every ancestor edge (`docs/ARCHITECTURE.md`,
/// "Snapshots"). Structurally shared snapshots are tracked in
/// [#1103](https://github.com/orieg/expanse/issues/1103).
impl Clone for ExpanseMap {
    fn clone(&self) -> Self {
        self.iter().collect()
    }
}

impl FromIterator<(Key, u64)> for ExpanseMap {
    fn from_iter<I: IntoIterator<Item = (Key, u64)>>(iter: I) -> Self {
        let mut map = Self::new();
        map.extend(iter);
        map
    }
}

impl Extend<(Key, u64)> for ExpanseMap {
    fn extend<I: IntoIterator<Item = (Key, u64)>>(&mut self, iter: I) {
        for (k, v) in iter {
            self.insert(k, v);
        }
    }
}

impl MapCore {
    /// Rebuilds the flat root leaf (parallel key/value arrays) from a
    /// small tree — the shrink twin of the promotion.
    #[inline(always)]
    fn condense_to_root_leaf<const OCC: bool>(
        &mut self,
        alloc: &NodeAlloc,
        path: &mut crate::mutate_map::InsertPathMap,
    ) {
        // By value: the root is replaced below, and a hinted tree (#1682)
        // holds no top edge to borrow.
        let mut top = match self.root {
            Root::Tree { top } => top,
            Root::Leaf { ptr, pop: 0 } => Root::hint_top(ptr),
            _ => unreachable!("condense outside tree state"),
        };
        let top = &mut top;
        let n = self.tree_pop as usize;
        debug_assert!((1..ROOT_LEAF_CAP).contains(&n));
        let new = alloc.alloc_bytes_dispatch::<OCC>(leaf_size(n));
        let mut written = 0usize;
        let mut from = Some(0u64);
        // SAFETY: engine-maintained trie per this type's invariants.
        while let Some((k, v)) = from.and_then(|f| unsafe { crate::nav::next::<true>(top, f, 8) }) {
            debug_assert!(written < n);
            // SAFETY: in-bounds writes: keys then values.
            unsafe {
                new.as_ptr().cast::<u64>().add(written).write(k);
                new.as_ptr()
                    .add(leaf_values_offset(n))
                    .cast::<u64>()
                    .add(written)
                    .write(v);
            }
            written += 1;
            from = k.checked_add(1);
        }
        debug_assert_eq!(written, n);
        path.clear();
        // SAFETY: whole trie owned by this map; freed exactly once.
        unsafe { mutate::free_subtree::<OCC, true>(alloc, top) };
        self.root = Root::Leaf { ptr: new, pop: n };
    }
}

/// Pathless twins for owners without a persistent insert-path cache
/// (`ExpanseStrMap`'s sub-tries, issue #363 Step A). Each hands the
/// engine a fresh empty path: the sequential-bypass check can never hit
/// (`prefix == u64::MAX` matches no `key >> 8`), so after inlining the
/// bypass bookkeeping is dead and folds away.
impl MapCore {
    #[inline(always)]
    pub(crate) fn insert_pathless_dispatch<const OCC: bool, const NESTED: bool>(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
        val: u64,
    ) -> Option<u64> {
        self.insert_dispatch::<OCC, NESTED>(
            alloc,
            key,
            val,
            &mut crate::mutate_map::InsertPathMap::empty(),
        )
    }

    #[inline(always)]
    pub(crate) fn remove_pathless_dispatch<const OCC: bool, const NESTED: bool>(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
    ) -> Option<u64> {
        self.remove_dispatch::<OCC, NESTED>(
            alloc,
            key,
            &mut crate::mutate_map::InsertPathMap::empty(),
        )
    }

    #[inline(always)]
    pub(crate) fn ins_slot_pathless_dispatch<const OCC: bool, const NESTED: bool>(
        &mut self,
        alloc: &NodeAlloc,
        key: Key,
    ) -> core::ptr::NonNull<u64> {
        self.ins_slot_dispatch::<OCC, NESTED>(
            alloc,
            key,
            &mut crate::mutate_map::InsertPathMap::empty(),
        )
    }

    #[inline(always)]
    pub(crate) fn clear_pathless_dispatch<const OCC: bool>(&mut self, alloc: &NodeAlloc) {
        self.clear::<OCC>(alloc, &mut crate::mutate_map::InsertPathMap::empty());
    }

    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn clear_pathless(&mut self, alloc: &NodeAlloc) {
        by_mode!(alloc, 1 self.clear_pathless_dispatch(alloc));
    }
}

/// The public surface: forwards to `MapCore` with this map's own
/// allocator and insert-path cache. The core's hot entry points are
/// `#[inline(always)]`, so each forwarder compiles to exactly the
/// pre-split method body (issue #363 Step A's zero-regression
/// requirement on the single-threaded `JudyL*` paths).
impl ExpanseMap {
    /// Creates an empty map.
    #[must_use]
    pub fn new() -> Self {
        Self {
            core: MapCore::new(),
            alloc: NodeAlloc::new(),
            path: core::cell::UnsafeCell::new(crate::mutate_map::InsertPathMap::empty()),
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

    /// Number of keys in the map.
    #[must_use]
    pub fn len(&self) -> u64 {
        self.core.len()
    }

    /// True when no keys are present.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.core.is_empty()
    }

    /// The allocator, reached from a raw pointer to the map without forming
    /// a reference to the whole map (#1086). A wrapper's optimistic writers
    /// take it while other optimistic writers run; a `&` to the whole map
    /// would also cover the root state, which the covered writer owns.
    ///
    /// # Safety
    ///
    /// `this` points to a live map for `'a`, and no `&mut` to it exists
    /// meanwhile (the wrapper's optimistic writers are quiesced before any
    /// covered writer takes one).
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    #[inline(always)]
    pub(crate) unsafe fn alloc_of<'a>(this: *const Self) -> &'a NodeAlloc {
        // SAFETY: caller contract; the place is projected through the raw
        // pointer, so no reference to the whole map is formed.
        unsafe { &*core::ptr::addr_of!((*this).alloc) }
    }

    #[inline(always)]
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    pub(crate) fn alloc(&self) -> &NodeAlloc {
        &self.alloc
    }

    /// Heap bytes currently used by the map's nodes and leaves.
    #[must_use]
    pub fn mem_used(&self) -> usize {
        self.alloc.bytes_in_use()
    }

    /// Number of live allocations in this map's allocator (diagnostics / testing).
    #[doc(hidden)]
    #[must_use]
    #[inline(always)]
    pub fn live_allocs(&self) -> usize {
        self.alloc.live_allocs()
    }

    /// Heap bytes the map holds from the system allocator: [`Self::mem_used`]
    /// plus the freed blocks its allocator keeps on per-tree freelists for
    /// reuse and the unused part of the slab pages small nodes are carved
    /// from. Those blocks go back to the system only when the map is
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

    /// Returns memory the map holds but does not use to the system
    /// allocator: freed blocks of the larger size classes, and slab pages
    /// with no live node on them. Returns the bytes released; afterwards
    /// [`Self::mem_held`] is lower by exactly that much and
    /// [`Self::mem_used`] is unchanged. Nothing moves, so no key, value or
    /// value pointer is affected.
    ///
    /// The map keeps freed blocks for reuse, so this pays off after a
    /// build or a burst of removals that leaves many blocks idle; it costs a
    /// walk of the allocator's pages and freelists. A no-op on a map
    /// shared through a concurrent wrapper, whose freed blocks go to its
    /// epoch collector: [`crate::sync::SyncExpanseMap::shrink_to_fit`] returns those.
    pub fn shrink_to_fit(&mut self) -> usize {
        self.alloc.release_free()
    }

    /// Rebuilds the map's entries into freshly allocated nodes and frees the
    /// old tree, returning to the system allocator every page and block the
    /// old tree held. Use it after deleting most of a map's keys: removals
    /// leave the surviving nodes spread over slab pages that
    /// [`Self::shrink_to_fit`] cannot return, because each still holds a
    /// live node. After `compact` the map's [`Self::mem_used`] equals that of
    /// a map built by inserting the same entries.
    ///
    /// **Every node moves.** Unlike [`Self::shrink_to_fit`], which moves
    /// nothing, this invalidates every value pointer
    /// ([`Self::get_slot_ptr`], [`Self::get_value_slot`], [`Self::ins_slot`])
    /// and every other pointer derived from the map's nodes.
    ///
    /// **Cost.** O(n) in the population: one ordered walk of the old tree,
    /// one bottom-up build of the new one, and the old tree's drop. While it
    /// runs, the old tree, the new tree and a buffer of the entries (16 bytes
    /// per entry) are all allocated, so the transient peak is about the old
    /// [`Self::mem_held`] plus the new one plus the buffer.
    ///
    /// A no-op on a map shared through a concurrent wrapper, whose readers
    /// may hold the old nodes.
    pub fn compact(&mut self) {
        if self.alloc.occ_enabled() {
            return;
        }
        let mut entries = Vec::with_capacity(self.len() as usize);
        entries.extend(self.iter());
        let compacted = Self::from_sorted_entries(&entries);
        drop(entries);
        // Nothing the build allocated was freed: the peak of the new tree's
        // held bytes is its final `mem_held`.
        debug_assert_eq!(
            compacted.alloc.live_allocs(),
            compacted.alloc.total_allocs()
        );
        // The old tree is dropped only once the new one is complete.
        drop(core::mem::replace(self, compacted));
    }

    /// Bulk-builds a map from an iterator of `(key, value)` entries, emitting
    /// the trie bottom-up in one pass rather than inserting entry by entry.
    ///
    /// **Input order.** Any order is accepted: input that is not strictly
    /// ascending by key is sorted (stably) before the build, so the result is
    /// always correct. Only strictly ascending input skips that sort — for
    /// example a stream read back from another map's [`Self::iter`], a sorted
    /// file, or the output of a merge.
    ///
    /// **Duplicate keys: the last value wins**, exactly as with
    /// [`Extend`]/[`FromIterator`], which insert in iteration order and let a
    /// later insert replace an earlier value. An input holding a repeated key
    /// is not strictly ascending, so it takes the sorting path.
    ///
    /// The result holds the same entries as `iter.into_iter().collect()` and
    /// its [`Self::mem_used`] equals that map's, as after [`Self::compact`];
    /// every later `insert`/`remove`/query composes with it unchanged.
    ///
    /// **Memory.** The input is first collected into a buffer of the entries
    /// (16 bytes per entry), which is held while the new tree is built, so the
    /// transient peak is about the buffer plus the new tree's
    /// [`Self::mem_held`].
    ///
    /// **Cost.** The saving over `collect()` comes from input that is already
    /// strictly ascending, which skips the sort and builds every node once.
    /// Unsorted input pays for the sort first, and on the `map_from_sorted_iter`
    /// / `map_collect` Callgrind arms that costs about what the inserts it
    /// replaces cost, so for unsorted input the two are interchangeable and
    /// `collect()` avoids the buffer.
    #[must_use]
    pub fn from_sorted_iter<I: IntoIterator<Item = (Key, u64)>>(iter: I) -> Self {
        let mut entries: Vec<(u64, u64)> = iter.into_iter().collect();
        if !entries.windows(2).all(|w| w[0].0 < w[1].0) {
            // A stable sort keeps equal keys in input order, so the last
            // entry of each run of equal keys is the one the input gave last.
            entries.sort_by_key(|e| e.0);
            // `dedup_by` removes `later` and keeps `kept`; carrying the later
            // value into the kept slot leaves the last value of each run.
            entries.dedup_by(|later, kept| {
                if later.0 == kept.0 {
                    kept.1 = later.1;
                    true
                } else {
                    false
                }
            });
        }
        // The new map is unshared (no collector), so the flat bottom-up build
        // is the only walk it needs: like `compact`, construction has no
        // `by_mode!` OCC twin because no reader can observe the tree yet.
        Self::from_sorted_entries(&entries)
    }

    /// Builds a map from entries sorted by key with distinct keys into a provided
    /// empty map, preserving any pre-configured allocator state (e.g. deferred
    /// collector binding and root cover).
    fn from_sorted_entries_dispatch<const OCC: bool>(
        mut out: Self,
        entries: &[(u64, u64)],
    ) -> Self {
        debug_assert!(entries.windows(2).all(|w| w[0].0 < w[1].0));
        let n = entries.len();
        if n == 0 {
            return out;
        }
        if n <= ROOT_LEAF_CAP {
            let ptr = out.alloc.alloc_bytes_dispatch::<OCC>(leaf_size(n));
            // SAFETY: a fresh root leaf of `leaf_size(n)` bytes holds `n` keys
            // from offset 0 and `n` values from `leaf_values_offset(n)`.
            unsafe {
                let keys = ptr.as_ptr().cast::<u64>();
                let vals = ptr.as_ptr().add(leaf_values_offset(n)).cast::<u64>();
                for (i, &(k, v)) in entries.iter().enumerate() {
                    keys.add(i).write(k);
                    vals.add(i).write(v);
                }
            }
            out.core.root = Root::Leaf { ptr, pop: n };
            return out;
        }
        // SAFETY: `entries` is sorted with distinct keys; `out.alloc` owns
        // the built trie.
        let top = unsafe { crate::algebra_build::build_map_subtree::<OCC>(&out.alloc, entries, 8) };
        out.core.root = Root::tree_of(&out.alloc, top);
        out.core.tree_pop = n as u64;
        out
    }

    /// Builds a map from entries sorted by key with distinct keys into a provided
    /// empty map, preserving any pre-configured allocator state (e.g. deferred
    /// collector binding and root cover).
    #[cfg(feature = "std")]
    pub(crate) fn from_sorted_entries_into(out: Self, entries: &[(u64, u64)]) -> Self {
        if out.alloc.occ_enabled() {
            Self::from_sorted_entries_dispatch::<true>(out, entries)
        } else {
            Self::from_sorted_entries_dispatch::<false>(out, entries)
        }
    }

    /// Builds a map from entries sorted by key with distinct keys, choosing
    /// the root-leaf or trie form by population as the insert path would, and
    /// emitting the trie bottom-up (`algebra_build::build_map_subtree`).
    /// Pure `<false>` instantiation with no runtime OCC branch.
    fn from_sorted_entries(entries: &[(u64, u64)]) -> Self {
        Self::from_sorted_entries_dispatch::<false>(Self::new(), entries)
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

    /// Returns the deterministic dependent-node-visits count for probing `key`
    /// in this map, mirroring the descent of [`Self::get`].
    ///
    /// Diagnostic instrument (issue #1249); outside the hot path. Not a stable API.
    #[doc(hidden)]
    #[must_use]
    pub fn probe_visits(&self, key: Key) -> crate::validate::ProbeVisits {
        self.flush_path();
        self.core.probe_visits(key)
    }

    /// Structural census oracle for dependent node visits across all present keys.
    ///
    /// Diagnostic instrument (issue #1249); outside the hot path. Not a stable API.
    #[doc(hidden)]
    #[must_use]
    pub fn probe_visits_census(&self) -> crate::validate::ProbeVisitsCensus {
        self.flush_path();
        self.core.probe_visits_census()
    }

    /// Returns the value stored for `key`.
    #[inline(always)]
    #[must_use]
    pub fn get(&self, key: Key) -> Option<u64> {
        self.core.get(key)
    }

    /// See `MapCore::root_is_tree`.
    #[inline(always)]
    #[cfg(feature = "std")]
    pub(crate) fn root_is_tree(&self) -> bool {
        self.core.root_is_tree()
    }

    #[inline(always)]
    #[cfg(feature = "std")]
    pub(crate) unsafe fn root_top_ptr(&self) -> *mut Edge {
        // SAFETY: forwarded contract from MapCore::root_top_ptr.
        unsafe { self.core.root_top_ptr() }
    }

    /// Look up a batch of `keys` simultaneously, writing values into `out`.
    ///
    /// Results are identical to calling [`ExpanseMap::get`] on each key. When
    /// the root is a multi-level digital trie the descents are advanced one
    /// level at a time, [`get::BATCH_WIDTH`] of them interleaved, so their
    /// dependent misses can be outstanding together instead of serialising —
    /// see the batched-descent notes on `get`. Nothing in that path is shared
    /// with the single-key walk.
    #[inline]
    pub fn get_batch(&self, keys: &[Key], out: &mut [Option<u64>]) {
        self.core.get_batch(keys, out);
    }

    /// [`ExpanseMap::get_batch`] at an explicit interleave width.
    ///
    /// Which width overlaps the most misses without exceeding the core's
    /// outstanding-miss budget is a wall-clock question, so this entry exists
    /// for `benches/batch_lookup.rs` to sweep `W` against one build. Not a
    /// stable API: use [`ExpanseMap::get_batch`].
    #[doc(hidden)]
    #[inline]
    pub fn get_batch_width<const W: usize>(&self, keys: &[Key], out: &mut [Option<u64>]) {
        self.core.get_batch_width::<W>(keys, out);
    }

    /// Look up a batch of `keys`, writing found values into `out_values` and presence flags
    /// into `out_found` (when `Some`). Returns the count of found keys.
    #[inline]
    pub fn get_batch_into(
        &self,
        keys: &[Key],
        out_values: &mut [u64],
        out_found: Option<&mut [bool]>,
    ) -> usize {
        self.core.get_batch_into(keys, out_values, out_found)
    }

    /// Returns a pointer to `key`'s value slot in the leaf or root leaf, or `None`
    /// if absent.
    #[inline(always)]
    #[must_use]
    pub fn get_slot_ptr(&self, key: Key) -> Option<core::ptr::NonNull<u64>> {
        self.core.get_slot_ptr(key)
    }

    /// Returns a **writable pointer to `key`'s value slot**, or `None` if
    /// the key is absent — the compat layer's `JudyLGet`/`JudyLIns` return
    /// convention. The pointer stays valid until the next structural
    /// mutation of the map (the classic JudyL contract); reading or
    /// writing through it after an `insert`/`remove`/`clear` is undefined.
    #[inline(always)]
    #[must_use]
    pub fn get_value_slot(&mut self, key: Key) -> Option<core::ptr::NonNull<u64>> {
        self.core.get_value_slot(key, self.path.get_mut())
    }

    /// Inserts `key` with value 0 if absent — the existing value is kept
    /// untouched — and returns a **writable pointer to its value slot**:
    /// the compat `JudyLIns` contract, in one tree walk. The pointer stays
    /// valid until the next structural mutation.
    #[inline(always)]
    pub fn ins_slot(&mut self, key: Key) -> core::ptr::NonNull<u64> {
        self.core.ins_slot(&self.alloc, key, self.path.get_mut())
    }

    /// [`Self::ins_slot`] for the concurrent wrappers, whose readers load
    /// the root leaf while this stores to it (`MapCore::ins_slot_shared`).
    #[cfg(feature = "std")]
    #[inline(always)]
    pub(crate) fn ins_slot_shared(&mut self, key: Key) -> core::ptr::NonNull<u64> {
        self.core
            .ins_slot_shared(&self.alloc, key, self.path.get_mut())
    }

    /// Single-threaded insert-if-absent returning slot pointer, bypassing OCC checks.
    #[doc(hidden)]
    #[inline(always)]
    pub fn ins_slot_plain(&mut self, key: Key) -> core::ptr::NonNull<u64> {
        self.core
            .ins_slot_plain(&self.alloc, key, self.path.get_mut())
    }

    /// Phase 7 (occ): by-value root snapshot + allocation handle for
    /// the validated concurrent read walk (see `ExpanseSet::occ_root`).
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    pub(crate) fn occ_root(&self) -> (RootSnapshot, &NodeAlloc) {
        (self.core.occ_snapshot(), &self.alloc)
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

    /// Test helper: creates an `ExpanseMap` deferred to a fresh `Collector`,
    /// configured for OCC testing in either covering mode (`engine_covers_root`).
    #[cfg(all(feature = "std", target_pointer_width = "64"))]
    #[doc(hidden)]
    pub fn deferred_for_test(engine_covers_root: bool) -> crate::occ::DeferredTestTree<Self> {
        let word = core_alloc::boxed::Box::new(crate::occ::SeqVersion::new());
        let m = Self::new();
        let collector = std::sync::Arc::new(crate::occ::Collector::new());
        m.alloc.defer_to(std::sync::Arc::clone(&collector));
        // SAFETY: `word` is heap-pinned by the Box moved into DeferredTestTree with
        // `m`. The holder's fields are private and it has no `DerefMut`, so `m`
        // cannot leave it, and its field order drops `m` before `word`.
        unsafe { m.alloc.bind_tree_word(core::ptr::from_ref(&*word)) };
        if engine_covers_root {
            m.alloc.cover_root();
        } else {
            #[cfg(debug_assertions)]
            crate::alloc::bracket_stack::enter(core::ptr::without_provenance(usize::MAX));
        }
        crate::occ::DeferredTestTree::new(m, collector, word, engine_covers_root)
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn path_mut(&mut self) -> &mut crate::mutate_map::InsertPathMap {
        self.path.get_mut()
    }

    /// Membership test.
    #[must_use]
    pub fn contains_key(&self, key: Key) -> bool {
        self.core.contains_key(key)
    }

    /// Inserts `key → val`; returns the replaced value if the key was
    /// already present.
    #[inline(always)]
    pub fn insert(&mut self, key: Key, val: u64) -> Option<u64> {
        self.core.insert(&self.alloc, key, val, self.path.get_mut())
    }

    /// [`Self::insert`] for the concurrent wrapper, whose readers load the
    /// root leaf while this stores to it (`MapCore::insert_shared`).
    #[cfg(feature = "std")]
    #[inline(always)]
    pub(crate) fn insert_shared(&mut self, key: Key, val: u64) -> Option<u64> {
        self.core
            .insert_shared(&self.alloc, key, val, self.path.get_mut())
    }

    /// Single-threaded insert, bypassing OCC checks.
    #[doc(hidden)]
    #[inline(always)]
    pub fn insert_plain(&mut self, key: Key, val: u64) -> Option<u64> {
        self.core
            .insert_plain(&self.alloc, key, val, self.path.get_mut())
    }

    /// Removes `key`; returns its value if it was present.
    ///
    /// The blocks a removal frees stay with the map for reuse, including
    /// after the last key is removed; call [`Self::shrink_to_fit`] (or
    /// [`Self::clear`]) to return them to the system allocator after a
    /// drain.
    #[inline(always)]
    pub fn remove(&mut self, key: Key) -> Option<u64> {
        self.core.remove(&self.alloc, key, self.path.get_mut())
    }

    /// [`Self::remove`] for the concurrent wrapper; as [`Self::insert_shared`].
    #[cfg(feature = "std")]
    #[inline(always)]
    pub(crate) fn remove_shared(&mut self, key: Key) -> Option<u64> {
        self.core
            .remove_shared(&self.alloc, key, self.path.get_mut())
    }

    /// Single-threaded remove, bypassing OCC checks.
    #[doc(hidden)]
    #[inline(always)]
    pub fn remove_plain(&mut self, key: Key) -> Option<u64> {
        self.core
            .remove_plain(&self.alloc, key, self.path.get_mut())
    }

    /// Replaces the value for `key` with `f(current)`: `Some(v)` stores `v`,
    /// `None` removes the key. Returns the value that was replaced (or `None`
    /// if the key was absent).
    ///
    /// Performs two tree descents: one [`Self::get`] to read the current value,
    /// followed by [`Self::insert`] or [`Self::remove`] depending on the closure's
    /// result.
    pub fn update(&mut self, key: Key, f: impl FnOnce(Option<u64>) -> Option<u64>) -> Option<u64> {
        let old = self.get(key);
        match f(old) {
            Some(v) => {
                self.insert(key, v);
                old
            }
            None => {
                if old.is_some() {
                    self.remove(key);
                }
                old
            }
        }
    }

    /// Removes every entry, and returns the blocks the map's allocator
    /// kept for reuse to the system allocator, so the map holds what a new
    /// one does ([`Self::mem_held`] is 0). Unlike `Vec::clear` and
    /// `HashMap::clear`, it keeps no capacity: a map refilled after `clear`
    /// starts cold. Not on a map shared through a concurrent wrapper, whose
    /// blocks belong to its collector.
    pub fn clear(&mut self) {
        self.clear_entries();
        self.alloc.release_free();
    }

    /// [`Self::clear`] without the release: frees every entry and leaves the
    /// allocator's freed blocks in place. For `Drop` and for owners about to
    /// drop the map, where a release would only walk the blocks the
    /// allocator's own `Drop` frees.
    pub(crate) fn clear_entries(&mut self) {
        by_mode!(
            self.alloc,
            1 self.core.clear(&self.alloc, self.path.get_mut())
        );
        debug_assert_eq!(self.alloc.bytes_in_use(), 0);
    }

    /// Single-threaded clear, bypassing OCC checks. Unlike [`Self::clear`]
    /// it keeps the allocator's freed blocks: the C ABI's `*FreeArray`
    /// drops the tree straight after, which returns them anyway.
    #[doc(hidden)]
    #[inline(always)]
    pub fn clear_plain(&mut self) {
        self.core.clear::<false>(&self.alloc, self.path.get_mut());
        debug_assert_eq!(self.alloc.bytes_in_use(), 0);
    }

    #[inline(always)]
    #[cfg(all(target_pointer_width = "64", feature = "std"))]
    pub(crate) fn set_tree_pop(&mut self, pop: u64) {
        self.core.tree_pop = pop;
    }

    /// Walks the whole structure, panicking on any violated invariant
    /// (`docs/TESTING.md`, "Structural invariant validator").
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
        self.flush_path();
        self.core.validate_defensive()
    }

    /// Gathers structural statistics of the trie.
    #[must_use]
    pub fn stats(&self) -> ExpanseStats {
        self.flush_path();
        self.core.stats()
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
        self.flush_path();
        let mut c = crate::census::LayoutCensus::default();
        self.core.layout_census_into(&mut c, rule);
        c
    }

    /// Smallest entry in the map.
    #[must_use]
    pub fn first(&self) -> Option<(u64, u64)> {
        self.core.first()
    }

    /// Largest entry in the map.
    #[must_use]
    pub fn last(&self) -> Option<(u64, u64)> {
        self.core.last()
    }

    /// Smallest entry with key `>= key` (compat: `JudyLFirst`).
    #[must_use]
    pub fn next_at_or_after(&self, key: Key) -> Option<(u64, u64)> {
        self.core.next_at_or_after(key)
    }

    /// Smallest entry with key `> key` (compat: `JudyLNext`).
    #[must_use]
    pub fn next_after(&self, key: Key) -> Option<(u64, u64)> {
        self.core.next_after(key)
    }

    /// Largest entry with key `<= key` (compat: `JudyLLast`).
    #[must_use]
    pub fn prev_at_or_before(&self, key: Key) -> Option<(u64, u64)> {
        self.core.prev_at_or_before(key)
    }

    /// Largest entry with key `< key` (compat: `JudyLPrev`).
    #[must_use]
    pub fn prev_before(&self, key: Key) -> Option<(u64, u64)> {
        self.core.prev_before(key)
    }

    /// Number of keys strictly below `key` (rank).
    #[must_use]
    pub fn count_below(&self, key: Key) -> u64 {
        self.flush_path();
        self.core.count_below(key)
    }

    /// Number of keys in the inclusive range (compat: `JudyLCount`).
    #[must_use]
    pub fn count_range(&self, range: core::ops::RangeInclusive<u64>) -> u64 {
        self.flush_path();
        self.core.count_range(range)
    }

    /// Smallest absent key `>= from`, reading at most `steps` present keys
    /// or in-leaf runs (compat: `JudyLFirstEmpty`). `Ok(None)` means every
    /// key from `from` through `u64::MAX` is present; `Err(resume)` means
    /// the budget ran out with `from..resume` all present.
    ///
    /// The `libexpanse` `Judy*Empty` shim's search; not a stable API.
    #[doc(hidden)]
    pub fn first_absent_within(&self, from: Key, steps: usize) -> Result<Option<Key>, Key> {
        self.core.first_absent_within(from, steps)
    }

    /// Largest absent key `<= upto` (compat: `JudyLLastEmpty`; mirror of
    /// [`first_absent_within`](Self::first_absent_within)).
    ///
    /// The `libexpanse` `Judy*Empty` shim's search; not a stable API.
    #[doc(hidden)]
    pub fn last_absent_within(&self, upto: Key, steps: usize) -> Result<Option<Key>, Key> {
        self.core.last_absent_within(upto, steps)
    }

    /// The entry with `n` keys below it — 0-based select (compat:
    /// `JudyLByCount`, which is 1-based).
    #[must_use]
    pub fn by_count(&self, n: u64) -> Option<(u64, u64)> {
        self.flush_path();
        self.core.by_count(n)
    }

    /// [`next_at_or_after`](Self::next_at_or_after) returning the found
    /// key's **value slot** in place of its value, from the same search:
    /// the pointer [`get_slot_ptr`](Self::get_slot_ptr) returns for that
    /// key, valid until the next structural mutation (the classic JudyL
    /// slot contract).
    ///
    /// The `libexpanse` `JudyLFirst` shim's search; not a stable API.
    #[doc(hidden)]
    #[must_use]
    pub fn next_at_or_after_slot(&self, key: Key) -> Option<(u64, NonNull<u64>)> {
        self.core.next_at_or_after_slot(key)
    }

    /// [`next_after`](Self::next_after) returning the value slot (as
    /// [`next_at_or_after_slot`](Self::next_at_or_after_slot)).
    ///
    /// The `libexpanse` `JudyLNext` shim's search; not a stable API.
    #[doc(hidden)]
    #[must_use]
    pub fn next_after_slot(&self, key: Key) -> Option<(u64, NonNull<u64>)> {
        self.core.next_at_or_after_slot(key.checked_add(1)?)
    }

    /// [`prev_at_or_before`](Self::prev_at_or_before) returning the value
    /// slot (as [`next_at_or_after_slot`](Self::next_at_or_after_slot)).
    ///
    /// The `libexpanse` `JudyLLast` shim's search; not a stable API.
    #[doc(hidden)]
    #[must_use]
    pub fn prev_at_or_before_slot(&self, key: Key) -> Option<(u64, NonNull<u64>)> {
        self.core.prev_at_or_before_slot(key)
    }

    /// [`prev_before`](Self::prev_before) returning the value slot (as
    /// [`next_at_or_after_slot`](Self::next_at_or_after_slot)).
    ///
    /// The `libexpanse` `JudyLPrev` shim's search; not a stable API.
    #[doc(hidden)]
    #[must_use]
    pub fn prev_before_slot(&self, key: Key) -> Option<(u64, NonNull<u64>)> {
        self.core.prev_at_or_before_slot(key.checked_sub(1)?)
    }

    /// [`by_count`](Self::by_count) returning the value slot (as
    /// [`next_at_or_after_slot`](Self::next_at_or_after_slot)).
    ///
    /// The `libexpanse` `JudyLByCount` shim's select; not a stable API.
    #[doc(hidden)]
    #[must_use]
    pub fn by_count_slot(&self, n: u64) -> Option<(u64, NonNull<u64>)> {
        self.flush_path();
        self.core.by_count_slot(n)
    }

    /// Creates a stateful forward [`MapCursor`](crate::cursor::MapCursor) for
    /// monotone skip-scans, positioned before the first entry.
    ///
    /// Unlike the stateless [`next_at_or_after`](Self::next_at_or_after), which
    /// re-descends from the root on every call, the cursor keeps its descent
    /// path and re-descends only from the deepest ancestor whose expanse still
    /// covers the next target (issue #340; docs/ALGORITHMS.md §3.5).
    #[must_use]
    pub fn cursor(&self) -> crate::cursor::MapCursor<'_> {
        self.core.cursor()
    }

    /// Creates a [`MapCursor`](crate::cursor::MapCursor) positioned at the
    /// smallest key `>= start`.
    #[must_use]
    pub fn cursor_from(&self, start: Key) -> crate::cursor::MapCursor<'_> {
        self.core.cursor_from(start)
    }

    /// Creates a forward [`MapRangeCursor`](crate::cursor::MapRangeCursor) scanning
    /// entries matching `range`.
    #[must_use]
    pub fn range_cursor<R: core::ops::RangeBounds<Key>>(
        &self,
        range: R,
    ) -> crate::cursor::MapRangeCursor<'_> {
        self.core.range_cursor(range)
    }

    /// Ascending iterator over `(key, value)` entries.
    #[must_use]
    pub fn iter(&self) -> MapIter<'_> {
        self.core.iter()
    }

    /// Returns an iterator over entries in the inclusive range `[start, end]`.
    #[must_use]
    pub fn range(&self, range: core::ops::RangeInclusive<Key>) -> MapRange<'_> {
        self.core.range(range)
    }

    /// Descending (double-ended) iterator over `(key, value)` entries.
    #[must_use]
    pub fn iter_rev(&self) -> MapIterRev<'_> {
        self.core.iter_rev()
    }

    /// Returns a descending (double-ended) iterator over entries in the
    /// inclusive range `[start, end]`.
    #[must_use]
    pub fn range_rev(&self, range: core::ops::RangeInclusive<Key>) -> MapRangeRev<'_> {
        self.core.range_rev(range)
    }
}

impl Default for ExpanseMap {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for ExpanseMap {
    fn drop(&mut self) {
        self.clear_entries();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// `root_leaf_find` answers what `<[u64]>::binary_search` answers, for
    /// every length up to a root leaf's capacity and more, and for probes
    /// below, between, on and above the keys.
    #[test]
    fn root_leaf_find_agrees_with_binary_search() {
        for len in 0..=(2 * ROOT_LEAF_CAP) {
            let keys: Vec<u64> = (0..len as u64).map(|i| 3 * i + 1).collect();
            for probe in 0..=(3 * len as u64 + 2) {
                assert_eq!(
                    root_leaf_find(&keys, probe),
                    keys.binary_search(&probe).ok(),
                    "len {len}, probe {probe}"
                );
            }
            assert_eq!(root_leaf_find(&keys, u64::MAX), None);
        }
    }

    /// `get_near` answers what `get` answers, and a leaf neighbour it hands
    /// out is exactly the entry `next_after` / `prev_before` would return:
    /// over root leaves of up to 4, up to 8 and more keys, one-key and
    /// multi-key immediates, linear leaves of every key width and bitmap
    /// leaves. `None` from `neighbour` is allowed (the caller then descends
    /// again) but must not be the only answer: every population but the
    /// bitmap-leaf one, whose form reports no position, must hand out
    /// neighbours in both directions.
    #[test]
    fn get_near_neighbours_match_next_after_and_prev_before() {
        /// Both neighbours of the found key `self.0`.
        #[derive(Clone, Copy)]
        struct Both(u64);
        type Near = Option<(u64, u64)>;
        impl get::OnFound<Option<(u64, Near, Near)>> for Both {
            fn found(self, v: u64, pos: get::LeafPos) -> Option<(u64, Near, Near)> {
                // SAFETY: `pos` comes from this lookup; the map is not
                // mutated while it is used.
                unsafe {
                    Some((
                        v,
                        pos.neighbour::<true>(self.0),
                        pos.neighbour::<false>(self.0),
                    ))
                }
            }
        }
        let mut rng = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        let n = if cfg!(miri) { 120 } else { 3_000 };
        const LEAF_NAMES: [&str; 7] = ["kb 1", "kb 2", "kb 3", "kb 4", "kb 5", "kb 6", "kb 7"];
        let mut populations: Vec<(&str, Vec<u64>)> = vec![
            ("root leaf 3", vec![5, 9, 200]),
            ("root leaf 7", (0..7).map(|i| i * 1_000 + 3).collect()),
            ("root leaf 20", (0..20).map(|i| i * 77 + 1).collect()),
            // Dense low bytes under shared prefixes: bitmap leaves.
            (
                "dense runs",
                (0..n as u64).map(|i| (i / 200) << 20 | (i % 200)).collect(),
            ),
        ];
        // Sparse random keys: one-key and multi-key immediates near the top.
        populations.push(("random", (0..n).map(|_| next()).collect()));
        // Three keys under each of a few hundred 7-byte prefixes that share
        // their top 6 bytes: a branch at the second byte over multi-key
        // immediates at the bottom level.
        populations.push((
            "triples",
            (0..4u64)
                .flat_map(|q| (0..250u64).map(move |b| (q << 40) | (b << 8)))
                .flat_map(|hi| [hi | 1, hi | 50, hi | 200])
                .collect(),
        ));
        // Keys varying only in their low `kb` bytes, a few hundred per
        // prefix: linear leaves of each width.
        for kb in 1..=7u32 {
            let mask = (1u64 << (8 * kb)) - 1;
            // About 20 keys under each prefix, random in the low `kb` bytes.
            let keys = (0..n as u64)
                .map(|i| ((i / 20 + 1) << (8 * kb)) | (next() & mask))
                .collect();
            populations.push((LEAF_NAMES[kb as usize - 1], keys));
        }
        for (name, keys) in populations {
            let mut m = ExpanseMap::new();
            for (i, &k) in keys.iter().enumerate() {
                m.insert(k, i as u64 * 7 + 1);
            }
            // The forms this test claims to cover are present.
            let st = m.stats();
            if let Some(kb) = LEAF_NAMES.iter().position(|&l| l == name) {
                assert!(
                    st.leaf_depth_histogram[kb + 1] > 0,
                    "{name}: no linear leaf at level {}",
                    kb + 1
                );
            }
            match name {
                "dense runs" => assert!(st.node_counts.leaf_bitmap > 0, "no bitmap leaf"),
                "triples" => assert!(st.node_counts.immed > 0, "no immediate"),
                _ => {}
            }
            let (mut fwd, mut back) = (0usize, 0usize);
            for &k in &keys {
                let got = m.core.get_near(k, None, Both(k));
                let (v, after, before) = got.expect("present key");
                assert_eq!(Some(v), m.core.get(k), "{name}: value of {k:#x}");
                if let Some(e) = after {
                    assert_eq!(Some(e), m.core.next_after(k), "{name}: after {k:#x}");
                    fwd += 1;
                }
                if let Some(e) = before {
                    assert_eq!(Some(e), m.core.prev_before(k), "{name}: before {k:#x}");
                    back += 1;
                }
                let absent = k ^ 0x8000_0000_0000_0000;
                if m.core.get(absent).is_none() {
                    assert!(
                        m.core.get_near(absent, None, Both(absent)).is_none(),
                        "{name}: absent"
                    );
                }
            }
            if name != "dense runs" {
                assert!(
                    fwd > 0 && back > 0,
                    "{name}: no leaf neighbours ({fwd}, {back})"
                );
            }
        }
    }

    /// Pins the hazard `docs/ARCHITECTURE.md` "Snapshots" documents (#1103):
    /// a copy of the root edge is not a snapshot. The engine mutates nodes in
    /// place, so a value overwrite and an insert below the root are both
    /// visible through a root edge copied before them. If
    /// this ever fails, writes have become out of place and that section,
    /// and `Clone`'s documentation, are out of date.
    /// A tree whose keys share their top byte is entered below its top node
    /// (#1682): the root says so, and every operation answers as a model
    /// does, through the key with another top byte that ends the hint.
    #[test]
    fn hinted_root_answers_as_the_model_does() {
        let mut map = ExpanseMap::new();
        let mut model = std::collections::BTreeMap::new();
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for step in 0..60_000u64 {
            let r = next();
            // 40-bit keys under one top byte, until the last third.
            let key = if step > 40_000 && r % 64 == 0 {
                r | (0xA5 << 56)
            } else {
                (r >> 24) | (0x17 << 56)
            };
            match (r >> 8) % 4 {
                0 => assert_eq!(map.remove(key), model.remove(&key), "remove {key:#x}"),
                1 => {
                    let slot = map.ins_slot_plain(key);
                    // SAFETY: a live slot of `map`, valid until its next mutation.
                    unsafe { *slot.as_ptr() = step };
                    model.insert(key, step);
                }
                _ => assert_eq!(
                    map.insert(key, step),
                    model.insert(key, step),
                    "insert {key:#x}"
                ),
            }
            let probe = (next() >> 24) | (0x17 << 56);
            assert_eq!(map.get(probe), model.get(&probe).copied(), "get {probe:#x}");
            assert_eq!(
                // SAFETY: a live slot of `map`, read before its next mutation.
                map.get_slot_ptr(key).map(|p| unsafe { *p.as_ptr() }),
                model.get(&key).copied()
            );
            if step == 40_000 {
                assert!(map.core.root_is_hinted(), "one top byte: the hint is set");
            }
        }
        assert!(
            matches!(map.core.root, Root::Tree { .. }),
            "two top bytes: an ordinary tree"
        );
        assert_eq!(map.len(), model.len() as u64);
        map.validate();
        assert!(map.iter().eq(model.iter().map(|(k, v)| (*k, *v))));
    }

    /// Every reader answers for a hinted tree as a model does, and leaves it
    /// hinted (#1682). A hinted root is a leaf-tagged root with zero keys, so
    /// a reader that misses the form sees an empty map: each assertion here
    /// is that reader's control. Then the mutators that do not enter at the
    /// child, each on a hinted tree of its own.
    #[test]
    fn every_reader_and_writer_answers_for_a_hinted_tree() {
        use std::collections::BTreeMap;
        const TOP: u64 = 0x5A << 56;
        fn build() -> (ExpanseMap, BTreeMap<u64, u64>) {
            let mut map = ExpanseMap::new();
            let mut model = BTreeMap::new();
            let mut x = 0x2545_F491_4F6C_DD1Du64;
            for i in 0..3_000u64 {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                // Dense runs and sparse keys, all under one top byte.
                let key = TOP | if i % 3 == 0 { i } else { x >> 20 };
                map.insert(key, i);
                model.insert(key, i);
            }
            assert!(map.core.root_is_hinted());
            (map, model)
        }
        let (mut map, model) = build();
        let n = model.len() as u64;
        let keys: Vec<u64> = model.keys().copied().collect();
        let (lo, hi) = (keys[0], keys[keys.len() - 1]);
        let mid = keys[keys.len() / 2];
        let after = |k: u64| model.range(k + 1..).next().map(|(k, v)| (*k, *v));
        let at_or_after = |k: u64| model.range(k..).next().map(|(k, v)| (*k, *v));
        let before = |k: u64| model.range(..k).next_back().map(|(k, v)| (*k, *v));
        let at_or_before = |k: u64| model.range(..=k).next_back().map(|(k, v)| (*k, *v));
        /// The value in a slot the map just returned.
        fn at(p: NonNull<u64>) -> u64 {
            // SAFETY: every caller passes a live slot of its map, read before
            // that map's next mutation.
            unsafe { *p.as_ptr() }
        }
        let read = |e: Option<(u64, NonNull<u64>)>| e.map(|(k, p)| (k, at(p)));

        assert_eq!(map.len(), n);
        assert!(!map.is_empty());
        assert!(map.core.root_is_tree());
        assert_eq!(map.first(), model.iter().next().map(|(k, v)| (*k, *v)));
        assert_eq!(map.last(), model.iter().next_back().map(|(k, v)| (*k, *v)));
        // Probes: present keys, their neighbours, both ends, another top byte.
        for &k in &[
            lo,
            mid,
            hi,
            mid + 1,
            mid - 1,
            TOP,
            TOP | 0xFFFF,
            7,
            u64::MAX,
        ] {
            assert_eq!(map.get(k), model.get(&k).copied(), "get {k:#x}");
            assert_eq!(map.contains_key(k), model.contains_key(&k));
            assert_eq!(map.get_slot_ptr(k).map(at), model.get(&k).copied());
            assert_eq!(map.next_at_or_after(k), at_or_after(k), "next>= {k:#x}");
            assert_eq!(read(map.next_at_or_after_slot(k)), at_or_after(k));
            assert_eq!(map.prev_at_or_before(k), at_or_before(k), "prev<= {k:#x}");
            assert_eq!(read(map.prev_at_or_before_slot(k)), at_or_before(k));
            if k != u64::MAX {
                assert_eq!(map.next_after(k), after(k), "next> {k:#x}");
                assert_eq!(read(map.next_after_slot(k)), after(k));
            }
            assert_eq!(map.prev_before(k), before(k), "prev< {k:#x}");
            assert_eq!(read(map.prev_before_slot(k)), before(k));
            assert_eq!(map.count_below(k), model.range(..k).count() as u64);
            // An inverted range is empty, in the map as in the model.
            let upto = |m: &BTreeMap<u64, u64>| if k >= lo { m.range(lo..=k).count() } else { 0 };
            assert_eq!(map.count_range(lo..=k), upto(&model) as u64);
            assert_eq!(
                map.range(k..=hi).next(),
                if k <= hi { at_or_after(k) } else { None }
            );
            assert_eq!(
                map.range_rev(lo..=k).next(),
                if k >= lo { at_or_before(k) } else { None }
            );
            let mut c = map.cursor_from(k);
            assert_eq!(c.current().or_else(|| c.next()), at_or_after(k));
            let mut c = map.range_cursor(k..);
            assert_eq!(c.current().or_else(|| c.next()), at_or_after(k));
        }
        for r in [0, 1, n / 2, n - 1, n] {
            let want = keys.get(r as usize).map(|k| (*k, model[k]));
            assert_eq!(map.by_count(r), want, "by_count {r}");
            assert_eq!(read(map.by_count_slot(r)), want);
        }
        assert!(map.iter().eq(model.iter().map(|(k, v)| (*k, *v))));
        assert!(map.iter_rev().eq(model.iter().rev().map(|(k, v)| (*k, *v))));
        assert!((&map).into_iter().eq(model.iter().map(|(k, v)| (*k, *v))));
        let mut c = map.cursor();
        assert_eq!(c.next(), model.iter().next().map(|(k, v)| (*k, *v)));
        assert_eq!(c.advance_to(mid), Some((mid, model[&mid])));
        // The dense run starts at TOP: the first absent key follows it.
        let gap = (TOP..).find(|k| !model.contains_key(k)).unwrap();
        assert_eq!(map.first_absent_within(TOP, 1 << 20), Ok(Some(gap)));
        assert_eq!(
            map.last_absent_within(lo, 1 << 20),
            Ok(Some(if lo == TOP { TOP - 1 } else { lo }))
        );
        let probes = [lo, mid + 1, hi, 7];
        let mut out = [None; 4];
        map.get_batch(&probes, &mut out);
        assert_eq!(out, probes.map(|k| model.get(&k).copied()));
        let mut out = [None; 4];
        map.get_batch_width::<4>(&probes, &mut out);
        assert_eq!(out, probes.map(|k| model.get(&k).copied()));
        let (mut vals, mut found) = ([0u64; 4], [false; 4]);
        let hits = map.get_batch_into(&probes, &mut vals, Some(&mut found));
        assert_eq!(found, probes.map(|k| model.contains_key(&k)));
        assert_eq!(hits, found.iter().filter(|f| **f).count());
        assert_ne!(
            format!("{:?}", map.stats()),
            format!("{:?}", ExpanseMap::new().stats())
        );
        assert_eq!(map.probe_visits_census().total_keys as u64, n);
        map.validate();
        assert_eq!(map.validate_defensive(), Ok(()));
        let copy = map.clone();
        assert!(copy.iter().eq(map.iter()));
        assert!(map.core.root_is_hinted(), "a reader ended the hint");

        // Mutators that enter at the child: the hint stays.
        assert_eq!(map.get_value_slot(mid).map(at), Some(model[&mid]));
        assert_eq!(
            map.get_value_slot(mid + 1).is_some(),
            model.contains_key(&(mid + 1))
        );
        assert_eq!(map.get_value_slot(7), None);
        assert_eq!(map.update(mid, |v| v.map(|v| v + 1)), Some(model[&mid]));
        assert_eq!(map.get(mid), Some(model[&mid] + 1));
        assert_eq!(map.remove(7), None, "another top byte is absent");
        assert_eq!(map.remove_plain(u64::MAX), None);
        assert_eq!(map.remove_plain(hi), Some(model[&hi]));
        assert_eq!(map.len(), n - 1);
        assert!(
            map.core.root_is_hinted(),
            "a same-digit mutation ended the hint"
        );
        map.compact();
        map.shrink_to_fit();
        map.validate();
        assert_eq!(map.len(), n - 1);
        assert_eq!(map.get(lo), Some(model[&lo]));

        // Removal down to the root leaf, then to empty, through each entry.
        type Remove = fn(&mut ExpanseMap, u64) -> Option<u64>;
        let removes: [(&str, Remove); 3] = [
            ("remove", |m, k| m.remove(k)),
            ("remove_plain", |m, k| m.remove_plain(k)),
            ("remove_dispatch", |m, k| {
                let mut path = crate::mutate_map::InsertPathMap::empty();
                m.core
                    .remove_dispatch::<false, false>(&m.alloc, k, &mut path)
            }),
        ];
        for (name, remove) in removes {
            let (mut map, mut model) = build();
            for k in keys.iter().rev() {
                assert_eq!(remove(&mut map, *k), model.remove(k), "{name} {k:#x}");
                assert_eq!(map.len(), model.len() as u64, "{name}");
            }
            assert!(map.is_empty(), "{name}");
            map.validate();
        }
        // Clear and drop free a hinted tree whole.
        let (mut map, _) = build();
        let live = map.live_allocs();
        assert!(live > 1);
        map.clear();
        assert!(map.is_empty());
        assert_eq!(map.live_allocs(), 0);
        assert_eq!(map.first(), None);
        let (mut map, _) = build();
        map.clear_plain();
        assert_eq!(map.live_allocs(), 0);
    }

    /// A second top digit ends the hint through every insert entry point,
    /// the ones that do not enter at the child included: each stores the
    /// tree the hint stands for, and both digits answer afterwards.
    #[test]
    fn a_second_top_digit_ends_the_hint_through_every_insert() {
        let other = 0xC3u64 << 56 | 7;
        /// Writes 99 to a slot the map just returned.
        fn put(slot: NonNull<u64>) {
            // SAFETY: every caller passes a live slot of its map, written
            // before that map's next mutation.
            unsafe { *slot.as_ptr() = 99 };
        }
        type Insert = fn(&mut ExpanseMap, u64);
        let inserts: [(&str, Insert); 6] = [
            ("insert", |m, k| assert_eq!(m.insert(k, 99), None)),
            ("insert_plain", |m, k| {
                assert_eq!(m.insert_plain(k, 99), None)
            }),
            ("ins_slot", |m, k| put(m.ins_slot(k))),
            ("ins_slot_plain", |m, k| put(m.ins_slot_plain(k))),
            ("insert_dispatch", |m, k| {
                let mut path = crate::mutate_map::InsertPathMap::empty();
                m.core
                    .insert_dispatch::<false, false>(&m.alloc, k, 99, &mut path);
            }),
            ("ins_slot_dispatch", |m, k| {
                let mut path = crate::mutate_map::InsertPathMap::empty();
                let slot = m
                    .core
                    .ins_slot_dispatch::<false, false>(&m.alloc, k, &mut path);
                put(slot);
            }),
        ];
        for (name, insert) in inserts {
            let mut map = ExpanseMap::new();
            for k in 0..(4 * ROOT_LEAF_CAP as u64) {
                map.insert(k, k);
            }
            assert!(map.core.root_is_hinted(), "{name}");
            // The first digit: the hint stays.
            insert(&mut map, 1 << 40);
            assert!(map.core.root_is_hinted(), "{name}: same digit");
            assert_eq!(map.get(1 << 40), Some(99), "{name}");
            insert(&mut map, other);
            assert!(
                matches!(map.core.root, Root::Tree { .. }),
                "{name}: a second digit is an ordinary tree"
            );
            assert_eq!(map.get(other), Some(99), "{name}");
            assert_eq!(map.get(5), Some(5), "{name}");
            assert_eq!(map.len(), 4 * ROOT_LEAF_CAP as u64 + 2, "{name}");
            assert_eq!(map.remove(other), Some(99), "{name}");
            assert_eq!(map.get(other), None, "{name}");
            map.validate();
        }
    }

    /// A tree entered below its top node records no level-8 entry in the
    /// insert-path cache: the walk starts at the top node's child, which is
    /// node memory, so a move of the map leaves nothing stale behind.
    #[test]
    fn hinted_insert_path_records_no_root_slot() {
        let mut m = ExpanseMap::new();
        for k in (0..0x200u64).chain((0x200..0x240).step_by(2)) {
            assert_eq!(m.insert(k, k), None);
        }
        assert!(m.core.root_is_hinted());
        let p = m.path_mut();
        assert_eq!(p.prefix, 2, "insert must leave the cache on block 2");
        assert!(p.depth >= 2);
        assert!(
            p.levels[1..p.depth].iter().all(|l| (2..=7).contains(l)),
            "ancestor levels {:?}",
            &p.levels[1..p.depth]
        );
        let m = Box::new(m);
        let mut m = *m;
        for k in (0x201..0x240u64).step_by(2) {
            assert_eq!(m.insert(k, k), None);
        }
        for k in 0..0x240u64 {
            assert_eq!(m.get(k), Some(k));
        }
        assert_eq!(m.by_count(0x23F), Some((0x23F, 0x23F)));
        m.validate();
    }

    /// A shared tree never carries the hint: its readers and writers decode
    /// the root by tag.
    #[cfg(feature = "std")]
    #[test]
    fn a_shared_tree_root_is_never_hinted() {
        let map = ExpanseMap::new();
        map.alloc
            .defer_to(std::sync::Arc::new(crate::occ::Collector::new()));
        let top = {
            let mut plain = ExpanseMap::new();
            for k in 0..(4 * ROOT_LEAF_CAP as u64) {
                plain.insert(k, k);
            }
            let Root::Leaf { ptr, pop: 0 } = plain.core.root else {
                panic!("the plain tree carries the hint");
            };
            let top = Root::hint_top(ptr);
            assert!(matches!(
                Root::tree_of(&plain.alloc, top),
                Root::Leaf { pop: 0, .. }
            ));
            assert!(matches!(Root::tree_of(&map.alloc, top), Root::Tree { .. }));
            core::mem::forget(plain);
            top
        };
        let _ = top;
    }

    #[test]
    fn a_copied_root_edge_sees_later_writes() {
        let mut map = ExpanseMap::new();
        // Past the root leaf, so the root is a level-8 tree.
        for k in 0..(4 * ROOT_LEAF_CAP as u64) {
            map.insert(k, k);
        }
        let copied = match map.core.root {
            Root::Tree { top } => top,
            Root::Leaf { ptr, pop: 0 } => Root::hint_top(ptr),
            _ => panic!("the root must be a tree"),
        };
        // SAFETY: `copied` is the live root edge's value and every node it
        // reaches is live; the map is not mutated during the read.
        let read = |k: u64| unsafe { crate::get::get_map(&copied, k, 8) };
        assert_eq!(read(7), Some(7));
        assert_eq!(read(4 * ROOT_LEAF_CAP as u64), None);

        map.insert(7, 700);
        map.insert(4 * ROOT_LEAF_CAP as u64, 1);
        assert_eq!(
            read(7),
            Some(700),
            "an overwrite is visible through the copied root edge"
        );
        assert_eq!(
            read(4 * ROOT_LEAF_CAP as u64),
            Some(1),
            "an insert below the root is visible through the copied root edge"
        );

        // A clone is a snapshot.
        let snapshot = map.clone();
        map.insert(7, 7_000);
        assert_eq!(snapshot.get(7), Some(700));
    }

    /// Key shapes for the `compact_` tests, each reaching a different form of
    /// the map bulk builder at a size Miri runs: random 64-bit keys (leaves
    /// and cascades), a dense run (`LeafBitmapL` at level 1), 250 runs of two
    /// keys under one skipped prefix (a `BranchU` wrapped under a narrow
    /// `BranchL3`), 40 keys differing only in their final byte behind a skip
    /// (a `LeafBitmapL` with decode bytes), and sparse high-digit keys
    /// (immediates at every level).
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

    /// Per-class live blocks of an allocator census.
    fn live_by_class(c: &crate::alloc::AllocCensus) -> Vec<(usize, usize)> {
        c.slab
            .iter()
            .filter(|k| k.live_blocks > 0)
            .map(|k| (k.class, k.live_blocks))
            .collect()
    }

    /// Builds `keys`, removes all but every `stride`-th, compacts, and checks
    /// the result against the model and the validator, and against a fresh
    /// insert build of the survivors: the same `mem_used()` and the same live
    /// blocks in every size class. The build must free nothing.
    fn compact_check(keys: &[u64], stride: usize) {
        let val = |k: u64| !k ^ 0x5EED;
        let mut m = ExpanseMap::new();
        let mut model = BTreeMap::new();
        for &k in keys {
            m.insert(k, val(k));
            model.insert(k, val(k));
        }
        for (i, &k) in keys.iter().enumerate() {
            if i % stride != 0 {
                assert_eq!(m.remove(k), model.remove(&k));
            }
        }
        m.compact();
        m.validate();
        assert_eq!(m.len(), model.len() as u64);
        assert!(
            m.iter().eq(model.iter().map(|(k, v)| (*k, *v))),
            "contents after compact"
        );
        let mut fresh = ExpanseMap::new();
        for (&k, &v) in &model {
            fresh.insert(k, v);
        }
        assert_eq!(
            m.mem_used(),
            fresh.mem_used(),
            "compact vs fresh insert build"
        );
        assert_eq!(
            live_by_class(&m.alloc.census()),
            live_by_class(&fresh.alloc.census()),
            "per-class live blocks"
        );
        assert_eq!(
            m.alloc.live_allocs(),
            m.alloc.total_allocs(),
            "no free during the build"
        );
        assert_eq!(m.shrink_to_fit(), 0);
        // The compacted map keeps working: overwrite, remove, refill.
        for (&k, v) in model.iter_mut() {
            *v = k.wrapping_mul(3);
            assert_eq!(m.insert(k, *v), Some(val(k)));
        }
        let survivors: Vec<(u64, u64)> = model.iter().map(|(k, v)| (*k, *v)).collect();
        for &(k, v) in &survivors {
            assert_eq!(m.remove(k), Some(v), "remove {k:#x} after compact");
        }
        assert!(m.is_empty());
        assert_eq!(m.mem_used(), 0);
        for &(k, v) in &survivors {
            assert_eq!(m.insert(k, v), None);
        }
        m.validate();
    }

    /// Keep every `stride`-th key: all of them (a `BranchU` survives in the
    /// wrapped shape), a third, and a seventeenth (drained expanses). Miri
    /// runs the first two, sized for the Tier-1 lane.
    #[cfg(not(miri))]
    const COMPACT_STRIDES: &[usize] = &[1, 3, 17];
    #[cfg(miri)]
    const COMPACT_STRIDES: &[usize] = &[1, 3];

    #[test]
    fn compact_matches_a_fresh_build() {
        for keys in compact_shapes() {
            for &stride in COMPACT_STRIDES {
                compact_check(&keys, stride);
            }
        }
    }

    /// The empty map, a root leaf, and a tree drained back below the
    /// root-leaf boundary.
    #[test]
    fn compact_small_and_empty() {
        let mut m = ExpanseMap::new();
        m.compact();
        assert!(m.is_empty());
        assert_eq!(m.mem_used(), 0);
        assert_eq!(m.mem_held(), 0);
        for k in 0..(ROOT_LEAF_CAP as u64) {
            m.insert(k * 3, k);
        }
        let used = m.mem_used();
        m.compact();
        m.validate();
        assert_eq!(m.mem_used(), used);
        assert!(m.iter().eq((0..ROOT_LEAF_CAP as u64).map(|k| (k * 3, k))));
        let mut t = ExpanseMap::new();
        for k in 0..(4 * ROOT_LEAF_CAP as u64) {
            t.insert(k << 20, k);
        }
        for k in ROOT_LEAF_CAP as u64..(4 * ROOT_LEAF_CAP as u64) {
            assert_eq!(t.remove(k << 20), Some(k));
        }
        t.compact();
        t.validate();
        assert!(t.iter().eq((0..ROOT_LEAF_CAP as u64).map(|k| (k << 20, k))));
        let mut fresh = ExpanseMap::new();
        for k in 0..ROOT_LEAF_CAP as u64 {
            fresh.insert(k << 20, k);
        }
        assert_eq!(t.mem_used(), fresh.mem_used());
    }

    /// Checks `from_sorted_iter(input)` against `input.collect()` (insert
    /// order, last value wins): same entries, validator clean, the same
    /// `mem_used()` and live blocks per size class, and nothing freed while
    /// building.
    fn from_sorted_iter_check(input: &[(u64, u64)]) {
        let collected: ExpanseMap = input.iter().copied().collect();
        let built = ExpanseMap::from_sorted_iter(input.iter().copied());
        built.validate();
        assert_eq!(built.len(), collected.len());
        assert!(built.iter().eq(collected.iter()), "contents vs collect");
        assert_eq!(
            built.mem_used(),
            collected.mem_used(),
            "mem_used vs collect"
        );
        assert_eq!(
            live_by_class(&built.alloc.census()),
            live_by_class(&collected.alloc.census()),
            "per-class live blocks"
        );
        assert_eq!(
            built.alloc.live_allocs(),
            built.alloc.total_allocs(),
            "no free during the build"
        );
    }

    /// Every compact shape, given ascending (the fast path), descending, and
    /// ascending followed by a second pass with new values (duplicates, so
    /// the later values must win).
    #[test]
    fn from_sorted_iter_matches_collect() {
        for keys in compact_shapes() {
            let mut sorted: Vec<u64> = keys.clone();
            sorted.sort_unstable();
            sorted.dedup();
            let asc: Vec<(u64, u64)> = sorted.iter().map(|&k| (k, !k)).collect();
            from_sorted_iter_check(&asc);
            let desc: Vec<(u64, u64)> = asc.iter().rev().copied().collect();
            from_sorted_iter_check(&desc);
            let unsorted: Vec<(u64, u64)> = keys.iter().map(|&k| (k, k ^ 7)).collect();
            from_sorted_iter_check(&unsorted);
            let mut dup = asc.clone();
            dup.extend(sorted.iter().map(|&k| (k, k.wrapping_mul(3))));
            from_sorted_iter_check(&dup);
            let built = ExpanseMap::from_sorted_iter(dup.iter().copied());
            assert!(
                built
                    .iter()
                    .eq(sorted.iter().map(|&k| (k, k.wrapping_mul(3)))),
                "last value wins"
            );
        }
    }

    /// Empty input, one entry, and a root leaf's worth; then one entry past
    /// the root-leaf boundary, which builds a trie.
    #[test]
    fn from_sorted_iter_small_and_empty() {
        let empty = ExpanseMap::from_sorted_iter(core::iter::empty());
        assert!(empty.is_empty());
        assert_eq!(empty.mem_used(), 0);
        assert_eq!(empty.mem_held(), 0);
        let one = ExpanseMap::from_sorted_iter([(42, 7)]);
        one.validate();
        assert_eq!(one.len(), 1);
        assert_eq!(one.get(42), Some(7));
        from_sorted_iter_check(&[(42, 7)]);
        for n in [ROOT_LEAF_CAP, ROOT_LEAF_CAP + 1] {
            let entries: Vec<(u64, u64)> = (0..n as u64).map(|k| (k << 20, k)).collect();
            from_sorted_iter_check(&entries);
        }
    }

    /// Every entry has the same key: one entry survives, carrying the last
    /// value given.
    #[test]
    fn from_sorted_iter_all_duplicates_last_wins() {
        let input: Vec<(u64, u64)> = (0..100u64).map(|v| (0xABCD, v)).collect();
        let built = ExpanseMap::from_sorted_iter(input.iter().copied());
        built.validate();
        assert_eq!(built.len(), 1);
        assert_eq!(built.get(0xABCD), Some(99));
        from_sorted_iter_check(&input);
    }

    /// Ascending input with one adjacent equal pair is not strictly
    /// ascending, so it must take the sorting path (the builder's
    /// distinct-keys precondition is a `debug_assert!`, which this reaches
    /// in debug builds if the check lets the pair through) and keep the
    /// later value.
    #[test]
    fn from_sorted_iter_adjacent_equal_keys_leave_the_fast_path() {
        for n in [4u64, ROOT_LEAF_CAP as u64 + 8, 600] {
            let mut input: Vec<(u64, u64)> = (0..n).map(|k| (k * 5, k)).collect();
            let mid = (n / 2) as usize;
            input.insert(mid + 1, (input[mid].0, u64::MAX));
            let built = ExpanseMap::from_sorted_iter(input.iter().copied());
            built.validate();
            assert_eq!(built.len(), n);
            assert_eq!(built.get(input[mid].0), Some(u64::MAX), "n={n}");
            from_sorted_iter_check(&input);
        }
    }

    /// On a map whose allocator is deferred to a collector (a shared tree),
    /// compact does nothing: readers may hold the old nodes.
    #[test]
    fn compact_is_a_no_op_on_a_shared_tree() {
        // The wrapper would own the tree word beside the tree; declared first
        // so it outlives the tree.
        let word = crate::occ::SeqVersion::new();
        let mut m = ExpanseMap::new();
        let collector = std::sync::Arc::new(crate::occ::Collector::new());
        m.occ_root().1.defer_to(collector);
        // SAFETY: `word` is declared before the tree, so it drops after it.
        unsafe { m.occ_root().1.bind_tree_word(core::ptr::from_ref(&word)) };
        m.occ_root().1.cover_root();
        for k in 0..200u64 {
            m.insert(k << 12, k);
        }
        let used = m.mem_used();
        let allocs = m.alloc.total_allocs();
        m.compact();
        assert_eq!(m.mem_used(), used);
        assert_eq!(m.alloc.total_allocs(), allocs, "nothing rebuilt");
        assert!(m.iter().eq((0..200u64).map(|k| (k << 12, k))));
        m.validate();
        #[cfg(debug_assertions)]
        assert!(crate::alloc::bracket_stack::open().is_empty());
    }

    /// The shared-tree engine (`OCC = true`) on one thread, so Miri can see
    /// its raw-pointer discipline (#568 PR 3): a map deferred to a collector
    /// in the wrapper's mode is driven through every node form — dense keys
    /// through the bitmap leaves, one wide level through `BranchB` into
    /// `BranchU`, scattered keys through cascades and narrow pointers — and
    /// back down to empty. Sized for the Tier-1 Miri lane (docs/CI.md §5).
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
        let mut m = ExpanseMap::new();
        let collector = std::sync::Arc::new(crate::occ::Collector::new());
        m.occ_root().1.defer_to(collector);
        // SAFETY: `word` is declared before the tree, so it drops after it.
        unsafe { m.occ_root().1.bind_tree_word(core::ptr::from_ref(&word)) };
        if engine_covers_root {
            m.occ_root().1.cover_root();
        } else {
            // The wrapper would hold the tree word; here the drive does.
            #[cfg(debug_assertions)]
            m.occ_root().1.bracket_enter_any();
        }
        let mut model = BTreeMap::new();
        let mut keys: Vec<u64> = Vec::new();
        // Dense: root leaf, promotion, linear leaves into a bitmap leaf.
        keys.extend(0..600u64);
        // One wide level: 200 distinct digits at level 2 (BranchB, then U).
        keys.extend((0..200u64).map(|i| (i + 1) << 8));
        // Scattered: cascades at every level and narrow pointers.
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        for _ in 0..40 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            keys.push(x);
        }
        for (i, &k) in keys.iter().enumerate() {
            let v = i as u64 * 3 + 1;
            assert_eq!(m.insert(k, v), model.insert(k, v), "insert {k:#x}");
        }
        assert_eq!(m.len(), model.len() as u64);
        m.validate();
        for &k in &keys {
            assert_eq!(m.get(k), model.get(&k).copied(), "get {k:#x}");
        }
        // Overwrite in place, then remove everything in an order that
        // crosses every hysteresis floor.
        for &k in keys.iter().step_by(7) {
            assert_eq!(m.insert(k, 0), model.insert(k, 0));
        }
        for &k in keys.iter().rev() {
            assert_eq!(m.remove(k), model.remove(&k), "remove {k:#x}");
        }
        assert!(m.is_empty());
        m.validate();
        if !engine_covers_root {
            #[cfg(debug_assertions)]
            m.occ_root().1.bracket_leave_any();
        }
        #[cfg(debug_assertions)]
        assert!(crate::alloc::bracket_stack::open().is_empty());
    }

    /// The insert-path cache on the slot entry points behind `JudyLGet` and
    /// `JudyLIns`: `get_value_slot` and `ins_slot` on a tree root while
    /// `insert` has left the cache on a level-1 terminal. A key of the
    /// cached block (`key >> 8`) is served from that terminal without a
    /// descent, so both terminal forms are driven — a bitmap leaf
    /// (`path.leaf`) and a 1-byte linear leaf (`path.leaf1`) — with present
    /// and absent keys, and a key of another block is probed while the
    /// cache is warm, which must not be served from it. `pending_pop` moves
    /// only on a warm insert, which pins the branch each `ins_slot` took.
    /// Sized for Miri, which checks the cache's raw dereferences.
    ///
    /// Pinned to the default capacity ladder (10, 11 and 12 keys share one
    /// class); the diagnostic `ablation-leaf-class-10` ladder splits 10 from
    /// 11, so the arm compiles the test out. Promoting that ladder re-pins it.
    #[test]
    #[cfg(not(feature = "ablation-leaf-class-10"))]
    fn slot_calls_on_a_warm_insert_path() {
        fn slot_value(m: &mut ExpanseMap, key: u64) -> Option<u64> {
            // SAFETY: the slot is read before the next mutation of `m`.
            m.get_value_slot(key).map(|p| unsafe { *p.as_ptr() })
        }
        fn ins_slot_expect(m: &mut ExpanseMap, key: u64, expect: u64, val: u64) {
            let slot = m.ins_slot(key);
            // SAFETY: the slot is used before the next mutation of `m`.
            unsafe {
                assert_eq!(*slot.as_ptr(), expect, "ins_slot({key:#x}) value");
                slot.as_ptr().write(val);
            }
        }
        let val = |k: u64| k.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut m = ExpanseMap::new();
        let mut model = BTreeMap::new();
        // Blocks 0 and 1 in full: past ROOT_LEAF_CAP, so the root is a tree,
        // and block 1 is a populated neighbour to probe.
        for k in 0..0x200u64 {
            m.insert(k, val(k));
            model.insert(k, val(k));
        }
        assert!(m.core.root_is_tree(), "root must be a tree");

        // Bitmap terminal: 32 even digits of block 2, past LEAF1_CAP.
        let b = 0x200u64;
        for d in (0..0x40u64).step_by(2) {
            m.insert(b | d, val(b | d));
            model.insert(b | d, val(b | d));
        }
        let p = m.path_mut();
        assert_eq!(p.prefix, b >> 8, "insert must leave the cache on block 2");
        assert!(!p.leaf.is_null(), "block 2 must be cached as a bitmap leaf");
        let pending = p.pending_pop;

        assert_eq!(slot_value(&mut m, b | 0x10), Some(val(b | 0x10)));
        assert_eq!(slot_value(&mut m, b | 0x11), None);
        assert_eq!(
            slot_value(&mut m, 0x110),
            Some(val(0x110)),
            "get_value_slot served block 1 from the block-2 cache"
        );
        // A present key keeps its value and adds nothing.
        ins_slot_expect(&mut m, b | 0x3E, val(b | 0x3E), val(b | 0x3E));
        assert_eq!(m.path_mut().prefix, b >> 8);
        assert_eq!(m.path_mut().pending_pop, pending);
        // Absent keys: 0x01 grows subexpanse 0 from 16 to 17 values (a new
        // capacity class, so the subarray is reallocated), 0x03 from 17 to
        // 18 (spare capacity, shifted in place), 0x80 fills the empty
        // subexpanse 4 (a fresh subarray).
        for (i, d) in [0x01u64, 0x03, 0x80].into_iter().enumerate() {
            ins_slot_expect(&mut m, b | d, 0, val(b | d));
            model.insert(b | d, val(b | d));
            assert_eq!(
                m.path_mut().pending_pop,
                pending + i + 1,
                "ins_slot({:#x}) left the warm branch",
                b | d
            );
        }
        assert_eq!(slot_value(&mut m, b | 0x80), Some(val(b | 0x80)));
        ins_slot_expect(&mut m, 0x110, val(0x110), val(0x110));
        assert_eq!(m.len(), model.len() as u64);
        m.validate();

        // Linear terminal: ten digits of block 3, within LEAF1_CAP.
        let c = 0x300u64;
        for d in (0x10..=0xA0u64).step_by(0x10) {
            m.insert(c | d, val(c | d));
            model.insert(c | d, val(c | d));
        }
        let p = m.path_mut();
        assert_eq!(p.prefix, c >> 8, "insert must leave the cache on block 3");
        assert!(
            p.leaf.is_null() && !p.leaf1.is_null(),
            "block 3 must be cached as a linear leaf"
        );
        assert_eq!(p.terminal_pop, 10);
        let pending = p.pending_pop;

        assert_eq!(slot_value(&mut m, c | 0x30), Some(val(c | 0x30)));
        assert_eq!(slot_value(&mut m, c | 0x35), None);
        assert_eq!(
            slot_value(&mut m, 0x230),
            Some(val(0x230)),
            "get_value_slot served block 2 from the block-3 cache"
        );
        // The last key: its existing slot.
        ins_slot_expect(&mut m, c | 0xA0, val(c | 0xA0), val(c | 0xA0));
        assert_eq!(m.path_mut().pending_pop, pending);
        // Past the last key with spare class capacity: appended in place,
        // 10 -> 11 -> 12 keys, all in the 12-slot class.
        for (i, d) in [0xB0u64, 0xC0].into_iter().enumerate() {
            ins_slot_expect(&mut m, c | d, 0, val(c | d));
            model.insert(c | d, val(c | d));
            assert_eq!(
                m.path_mut().pending_pop,
                pending + i + 1,
                "ins_slot({:#x}) left the warm branch",
                c | d
            );
        }
        assert_eq!(m.path_mut().terminal_pop, 12);
        assert_eq!(slot_value(&mut m, c | 0xC0), Some(val(c | 0xC0)));
        // Before a descent reads the terminal edge's population back.
        m.validate();
        // The fallbacks to a descent: 0xD0 needs the next class (12 -> 16),
        // 0x05 and 0x20 sort below the last key.
        for d in [0xD0u64, 0x05, 0x20] {
            let expect = model.get(&(c | d)).copied().unwrap_or(0);
            ins_slot_expect(&mut m, c | d, expect, val(c | d));
            model.insert(c | d, val(c | d));
            assert_eq!(
                m.path_mut().pending_pop,
                0,
                "ins_slot({:#x}) must descend",
                c | d
            );
        }
        // A removal clears the cache; the slot calls descend again.
        m.insert(c | 0xE0, val(c | 0xE0));
        model.insert(c | 0xE0, val(c | 0xE0));
        assert_eq!(m.path_mut().prefix, c >> 8);
        assert_eq!(m.remove(c | 0x30), model.remove(&(c | 0x30)));
        assert_eq!(m.path_mut().prefix, u64::MAX, "remove must clear the cache");
        assert_eq!(slot_value(&mut m, c | 0x30), None);
        assert_eq!(slot_value(&mut m, c | 0x40), Some(val(c | 0x40)));

        assert_eq!(m.len(), model.len() as u64);
        m.validate();
        for (&k, &v) in &model {
            assert_eq!(m.get(k), Some(v), "get {k:#x}");
        }
    }

    /// Map twin of `set::tests::warm_insert_path_across_a_move`: the cache's
    /// root-slot entry lives in the map, not in a trie node, so a move leaves
    /// it naming memory the map has left, and it is never dereferenced. The
    /// cache is warmed in a helper whose frame then ends, and the map is moved
    /// into a `Box` and later out of it, which frees the box. Flushes then run
    /// with the stale entry recorded — select after the first move, the cache
    /// clear before a cold insert after the second — and population, select
    /// (keys and values) and the validator are checked against a model. Sized
    /// for Miri.
    #[test]
    fn warm_insert_path_across_a_move() {
        use crate::node::Edge;
        fn val(k: u64) -> u64 {
            k.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1
        }
        /// Address of the root edge slot while the root is a tree.
        fn root_slot(m: &ExpanseMap) -> *const Edge {
            match &m.core.root {
                Root::Tree { top } => core::ptr::from_ref(top),
                _ => panic!("root must be a tree"),
            }
        }
        /// The cache's one level-8 entry; every other ancestor must sit at a
        /// level in `2..=7`.
        fn root_entry(p: &crate::mutate_map::InsertPathMap) -> *const Edge {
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
        fn check(m: &ExpanseMap, model: &BTreeMap<u64, u64>) {
            for (n, (&k, &v)) in model.iter().enumerate() {
                assert_eq!(m.by_count(n as u64), Some((k, v)), "by_count({n})");
            }
            assert_eq!(m.by_count(model.len() as u64), None);
            assert_eq!(m.len(), model.len() as u64);
            m.validate();
        }
        /// Inserts `keys`, each of which must take the bypass: it is the only
        /// path that adds to `pending_pop` without flushing it.
        fn insert_warm(
            m: &mut ExpanseMap,
            model: &mut BTreeMap<u64, u64>,
            keys: impl Iterator<Item = u64>,
        ) {
            for k in keys {
                let pending = m.path_mut().pending_pop;
                assert_eq!(m.insert(k, val(k)), None);
                model.insert(k, val(k));
                assert_eq!(
                    m.path_mut().pending_pop,
                    pending + 1,
                    "insert({k:#x}) left the warm path"
                );
            }
        }
        fn warmed() -> (ExpanseMap, BTreeMap<u64, u64>, *const Edge) {
            let mut m = ExpanseMap::new();
            let mut model = BTreeMap::new();
            // Blocks 0 and 1 in full, past ROOT_LEAF_CAP, so the root is a
            // tree; then 32 even digits of block 2, past LEAF1_CAP, which
            // leave the cache on block 2's bitmap leaf.
            // One key under another top byte comes first: a tree whose keys
            // share their top byte is entered below its top node (#1682) and
            // records no root slot, which is the entry this test is about.
            for k in core::iter::once(0xFFu64 << 56)
                .chain(0..0x200u64)
                .chain((0x200..0x240).step_by(2))
            {
                assert_eq!(m.insert(k, val(k)), None);
                model.insert(k, val(k));
            }
            let root = root_slot(&m);
            let p = m.path_mut();
            assert_eq!(p.prefix, 2, "insert must leave the cache on block 2");
            assert!(!p.leaf.is_null(), "block 2 must be cached as a bitmap leaf");
            assert!(
                core::ptr::eq(root_entry(p), root),
                "the level-8 entry is the root slot"
            );
            (m, model, root)
        }

        // The frame that recorded the root slot has ended, and the box moves
        // the map again.
        let (m, mut model, recorded) = warmed();
        let mut m = Box::new(m);
        assert!(!core::ptr::eq(root_slot(&m), recorded));
        assert!(core::ptr::eq(root_entry(m.path_mut()), recorded));
        insert_warm(&mut m, &mut model, (0x201..0x240).step_by(2));
        check(&m, &model);
        assert_eq!(m.path_mut().pending_pop, 0, "select must flush the cache");
        assert!(core::ptr::eq(root_entry(m.path_mut()), recorded));

        // A cold descent records the root slot inside the box; moving the map
        // out frees the box with the entry still naming it.
        for k in (0x300..0x340u64).step_by(2) {
            assert_eq!(m.insert(k, val(k)), None);
            model.insert(k, val(k));
        }
        let recorded = root_slot(&m);
        assert!(core::ptr::eq(root_entry(m.path_mut()), recorded));
        let mut m = {
            let boxed = m;
            *boxed
        };
        assert!(!core::ptr::eq(root_slot(&m), recorded));
        assert!(core::ptr::eq(root_entry(m.path_mut()), recorded));
        insert_warm(&mut m, &mut model, (0x301..0x340).step_by(2));
        // A key of another block descends cold: the cache is flushed, then
        // cleared, first.
        assert_eq!(m.insert(0x400, val(0x400)), None);
        model.insert(0x400, val(0x400));
        assert_eq!(
            m.path_mut().prefix,
            u64::MAX,
            "a cold insert must clear the cache"
        );
        check(&m, &model);
    }

    /// Regression for the fuzz crash `crash-7048e639` (ASan overflow):
    /// a 1-byte-remainder linear leaf with pop 9..=12 has a
    /// cap_class-derived key area of only 12 bytes, which the 16-byte
    /// vectorized search kernel must not be gated into. Exercises every
    /// pop in the formerly-misgated range through get/insert probes.
    #[test]
    fn kb1_leaf_pop_9_to_12_lookups() {
        for pop in 9usize..=12 {
            let mut m = ExpanseMap::new();
            for i in 0..pop as u64 {
                m.insert(i * 3, i + 100);
            }
            for i in 0..pop as u64 {
                assert_eq!(m.get(i * 3), Some(i + 100), "pop={pop} key={}", i * 3);
                assert_eq!(m.get(i * 3 + 1), None, "pop={pop} miss={}", i * 3 + 1);
            }
            assert_eq!(m.get(u64::MAX), None);
        }
    }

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

    #[cfg(miri)]
    const OPS: usize = 250;
    #[cfg(not(miri))]
    const OPS: usize = 6000;

    fn model_run(seed: u64, gen_key: impl Fn(&mut XorShift) -> u64) {
        let mut rng = XorShift(seed);
        let mut map = ExpanseMap::new();
        let mut model = BTreeMap::new();
        for op in 0..OPS {
            let key = gen_key(&mut rng);
            match rng.next() % 4 {
                0 | 3 => {
                    let val = rng.next();
                    assert_eq!(map.insert(key, val), model.insert(key, val), "ins {key:#x}");
                }
                1 => assert_eq!(map.remove(key), model.remove(&key), "rem {key:#x}"),
                _ => assert_eq!(map.get(key), model.get(&key).copied(), "get {key:#x}"),
            }
            assert_eq!(map.len(), model.len() as u64);
            if op % 64 == 0 {
                map.validate();
            }
        }
        map.validate();
        for (&k, &v) in &model {
            assert_eq!(map.get(k), Some(v), "model entry {k:#x}");
        }
        let keys: Vec<u64> = model.keys().copied().collect();
        for k in keys {
            assert_eq!(map.remove(k), model.remove(&k));
        }
        map.validate();
        assert!(map.is_empty());
        assert_eq!(map.mem_used(), 0);
    }

    #[test]
    fn model_sequential() {
        model_run(0x1A, |rng| rng.next() % 4096);
    }

    #[test]
    fn model_random_full_width() {
        model_run(0x2B, |rng| rng.next());
    }

    #[test]
    fn model_clustered() {
        let bases = [
            0u64,
            0xDEAD_BEEF_0000,
            0xFFFF_FFFF_FFFF_FF00,
            0x1234_5678_9ABC_0000,
        ];
        model_run(0x3C, move |rng| {
            let base = bases[(rng.next() % 4) as usize];
            base.wrapping_add(rng.next() % 512)
        });
    }

    #[test]
    fn model_sparse_high_bytes() {
        model_run(0x4D, |rng| (rng.next() % 4096) << 48);
    }

    #[test]
    fn ladder_full_climb_and_descend() {
        // 0..=255 with distinct values: immed → linear map leaf → bitmap
        // map leaf on the way up (no full expanse for maps), every
        // hysteresis step down, values intact throughout.
        let stride = if cfg!(miri) { 32 } else { 1 };
        let mut map = ExpanseMap::new();
        for k in 0u64..=255 {
            assert_eq!(map.insert(k, k * 7 + 1), None);
            if k % stride == 0 {
                map.validate();
            }
        }
        assert_eq!(map.len(), 256);
        for k in 0u64..=255 {
            assert_eq!(map.get(k), Some(k * 7 + 1), "value of {k}");
        }
        // Replacement must preserve structure and return the old value.
        assert_eq!(map.insert(100, 9999), Some(701));
        assert_eq!(map.get(100), Some(9999));
        map.validate();
        for k in (0u64..=255).rev() {
            let expected = if k == 100 { 9999 } else { k * 7 + 1 };
            assert_eq!(map.remove(k), Some(expected), "remove {k}");
            if k % stride == 0 {
                map.validate();
            }
        }
        assert!(map.is_empty());
        assert_eq!(map.mem_used(), 0);
    }

    #[test]
    fn wide_keys_drain_leaf_to_null() {
        // 7-byte remainders have map_immed_max == 1: leaves must drain to
        // null, never to an empty immediate.
        let mut map = ExpanseMap::new();
        let keys: Vec<u64> = (0..40u64)
            .map(|i| i.wrapping_mul(0x0000_FF12_3456_789B) & ((1 << 56) - 1))
            .collect();
        for (i, &k) in keys.iter().enumerate() {
            assert_eq!(map.insert(k, i as u64), None);
        }
        map.validate();
        for (i, &k) in keys.iter().enumerate() {
            assert_eq!(map.remove(k), Some(i as u64));
        }
        map.validate();
        assert!(map.is_empty());
        assert_eq!(map.mem_used(), 0);
    }

    #[test]
    fn wide_fanout_reaches_uncompressed_branch() {
        let mut map = ExpanseMap::new();
        for hi in 0u64..256 {
            for lo in 0u64..16 {
                let k = (hi << 8) | lo;
                assert_eq!(map.insert(k, !k), None);
            }
        }
        map.validate();
        assert_eq!(map.len(), 4096);
        for hi in 8u64..256 {
            for lo in 0u64..16 {
                let k = (hi << 8) | lo;
                assert_eq!(map.remove(k), Some(!k));
            }
            if hi % 64 == 0 {
                map.validate();
            }
        }
        map.validate();
        assert_eq!(map.len(), 8 * 16);
        map.clear();
        assert_eq!(map.mem_used(), 0);
    }

    fn nav_differential(map: &ExpanseMap, model: &BTreeMap<u64, u64>, probes: &[u64]) {
        let pair = |o: Option<(&u64, &u64)>| o.map(|(k, v)| (*k, *v));
        assert_eq!(map.first(), pair(model.first_key_value()));
        assert_eq!(map.last(), pair(model.last_key_value()));
        assert!(
            map.iter().eq(model.iter().map(|(k, v)| (*k, *v))),
            "iterator order/values"
        );
        for &k in probes {
            assert_eq!(
                map.next_at_or_after(k),
                pair(model.range(k..).next()),
                "next>={k:#x}"
            );
            assert_eq!(
                map.prev_at_or_before(k),
                pair(model.range(..=k).next_back()),
                "prev<={k:#x}"
            );
            if k < u64::MAX {
                assert_eq!(map.next_after(k), pair(model.range(k + 1..).next()));
            }
            if k > 0 {
                assert_eq!(map.prev_before(k), pair(model.range(..k).next_back()));
            }
            assert_eq!(map.count_below(k), model.range(..k).count() as u64);
        }
        for n in 0..model.len().min(64) as u64 {
            assert_eq!(map.by_count(n), pair(model.iter().nth(n as usize)));
        }
        assert_eq!(map.by_count(model.len() as u64), None);
        for pr in probes.chunks(2) {
            if let [a, b] = pr {
                let (a, b) = (*a.min(b), *a.max(b));
                assert_eq!(map.count_range(a..=b), model.range(a..=b).count() as u64);
            }
        }
    }

    #[test]
    fn navigation_matches_model() {
        let n_rand = if cfg!(miri) { 30 } else { 1500 };
        let mut rng = XorShift(0x5EED_BA5E_D00D_F00D);
        let mut map = ExpanseMap::new();
        let mut model = BTreeMap::new();
        for k in 0u64..=255 {
            map.insert(k, !k);
            model.insert(k, !k);
        }
        for _ in 0..n_rand {
            let k = match rng.next() % 3 {
                0 => rng.next(),
                1 => 0x77_0000_0000 + (rng.next() % 300),
                _ => (rng.next() % 2048) << 48,
            };
            let v = rng.next();
            map.insert(k, v);
            model.insert(k, v);
        }
        for k in [0u64, u64::MAX] {
            map.insert(k, k ^ 0x5A5A);
            model.insert(k, k ^ 0x5A5A);
        }
        map.validate();
        let mut probes: Vec<u64> = if cfg!(miri) {
            model.keys().copied().step_by(16).collect()
        } else {
            model.keys().copied().collect()
        };
        for &k in model.keys().take(if cfg!(miri) { 10 } else { 200 }) {
            probes.push(k.wrapping_add(1));
            probes.push(k.wrapping_sub(1));
        }
        for _ in 0..if cfg!(miri) { 10 } else { 400 } {
            probes.push(rng.next());
        }
        nav_differential(&map, &model, &probes);
        map.clear();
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
        // Each population inserted key by key, and built by the bulk builder.
        let builds = count_form_populations().into_iter().flat_map(|keys| {
            let mut map = ExpanseMap::new();
            for &k in &keys {
                map.insert(k, !k);
            }
            let built = ExpanseMap::from_sorted_iter(keys.iter().map(|&k| (k, !k)));
            [(keys.clone(), map), (keys, built)]
        });
        for (keys, mut map) in builds {
            map.validate();
            let c = map.stats().node_counts;
            seen.immed += c.immed;
            seen.leaf_linear += c.leaf_linear;
            seen.leaf_bitmap += c.leaf_bitmap;
            seen.branch_l3 += c.branch_l3;
            seen.branch_l7 += c.branch_l7;
            seen.branch_b += c.branch_b;
            seen.branch_u += c.branch_u;
            let probes = count_probes(&keys);
            let rank = |k: u64| keys.partition_point(|&x| x < k) as u64;
            for &a in &probes {
                assert_eq!(map.count_below(a), rank(a), "rank {a:#x}");
                for &b in &probes {
                    let want = if a > b {
                        0
                    } else {
                        keys.partition_point(|&x| x <= b) as u64 - rank(a)
                    };
                    assert_eq!(map.count_range(a..=b), want, "count {a:#x}..={b:#x}");
                }
            }
            assert_eq!(map.count_range(0..=u64::MAX), keys.len() as u64);
            map.clear();
        }
        // Every form the engine builds for a map was counted through.
        for (name, n) in [
            ("immed", seen.immed),
            ("leaf_linear", seen.leaf_linear),
            ("leaf_bitmap", seen.leaf_bitmap),
            ("branch_l3", seen.branch_l3),
            ("branch_l7", seen.branch_l7),
            ("branch_b", seen.branch_b),
            ("branch_u", seen.branch_u),
        ] {
            assert!(n > 0, "no {name} node in the count populations");
        }
    }

    #[test]
    fn navigation_root_leaf_and_empty() {
        let map = ExpanseMap::new();
        assert_eq!(map.first(), None);
        assert_eq!(map.by_count(0), None);
        assert_eq!(map.count_range(0..=u64::MAX), 0);
        assert!(map.iter().next().is_none());

        let mut map = ExpanseMap::new();
        let mut model = BTreeMap::new();
        for (i, k) in [5u64, 100, 7, 0, u64::MAX, 1 << 40].into_iter().enumerate() {
            map.insert(k, i as u64 * 11);
            model.insert(k, i as u64 * 11);
        }
        let probes: Vec<u64> = (0..64u64).map(|i| i * 0x0404_0404_0404).collect();
        nav_differential(&map, &model, &probes);
    }

    #[test]
    fn value_slots_are_writable_and_stable_between_mutations() {
        // Covers get::locate_slot under Miri: slots over every terminal
        // form (immediates single/multi, linear leaves, bitmap leaves,
        // root leaf), written through and read back via the public API.
        let mut map = ExpanseMap::new();
        // Root-leaf state.
        map.insert(3, 30);
        map.insert(9, 90);
        let slot = map.get_value_slot(9).unwrap();
        // SAFETY: slot valid until the next mutation; none intervenes.
        unsafe { slot.as_ptr().write(91) };
        assert_eq!(map.get(9), Some(91));
        assert!(map.get_value_slot(4).is_none());

        // Tree state across the ladder: dense byte run (bitmap leaf),
        // clustered (leaves), sparse-high (immediates down deep chains).
        // Miri interprets every walk; keep the corpus small there.
        let (dense, clustered, sparse) = if cfg!(miri) {
            (64, 64, 16)
        } else {
            (256, 640, 64)
        };
        let mut keys = Vec::new();
        for k in 0u64..dense {
            map.insert(k, k + 1);
            keys.push(k);
        }
        for k in (0u64..clustered).map(|i| 0x30_0000 + i * 3) {
            map.insert(k, k + 1);
            keys.push(k);
        }
        for k in (1u64..sparse).map(|i| i << 52) {
            map.insert(k, k + 1);
            keys.push(k);
        }
        for &k in &keys {
            let slot = map.get_value_slot(k).expect("present key has a slot");
            // SAFETY: valid slot; read then write before any mutation.
            unsafe {
                assert_eq!(*slot.as_ptr(), k + 1, "slot reads the value {k:#x}");
                slot.as_ptr().write(!k);
            }
        }
        for &k in &keys {
            assert_eq!(map.get(k), Some(!k), "written value visible {k:#x}");
        }
        map.validate();
        map.clear();
        assert_eq!(map.mem_used(), 0);
    }

    #[test]
    fn model_prefix_runs() {
        model_run(0x6F, |rng| {
            let base = rng.next() & !0xFF;
            base | (rng.next() % 256)
        });
    }

    #[test]
    fn narrow_pointer_lifecycle_with_values() {
        let mut map = ExpanseMap::new();
        let mut model = BTreeMap::new();
        let base = 0x1122_3344_5566_0000u64;
        for i in 0..256u64 {
            assert_eq!(map.insert(base | i, i * 3 + 1), None);
            model.insert(base | i, i * 3 + 1);
        }
        map.validate();
        assert!(
            map.mem_used() <= 2600,
            "cluster should collapse to one skip edge + values, used {}",
            map.mem_used()
        );
        for i in 0..256u64 {
            assert_eq!(map.get(base | i), Some(i * 3 + 1), "value {i}");
        }
        assert_eq!(map.get(base ^ (1 << 32)), None);
        assert_eq!(map.count_range(base..=base | 0xFF), 256);
        assert_eq!(map.by_count(7), Some((base | 7, 22)));

        // Value slots must locate through the narrow pointer too.
        let slot = map.get_value_slot(base | 9).unwrap();
        // SAFETY: slot valid until the next mutation.
        unsafe { slot.as_ptr().write(9999) };
        model.insert(base | 9, 9999);
        assert_eq!(map.get(base | 9), Some(9999));

        // Divergence splits, then drain through the conversions.
        for div in [1u64 << 16, 1 << 32, 1 << 48] {
            let k = base ^ div;
            assert_eq!(map.insert(k, !k), None, "diverging insert {k:#x}");
            model.insert(k, !k);
            map.validate();
        }
        assert!(map.iter().eq(model.iter().map(|(k, v)| (*k, *v))));
        for i in (1..256u64).rev() {
            assert_eq!(map.remove(base | i), model.remove(&(base | i)), "rm {i}");
            if i % 32 == 0 {
                map.validate();
            }
        }
        assert!(map.iter().eq(model.iter().map(|(k, v)| (*k, *v))));
        map.clear();
        assert_eq!(map.mem_used(), 0);
    }

    #[test]
    fn branch_skip_clusters() {
        // Map mirror of the set-flavor cluster test: divergence-level
        // branch placement, navigation, slots, and drain through the
        // downgrade ladder — all across a skipping branch.
        let mut map = ExpanseMap::new();
        let mut model = BTreeMap::new();
        let bases = [0x1122_3344_5566_0000u64, 0x99AA_BBCC_DDEE_0000u64];
        let count = if cfg!(miri) { 64u64 } else { 512u64 };
        for &base in &bases {
            for i in 0..count {
                assert_eq!(map.insert(base | i, !(base | i)), None);
                model.insert(base | i, !(base | i));
            }
            map.validate();
        }
        // Values dominate map memory (8 bytes/key); the skip keeps the
        // structural overhead to one branch + two bitmap leaves per
        // cluster instead of a per-level chain.
        let per_key = map.mem_used() as f64 / model.len() as f64;
        assert!(
            per_key <= 14.0,
            "structural overhead should collapse, {per_key:.2} B/key"
        );
        assert!(map.iter().eq(model.iter().map(|(k, v)| (*k, *v))));
        assert_eq!(
            map.next_at_or_after(bases[0] | count),
            Some((bases[1], !bases[1]))
        );
        assert_eq!(
            map.prev_before(bases[1]),
            Some((bases[0] | (count - 1), !(bases[0] | (count - 1))))
        );
        assert_eq!(map.count_range(bases[0]..=bases[0] | (count - 1)), count);
        // Value slots resolve through the skipping branch.
        let slot = map.get_value_slot(bases[0] | (count / 2)).unwrap();
        // SAFETY: slot valid until next mutation.
        unsafe { slot.as_ptr().write(42) };
        assert_eq!(map.get(bases[0] | (count / 2)), Some(42));
        model.insert(bases[0] | (count / 2), 42);
        // Diverge inside the skipped span, then drain one cluster.
        let split = bases[0] ^ (0x31 << 24);
        assert_eq!(map.insert(split, 7), None);
        model.insert(split, 7);
        map.validate();
        for i in (0..count).rev() {
            assert_eq!(map.remove(bases[0] | i), model.remove(&(bases[0] | i)));
            if i % 16 == 0 {
                map.validate();
                assert!(map.iter().eq(model.iter().map(|(k, v)| (*k, *v))));
            }
        }
        map.clear();
        assert_eq!(map.mem_used(), 0);
    }

    #[test]
    fn root_condenses_and_regrows() {
        let mut map = ExpanseMap::new();
        let mut model = BTreeMap::new();
        for k in 0u64..120 {
            map.insert(k << 24, !k);
            model.insert(k << 24, !k);
        }
        let stride = if cfg!(miri) { 10 } else { 1 };
        for k in (20u64..120).rev() {
            assert_eq!(map.remove(k << 24), model.remove(&(k << 24)), "rm {k}");
            if k % stride == 0 {
                map.validate();
                assert!(map.iter().eq(model.iter().map(|(k, v)| (*k, *v))), "at {k}");
            }
        }
        // Values survive condensation; slots still work.
        let slot = map.get_value_slot(5 << 24).unwrap();
        // SAFETY: slot valid until next mutation.
        unsafe { slot.as_ptr().write(777) };
        assert_eq!(map.get(5 << 24), Some(777));
        for k in 300u64..360 {
            map.insert(k << 40, k);
            model.insert(k << 40, k);
        }
        model.insert(5 << 24, 777);
        map.validate();
        assert!(map.iter().eq(model.iter().map(|(k, v)| (*k, *v))));
        map.clear();
        assert_eq!(map.mem_used(), 0);
    }

    #[test]
    #[should_panic(expected = "branch pop0 disagrees with subtree")]
    fn negative_control_validator_must_fire() {
        let mut map = ExpanseMap::new();
        for k in 0u64..200 {
            map.insert(k * 977, k);
        }
        // Hinted (#1682): `ptr` is the top node.
        let Root::Leaf { ptr, pop: 0 } = map.core.root else {
            panic!("expected a hinted tree root");
        };
        let top = Root::hint_top(ptr);
        // SAFETY: the top is a live BranchL3 (one distinct top digit in
        // this key set); we only rewrite the first child edge's aux bytes.
        unsafe {
            let b = &mut *top.node_ptr().cast::<crate::node::BranchL3>();
            let child = &mut b.edges[0];
            let pop0 = child.pop0(7);
            child.set_pop0(7, pop0 + 1);
        }
        map.validate();
    }

    #[test]
    fn test_deferred_ancestor_pop_clustered_and_boundary_flush() {
        let mut map = ExpanseMap::new();
        for cluster in 0..10u64 {
            let prefix = (cluster + 1) << 16;
            for i in 0..200u64 {
                assert_eq!(map.insert(prefix | i, i * 10), None);
            }
        }
        assert_eq!(map.len(), 2000);
        for cluster in 0..10u64 {
            let prefix = (cluster + 1) << 16;
            for i in 0..200u64 {
                assert_eq!(map.get(prefix | i), Some(i * 10));
            }
        }
        map.validate();
        assert_eq!(map.len(), 2000);
    }

    #[test]
    fn test_sequential_linear_leaf_cursor_bypass_and_upgrade() {
        let mut map = ExpanseMap::new();
        for i in 0..1000u64 {
            assert_eq!(map.insert(i, i * 3), None);
            assert_eq!(map.get(i), Some(i * 3));
            assert_eq!(map.len(), i + 1);
        }
        map.validate();
        for i in 0..1000u64 {
            assert_eq!(map.get(i), Some(i * 3));
        }
        for i in 0..1000u64 {
            assert_eq!(map.remove(i), Some(i * 3));
            assert_eq!(map.get(i), None);
        }
        map.validate();
        assert!(map.is_empty());
        assert_eq!(map.mem_used(), 0);
    }

    #[test]
    fn test_from_iterator_and_extend() {
        let entries: Vec<(u64, u64)> = (0..500u64).map(|i| (i * 7, i * 13)).collect();
        let map: ExpanseMap = entries.iter().copied().collect();
        assert_eq!(map.len(), 500);
        map.validate();
        for &(k, v) in &entries {
            assert_eq!(map.get(k), Some(v));
        }

        let mut extended = ExpanseMap::new();
        extended.extend(entries.iter().copied());
        assert_eq!(extended.len(), 500);
        extended.validate();
        for &(k, v) in &entries {
            assert_eq!(extended.get(k), Some(v));
        }
    }

    #[test]
    #[allow(clippy::reversed_empty_ranges)]
    fn test_map_range_cursor_parity_with_btreemap() {
        use std::collections::BTreeMap;
        let mut expanse = ExpanseMap::new();
        let mut btree = BTreeMap::new();

        // 1. Root leaf population (small)
        for i in [10u64, 25, 30, 42, 50, 75, 99, 120] {
            expanse.insert(i, i * 2);
            btree.insert(i, i * 2);
        }

        let queries = [
            0..=0,
            0..=10,
            10..=10,
            11..=24,
            25..=50,
            50..=120,
            100..=200,
            150..=200,
            0..=u64::MAX,
            50..=10, // inverted range
        ];

        for r in &queries {
            let exp_res: Vec<_> = expanse.range(r.clone()).collect();
            let bt_res: Vec<_> = if r.start() <= r.end() {
                btree.range(r.clone()).map(|(&k, &v)| (k, v)).collect()
            } else {
                vec![]
            };
            assert_eq!(exp_res, bt_res, "Root leaf range mismatch for {:?}", r);
        }

        // 2. Large multi-level trie population across multiple key distributions
        let mut large_exp = ExpanseMap::new();
        let mut large_bt = BTreeMap::new();

        // Dense cluster 1
        for i in 1000..2000u64 {
            large_exp.insert(i, i ^ 0xAA);
            large_bt.insert(i, i ^ 0xAA);
        }
        // Sparse cluster 2
        for i in (100_000..200_000u64).step_by(128) {
            large_exp.insert(i, i ^ 0xBB);
            large_bt.insert(i, i ^ 0xBB);
        }
        // Wide 64-bit keys
        for i in 0..500u64 {
            let k = (i + 1).wrapping_mul(0x0102_0304_0506_0708);
            large_exp.insert(k, i);
            large_bt.insert(k, i);
        }

        let trie_queries = [
            0..=500,
            1000..=1050,
            1500..=2500,
            99_000..=150_000,
            150_000..=250_000,
            0x0102_0304_0506_0708..=0x0502_0304_0506_0708,
            0..=u64::MAX,
            u64::MAX..=u64::MAX,
            2000..=1000,
        ];

        for r in &trie_queries {
            let exp_res: Vec<_> = large_exp.range(r.clone()).collect();
            let bt_res: Vec<_> = if r.start() <= r.end() {
                large_bt.range(r.clone()).map(|(&k, &v)| (k, v)).collect()
            } else {
                vec![]
            };
            assert_eq!(exp_res, bt_res, "Large trie range mismatch for {:?}", r);
        }
    }

    #[test]
    fn test_get_batch_against_single_get() {
        let mut map = ExpanseMap::new();
        let mut all_keys = Vec::new();

        // 1. Empty map batch test
        let mut out = [Some(999); 8];
        map.get_batch(&[1, 2, 3, 4, 5, 6, 7, 8], &mut out);
        assert_eq!(out, [None; 8]);

        // 2. Populate diverse keys: sequential, sparse, wide 64-bit
        for i in 0..10_000u64 {
            let k = if i % 3 == 0 {
                i
            } else if i % 3 == 1 {
                i * 1000
            } else {
                i.wrapping_mul(0x1122_3344_5566_7788)
            };
            let v = k ^ 0xDEAD_BEEF;
            map.insert(k, v);
            all_keys.push(k);
        }

        // Test various batch sizes: 0, 1, 7, 8, 9, 16, 100, full
        let test_batch_sizes = [0, 1, 2, 7, 8, 9, 15, 16, 64, 100, 1000];
        for &size in &test_batch_sizes {
            if size > all_keys.len() {
                continue;
            }
            let query_keys: Vec<u64> = all_keys[..size]
                .iter()
                .enumerate()
                .map(|(idx, &k)| if idx % 4 == 0 { k + 1 } else { k })
                .collect();

            let mut batch_out = vec![None; size];
            map.get_batch(&query_keys, &mut batch_out);

            let mut values_out = vec![0u64; size];
            let mut found_out = vec![false; size];
            let found_count =
                map.get_batch_into(&query_keys, &mut values_out, Some(&mut found_out));

            let mut expected_found = 0;
            for (idx, &k) in query_keys.iter().enumerate() {
                let single = map.get(k);
                assert_eq!(batch_out[idx], single, "Mismatch for key {}", k);
                assert_eq!(found_out[idx], single.is_some());
                if let Some(val) = single {
                    assert_eq!(values_out[idx], val);
                    expected_found += 1;
                }
            }
            assert_eq!(found_count, expected_found);
        }
    }

    /// Deterministic xorshift64, so a profile is reproducible across hosts.
    fn xs64(state: &mut u64) -> u64 {
        let mut x = *state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *state = x;
        x
    }

    /// `get_batch` must agree with `get` at every interleave width, not only
    /// the shipping one: the width is a tuning knob and a knob that can
    /// change an answer is not a tuning knob.
    #[test]
    fn batch_width_parity_with_single_get() {
        let mut st = 0x243F_6A88_85A3_08D3u64;
        let mut map = ExpanseMap::new();
        let mut present = Vec::new();
        for _ in 0..40_000 {
            let k = xs64(&mut st);
            map.insert(k, k ^ 0x5DEE_CE66);
            present.push(k);
        }
        // Half hits, half misses, interleaved so no width sees a uniform run.
        let mut probes = Vec::new();
        for (i, &k) in present.iter().take(4_000).enumerate() {
            probes.push(k);
            probes.push(k.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | (i as u64 & 1));
        }
        let expect: Vec<Option<u64>> = probes.iter().map(|&k| map.get(k)).collect();

        macro_rules! check {
            ($($w:literal),*) => {$({
                let mut out = vec![Some(0); probes.len()];
                map.get_batch_width::<$w>(&probes, &mut out);
                assert_eq!(out, expect, "map get_batch_width::<{}> disagrees with get", $w);
                // Short slices exercise the priming and drain paths, where the
                // driver runs below its nominal width.
                for len in [0usize, 1, 2, 3, $w - 1, $w, $w + 1, 2 * $w + 3] {
                    let len = len.min(probes.len());
                    let mut short = vec![Some(0); len];
                    map.get_batch_width::<$w>(&probes[..len], &mut short);
                    assert_eq!(short[..], expect[..len], "len {} at width {}", len, $w);
                }
            })*};
        }
        check!(1, 2, 3, 4, 5, 8, 12, 16, 24, 32, 64);
    }

    /// The same parity requirement for the set flavor.
    #[test]
    fn batch_width_parity_with_single_contains() {
        use crate::set::ExpanseSet;
        let mut st = 0x13198A2E_03707344u64;
        let mut set = ExpanseSet::new();
        let mut present = Vec::new();
        for _ in 0..40_000 {
            let k = xs64(&mut st);
            set.insert(k);
            present.push(k);
        }
        let mut probes = Vec::new();
        for (i, &k) in present.iter().take(4_000).enumerate() {
            probes.push(k);
            probes.push(k.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | (i as u64 & 1));
        }
        let expect: Vec<bool> = probes.iter().map(|&k| set.contains(k)).collect();
        let expect_count = expect.iter().filter(|&&b| b).count();

        macro_rules! check {
            ($($w:literal),*) => {$({
                let mut out = vec![false; probes.len()];
                let n = set.contains_batch_width::<$w>(&probes, &mut out);
                assert_eq!(out, expect, "set contains_batch_width::<{}> disagrees", $w);
                assert_eq!(n, expect_count);
            })*};
        }
        check!(1, 2, 3, 4, 5, 8, 12, 16, 24, 32, 64);
    }

    /// Measures the quantity the batched path exists to raise: how many
    /// independent descents are in flight at once.
    ///
    /// This is arithmetic over the trie's own chain lengths — deterministic,
    /// machine-independent, and free of any timing — so it can be checked
    /// here rather than on a quiet host. What it does **not** establish is
    /// that lanes in flight convert into wall clock: a lane step is a
    /// dependent node load, but only the ones that miss to DRAM cost the
    /// latency this is meant to overlap, and the conversion is bounded above
    /// by the core's outstanding-miss budget. That measurement is
    /// `benches/batch_lookup.rs` on the reference host.
    ///
    /// The assertion is the ordering the driver was changed for: refilling a
    /// retired lane from the key stream holds the width, where running fixed
    /// chunks to completion lets it decay to the chunk's deepest lane.
    #[test]
    fn batch_lane_occupancy_profile() {
        lane_occupancy_profile(100_000, 10_000);
    }

    /// The same instrument at the population `benches/compare.rs`'s
    /// cold-DRAM arm uses, where the trie is deep enough and the working set
    /// far enough past the LLC for the chain length to be the one the
    /// batched path is trying to overlap. Ignored by default: building 4M
    /// keys is not a unit test.
    ///
    /// `cargo test -p expanse-trie --release --lib lane_occupancy_cold_dram -- --ignored --nocapture`
    #[test]
    #[ignore = "4M-key population; run explicitly in release"]
    fn batch_lane_occupancy_profile_cold_dram() {
        lane_occupancy_profile(4_000_000, 100_000);
    }

    fn lane_occupancy_profile(pop: usize, probe_pairs: usize) {
        let mut st = 0xA409_3822_299F_31D0u64;
        let mut map = ExpanseMap::new();
        let mut present = Vec::new();
        for _ in 0..pop {
            let k = xs64(&mut st);
            map.insert(k, !k);
            present.push(k);
        }
        // 50% hit / 50% miss, the realistic read mix AGENTS.md §8.6 asks for.
        let mut probes = Vec::new();
        for i in 0..probe_pairs {
            probes.push(present[i * 7 % present.len()]);
            probes.push(xs64(&mut st));
        }

        let Root::Tree { top, .. } = &map.core.root else {
            panic!("100k random keys must build a tree root");
        };
        let depths: Vec<u32> = probes
            .iter()
            // SAFETY: `top` roots a live tree covering 8 undecoded key bytes.
            .map(|&k| unsafe { crate::get::descent_steps_map(top, k, 8) })
            .collect();
        let total_steps: u64 = depths.iter().map(|&d| d as u64).sum();

        // The #294 policy: fixed groups, each run to completion.
        fn chunked(depths: &[u32], w: usize) -> f64 {
            let mut sweeps = 0u64;
            let mut steps = 0u64;
            for c in depths.chunks(w) {
                sweeps += u64::from(*c.iter().max().unwrap());
                steps += c.iter().map(|&d| u64::from(d)).sum::<u64>();
            }
            steps as f64 / sweeps as f64
        }

        // This driver: a retired lane takes the next key immediately.
        fn streaming(depths: &[u32], w: usize) -> f64 {
            let mut lanes: Vec<u32> = Vec::with_capacity(w);
            let mut next = 0usize;
            while lanes.len() < w && next < depths.len() {
                lanes.push(depths[next]);
                next += 1;
            }
            let (mut sweeps, mut steps) = (0u64, 0u64);
            while !lanes.is_empty() {
                sweeps += 1;
                let mut i = 0;
                while i < lanes.len() {
                    lanes[i] -= 1;
                    steps += 1;
                    if lanes[i] == 0 {
                        if next < depths.len() {
                            lanes[i] = depths[next];
                            next += 1;
                            i += 1;
                        } else {
                            let last = lanes.pop().expect("non-empty");
                            if i < lanes.len() {
                                lanes[i] = last;
                            }
                        }
                    } else {
                        i += 1;
                    }
                }
            }
            steps as f64 / sweeps as f64
        }

        let mean_depth = total_steps as f64 / depths.len() as f64;
        let mut hist = [0usize; 16];
        for &d in &depths {
            hist[(d as usize).min(15)] += 1;
        }
        std::println!(
            "batch lane occupancy: pop {}, {} probes, mean chain length {:.2} levels",
            present.len(),
            depths.len(),
            mean_depth
        );
        std::println!(
            "  chain-length histogram: {:?}",
            hist.iter()
                .enumerate()
                .filter(|&(_, &c)| c > 0)
                .map(|(d, &c)| (d, c))
                .collect::<Vec<_>>()
        );
        std::println!("  W  chunked(#294)  streaming(this)  of W");
        for &w in &[1usize, 2, 4, 8, 12, 16, 24, 32] {
            let c = chunked(&depths, w);
            let s = streaming(&depths, w);
            std::println!(
                "{:3}  {:12.2}  {:15.2}  {:5.1}%",
                w,
                c,
                s,
                100.0 * s / w as f64
            );
            assert!(s >= c - 1e-9, "width {w}: streaming {s} below chunked {c}");
            assert!(s <= w as f64 + 1e-9, "width {w}: streaming {s} above W");
            if w > 1 {
                // A width that does not actually hold its lanes is a width in
                // name only; this is the property the refill exists for.
                assert!(s > 0.98 * w as f64, "width {w}: streaming held only {s}");
            }
        }
    }
}
