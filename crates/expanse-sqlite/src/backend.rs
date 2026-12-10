//! Ordered key-value backends behind the virtual tables.
//!
//! This is the replacement seam: the SQL layer (`table.rs`) sees only the two
//! traits below, so a different engine, or a reference structure for an
//! ablation, drops in without touching xBestIndex, xFilter or xUpdate. Two
//! implementations of each exist:
//!
//! * the Expanse tries, [`ExpanseMap`] and [`ExpanseStrMap`], the default;
//! * [`BTreeMap`], selected for the registered modules by the
//!   `ablation-btree-backend` feature, and always compiled so the unit tests
//!   can run both implementations against each other.

use std::collections::BTreeMap;
use std::ops::Bound;

use expanse_trie::map::ExpanseMap;
use expanse_trie::strmap::{ExpanseStrMap, NulFreeStr};

/// An ordered `u64 -> u64` map: what `expanse_map` stores.
pub trait U64Backend: Send + 'static {
    /// An empty map.
    fn empty() -> Self;
    /// Number of entries.
    fn len(&self) -> u64;
    /// Whether the map holds no entry.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// The value at `key`.
    fn get(&self, key: u64) -> Option<u64>;
    /// Inserts or overwrites; returns the previous value.
    fn insert(&mut self, key: u64, val: u64) -> Option<u64>;
    /// Removes `key`; returns its value.
    fn remove(&mut self, key: u64) -> Option<u64>;
    /// The first entry at or after `from` (`Unbounded`: the smallest entry).
    fn seek_up(&self, from: Bound<u64>) -> Option<(u64, u64)>;
    /// The last entry at or before `from` (`Unbounded`: the largest entry).
    fn seek_down(&self, from: Bound<u64>) -> Option<(u64, u64)>;
}

/// An ordered `bytes -> u64` map whose keys contain no NUL: what
/// `expanse_strmap` stores (the `u64` is a handle into its value slab).
pub trait BytesBackend: Send + 'static {
    /// An empty map.
    fn empty() -> Self;
    /// Number of entries.
    fn len(&self) -> u64;
    /// Whether the map holds no entry.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// The value at `key`.
    fn get(&self, key: &[u8]) -> Option<u64>;
    /// Inserts or overwrites; returns the previous value. `key` holds no NUL.
    fn insert(&mut self, key: &[u8], val: u64) -> Option<u64>;
    /// Removes `key`; returns its value.
    fn remove(&mut self, key: &[u8]) -> Option<u64>;
    /// The first entry at or after `from` (`Unbounded`: the smallest entry).
    fn seek_up(&self, from: Bound<&[u8]>) -> Option<(Vec<u8>, u64)>;
    /// The last entry at or before `from` (`Unbounded`: the largest entry).
    fn seek_down(&self, from: Bound<&[u8]>) -> Option<(Vec<u8>, u64)>;
}

impl U64Backend for ExpanseMap {
    fn empty() -> Self {
        ExpanseMap::new()
    }
    fn len(&self) -> u64 {
        ExpanseMap::len(self)
    }
    fn get(&self, key: u64) -> Option<u64> {
        ExpanseMap::get(self, key)
    }
    fn insert(&mut self, key: u64, val: u64) -> Option<u64> {
        ExpanseMap::insert(self, key, val)
    }
    fn remove(&mut self, key: u64) -> Option<u64> {
        ExpanseMap::remove(self, key)
    }
    fn seek_up(&self, from: Bound<u64>) -> Option<(u64, u64)> {
        match from {
            Bound::Unbounded => self.first(),
            Bound::Included(k) => self.next_at_or_after(k),
            Bound::Excluded(k) => self.next_after(k),
        }
    }
    fn seek_down(&self, from: Bound<u64>) -> Option<(u64, u64)> {
        match from {
            Bound::Unbounded => self.last(),
            Bound::Included(k) => self.prev_at_or_before(k),
            Bound::Excluded(k) => self.prev_before(k),
        }
    }
}

/// Reads the value slot a positional `ExpanseStrMap` query returned.
fn read_slot(found: Option<(Vec<u8>, core::ptr::NonNull<u64>)>) -> Option<(Vec<u8>, u64)> {
    // SAFETY: the slot was returned by a query on a map the caller borrows
    // shared for the whole expression, so it is a live, aligned, initialised
    // `u64` that nothing mutates before this read; it is not kept.
    found.map(|(k, slot)| (k, unsafe { slot.as_ptr().read() }))
}

/// `key` as a map key. The SQL layer rejects NUL-bearing keys before they get
/// here; a NUL that slipped through panics rather than corrupt the map.
fn nul_free(key: &[u8]) -> &NulFreeStr {
    NulFreeStr::new(key).expect("expanse_strmap: the SQL layer admits no NUL-bearing key")
}

/// The NUL-free seek key for a bound. A key holding a NUL cannot be stored,
/// so it is only ever a range bound: `[a, 0, …]` sits strictly between the
/// stored keys `<= [a]` and the stored keys `>= [a, 1]`, so the prefix before
/// the first NUL, made exclusive or inclusive accordingly, selects the same
/// stored keys.
fn up_bound(from: Bound<&[u8]>) -> Bound<&[u8]> {
    match from {
        Bound::Included(k) | Bound::Excluded(k) if k.contains(&0) => {
            let cut = k.iter().position(|&b| b == 0).unwrap_or(k.len());
            Bound::Excluded(&k[..cut])
        }
        b => b,
    }
}

/// As [`up_bound`], for a downward seek: the stored keys at or below
/// `[a, 0, …]` are exactly those at or below `[a]`.
fn down_bound(from: Bound<&[u8]>) -> Bound<&[u8]> {
    match from {
        Bound::Included(k) | Bound::Excluded(k) if k.contains(&0) => {
            let cut = k.iter().position(|&b| b == 0).unwrap_or(k.len());
            Bound::Included(&k[..cut])
        }
        b => b,
    }
}

impl BytesBackend for ExpanseStrMap {
    fn empty() -> Self {
        ExpanseStrMap::new()
    }
    fn len(&self) -> u64 {
        ExpanseStrMap::len(self)
    }
    fn get(&self, key: &[u8]) -> Option<u64> {
        NulFreeStr::new(key).and_then(|k| ExpanseStrMap::get(self, k))
    }
    fn insert(&mut self, key: &[u8], val: u64) -> Option<u64> {
        ExpanseStrMap::insert(self, nul_free(key), val)
    }
    fn remove(&mut self, key: &[u8]) -> Option<u64> {
        NulFreeStr::new(key).and_then(|k| ExpanseStrMap::remove(self, k))
    }
    fn seek_up(&self, from: Bound<&[u8]>) -> Option<(Vec<u8>, u64)> {
        read_slot(match up_bound(from) {
            Bound::Unbounded => self.first(),
            Bound::Included(k) => self.next_at_or_after(nul_free(k)),
            Bound::Excluded(k) => self.next_after(nul_free(k)),
        })
    }
    fn seek_down(&self, from: Bound<&[u8]>) -> Option<(Vec<u8>, u64)> {
        read_slot(match down_bound(from) {
            Bound::Unbounded => self.last(),
            Bound::Included(k) => self.prev_at_or_before(nul_free(k)),
            Bound::Excluded(k) => self.prev_before(nul_free(k)),
        })
    }
}

impl U64Backend for BTreeMap<u64, u64> {
    fn empty() -> Self {
        BTreeMap::new()
    }
    fn len(&self) -> u64 {
        BTreeMap::len(self) as u64
    }
    fn get(&self, key: u64) -> Option<u64> {
        BTreeMap::get(self, &key).copied()
    }
    fn insert(&mut self, key: u64, val: u64) -> Option<u64> {
        BTreeMap::insert(self, key, val)
    }
    fn remove(&mut self, key: u64) -> Option<u64> {
        BTreeMap::remove(self, &key)
    }
    fn seek_up(&self, from: Bound<u64>) -> Option<(u64, u64)> {
        self.range((from, Bound::Unbounded))
            .next()
            .map(|(&k, &v)| (k, v))
    }
    fn seek_down(&self, from: Bound<u64>) -> Option<(u64, u64)> {
        self.range((Bound::Unbounded, from))
            .next_back()
            .map(|(&k, &v)| (k, v))
    }
}

impl BytesBackend for BTreeMap<Vec<u8>, u64> {
    fn empty() -> Self {
        BTreeMap::new()
    }
    fn len(&self) -> u64 {
        BTreeMap::len(self) as u64
    }
    fn get(&self, key: &[u8]) -> Option<u64> {
        BTreeMap::get(self, key).copied()
    }
    fn insert(&mut self, key: &[u8], val: u64) -> Option<u64> {
        BTreeMap::insert(self, key.to_vec(), val)
    }
    fn remove(&mut self, key: &[u8]) -> Option<u64> {
        BTreeMap::remove(self, key)
    }
    fn seek_up(&self, from: Bound<&[u8]>) -> Option<(Vec<u8>, u64)> {
        self.range::<[u8], _>((from, Bound::Unbounded))
            .next()
            .map(|(k, &v)| (k.clone(), v))
    }
    fn seek_down(&self, from: Bound<&[u8]>) -> Option<(Vec<u8>, u64)> {
        self.range::<[u8], _>((Bound::Unbounded, from))
            .next_back()
            .map(|(k, &v)| (k.clone(), v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// xorshift64*: deterministic, no dependency.
    fn rng(state: &mut u64) -> u64 {
        *state ^= *state >> 12;
        *state ^= *state << 25;
        *state ^= *state >> 27;
        state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn bounds(r: u64, k: u64) -> Bound<u64> {
        match r % 3 {
            0 => Bound::Unbounded,
            1 => Bound::Included(k),
            _ => Bound::Excluded(k),
        }
    }

    #[test]
    fn u64_backends_agree() {
        let mut s = 0x9E37_79B9_7F4A_7C15;
        let mut a = <ExpanseMap as U64Backend>::empty();
        let mut b = <BTreeMap<u64, u64> as U64Backend>::empty();
        let mut seeks = 0;
        for _ in 0..20_000 {
            let r = rng(&mut s);
            // A narrow key domain with the extremes, so seeks cross both ends.
            let k = match r % 7 {
                0 => 0,
                1 => u64::MAX,
                _ => (r >> 8) % 512,
            };
            match (r >> 20) % 5 {
                0 | 1 => assert_eq!(
                    U64Backend::insert(&mut a, k, r),
                    U64Backend::insert(&mut b, k, r)
                ),
                2 => assert_eq!(U64Backend::remove(&mut a, k), U64Backend::remove(&mut b, k)),
                3 => assert_eq!(U64Backend::get(&a, k), U64Backend::get(&b, k)),
                _ => {
                    let f = bounds(r >> 30, k);
                    assert_eq!(a.seek_up(f), b.seek_up(f), "seek_up {f:?}");
                    assert_eq!(a.seek_down(f), b.seek_down(f), "seek_down {f:?}");
                    seeks += 1;
                }
            }
            assert_eq!(U64Backend::len(&a), U64Backend::len(&b));
        }
        assert!(seeks > 1000, "the seek arm ran {seeks} times");
    }

    #[test]
    fn bytes_backends_agree() {
        let mut s = 0xD1B5_4A32_D192_ED03;
        let mut a = <ExpanseStrMap as BytesBackend>::empty();
        let mut b = <BTreeMap<Vec<u8>, u64> as BytesBackend>::empty();
        let mut seeks = 0;
        for _ in 0..20_000 {
            let r = rng(&mut s);
            // Short keys over a three-letter alphabet share prefixes often.
            let len = (r % 6) as usize;
            let key: Vec<u8> = (0..len)
                .map(|i| b"abc"[((r >> (8 + 2 * i)) % 3) as usize])
                .collect();
            match (r >> 40) % 5 {
                0 | 1 => assert_eq!(
                    BytesBackend::insert(&mut a, &key, r),
                    BytesBackend::insert(&mut b, &key, r)
                ),
                2 => assert_eq!(
                    BytesBackend::remove(&mut a, &key),
                    BytesBackend::remove(&mut b, &key)
                ),
                3 => assert_eq!(BytesBackend::get(&a, &key), BytesBackend::get(&b, &key)),
                _ => {
                    // A bound with a NUL in it exercises `up_bound`/`down_bound`.
                    let mut bound_key = key.clone();
                    if (r >> 50) & 1 == 1 {
                        bound_key.push(0);
                        bound_key.push(b'a');
                    }
                    let f = match (r >> 52) % 3 {
                        0 => Bound::Unbounded,
                        1 => Bound::Included(bound_key.as_slice()),
                        _ => Bound::Excluded(bound_key.as_slice()),
                    };
                    assert_eq!(a.seek_up(f), b.seek_up(f), "seek_up {f:?}");
                    assert_eq!(a.seek_down(f), b.seek_down(f), "seek_down {f:?}");
                    seeks += 1;
                }
            }
            assert_eq!(BytesBackend::len(&a), BytesBackend::len(&b));
        }
        assert!(seeks > 1000, "the seek arm ran {seeks} times");
    }
}
