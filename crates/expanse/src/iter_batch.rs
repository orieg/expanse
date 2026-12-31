//! Buffered-batch ascending iterators (issue #1871, shipped in #1923).
//!
//! [`SetIterBatched`] and [`MapIterBatched`] hold an inline uninitialized
//! buffer of up to `N` entries (`[MaybeUninit<...>; N]`, avoiding eager
//! stack zero-initialization on construction). `next()` and
//! [`SetIterBatched::peek`] read `buf[cur]` while `cur < len`; when the buffer
//! is drained, an out-of-line `refill` walks the trie with the forward-only
//! run walker (`iter_runs::RunIter`, from #1697) and fills the next batch
//! through `RunIter::fill`, which drains the common leaf cursors (including
//! out-of-line `drain_bitmap_map`, out-of-line `drain_bitmap_set_word64` and
//! `drain_full_expanse_word64` for full 64-key slices, and inline ALU-bounded
//! single-guard `BitmapSet` loops) in a local loop.
//! That walker reads runs of single-key immediate siblings and map/set bitmap
//! leaves in place, which [`RawIter`](crate::iter::RawIter)'s leaf cursor
//! does not. The per-key path is therefore a compare, a load and an
//! increment, and the walker's run states live in `refill` rather than in
//! `next()`.
//!
//! [`SetIterBatched`] additionally exposes buffered slice/cursor methods
//! ([`SetIterBatched::as_slice`], [`SetIterBatched::fill_buf`],
//! [`SetIterBatched::consume`], and [`SetIterBatched::peek`]) so set-algebra
//! merges can inspect the next key without wrapping in [`core::iter::Peekable`]
//! and drain contiguous buffered tails in bulk.
//!
//! These types sit **beside** [`SetIter`](crate::set::SetIter) and
//! [`MapIter`](crate::map::MapIter); neither existing `next()` path changes.
//! They are opt-in through [`ExpanseSet::iter_batched`] and
//! [`ExpanseMap::iter_batched`] (default batch of [`DEFAULT_BATCH`]), or the
//! `iter_batched_n::<N>()` forms that fix another batch size, which is the
//! ablation axis for the buffer size.
//!
//! Measured by the Callgrind arms in `benches/instructions.rs`
//! (`*_iterate_batched`, `set_or_count_batched`) and the wall-clock
//! pre-registration in `docs/BENCHMARKING.md` ("Pre-registration: the
//! buffered-batch iterator"). The first attempt (a 16-entry buffer of
//! `(key, value)` pairs) and the second attempt failed that gate; the
//! 64-entry split-buffer design with in-place bitmap and immediate-run
//! drains passed on the third attempt (#1923).
//!
//! [`ExpanseSet::iter_batched`]: crate::set::ExpanseSet::iter_batched
//! [`ExpanseMap::iter_batched`]: crate::map::ExpanseMap::iter_batched

use core::mem::MaybeUninit;

use crate::iter_runs::RunIter;
use crate::types::Key;

/// The batch size [`iter_batched`](crate::set::ExpanseSet::iter_batched)
/// uses: up to 64 entries per refill. #1871 named 16; 64 retires fewer
/// instructions per key on the 10k `map_iter` fixtures (the refill's fixed
/// cost is spread over more keys), and 128 adds little beyond it.
pub const DEFAULT_BATCH: usize = 64;

/// Ascending key iterator over an [`ExpanseSet`](crate::set::ExpanseSet)
/// that yields from an inline buffer of up to `N` keys, refilled out of line.
///
/// Yields exactly the sequence [`SetIter`](crate::set::SetIter) yields.
/// Fused: once `next()` returns `None` it keeps returning `None`.
pub struct SetIterBatched<'a, const N: usize = DEFAULT_BATCH> {
    _set: core::marker::PhantomData<&'a crate::set::ExpanseSet>,
    /// Next buffered index to yield. Invariant: `cur <= len <= N`, and
    /// `keys[..len]` is initialized.
    cur: usize,
    /// Number of keys initialized by the last refill (`len <= N`).
    len: usize,
    raw: RunIter<false>,
    keys: [MaybeUninit<Key>; N],
}

impl<'a, const N: usize> SetIterBatched<'a, N> {
    /// Wraps a forward run walker. The buffer starts empty (`cur = 0, len = 0`),
    /// so the first read performs the first refill without eagerly zeroing `keys`.
    pub(crate) fn new(raw: RunIter<false>) -> Self {
        const { assert!(N > 0, "batch size must be at least 1") };
        Self {
            _set: core::marker::PhantomData,
            cur: 0,
            len: 0,
            raw,
            #[cfg(not(feature = "ablation-zeroinit-iter-batch"))]
            keys: [MaybeUninit::uninit(); N],
            #[cfg(feature = "ablation-zeroinit-iter-batch")]
            keys: [MaybeUninit::new(0); N],
        }
    }

    /// Refills `keys[..n]` from the underlying walker, sets `self.len = n`,
    /// and returns `n` without touching `self.cur` (each caller sets `cur` to
    /// `0` or `1` once, avoiding a dead store on `refill_next`).
    ///
    /// Inlined into the three `#[inline(never)]` cold refill entry points
    /// (`refill_next`, `refill_peek`, `refill_slice`) so `Iterator::next` never
    /// pays a nested out-of-line call on every 64-key batch boundary.
    #[inline(always)]
    fn refill_buf(&mut self) -> usize {
        let keys = &mut self.keys;
        let n = self.raw.fill(N, |i, k, _| {
            debug_assert!(i < N);
            // SAFETY: `fill` passes indices below its `cap`, `N`.
            unsafe { *keys.get_unchecked_mut(i) = MaybeUninit::new(k) };
        });
        debug_assert!(n <= N);
        self.len = n;
        n
    }

    #[inline(never)]
    fn refill_slice(&mut self) {
        self.refill_buf();
        self.cur = 0;
    }

    /// Fills the buffer from the trie walk and yields its first key.
    ///
    /// Kept out of line so `next()` stays a compare, a load and an increment
    /// at every call site, including inside `Peekable`.
    #[inline(never)]
    fn refill_next(&mut self) -> Option<Key> {
        let n = self.refill_buf();
        if n == 0 {
            self.cur = 0;
            return None;
        }
        self.cur = 1;
        // SAFETY: `n >= 1`, so slot 0 was initialized by `refill_buf`.
        Some(unsafe { self.keys.get_unchecked(0).assume_init() })
    }

    /// Fills the buffer from the trie walk and returns its first key without
    /// consuming it (`cur` stays `0`).
    #[inline(never)]
    fn refill_peek(&mut self) -> Option<Key> {
        let n = self.refill_buf();
        self.cur = 0;
        if n == 0 {
            return None;
        }
        // SAFETY: `n >= 1`, so slot 0 was initialized by `refill_buf`.
        Some(unsafe { self.keys.get_unchecked(0).assume_init() })
    }

    /// Returns the currently buffered, unconsumed ascending keys without
    /// walking the trie.
    ///
    /// May return an empty slice either when the current batch has been
    /// consumed or when the iterator is exhausted; call [`Self::fill_buf`] to
    /// refill when empty.
    #[inline(always)]
    #[must_use]
    pub fn as_slice(&self) -> &[Key] {
        debug_assert!(self.cur <= self.len && self.len <= N);
        // SAFETY: `0 <= self.cur <= self.len <= N`, and the first `self.len`
        // slots of `self.keys` were initialized by `refill_buf`.
        unsafe {
            core::slice::from_raw_parts(
                self.keys.as_ptr().cast::<Key>().add(self.cur),
                self.len - self.cur,
            )
        }
    }

    /// Returns the buffered ascending keys, refilling out of line if the
    /// current batch is empty. An empty returned slice means the iterator is
    /// exhausted.
    #[inline]
    pub fn fill_buf(&mut self) -> &[Key] {
        if self.cur >= self.len {
            self.refill_slice();
        }
        self.as_slice()
    }

    /// Marks `amt` keys at the front of [`Self::as_slice`] as consumed.
    ///
    /// # Panics
    ///
    /// Panics if `amt > self.as_slice().len()`.
    #[inline(always)]
    pub fn consume(&mut self, amt: usize) {
        assert!(
            amt <= self.len - self.cur,
            "SetIterBatched::consume({amt}) exceeds buffered slice length {}",
            self.len - self.cur
        );
        self.cur += amt;
    }

    /// Returns the next ascending key without advancing the iterator,
    /// avoiding [`core::iter::Peekable`]'s extra `Option<Option<Key>>` wrapper.
    #[inline(always)]
    pub fn peek(&mut self) -> Option<Key> {
        if self.cur < self.len {
            debug_assert!(self.len <= N);
            // SAFETY: `cur < len <= N` and `keys[..len]` was initialized by
            // `refill_buf`.
            Some(unsafe { self.keys.get_unchecked(self.cur).assume_init() })
        } else {
            self.refill_peek()
        }
    }
}

impl<const N: usize> Iterator for SetIterBatched<'_, N> {
    type Item = Key;

    #[inline(always)]
    fn next(&mut self) -> Option<Key> {
        if self.cur < self.len {
            debug_assert!(self.len <= N);
            // SAFETY: `cur < len` and `refill_buf` only ever sets
            // `len <= N` (`RunIter::fill` returns at most its `cap`, `N`),
            // initializing `keys[..len]`.
            let k = unsafe { self.keys.get_unchecked(self.cur).assume_init() };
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
    /// Next buffered index to yield. Invariant: `cur <= len <= N`, and
    /// `keys[..len]` / `vals[..len]` are initialized.
    cur: usize,
    /// Number of entries initialized by the last refill (`len <= N`).
    len: usize,
    raw: RunIter<true>,
    /// Buffered keys; `vals[i]` is the value of `keys[i]`. Two arrays rather
    /// than one of pairs, so an element is addressed with an 8-byte scale.
    keys: [MaybeUninit<Key>; N],
    vals: [MaybeUninit<u64>; N],
}

impl<'a, const N: usize> MapIterBatched<'a, N> {
    /// Wraps a forward run walker. The buffer starts empty (`cur = 0, len = 0`),
    /// so the first `next()` performs the first refill without eagerly zeroing
    /// `keys` or `vals`.
    pub(crate) fn new(raw: RunIter<true>) -> Self {
        const { assert!(N > 0, "batch size must be at least 1") };
        Self {
            _map: core::marker::PhantomData,
            cur: 0,
            len: 0,
            raw,
            #[cfg(not(feature = "ablation-zeroinit-iter-batch"))]
            keys: [MaybeUninit::uninit(); N],
            #[cfg(feature = "ablation-zeroinit-iter-batch")]
            keys: [MaybeUninit::new(0); N],
            #[cfg(not(feature = "ablation-zeroinit-iter-batch"))]
            vals: [MaybeUninit::uninit(); N],
            #[cfg(feature = "ablation-zeroinit-iter-batch")]
            vals: [MaybeUninit::new(0); N],
        }
    }

    /// Fills the buffer from the trie walk and yields its first entry.
    #[inline(never)]
    fn refill_next(&mut self) -> Option<(Key, u64)> {
        let (keys, vals) = (&mut self.keys, &mut self.vals);
        let n = self.raw.fill(N, |i, k, v| {
            debug_assert!(i < N);
            // SAFETY: `fill` passes indices below its `cap`, `N`.
            unsafe {
                *keys.get_unchecked_mut(i) = MaybeUninit::new(k);
                *vals.get_unchecked_mut(i) = MaybeUninit::new(v);
            }
        });
        debug_assert!(n <= N);
        self.len = n;
        if n == 0 {
            self.cur = 0;
            return None;
        }
        self.cur = 1;
        // SAFETY: `n >= 1`, so slot 0 of both `keys` and `vals` was initialized above.
        Some(unsafe {
            (
                self.keys.get_unchecked(0).assume_init(),
                self.vals.get_unchecked(0).assume_init(),
            )
        })
    }
}

impl<const N: usize> Iterator for MapIterBatched<'_, N> {
    type Item = (Key, u64);

    #[inline(always)]
    fn next(&mut self) -> Option<(Key, u64)> {
        if self.cur < self.len {
            debug_assert!(self.len <= N);
            // SAFETY: `cur < len` and `refill_next` only ever sets
            // `len <= N` (`RunIter::fill` returns at most its `cap`, `N`),
            // initializing `keys[..len]` and `vals[..len]`.
            let e = unsafe {
                (
                    self.keys.get_unchecked(self.cur).assume_init(),
                    self.vals.get_unchecked(self.cur).assume_init(),
                )
            };
            self.cur += 1;
            Some(e)
        } else {
            self.refill_next()
        }
    }
}

impl<const N: usize> core::iter::FusedIterator for MapIterBatched<'_, N> {}

#[cfg(test)]
mod tests {
    #[cfg(not(feature = "std"))]
    use alloc::vec::Vec;
    #[cfg(feature = "std")]
    use std::vec::Vec;

    use crate::map::ExpanseMap;
    use crate::set::ExpanseSet;

    fn drain_via_slice_and_peek<const N: usize>(set: &ExpanseSet) -> Vec<u64> {
        let mut it = set.iter_batched_n::<N>();
        let mut out = Vec::new();
        let mut step = 0usize;
        loop {
            match step % 3 {
                0 => {
                    let Some(k) = it.peek() else {
                        assert!(it.as_slice().is_empty());
                        assert_eq!(it.next(), None);
                        break;
                    };
                    assert_eq!(it.peek(), Some(k));
                    assert_eq!(it.as_slice().first().copied(), Some(k));
                    assert_eq!(it.next(), Some(k));
                    out.push(k);
                }
                1 => {
                    let buf = it.fill_buf();
                    if buf.is_empty() {
                        assert_eq!(it.peek(), None);
                        break;
                    }
                    let take = (buf.len() / 2).max(1);
                    out.extend_from_slice(&buf[..take]);
                    it.consume(take);
                }
                _ => {
                    let Some(k) = it.next() else {
                        assert!(it.fill_buf().is_empty());
                        break;
                    };
                    out.push(k);
                }
            }
            step += 1;
        }
        out
    }

    /// Miri-compatible test covering `MaybeUninit` initialization boundaries,
    /// zero-SWAR `BitmapSet` draining (out-of-line `drain_bitmap_set_word64`
    /// full 64-bit words, ALU-bounded guaranteed-fit partial words, and
    /// `avail < 64` boundary words), `as_slice`, `fill_buf`, `consume`, and
    /// `peek`.
    #[test]
    fn maybe_uninit_and_bitmap_set_cursor_parity() {
        let mut set = ExpanseSet::new();
        let mut map = ExpanseMap::new();
        // 1a. True skipping 256-key LeafBitmap1 (`0xCAFE_BEEF_1234_0000..+256`
        //     whose nearest sibling differs in the top byte, so the leaf skips
        //     intermediate levels and stays a `LeafBitmap1(256)`).
        for k in 0..256u64 {
            let sk = 0xCAFE_BEEF_1234_0000 | k;
            set.insert(sk);
            map.insert(sk, !sk);
        }
        // 1b. Non-full 192-key LeafBitmap1 (`words[0..3] == u64::MAX`,
        //     `words[3] == 0`, so `pop < 256` stays `LeafBitmap1` at level 1
        //     and hits the `w == u64::MAX && avail >= 64` fast path).
        for k in 0x1000u64..(0x1000 + 192) {
            set.insert(k);
            map.insert(k, !k);
        }
        set.insert(0x9000_0000);
        map.insert(0x9000_0000, !0x9000_0000);
        // 2a. Partial LeafBitmap1 (`pop = 40 > LEAF1_CAP`, strided keys across
        //     words 0..4 with word 2 left empty).
        for i in 0..20u64 {
            let k0 = 0x2000 | (i * 3);
            let k3 = 0x2000 | 192 | (i * 3);
            set.insert(k0);
            set.insert(k3);
            map.insert(k0, !k0);
            map.insert(k3, !k3);
        }
        // 2b. High-bit sparse word inside a `LeafBitmap1` (`0x4000` leaf:
        //     34 keys in word 0 + `{0, 63}` in word 1, so under `N = 40`,
        //     draining word 0 leaves `avail = 6 < 64`, while word 1 has
        //     `64 - leading_zeros(w) = 64 > avail` yet `popcount(w) = 2 < avail`).
        for b in 0..34u64 {
            let k = 0x4000 | b;
            set.insert(k);
            map.insert(k, !k);
        }
        for &b in &[64u64, 127u64, 128u64, 191u64] {
            let k = 0x4000 | b;
            set.insert(k);
            map.insert(k, !k);
        }
        // 3. Linear leaf (`pop = 10`) and single-key immediates.
        for i in 0..10u64 {
            let k = 0x3000 | (i * 5);
            set.insert(k);
            map.insert(k, !k);
        }
        for i in 0..16u64 {
            let k = (i + 1) << 48;
            set.insert(k);
            map.insert(k, !k);
        }
        // 4. Non-skipping level-1 FullExpanse (`0..256` alongside `256`).
        for k in 0..=256u64 {
            set.insert(k);
            map.insert(k, !k);
        }

        let want_s: Vec<u64> = set.iter().collect();
        let want_m: Vec<(u64, u64)> = map.iter().collect();

        assert_eq!(drain_via_slice_and_peek::<1>(&set), want_s);
        assert_eq!(drain_via_slice_and_peek::<3>(&set), want_s);
        assert_eq!(drain_via_slice_and_peek::<16>(&set), want_s);
        assert_eq!(drain_via_slice_and_peek::<40>(&set), want_s);
        assert_eq!(drain_via_slice_and_peek::<64>(&set), want_s);
        assert_eq!(drain_via_slice_and_peek::<97>(&set), want_s);

        assert_eq!(map.iter_batched_n::<1>().collect::<Vec<_>>(), want_m);
        assert_eq!(map.iter_batched_n::<16>().collect::<Vec<_>>(), want_m);
        assert_eq!(map.iter_batched_n::<40>().collect::<Vec<_>>(), want_m);
        assert_eq!(map.iter_batched().collect::<Vec<_>>(), want_m);

        // Empty set/map never reads uninitialized slots.
        let empty_s = ExpanseSet::new();
        let mut eit = empty_s.iter_batched();
        assert_eq!(eit.as_slice(), &[]);
        assert_eq!(eit.peek(), None);
        assert_eq!(eit.fill_buf(), &[]);
        eit.consume(0);
        assert_eq!(eit.next(), None);

        let empty_m = ExpanseMap::new();
        assert_eq!(empty_m.iter_batched().next(), None);
    }

    #[test]
    #[should_panic(expected = "exceeds buffered slice length")]
    fn consume_past_buffered_len_panics() {
        let mut set = ExpanseSet::new();
        for k in 0..10u64 {
            set.insert(k);
        }
        let mut it = set.iter_batched_n::<4>();
        assert_eq!(it.fill_buf().len(), 4);
        it.consume(5);
    }

    /// Runs under default, `--features ablation-zeroinit-iter-batch`,
    /// `--features ablation-naive-bitmap-set`, and both combined.
    #[test]
    fn ablation_iter_batch_inverses_parity() {
        let mut set = ExpanseSet::new();
        let mut map = ExpanseMap::new();
        for k in 0..256u64 {
            let sk = 0xCAFE_BEEF_1234_0000 | k;
            set.insert(sk);
            map.insert(sk, !sk);
        }
        for k in 0..300u64 {
            set.insert(k * 3);
            map.insert(k * 3, !(k * 3));
        }
        let want_s: Vec<u64> = set.iter().collect();
        let want_m: Vec<(u64, u64)> = map.iter().collect();
        assert_eq!(drain_via_slice_and_peek::<40>(&set), want_s);
        assert_eq!(set.iter_batched().collect::<Vec<_>>(), want_s);
        assert_eq!(map.iter_batched().collect::<Vec<_>>(), want_m);
    }

    /// Boundary test for every clause of the ALU guaranteed-fit `BitmapSet`
    /// predicate at `N = 64`:
    /// 1. `avail == 63` with `w == u64::MAX` (64 bits > 63 slots remaining).
    /// 2. `avail == 32` with `w = 0x5555_5555_5555_5557` (33 bits, adjacent bits set)
    ///    and `w = 0x5555_5555_5555_5555` (32 bits, non-adjacent).
    /// 3. `avail == 31` with `w = 0x0000_0000_FFFF_FFFF` (32 bits, bit 0 set)
    ///    and `w = 0x0000_0000_FFFF_FFFE` (31 bits, bit 0 clear).
    #[test]
    fn bitmap_set_fit_predicate_boundaries() {
        let mut set = ExpanseSet::new();
        // Anchor top digit so each prefix below stays a distinct level-1 LeafBitmap1.
        set.insert(0xFF00_0000_0000_0000);

        // Leaf A (`0x0100_0000`): word 0 has 1 key (`n = 1, avail = 63` after `next()`),
        // word 1 is `u64::MAX` (64 bits, must spill 1 bit into next refill), word 2 has 1 key.
        set.insert(0x0100_0000);
        for b in 64..128u64 {
            set.insert(0x0100_0000 | b);
        }
        set.insert(0x0100_0000 | 128);

        // Leaf B (`0x0200_0000`): word 0 has 32 keys (`n = 32, avail = 32` entering word 1),
        // word 1 is `0x5555_5555_5555_5557` (33 bits: `(w & (w >> 1)) != 0`, must spill 1 bit),
        // word 2 is `0x5555_5555_5555_5555` (32 bits: `(w & (w >> 1)) == 0`, fits at `avail >= 32`).
        for b in 0..32u64 {
            set.insert(0x0200_0000 | b);
        }
        let w1_33 = 0x5555_5555_5555_5557u64;
        let w2_32 = 0x5555_5555_5555_5555u64;
        for b in 0..64u64 {
            if (w1_33 >> b) & 1 != 0 {
                set.insert(0x0200_0000 | 64 | b);
            }
            if (w2_32 >> b) & 1 != 0 {
                set.insert(0x0200_0000 | 128 | b);
            }
        }

        // Leaf C (`0x0300_0000`): word 0 has 33 keys (`n = 33, avail = 31` entering word 1),
        // word 1 is `0x0000_0000_FFFF_FFFF` (32 bits, bit 0 set -> must spill 1 bit),
        // word 2 is `0x0000_0000_FFFF_FFFE` (31 bits, bit 0 clear -> fits at `avail == 31`).
        for b in 0..33u64 {
            set.insert(0x0300_0000 | b);
        }
        for b in 0..32u64 {
            set.insert(0x0300_0000 | 64 | b);
        }
        for b in 1..32u64 {
            set.insert(0x0300_0000 | 128 | b);
        }

        let want: Vec<u64> = set.iter().collect();
        assert_eq!(set.iter_batched_n::<64>().collect::<Vec<_>>(), want);
        assert_eq!(drain_via_slice_and_peek::<64>(&set), want);
        assert_eq!(drain_via_slice_and_peek::<32>(&set), want);
        assert_eq!(drain_via_slice_and_peek::<31>(&set), want);
    }

    /// Boundary test for `drain_full_expanse_word64` across multi-batch
    /// `FullExpanse` leaves, `n = 1` (`avail = 63`) entry offsets, and the
    /// wrapping `hi == 0` top-of-keyspace expanse (`(u64::MAX - 255)..=u64::MAX`).
    #[test]
    fn full_expanse_word64_wrap_and_partial_boundaries() {
        let mut set = ExpanseSet::new();
        // `511 % 64 == 63`: `0..256` is a real level-1 `FullExpanse` (sibling
        // `256..511` sits in the same level-2 branch with zero skip). After
        // `0..511` (`511` keys), batch 8 consumes `0x1000_0000` (`1` key via
        // `next()`), batches 9..=11 consume `3 * 64 = 192` keys of the level-1
        // `FullExpanse` `0x1000_0000..0x1000_0100` (non-skipping because sibling
        // `0x1000_0100` shares its level-2 branch), leaving `(*hi).wrapping_sub(k) == 63`
        // at the start of batch 12 (`n = 0, cap - n = 64`). Likewise `u64::MAX - 256`
        // forces `(u64::MAX - 255)..=u64::MAX` to be a real level-1 `FullExpanse`
        // with wrapping `hi == 0`.
        for k in 0..511u64 {
            set.insert(k);
        }
        set.insert(0x1000_0100);
        set.insert(u64::MAX - 256);
        for k in 0..256u64 {
            set.insert(0x1000_0000 | k);
            set.insert((u64::MAX - 255) + k);
        }
        assert!(
            set.stats().node_counts.full_expanse >= 3,
            "expected >= 3 real FullExpanse edges"
        );

        let want: Vec<u64> = set.iter().collect();
        assert_eq!(want.len(), 511 + 256 + 256 + 2);
        assert_eq!(*want.last().unwrap(), u64::MAX);
        assert_eq!(
            set.iter_batched_n::<64>()
                .take(want.len() + 8)
                .collect::<Vec<_>>(),
            want
        );
        assert_eq!(drain_via_slice_and_peek::<64>(&set), want);
        assert_eq!(drain_via_slice_and_peek::<31>(&set), want);
    }
}
