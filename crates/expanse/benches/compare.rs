//! Speed benches per `docs/BENCHMARKING.md`: lookup latency (hit and miss
//! measured separately) and insert throughput, per key-distribution class
//! and population size, for `ExpanseSet`/`ExpanseMap` against the std
//! baselines (`BTreeSet`/`BTreeMap`, `HashSet`/`HashMap`).
//!
//! Discipline reminders (see the doc): numbers from a loaded machine are
//! not publishable; regression comparisons need interleaved A/B arms; the
//! C-libjudy comparison arrives with the capi bench harness. Memory
//! (bytes/key) is measured by `examples/bytes_per_key.rs`, not here.
//!
//! # Workload shape
//!
//! | Property | Value |
//! |---|---|
//! | `workload_id` | `core_compare` |
//! | `group` | 2 |
//! | `population` | 10k, 1M, 4M. Distributions: the four TESTING.md classes everywhere; the point-lookup groups (`set_lookup`, `map_get`) also run `rand22`, `rand22_bswap`, `ascii_upper`, `ascii_alnum` and `stride64` (`workload_common::KeyGen`). The two 22-bit classes draw with repetition, so from the shared seed their 1M populations hold 890,427 distinct keys and their 10k ones 9,986 (pinned in `tests/test_workload_common.rs`) |
//! | `insertion_order` | generator draw order — the population is inserted as drawn, neither sorted nor shuffled; the shuffle in this file is applied to the probe stream, not to the build |
//! | `probes_and_reuse` | 4096 (10k/1M) / 2M (4M), looped |
//! | `hit_rate` | Hit and miss measured as separate arms (`hit`, `miss`): 100% and 0% per arm, `set_lookup` and `map_get` both; `map_get_cold_dram` likewise |
//! | `miss_gen_method` | Same generator as the population, resumed at offset >= N, rejected on membership, bounded budget that panics on exhaustion (`generate_miss_keys`) |
//! | `value_dereference` | `black_box(get())` |
//! | `measured_region` | Clean: `bench_insert` uses `iter_batched(PerIteration)` and returns the built container, so Drop lands post-batch |
//! | `arm_symmetry` | Asymmetric: `std::collections` `HashSet`/`HashMap` with the default `RandomState` (SipHash-1-3, not a fast hasher; every published `core_compare` table names it) vs `BTree` vs `Expanse`. The foldhash hashbrown baseline is `hashbrown_*` |
//! | `statistics` | Criterion estimate |
//! | `verdict` | ✅ **RESOLVED in #470 — was DEFECT (Class 1, 2, 3, 4, 5)** `[verified: CODE READ]`: 4k probes fit in L1/L2; XOR misses; Drop inside timed insert. |

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use expanse_trie::map::ExpanseMap;
use expanse_trie::set::ExpanseSet;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hint::black_box;

#[path = "workload_common/mod.rs"]
mod workload_common;
// The TESTING.md key-distribution classes from the shared seed, and absent
// keys drawn from the same generator resumed at offset >= N (AGENTS.md §8.6).
use workload_common::{XorShift, keys, miss_keys as generate_miss_keys};

/// Probe sets: present keys (hits) and realistic absent keys (misses).
fn probes(dist: &str, keys: &[u64]) -> (Vec<u64>, Vec<u64>) {
    let mut rng = XorShift(0xBEEF_CAFE_1234_5678);
    let hits: Vec<u64> = (0..4096)
        .map(|_| keys[(rng.next() as usize) % keys.len()])
        .collect();
    let present: HashSet<u64> = keys.iter().copied().collect();
    let misses = generate_miss_keys(dist, &present, 4096, 0x51ED_0FF5_C0FF_EE01);
    (hits, misses)
}

const DISTS: [&str; 4] = ["sequential", "random", "clustered", "sparse"];
/// The point-lookup groups also run the trie-adversarial classes
/// (`workload_common::KeyGen`, #1693); insert, iteration and the cold-DRAM
/// group keep the four TESTING.md classes.
const LOOKUP_DISTS: [&str; 9] = [
    "sequential",
    "random",
    "clustered",
    "sparse",
    "rand22",
    "rand22_bswap",
    "ascii_upper",
    "ascii_alnum",
    "stride64",
];
const POPS: [usize; 2] = [10_000, 1_000_000];

fn bench_set_lookup(c: &mut Criterion) {
    for dist in LOOKUP_DISTS {
        for pop in POPS {
            let ks = keys(dist, pop);
            let (hits, misses) = probes(dist, &ks);
            let mut expanse = ExpanseSet::new();
            let mut btree = BTreeSet::new();
            let mut hash = HashSet::new();
            for &k in &ks {
                expanse.insert(k);
                btree.insert(k);
                hash.insert(k);
            }
            let mut g = c.benchmark_group(format!("set_lookup/{dist}/{pop}"));
            for (case, probe) in [("hit", &hits), ("miss", &misses)] {
                let mut i = 0;
                g.bench_with_input(BenchmarkId::new("expanse", case), probe, |b, p| {
                    b.iter(|| {
                        i = (i + 1) % p.len();
                        black_box(expanse.contains(black_box(p[i])))
                    })
                });
                g.bench_with_input(BenchmarkId::new("btree", case), probe, |b, p| {
                    b.iter(|| {
                        i = (i + 1) % p.len();
                        black_box(btree.contains(&black_box(p[i])))
                    })
                });
                g.bench_with_input(BenchmarkId::new("hash", case), probe, |b, p| {
                    b.iter(|| {
                        i = (i + 1) % p.len();
                        black_box(hash.contains(&black_box(p[i])))
                    })
                });
            }
            g.finish();
        }
    }
}

fn bench_map_lookup(c: &mut Criterion) {
    for dist in LOOKUP_DISTS {
        for pop in POPS {
            let ks = keys(dist, pop);
            let (hits, misses) = probes(dist, &ks);
            let mut expanse = ExpanseMap::new();
            let mut btree = BTreeMap::new();
            let mut hash = HashMap::new();
            for &k in &ks {
                expanse.insert(k, !k);
                btree.insert(k, !k);
                hash.insert(k, !k);
            }
            let mut g = c.benchmark_group(format!("map_get/{dist}/{pop}"));
            for (case, probe) in [("hit", &hits), ("miss", &misses)] {
                let mut i = 0;
                g.bench_with_input(BenchmarkId::new("expanse", case), probe, |b, p| {
                    b.iter(|| {
                        i = (i + 1) % p.len();
                        black_box(expanse.get(black_box(p[i])))
                    })
                });
                g.bench_with_input(BenchmarkId::new("btree", case), probe, |b, p| {
                    b.iter(|| {
                        i = (i + 1) % p.len();
                        black_box(btree.get(&black_box(p[i])))
                    })
                });
                g.bench_with_input(BenchmarkId::new("hash", case), probe, |b, p| {
                    b.iter(|| {
                        i = (i + 1) % p.len();
                        black_box(hash.get(&black_box(p[i])))
                    })
                });
            }
            g.finish();
        }
    }
}

fn bench_insert(c: &mut Criterion) {
    for dist in DISTS {
        let pop = 100_000;
        let ks = keys(dist, pop);
        let mut g = c.benchmark_group(format!("set_insert_build/{dist}/{pop}"));
        g.sample_size(10);
        g.bench_function("expanse", |b| {
            b.iter_batched(
                ExpanseSet::new,
                |mut s| {
                    for &k in &ks {
                        s.insert(black_box(k));
                    }
                    black_box(s)
                },
                criterion::BatchSize::PerIteration,
            )
        });
        g.bench_function("btree", |b| {
            b.iter_batched(
                BTreeSet::new,
                |mut s| {
                    for &k in &ks {
                        s.insert(black_box(k));
                    }
                    black_box(s)
                },
                criterion::BatchSize::PerIteration,
            )
        });
        g.bench_function("hash", |b| {
            b.iter_batched(
                HashSet::new,
                |mut s| {
                    for &k in &ks {
                        s.insert(black_box(k));
                    }
                    black_box(s)
                },
                criterion::BatchSize::PerIteration,
            )
        });
        g.finish();
    }
}

/// Wide probe sets for cold-DRAM measurement (>LLC working set).
fn cold_probes(keys: &[u64], probe_count: usize) -> (Vec<u64>, Vec<u64>) {
    let mut rng = XorShift(0xFEED_FACE_CAFE_BEEF);
    let hits: Vec<u64> = (0..probe_count)
        .map(|_| keys[(rng.next() as usize) % keys.len()])
        .collect();
    let present: HashSet<u64> = keys.iter().copied().collect();
    let misses = generate_miss_keys("random", &present, probe_count, 0xCAFE_BABE_9876_5432);
    (hits, misses)
}

/// Cold-DRAM random point lookup benchmark.
///
/// Designed to strictly exceed the reference host's 30 MiB Last-Level Cache (LLC)
/// across all evaluated data structures:
/// - `ExpanseMap` @ 16.70 B/key (gated) × 4,000,000 keys ≈ 66.8 MiB (~2.2× LLC)
/// - `std::BTreeMap` @ ~36.5 B/key × 4,000,000 keys ≈ 146.0 MiB (~4.8× LLC)
/// - `hashbrown::HashMap` @ ~33.2 B/key × 4,000,000 keys ≈ 132.8 MiB (~4.4× LLC)
/// - Probe array: 2,097,152 keys × 8 B = 16.8 MiB
///
/// Total working set (>83 MiB) guarantees 100% DRAM traversal stalls.
fn bench_cold_dram_lookup(c: &mut Criterion) {
    let pop = 4_000_000;
    let ks = keys("random", pop);
    // 2,097,152 probes (16.8 MiB) randomly distributed across the 4M key expanse.
    let (hits, misses) = cold_probes(&ks, 2_097_152);

    let mut expanse_map = ExpanseMap::new();
    let mut btree_map = BTreeMap::new();
    let mut hash_map = HashMap::new();
    for &k in &ks {
        expanse_map.insert(k, !k);
        btree_map.insert(k, !k);
        hash_map.insert(k, !k);
    }

    let mut g = c.benchmark_group(format!("map_get_cold_dram/random/{pop}"));
    g.sample_size(10);
    for (case, probe) in [("hit", &hits), ("miss", &misses)] {
        let mut i = 0;
        g.bench_with_input(BenchmarkId::new("expanse", case), probe, |b, p| {
            b.iter(|| {
                i = (i + 1) % p.len();
                black_box(expanse_map.get(black_box(p[i])))
            })
        });
        g.bench_with_input(BenchmarkId::new("btree", case), probe, |b, p| {
            b.iter(|| {
                i = (i + 1) % p.len();
                black_box(btree_map.get(&black_box(p[i])))
            })
        });
        g.bench_with_input(BenchmarkId::new("hash", case), probe, |b, p| {
            b.iter(|| {
                i = (i + 1) % p.len();
                black_box(hash_map.get(&black_box(p[i])))
            })
        });
    }
    g.finish();
}

fn bench_iter(c: &mut Criterion) {
    for dist in DISTS {
        for pop in [10_000, 1_000_000] {
            let ks = keys(dist, pop);
            let mut expanse = ExpanseMap::new();
            let mut btree = BTreeMap::new();
            for &k in &ks {
                expanse.insert(k, !k);
                btree.insert(k, !k);
            }
            let mut g = c.benchmark_group(format!("map_iter/{dist}/{pop}"));
            g.sample_size(10);
            g.bench_function("expanse", |b| {
                b.iter(|| {
                    let mut sum = 0u64;
                    for (k, v) in expanse.iter() {
                        sum = sum.wrapping_add(k ^ v);
                    }
                    black_box(sum)
                })
            });
            // The buffered-batch iterator (#1871), on the same map and with the
            // same sink, so it pairs with `expanse` and `btree` in one group.
            g.bench_function("expanse_batched", |b| {
                b.iter(|| {
                    let mut sum = 0u64;
                    for (k, v) in expanse.iter_batched() {
                        sum = sum.wrapping_add(k ^ v);
                    }
                    black_box(sum)
                })
            });
            g.bench_function("btree", |b| {
                b.iter(|| {
                    let mut sum = 0u64;
                    for (&k, &v) in btree.iter() {
                        sum = sum.wrapping_add(k ^ v);
                    }
                    black_box(sum)
                })
            });
            g.finish();
        }
    }
}

criterion_group!(
    benches,
    bench_set_lookup,
    bench_map_lookup,
    bench_cold_dram_lookup,
    bench_insert,
    bench_iter
);
criterion_main!(benches);
