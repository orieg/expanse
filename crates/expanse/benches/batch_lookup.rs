//! Interleave-width sweep for the batched descent (issue #430).
//!
//! **What this measures, and why it is wall clock.** Batching does not remove
//! work — it overlaps stalls. `docs/BENCHMARKING.md` ("Which instrument fits
//! the change") puts that in the second row: the instrument is wall clock on
//! the reference host, and a flat or slightly higher instruction count is the
//! expected shape, not a regression. Callgrind's job on this change is only
//! to show the single-key arms did not move.
//!
//! **The sweep is the point.** Too narrow and the dependent miss chains do
//! not overlap; too wide and the interleave exceeds the core's
//! outstanding-miss budget (L1 fill buffers / L2 MSHRs) while still paying
//! the bookkeeping. Neither bound is a number this repo can assert without
//! measuring, so the width ships as a swept parameter and
//! `expanse_trie::get::BATCH_WIDTH` is whatever the sweep supports.
//!
//! **Populations.**
//!
//! * `cold_dram` — 4,000,000 random keys, the population and probe
//!   construction of `compare.rs`'s `bench_cold_dram_lookup`: `ExpanseMap` at
//!   ~16.7 B/key is ~66.8 MiB against the reference host's 30 MiB LLC, so the
//!   descent's loads reach DRAM. Note this working set is also far past STLB
//!   reach, so a result here mixes DRAM latency with page-walk cost (#431);
//!   the two are not separated by this harness.
//! * `warm` — 100,000 keys, a wholly cache-resident control. There are no
//!   miss chains to overlap here, so batching can only cost. An arm that
//!   improves `cold_dram` while regressing `warm` is a trade to state, not a
//!   win.
//! * `dense_sorted` — about 4,000,000 keys at density 1/2 over `0..8,000,000`,
//!   probed in ascending order: the sorted, dense batch. Consecutive probes
//!   share every node above the leaf, so nothing is cold and a read hint can
//!   only re-request a resident line. A batched path that wins `cold_dram`
//!   and loses here is a trade to state, not a win.
//! * `switch_*` — the regimes a switch of the shipped entries has to survive
//!   that the three populations above do not cover: sorted-but-sparse probes,
//!   all hits, short calls of 8, 16, 32 and 64 keys, and groups that alternate
//!   between clustered and scattered (`regime_probes`,
//!   `half_clustered_probes`). These groups carry only `scalar`, `batch/8`
//!   and `shipped`.
//!
//! **The twin.** `scalar` is the same probe slice through
//! `ExpanseMap::get` / `ExpanseSet::contains` in a loop, writing the same
//! outputs to the same buffer. `batch/1` is the batched driver reduced to one
//! lane — a different arm from `scalar`, and the one that isolates the
//! driver's own bookkeeping from the interleaving. `shipped` calls
//! `ExpanseMap::get_batch` / `ExpanseSet::contains_batch` themselves, so it
//! measures whichever driver the shipped entry uses in the build under test.
//!
//! Run:
//! ```text
//! cargo bench -p expanse-trie --bench batch_lookup
//! ```
//!
//! # Workload shape
//!
//! | Property | Value |
//! |---|---|
//! | `workload_id` | `core_batch_lookup` |
//! | `group` | 2 |
//! | `population` | 100k, 4M random; about 4M dense (`dense_sorted` and `switch_half_clustered`: each key of `0..8,000,000` kept on one generator draw); the `switch_*` groups other than `switch_half_clustered` use the 4M random population |
//! | `insertion_order` | generator draw order — the population is inserted as drawn, neither sorted nor shuffled; the shuffle in this file is applied to the probe stream, not to the build |
//! | `probes_and_reuse` | 2M random probes (CHUNK 1024 rolling); `dense_sorted` probes the whole 8M span in ascending order, one pass per 7,812 chunks; `switch_sorted_sparse` is the 2M random stream sorted; `switch_all_hit` is 2M present keys drawn with replacement; `switch_calls_{8,16,32,64}` read the 2M random stream in calls of that many keys; `switch_half_clustered` is 2M probes in 64-key groups alternating between an ascending run of the span and 64 uniform draws over it |
//! | `hit_rate` | 50% (`dense_sorted` and `switch_half_clustered`: 50% in expectation, the generator's keep rate; `switch_all_hit`: 100%) |
//! | `miss_gen_method` | Same uniform-random generator as the population under a different seed, rejected on membership, bounded budget that panics on exhaustion (`generate_miss_keys`); `dense_sorted` and `switch_half_clustered`: the span keys the population's own draws rejected; `switch_all_hit` draws no misses |
//! | `value_dereference` | `black_box(&out[..CHUNK])` |
//! | `measured_region` | Clean rolling offset |
//! | `arm_symmetry` | Symmetric (scalar vs batch lanes); every arm of a group reads the same probes and writes the same outputs |
//! | `statistics` | Criterion estimate |
//! | `verdict` | ✅ **RESOLVED in #470 — was DEFECT (Class 3)** `[verified: CODE READ]`: Fixed high-bit XOR alternating pattern corrupts batched descent depth (though #467 confirmed not the root of the 40% jump). |

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use expanse_trie::get::{
    PF_ADAPTIVE, PF_ADAPTIVE_SCALAR, PF_LINE, PF_LINE_DEDUP, PF_NODE, PF_NONE, PF_SCALAR_NOHINT,
};
use expanse_trie::map::ExpanseMap;
use expanse_trie::set::ExpanseSet;
use std::collections::HashSet;
use std::hint::black_box;

#[path = "workload_common/mod.rs"]
mod workload_common;
use workload_common::XorShift;

fn random_keys(n: usize) -> Vec<u64> {
    let mut rng = XorShift(0x0DDB_1A5E_5EED_0001);
    (0..n).map(|_| rng.next()).collect()
}

/// Draws `n` distinct keys absent from `present` using an independent PRNG stream.
fn generate_miss_keys(present: &HashSet<u64>, n: usize, seed: u64) -> Vec<u64> {
    let mut rng = XorShift(seed);
    let mut seen: HashSet<u64> = HashSet::with_capacity(n * 2);
    let mut out = Vec::with_capacity(n);
    let budget = n.saturating_mul(64).saturating_add(1024);
    for _ in 0..budget {
        if out.len() == n {
            return out;
        }
        let c = rng.next();
        if !present.contains(&c) && seen.insert(c) {
            out.push(c);
        }
    }
    panic!("could not draw {n} distinct absent keys within budget");
}

/// A 50% hit / 50% miss probe stream, interleaved so no interleave width sees
/// a uniform run of one or the other (AGENTS.md §8.6).
fn mixed_probes(keys: &[u64], probe_count: usize) -> Vec<u64> {
    let mut rng = XorShift(0xFEED_FACE_CAFE_BEEF);
    let n_hits = probe_count / 2;
    let n_misses = probe_count - n_hits;
    let present: HashSet<u64> = keys.iter().copied().collect();
    let misses = generate_miss_keys(&present, n_misses, 0x51ED_0FF5_C0FF_EE01);

    let mut out = Vec::with_capacity(probe_count);
    for i in 0..n_hits {
        let hit = keys[(rng.next() as usize) % keys.len()];
        out.push(hit);
        if i < misses.len() {
            out.push(misses[i]);
        }
    }
    out
}

/// Probes consumed per timed iteration. Large enough that the driver spends
/// its time at full width rather than priming and draining, small enough that
/// the slice itself is not the working set.
const CHUNK: usize = 1024;

// Widths swept: 1, 2, 3, 4, 6, 8, 10, 12, 16, 32. `1` is the driver's own
// control; the upper end is past any plausible outstanding-miss budget on the
// reference host, which is the point — the sweep has to contain the turn, not
// stop short of it. They are literals in the `*_width_arm!` invocations
// because `W` is a const generic parameter.

/// Rolling offset so consecutive iterations read different probes; without it
/// the probe slice itself goes resident and the arm stops measuring the trie.
#[inline(always)]
fn advance(off: &mut usize, len: usize) -> usize {
    *off += CHUNK;
    if *off + CHUNK > len {
        *off = 0;
    }
    *off
}

macro_rules! map_width_arm {
    ($g:expr, $map:expr, $probes:expr, $out:expr, $($w:literal),*) => {$({
        let mut off = 0usize;
        $g.bench_with_input(BenchmarkId::new("batch", $w), &$w, |b, _| {
            b.iter(|| {
                let o = advance(&mut off, $probes.len());
                $map.get_batch_width::<$w>(&$probes[o..o + CHUNK], &mut $out[..CHUNK]);
                black_box(&$out[..CHUNK]);
            })
        });
    })*};
}

macro_rules! set_width_arm {
    ($g:expr, $set:expr, $probes:expr, $out:expr, $($w:literal),*) => {$({
        let mut off = 0usize;
        $g.bench_with_input(BenchmarkId::new("batch", $w), &$w, |b, _| {
            b.iter(|| {
                let o = advance(&mut off, $probes.len());
                let n = $set.contains_batch_width::<$w>(&$probes[o..o + CHUNK], &mut $out[..CHUNK]);
                black_box(n);
            })
        });
    })*};
}

/// Level-synchronous driver arms, `lockstep/<G>/<hint mode>`: the driver of
/// `get::get_map_batch_lockstep` at group size `G` under one read-hint mode
/// (`none`, `node` — the round-robin driver's shipped hint, `line`,
/// `dedup`, `adaptive`, `adaptive_scalar`, `scalar_nohint`). Compared with `scalar` and with the `batch/<W>` arms above on
/// identical probes.
macro_rules! map_lockstep_arm {
    ($g:expr, $map:expr, $probes:expr, $out:expr, $(($w:literal, $pf:ident, $name:literal)),*) => {$({
        let mut off = 0usize;
        $g.bench_function(concat!("lockstep/", $w, "/", $name), |b| {
            b.iter(|| {
                let o = advance(&mut off, $probes.len());
                $map.get_batch_lockstep_with::<$w, $pf>(&$probes[o..o + CHUNK], &mut $out[..CHUNK]);
                black_box(&$out[..CHUNK]);
            })
        });
    })*};
}

/// Set-flavor twin of `map_lockstep_arm`.
macro_rules! set_lockstep_arm {
    ($g:expr, $set:expr, $probes:expr, $out:expr, $(($w:literal, $pf:ident, $name:literal)),*) => {$({
        let mut off = 0usize;
        $g.bench_function(concat!("lockstep/", $w, "/", $name), |b| {
            b.iter(|| {
                let o = advance(&mut off, $probes.len());
                let n = $set.contains_batch_lockstep_with::<$w, $pf>(&$probes[o..o + CHUNK], &mut $out[..CHUNK]);
                black_box(n);
            })
        });
    })*};
}

/// Census of the group test the `adaptive_scalar` and `scalar_nohint` arms
/// branch on: of the `G`-key groups the timed loop visits (every whole
/// `CHUNK` of `probes`, cut into `G`-aligned groups as the driver cuts it),
/// how many have first and last keys that agree above the two low bytes.
/// Deterministic: it reads the probe stream, not a clock.
fn clustered_group_census(label: &str, probes: &[u64]) {
    let visited = &probes[..probes.len() - probes.len() % CHUNK];
    for g in [32usize, 64] {
        let total = visited.len() / g;
        let clustered = visited
            .chunks_exact(g)
            .filter(|grp| (grp[0] ^ grp[g - 1]) >> 16 == 0)
            .count();
        eprintln!("group census {label} G={g}: {clustered}/{total} groups clustered");
    }
}

fn map_sweep(c: &mut Criterion, label: &str, pop: usize, probe_count: usize) {
    let ks = random_keys(pop);
    let probes = mixed_probes(&ks, probe_count);
    map_sweep_with(c, label, &ks, &probes);
}

fn map_sweep_with(c: &mut Criterion, label: &str, ks: &[u64], probes: &[u64]) {
    let pop = ks.len();
    // The set sweep reuses these probes, so one census covers both flavours.
    clustered_group_census(label, probes);
    let mut map = ExpanseMap::new();
    for &k in ks {
        map.insert(k, !k);
    }
    let mut out = vec![None; CHUNK];

    let mut g = c.benchmark_group(format!("map_get_batch/{label}/{pop}"));
    g.throughput(Throughput::Elements(CHUNK as u64));
    g.sample_size(20);

    // The twin: identical probes, identical outputs, single-key path.
    let mut off = 0usize;
    g.bench_function("scalar", |b| {
        b.iter(|| {
            let o = advance(&mut off, probes.len());
            for (i, &k) in probes[o..o + CHUNK].iter().enumerate() {
                out[i] = map.get(black_box(k));
            }
            black_box(&out[..CHUNK]);
        })
    });

    // The entry callers use, whichever driver it dispatches to.
    let mut off = 0usize;
    g.bench_function("shipped", |b| {
        b.iter(|| {
            let o = advance(&mut off, probes.len());
            map.get_batch(&probes[o..o + CHUNK], &mut out[..CHUNK]);
            black_box(&out[..CHUNK]);
        })
    });

    map_width_arm!(g, map, probes, out, 1, 2, 3, 4, 6, 8, 10, 12, 16, 32);
    map_lockstep_arm!(
        g,
        map,
        probes,
        out,
        (8, PF_NONE, "none"),
        (16, PF_NONE, "none"),
        (32, PF_NONE, "none"),
        (64, PF_NONE, "none"),
        (16, PF_NODE, "node"),
        (32, PF_NODE, "node"),
        (8, PF_LINE, "line"),
        (16, PF_LINE, "line"),
        (32, PF_LINE, "line"),
        (64, PF_LINE, "line"),
        (16, PF_LINE_DEDUP, "dedup"),
        (32, PF_LINE_DEDUP, "dedup"),
        (64, PF_LINE_DEDUP, "dedup"),
        (32, PF_ADAPTIVE, "adaptive"),
        (64, PF_ADAPTIVE, "adaptive"),
        (32, PF_ADAPTIVE_SCALAR, "adaptive_scalar"),
        (64, PF_ADAPTIVE_SCALAR, "adaptive_scalar"),
        (32, PF_SCALAR_NOHINT, "scalar_nohint"),
        (64, PF_SCALAR_NOHINT, "scalar_nohint")
    );
    g.finish();
}

fn set_sweep(c: &mut Criterion, label: &str, pop: usize, probe_count: usize) {
    let ks = random_keys(pop);
    let probes = mixed_probes(&ks, probe_count);
    set_sweep_with(c, label, &ks, &probes);
}

fn set_sweep_with(c: &mut Criterion, label: &str, ks: &[u64], probes: &[u64]) {
    let pop = ks.len();
    let mut set = ExpanseSet::new();
    for &k in ks {
        set.insert(k);
    }
    let mut out = vec![false; CHUNK];

    let mut g = c.benchmark_group(format!("set_contains_batch/{label}/{pop}"));
    g.throughput(Throughput::Elements(CHUNK as u64));
    g.sample_size(20);

    let mut off = 0usize;
    g.bench_function("scalar", |b| {
        b.iter(|| {
            let o = advance(&mut off, probes.len());
            let mut n = 0usize;
            for (i, &k) in probes[o..o + CHUNK].iter().enumerate() {
                let hit = set.contains(black_box(k));
                out[i] = hit;
                n += usize::from(hit);
            }
            black_box(n);
        })
    });

    let mut off = 0usize;
    g.bench_function("shipped", |b| {
        b.iter(|| {
            let o = advance(&mut off, probes.len());
            let n = set.contains_batch(&probes[o..o + CHUNK], &mut out[..CHUNK]);
            black_box(n);
        })
    });

    set_width_arm!(g, set, probes, out, 1, 2, 3, 4, 6, 8, 10, 12, 16, 32);
    set_lockstep_arm!(
        g,
        set,
        probes,
        out,
        (8, PF_NONE, "none"),
        (16, PF_NONE, "none"),
        (32, PF_NONE, "none"),
        (64, PF_NONE, "none"),
        (16, PF_NODE, "node"),
        (32, PF_NODE, "node"),
        (8, PF_LINE, "line"),
        (16, PF_LINE, "line"),
        (32, PF_LINE, "line"),
        (64, PF_LINE, "line"),
        (16, PF_LINE_DEDUP, "dedup"),
        (32, PF_LINE_DEDUP, "dedup"),
        (64, PF_LINE_DEDUP, "dedup"),
        (32, PF_ADAPTIVE, "adaptive"),
        (64, PF_ADAPTIVE, "adaptive"),
        (32, PF_ADAPTIVE_SCALAR, "adaptive_scalar"),
        (64, PF_ADAPTIVE_SCALAR, "adaptive_scalar"),
        (32, PF_SCALAR_NOHINT, "scalar_nohint"),
        (64, PF_SCALAR_NOHINT, "scalar_nohint")
    );
    g.finish();
}

/// 4M keys, ~66.8 MiB of trie against a 30 MiB LLC — the arm the mechanism
/// is aimed at. Probe array is 2,097,152 × 8 B = 16.8 MiB, matching
/// `compare.rs`'s cold-DRAM arm.
fn bench_cold_dram(c: &mut Criterion) {
    map_sweep(c, "cold_dram", 4_000_000, 2_097_152);
    set_sweep(c, "cold_dram", 4_000_000, 2_097_152);
}

/// 100k keys — the whole structure is cache-resident, so there is nothing to
/// overlap. This arm exists to price the batched path where it cannot win.
fn bench_warm(c: &mut Criterion) {
    map_sweep(c, "warm", 100_000, 262_144);
    set_sweep(c, "warm", 100_000, 262_144);
}

/// The dense, sorted batch: each key of `0..DENSE_SPAN` is present with
/// probability 1/2 (one generator draw per key), and the probe stream is the
/// whole span in ascending order, so a chunk of 1,024 consecutive probes hits
/// about half the time and its misses are the keys the same generator left
/// out — they sit in the same leaves as the hits and descend as deep. Every
/// probe after the first in a run shares all nodes above the leaf with its
/// predecessor, so the descent is cache-resident whatever the population:
/// this arm prices the batched path, and any read hint it issues, where
/// nothing is cold.
fn bench_dense_sorted(c: &mut Criterion) {
    let ks = dense_population();
    let probes: Vec<u64> = (0..DENSE_SPAN).collect();
    map_sweep_with(c, "dense_sorted", &ks, &probes);
    set_sweep_with(c, "dense_sorted", &ks, &probes);
}

/// One regime cell of the switch study: `scalar`, the round-robin driver at
/// the shipped width (`batch/8`) and the shipped entry (`shipped`), on the
/// same probes. Each timed iteration reads one `CHUNK`, passed to the batched
/// arms in calls of `call_len` keys, so a short `call_len` prices what a
/// caller holding few keys at a time pays.
fn map_regime(c: &mut Criterion, label: &str, map: &ExpanseMap, probes: &[u64], call_len: usize) {
    assert!(CHUNK.is_multiple_of(call_len), "call_len must divide CHUNK");
    clustered_group_census(label, probes);
    let mut out = vec![None; CHUNK];
    let mut g = c.benchmark_group(format!("map_get_batch/{label}/{}", map.len()));
    g.throughput(Throughput::Elements(CHUNK as u64));
    g.sample_size(20);

    let mut off = 0usize;
    g.bench_function("scalar", |b| {
        b.iter(|| {
            let o = advance(&mut off, probes.len());
            for (i, &k) in probes[o..o + CHUNK].iter().enumerate() {
                out[i] = map.get(black_box(k));
            }
            black_box(&out[..CHUNK]);
        })
    });
    let mut off = 0usize;
    g.bench_function("batch/8", |b| {
        b.iter(|| {
            let o = advance(&mut off, probes.len());
            for (k, v) in probes[o..o + CHUNK]
                .chunks_exact(call_len)
                .zip(out[..CHUNK].chunks_exact_mut(call_len))
            {
                map.get_batch_width::<8>(k, v);
            }
            black_box(&out[..CHUNK]);
        })
    });
    let mut off = 0usize;
    g.bench_function("shipped", |b| {
        b.iter(|| {
            let o = advance(&mut off, probes.len());
            for (k, v) in probes[o..o + CHUNK]
                .chunks_exact(call_len)
                .zip(out[..CHUNK].chunks_exact_mut(call_len))
            {
                map.get_batch(k, v);
            }
            black_box(&out[..CHUNK]);
        })
    });
    g.finish();
}

/// Set-flavor twin of `map_regime`.
fn set_regime(c: &mut Criterion, label: &str, set: &ExpanseSet, probes: &[u64], call_len: usize) {
    assert!(CHUNK.is_multiple_of(call_len), "call_len must divide CHUNK");
    let mut out = vec![false; CHUNK];
    let mut g = c.benchmark_group(format!("set_contains_batch/{label}/{}", set.len()));
    g.throughput(Throughput::Elements(CHUNK as u64));
    g.sample_size(20);

    let mut off = 0usize;
    g.bench_function("scalar", |b| {
        b.iter(|| {
            let o = advance(&mut off, probes.len());
            let mut n = 0usize;
            for (i, &k) in probes[o..o + CHUNK].iter().enumerate() {
                let hit = set.contains(black_box(k));
                out[i] = hit;
                n += usize::from(hit);
            }
            black_box(n);
        })
    });
    let mut off = 0usize;
    g.bench_function("batch/8", |b| {
        b.iter(|| {
            let o = advance(&mut off, probes.len());
            let mut n = 0usize;
            for (k, v) in probes[o..o + CHUNK]
                .chunks_exact(call_len)
                .zip(out[..CHUNK].chunks_exact_mut(call_len))
            {
                n += set.contains_batch_width::<8>(k, v);
            }
            black_box(n);
        })
    });
    let mut off = 0usize;
    g.bench_function("shipped", |b| {
        b.iter(|| {
            let o = advance(&mut off, probes.len());
            let mut n = 0usize;
            for (k, v) in probes[o..o + CHUNK]
                .chunks_exact(call_len)
                .zip(out[..CHUNK].chunks_exact_mut(call_len))
            {
                n += set.contains_batch(k, v);
            }
            black_box(n);
        })
    });
    g.finish();
}

/// Probe streams for the regimes the earlier sweeps did not cover, all over
/// the `cold_dram` population (4M random keys) unless stated:
///
/// * `sorted_sparse` — the `cold_dram` 50% probe stream sorted ascending:
///   neighbouring lanes share upper nodes, yet no 64-key group falls under
///   one level-2 subtree (the census prints this).
/// * `all_hit` — 2M present keys drawn with replacement, shuffled by the draw.
/// * `calls_8`, `calls_16`, `calls_32`, `calls_64` — the `cold_dram` stream passed to the
///   batched arms 8, 16, 32 or 64 keys per call.
/// * `half_clustered` — over the `dense_sorted` population: 64-key groups that
///   alternate between an ascending run of the span (passes the group test)
///   and 64 uniform draws over the span (fails it). Misses are the span keys
///   the population's draws rejected, as in `dense_sorted`.
fn regime_probes(ks: &[u64]) -> Vec<(&'static str, Vec<u64>, usize)> {
    let cold = mixed_probes(ks, 2_097_152);
    let mut sorted = cold.clone();
    sorted.sort_unstable();
    let mut rng = XorShift(0x0A11_4175_EED0_0004);
    let all_hit: Vec<u64> = (0..2_097_152)
        .map(|_| ks[(rng.next() as usize) % ks.len()])
        .collect();
    vec![
        ("switch_sorted_sparse", sorted, CHUNK),
        ("switch_all_hit", all_hit, CHUNK),
        ("switch_calls_8", cold.clone(), 8),
        ("switch_calls_16", cold.clone(), 16),
        ("switch_calls_32", cold.clone(), 32),
        ("switch_calls_64", cold, 64),
    ]
}

const DENSE_SPAN: u64 = 8_000_000;

fn dense_population() -> Vec<u64> {
    let mut rng = XorShift(0xD15E_5EED_0000_0003);
    (0..DENSE_SPAN).filter(|_| rng.next() & 1 == 1).collect()
}

fn half_clustered_probes() -> Vec<u64> {
    const G: usize = 64;
    let mut rng = XorShift(0x4A1F_C1A5_7E2E_0005);
    let mut out = Vec::with_capacity(2_097_152);
    while out.len() < 2_097_152 {
        if (out.len() / G).is_multiple_of(2) {
            let start = rng.next() % (DENSE_SPAN - G as u64);
            out.extend(start..start + G as u64);
        } else {
            out.extend((0..G).map(|_| rng.next() % DENSE_SPAN));
        }
    }
    out
}

/// The switch study's regime cells (`docs/BENCHMARKING.md`, *Pre-registration:
/// switching the shipped batch entries*). Each population is built once per
/// flavour and shared by its regimes.
fn bench_switch_regimes(c: &mut Criterion) {
    let ks = random_keys(4_000_000);
    let regimes = regime_probes(&ks);
    let dense = dense_population();
    let half = half_clustered_probes();
    {
        let mut map = ExpanseMap::new();
        for &k in &ks {
            map.insert(k, !k);
        }
        for (label, probes, call_len) in &regimes {
            map_regime(c, label, &map, probes, *call_len);
        }
        let mut dmap = ExpanseMap::new();
        for &k in &dense {
            dmap.insert(k, !k);
        }
        map_regime(c, "switch_half_clustered", &dmap, &half, CHUNK);
    }
    {
        let mut set = ExpanseSet::new();
        for &k in &ks {
            set.insert(k);
        }
        for (label, probes, call_len) in &regimes {
            set_regime(c, label, &set, probes, *call_len);
        }
        let mut dset = ExpanseSet::new();
        for &k in &dense {
            dset.insert(k);
        }
        set_regime(c, "switch_half_clustered", &dset, &half, CHUNK);
    }
}

criterion_group!(
    benches,
    bench_cold_dram,
    bench_warm,
    bench_dense_sorted,
    bench_switch_regimes
);
criterion_main!(benches);
