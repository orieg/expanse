//! Buffered-batch ascending iterators (issue #1871, a candidate).
//!
//! [`SetIterBatched`] and [`MapIterBatched`] hold an inline buffer of up to
//! `N` entries. `next()` reads `buf[cur]` while `cur < len`; when the buffer
//! is drained, an out-of-line `refill` walks the trie with the forward-only
//! run walker (`iter_runs::RunIter`, from #1697) and fills the next batch.
//! That walker reads runs of single-key immediate siblings and map bitmap
//! leaves in place, which [`RawIter`](crate::iter::RawIter)'s leaf cursor
//! does not. The per-key path is therefore a compare, a load and an
//! increment, and the walker's run states live in `refill` rather than in
//! `next()`.
//!
//! These types sit **beside** [`SetIter`](crate::set::SetIter) and
//! [`MapIter`](crate::map::MapIter); neither existing `next()` path changes.
//! They are opt-in through [`ExpanseSet::iter_batched`] and
//! [`ExpanseMap::iter_batched`] (default batch of [`DEFAULT_BATCH`]), or the
//! `iter_batched_n::<N>()` forms that fix another batch size, which is the
//! ablation axis for the buffer size.
//!
//! Whether the buffer and the refill call cost less than they save is
//! **unmeasured**: the Callgrind arms in `benches/instructions.rs`
//! (`*_iterate_batched`, `set_or_count_batched`) are the instrument, and the
//! pre-registration on #1871 decides the verdict.
//!
//! [`ExpanseSet::iter_batched`]: crate::set::ExpanseSet::iter_batched
//! [`ExpanseMap::iter_batched`]: crate::map::ExpanseMap::iter_batched

use crate::iter_runs::RunIter;
use crate::types::Key;

/// The batch size [`iter_batched`](crate::set::ExpanseSet::iter_batched)
/// uses: up to 16 entries per refill, as named on #1871.
pub const DEFAULT_BATCH: usize = 16;

/// Ascending key iterator over an [`ExpanseSet`](crate::set::ExpanseSet)
/// that yields from an inline buffer of up to `N` keys, refilled out of line.
///
/// Yields exactly the sequence [`SetIter`](crate::set::SetIter) yields.
/// Fused: once `next()` returns `None` it keeps returning `None`.
pub struct SetIterBatched<'a, const N: usize = DEFAULT_BATCH> {
    _set: core::marker::PhantomData<&'a crate::set::ExpanseSet>,
    /// Next buffered index to yield. Invariant: `cur <= len <= N`.
    cur: usize,
    /// Number of keys buffered by the last refill.
    len: usize,
    raw: RunIter<false>,
    keys: [Key; N],
}

impl<'a, const N: usize> SetIterBatched<'a, N> {
    /// Wraps a forward run walker. The buffer starts empty, so the first
    /// `next()` performs the first refill.
    pub(crate) fn new(raw: RunIter<false>) -> Self {
        const { assert!(N > 0, "batch size must be at least 1") };
        Self {
            _set: core::marker::PhantomData,
            cur: 0,
            len: 0,
            raw,
            keys: [0; N],
        }
    }

    /// Fills the buffer from the trie walk and yields its first key.
    ///
    /// Kept out of line so `next()` stays a compare, a load and an increment
    /// at every call site, including inside `Peekable`.
    #[inline(never)]
    fn refill_next(&mut self) -> Option<Key> {
        let mut n = 0;
        while n < N {
            match self.raw.next() {
                Some((k, _)) => {
                    self.keys[n] = k;
                    n += 1;
                }
                None => break,
            }
        }
        self.len = n;
        if n == 0 {
            self.cur = 0;
            return None;
        }
        self.cur = 1;
        Some(self.keys[0])
    }
}

impl<const N: usize> Iterator for SetIterBatched<'_, N> {
    type Item = Key;

    #[inline(always)]
    fn next(&mut self) -> Option<Key> {
        if self.cur < self.len {
            debug_assert!(self.len <= N);
            // SAFETY: `cur < len` and `refill_next` only ever sets
            // `len <= N` (its loop stops at `n == N`), so `cur < N` is in
            // bounds of `keys: [Key; N]`.
            let k = unsafe { *self.keys.get_unchecked(self.cur) };
            self.cur += 1;
            Some(k)
        } else {
            self.refill_next()
        }
    }
}

impl<const N: usize> core::iter::FusedIterator for SetIterBatched<'_, N> {}

/// Ascending `(key, value)` iterator over an
/// [`ExpanseMap`](crate::map::ExpanseMap) that yields from an inline buffer
/// of up to `N` entries, refilled out of line.
///
/// Yields exactly the sequence [`MapIter`](crate::map::MapIter) yields.
/// Fused: once `next()` returns `None` it keeps returning `None`.
pub struct MapIterBatched<'a, const N: usize = DEFAULT_BATCH> {
    _map: core::marker::PhantomData<&'a crate::map::ExpanseMap>,
    /// Next buffered index to yield. Invariant: `cur <= len <= N`.
    cur: usize,
    /// Number of entries buffered by the last refill.
    len: usize,
    raw: RunIter<true>,
    entries: [(Key, u64); N],
}

impl<'a, const N: usize> MapIterBatched<'a, N> {
    /// Wraps a forward run walker. The buffer starts empty, so the first
    /// `next()` performs the first refill.
    pub(crate) fn new(raw: RunIter<true>) -> Self {
        const { assert!(N > 0, "batch size must be at least 1") };
        Self {
            _map: core::marker::PhantomData,
            cur: 0,
            len: 0,
            raw,
            entries: [(0, 0); N],
        }
    }

    /// Fills the buffer from the trie walk and yields its first entry.
    #[inline(never)]
    fn refill_next(&mut self) -> Option<(Key, u64)> {
        let mut n = 0;
        while n < N {
            match self.raw.next() {
                Some(e) => {
                    self.entries[n] = e;
                    n += 1;
                }
                None => break,
            }
        }
        self.len = n;
        if n == 0 {
            self.cur = 0;
            return None;
        }
        self.cur = 1;
        Some(self.entries[0])
    }
}

impl<const N: usize> Iterator for MapIterBatched<'_, N> {
    type Item = (Key, u64);

    #[inline(always)]
    fn next(&mut self) -> Option<(Key, u64)> {
        if self.cur < self.len {
            debug_assert!(self.len <= N);
            // SAFETY: `cur < len` and `refill_next` only ever sets
            // `len <= N`, so `cur < N` is in bounds of `entries`.
            let e = unsafe { *self.entries.get_unchecked(self.cur) };
            self.cur += 1;
            Some(e)
        } else {
            self.refill_next()
        }
    }
}

impl<const N: usize> core::iter::FusedIterator for MapIterBatched<'_, N> {}
