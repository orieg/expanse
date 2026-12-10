//! `mem_used` is a property of the population, never of the order it arrived in.
//!
//! The shared benchmark generators sort a population before handing it to any
//! arm, and every comparative suite in this repository builds in that order. On
//! a Fisher–Yates permutation of the same keys the *allocator* footprint moves
//! on both arms — the `masstree_comparison` sensitivity set measured
//! `ExpanseMap` at 16.67 → 23.63 B/key — because glibc `malloc` hands back
//! different spans for the same request sequence in a different order.
//!
//! The engine's own node census must not move: `mem_used` counts the nodes the
//! trie holds, and a digital trie's shape is fixed by the key set, not by the
//! sequence the keys were inserted in. That is what makes `mem_used` the
//! order-invariant instrument of the pair and the allocator census the
//! order-sensitive one, and it is why a sorted/shuffled sensitivity table can
//! report the two side by side and attribute the difference to the allocator.
//! The claim is for builds by insertion alone: the shrink ladder converts one
//! index later than the grow ladder (hysteresis), so a build that interleaves
//! removals can hold a different form for the same final key set.
//!
//! Pinned here rather than in the benchmark crate because `expanse-hot-bench` is
//! detached from the workspace and no CI lane compiles it (#733, AGENTS.md
//! §8.12). Deterministic integer accounting, so these are exact equalities —
//! §8.4's prohibition on hard assertions covers continuous wall-clock estimates,
//! not exact byte counts.

use expanse_trie::bytesmap::ExpanseBytesMap;
use expanse_trie::map::ExpanseMap;
use expanse_trie::set::ExpanseSet;
use expanse_trie::strmap::ExpanseStrMap;

/// Wraps a key for `ExpanseStrMap`. Every generator in this file emits
/// NUL-free keys; a NUL would be a bug here, so panicking is right.
fn tk<B: AsRef<[u8]> + ?Sized>(bytes: &B) -> &expanse_trie::strmap::NulFreeStr {
    expanse_trie::strmap::NulFreeStr::new(bytes.as_ref()).expect("key contains a NUL")
}

/// XorShift64, the generator the comparative suites use.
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

const SEED: u64 = 0x0DDB_1A5E_5EED_0001;

/// Integer population per arm. The invariant — one census, whatever the order
/// the same keys arrived in — holds at any population; the large one is here to
/// reach the branch forms a few thousand keys do not. Under Miri that is a
/// million interpreted inserts across the four tests, so the interpreter takes
/// the small one and the native test job keeps the large (docs/CI.md §5,
/// Tier 3).
const INT_N: usize = if cfg!(miri) { 2_000 } else { 200_000 };
/// String population per arm, for the same reason; each key also allocates.
const STR_N: usize = if cfg!(miri) { 1_000 } else { 50_000 };

/// A sorted, deduplicated population, exactly as the shared generator produces.
fn population(n: usize) -> Vec<u64> {
    let mut rng = XorShift(SEED);
    let mut v: Vec<u64> = (0..n).map(|_| rng.next()).collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// Fisher–Yates from a seed derived off the suite seed, matching
/// `expanse_hot_bench::workload::shuffle_in_place`.
fn shuffled(v: &[u64]) -> Vec<u64> {
    let mut out = v.to_vec();
    let mut rng = XorShift(SEED ^ 0x0BDE_B000_0000_0661);
    for j in (1..out.len()).rev() {
        let k = (rng.next() % (j as u64 + 1)) as usize;
        out.swap(j, k);
    }
    out
}

#[test]
fn map_mem_used_is_identical_in_both_insertion_orders() {
    let sorted = population(INT_N);
    let shuf = shuffled(&sorted);
    assert_ne!(sorted, shuf, "the permutation must actually reorder");

    let mut a = ExpanseMap::new();
    for (i, k) in sorted.iter().enumerate() {
        a.insert(*k, i as u64);
    }
    let mut b = ExpanseMap::new();
    for k in &shuf {
        // The value is keyed off the key, not the position, so both tries hold
        // the identical key -> value mapping and only the order differs.
        b.insert(*k, *k);
    }

    assert_eq!(a.len(), b.len(), "both tries hold the same population");
    assert_eq!(
        a.mem_used(),
        b.mem_used(),
        "ExpanseMap node census moved with insertion order: sorted {} B, shuffled {} B",
        a.mem_used(),
        b.mem_used()
    );
}

#[test]
fn set_mem_used_is_identical_in_both_insertion_orders() {
    let sorted = population(INT_N);
    let shuf = shuffled(&sorted);

    let mut a = ExpanseSet::new();
    for k in &sorted {
        a.insert(*k);
    }
    let mut b = ExpanseSet::new();
    for k in &shuf {
        b.insert(*k);
    }

    assert_eq!(a.len(), b.len());
    assert_eq!(
        a.mem_used(),
        b.mem_used(),
        "ExpanseSet node census moved with insertion order: sorted {} B, shuffled {} B",
        a.mem_used(),
        b.mem_used()
    );
}

/// The string keyspace the `hot_comparison` `short` shape draws from.
fn string_population(n: usize) -> Vec<Vec<u8>> {
    let mut rng = XorShift(SEED);
    let mut v: Vec<Vec<u8>> = (0..n)
        .map(|_| format!("key_{:012x}", rng.next() & 0xFFFF_FFFF_FFFF).into_bytes())
        .collect();
    v.sort();
    v.dedup();
    v
}

fn shuffled_strings(v: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut out = v.to_vec();
    let mut rng = XorShift(SEED ^ 0x0BDE_B000_0000_0661);
    for j in (1..out.len()).rev() {
        let k = (rng.next() % (j as u64 + 1)) as usize;
        out.swap(j, k);
    }
    out
}

#[test]
fn strmap_mem_used_is_identical_in_both_insertion_orders() {
    let sorted = string_population(STR_N);
    let shuf = shuffled_strings(&sorted);
    assert_ne!(sorted, shuf, "the permutation must actually reorder");

    let mut a = ExpanseStrMap::new();
    for k in &sorted {
        a.insert(tk(k), 1);
    }
    let mut b = ExpanseStrMap::new();
    for k in &shuf {
        b.insert(tk(k), 1);
    }

    assert_eq!(a.len(), b.len());
    assert_eq!(
        a.mem_used(),
        b.mem_used(),
        "ExpanseStrMap node census moved with insertion order: sorted {} B, shuffled {} B",
        a.mem_used(),
        b.mem_used()
    );
}

/// `ExpanseBytesMap` needs its hasher held fixed for this to be a test of
/// insertion order at all.
///
/// The map hashes each key and indexes an `ExpanseMap` by the hash, and its
/// default `std::hash::RandomState` is seeded per instance. Two maps built with
/// `new()` therefore hold two *different key sets* in their inner trie, so their
/// censuses differ whatever order the byte strings arrived in — this test first
/// asserted over `new()` and failed at 4,311,568 B against 4,310,768 B, which
/// was two hash seeds, not two orders. `with_hasher` pins the seed so the only
/// variable left is the order.
#[test]
fn bytesmap_mem_used_is_identical_in_both_insertion_orders() {
    let sorted = string_population(STR_N);
    let shuf = shuffled_strings(&sorted);

    // Same `BuildHasher` value on both sides: the inner trie then holds the
    // identical hash key set and only the insertion order differs.
    let seed = std::hash::RandomState::new();
    let mut a = ExpanseBytesMap::with_hasher(seed.clone());
    for k in &sorted {
        a.insert(k, 1);
    }
    let mut b = ExpanseBytesMap::with_hasher(seed);
    for k in &shuf {
        b.insert(k, 1);
    }

    assert_eq!(a.len(), b.len());
    assert_eq!(
        a.mem_used(),
        b.mem_used(),
        "ExpanseBytesMap node census moved with insertion order: sorted {} B, shuffled {} B",
        a.mem_used(),
        b.mem_used()
    );
}

/// Dense key runs: every key of `[base, base + n)`, the shape the sparse
/// generator above never produces. Each full low byte is a level-1 slot with
/// 256 keys, which the set flavor stores as `FullExpanse` and no node; #1918
/// found the ascending build keeping a 64-byte `LeafBitmap1(256)` there when the
/// leaf filled while it was still a skipping (narrow) leaf and was split
/// afterwards, so ascending and descending builds of the same run differed by
/// one leaf.
///
/// The populations straddle the boundaries that matter: 256 (one full byte,
/// still a skipping leaf), 257 (the split that un-skips it), and runs long
/// enough to put several full bytes under linear, bitmap and uncompressed
/// branches. The bases put a run at the bottom of the keyspace, at an
/// unaligned offset (so the first and last bytes are partial), and high in the
/// keyspace, where every skipped level carries a non-zero decode byte.
const DENSE_NS: &[u64] = if cfg!(miri) {
    &[256, 257, 300, 1_000]
} else {
    &[256, 257, 300, 1_000, 5_000, 65_537, 70_000]
};
const DENSE_BASES: &[u64] = &[0, 0x1234_5678_9A00_0080, 0xFFFF_FFFF_0000_0000];

/// The three orders the census must agree on.
fn dense_orders(base: u64, n: u64) -> [Vec<u64>; 3] {
    let asc: Vec<u64> = (base..base + n).collect();
    let desc: Vec<u64> = asc.iter().rev().copied().collect();
    let shuf = shuffled(&asc);
    [asc, desc, shuf]
}

#[test]
fn set_mem_used_is_identical_for_dense_runs_in_every_order() {
    for &base in DENSE_BASES {
        for &n in DENSE_NS {
            let [asc, desc, shuf] = dense_orders(base, n);
            let census = |keys: &[u64]| {
                let mut s = ExpanseSet::new();
                for k in keys {
                    s.insert(*k);
                }
                assert_eq!(s.len(), n);
                s.mem_used()
            };
            let (a, d, s) = (census(&asc), census(&desc), census(&shuf));
            assert!(
                a == d && d == s,
                "ExpanseSet census moved with insertion order on [{base:#x}, +{n}): \
                 ascending {a} B, descending {d} B, shuffled {s} B"
            );
        }
    }
}

/// The map flavor has no `FullExpanse` (each key carries a value), so a full
/// byte is a bitmap leaf on every path; pinned beside the set so a future
/// map-side compaction of full bytes inherits the same order check.
#[test]
fn map_mem_used_is_identical_for_dense_runs_in_every_order() {
    for &base in DENSE_BASES {
        for &n in DENSE_NS {
            let [asc, desc, shuf] = dense_orders(base, n);
            let census = |keys: &[u64]| {
                let mut m = ExpanseMap::new();
                for k in keys {
                    m.insert(*k, *k);
                }
                assert_eq!(m.len(), n);
                m.mem_used()
            };
            let (a, d, s) = (census(&asc), census(&desc), census(&shuf));
            assert!(
                a == d && d == s,
                "ExpanseMap census moved with insertion order on [{base:#x}, +{n}): \
                 ascending {a} B, descending {d} B, shuffled {s} B"
            );
        }
    }
}

/// A full byte that is split while it still skips more than one level stays
/// a skipping bitmap leaf, and becomes `FullExpanse` only at the later split
/// that brings it to level 1. `[0, 256)`, then `0x1_0000` (diverges at level
/// 3), then `256` (diverges at level 2), in the order that fills the leaf
/// first, against the order that fills it last.
#[test]
fn set_full_byte_split_twice_matches_the_order_that_fills_it_last() {
    let mut fill_first: Vec<u64> = (0..256).collect();
    fill_first.extend([0x1_0000, 256]);
    let mut fill_last: Vec<u64> = vec![0x1_0000, 256];
    fill_last.extend((0..256).rev());

    let census = |keys: &[u64]| {
        let mut s = ExpanseSet::new();
        for k in keys {
            s.insert(*k);
        }
        assert_eq!(s.len(), 258);
        s.mem_used()
    };
    assert_eq!(
        census(&fill_first),
        census(&fill_last),
        "a twice-split full byte left a different census than a byte filled in place"
    );
}

/// The shared set's writers take the `OCC` instantiation of the insert walk,
/// which carries its own copy of the split; pinned there too. Freed nodes go
/// to the epoch collector, and `mem_used` stops counting a node once it is
/// retired, so the figures compare the live trees.
#[test]
fn sync_set_mem_used_is_identical_for_dense_runs_in_every_order() {
    use expanse_trie::sync::SyncExpanseSet;
    for &n in &[257u64, 300, 1_000] {
        let [asc, desc, shuf] = dense_orders(0, n);
        let census = |keys: &[u64]| {
            let s = SyncExpanseSet::new();
            for k in keys {
                s.insert(*k);
            }
            assert_eq!(s.len(), n);
            s.mem_used()
        };
        let (a, d, s) = (census(&asc), census(&desc), census(&shuf));
        assert!(
            a == d && d == s,
            "SyncExpanseSet census moved with insertion order on [0, +{n}): \
             ascending {a} B, descending {d} B, shuffled {s} B"
        );
    }
}
