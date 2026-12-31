//! Concurrent single-writer/many-reader wrappers for the 32-bit engine
//! ([`SyncExpanseMap32`], [`SyncExpanseSet32`]).
//!
//! Built for microcontroller-class targets: the whole protocol uses only
//! atomic **load/store and fences** — no compare-and-swap, no
//! read-modify-write, no locks — so it compiles and runs on targets
//! without the RISC-V A extension (`riscv32imc-unknown-none-elf`, the
//! ESP32-C2/C3). Reclamation is deferred into a fixed pending list and
//! drained at quiescent points; the arena is fixed-capacity so its
//! backing storage never moves under a reader.
//!
//! # Structure of the protocol
//!
//! - **Writer exclusion is by construction, not by lock.** [`Sync32::split`]
//!   takes `&mut self` and returns exactly one non-clonable [`Writer32`];
//!   the borrow checker guarantees no second writer can exist. There is no
//!   mutex anywhere in this module.
//! - **Reads are optimistic lock coupling** (Leis, Scheibner, Kemper &
//!   Neumann, "The ART of Practical Synchronization", DaMoN 2016) at tree
//!   granularity: the writer brackets each mutation with a seqlock
//!   ([`crate::occ32::SeqVersion32`]); a reader samples the version, walks
//!   racily, and validates after every racily-loaded pointer **before**
//!   dereferencing it, and again before trusting any result. The protocol
//!   is **blocking**, not lock-free — a reader concurrent with an open
//!   bracket reports [`Busy`] instead of spinning (see below).
//! - **Reclamation is quiescent-state-based with a per-reader walk
//!   counter**: freed nodes park in a fixed pending list. Each reader owns
//!   a padded counter it alone writes (odd while inside a walk, even
//!   outside — two plain stores per walk, never a shared counter, no
//!   read-modify-write). The writer frees a parked node once every reader
//!   has either been observed outside a walk since the node was retired or
//!   has *passed through* a quiescent state since — its counter changed —
//!   so the grace period is bounded by the longest single walk rather than
//!   by catching every reader idle at one sampled instant (#594). When
//!   every reader is outside at the moment of the check, everything
//!   pending is freed at once, which is the common case at low reader
//!   density.
//!
//! # Interrupt-handler contract
//!
//! On a single-core part, a reader that spins waiting for a writer's
//! bracket to close can never make progress if it preempted that writer —
//! there is no scheduler to run the writer, so the version word stays odd
//! forever. Every read on this surface is therefore **single-attempt and
//! bounded**: [`Reader32::try_get`]/[`Reader32::try_contains`] return
//! [`Busy`] instead of waiting, and the caller decides — an interrupt
//! handler surfaces the miss and retries on its next invocation; a main
//! loop may simply call again. Reader methods take `&mut self`, so one
//! [`Reader32`] cannot be shared between a main loop and the interrupt
//! handler that preempts it — take one reader per execution context from
//! the [`ReaderPool32`].
//!
//! # Bounded memory, declared trade
//!
//! [`Sync32::with_capacity`] pre-reserves `node_cap` arena slots and a
//! pending list, and never allocates node storage again: mutations past
//! capacity return [`WriteError::ArenaFull`] and mutations that would
//! overflow the pending list while readers are stalled return
//! [`WriteError::ReclaimBacklog`]. This is rigid preallocation — a
//! deliberate departure from the §2.1 expanse-proportional memory
//! invariant, confined to this opt-in surface where a bounded-memory
//! telemetry table is the point. The single-threaded `ExpanseMap32` /
//! `ExpanseSet32` are untouched. (Structural conversions still use
//! transient scratch allocations internally, exactly as the
//! single-threaded engine does; the writer replaces each leaf it edits
//! (#1187), and the fixed arena bounds *retained* memory.)
//!
//! # No batched removal on the writer
//!
//! `ExpanseMap32::remove_range` / `ExpanseSet32::remove_range` (#578) are
//! deliberately not mirrored on [`Writer32`]: one call can retire a node
//! per touched leaf and reallocate every class-shrunk one, so its
//! allocation demand is bounded by the range's population, not by
//! [`MUTATION_HEADROOM`], and the `ensure_headroom` contract that makes a
//! refused mutation leave the tree untouched would not hold. Evict from
//! a writer with per-key `try_remove` calls, each individually
//! refusable.
//!
//! # Memory-model caveat
//!
//! Readers walk tree memory the writer may be mutating; the racy loads
//! are validated before use per the seqlock pattern (Boehm, "Can seqlocks
//! get along with programming language memory models?", MSPC 2012). A
//! reader never borrows the container: it loads the root edge and the
//! length the writer publishes as atomic words inside its bracket, and
//! resolves node handles through the arena's published slot table
//! (`trie32::PubSlot`), whose kind, address and length words the writer
//! stores on every allocation and free. Branch nodes are read and edited
//! through raw pointers only: the fields a walk loads (digits, the live
//! count, edges, the bitmap and each bitmap branch's subarray address and
//! length) are loaded and stored as atomic words of the same size on both
//! sides (`trie32::word`), and the branch owner has no `DerefMut`, so the
//! writer cannot form `&mut` to a published branch. The writer runs the
//! shared instantiation of the engine's walks (`insert_shared`,
//! `remove_shared`); the plain containers keep their plain stores. Leaves
//! are edited in place in that instantiation (#1233). A linear leaf is an
//! alignment-4 allocation (`trie32::LeafBytes`): an insert or removal inside
//! its capacity class shifts its values word by word and rewrites the whole
//! words its packed keys cover, each as one atomic word store, a value
//! overwrite is one atomic word store, and only a capacity-class crossing
//! builds a new leaf and retires the old one. Readers reach a linear leaf
//! through `trie32::LeafView`, atomic word loads bounded by the published
//! length, never a reference. For bitmap leaves the bitmap is stored
//! and loaded as `u32` word pairs, a map bitmap leaf's value subarrays are
//! raw-owned (`trie32::SubVals`: atomic address and length words, no `Box`
//! over a published subarray) and shift value by value through atomic word
//! stores inside their capacity class, and a class crossing publishes the
//! new subarray (length, then address) and retires the old one. Readers
//! reach a bitmap leaf only through its published address and those word
//! loads, and validate a subarray's address and length before indexing it.
//! An overwrite with the value the key already holds opens no bracket at
//! all. The Miri census runs the
//! threaded workloads (`sync32::map_reader_writer`,
//! `sync32::set_reader_writer`, `sync32::map_branch_reader_writer`, the
//! bitmap-leaf workloads including `sync32::map_bitmap_resize_reader_writer`
//! in
//! `.github/miri-ub-sites.json`) and records them clean. The 64-bit `sync`
//! module makes the same guarantee by other means (its shared accesses are
//! atomic words and its writers use raw
//! pointers). The reclamation-fence
//! construction (reader: store the odd counter then `SeqCst` fence then
//! sample; writer: mutate/unlink, close bracket, `SeqCst` fence, then
//! load the counters) mirrors the store-buffer pairing the 64-bit `occ`
//! module model-checked with loom: if the writer's snapshot misses a
//! reader's pin store, that reader's subsequent sample is fence-ordered
//! after the writer's bracket close, so it walks the post-unlink tree and
//! cannot reach a pending allocation. The grace-period step rests on the
//! same total order of `SeqCst` fences: the writer frees a node parked
//! before snapshot fence `F1` once a later check fence `F2` observes every
//! reader either even at `F1` or with a counter different from its `F1`
//! value. A reader whose counter changed left the walk it was in at `F1`;
//! any walk it started afterwards began with a pin store and fence that
//! cannot precede `F1` in the fence order (or the snapshot would have read
//! the later counter), so that walk sampled the version after the unlink
//! and the bracket close, and cannot reach the node either.
//!
//! In-place mutation remains on branch subarrays: a bitmap branch's
//! rank-ordered subarray is allocated at `cap_class` of its population
//! (#615), so a growth or shrink inside the class shifts its entries, as
//! atomic words, rather than replacing it. A validated reader may therefore
//! observe a mid-shift subarray, or read one of the trailing spare slots.
//! That is safe under the same argument as every other racy load here: the
//! spare slots always hold initialised filler (a null `Edge32`), so nothing
//! uninitialised is ever observable; every content-derived index on the
//! validated walks is bounds-checked against the live allocation; and the
//! version seal rejects any read that overlapped a write bracket before its
//! result can escape — including one that resolved a child edge out of a
//! spare slot, since only a concurrent mutation can put a rank there. The
//! single-threaded containers keep editing leaves in place (#577); the
//! shared writer pays an allocation and a retirement per leaf edit instead.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering, fence};

use core_alloc::{boxed::Box, vec::Vec};

use crate::map32::ExpanseMap32;
use crate::occ32::SeqVersion32;
use crate::set32::ExpanseSet32;
use crate::trie32::{self, Arena, PubTable, Seek32, Torn};
use crate::types32::{Edge32, Key32, Value32};

/// Worst-case arena allocations (and retirements) a single mutation may
/// perform; [`Sync32::with_capacity`] requires at least this many free
/// slots before every mutation. Re-exported so capacity planning can
/// account for it.
pub const MUTATION_HEADROOM: usize = trie32::MUTATION_HEADROOM;

/// A read attempt coincided with an open writer bracket (or observed torn
/// data) and was abandoned without waiting. Retry when convenient; an
/// interrupt handler should surface this and retry on its next run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Busy;

/// A mutation was refused before touching the tree (the tree is unchanged).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteError {
    /// Fewer than [`MUTATION_HEADROOM`] free node slots remain.
    ArenaFull,
    /// The pending-reclamation list is nearly full and at least one reader
    /// is still inside a walk, so it cannot be drained. Retry after the
    /// stalled reader finishes.
    ReclaimBacklog,
}

/// One reader's walk counter, padded to its own cache line so concurrent
/// readers never false-share (§2.1 invariant 4; 64 B covers both the
/// 64-byte server lines and the 32-byte embedded lines).
#[repr(align(64))]
struct ReaderSlot {
    /// Odd while the owning [`Reader32`] is inside a walk, even outside;
    /// written only by that reader, with plain stores.
    walk: AtomicU32,
}

/// The tree-level seqlock, padded so the word every reader polls does not
/// share a cache line with the container it guards.
#[repr(align(64))]
struct PaddedVersion(SeqVersion32);

/// Containers `Sync32` can wrap (sealed to the 32-bit engines).
pub trait Container32: sealed::Sealed {}

mod sealed {
    use super::{Arena, Edge32, ExpanseMap32, ExpanseSet32};

    pub trait Sealed: Send + Sync {
        fn with_fixed_arena(node_cap: usize, pending_cap: usize) -> Self;
        fn arena(&self) -> &Arena;
        fn arena_mut(&mut self) -> &mut Arena;
        fn root_edge(&self) -> Edge32;
        fn len(&self) -> usize;
    }

    impl Sealed for ExpanseMap32 {
        fn with_fixed_arena(n: usize, p: usize) -> Self {
            ExpanseMap32::with_fixed_arena(n, p)
        }
        fn arena(&self) -> &Arena {
            self.arena()
        }
        fn arena_mut(&mut self) -> &mut Arena {
            self.arena_mut()
        }
        fn root_edge(&self) -> Edge32 {
            self.root_edge()
        }
        fn len(&self) -> usize {
            self.len()
        }
    }

    impl Sealed for ExpanseSet32 {
        fn with_fixed_arena(n: usize, p: usize) -> Self {
            ExpanseSet32::with_fixed_arena(n, p)
        }
        fn arena(&self) -> &Arena {
            self.arena()
        }
        fn arena_mut(&mut self) -> &mut Arena {
            self.arena_mut()
        }
        fn root_edge(&self) -> Edge32 {
            self.root_edge()
        }
        fn len(&self) -> usize {
            self.len()
        }
    }
}

impl Container32 for ExpanseMap32 {}
impl Container32 for ExpanseSet32 {}

/// A single-writer/many-reader shell around a 32-bit container. See the
/// module docs for the protocol; use the [`SyncExpanseMap32`] /
/// [`SyncExpanseSet32`] aliases.
pub struct Sync32<T: Container32> {
    inner: UnsafeCell<T>,
    version: PaddedVersion,
    readers: Box<[ReaderSlot]>,
    /// What readers load instead of touching `inner` (#1187): the root edge
    /// and the length as the writer publishes them inside its bracket, and
    /// the arena's published slot table. A reader never forms a reference
    /// to the container the writer holds `&mut` to.
    root: PubEdge,
    len: AtomicUsize,
    table: PubTable,
}

/// An [`Edge32`] as two atomic words: the node word, then the aux bytes and
/// the tag. Stored by the writer inside its bracket; a reader's torn pair is
/// discarded by the version check.
struct PubEdge([AtomicU32; 2]);

impl PubEdge {
    fn new(e: Edge32) -> Self {
        let (w0, w1) = Self::words(e);
        Self([AtomicU32::new(w0), AtomicU32::new(w1)])
    }

    fn words(e: Edge32) -> (u32, u32) {
        let a = e.aux_raw();
        (
            e.w0_raw(),
            u32::from_le_bytes([a[0], a[1], a[2], e.raw_tag()]),
        )
    }

    fn store(&self, e: Edge32) {
        let (w0, w1) = Self::words(e);
        self.0[0].store(w0, Ordering::Relaxed);
        self.0[1].store(w1, Ordering::Relaxed);
    }

    fn load(&self) -> Edge32 {
        let w0 = self.0[0].load(Ordering::Relaxed);
        let [a0, a1, a2, tag] = self.0[1].load(Ordering::Relaxed).to_le_bytes();
        Edge32::from_parts(w0, [a0, a1, a2], tag)
    }
}

// SAFETY: shared access is governed by the module's protocol — exactly one
// `Writer32` can exist (enforced by `split(&mut self)` + a non-clonable
// handle), all mutation happens inside its seqlock bracket, readers only
// perform validated optimistic reads, and freed memory outlives readers
// via the deferred pending list. The residual racy-read caveat is
// documented in the module docs.
unsafe impl<T: Container32> Sync for Sync32<T> {}

/// The concurrent single-writer/many-reader 32-bit ordered map.
pub type SyncExpanseMap32 = Sync32<ExpanseMap32>;
/// The concurrent single-writer/many-reader 32-bit ordered set.
pub type SyncExpanseSet32 = Sync32<ExpanseSet32>;

impl<T: Container32> Sync32<T> {
    /// Creates a wrapper with a fixed arena of `node_cap` slots and room
    /// for `max_readers` concurrent reader handles.
    ///
    /// # Panics
    ///
    /// Panics if `node_cap < MUTATION_HEADROOM` — such a wrapper could
    /// never accept a mutation, which is a configuration error better
    /// reported at construction than as an eternal `ArenaFull`.
    #[must_use]
    pub fn with_capacity(node_cap: usize, max_readers: usize) -> Self {
        assert!(
            node_cap >= MUTATION_HEADROOM,
            "node_cap must be at least MUTATION_HEADROOM ({MUTATION_HEADROOM})"
        );
        // Pending must be able to park every live node plus one mutation's
        // worth of churn, so the arena always saturates before the pending
        // list can (ReclaimBacklog then only signals a stalled reader).
        let pending_cap = node_cap + 2 * MUTATION_HEADROOM;
        let mut slots = Vec::with_capacity(max_readers);
        slots.resize_with(max_readers, || ReaderSlot {
            walk: AtomicU32::new(0),
        });
        let inner = T::with_fixed_arena(node_cap, pending_cap);
        let table = inner
            .arena()
            .published()
            .expect("a fixed arena publishes its slot table");
        Self {
            root: PubEdge::new(inner.root_edge()),
            len: AtomicUsize::new(inner.len()),
            table,
            inner: UnsafeCell::new(inner),
            version: PaddedVersion(SeqVersion32::new()),
            readers: slots.into_boxed_slice(),
        }
    }

    /// True while any reader handle is inside a walk. A destructor that
    /// runs with a pinned reader is a use-after-free in waiting; the C
    /// surface asserts on this in debug builds before freeing.
    #[must_use]
    pub fn any_reader_pinned(&self) -> bool {
        fence(Ordering::SeqCst);
        self.readers
            .iter()
            .any(|slot| slot.walk.load(Ordering::Acquire) & 1 == 1)
    }

    /// Splits into the unique writer handle and the reader-handle pool.
    ///
    /// `&mut self` proves no other handles exist, and the returned
    /// [`Writer32`] is not clonable, so single-writer exclusion is a
    /// compile-time property — no lock, no atomic RMW.
    pub fn split(&mut self) -> (Writer32<'_, T>, ReaderPool32<'_, T>) {
        let this: &Self = self;
        let n = this.readers.len();
        (
            Writer32 {
                owner: this,
                snapshot: core_alloc::vec![0u32; n].into_boxed_slice(),
                snapshot_version: 0,
                sealed: 0,
            },
            ReaderPool32 {
                owner: this,
                next: 0,
            },
        )
    }
}

/// Hands out at most `max_readers` reader handles. `take` requires
/// `&mut self`, so claims are serialized by the borrow checker — no CAS.
pub struct ReaderPool32<'a, T: Container32> {
    owner: &'a Sync32<T>,
    next: usize,
}

impl<'a, T: Container32> ReaderPool32<'a, T> {
    /// Claims the next reader slot, or `None` when all are taken.
    pub fn take(&mut self) -> Option<Reader32<'a, T>> {
        if self.next < self.owner.readers.len() {
            let idx = self.next;
            self.next += 1;
            Some(Reader32 {
                owner: self.owner,
                idx,
            })
        } else {
            None
        }
    }
}

/// A pinned optimistic reader. One per execution context (methods take
/// `&mut self`, so a main loop and the interrupt handler that can preempt
/// it must each hold their own).
pub struct Reader32<'a, T: Container32> {
    owner: &'a Sync32<T>,
    idx: usize,
}

impl<T: Container32> Reader32<'_, T> {
    /// Runs `walk` with this reader pinned: the pending list cannot be
    /// drained while it executes, so racily-reached allocations stay live.
    #[inline]
    fn pinned<R>(&mut self, walk: impl FnOnce(&Sync32<T>) -> Result<R, Busy>) -> Result<R, Busy> {
        let slot = &self.owner.readers[self.idx];
        // A handle re-entered by a preempting context (an interrupt handler
        // sharing the main loop's reader) would unpin the outer walk when
        // it finishes, letting reclamation free memory the outer walk still
        // dereferences. On one hart the preemptor sees the outer store, so
        // this is exact proof of that misuse; it is the one part of the
        // one-handle-per-context contract that can be checked at all.
        let v = slot.walk.load(Ordering::Relaxed);
        debug_assert!(
            v & 1 == 0,
            "sync32 reader handle re-entered while inside a walk"
        );
        // Only this reader writes its counter, so load-then-store is the
        // increment: no read-modify-write (the primary target has none).
        slot.walk.store(v.wrapping_add(1), Ordering::Relaxed);
        // Pairs with the writer's snapshot/check fence: if the writer misses
        // this pin, our sample below is fence-ordered after its bracket
        // close and we walk the post-unlink tree (see module docs).
        fence(Ordering::SeqCst);
        let out = walk(self.owner);
        // Release: our loads from tree memory complete before the unpin
        // becomes visible to the reclaiming writer.
        slot.walk.store(v.wrapping_add(2), Ordering::Release);
        out
    }
}

/// The unique mutating handle. Not clonable; obtained once per
/// [`Sync32::split`].
pub struct Writer32<'a, T: Container32> {
    owner: &'a Sync32<T>,
    /// Every reader's walk counter as loaded when the current sealed
    /// prefix of the pending list was sealed (writer-private).
    snapshot: Box<[u32]>,
    /// The tree version at that snapshot, for the wrap assertion.
    snapshot_version: u32,
    /// How many of the oldest pending entries the snapshot covers: they
    /// were all retired before the snapshot fence. Zero when unsealed.
    sealed: usize,
}

impl<T: Container32> Writer32<'_, T> {
    /// The wrapped container, shared. Sound: `self` is the only handle
    /// that ever forms `&mut`, and it is not doing so now.
    #[inline]
    fn inner(&self) -> &T {
        // SAFETY: see above — unique writer, no `&mut` outstanding.
        unsafe { &*self.owner.inner.get() }
    }

    /// The wrapped container, exclusive. Sound for the same reason;
    /// concurrent readers only perform the documented validated racy
    /// reads and never form references that outlive a validation.
    #[inline]
    fn inner_mut(&mut self) -> &mut T {
        // SAFETY: see the method docs and the module memory-model caveat.
        unsafe { &mut *self.owner.inner.get() }
    }

    /// Refuses a mutation whose worst case could not complete, per the
    /// fail-loud contract: the check happens *before* the tree is touched,
    /// so a refused mutation leaves the container untouched.
    fn ensure_headroom(&mut self) -> Result<(), WriteError> {
        if self.inner().arena().pending_spare() < MUTATION_HEADROOM {
            self.try_reclaim();
            if self.inner().arena().pending_spare() < MUTATION_HEADROOM {
                return Err(WriteError::ReclaimBacklog);
            }
        }
        if self.inner().arena().free_slots() < MUTATION_HEADROOM {
            return Err(WriteError::ArenaFull);
        }
        Ok(())
    }

    /// Drains the pending-reclamation list if every reader is currently
    /// outside a walk; returns whether the list is now empty. Runs
    /// automatically after mutations; exposed for proactive draining.
    pub fn try_reclaim(&mut self) -> bool {
        if self.inner().arena().pending_len() == 0 {
            self.sealed = 0;
            return true;
        }
        // Pairs with the readers' post-pin fence (module docs). One fence
        // serves both the grace-period check on the sealed prefix and the
        // fresh snapshot taken below.
        fence(Ordering::SeqCst);
        let readers = &self.owner.readers;
        let all_outside = readers
            .iter()
            .all(|slot| slot.walk.load(Ordering::Acquire) & 1 == 0);
        if all_outside {
            // Every reader is outside a walk right now: nothing parked can
            // still be referenced. The common case at low reader density.
            self.inner_mut().arena_mut().drain_pending();
            self.sealed = 0;
            return true;
        }
        if self.sealed > 0 {
            // A reader still inside the very walk it was in at the snapshot
            // (odd then, same value now) may hold a sealed node. Any other
            // reader has passed through a quiescent state since.
            let mut elapsed = true;
            for (slot, &snap) in readers.iter().zip(self.snapshot.iter()) {
                if snap & 1 == 1 && slot.walk.load(Ordering::Acquire) == snap {
                    elapsed = false;
                    break;
                }
            }
            if elapsed {
                let n = self.sealed;
                self.inner_mut().arena_mut().drain_pending_prefix(n);
                self.sealed = 0;
            } else {
                // A reader pinned across a full version wrap would validate a
                // torn walk as consistent; treat 2^30 brackets under one pin
                // as the fault it is, in debug builds.
                let now = self.owner.version.0.try_sample().unwrap_or(0);
                debug_assert!(
                    now.wrapping_sub(self.snapshot_version) < (1 << 30),
                    "sync32 reader pinned across a version wrap"
                );
            }
        }
        let remaining = self.inner().arena().pending_len();
        if remaining > 0 && self.sealed == 0 {
            // Seal everything retired so far under a fresh snapshot; the
            // next check frees it once the grace period has elapsed.
            for (slot, snap) in readers.iter().zip(self.snapshot.iter_mut()) {
                *snap = slot.walk.load(Ordering::Acquire);
            }
            self.snapshot_version = self.owner.version.0.try_sample().unwrap_or(0);
            self.sealed = remaining;
        }
        self.inner().arena().pending_len() == 0
    }

    /// Runs one mutation inside the version bracket.
    #[inline]
    fn write<R>(&mut self, f: impl FnOnce(&mut T) -> R) -> R {
        #[cfg(test)]
        self.inner_mut().arena_mut().reset_mutation_watermark();
        self.owner.version.0.begin();
        let r = f(self.inner_mut());
        // Republished inside the bracket, so a reader that loads either one
        // mid-change fails its validation.
        let (root, len) = (self.inner().root_edge(), self.inner().len());
        self.owner.root.store(root);
        self.owner.len.store(len, Ordering::Relaxed);
        self.owner.version.0.end();
        #[cfg(test)]
        {
            let (allocs, retires) = self.inner().arena().mutation_watermark();
            assert!(
                allocs <= MUTATION_HEADROOM && retires <= MUTATION_HEADROOM,
                "mutation exceeded MUTATION_HEADROOM: {allocs} allocs, {retires} retires"
            );
        }
        if self.inner().arena().pending_len() > 0 {
            self.try_reclaim();
        }
        r
    }

    /// Retired allocations awaiting a quiescent point.
    #[must_use]
    pub fn pending_len(&self) -> usize {
        self.inner().arena().pending_len()
    }

    /// Bytes parked awaiting reclamation (not part of `mem_used`).
    #[must_use]
    pub fn pending_bytes(&self) -> usize {
        self.inner().arena().pending_bytes()
    }

    /// Free node slots remaining in the fixed arena.
    #[must_use]
    pub fn free_slots(&self) -> usize {
        self.inner().arena().free_slots()
    }
}

macro_rules! writer32_common_accessors {
    ($len_doc:literal, $mem_doc:literal) => {
        #[doc = $len_doc]
        #[must_use]
        pub fn len(&self) -> usize {
            self.inner().len()
        }

        /// True when empty.
        #[must_use]
        pub fn is_empty(&self) -> bool {
            self.inner().is_empty()
        }

        #[doc = $mem_doc]
        #[must_use]
        pub fn mem_used(&self) -> usize {
            self.inner().mem_used()
        }
    };
}

impl Writer32<'_, ExpanseMap32> {
    /// Inserts `key -> value`; returns the replaced value, or an error if
    /// the mutation was refused (tree untouched).
    pub fn try_insert(
        &mut self,
        key: Key32,
        value: Value32,
    ) -> Result<Option<Value32>, WriteError> {
        self.ensure_headroom()?;
        // An overwrite with the value the key already holds changes nothing a
        // reader can observe, so it opens no bracket: the shared walk would
        // replace the leaf with an identical copy and retire the original
        // (#1187). The lookup is exact, since this handle is the only writer.
        // It runs after the headroom check, so a refused mutation is refused
        // whatever its value.
        if let Some(old) = self.inner().get(key)
            && old == value
        {
            return Ok(Some(old));
        }
        Ok(self.write(|m| m.insert_shared(key, value)))
    }

    /// Removes `key`; returns its value, or an error if refused.
    pub fn try_remove(&mut self, key: Key32) -> Result<Option<Value32>, WriteError> {
        self.ensure_headroom()?;
        Ok(self.write(|m| m.remove_shared(key)))
    }

    /// Publishes `new` under `key` only if the key's current value is
    /// `expected`, as one step (`None` is "absent" on both sides, so
    /// `(None, Some(v))` is insert-if-absent and `(Some(e), None)` is
    /// remove-if-equals). The result shape follows
    /// `SyncExpanseMap::compare_exchange`
    /// with the arena refusal outside it:
    ///
    /// - `Ok(Ok(previous))`: the compare held, so `previous == expected`,
    ///   and `new` is now stored (or, if `new == expected`, there was
    ///   nothing to store).
    /// - `Ok(Err(observed))`: the compare failed and nothing was stored.
    /// - `Err(WriteError)`: the compare held and the store was refused for
    ///   arena headroom (tree untouched).
    ///
    /// A mismatch is decided by a read and consults no headroom, so it is
    /// reported even from a full arena; headroom is required exactly when
    /// the exchange would change the map.
    ///
    /// The exchange is one version bracket around one engine mutation
    /// (an overwrite or a removal), so a reader sees the old state or the
    /// new one, never an absent key in between. It is atomic against other
    /// writers by construction: [`Sync32::split`] yields exactly one
    /// [`Writer32`], this method takes `&mut self`, and so no other
    /// mutation can run between the read and the store. It uses no atomic
    /// read-modify-write.
    ///
    /// # Errors
    ///
    /// [`WriteError`] when the compare held, the map would change, and the
    /// arena could not take the mutation.
    pub fn compare_exchange(
        &mut self,
        key: Key32,
        expected: Option<Value32>,
        new: Option<Value32>,
    ) -> Result<Result<Option<Value32>, Option<Value32>>, WriteError> {
        let seen = self.inner().get(key);
        if seen != expected {
            return Ok(Err(seen));
        }
        if new == seen {
            // Nothing to store (this includes `(None, None)`): no bracket.
            return Ok(Ok(seen));
        }
        self.ensure_headroom()?;
        self.store(key, new);
        Ok(Ok(seen))
    }

    /// Replaces the value for `key` with `f(current)`: `Some(v)` stores
    /// `v`, `None` removes the key. Returns the value that was replaced
    /// (`None` if the key was absent). `f` runs exactly once, after the
    /// headroom check, so a refused call does not run it. Like
    /// [`Self::try_insert`] it is refused when headroom is short whatever
    /// `f` returns, and the whole read-modify-write is one bracket (see
    /// [`Self::compare_exchange`] for why it is atomic).
    ///
    /// # Errors
    ///
    /// [`WriteError`] when the arena could not take a mutation.
    pub fn update(
        &mut self,
        key: Key32,
        f: impl FnOnce(Option<Value32>) -> Option<Value32>,
    ) -> Result<Option<Value32>, WriteError> {
        self.ensure_headroom()?;
        let seen = self.inner().get(key);
        let new = f(seen);
        if new != seen {
            self.store(key, new);
        }
        Ok(seen)
    }

    /// Stores `val` under `key` only if `key` is absent. Returns the value
    /// already present (left untouched), or `None` when `val` was stored,
    /// as `SyncExpanseMap::get_or_insert`
    /// does. A present key needs no headroom.
    ///
    /// # Errors
    ///
    /// [`WriteError`] when the key is absent and the arena could not take
    /// the insert.
    pub fn get_or_insert(
        &mut self,
        key: Key32,
        val: Value32,
    ) -> Result<Option<Value32>, WriteError> {
        if let Some(present) = self.inner().get(key) {
            return Ok(Some(present));
        }
        self.ensure_headroom()?;
        self.store(key, Some(val));
        Ok(None)
    }

    /// One engine mutation in one bracket: an overwrite/insert for
    /// `Some(v)`, a removal for `None`. The caller has checked headroom.
    fn store(&mut self, key: Key32, new: Option<Value32>) {
        match new {
            Some(v) => {
                self.write(|m| m.insert_shared(key, v));
            }
            None => {
                self.write(|m| m.remove_shared(key));
            }
        }
    }

    /// Point lookup through the writer (always consistent; never `Busy`).
    #[must_use]
    pub fn get(&self, key: Key32) -> Option<Value32> {
        self.inner().get(key)
    }

    writer32_common_accessors!(
        "Number of entries.",
        "Live heap bytes (excludes the pending list; see [`Writer32::pending_bytes`])."
    );

    // Ordered reads through the writer: exact, since no other handle
    // mutates (#900). Hidden with the reader's `try_*` twins.
    /// Smallest entry.
    #[doc(hidden)]
    #[must_use]
    pub fn first(&self) -> Option<(Key32, Value32)> {
        self.inner().first()
    }

    /// Largest entry.
    #[doc(hidden)]
    #[must_use]
    pub fn last(&self) -> Option<(Key32, Value32)> {
        self.inner().last()
    }

    /// Smallest entry with key `>= bound`.
    #[doc(hidden)]
    #[must_use]
    pub fn next_at_or_after(&self, bound: Key32) -> Option<(Key32, Value32)> {
        self.inner().next_at_or_after(bound)
    }

    /// Smallest entry with key `> bound`.
    #[doc(hidden)]
    #[must_use]
    pub fn next_after(&self, bound: Key32) -> Option<(Key32, Value32)> {
        self.inner().next_after(bound)
    }

    /// Largest entry with key `<= bound`.
    #[doc(hidden)]
    #[must_use]
    pub fn prev_at_or_before(&self, bound: Key32) -> Option<(Key32, Value32)> {
        self.inner().prev_at_or_before(bound)
    }

    /// Largest entry with key `< bound`.
    #[doc(hidden)]
    #[must_use]
    pub fn prev_before(&self, bound: Key32) -> Option<(Key32, Value32)> {
        self.inner().prev_before(bound)
    }
}

macro_rules! reader32_try_len {
    () => {
        /// One bounded optimistic length read.
        pub fn try_len(&mut self) -> Result<usize, Busy> {
            self.pinned(|owner| {
                let Some(snap) = owner.version.0.try_sample() else {
                    return Err(Busy);
                };
                let n = owner.len.load(Ordering::Relaxed);
                if owner.version.0.validate(snap) {
                    Ok(n)
                } else {
                    Err(Busy)
                }
            })
        }
    };
}

struct StillValid32<'v>(&'v crate::occ32::SeqVersion32, u32);

impl<T: Container32> Reader32<'_, T> {
    #[inline(always)]
    fn validated_walk<R>(
        &mut self,
        f: impl FnOnce(PubTable, Edge32, StillValid32<'_>) -> Result<R, Torn>,
    ) -> Result<R, Busy> {
        self.pinned(|owner| {
            let Some(snap) = owner.version.0.try_sample() else {
                return Err(Busy);
            };
            let root = owner.root.load();
            if !owner.version.0.validate(snap) {
                return Err(Busy);
            }
            f(owner.table, root, StillValid32(&owner.version.0, snap)).map_err(|Torn| Busy)
        })
    }
}

impl Writer32<'_, ExpanseSet32> {
    /// Inserts `key`; returns whether it was newly inserted, or an error
    /// if the mutation was refused (tree untouched).
    pub fn try_insert(&mut self, key: Key32) -> Result<bool, WriteError> {
        self.ensure_headroom()?;
        Ok(self.write(|s| s.insert_shared(key)))
    }

    /// Removes `key`; returns whether it was present, or an error if
    /// refused.
    pub fn try_remove(&mut self, key: Key32) -> Result<bool, WriteError> {
        self.ensure_headroom()?;
        Ok(self.write(|s| s.remove_shared(key)))
    }

    /// Membership test through the writer (always consistent).
    #[must_use]
    pub fn contains(&self, key: Key32) -> bool {
        self.inner().contains(key)
    }

    writer32_common_accessors!(
        "Number of keys.",
        "Live heap bytes (excludes the pending list)."
    );
}

impl Reader32<'_, ExpanseMap32> {
    /// One bounded optimistic lookup. [`Busy`] means a writer bracket was
    /// open or a validation failed — retry when convenient; never spins.
    pub fn try_get(&mut self, key: Key32) -> Result<Option<Value32>, Busy> {
        self.validated_walk(|table, root, sv| {
            trie32::map_get_validated(table, root, key, &|| sv.0.validate(sv.1))
        })
    }

    reader32_try_len!();

    // Ordered reads (#900), hidden while their soundness gates and
    // measurements (`docs/benchmarks/concurrency/METHODOLOGY.md` §12) are
    // outstanding.
    /// One bounded optimistic ordered read; same contract as `try_get`.
    fn try_seek(&mut self, seek: Seek32) -> Result<Option<(Key32, Value32)>, Busy> {
        self.validated_walk(|table, root, sv| {
            trie32::map_seek_validated(table, root, seek, &|| sv.0.validate(sv.1))
        })
    }

    /// Smallest entry, or [`Busy`]; never spins.
    #[doc(hidden)]
    pub fn try_first(&mut self) -> Result<Option<(Key32, Value32)>, Busy> {
        self.try_seek(Seek32::First)
    }

    /// Largest entry, or [`Busy`]; never spins.
    #[doc(hidden)]
    pub fn try_last(&mut self) -> Result<Option<(Key32, Value32)>, Busy> {
        self.try_seek(Seek32::Last)
    }

    /// Smallest entry with key `>= bound`, or [`Busy`]; never spins.
    #[doc(hidden)]
    pub fn try_next_at_or_after(&mut self, bound: Key32) -> Result<Option<(Key32, Value32)>, Busy> {
        self.try_seek(bound.checked_sub(1).map_or(Seek32::First, Seek32::After))
    }

    /// Smallest entry with key `> bound`, or [`Busy`]; never spins.
    #[doc(hidden)]
    pub fn try_next_after(&mut self, bound: Key32) -> Result<Option<(Key32, Value32)>, Busy> {
        self.try_seek(Seek32::After(bound))
    }

    /// Largest entry with key `<= bound`, or [`Busy`]; never spins.
    #[doc(hidden)]
    pub fn try_prev_at_or_before(
        &mut self,
        bound: Key32,
    ) -> Result<Option<(Key32, Value32)>, Busy> {
        self.try_seek(bound.checked_add(1).map_or(Seek32::Last, Seek32::Before))
    }

    /// Largest entry with key `< bound`, or [`Busy`]; never spins.
    #[doc(hidden)]
    pub fn try_prev_before(&mut self, bound: Key32) -> Result<Option<(Key32, Value32)>, Busy> {
        self.try_seek(Seek32::Before(bound))
    }
}

impl Reader32<'_, ExpanseSet32> {
    /// One bounded optimistic membership test. Never spins; see
    /// [`Reader32::<ExpanseMap32>::try_get`].
    pub fn try_contains(&mut self, key: Key32) -> Result<bool, Busy> {
        self.validated_walk(|table, root, sv| {
            trie32::set_contains_validated(table, root, key, &|| sv.0.validate(sv.1))
        })
    }

    reader32_try_len!();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic keys with all four levels exercised (splits, branch
    /// flavours, bitmap conversions) via a plain LCG — no external PRNG.
    fn lcg_key(state: &mut u32) -> u32 {
        *state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *state
    }

    #[test]
    fn split_hands_out_one_writer_and_bounded_readers() {
        let mut m = SyncExpanseMap32::with_capacity(256, 2);
        let (_w, mut pool) = m.split();
        assert!(pool.take().is_some());
        assert!(pool.take().is_some());
        assert!(pool.take().is_none(), "pool must stop at max_readers");
    }

    #[test]
    fn map_reads_see_writes_and_misses() {
        let mut m = SyncExpanseMap32::with_capacity(4096, 1);
        let (mut w, mut pool) = m.split();
        let mut r = pool.take().unwrap();

        for k in 0u32..500 {
            assert_eq!(w.try_insert(k * 3, k).unwrap(), None);
        }
        assert_eq!(w.len(), 500);
        assert_eq!(r.try_len(), Ok(500));
        for k in 0u32..500 {
            assert_eq!(r.try_get(k * 3), Ok(Some(k)), "hit at {k}");
            assert_eq!(r.try_get(k * 3 + 1), Ok(None), "miss at {k}");
        }
        assert_eq!(w.try_remove(0).unwrap(), Some(0));
        assert_eq!(r.try_get(0), Ok(None));
    }

    #[test]
    fn open_bracket_reports_busy_never_spins() {
        let mut m = SyncExpanseMap32::with_capacity(256, 1);
        let (mut w, mut pool) = m.split();
        let mut r = pool.take().unwrap();
        w.try_insert(7, 42).unwrap();

        // Hold the tree bracket open, as a preempted writer would.
        m_version(&r).begin();
        assert_eq!(r.try_get(7), Err(Busy), "open bracket must be Busy");
        assert_eq!(r.try_len(), Err(Busy));
        m_version(&r).end();
        assert_eq!(r.try_get(7), Ok(Some(42)));
    }

    /// Test-only access to the shared version word.
    fn m_version<'a, T: Container32>(r: &Reader32<'a, T>) -> &'a SeqVersion32 {
        &r.owner.version.0
    }

    /// Test-only access to a reader slot's pin flag through the writer's
    /// shared borrow (the `&mut` from `split` outlives the test body).
    /// A reader's walk counter, poked directly to model a reader parked
    /// inside a walk (odd) or having left it (even) without a real thread.
    fn walk_counter<'a, T: Container32>(w: &Writer32<'a, T>, idx: usize) -> &'a AtomicU32 {
        &w.owner.readers[idx].walk
    }

    #[test]
    fn arena_full_is_reported_and_tree_stays_coherent() {
        let mut m = SyncExpanseMap32::with_capacity(MUTATION_HEADROOM + 8, 1);
        let (mut w, _) = m.split();
        let mut state = 0xC0FF_EE32u32;
        let mut inserted = Vec::new();
        let mut full = false;
        for _ in 0..10_000 {
            let k = lcg_key(&mut state);
            match w.try_insert(k, k ^ 0xFFFF) {
                Ok(_) => inserted.push(k),
                Err(WriteError::ArenaFull) => {
                    full = true;
                    break;
                }
                Err(e) => panic!("unexpected error: {e:?}"),
            }
        }
        assert!(full, "a tiny arena must eventually report ArenaFull");
        // The refused mutation left the tree untouched and coherent.
        for &k in &inserted {
            assert_eq!(w.get(k), Some(k ^ 0xFFFF));
        }
        assert_eq!(w.len(), inserted.len());
    }

    /// Fills a tiny arena until it refuses; returns the keys it holds.
    fn fill_until_arena_full(w: &mut Writer32<'_, ExpanseMap32>) -> Vec<u32> {
        let mut state = 0xBEEF_0032u32;
        let mut held = Vec::new();
        loop {
            let k = lcg_key(&mut state);
            match w.try_insert(k, k ^ 0x55) {
                Ok(_) => held.push(k),
                Err(WriteError::ArenaFull) => return held,
                Err(e) => panic!("unexpected error: {e:?}"),
            }
            assert!(held.len() < 10_000, "arena never filled");
        }
    }

    #[test]
    fn compare_exchange_match_mismatch_insert_and_remove() {
        let mut m = SyncExpanseMap32::with_capacity(256, 1);
        let (mut w, mut pool) = m.split();
        let mut r = pool.take().unwrap();
        // Insert-if-absent: expected None, absent -> stored, previous None.
        assert_eq!(w.compare_exchange(7, None, Some(1)), Ok(Ok(None)));
        assert_eq!(r.try_get(7), Ok(Some(1)));
        // Insert-if-absent against a present key: mismatch reports the
        // current value and stores nothing.
        assert_eq!(w.compare_exchange(7, None, Some(9)), Ok(Err(Some(1))));
        assert_eq!(r.try_get(7), Ok(Some(1)));
        // Match: swap.
        assert_eq!(w.compare_exchange(7, Some(1), Some(2)), Ok(Ok(Some(1))));
        assert_eq!(r.try_get(7), Ok(Some(2)));
        // Mismatch with a wrong expected value.
        assert_eq!(w.compare_exchange(7, Some(1), Some(3)), Ok(Err(Some(2))));
        assert_eq!(r.try_get(7), Ok(Some(2)));
        // Expected value on an absent key is a mismatch reporting None.
        assert_eq!(w.compare_exchange(8, Some(5), Some(6)), Ok(Err(None)));
        assert_eq!(r.try_get(8), Ok(None));
        assert_eq!(w.len(), 1);
        // Remove-if-equals: wrong value keeps it, right value removes it.
        assert_eq!(w.compare_exchange(7, Some(5), None), Ok(Err(Some(2))));
        assert_eq!(r.try_get(7), Ok(Some(2)));
        assert_eq!(w.compare_exchange(7, Some(2), None), Ok(Ok(Some(2))));
        assert_eq!(r.try_get(7), Ok(None));
        assert_eq!(w.len(), 0);
        // (None, None) on an absent key is a successful no-op.
        assert_eq!(w.compare_exchange(7, None, None), Ok(Ok(None)));
        assert_eq!(w.len(), 0);
    }

    #[test]
    fn compare_exchange_opens_one_bracket_only_when_it_changes_the_map() {
        let mut m = SyncExpanseMap32::with_capacity(256, 1);
        let (mut w, mut pool) = m.split();
        let r = pool.take().unwrap();
        w.try_insert(7, 1).unwrap();
        let v0 = m_version(&r).try_sample().unwrap();
        // Mismatch and identical-value exchanges open no bracket.
        assert_eq!(w.compare_exchange(7, Some(2), Some(3)), Ok(Err(Some(1))));
        assert_eq!(w.compare_exchange(7, Some(1), Some(1)), Ok(Ok(Some(1))));
        assert_eq!(m_version(&r).try_sample(), Some(v0), "no bracket");
        // A changing exchange is exactly one bracket (one begin, one end).
        assert_eq!(w.compare_exchange(7, Some(1), Some(2)), Ok(Ok(Some(1))));
        let v1 = m_version(&r).try_sample().unwrap();
        assert_eq!(v1, v0.wrapping_add(2), "exactly one bracket");
        assert_eq!(w.compare_exchange(7, Some(2), None), Ok(Ok(Some(2))));
        let v2 = m_version(&r).try_sample().unwrap();
        assert_eq!(v2, v1.wrapping_add(2), "a removal is one bracket");
    }

    #[test]
    fn compare_exchange_headroom_refusal_leaves_the_map_unchanged() {
        let mut m = SyncExpanseMap32::with_capacity(MUTATION_HEADROOM + 8, 1);
        let (mut w, _) = m.split();
        let held = fill_until_arena_full(&mut w);
        let k = held[0];
        let len = w.len();
        // A matching exchange that would change the map is refused...
        assert_eq!(
            w.compare_exchange(k, Some(k ^ 0x55), Some(0xDEAD)),
            Err(WriteError::ArenaFull)
        );
        assert_eq!(
            w.compare_exchange(k, Some(k ^ 0x55), None),
            Err(WriteError::ArenaFull)
        );
        // ...and an insert-if-absent of a new key likewise.
        assert_eq!(
            w.compare_exchange(0x7777_7777, None, Some(1)),
            Err(WriteError::ArenaFull)
        );
        // Nothing changed.
        assert_eq!(w.len(), len);
        assert_eq!(w.get(k), Some(k ^ 0x55));
        assert_eq!(w.get(0x7777_7777), None);
        // A mismatch needs no headroom and is still reported.
        assert_eq!(
            w.compare_exchange(k, Some(1), Some(2)),
            Ok(Err(Some(k ^ 0x55)))
        );
        // A no-op exchange needs none either.
        assert_eq!(
            w.compare_exchange(k, Some(k ^ 0x55), Some(k ^ 0x55)),
            Ok(Ok(Some(k ^ 0x55)))
        );
    }

    #[test]
    fn update_and_get_or_insert_follow_the_exchange() {
        let mut m = SyncExpanseMap32::with_capacity(256, 1);
        let (mut w, mut pool) = m.split();
        let mut r = pool.take().unwrap();
        // get_or_insert: absent stores and returns None; present returns
        // the current value and leaves it.
        assert_eq!(w.get_or_insert(5, 50), Ok(None));
        assert_eq!(w.get_or_insert(5, 99), Ok(Some(50)));
        assert_eq!(r.try_get(5), Ok(Some(50)));
        // update sees the current value and returns the replaced one.
        assert_eq!(w.update(5, |c| c.map(|v| v + 1)), Ok(Some(50)));
        assert_eq!(r.try_get(5), Ok(Some(51)));
        assert_eq!(w.update(6, |c| Some(c.unwrap_or(0) + 10)), Ok(None));
        assert_eq!(r.try_get(6), Ok(Some(10)));
        assert_eq!(w.update(6, |_| None), Ok(Some(10)));
        assert_eq!(r.try_get(6), Ok(None));
        assert_eq!(w.update(6, |_| None), Ok(None), "absent to absent");
        assert_eq!(w.len(), 1);

        // On a full arena: refused, `f` not run, map unchanged; a present
        // key needs no headroom for get_or_insert.
        let mut m = SyncExpanseMap32::with_capacity(MUTATION_HEADROOM + 8, 1);
        let (mut w, _) = m.split();
        let held = fill_until_arena_full(&mut w);
        let k = held[0];
        let mut ran = false;
        assert_eq!(
            w.update(k, |_| {
                ran = true;
                Some(1)
            }),
            Err(WriteError::ArenaFull)
        );
        assert!(!ran, "f must not run on a refused update");
        assert_eq!(w.get_or_insert(0x7777_7777, 1), Err(WriteError::ArenaFull));
        assert_eq!(w.get_or_insert(k, 1), Ok(Some(k ^ 0x55)));
        assert_eq!(w.get(k), Some(k ^ 0x55));
        assert_eq!(w.len(), held.len());
    }

    #[test]
    fn stalled_reader_causes_backlog_then_reclaim_recovers() {
        let mut m = SyncExpanseMap32::with_capacity(256, 1);
        let (mut w, _) = m.split();

        // Simulate a reader parked inside a walk (e.g. a wedged task).
        walk_counter(&w, 0).store(1, Ordering::Relaxed);
        let mut state = 1u32;
        let mut backlog = false;
        for i in 0..100_000u32 {
            let k = lcg_key(&mut state) % 4096;
            let res = if i % 2 == 0 {
                w.try_insert(k, k).map(|_| ())
            } else {
                w.try_remove(k).map(|_| ())
            };
            match res {
                Ok(()) => {}
                Err(WriteError::ReclaimBacklog) => {
                    backlog = true;
                    break;
                }
                Err(WriteError::ArenaFull) => {}
            }
        }
        assert!(
            backlog,
            "churn under a stalled reader must hit ReclaimBacklog"
        );
        assert!(w.pending_len() > 0);

        walk_counter(&w, 0).store(2, Ordering::Release);
        assert!(w.try_reclaim(), "quiescent readers allow draining");
        assert_eq!(w.pending_len(), 0);
        assert_eq!(w.pending_bytes(), 0);
        w.try_insert(1, 1).expect("writes proceed after reclaim");
    }

    /// An overwrite with the value already held opens no bracket and retires
    /// nothing, in a linear leaf and in a bitmap leaf. A changed value opens
    /// a bracket in both, and is stored in place in both, retiring nothing
    /// (#1233; the linear leaf was copied and retired before).
    #[test]
    fn identical_overwrite_opens_no_bracket() {
        let mut m = SyncExpanseMap32::with_capacity(4096, 1);
        let (mut w, mut pool) = m.split();
        let r = pool.take().unwrap();
        // 0x100.. : a linear leaf of 4 keys; 0x200.. : a bitmap leaf.
        let linear = [0x0100u32, 0x0103, 0x0107, 0x010B];
        let bitmap: Vec<u32> = (0..100u32).map(|i| 0x0200 | i).collect();
        for &k in linear.iter().chain(&bitmap) {
            w.try_insert(k, k ^ 7).unwrap();
        }
        let form = |w: &Writer32<'_, ExpanseMap32>, k: u32| {
            let t = w.inner();
            trie32::terminal_form(t.arena(), &t.root_edge(), 4, k)
        };
        assert_eq!(form(&w, bitmap[0]), "map bitmap leaf");
        assert_ne!(form(&w, linear[0]), "map bitmap leaf");
        assert!(w.try_reclaim());
        // A parked reader keeps any retirement visible in `pending_len`.
        walk_counter(&w, 0).store(1, Ordering::Relaxed);
        for k in [linear[2], bitmap[40]] {
            let (v0, parked) = (m_version(&r).try_sample().unwrap(), w.pending_len());
            assert_eq!(w.try_insert(k, k ^ 7), Ok(Some(k ^ 7)));
            assert_eq!(m_version(&r).try_sample(), Some(v0), "no bracket");
            assert_eq!(w.pending_len(), parked, "nothing retired");
            assert_eq!(w.try_insert(k, k ^ 9), Ok(Some(k ^ 7)));
            assert_ne!(m_version(&r).try_sample(), Some(v0), "a bracket");
            if k == linear[2] {
                assert_eq!(
                    w.pending_len(),
                    parked,
                    "the linear leaf's value stored in place"
                );
            } else {
                assert_eq!(w.pending_len(), parked, "stored in place");
            }
            assert_eq!(w.get(k), Some(k ^ 9));
        }
        walk_counter(&w, 0).store(2, Ordering::Release);
        assert!(w.try_reclaim());
    }

    /// Key-set edits inside a linear leaf's capacity class are made in place
    /// (#1233): with a reader parked, removals and insertions that keep the
    /// leaf in its class retire nothing, and only the insert that crosses
    /// into the next class retires the old leaf. The map and the set leaves
    /// both start at 10 keys (class 12).
    #[test]
    fn linear_leaf_edits_inside_a_class_retire_nothing() {
        let keys: Vec<u32> = (0..13u32).map(|i| 0x0100 + 3 * i).collect();
        let mut m = SyncExpanseMap32::with_capacity(4096, 1);
        let mut s = SyncExpanseSet32::with_capacity(4096, 1);
        let (mut mw, _) = m.split();
        let (mut sw, _) = s.split();
        for &k in &keys[..10] {
            mw.try_insert(k, !k).unwrap();
            sw.try_insert(k).unwrap();
        }
        assert!(mw.try_reclaim() && sw.try_reclaim());
        walk_counter(&mw, 0).store(1, Ordering::Relaxed);
        walk_counter(&sw, 0).store(1, Ordering::Relaxed);
        let (mp, sp) = (mw.pending_len(), sw.pending_len());
        // 10 -> 9 -> 10 -> 12 keys: class 12 throughout.
        assert_eq!(mw.try_remove(keys[3]), Ok(Some(!keys[3])));
        assert_eq!(sw.try_remove(keys[3]), Ok(true));
        for &k in [keys[3], keys[10], keys[11]].iter() {
            assert_eq!(mw.try_insert(k, !k), Ok(None));
            assert_eq!(sw.try_insert(k), Ok(true));
        }
        assert_eq!(mw.pending_len(), mp, "map leaf edited in place");
        assert_eq!(sw.pending_len(), sp, "set leaf edited in place");
        // 12 -> 13 keys crosses into class 16: the old leaf is retired.
        assert_eq!(mw.try_insert(keys[12], !keys[12]), Ok(None));
        assert_eq!(sw.try_insert(keys[12]), Ok(true));
        assert!(
            mw.pending_len() > mp,
            "the class crossing retired the map leaf"
        );
        assert!(
            sw.pending_len() > sp,
            "the class crossing retired the set leaf"
        );
        for &k in &keys {
            assert_eq!(mw.get(k), Some(!k));
            assert!(sw.contains(k));
        }
        walk_counter(&mw, 0).store(2, Ordering::Release);
        walk_counter(&sw, 0).store(2, Ordering::Release);
        assert!(mw.try_reclaim() && sw.try_reclaim());
    }

    /// The mutations a stalled reader lets through before `ReclaimBacklog`,
    /// on the `concurrency` suite's `sync32` shape and writer stream
    /// (`benches/concurrency.rs`: 4,096 prefill draws over 8,192 keys, a
    /// 16,384-slot arena and 16 reader slots; the writer inserts `k -> k`
    /// twice and removes once, over the upper half). Reader 0 is parked
    /// inside a walk from the first mutation on, so nothing drains. Pinned,
    /// with the pending list's size when the writer is refused, so a change to
    /// how often a mutation retires a node, or to when the writer reclaims,
    /// shows up here as a changed count.
    #[test]
    fn stalled_reader_backlog_census() {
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
        const STABLE: u32 = 4_096;
        let mut m = SyncExpanseMap32::with_capacity(16_384, 16);
        let (mut w, _) = m.split();
        let mut rng = XorShift(0x5CA1_AB1E);
        for _ in 0..STABLE {
            let k = (rng.next() % (2 * u64::from(STABLE))) as u32;
            w.try_insert(k, !k).expect("prefill");
        }
        assert!(w.try_reclaim(), "prefill leaves nothing parked");
        walk_counter(&w, 0).store(1, Ordering::Relaxed);
        let mut rng = XorShift(0x5EED_5EED);
        let mut writes = 0u64;
        let refused = loop {
            let k = STABLE + (rng.next() % u64::from(STABLE)) as u32;
            let res = if writes % 3 == 2 {
                w.try_remove(k).map(|_| ())
            } else {
                w.try_insert(k, k).map(|_| ())
            };
            match res {
                Ok(()) => writes += 1,
                Err(e) => break e,
            }
            assert!(writes < 1_000_000, "no refusal under a stalled reader");
        };
        let (len, bytes) = (w.pending_len(), w.pending_bytes());
        std::println!(
            "stalled_reader_backlog_census: {refused:?} after {writes} mutations, \
             pending_len {len}, pending_bytes {bytes}"
        );
        assert_eq!(refused, WriteError::ReclaimBacklog);
        assert_eq!((writes, len), (347_663, 16_513), "pinned census");
        // Node sizes, and so the bytes, follow the pointer width.
        #[cfg(target_pointer_width = "64")]
        assert_eq!(bytes, 1_660_752, "pinned census");
        walk_counter(&w, 0).store(2, Ordering::Release);
        assert!(w.try_reclaim(), "the reader's exit drains the backlog");
    }

    /// The #594 case the flag scheme could not handle: a reader that is
    /// never observed idle but keeps passing through quiescent states.
    /// Nodes sealed under a snapshot must drain once its counter has
    /// changed, even though it is inside a (new) walk at check time.
    #[test]
    fn reader_that_passes_through_quiescence_lets_sealed_nodes_drain() {
        let mut m = SyncExpanseMap32::with_capacity(4096, 2);
        let (mut w, _) = m.split();
        for k in 0..2000u32 {
            w.try_insert(k, k).unwrap();
        }
        // Reader 0 is inside walk #1 (odd) while the writer retires nodes.
        walk_counter(&w, 0).store(1, Ordering::Relaxed);
        for k in 0..1500u32 {
            w.try_remove(k).unwrap();
        }
        assert!(w.pending_len() > 0);
        // The reclaim attempts inside those removes sealed a prefix; with
        // the reader still in walk #1 nothing may drain.
        assert!(!w.try_reclaim());
        let parked = w.pending_len();
        assert!(parked > 0);
        // The reader exits walk #1 and is already inside walk #3 when the
        // writer checks: never idle at a sampled instant, yet it passed
        // through a quiescent state, so the sealed prefix is safe to free.
        walk_counter(&w, 0).store(3, Ordering::Release);
        w.try_reclaim();
        assert!(w.pending_len() < parked, "sealed prefix must drain");
        // One more pass-through frees whatever was sealed after that.
        walk_counter(&w, 0).store(5, Ordering::Release);
        w.try_reclaim();
        walk_counter(&w, 0).store(6, Ordering::Release);
        assert!(w.try_reclaim());
        assert_eq!(w.pending_len(), 0);
        assert_eq!(w.pending_bytes(), 0);
    }

    /// A reader parked in the same walk across the whole grace period
    /// blocks exactly the prefix sealed before it, and nothing else frees
    /// behind its back.
    #[test]
    fn reader_stuck_in_one_walk_blocks_the_sealed_prefix_only() {
        let mut m = SyncExpanseMap32::with_capacity(4096, 2);
        let (mut w, _) = m.split();
        for k in 0..1000u32 {
            w.try_insert(k, k).unwrap();
        }
        walk_counter(&w, 0).store(7, Ordering::Relaxed);
        for k in 0..500u32 {
            w.try_remove(k).unwrap();
        }
        assert!(!w.try_reclaim());
        let before = w.pending_len();
        assert!(!w.try_reclaim(), "unchanged odd counter: still blocked");
        assert_eq!(
            w.pending_len(),
            before,
            "nothing frees under a stuck reader"
        );
        // Reader 1 idle throughout must not unblock reader 0's walk.
        assert_eq!(walk_counter(&w, 1).load(Ordering::Relaxed), 0);
        walk_counter(&w, 0).store(8, Ordering::Release);
        assert!(w.try_reclaim());
        assert_eq!(w.pending_len(), 0);
    }

    #[test]
    fn set_surface_round_trips() {
        let mut s = SyncExpanseSet32::with_capacity(4096, 1);
        let (mut w, mut pool) = s.split();
        let mut r = pool.take().unwrap();
        for k in 0u32..300 {
            assert!(w.try_insert(k * 5).unwrap());
        }
        assert_eq!(r.try_len(), Ok(300));
        for k in 0u32..300 {
            assert_eq!(r.try_contains(k * 5), Ok(true));
            assert_eq!(r.try_contains(k * 5 + 2), Ok(false));
        }
        assert!(w.try_remove(0).unwrap());
        assert_eq!(r.try_contains(0), Ok(false));
    }

    /// Deterministic churn across all node flavours; the watermark
    /// assertion inside `Writer32::write` validates MUTATION_HEADROOM on
    /// every single mutation of this run.
    #[test]
    fn churn_validates_mutation_headroom() {
        let mut m = SyncExpanseMap32::with_capacity(8192, 1);
        let (mut w, _) = m.split();
        let mut state = 0xDEAD_BEEFu32;
        for i in 0..30_000u32 {
            // Dense low keys force bitmap conversions; wide keys force
            // deep branch ladders.
            let k = if i % 3 == 0 {
                lcg_key(&mut state) % 512
            } else {
                lcg_key(&mut state)
            };
            if i % 5 == 4 {
                let _ = w.try_remove(k);
            } else {
                let _ = w.try_insert(k, i);
            }
        }
    }
    /// Shapes for the quiescent ordered-read checks: empty, an immediate, a
    /// few keys, dense low keys (bitmap leaves), a wide spread (branch
    /// ladders), a full fan-out (uncompressed branch) and the key boundaries.
    fn ordered_shapes() -> Vec<(&'static str, Vec<u32>)> {
        let mut state = 0x0DDB_A110u32;
        core_alloc::vec![
            ("empty", Vec::new()),
            ("immediate", core_alloc::vec![7]),
            ("small", core_alloc::vec![3, 300, 70_000]),
            ("dense low", (0..3000).collect()),
            ("wide", (0..2500).map(|_| lcg_key(&mut state)).collect()),
            (
                "fan-out",
                (0..256u32)
                    .flat_map(|hi| (0..4u32).map(move |lo| (hi << 16) | lo))
                    .collect(),
            ),
            (
                "boundaries",
                core_alloc::vec![0, 1, 0xFF, 0x100, 0xFFFF, 0x1_0000, u32::MAX - 1, u32::MAX],
            ),
        ]
    }

    /// G12.3 on the 32-bit surface: with no writer running, every `try_*`
    /// ordered read answers what the writer's exact call does, and the writer
    /// matches a `BTreeMap` model, across shapes and at the key boundaries.
    #[test]
    fn ordered_reads_match_the_single_threaded_map() {
        use core_alloc::collections::BTreeMap;
        let pair = |o: Option<(&u32, &u32)>| o.map(|(k, v)| (*k, *v));
        for (name, keys) in ordered_shapes() {
            let mut m = SyncExpanseMap32::with_capacity(16_384, 1);
            let (mut w, mut pool) = m.split();
            let mut r = pool.take().unwrap();
            let mut model = BTreeMap::new();
            for &k in &keys {
                let v = k.rotate_left(9) ^ 0x5A5A;
                w.try_insert(k, v).unwrap();
                model.insert(k, v);
            }
            assert_eq!(w.first(), pair(model.first_key_value()), "{name}: first");
            assert_eq!(r.try_first(), Ok(w.first()), "{name}: try_first");
            assert_eq!(w.last(), pair(model.last_key_value()), "{name}: last");
            assert_eq!(r.try_last(), Ok(w.last()), "{name}: try_last");
            let mut state = 0x5EED_0032u32;
            let mut probes = core_alloc::vec![0, 1, u32::MAX - 1, u32::MAX];
            for &k in &keys {
                probes.extend([k, k.wrapping_sub(1), k.wrapping_add(1)]);
            }
            probes.extend((0..256).map(|_| lcg_key(&mut state)));
            for q in probes {
                let want = pair(model.range(q..).next());
                assert_eq!(
                    w.next_at_or_after(q),
                    want,
                    "{name}: next_at_or_after({q:#x})"
                );
                assert_eq!(
                    r.try_next_at_or_after(q),
                    Ok(want),
                    "{name}: try_next_at_or_after({q:#x})"
                );
                let want = q.checked_add(1).and_then(|s| pair(model.range(s..).next()));
                assert_eq!(w.next_after(q), want, "{name}: next_after({q:#x})");
                assert_eq!(
                    r.try_next_after(q),
                    Ok(want),
                    "{name}: try_next_after({q:#x})"
                );
                let want = pair(model.range(..=q).next_back());
                assert_eq!(
                    w.prev_at_or_before(q),
                    want,
                    "{name}: prev_at_or_before({q:#x})"
                );
                assert_eq!(
                    r.try_prev_at_or_before(q),
                    Ok(want),
                    "{name}: try_prev_at_or_before({q:#x})"
                );
                let want = q
                    .checked_sub(1)
                    .and_then(|s| pair(model.range(..=s).next_back()));
                assert_eq!(w.prev_before(q), want, "{name}: prev_before({q:#x})");
                assert_eq!(
                    r.try_prev_before(q),
                    Ok(want),
                    "{name}: try_prev_before({q:#x})"
                );
            }
        }
    }

    /// Every ordered read is single-attempt: an open writer bracket makes each
    /// one report `Busy` rather than spin, and closing it restores answers.
    #[test]
    fn ordered_reads_report_busy_under_an_open_bracket() {
        let mut m = SyncExpanseMap32::with_capacity(256, 1);
        let (mut w, mut pool) = m.split();
        let mut r = pool.take().unwrap();
        w.try_insert(7, 42).unwrap();

        m_version(&r).begin();
        assert_eq!(r.try_first(), Err(Busy));
        assert_eq!(r.try_last(), Err(Busy));
        assert_eq!(r.try_next_at_or_after(0), Err(Busy));
        assert_eq!(r.try_next_after(0), Err(Busy));
        assert_eq!(r.try_prev_at_or_before(u32::MAX), Err(Busy));
        assert_eq!(r.try_prev_before(u32::MAX), Err(Busy));
        m_version(&r).end();
        assert_eq!(r.try_first(), Ok(Some((7, 42))));
        assert_eq!(r.try_prev_before(7), Ok(None));
        assert_eq!(r.try_next_after(7), Ok(None));
    }

    #[cfg(not(feature = "ablation-no-full-expanse32"))]
    #[test]
    fn set_full_expanse32_promote_demote_and_validated_reads() {
        let mut s = SyncExpanseSet32::with_capacity(512, 1);
        let (mut w, mut pool) = s.split();
        let mut r = pool.take().unwrap();

        let base = 0x0042_1000u32;
        for d in 0..255u32 {
            assert_eq!(w.try_insert(base | d), Ok(true));
        }
        let before_full = w.mem_used();
        assert_eq!(r.try_contains(base | 255), Ok(false));
        assert_eq!(w.try_insert(base | 255), Ok(true));
        assert_eq!(w.try_insert(base | 77), Ok(false));
        assert_eq!(
            before_full - w.mem_used(),
            64,
            "256th key in shared set must collapse LeafBitmap1_32 to T_FULL"
        );
        for d in [0u32, 1, 127, 128, 254, 255] {
            assert_eq!(r.try_contains(base | d), Ok(true));
        }
        assert_eq!(r.try_contains(base ^ 0x0100), Ok(false));

        // Demote T_FULL -> 255-key LeafBitmap1_32 under Writer32::try_remove
        // and verify validated reader sees exact membership.
        assert_eq!(w.try_remove(base | 128), Ok(true));
        assert_eq!(w.mem_used(), before_full);
        assert_eq!(r.try_contains(base | 128), Ok(false));
        assert_eq!(r.try_contains(base | 127), Ok(true));
        assert_eq!(r.try_contains(base | 129), Ok(true));

        // Re-promote back to T_FULL.
        assert_eq!(w.try_insert(base | 128), Ok(true));
        assert_eq!(before_full - w.mem_used(), 64);
        assert_eq!(r.try_contains(base | 128), Ok(true));
    }
}

/// The threaded workloads the Miri UB-site census runs for the 32-bit
/// wrappers (#1086, #1187): `scripts/miri_ub_sites.py` names them
/// `sync32::<test>` in `.github/miri-ub-sites.json`. Each runs one writer
/// against one reader, so every schedule overlaps the two.
#[cfg(test)]
mod miri_ub_sites {
    use super::*;
    use core::sync::atomic::AtomicBool;
    use std::thread;

    /// Keys a workload keeps: two linear leaves of `KEYS / 2` under a root
    /// branch (two top bytes), so the writer's overwrites, removals and
    /// reinsertions each replace a published leaf the reader may be in.
    const KEYS: u32 = 24;
    const _: () = assert!(KEYS / 2 <= crate::types32::MAP_LEAF_MAX_32 as u32);
    /// Keys the writer adds and removes again: in pairs under fresh top
    /// bytes, so each pair allocates a leaf node and its removal frees it,
    /// and the next pair reuses the freed handle.
    const CHURN: u32 = 8;

    fn key(i: u32) -> u32 {
        if i < KEYS {
            ((i % 2) << 24) | 0x0042_0000 | i
        } else {
            let j = i - KEYS;
            ((2 + j / 2) << 24) | 0x0042_0000 | j
        }
    }

    /// Runs `pass` until the writer signals `done`, then once more.
    fn read_until(done: &AtomicBool, mut pass: impl FnMut()) {
        loop {
            let finished = done.load(Ordering::Acquire);
            pass();
            if finished {
                break;
            }
        }
    }

    /// A reader under the map writer's in-place overwrites, removals and
    /// reinsertions, and under the node frees and handle reuse that
    /// inserting and removing the churn keys cause.
    #[test]
    #[cfg_attr(miri, ignore = "UB site tracked by .github/miri-ub-sites.json (#1187)")]
    fn map_reader_writer() {
        let mut m = SyncExpanseMap32::with_capacity(MUTATION_HEADROOM * 2, 1);
        let (mut w, mut pool) = m.split();
        for i in 0..KEYS {
            w.try_insert(key(i), i).expect("prefill");
        }
        let mut r = pool.take().expect("one reader");
        let done = AtomicBool::new(false);
        thread::scope(|s| {
            s.spawn(|| {
                for i in 0..KEYS {
                    assert_eq!(w.try_insert(key(i), i + 100), Ok(Some(i)));
                    assert_eq!(w.try_remove(key(i)), Ok(Some(i + 100)));
                    assert_eq!(w.try_insert(key(i), i), Ok(None));
                }
                for i in KEYS..KEYS + CHURN {
                    assert_eq!(w.try_insert(key(i), i), Ok(None));
                }
                for i in KEYS..KEYS + CHURN {
                    assert_eq!(w.try_remove(key(i)), Ok(Some(i)));
                }
                done.store(true, Ordering::Release);
            });
            s.spawn(|| {
                read_until(&done, || {
                    for i in 0..KEYS {
                        if let Ok(Some(v)) = r.try_get(key(i)) {
                            assert!(v == i || v == i + 100);
                        }
                        // The ordered read path loads the same leaves
                        // (#1233): keys and values as words.
                        let _ = r.try_next_after(key(i));
                    }
                });
            });
        });
        assert_eq!(w.len(), KEYS as usize);
    }

    /// Keys the bitmap workloads keep under one 3-byte prefix: above
    /// `MAP_BITMAP_ENTER_32` and `SET_BITMAP_ENTER_32`, so their level-1 leaf
    /// is a bitmap leaf, and the churn below never takes it under the leave
    /// thresholds.
    const BITMAP_KEYS: u32 = 80;
    const _: () = assert!(BITMAP_KEYS as usize > crate::types32::MAP_BITMAP_ENTER_32);
    const _: () = assert!(BITMAP_KEYS as usize > crate::types32::SET_BITMAP_ENTER_32);
    /// Keys the bitmap workloads remove and reinsert.
    const BITMAP_CHURN: u32 = 24;
    const _: () = assert!((BITMAP_KEYS - 1) as usize > crate::types32::MAP_BITMAP_LEAVE_32);
    const _: () = assert!((BITMAP_KEYS - 1) as usize > crate::types32::SET_BITMAP_LEAVE_32);

    /// A bitmap workload key: one prefix, digits spread over the low byte.
    fn bitmap_key(i: u32) -> u32 {
        0x0042_0700 | (i * 3)
    }

    /// A reader under the map writer's overwrites, removals and reinsertions
    /// in a map bitmap leaf, which the shared writer makes in place through
    /// word stores (#1187, #1190, #1233), inside each value subarray's
    /// capacity class.
    #[test]
    #[cfg_attr(miri, ignore = "UB site tracked by .github/miri-ub-sites.json (#1190)")]
    fn map_bitmap_reader_writer() {
        let mut m = SyncExpanseMap32::with_capacity(MUTATION_HEADROOM * 2, 1);
        let (mut w, mut pool) = m.split();
        for i in 0..BITMAP_KEYS {
            w.try_insert(bitmap_key(i), i).expect("prefill");
        }
        let form = |w: &Writer32<'_, ExpanseMap32>| {
            let t = w.inner();
            trie32::terminal_form(t.arena(), &t.root_edge(), 4, bitmap_key(0))
        };
        assert_eq!(form(&w), "map bitmap leaf");
        let mut r = pool.take().expect("one reader");
        let done = AtomicBool::new(false);
        thread::scope(|s| {
            s.spawn(|| {
                for i in 0..BITMAP_CHURN {
                    assert_eq!(w.try_insert(bitmap_key(i), i + 100), Ok(Some(i)));
                    assert_eq!(w.try_remove(bitmap_key(i)), Ok(Some(i + 100)));
                    assert_eq!(w.try_insert(bitmap_key(i), i), Ok(None));
                }
                done.store(true, Ordering::Release);
            });
            s.spawn(|| {
                read_until(&done, || {
                    for i in 0..BITMAP_CHURN {
                        if let Ok(Some(v)) = r.try_get(bitmap_key(i)) {
                            assert!(v == i || v == i + 100);
                        }
                    }
                });
            });
        });
        assert_eq!(form(&w), "map bitmap leaf");
        assert_eq!(w.len(), BITMAP_KEYS as usize);
    }

    /// Writer rounds over the churn keys in [`set_bitmap_reader_writer`].
    const SET_BITMAP_ROUNDS: u32 = 4;

    /// The set form of [`map_bitmap_reader_writer`].
    #[test]
    #[cfg_attr(miri, ignore = "UB site tracked by .github/miri-ub-sites.json (#1190)")]
    fn set_bitmap_reader_writer() {
        let mut m = SyncExpanseSet32::with_capacity(MUTATION_HEADROOM * 2, 1);
        let (mut w, mut pool) = m.split();
        for i in 0..BITMAP_KEYS {
            w.try_insert(bitmap_key(i)).expect("prefill");
        }
        let form = |w: &Writer32<'_, ExpanseSet32>| {
            let t = w.inner();
            trie32::terminal_form(t.arena(), &t.root_edge(), 4, bitmap_key(0))
        };
        assert_eq!(form(&w), "set bitmap leaf");
        let mut r = pool.take().expect("one reader");
        let done = AtomicBool::new(false);
        thread::scope(|s| {
            s.spawn(|| {
                // Several rounds: the shared writer edits the leaf's bitmap
                // in place (#1233), and each edit is short, so the reader
                // needs many chances to load a word the writer stores.
                for _ in 0..SET_BITMAP_ROUNDS {
                    for i in 0..BITMAP_CHURN {
                        assert_eq!(w.try_remove(bitmap_key(i)), Ok(true));
                        assert_eq!(w.try_insert(bitmap_key(i)), Ok(true));
                    }
                }
                done.store(true, Ordering::Release);
            });
            s.spawn(|| {
                read_until(&done, || {
                    for i in 0..BITMAP_CHURN {
                        let _ = r.try_contains(bitmap_key(i));
                    }
                    for i in BITMAP_CHURN..BITMAP_KEYS {
                        assert_ne!(r.try_contains(bitmap_key(i)), Ok(false));
                    }
                });
            });
        });
        assert_eq!(form(&w), "set bitmap leaf");
        assert_eq!(w.len(), BITMAP_KEYS as usize);
    }

    /// The resize workload's key for low-byte `digit`, under one prefix.
    fn resize_key(digit: u32) -> u32 {
        0x0042_0800 | digit
    }
    /// Digits the resize workload prefills: 0..=11 fill subexpanse 0's value
    /// subarray to exactly its capacity class (12), and 32..=127 fill
    /// subexpanses 1 to 3, so the leaf is a bitmap leaf (108 keys) and stays
    /// one through the churn.
    fn resize_prefill() -> impl Iterator<Item = u32> {
        (0..12).chain(32..128)
    }
    const _: () = assert!(108 > crate::types32::MAP_BITMAP_ENTER_32);
    const _: () = assert!(107 > crate::types32::MAP_BITMAP_LEAVE_32);

    /// A reader under the map writer's in-place key-set edits of a bitmap
    /// leaf that change a value subarray's capacity class (#1233): digit 12
    /// grows subexpanse 0 from 12 to 13 values (a published replacement) and
    /// its removal shrinks it back; digit 200 creates subexpanse 6's subarray
    /// and its removal empties it; digit 40 shifts subexpanse 1 in place and
    /// resets its last slot. The reader loads the prefilled digits the shifts
    /// move, which must read their own value or report `Busy`.
    #[test]
    #[cfg_attr(miri, ignore = "UB site tracked by .github/miri-ub-sites.json (#1233)")]
    fn map_bitmap_resize_reader_writer() {
        let mut m = SyncExpanseMap32::with_capacity(MUTATION_HEADROOM * 2, 1);
        let (mut w, mut pool) = m.split();
        for d in resize_prefill() {
            w.try_insert(resize_key(d), d).expect("prefill");
        }
        let form = |w: &Writer32<'_, ExpanseMap32>| {
            let t = w.inner();
            trie32::terminal_form(t.arena(), &t.root_edge(), 4, resize_key(0))
        };
        assert_eq!(form(&w), "map bitmap leaf");
        let mut r = pool.take().expect("one reader");
        let done = AtomicBool::new(false);
        thread::scope(|s| {
            s.spawn(|| {
                for _ in 0..BITMAP_CHURN {
                    for d in [12, 200] {
                        assert_eq!(w.try_insert(resize_key(d), d), Ok(None));
                        assert_eq!(w.try_remove(resize_key(d)), Ok(Some(d)));
                    }
                    for _ in 0..4 {
                        assert_eq!(w.try_remove(resize_key(40)), Ok(Some(40)));
                        assert_eq!(w.try_insert(resize_key(40), 40), Ok(None));
                    }
                }
                done.store(true, Ordering::Release);
            });
            s.spawn(|| {
                read_until(&done, || {
                    // 41..44 sit just past the shifted slot; 63 ends
                    // subexpanse 1, whose last slot the removal of digit 40
                    // resets to filler, so it is probed repeatedly.
                    for d in (0..12).chain(41..44).chain([63; 8]) {
                        if let Ok(v) = r.try_get(resize_key(d)) {
                            assert_eq!(v, Some(d), "prefilled digit {d}");
                        }
                    }
                    for d in [12, 40, 200] {
                        if let Ok(Some(v)) = r.try_get(resize_key(d)) {
                            assert_eq!(v, d);
                        }
                    }
                });
            });
        });
        assert_eq!(form(&w), "map bitmap leaf");
        assert_eq!(w.len(), 108);
    }

    /// Top-byte digits the branch workload's root branch holds at each
    /// checkpoint: two (an `L2`), `BRANCH_L6_CAP_32`, a bitmap branch, then
    /// past `BRANCH_B_TO_UNCOMPRESSED_THRESHOLD_32`.
    const BRANCH_STEPS: [u32; 4] = [
        crate::types32::BRANCH_L2_CAP_32 as u32,
        crate::types32::BRANCH_L6_CAP_32 as u32,
        40,
        crate::types32::BRANCH_B_TO_UNCOMPRESSED_THRESHOLD_32 as u32 + 4,
    ];
    /// Remove-and-reinsert rounds per branch form.
    const BRANCH_CHURN: u32 = 12;
    /// Keys under top byte 0: a full leaf, which one more key overflows into
    /// a root branch. The writer never edits it.
    const BRANCH_LEAF: u32 = crate::types32::MAP_LEAF_MAX_32 as u32;

    /// The key under top byte `d >= 1`: one key per digit, so each of those
    /// children is an immediate and every edit the writer makes is to the root
    /// branch itself.
    fn branch_key(d: u32) -> u32 {
        (d << 24) | 0x0042_0707
    }

    /// A reader under the root branch's in-place edits and form changes: the
    /// writer grows the root through every branch form, removes and reinserts
    /// a digit in each, and shrinks it back, and edits no leaf. The leaf
    /// workloads above report their leaf sites first, so branch sites are only
    /// observable here.
    #[test]
    #[cfg_attr(miri, ignore = "UB site tracked by .github/miri-ub-sites.json (#1187)")]
    fn map_branch_reader_writer() {
        let top = *BRANCH_STEPS.last().expect("steps");
        let mut m = SyncExpanseMap32::with_capacity(MUTATION_HEADROOM * 2, 1);
        let (mut w, mut pool) = m.split();
        for i in 0..BRANCH_LEAF {
            w.try_insert(0x0042_0700 | i, i).expect("leaf prefill");
        }
        // The key that overflows the leaf: the root becomes a branch with the
        // leaf under digit 0 and an immediate under digit 1.
        w.try_insert(branch_key(1), 1).expect("overflow");
        let mut r = pool.take().expect("one reader");
        let done = AtomicBool::new(false);
        let mut forms = std::vec::Vec::new();
        thread::scope(|s| {
            s.spawn(|| {
                let mut n = 2; // digits 0 and 1 are present
                for &step in &BRANCH_STEPS {
                    while n < step {
                        assert_eq!(w.try_insert(branch_key(n), n), Ok(None));
                        n += 1;
                    }
                    // In-place removals and reinsertions in this form, repeated
                    // so the reader overlaps each of the form's stores.
                    for _ in 0..BRANCH_CHURN {
                        assert_eq!(w.try_remove(branch_key(n - 1)), Ok(Some(n - 1)));
                        assert_eq!(w.try_insert(branch_key(n - 1), n - 1), Ok(None));
                    }
                    forms.push(trie32::branch_form(&w.inner().root_edge()));
                }
                for &step in BRANCH_STEPS.iter().rev().skip(1) {
                    while n > step {
                        n -= 1;
                        assert_eq!(w.try_remove(branch_key(n)), Ok(Some(n)));
                    }
                    forms.push(trie32::branch_form(&w.inner().root_edge()));
                }
                done.store(true, Ordering::Release);
            });
            s.spawn(|| {
                read_until(&done, || {
                    for d in 1..top {
                        if let Ok(Some(v)) = r.try_get(branch_key(d)) {
                            assert_eq!(v, d);
                        }
                    }
                    // The digits the writer churns, again, since each form's
                    // in-place stores land on or next to them.
                    for &step in &BRANCH_STEPS {
                        for d in step.saturating_sub(2).max(1)..step {
                            if let Ok(Some(v)) = r.try_get(branch_key(d)) {
                                assert_eq!(v, d);
                            }
                        }
                    }
                });
            });
        });
        // Every branch form was the root at some checkpoint, so each form's
        // in-place edits ran under the reader.
        for form in ["L2", "L6", "B", "U"] {
            assert!(
                forms.contains(&Some(form)),
                "form {form} not reached: {forms:?}"
            );
        }
        assert_eq!(w.len(), (BRANCH_LEAF + BRANCH_STEPS[0] - 1) as usize);
    }

    /// The set twin of `map_reader_writer`.
    #[test]
    #[cfg_attr(miri, ignore = "UB site tracked by .github/miri-ub-sites.json (#1187)")]
    fn set_reader_writer() {
        let mut m = SyncExpanseSet32::with_capacity(MUTATION_HEADROOM * 2, 1);
        let (mut w, mut pool) = m.split();
        for i in 0..KEYS {
            w.try_insert(key(i)).expect("prefill");
        }
        let mut r = pool.take().expect("one reader");
        let done = AtomicBool::new(false);
        thread::scope(|s| {
            s.spawn(|| {
                for i in 0..KEYS {
                    assert_eq!(w.try_remove(key(i)), Ok(true));
                    assert_eq!(w.try_insert(key(i)), Ok(true));
                }
                for i in KEYS..KEYS + CHURN {
                    assert_eq!(w.try_insert(key(i)), Ok(true));
                }
                for i in KEYS..KEYS + CHURN {
                    assert_eq!(w.try_remove(key(i)), Ok(true));
                }
                done.store(true, Ordering::Release);
            });
            s.spawn(|| {
                read_until(&done, || {
                    for i in 0..KEYS + CHURN {
                        let _ = r.try_contains(key(i));
                    }
                });
            });
        });
        assert_eq!(w.len(), KEYS as usize);
    }
}
