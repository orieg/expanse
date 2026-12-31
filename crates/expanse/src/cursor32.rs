//! Stateful ordered cursors for the 32-bit twins (issue #340).
//!
//! [`SetCursor32`] / [`MapCursor32`] present the same `current` / `advance_to`
//! / `next` skip-scan surface as the 64-bit [`crate::cursor`] cursors, so
//! callers can be written once against either width.
//!
//! Sequential stepping and forward skips are both path-reusing (#614, #1962):
//! [`SetCursor32`] and [`MapCursor32`] hold the 32-bit trie's stack iterator
//! (`trie32::RawIter32`), so `next` is a leaf index bump or one child lookup
//! at a branch already in hand, and `advance_to` repositions in place via
//! `RawIter32::seek_forward` — leaf-locally when `target` lies inside the
//! current leaf's expanse, or from the deepest covering ancestor frame on the
//! stack, matching the 64-bit [`crate::cursor`] cursors (`docs/ALGORITHMS.md`
//! §3.5). The diagnostic feature `ablation-root-seek-cursor32` restores the
//! pre-#1962 root-re-descent skip path for interventional comparison.
//!
//! On 32-bit targets these types are also re-exported at the crate root as the
//! unsuffixed `SetCursor` / `MapCursor` (mirroring the `ExpanseSet32` →
//! `ExpanseSet` re-point), so downstream code names the same cursor types on
//! either width.

use crate::map32::ExpanseMap32;
use crate::set32::ExpanseSet32;
use crate::types32::{Key32, Value32};

/// A stateful, forward-only ordered cursor over an [`ExpanseSet32`].
///
/// See the [module docs](self): both `next` and `advance_to` reuse the held
/// descent path (`RawIter32::seek_forward`).
pub struct SetCursor32<'a> {
    #[cfg(feature = "ablation-root-seek-cursor32")]
    set: &'a ExpanseSet32,
    front: Option<Key32>,
    /// The held descent path, positioned to yield the key after `front`.
    #[cfg(not(feature = "ablation-root-seek-cursor32"))]
    walk: crate::trie32::RawIter32<'a>,
    #[cfg(feature = "ablation-root-seek-cursor32")]
    walk: Option<crate::trie32::RawIter32<'a>>,
}

impl<'a> SetCursor32<'a> {
    #[cfg(not(feature = "ablation-root-seek-cursor32"))]
    #[inline]
    pub(crate) fn from_start(set: &'a ExpanseSet32, start: Key32) -> Self {
        let mut walk = crate::trie32::RawIter32::new(set.arena(), set.root_edge(), 4, start);
        let front = walk.next().map(|(k, _)| k);
        Self { front, walk }
    }

    #[cfg(feature = "ablation-root-seek-cursor32")]
    #[inline]
    pub(crate) fn new(set: &'a ExpanseSet32, front: Option<Key32>) -> Self {
        Self {
            set,
            front,
            walk: None,
        }
    }

    /// Smallest key `>= bound`, via the stateless primitives.
    #[cfg(feature = "ablation-root-seek-cursor32")]
    #[inline]
    fn seek(set: &ExpanseSet32, bound: Key32) -> Option<Key32> {
        match bound.checked_sub(1) {
            Some(b) => set.next(b),
            None => set.first(),
        }
    }

    /// The key at the cursor's current position, or `None` past the end.
    #[inline]
    #[must_use]
    pub fn current(&self) -> Option<Key32> {
        self.front
    }

    /// Advances to and returns the smallest key `>= target` that is `>=` the
    /// cursor's current position; `None` once the set is exhausted. Targets are
    /// expected non-decreasing; a `target` at or below the current key returns
    /// it without moving.
    #[inline]
    pub fn advance_to(&mut self, target: Key32) -> Option<Key32> {
        match self.front {
            Some(k) if k >= target => self.front,
            Some(_) => {
                #[cfg(not(feature = "ablation-root-seek-cursor32"))]
                {
                    self.walk.seek_forward(target);
                    self.front = self.walk.next().map(|(k, _)| k);
                    self.front
                }
                #[cfg(feature = "ablation-root-seek-cursor32")]
                {
                    self.walk = None;
                    self.front = Self::seek(self.set, target);
                    self.front
                }
            }
            None => None,
        }
    }

    /// Returns the current key and advances one step; `None` past the end.
    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<Key32> {
        let cur = self.front?;
        #[cfg(not(feature = "ablation-root-seek-cursor32"))]
        {
            self.front = self.walk.next().map(|(k, _)| k);
            Some(cur)
        }
        #[cfg(feature = "ablation-root-seek-cursor32")]
        {
            let Some(from) = cur.checked_add(1) else {
                self.front = None;
                self.walk = None;
                return Some(cur);
            };
            let set = self.set;
            let walk = self.walk.get_or_insert_with(|| {
                crate::trie32::RawIter32::new(set.arena(), set.root_edge(), 4, from)
            });
            self.front = walk.next().map(|(k, _)| k);
            Some(cur)
        }
    }
}

/// A stateful, forward-only ordered cursor over an [`ExpanseMap32`], yielding
/// `(key, value)`. See [`SetCursor32`] and the [module docs](self).
pub struct MapCursor32<'a> {
    #[cfg(feature = "ablation-root-seek-cursor32")]
    map: &'a ExpanseMap32,
    front: Option<(Key32, Value32)>,
    /// The held descent path, positioned to yield the entry after `front`.
    #[cfg(not(feature = "ablation-root-seek-cursor32"))]
    walk: crate::trie32::RawIter32<'a>,
    #[cfg(feature = "ablation-root-seek-cursor32")]
    walk: Option<crate::trie32::RawIter32<'a>>,
}

impl<'a> MapCursor32<'a> {
    #[cfg(not(feature = "ablation-root-seek-cursor32"))]
    #[inline]
    pub(crate) fn from_start(map: &'a ExpanseMap32, start: Key32) -> Self {
        let mut walk = crate::trie32::RawIter32::new(map.arena(), map.root_edge(), 4, start);
        let front = walk.next();
        Self { front, walk }
    }

    #[cfg(feature = "ablation-root-seek-cursor32")]
    #[inline]
    pub(crate) fn new(map: &'a ExpanseMap32, front: Option<(Key32, Value32)>) -> Self {
        Self {
            map,
            front,
            walk: None,
        }
    }

    #[cfg(feature = "ablation-root-seek-cursor32")]
    #[inline]
    fn seek(map: &ExpanseMap32, bound: Key32) -> Option<(Key32, Value32)> {
        match bound.checked_sub(1) {
            Some(b) => map.next(b),
            None => map.first(),
        }
    }

    /// The `(key, value)` at the cursor's current position, or `None`.
    #[inline]
    #[must_use]
    pub fn current(&self) -> Option<(Key32, Value32)> {
        self.front
    }

    /// Advances to and returns the entry with the smallest key `>= target` that
    /// is `>=` the cursor's current position; `None` once exhausted.
    #[inline]
    pub fn advance_to(&mut self, target: Key32) -> Option<(Key32, Value32)> {
        match self.front {
            Some((k, _)) if k >= target => self.front,
            Some(_) => {
                #[cfg(not(feature = "ablation-root-seek-cursor32"))]
                {
                    self.walk.seek_forward(target);
                    self.front = self.walk.next();
                    self.front
                }
                #[cfg(feature = "ablation-root-seek-cursor32")]
                {
                    self.walk = None;
                    self.front = Self::seek(self.map, target);
                    self.front
                }
            }
            None => None,
        }
    }

    /// Returns the current entry and advances one step; `None` past the end.
    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<(Key32, Value32)> {
        let cur = self.front?;
        #[cfg(not(feature = "ablation-root-seek-cursor32"))]
        {
            self.front = self.walk.next();
            Some(cur)
        }
        #[cfg(feature = "ablation-root-seek-cursor32")]
        {
            let Some(from) = cur.0.checked_add(1) else {
                self.front = None;
                self.walk = None;
                return Some(cur);
            };
            let map = self.map;
            let walk = self.walk.get_or_insert_with(|| {
                crate::trie32::RawIter32::new(map.arena(), map.root_edge(), 4, from)
            });
            self.front = walk.next();
            Some(cur)
        }
    }
}

/// A stateful, forward-only ordered cursor over a bounded range of an [`ExpanseMap32`],
/// yielding `(key, value)`. See [`SetCursor32`] and the [module docs](self).
///
/// Construct with [`ExpanseMap32::range_cursor`](ExpanseMap32::range_cursor).
pub struct MapRangeCursor32<'a> {
    cur: Option<MapCursor32<'a>>,
    end: Key32,
}

impl<'a> MapRangeCursor32<'a> {
    #[inline]
    pub(crate) fn new(cur: MapCursor32<'a>, end: Key32) -> Self {
        Self {
            cur: Some(cur),
            end,
        }
    }

    #[inline]
    pub(crate) fn empty(end: Key32) -> Self {
        Self { cur: None, end }
    }

    /// The upper inclusive bound for this cursor.
    #[inline]
    #[must_use]
    pub fn end_bound(&self) -> Key32 {
        self.end
    }

    /// The `(key, value)` at the cursor's current position, or `None`.
    #[inline]
    #[must_use]
    pub fn current(&self) -> Option<(Key32, Value32)> {
        match self.cur.as_ref()?.current() {
            Some((k, v)) if k <= self.end => Some((k, v)),
            _ => None,
        }
    }

    /// Advances to and returns the entry with the smallest key `>= target` that
    /// is `>=` the cursor's current position and `<= end_bound()`; `None` once exhausted.
    #[inline]
    pub fn advance_to(&mut self, target: Key32) -> Option<(Key32, Value32)> {
        if target > self.end {
            // Nothing at or after `target` is in range: the cursor is done.
            self.cur = None;
            return None;
        }
        let cur = self.cur.as_mut()?;
        match cur.advance_to(target) {
            Some((k, v)) if k <= self.end => Some((k, v)),
            _ => None,
        }
    }

    /// Returns the current entry and advances one step; `None` past the end.
    #[inline]
    #[allow(clippy::should_implement_trait)] // discipline:allow(suppression-delta): clippy::should_implement_trait inherent cursor next
    pub fn next(&mut self) -> Option<(Key32, Value32)> {
        let cur = self.cur.as_mut()?;
        match cur.current() {
            Some((k, _)) if k <= self.end => cur.next(),
            _ => None,
        }
    }
}

impl<'a> Iterator for MapRangeCursor32<'a> {
    type Item = (Key32, Value32);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        MapRangeCursor32::next(self)
    }
}

impl ExpanseSet32 {
    /// Creates a stateful forward [`SetCursor32`] positioned at the first key.
    /// See [`crate::cursor32`] for the path-reusing skip-scan contract.
    #[inline]
    #[must_use]
    pub fn cursor(&self) -> SetCursor32<'_> {
        #[cfg(not(feature = "ablation-root-seek-cursor32"))]
        {
            SetCursor32::from_start(self, 0)
        }
        #[cfg(feature = "ablation-root-seek-cursor32")]
        {
            SetCursor32::new(self, self.first())
        }
    }

    /// Creates a [`SetCursor32`] positioned at the smallest key `>= start`.
    #[inline]
    #[must_use]
    pub fn cursor_from(&self, start: Key32) -> SetCursor32<'_> {
        #[cfg(not(feature = "ablation-root-seek-cursor32"))]
        {
            SetCursor32::from_start(self, start)
        }
        #[cfg(feature = "ablation-root-seek-cursor32")]
        {
            let front = SetCursor32::seek(self, start);
            SetCursor32::new(self, front)
        }
    }
}

impl ExpanseMap32 {
    /// Creates a stateful forward [`MapCursor32`] positioned at the first
    /// entry. See [`crate::cursor32`] for the path-reusing skip-scan contract.
    #[inline]
    #[must_use]
    pub fn cursor(&self) -> MapCursor32<'_> {
        #[cfg(not(feature = "ablation-root-seek-cursor32"))]
        {
            MapCursor32::from_start(self, 0)
        }
        #[cfg(feature = "ablation-root-seek-cursor32")]
        {
            MapCursor32::new(self, self.first())
        }
    }

    /// Creates a [`MapCursor32`] positioned at the smallest key `>= start`.
    #[inline]
    #[must_use]
    pub fn cursor_from(&self, start: Key32) -> MapCursor32<'_> {
        #[cfg(not(feature = "ablation-root-seek-cursor32"))]
        {
            MapCursor32::from_start(self, start)
        }
        #[cfg(feature = "ablation-root-seek-cursor32")]
        {
            let front = MapCursor32::seek(self, start);
            MapCursor32::new(self, front)
        }
    }

    /// Creates a forward [`MapRangeCursor32`](crate::cursor32::MapRangeCursor32) scanning entries matching `range`.
    #[inline]
    #[must_use]
    pub fn range_cursor<R: core::ops::RangeBounds<Key32>>(&self, range: R) -> MapRangeCursor32<'_> {
        let end = match range.end_bound() {
            core::ops::Bound::Included(&e) => e,
            core::ops::Bound::Excluded(&e) => match e.checked_sub(1) {
                Some(prev) => prev,
                None => return MapRangeCursor32::empty(0),
            },
            core::ops::Bound::Unbounded => Key32::MAX,
        };
        let start = match range.start_bound() {
            core::ops::Bound::Included(&s) => s,
            core::ops::Bound::Excluded(&s) => match s.checked_add(1) {
                Some(next) => next,
                None => return MapRangeCursor32::empty(end),
            },
            core::ops::Bound::Unbounded => 0,
        };
        if start > end {
            MapRangeCursor32::empty(end)
        } else {
            let cur = self.cursor_from(start);
            MapRangeCursor32::new(cur, end)
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::map32::ExpanseMap32;
    use crate::set32::ExpanseSet32;
    use crate::types32::Key32;
    use std::collections::{BTreeMap, BTreeSet};

    fn check(keys: &[Key32]) {
        let mut set = ExpanseSet32::new();
        let mut map = ExpanseMap32::new();
        let mut model = BTreeSet::new();
        let mut bmap = BTreeMap::new();
        for &k in keys {
            let v = k.wrapping_mul(2654435761) ^ 0x5555;
            set.insert(k);
            map.insert(k, v);
            model.insert(k);
            bmap.insert(k, v);
        }
        let sorted: Vec<Key32> = model.iter().copied().collect();

        // Probe stream: each key ±1 and extremes.
        let mut pr = vec![0u32, 1, u32::MAX, u32::MAX - 1];
        for &k in &sorted {
            pr.push(k);
            pr.push(k.saturating_sub(1));
            pr.push(k.saturating_add(1));
        }
        pr.sort_unstable();
        pr.dedup();

        for &start in &[
            None,
            sorted.first().copied(),
            sorted.last().copied(),
            Some(0),
        ] {
            let mut idx = match start {
                Some(s) => sorted.partition_point(|&k| k < s),
                None => 0,
            };
            let (mut sc, mut mc) = match start {
                Some(s) => (set.cursor_from(s), map.cursor_from(s)),
                None => (set.cursor(), map.cursor()),
            };
            assert_eq!(sc.current(), sorted.get(idx).copied());
            assert_eq!(mc.current().map(|(k, _)| k), sorted.get(idx).copied());
            for (i, &t) in pr.iter().enumerate() {
                let expect = match sorted.get(idx).copied() {
                    Some(k) if k >= t => Some(k),
                    Some(_) => {
                        idx = sorted.partition_point(|&k| k < t);
                        sorted.get(idx).copied()
                    }
                    None => None,
                };
                assert_eq!(sc.advance_to(t), expect, "advance {t} @ {i}");
                let gm = mc.advance_to(t);
                assert_eq!(gm.map(|(k, _)| k), expect);
                if let Some((k, v)) = gm {
                    assert_eq!(Some(&v), bmap.get(&k));
                }
                if i % 3 == 0 {
                    let e = sorted.get(idx).copied();
                    if e.is_some() {
                        idx += 1;
                    }
                    assert_eq!(sc.next(), e);
                    assert_eq!(mc.next().map(|(k, _)| k), e);
                }
            }
        }
    }

    #[test]
    fn cursor32_matches_model() {
        check(&[]);
        check(&[42]);
        check(&[10, 20, 30]);
        check(&(0u32..256).collect::<Vec<_>>());
        check(&(0u32..500).map(|i| i * 37).collect::<Vec<_>>());
        check(&(0u32..300).map(|i| i << 20).collect::<Vec<_>>());
        check(&[
            0,
            1,
            255,
            256,
            65535,
            65536,
            1 << 24,
            u32::MAX - 1,
            u32::MAX,
        ]);
        let mut s = 0x1234_5678u32;
        let rand: Vec<Key32> = (0..2000)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                s
            })
            .collect();
        check(&rand);
    }

    #[test]
    fn test_map32_range_cursor_boundary_and_differential() {
        use std::collections::BTreeMap;
        let mut map = ExpanseMap32::new();
        let mut btree = BTreeMap::new();

        // 1. Empty map checks
        assert_eq!(map.range_cursor(..).collect::<Vec<_>>(), vec![]);
        assert_eq!(map.range_cursor(10..=20).collect::<Vec<_>>(), vec![]);

        // 2. Populate
        for k in [0u32, 10, 20, 30, 100, 255, 1000, u32::MAX - 1, u32::MAX] {
            map.insert(k, k.wrapping_mul(10));
            btree.insert(k, k.wrapping_mul(10));
        }

        // Test boundary conditions
        assert_eq!(map.range_cursor(0..=0).collect::<Vec<_>>(), vec![(0, 0)]);
        assert_eq!(
            map.range_cursor(u32::MAX..=u32::MAX).collect::<Vec<_>>(),
            vec![(u32::MAX, u32::MAX.wrapping_mul(10))]
        );
        let (lo, hi) = (50u32, 10u32);
        assert_eq!(map.range_cursor(lo..=hi).collect::<Vec<_>>(), vec![]); // lo > hi
        assert_eq!(map.range_cursor(15..=15).collect::<Vec<_>>(), vec![]); // absent lo == hi
        assert_eq!(map.range_cursor(12..=18).collect::<Vec<_>>(), vec![]); // absent between keys
        assert_eq!(
            map.range_cursor(15..=35).collect::<Vec<_>>(),
            vec![(20, 200), (30, 300)]
        );

        // Iterator trait operations
        let sum: u32 = map.range_cursor(10..=30).map(|(_, v)| v).sum();
        assert_eq!(sum, 100 + 200 + 300);

        // Differential against BTreeMap
        let queries = [
            0..=0,
            0..=10,
            10..=10,
            11..=19,
            20..=100,
            100..=1000,
            2000..=5000,
            0..=u32::MAX,
        ];
        for r in queries {
            let exp: Vec<_> = map.range_cursor(r.clone()).collect();
            let bt: Vec<_> = btree.range(r.clone()).map(|(&k, &v)| (k, v)).collect();
            assert_eq!(exp, bt, "Mismatch for {:?}", r);
        }
    }

    /// Every combination of start and end bound kinds, at bounds on, between
    /// and outside the keys, against `BTreeMap::range`; then `advance_to`
    /// interleaved with `next` inside a bounded range.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "576 ranges over 3,000 keys: too slow under Miri; the bound logic has no unsafe"
    )]
    fn test_map32_range_cursor_bound_kinds_and_advance_to() {
        use core::ops::Bound::{self, Excluded, Included, Unbounded};

        let mut map = ExpanseMap32::new();
        let mut model = BTreeMap::new();
        let mut x = 0x2545_F491u32;
        for _ in 0..3_000 {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            // Dense low region, sparse high region, and both extremes.
            let k = if x & 1 == 0 { x >> 20 } else { x };
            map.insert(k, k ^ 7);
            model.insert(k, k ^ 7);
        }
        for k in [0, Key32::MAX] {
            map.insert(k, k ^ 7);
            model.insert(k, k ^ 7);
        }
        let present: Vec<Key32> = model.keys().copied().collect();
        let points = [
            0,
            1,
            present[10],
            present[10] + 1,
            present[present.len() / 2],
            present[present.len() - 2],
            Key32::MAX - 1,
            Key32::MAX,
        ];
        let kinds = |p: Key32| [Included(p), Excluded(p), Unbounded];
        for &lo in &points {
            for &hi in &points {
                for start in kinds(lo) {
                    for end in kinds(hi) {
                        // `BTreeMap::range` panics on these; the cursor must be empty.
                        let inverted = match (start, end) {
                            (Included(a) | Excluded(a), Included(b) | Excluded(b)) if a > b => true,
                            (Excluded(a), Excluded(b)) if a == b => true,
                            _ => false,
                        };
                        let got: Vec<_> = map.range_cursor((start, end)).collect();
                        let want: Vec<_> = if inverted {
                            Vec::new()
                        } else {
                            model
                                .range::<Key32, (Bound<Key32>, Bound<Key32>)>((start, end))
                                .map(|(&k, &v)| (k, v))
                                .collect()
                        };
                        assert_eq!(got, want, "range ({start:?}, {end:?})");
                    }
                }
            }
        }

        // `advance_to` inside a bounded range: never before the start, never
        // past the end, never backwards.
        let (lo, hi) = (present[100], present[present.len() - 100]);
        let in_range: Vec<(Key32, u32)> = model.range(lo..=hi).map(|(&k, &v)| (k, v)).collect();
        let mut cur = map.range_cursor(lo..=hi);
        let mut at = 0usize;
        let mut step = 0u32;
        while at < in_range.len() {
            step += 1;
            if step.is_multiple_of(3) {
                assert_eq!(cur.next(), Some(in_range[at]));
                at += 1;
            } else {
                // A target a few entries ahead, and one behind the position.
                let ahead = (at + (step as usize % 5)).min(in_range.len() - 1);
                assert_eq!(cur.advance_to(in_range[ahead].0), Some(in_range[ahead]));
                at = ahead;
                assert_eq!(cur.advance_to(lo.saturating_sub(1)), Some(in_range[at]));
                assert_eq!(cur.next(), Some(in_range[at]));
                at += 1;
            }
        }
        assert_eq!(cur.next(), None);
    }

    #[test]
    fn test_map_range_cursor_advance_to_past_end_exhausts() {
        let mut map = crate::map32::ExpanseMap32::new();
        for k in 1..=100u32 {
            map.insert(k, k as _);
        }
        let mut cur = map.range_cursor(1..=50);
        assert_eq!(cur.next().map(|e| e.0), Some(1));
        assert_eq!(cur.advance_to(51), None);
        assert_eq!(cur.current(), None);
        assert_eq!(cur.next(), None);
        assert_eq!(cur.advance_to(10), None);

        // A seek that lands past the end agrees with one that starts past it.
        let mut cur = map.range_cursor(1..50);
        assert_eq!(cur.advance_to(50), None);
        assert_eq!(cur.current(), None);
        assert_eq!(cur.next(), None);
    }

    /// Exercises `RawIter32::seek_forward` across every leaf flavour (`Immed`,
    /// `Linear`, `Bitmap`, `Full`, `MapBitmap`) and branch depth, specifically
    /// pinning intra-subarray `MapBitmap` skips (where set bits are masked out
    /// without stepping the running subarray `rank`) and seeks landing inside
    /// a child digit whose subtree has nothing `>= child_rem`.
    #[test]
    fn cursor32_seek_forward_all_leaf_forms_and_intra_subarray_map_bitmap() {
        let mut set = ExpanseSet32::new();
        let mut map = ExpanseMap32::new();
        let mut bset = BTreeSet::new();
        let mut bmap = BTreeMap::new();

        let mut add = |k: Key32| {
            let v = k.wrapping_mul(0x9E37_79B1) ^ 0xA5A5_5A5A;
            set.insert(k);
            map.insert(k, v);
            bset.insert(k);
            bmap.insert(k, v);
        };

        // 1. Immed subexpanse (3 keys under 0x0100_01xx).
        for d in [3u32, 17, 200] {
            add(0x0100_0100 | d);
        }
        // 2. Linear leaf subexpanse (20 keys under 0x0100_02xx).
        for i in 0..20u32 {
            add(0x0100_0200 | (i * 7));
        }
        // 3. MapBitmap & Bitmap leaf subexpanse (> 64 keys under 0x0100_03xx),
        //    with non-contiguous digits inside subarray 0 (`2, 5, 10, 19, 31`)
        //    so intra-subarray `advance_to` masks bits between consumed entries.
        for d in [2u32, 5, 10, 19, 31, 33, 40, 62] {
            add(0x0100_0300 | d);
        }
        for d in 64..140u32 {
            add(0x0100_0300 | d);
        }
        // 4. Full 256-key level-1 block (`T_FULL` on set, `MapBitmap` on map).
        for d in 0..=255u32 {
            add(0x0100_0400 | d);
        }
        // 5. Distant high-level sibling to test multi-level stack pop + unwind.
        for d in [10u32, 20] {
            add(0x4000_0000 | d);
        }

        // Targeted intra-subarray MapBitmap sequence first:
        let mut mc = map.cursor_from(0x0100_0300);
        assert_eq!(mc.next().map(|(k, _)| k), Some(0x0100_0302));
        // Skip digit 5 inside subarray 0 -> must land on digit 10 with rank 2's value!
        assert_eq!(
            mc.advance_to(0x0100_0308),
            Some((0x0100_030A, bmap[&0x0100_030A]))
        );
        // Advance with no skipped bit (11..=19 has no set bit before 19).
        assert_eq!(
            mc.advance_to(0x0100_030B),
            Some((0x0100_0313, bmap[&0x0100_0313]))
        );
        // Step one with `next()` right after intra-subarray `advance_to`.
        assert_eq!(mc.next(), Some((0x0100_0313, bmap[&0x0100_0313])));
        assert_eq!(mc.current(), Some((0x0100_031F, bmap[&0x0100_031F])));
        // Cross subarray 0 -> subarray 1 skipping digit 33 -> land on 40.
        assert_eq!(
            mc.advance_to(0x0100_0326),
            Some((0x0100_0328, bmap[&0x0100_0328]))
        );

        // Full monotone + non-monotone differential probe sweep across all 5 blocks:
        let targets = [
            0u32,
            0x0100_0104, // inside Immed
            0x0100_0104, // equal (monotone no-op)
            0x0100_0101, // below current (monotone no-op)
            0x0100_01FF, // past Immed's max key (200) -> must unwind to 0x0100_0200!
            0x0100_0230, // inside Linear
            0x0100_02FF, // past Linear's max key -> must unwind to 0x0100_0302!
            0x0100_0308, // intra-subarray Bitmap / MapBitmap skip
            0x0100_0355, // cross-word Bitmap / MapBitmap skip
            0x0100_03FF, // past Bitmap's max key (139) -> must unwind to 0x0100_0400 (Full)!
            0x0100_0400, // start of Full
            0x0100_0480, // middle of Full
            0x0100_04FF, // end of Full
            0x0100_0500, // past L2/L3 subtree -> pop to L4 and descend 0x4000_000A!
            0x4000_0010, // inside final leaf -> 0x4000_0014
            0x5000_0000, // past entire tree -> None
            u32::MAX,
        ];

        let sorted: Vec<Key32> = bset.iter().copied().collect();
        let mut idx = 0usize;
        let mut sc = set.cursor();
        let mut mc = map.cursor();
        for &t in &targets {
            let expect = match sorted.get(idx).copied() {
                Some(k) if k >= t => Some(k),
                Some(_) => {
                    idx = sorted.partition_point(|&k| k < t);
                    sorted.get(idx).copied()
                }
                None => None,
            };
            assert_eq!(sc.advance_to(t), expect, "set advance_to({t:#x})");
            assert_eq!(
                mc.advance_to(t),
                expect.map(|k| (k, bmap[&k])),
                "map advance_to({t:#x})"
            );
        }
    }

    #[cfg(feature = "ablation-root-seek-cursor32")]
    #[test]
    fn ablation_root_seek_cursor32_parity() {
        cursor32_seek_forward_all_leaf_forms_and_intra_subarray_map_bitmap();
        let set = ExpanseSet32::from_sorted_iter([10u32, 20, 30]);
        let mut cur = set.cursor();
        assert_eq!(cur.advance_to(15), Some(20));
    }
}
