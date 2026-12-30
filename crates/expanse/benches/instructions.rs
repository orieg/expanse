//! Deterministic cost benchmarks: instructions retired, memory accesses
//! and simulated cache behaviour, via callgrind (`docs/BENCHMARKING.md`,
//! issue #1).
//!
//! Why not wall-clock: the measured noise floor of both available
//! environments (CI runners, the development laptop) is ~15-20% at n=2,
//! while every optimization on the roadmap is worth a few percent. A
//! `memcmp` removal that looked like a 7-11% win at n=1 showed no
//! detectable effect at n=2 — that is the failure mode this harness
//! exists to prevent. Callgrind counts are **exact and reproducible**:
//! the same binary on the same input yields the same number on a loaded
//! laptop and an idle runner alike, so a 1% change is legible.
//!
//! Read the numbers as *cost*, not time: fewer instructions or fewer
//! cache misses is strictly better work, but the wall-clock effect
//! depends on how well the machine hides the remaining latency. A
//! wall-clock claim still requires a quiet host (BENCHMARKING.md).
//!
//! Requires valgrind, which does not support arm64 macOS — these run on
//! Linux, in the `instruction-counts` CI job. Locally:
//! `cargo bench --bench instructions` on a Linux host.
//!
//! # Workload shape
//!
//! | Property | Value |
//! |---|---|
//! | `workload_id` | `core_instructions` |
//! | `group` | 2 |
//! | `population` | 50k; the `sync_*` arms' `leaf` variants build `LEAF_POP` (24) keys, below `ROOT_LEAF_CAP`, so the map or set stays a root leaf; `sync_strmap_insert_sorted` builds `UUID_POP` (20k) UUIDv4 strings; `sync_strmap_short_scan` and `sync_strmap_short_scan_capped` build 50k 22-byte `user<18 digits>` keys; the remove-retention arms: `*_remove_partial` builds 200k random 60-bit keys, `*_rebuild_drained` and `*_compact_drained` the same tree drained to 62.5k by those removes (or 200k random 28-bit keys drained to 62.5k on 32-bit types), the `set_subtree_*` arms 64,512 one-key prefixes plus `SUBTREE_E` (1,024) driven level-6 expanses of 25–33 keys; the `BranchU` floor arms (#1079) build `FLOOR_DIGITS` (200) one-key top digits (drain) or `BAND_TOP` (193) (band); `sync32_map_write` builds the `concurrency` suite's `sync32` shape, 4,096 draws over an 8,192-key 32-bit keyspace; `sync32_map_get` the same draws over 8,192 (`bitmap`), `1 << 16` (`linear`) or `1 << 24` (`linear_wide`) keys; `sync_set_prev_locked/immed` and its optimistic twin `sync_set_prev/immed` build 50k keys in groups of `IMMED_GROUP` (12) consecutive low bytes under consecutive byte-1 values, a tree whose 4,167 terminals are all immediates; the stress-ng `judy` arms (#1666), `map_ins_slot/gen_4m` and `map_remove_revgen`, build `gen_index(i)` for `i` below 1,024 (`gen_1k`), 262,144 (`gen_256k`) or 4,194,304 (`gen_4m`); `map_small_tree` builds `SMALL_TREES` (500) maps of `SMALL_KEYS` (20) distinct keys uniform on `[0, 500)`; the stress-ng `sparsematrix` arm `map_get_slot_ptr` (#1680) builds `x << 32 | y` over 10,000 draws on `[0, 500)²` (`sm_10k`) or 1,000,000 draws on `[0, 100000)²` (`sm_1m`), repeats kept once; the `bytesmap_fixed8_*` arms (#1671) and their `short_bytesmap_*/zmap` twins on `ExpanseShortBytesMap` (#1681) build 50k distinct zmap response-dedup keys (`fixed8_stream`: 8 bytes, a 198.18.0.0/15 address and one of four ports big-endian, status and padding zero); `short_bytesmap_get/routes` builds the 50k `routes` keys; `set_or_count` and `set_or_count_batched` (#1871) build two sets from one 50k draw, the keys at indices divisible by 2 (25,000) and by 3 (16,667) |
//! | `insertion_order` | generator draw order — the population is inserted as drawn, neither sorted nor shuffled; the shuffle in this file is applied to the probe stream, not to the build. Exceptions: `sync_strmap_insert_sorted` inserts its keys sorted ascending, the order #1162 reported; the bulk-construction pair (`map_from_sorted_iter`, `map_collect`) takes its `random_sorted` entries sorted ascending, so the builder's no-sort path is measured on a random shape; the `gen_*` arms insert in order of `i`, stress-ng's order, which is not sorted by key (bits 24..31 carry the complement of `i`'s low byte); `map_small_tree` inserts each tree's keys as drawn; `map_get_slot_ptr` inserts its draws as drawn, skipping a draw already present; the `bytesmap_fixed8_*` arms insert in draw order, a scan's pseudo-random visit order |
//! | `probes_and_reuse` | 50k (shuffled), reuse 1.0; the `seq_sorted` cases of `map_get`, `set_contains`, `map_get_batch` and `set_contains_batch` probe the `sequential` population in ascending order (the dense, sorted batch), and their `random_miss50` cases probe 25k shuffled present keys interleaved with 25k misses; `leaf` variants cycle their 24 keys to 50k probes (reuse ≈ 2,083); in the `sync_set_prev_locked` and `sync_set_prev` arms every probe is a present key, so every call answers except the probes of the minimum (1 for `random` and `immed`, 2,083 for `leaf`), each answering `None`; the concurrent count arms take the first `COUNT_OPS` (1,000); the `*_count_range` arms make one inclusive count per probe, 50k ranges: `short` from the probe to the present key 15 ranks above it, `pair` between the probe and the next probe of the shuffled stream (`vs_stock.rs`'s `judyl_count_*` shape), `whole` `0..=u64::MAX` 50k times; `*_remove_partial` removes 137,500 keys in a Fisher–Yates order; `*_rebuild_drained` clones the drained tree once (62,500 keys) and drops the drained one (both 64-bit and 32-bit types); `*_compact_drained` compacts it in place once; `blobmap_compact` and `sync_blobmap_compact` overwrite every key of the 50k blob map once in setup and compact its arena once; `sync_blobmap_reclaim_free` compacts, in setup, an arena of more than 512 4 KiB chunks with 63 of every 64 records removed, then makes `RECLAIM_FREE_INSERTS` (65) plain inserts of fresh keys, two epoch-advance intervals and one, so the advance that frees the retired chunk set falls inside them; the `set_subtree_*` arms make one operation per driven expanse, or `OSC_CYCLES` (8) cycles of 2 × band operations per expanse; the floor drain arms remove their 200 keys once in a shuffled order, and the band arm runs `BAND_CYCLES` (100) cycles of 33 removals and 33 reinsertions of the same 33 keys; `sync32_map_write` makes `S32W_OPS` (2,000) mutations, overwrites of shuffled present keys or the `concurrency` suite writer's own insert/remove stream after `S32W_WARM` (30,000) of its mutations in setup; the bulk-construction pair builds one map from its 50k entries once; `sync32_map_get` makes `S32R_OPS` (4,000) `try_get` probes, shuffled present keys interleaved with misses; `sync_strmap_mem_used` reads `mem_used` `MEM_USED_READS` (4) times over the built `routes` or `short` map, with no probe; `sync_strmap_short_scan` and `sync_strmap_short_scan_capped` make `SHORT_SCANS` (1,000) scans, each from a population key drawn by the file's XorShift (with replacement) reading `limit` records, `limit` uniform on 1..=100, the capped arm with the refill capped at `limit`; `map_remove_revgen` removes every key once in reverse insert order (stress-ng's delete phase) and drops the emptied map inside the arm; `map_small_tree` runs each tree's whole life once — a boxed map, 20 `ins_slot_plain`, `mem_used`, `clear_plain`, drop — counted per tree; `map_get_slot_ptr` probes its draws again in draw order (repeats included), then as many fresh draws, one `get_slot_ptr` each, and `map_get/sm_*` makes the same probes through `get` over the same map; `set_or_count` and `set_or_count_batched` make one `Peekable` merge of the two sets' ascending iterators, one step per union key (33,333), the first through `iter()` and the second through `iter_batched()` |
//! | `hit_rate` | 100%, except the `random_miss50` cases of `map_get`, `set_contains`, `map_get_batch` and `set_contains_batch` (50%), `sync_blobmap_remove_miss`, whose 50k removal probes are all absent (0%), `sync32_map_get` (50%), `map_get_slot_ptr` and `map_get/sm_*` (50%), and `bytesmap_fixed8_get` (50%: every present key and 50k absent ones, shuffled together); the `*_count_range` arms' range ends are present keys, except `whole`'s, `0` and `u64::MAX`, which the `random` population does not hold; `dnsmap_closest_encloser`, `dnsmap_predecessor` and `dnsmap_predecessor_name` probe 50k absent names, each one label below a stored name (0% exact hit; every probe has a stored closest encloser and a predecessor) |
//! | `miss_gen_method` | None for reads, except the `random_miss50` lookup cases, whose misses are `random` draws rejected on membership (`fresh_keys`); the concurrent count arms write, and `sync_blobmap_remove_miss` removes, absent keys drawn from the population's distribution and rejected on membership (`fresh_keys`); `sync32_map_get`'s misses are draws from its keyspace rejected on membership, and so are `map_get_slot_ptr`'s, from its `(x, y)` generator; `bytesmap_fixed8_get`'s and `short_bytesmap_get/zmap`'s misses continue `fixed8_stream` past the population, rejected on membership; the three `dnsmap_*` arms above prefix a label holding `_`, which the name generator's alphabet lacks, to each stored name, so absence holds by construction |
//! | `value_dereference` | `black_box` on retrieved values |
//! | `measured_region` | Clean (setup in setup) |
//! | `arm_symmetry` | Internal trie paths |
//! | `statistics` | iai Callgrind exact counts |
//! | `verdict` | **PASS** `[verified: RUN (CI instruction-counts)]`: Canonical instruction reference. |

// The `library_benchmark` macro expands to modules that carry no docs of
// their own; the workspace `missing_docs` lint does not apply to a bench
// harness.
#![allow(missing_docs)]

use expanse_trie::blobmap::ExpanseBlobMap;
use expanse_trie::bytesmap::ExpanseBytesMap;
use expanse_trie::dns::ExpanseDnsMap;
use expanse_trie::domain::{DomainSet, ExpanseDomainDict, escape_decode, escape_encode};
use expanse_trie::map::ExpanseMap;
use expanse_trie::ordered_bytesmap::ExpanseOrderedBytesMap;
use expanse_trie::set::ExpanseSet;
use expanse_trie::short_bytesmap::ExpanseShortBytesMap;
use expanse_trie::strmap::ExpanseStrMap;
use expanse_trie::sync::{
    SyncExpanseBlobMap, SyncExpanseBytesMap, SyncExpanseMap, SyncExpanseSet, SyncExpanseStrMap,
};
use expanse_trie::{ExpanseBlobMap32, ExpanseMap32, ExpanseSet32, Key32, Value32};
#[cfg(target_os = "linux")]
use iai_callgrind::main;
use iai_callgrind::{
    Callgrind, LibraryBenchmarkConfig, library_benchmark, library_benchmark_group,
};
use std::hint::black_box;

/// Wraps a key for `ExpanseStrMap`.
///
/// `new_unchecked`: the validating constructor would put a whole-key scan
/// inside the measured region, and the arm would measure the check instead of
/// the descent. Every generator in this file emits route-shaped ASCII.
#[inline(always)]
fn tk<B: AsRef<[u8]> + ?Sized>(bytes: &B) -> &expanse_trie::strmap::NulFreeStr {
    // SAFETY: generators in this file emit no NUL bytes.
    unsafe { expanse_trie::strmap::NulFreeStr::new_unchecked(bytes.as_ref()) }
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

/// Population per benchmark. Small enough that callgrind (~50x slowdown)
/// stays practical, large enough to build a real multi-level trie with
/// branches, leaves and the compression ladder all exercised.
const POP: usize = 50_000;

fn keys(dist: &str) -> Vec<u64> {
    let mut rng = XorShift(0x0DDB_1A5E_5EED_0001);
    let mut out = Vec::with_capacity(POP);
    match dist {
        "sequential" => out.extend(0..POP as u64),
        "random" => out.extend((0..POP).map(|_| rng.next())),
        "clustered" => {
            let mut base = 0;
            for i in 0..POP as u64 {
                if i % 256 == 0 {
                    base = rng.next() & !0xFF;
                }
                out.push(base + (i % 256));
            }
        }
        // Small populations that stay in immediates and short leaves —
        // the terminal forms most inserts actually touch.
        "small" => out.extend((0..POP as u64).map(|i| (i % 12) | ((i / 12) << 32))),
        "dense_leaf" => {
            // Generates runs of exactly 32 keys sharing prefixes, creating bitmap leaves (pop > 25).
            for _ in 0..(POP / 32) {
                let prefix = rng.next() & !0xFF;
                for j in 0..32 {
                    out.push(prefix | (j as u64));
                }
            }
        }
        "linear_leaf" => {
            // Generates runs of exactly 15 keys sharing prefixes, creating linear leaves in the 16-element SIMD vector scan band.
            for _ in 0..(POP / 15) {
                let prefix = rng.next() & !0xFF;
                for j in 0..15 {
                    out.push(prefix | (j as u64));
                }
            }
        }
        // Uniform keys confined to one top byte (#1144): every key shares
        // `digit(key, 8)`, so the concurrent map's per-top-digit dirty mask
        // has one bit for the whole population.
        "one_top_byte" => out.extend((0..POP).map(|_| ONE_TOP_BYTE | (rng.next() >> 8))),
        // `i << 40`: every key in bytes 5..7, so each byte-4 expanse holds one
        // key and the trie ends in single-key immediates (the compare suite's
        // `sparse` class, #270, #1687).
        "sparse" => out.extend((0..POP as u64).map(|i| i << 40)),
        // The compare suite's 10,000-key population (#1687), where a
        // `BTreeMap` walks a few contiguous leaf arrays.
        "random_10k" => return (0..COMPARE_POP).map(|_| rng.next()).collect(),
        "sparse_10k" => return (0..COMPARE_POP as u64).map(|i| i << 40).collect(),
        // The stress-ng `judy` stressor's keys (#1666), in its insert order.
        "gen_1k" | "gen_256k" | "gen_4m" => {
            return (0..gen_pop(dist)).map(gen_index).collect();
        }
        other => panic!("unknown distribution {other}"),
    }
    out
}

/// The stress-ng `judy` stressor's key for its `i`-th insert: the complement of
/// `i`'s low byte in bits 24..31 over `i`'s low 24 bits. Consecutive inserts
/// therefore land under 256 different values of bits 24..31, all with bits
/// 32..63 zero (#1666).
fn gen_index(i: u64) -> u64 {
    ((!i & 0xff) << 24) | (i & 0x00ff_ffff)
}

/// Population of a `gen_*` distribution: stress-ng's `--judy-size` minimum,
/// default and maximum.
fn gen_pop(dist: &str) -> u64 {
    match dist {
        "gen_1k" => 1 << 10,
        "gen_256k" => 1 << 18,
        "gen_4m" => 1 << 22,
        other => panic!("not a gen_* distribution: {other}"),
    }
}

/// Population of the `*_10k` distributions: the compare suite's smaller
/// population (`benches/compare.rs`).
const COMPARE_POP: usize = 10_000;

/// The top byte every `one_top_byte` key carries.
const ONE_TOP_BYTE: u64 = 0xA5 << 56;

/// `POP` keys absent from `keys(dist)`, drawn from the same distribution
/// (§8.6 miss shape): `sequential` continues past the population, the others
/// draw from a second seed and reject present keys. A write of one of these
/// lands where a write of a new population key would.
fn fresh_keys(dist: &str) -> Vec<u64> {
    let present: std::collections::HashSet<u64> = keys(dist).into_iter().collect();
    let mut rng = XorShift(0x5EED_F2E5_0000_0002);
    let mut out = Vec::with_capacity(POP);
    while out.len() < POP {
        let k = match dist {
            "sequential" => (POP + out.len()) as u64,
            "random" => rng.next(),
            "one_top_byte" => ONE_TOP_BYTE | (rng.next() >> 8),
            other => panic!("no fresh-key generator for {other}"),
        };
        if !present.contains(&k) {
            out.push(k);
        }
    }
    out
}

/// A prebuilt map plus a probe order that is not the build order (a
/// sequential probe would measure the prefetcher, not the lookup).
fn built_map(dist: &str) -> (ExpanseMap, Vec<u64>) {
    let ks = keys(dist);
    let mut map = ExpanseMap::new();
    for &k in &ks {
        map.insert(k, !k);
    }
    let mut probes = ks;
    let mut rng = XorShift(0x9E37_79B9);
    for i in (1..probes.len()).rev() {
        probes.swap(i, (rng.next() % (i as u64 + 1)) as usize);
    }
    (map, probes)
}

fn built_set(dist: &str) -> (ExpanseSet, Vec<u64>) {
    let ks = keys(dist);
    let mut set = ExpanseSet::new();
    for &k in &ks {
        set.insert(k);
    }
    let mut probes = ks;
    let mut rng = XorShift(0x9E37_79B9);
    for i in (1..probes.len()).rev() {
        probes.swap(i, (rng.next() % (i as u64 + 1)) as usize);
    }
    (set, probes)
}

/// Probe streams for the batched-descent shapes, shared by the batch arms and
/// their scalar twins so each pair reads identical probes.
///
/// * `seq_sorted` — the `sequential` population probed in ascending order:
///   the dense, sorted batch, where consecutive probes share every node above
///   the leaf and a read hint can only re-request a resident line.
/// * `random_miss50` — the `random` population, half its keys (shuffled)
///   interleaved with as many misses drawn from the same generator and
///   rejected on membership (AGENTS.md §8.6): a 50% hit rate whose misses
///   descend like hits.
fn shaped_probes(shape: &str) -> (Vec<u64>, Vec<u64>) {
    match shape {
        "seq_sorted" => {
            let ks = keys("sequential");
            let probes = ks.clone();
            (ks, probes)
        }
        "random_miss50" => {
            let ks = keys("random");
            let mut hits = ks.clone();
            let mut rng = XorShift(0x9E37_79B9);
            for i in (1..hits.len()).rev() {
                hits.swap(i, (rng.next() % (i as u64 + 1)) as usize);
            }
            let misses = fresh_keys("random");
            let mut probes = Vec::with_capacity(POP);
            for i in 0..POP / 2 {
                probes.push(hits[i]);
                probes.push(misses[i]);
            }
            (ks, probes)
        }
        other => panic!("no probe shape {other}"),
    }
}

fn built_map_shaped(shape: &str) -> (ExpanseMap, Vec<u64>) {
    let (ks, probes) = shaped_probes(shape);
    let mut map = ExpanseMap::new();
    for &k in &ks {
        map.insert(k, !k);
    }
    (map, probes)
}

fn built_set_shaped(shape: &str) -> (ExpanseSet, Vec<u64>) {
    let (ks, probes) = shaped_probes(shape);
    let mut set = ExpanseSet::new();
    for &k in &ks {
        set.insert(k);
    }
    (set, probes)
}

// ---- Insert: the larger gap vs stock (issue #1) ----------------------
//
// `keys()` runs in `setup`, not in the body: 50k xorshift steps plus a
// `Vec` growth were being counted as insert work. And the built structure
// is leaked rather than dropped, because a full teardown at the end of
// the body is a different code path measured under the insert label —
// per-function profiles showed `free_subtree` inside the lookup arms,
// which is how this was found. Each benchmark is its own process.

#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = keys)]
#[bench::random(args = ("random",), setup = keys)]
#[bench::clustered(args = ("clustered",), setup = keys)]
#[bench::small(args = ("small",), setup = keys)]
#[bench::dense_leaf(args = ("dense_leaf",), setup = keys)]
#[bench::linear_leaf(args = ("linear_leaf",), setup = keys)]
fn map_insert(ks: Vec<u64>) -> u64 {
    let mut map = ExpanseMap::new();
    for &k in &ks {
        map.insert(black_box(k), black_box(!k));
    }
    let n = map.len();
    core::mem::forget(map);
    black_box(n)
}

#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = keys)]
#[bench::random(args = ("random",), setup = keys)]
#[bench::clustered(args = ("clustered",), setup = keys)]
#[bench::dense_leaf(args = ("dense_leaf",), setup = keys)]
#[bench::linear_leaf(args = ("linear_leaf",), setup = keys)]
#[bench::sparse(args = ("sparse",), setup = keys)]
fn set_insert(ks: Vec<u64>) -> u64 {
    let mut set = ExpanseSet::new();
    for &k in &ks {
        set.insert(black_box(k));
    }
    let n = set.len();
    core::mem::forget(set);
    black_box(n)
}

// The fused single-walk `JudyLIns` path the compat layer uses. `gen_4m` is
// the stress-ng `judy` stressor's insert phase at its maximum size (#1666).
#[library_benchmark]
#[bench::random(args = ("random",), setup = keys)]
#[bench::gen_4m(args = ("gen_4m",), setup = keys)]
fn map_ins_slot(ks: Vec<u64>) -> u64 {
    let mut map = ExpanseMap::new();
    for &k in &ks {
        let slot = map.ins_slot(black_box(k));
        // SAFETY: valid until the next mutation; written immediately.
        unsafe { slot.as_ptr().write(!k) };
    }
    let n = map.len();
    core::mem::forget(map);
    black_box(n)
}

// ---- Lookup ----------------------------------------------------------

// `setup =` keeps the build out of the measured region — without it these
// counted the build too, and the "lookup" number was mostly insert.

#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = built_map)]
#[bench::random(args = ("random",), setup = built_map)]
#[bench::clustered(args = ("clustered",), setup = built_map)]
#[bench::dense_leaf(args = ("dense_leaf",), setup = built_map)]
#[bench::linear_leaf(args = ("linear_leaf",), setup = built_map)]
#[bench::sm_10k(args = ("sm_10k",), setup = built_sm_map)]
#[bench::sm_1m(args = ("sm_1m",), setup = built_sm_map)]
#[bench::seq_sorted(args = ("seq_sorted",), setup = built_map_shaped)]
#[bench::random_miss50(args = ("random_miss50",), setup = built_map_shaped)]
fn map_get(built: (ExpanseMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for &k in &probes {
        sink ^= map.get(black_box(k)).unwrap_or(0);
    }
    // Leaked: taking the map by value dropped it here, so every "lookup"
    // count included a full `free_subtree` walk. On the random arm that
    // was ~10% of the reported number.
    core::mem::forget(map);
    black_box(sink)
}

// The batched descent (#430) over the same map and the same probe order as
// `map_get`, so the two arms are directly comparable.
//
// A HIGHER count here is the expected shape, not a regression. Batching
// overlaps dependent misses across independent lookups rather than removing
// work; per `docs/BENCHMARKING.md` ("Which instrument fits the change") the
// instrument that decides it is wall clock. This arm reports what the overlap
// costs in retired instructions; it is not the verdict.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_map)]
#[bench::seq_sorted(args = ("seq_sorted",), setup = built_map_shaped)]
#[bench::random_miss50(args = ("random_miss50",), setup = built_map_shaped)]
fn map_get_batch(built: (ExpanseMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    // Stack-resident and hoisted out of the loop: the measured region is the
    // descent, not an allocation.
    let mut out = [None::<u64>; 256];
    let mut sink = 0u64;
    for chunk in probes.chunks(256) {
        map.get_batch(chunk, &mut out[..chunk.len()]);
        for v in &out[..chunk.len()] {
            sink ^= v.unwrap_or(0);
        }
    }
    // Leaked for the same reason as `map_get`.
    core::mem::forget(map);
    black_box(sink)
}

// Set-flavor twin of `map_get_batch`, against `set_contains`.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_set)]
#[bench::seq_sorted(args = ("seq_sorted",), setup = built_set_shaped)]
#[bench::random_miss50(args = ("random_miss50",), setup = built_set_shaped)]
fn set_contains_batch(built: (ExpanseSet, Vec<u64>)) -> u64 {
    let (set, probes) = built;
    let mut out = [false; 256];
    let mut hits = 0u64;
    for chunk in probes.chunks(256) {
        hits += set.contains_batch(chunk, &mut out[..chunk.len()]) as u64;
    }
    core::mem::forget(set);
    black_box(hits)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_set)]
#[bench::seq_sorted(args = ("seq_sorted",), setup = built_set_shaped)]
#[bench::random_miss50(args = ("random_miss50",), setup = built_set_shaped)]
fn set_contains(built: (ExpanseSet, Vec<u64>)) -> u64 {
    let (set, probes) = built;
    let mut hits = 0u64;
    for &k in &probes {
        hits += u64::from(set.contains(black_box(k)));
    }
    // Leaked — see `map_get`. Teardown was ~8% of this arm.
    core::mem::forget(set);
    black_box(hits)
}

// ---- Steady-state churn ------------------------------------------------

// Measured region: ONLY the mixed op loop — upsert an existing key,
// insert a fresh neighbour, remove it again. Build is in `setup`; the
// structure is leaked (rule 0). This is the arm the matrix lacked twice
// over: capacity-classed growth was tuned with no benchmark crossing
// class boundaries in steady state, and the locate_slot fix could not
// show its upsert effect because every insert arm inserts each key once,
// fresh. Fresh neighbours (`k ^ 1`) collide with existing random keys
// with probability ~n²/2⁶⁴ — negligible, and deterministic either way.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_map)]
fn map_churn(built: (ExpanseMap, Vec<u64>)) -> u64 {
    let (mut map, probes) = built;
    let mut sink = 0u64;
    for &k in &probes {
        // Upsert of a present key: the steady-state store pattern.
        sink ^= map.insert(black_box(k), black_box(!k)).unwrap_or(0);
        // Insert + remove of a fresh neighbour: crosses whatever
        // capacity-class boundary the local terminal sits at, both ways.
        map.insert(black_box(k ^ 1), k);
        sink ^= u64::from(map.remove(black_box(k ^ 1)).is_some());
    }
    core::mem::forget(map);
    black_box(sink)
}

// ---- Remove and ordered navigation -----------------------------------

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_map)]
fn map_remove(built: (ExpanseMap, Vec<u64>)) -> u64 {
    let (mut map, probes) = built;
    let mut removed = 0u64;
    for &k in &probes {
        removed += u64::from(map.remove(black_box(k)).is_some());
    }
    black_box(removed)
}

/// A map built as stress-ng's `judy` stressor builds it — `ins_slot_plain`
/// (what `JudyLIns` calls) over `gen_index(i)` in order of `i`, the slot
/// written with `i` — plus the keys in its delete order, the reverse (#1666).
fn built_gen_map(dist: &str) -> (ExpanseMap, Vec<u64>) {
    let ks = keys(dist);
    let mut map = ExpanseMap::new();
    for (i, &k) in ks.iter().enumerate() {
        // SAFETY: valid until the next mutation; written immediately.
        unsafe { map.ins_slot_plain(k).as_ptr().write(i as u64) };
    }
    let mut probes = ks;
    probes.reverse();
    (map, probes)
}

// The stress-ng `judy` stressor's delete phase (#1666): every key removed
// through `remove_plain`, what `JudyLDel` calls, in reverse insert order, so
// the map drains to empty. The drop of the emptied map is inside the arm, as
// `JudyLDel` frees the array when its last key goes.
#[library_benchmark]
#[bench::gen_1k(args = ("gen_1k",), setup = built_gen_map)]
#[bench::gen_256k(args = ("gen_256k",), setup = built_gen_map)]
#[bench::gen_4m(args = ("gen_4m",), setup = built_gen_map)]
fn map_remove_revgen(built: (ExpanseMap, Vec<u64>)) -> u64 {
    let (mut map, probes) = built;
    let mut removed = 0u64;
    for &k in &probes {
        removed += u64::from(map.remove_plain(black_box(k)).is_some());
    }
    black_box(removed)
}

/// stress-ng's `sparsematrix --sparsematrix-method judy` cells (#1680):
/// `--sparsematrix-items`, then `--sparsematrix-size`, its default and the
/// `big` cell of the stress-ng suite.
fn sm_shape(dist: &str) -> (usize, u64) {
    match dist {
        "sm_10k" => (10_000, 500),
        "sm_1m" => (1_000_000, 100_000),
        other => panic!("not an sm_* distribution: {other}"),
    }
}

/// stress-ng's sparsematrix key for cell `(x, y)`: `x << 32 | y`.
fn sm_key(rng: &mut XorShift, size: u64) -> u64 {
    let x = rng.next() % size;
    let y = rng.next() % size;
    (x << 32) | y
}

/// A map built as the sparsematrix judy stressor builds it: `items` draws of
/// `(x, y)` uniform on `[0, size)`, each inserted with `ins_slot_plain` (what
/// `JudyLIns` calls) when absent, so a repeated draw keeps its first value.
/// The probes are the stressor's two get phases: the same draws again, in
/// order, all present; then as many fresh draws from the same generator,
/// rejected on membership, all absent (AGENTS.md §8.6).
fn built_sm_map(dist: &str) -> (ExpanseMap, Vec<u64>) {
    let (items, size) = sm_shape(dist);
    let mut rng = XorShift(0x2545_F491_4F6C_DD1D);
    let mut map = ExpanseMap::new();
    let mut probes = Vec::with_capacity(2 * items);
    for _ in 0..items {
        let k = sm_key(&mut rng, size);
        if map.get_slot_ptr(k).is_none() {
            // SAFETY: valid until the next mutation; written immediately.
            unsafe { map.ins_slot_plain(k).as_ptr().write(k ^ 0x5A5A) };
        }
        probes.push(k);
    }
    while probes.len() < 2 * items {
        let k = sm_key(&mut rng, size);
        if map.get_slot_ptr(k).is_none() {
            probes.push(k);
        }
    }
    (map, probes)
}

// The sparsematrix judy stressor's gets (#1680): `get_slot_ptr`, what
// `JudyLGet` calls, over its hit phase and then its miss phase, each value
// read through the returned slot.
#[library_benchmark]
#[bench::sm_10k(args = ("sm_10k",), setup = built_sm_map)]
#[bench::sm_1m(args = ("sm_1m",), setup = built_sm_map)]
fn map_get_slot_ptr(built: (ExpanseMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for &k in &probes {
        if let Some(p) = map.get_slot_ptr(black_box(k)) {
            // SAFETY: the map is not mutated while the slot is read.
            sink ^= unsafe { p.as_ptr().read() };
        }
    }
    // Leaked, as `map_get` does: dropping it here would count the teardown.
    core::mem::forget(map);
    black_box(sink)
}

/// Trees in the `map_small_tree` arm.
const SMALL_TREES: usize = 500;
/// Distinct keys per tree, drawn from `[0, SMALL_RANGE)`.
const SMALL_KEYS: usize = 20;
const SMALL_RANGE: u64 = 500;

/// `SMALL_TREES` key sets of `SMALL_KEYS` distinct keys each, uniform on
/// `[0, SMALL_RANGE)` in draw order: the shape of stress-ng's `sparsematrix
/// hashjudy` method (one JudyL per row, 10,000 items over 500 rows), whose
/// footprint #1666 measured.
fn small_tree_keys(_: &str) -> Vec<[u64; SMALL_KEYS]> {
    let mut rng = XorShift(0x5A11_7EE5_0000_0003);
    (0..SMALL_TREES)
        .map(|_| {
            let mut ks = [0u64; SMALL_KEYS];
            let mut n = 0;
            while n < SMALL_KEYS {
                let k = rng.next() % SMALL_RANGE;
                if !ks[..n].contains(&k) {
                    ks[n] = k;
                    n += 1;
                }
            }
            ks
        })
        .collect()
}

// A small JudyL array's whole life, as the C ABI runs it (#1666): `JudyLIns`
// on a null array boxes a new map, each insert is `ins_slot_plain`, and
// `JudyLFreeArray` reads `mem_used`, runs `clear_plain` and drops the box.
// One operation is one tree.
#[library_benchmark]
#[bench::hashjudy(args = ("hashjudy",), setup = small_tree_keys)]
fn map_small_tree(trees: Vec<[u64; SMALL_KEYS]>) -> u64 {
    let mut sink = 0u64;
    for ks in &trees {
        let mut map = Box::new(ExpanseMap::new());
        for &k in ks {
            // SAFETY: valid until the next mutation; written immediately.
            unsafe { map.ins_slot_plain(black_box(k)).as_ptr().write(k) };
        }
        sink ^= (map.mem_used() + core::mem::size_of::<ExpanseMap>()) as u64;
        map.clear_plain();
        drop(black_box(map));
    }
    black_box(sink)
}

// Set-flavor twin of `map_remove`: every key removed in shuffled order, so
// the set drains to empty; the drop of the emptied set is inside the arm
// as it is there.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_set)]
fn set_remove(built: (ExpanseSet, Vec<u64>)) -> u64 {
    let (mut set, probes) = built;
    let mut removed = 0u64;
    for &k in &probes {
        removed += u64::from(set.remove(black_box(k)));
    }
    black_box(removed)
}

// Drain-and-refill and empty-tree oscillation (#1119): the workloads where
// a tree returns its allocator's blocks when it empties and has to carve
// them again on the next insert. `*_oscillate` inserts and removes one key
// at a time from empty, so the tree empties on every cycle; `*_refill`
// drains the built tree by `remove` and inserts every key again;
// `*_clear_refill` does the same through `clear`. Leaked, so the drop is
// outside the arm and only the cycle is measured.
#[library_benchmark]
#[bench::random(args = ("random",), setup = keys)]
fn map_oscillate(ks: Vec<u64>) -> u64 {
    let mut map = ExpanseMap::new();
    let mut sink = 0u64;
    for &k in &ks {
        map.insert(black_box(k), black_box(k));
        sink ^= map.remove(black_box(k)).unwrap_or(0);
    }
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = keys)]
fn set_oscillate(ks: Vec<u64>) -> u64 {
    let mut set = ExpanseSet::new();
    let mut sink = 0u64;
    for &k in &ks {
        set.insert(black_box(k));
        sink += u64::from(set.remove(black_box(k)));
    }
    core::mem::forget(set);
    black_box(sink)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_map)]
fn map_refill(built: (ExpanseMap, Vec<u64>)) -> u64 {
    let (mut map, probes) = built;
    let mut sink = 0u64;
    for &k in &probes {
        sink ^= map.remove(black_box(k)).unwrap_or(0);
    }
    for &k in &probes {
        map.insert(black_box(k), black_box(k));
    }
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_set)]
fn set_refill(built: (ExpanseSet, Vec<u64>)) -> u64 {
    let (mut set, probes) = built;
    let mut sink = 0u64;
    for &k in &probes {
        sink += u64::from(set.remove(black_box(k)));
    }
    for &k in &probes {
        set.insert(black_box(k));
    }
    core::mem::forget(set);
    black_box(sink)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_map)]
fn map_clear_refill(built: (ExpanseMap, Vec<u64>)) -> u64 {
    let (mut map, probes) = built;
    map.clear();
    for &k in &probes {
        map.insert(black_box(k), black_box(k));
    }
    let n = map.len();
    core::mem::forget(map);
    black_box(n)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_set)]
fn set_clear_refill(built: (ExpanseSet, Vec<u64>)) -> u64 {
    let (mut set, probes) = built;
    set.clear();
    for &k in &probes {
        set.insert(black_box(k));
    }
    let n = set.len();
    core::mem::forget(set);
    black_box(n)
}

// ---- Remove retention (docs/benchmarks/remove_retention/METHODOLOGY.md) ----
//
// The arms the remove-retention pre-registration names (§7.2–§7.4). They were
// added before any condensing code exists, so `main` carries a base-side count
// for each. Every tree is built in `setup` and leaked, so neither the build nor
// the drop is measured.

/// `set_remove_partial` / `map_remove_partial` population: 200,000 uniform
/// random keys at a 60-bit width, λ = 200,000 / 4,096 = 48.8 keys per 2-byte
/// expanse (the headline λ_N of METHODOLOGY §3).
const PARTIAL_N: usize = 200_000;
/// Keys the partial-remove arms keep: 62,500, λ = 15.3 (the headline λ_M).
const PARTIAL_M: usize = 62_500;
/// Key width of the partial-remove population.
const PARTIAL_BITS: u32 = 60;

/// The partial-remove population in generator order (distinct keys, drawn as
/// `remove_retention.rs` draws `random@60`) and the `PARTIAL_N - PARTIAL_M`
/// keys to remove, in a Fisher–Yates order.
fn partial_keys() -> (Vec<u64>, Vec<u64>) {
    let mut rng = XorShift(0x0DDB_1A5E_5EED_0001);
    let mask = (1u64 << PARTIAL_BITS) - 1;
    let mut seen = std::collections::HashSet::with_capacity(PARTIAL_N);
    let mut all = Vec::with_capacity(PARTIAL_N);
    while all.len() < PARTIAL_N {
        let k = rng.next() & mask;
        if seen.insert(k) {
            all.push(k);
        }
    }
    let mut perm = all.clone();
    let mut prng = XorShift(0x5EED_0DE1_E7E5_0002);
    for i in (1..perm.len()).rev() {
        perm.swap(i, (prng.next() % (i as u64 + 1)) as usize);
    }
    perm.truncate(PARTIAL_N - PARTIAL_M);
    (all, perm)
}

fn built_partial_set(_: &str) -> (ExpanseSet, Vec<u64>) {
    let (all, removals) = partial_keys();
    let mut set = ExpanseSet::new();
    for &k in &all {
        set.insert(k);
    }
    (set, removals)
}

fn built_partial_map(_: &str) -> (ExpanseMap, Vec<u64>) {
    let (all, removals) = partial_keys();
    let mut map = ExpanseMap::new();
    for &k in &all {
        map.insert(k, !k);
    }
    (map, removals)
}

// Remove 137,500 of 200,000 keys in shuffled order, down to 62,500: drains
// cascaded expanses below `LEAF_CAP` (METHODOLOGY §7.2). Counted per remove.
#[library_benchmark]
#[bench::random60(args = ("random60",), setup = built_partial_set)]
fn set_remove_partial(built: (ExpanseSet, Vec<u64>)) -> u64 {
    let (mut set, removals) = built;
    let mut removed = 0u64;
    for &k in &removals {
        removed += u64::from(set.remove(black_box(k)));
    }
    core::mem::forget(set);
    black_box(removed)
}

#[library_benchmark]
#[bench::random60(args = ("random60",), setup = built_partial_map)]
fn map_remove_partial(built: (ExpanseMap, Vec<u64>)) -> u64 {
    let (mut map, removals) = built;
    let mut removed = 0u64;
    for &k in &removals {
        removed += u64::from(map.remove(black_box(k)).is_some());
    }
    core::mem::forget(map);
    black_box(removed)
}

/// The `*_remove_partial` set after its removes: 62,500 keys left in a tree
/// grown to 200,000 (`docs/benchmarks/remove_retention/README.md`, "Allocator
/// census and rebuild").
fn drained_partial_set(arg: &str) -> ExpanseSet {
    let (mut set, removals) = built_partial_set(arg);
    for &k in &removals {
        assert!(set.remove(k));
    }
    set
}

fn drained_partial_map(arg: &str) -> ExpanseMap {
    let (mut map, removals) = built_partial_map(arg);
    for &k in &removals {
        assert!(map.remove(k).is_some());
    }
    map
}

// The rebuild arm of the remove-retention census: `clone()` the drained tree
// (the set through `from_sorted_iter`, the map by an ascending insert of every
// entry) and drop the drained one, so the arm counts the copy and the free of
// the old tree. The copy is leaked. Counted per surviving key (62,500).
#[library_benchmark]
#[bench::random60(args = ("random60",), setup = drained_partial_set)]
fn set_rebuild_drained(drained: ExpanseSet) -> u64 {
    let rebuilt = black_box(&drained).clone();
    drop(drained);
    let n = rebuilt.len();
    core::mem::forget(rebuilt);
    black_box(n)
}

#[library_benchmark]
#[bench::random60(args = ("random60",), setup = drained_partial_map)]
fn map_rebuild_drained(drained: ExpanseMap) -> u64 {
    let rebuilt = black_box(&drained).clone();
    drop(drained);
    let n = rebuilt.len();
    core::mem::forget(rebuilt);
    black_box(n)
}

// The compact arm of the remove-retention suite (METHODOLOGY §12.7): the same
// drained tree as `*_rebuild_drained`, compacted in place, so the arm counts
// the ordered walk, the bottom-up build of the new tree and the drop of the
// old one. The compacted tree is leaked. Counted per surviving key (62,500);
// G-cost compares it with the rebuild arm of the same run.
#[library_benchmark]
#[bench::random60(args = ("random60",), setup = drained_partial_set)]
fn set_compact_drained(drained: ExpanseSet) -> u64 {
    let mut set = drained;
    black_box(&mut set).compact();
    let n = set.len();
    core::mem::forget(set);
    black_box(n)
}

#[library_benchmark]
#[bench::random60(args = ("random60",), setup = drained_partial_map)]
fn map_compact_drained(drained: ExpanseMap) -> u64 {
    let mut map = drained;
    black_box(&mut map).compact();
    let n = map.len();
    core::mem::forget(map);
    black_box(n)
}

fn drained_partial_sync_set(_: &str) -> SyncExpanseSet {
    let (all, removals) = partial_keys();
    let set = SyncExpanseSet::new();
    for &k in &all {
        set.insert(k);
    }
    for &k in &removals {
        assert!(set.remove(k));
    }
    set
}

fn drained_partial_sync_map(_: &str) -> SyncExpanseMap {
    let (all, removals) = partial_keys();
    let map = SyncExpanseMap::new();
    for &k in &all {
        map.insert(k, !k);
    }
    for &k in &removals {
        assert!(map.remove(k).is_some());
    }
    map
}

// The compact arm of the remove-retention suite on concurrent wrappers (Refs #1200):
// the same drained tree as `*_compact_drained` under `SyncExpanseSet` and
// `SyncExpanseMap`. Counted per surviving key (62,500).
#[library_benchmark]
#[bench::random60(args = ("random60",), setup = drained_partial_sync_set)]
fn sync_set_compact_drained(drained: SyncExpanseSet) -> u64 {
    black_box(&drained).compact();
    let n = drained.len();
    core::mem::forget(drained);
    black_box(n)
}

#[library_benchmark]
#[bench::random60(args = ("random60",), setup = drained_partial_sync_map)]
fn sync_map_compact_drained(drained: SyncExpanseMap) -> u64 {
    black_box(&drained).compact();
    let n = drained.len();
    core::mem::forget(drained);
    black_box(n)
}

// The baseline twin for G-cost evaluation (Refs #1200, D4): measures the Stage-1
// baseline path (`with_locked` + clone + plain compact) against which the staged
// OCC compaction in `sync_*_compact_drained` is evaluated. Counted per surviving key (62,500).
#[library_benchmark]
#[bench::random60(args = ("random60",), setup = drained_partial_sync_set)]
fn sync_set_compact_baseline(drained: SyncExpanseSet) -> u64 {
    let n = black_box(&drained).with_locked(|inner| {
        let mut cloned = inner.clone();
        cloned.compact();
        let len = cloned.len();
        core::mem::forget(cloned);
        len
    });
    core::mem::forget(drained);
    black_box(n)
}

#[library_benchmark]
#[bench::random60(args = ("random60",), setup = drained_partial_sync_map)]
fn sync_map_compact_baseline(drained: SyncExpanseMap) -> u64 {
    let n = black_box(&drained).with_locked(|inner| {
        let mut cloned = inner.clone();
        cloned.compact();
        let len = cloned.len();
        core::mem::forget(cloned);
        len
    });
    core::mem::forget(drained);
    black_box(n)
}

// 32-bit rebuild arms of the remove-retention suite (#1200): mirrors
// `set_rebuild_drained` and `map_rebuild_drained` on `ExpanseSet32` and
// `ExpanseMap32`, measuring the clone-rebuild path so G-cost has an established baseline.
// Counted per surviving key (62,500).

/// `set32_rebuild_drained` / `map32_rebuild_drained` population: 200,000
/// uniform random keys at a 28-bit width (top 4 bits 0), λ = 200,000 / 4,096 = 48.8
/// keys per 2-byte expanse, mirroring the 64-bit headline cell (METHODOLOGY §3).
const PARTIAL32_N: usize = 200_000;
/// Keys the 32-bit partial-remove arms keep: 62,500, λ = 15.3 (mirroring PARTIAL_M).
const PARTIAL32_M: usize = 62_500;
/// Key width of the 32-bit partial-remove population (4,096 2-byte expanses).
const PARTIAL32_BITS: u32 = 28;

fn partial_keys32() -> (Vec<Key32>, Vec<Key32>) {
    let mut rng = XorShift(0x0DDB_1A5E_5EED_0001);
    let mask = (1u64 << PARTIAL32_BITS) - 1;
    let mut seen = std::collections::HashSet::with_capacity(PARTIAL32_N);
    let mut all = Vec::with_capacity(PARTIAL32_N);
    while all.len() < PARTIAL32_N {
        let k = (rng.next() & mask) as Key32;
        if seen.insert(k) {
            all.push(k);
        }
    }
    let mut perm = all.clone();
    let mut prng = XorShift(0x5EED_0DE1_E7E5_0002);
    for i in (1..perm.len()).rev() {
        perm.swap(i, (prng.next() % (i as u64 + 1)) as usize);
    }
    perm.truncate(PARTIAL32_N - PARTIAL32_M);
    (all, perm)
}

fn built_partial_set32(_: &str) -> (ExpanseSet32, Vec<Key32>) {
    let (all, removals) = partial_keys32();
    let mut set = ExpanseSet32::new();
    for &k in &all {
        set.insert(k);
    }
    (set, removals)
}

fn built_partial_map32(_: &str) -> (ExpanseMap32, Vec<Key32>) {
    let (all, removals) = partial_keys32();
    let mut map = ExpanseMap32::new();
    for &k in &all {
        map.insert(k, !k);
    }
    (map, removals)
}

fn drained_partial_set32(arg: &str) -> ExpanseSet32 {
    let (mut set, removals) = built_partial_set32(arg);
    for &k in &removals {
        assert!(set.remove(k));
    }
    set
}

fn drained_partial_map32(arg: &str) -> ExpanseMap32 {
    let (mut map, removals) = built_partial_map32(arg);
    for &k in &removals {
        assert!(map.remove(k).is_some());
    }
    map
}

#[library_benchmark]
#[bench::random28(args = ("random28",), setup = drained_partial_set32)]
fn set32_rebuild_drained(drained: ExpanseSet32) -> u64 {
    let rebuilt = black_box(&drained).clone();
    drop(drained);
    let n = rebuilt.len() as u64;
    core::mem::forget(rebuilt);
    black_box(n)
}

#[library_benchmark]
#[bench::random28(args = ("random28",), setup = drained_partial_map32)]
fn map32_rebuild_drained(drained: ExpanseMap32) -> u64 {
    let rebuilt = black_box(&drained).clone();
    drop(drained);
    let n = rebuilt.len() as u64;
    core::mem::forget(rebuilt);
    black_box(n)
}

// 32-bit compact arms of the remove-retention suite (#1200): mirrors
// `set_compact_drained` and `map_compact_drained` on `ExpanseSet32` and
// `ExpanseMap32`, compacting the drained tree in place. The compacted tree is
// leaked. Counted per surviving key (62,500); G-cost compares each with its
// matching rebuild arm in the same run.
#[library_benchmark]
#[bench::random28(args = ("random28",), setup = drained_partial_set32)]
fn set32_compact_drained(mut drained: ExpanseSet32) -> u64 {
    black_box(&mut drained).compact();
    let n = drained.len() as u64;
    core::mem::forget(drained);
    black_box(n)
}

#[library_benchmark]
#[bench::random28(args = ("random28",), setup = drained_partial_map32)]
fn map32_compact_drained(mut drained: ExpanseMap32) -> u64 {
    black_box(&mut drained).compact();
    let n = drained.len() as u64;
    core::mem::forget(drained);
    black_box(n)
}

// The shrink_to_fit arm of the remove-retention suite: the same drained tree
// as `*_compact_drained`, with retained memory returned via shrink_to_fit().
// Counted per surviving key (62,500).
#[library_benchmark]
#[bench::random60(args = ("random60",), setup = drained_partial_set)]
fn set_shrink_drained(drained: ExpanseSet) -> u64 {
    let mut set = drained;
    let released = black_box(&mut set).shrink_to_fit();
    let n = set.len();
    core::mem::forget(set);
    black_box(n ^ (released as u64))
}

#[library_benchmark]
#[bench::random60(args = ("random60",), setup = drained_partial_map)]
fn map_shrink_drained(drained: ExpanseMap) -> u64 {
    let mut map = drained;
    let released = black_box(&mut map).shrink_to_fit();
    let n = map.len();
    core::mem::forget(map);
    black_box(n ^ (released as u64))
}

fn shrink_drained_map_with_keys(arg: &str) -> (ExpanseMap, Vec<u64>) {
    let (mut map, removals) = built_partial_map(arg);
    for &k in &removals {
        assert!(map.remove(k).is_some());
    }
    map.shrink_to_fit();
    (map, removals)
}

// Regrowth after shrink_to_fit(): re-inserts the 137,500 drained keys into the
// shrunk map, measuring the O(1) recarving of released slab pages vs allocating
// new regions. Counted per re-inserted key (137,500).
#[library_benchmark]
#[bench::random60(args = ("random60",), setup = shrink_drained_map_with_keys)]
fn map_regrow_after_shrink(input: (ExpanseMap, Vec<u64>)) -> u64 {
    let (mut map, reinsertions) = input;
    let mut inserted = 0u64;
    for &k in &reinsertions {
        inserted += u64::from(map.insert(black_box(k), black_box(!k)).is_none());
    }
    core::mem::forget(map);
    black_box(inserted)
}

// Bulk construction: `ExpanseMap::from_sorted_iter` against `collect()` (an
// insert per entry) over the same `POP` entries `(k, !k)`. `sequential` is
// ascending (the builder's no-sort path), `random` is generator order (the
// builder sorts first), `random_sorted` is the same random keys ascending
// (the no-sort path on a random shape). The entries are built in `setup`;
// the built map is leaked, so neither arm counts a teardown (see
// `map_insert`). Each arm drops its input `Vec` after the build — the same
// free in both arms. Counted per entry (50,000).
fn entries(dist: &str) -> Vec<(u64, u64)> {
    let mut ks = match dist {
        "random_sorted" => keys("random"),
        other => keys(other),
    };
    if dist == "random_sorted" {
        ks.sort_unstable();
    }
    ks.into_iter().map(|k| (k, !k)).collect()
}

#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = entries)]
#[bench::random(args = ("random",), setup = entries)]
#[bench::random_sorted(args = ("random_sorted",), setup = entries)]
fn map_from_sorted_iter(es: Vec<(u64, u64)>) -> u64 {
    let map = ExpanseMap::from_sorted_iter(black_box(&es).iter().copied());
    let n = map.len();
    core::mem::forget(map);
    drop(es);
    black_box(n)
}

#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = entries)]
#[bench::random(args = ("random",), setup = entries)]
#[bench::random_sorted(args = ("random_sorted",), setup = entries)]
fn map_collect(es: Vec<(u64, u64)>) -> u64 {
    let map: ExpanseMap = black_box(&es).iter().copied().collect();
    let n = map.len();
    core::mem::forget(map);
    drop(es);
    black_box(n)
}

// Bulk construction (32-bit): `ExpanseSet32::from_sorted_iter` against sequential
// insert (`set32_insert_sorted`), and `ExpanseMap32::from_sorted_iter` against
// sequential insert (`map32_insert_sorted`) over the same 10,000 keys/entries (#1200 Path B).
// `sequential` is ascending, `random` is generator order, `random_sorted` is
// the same random keys sorted ascending. Counted per key/entry (10,000).
fn keys32_build(dist: &str) -> Vec<Key32> {
    let mut x: u64 = 0x2545_F491_4F6C_DD1D;
    // `random_sorted` is the `random` draw sorted ascending, as the 64-bit
    // `entries` builder does: no dedup, so the population stays 10,000 (the
    // ops count `scripts/perf_report.py` divides by); the generator draws no
    // duplicate at this seed. The assertions below pin the sequential-shape
    // defect of #1455 closed, and an unrecognised name panics rather than
    // falling through to another shape.
    if dist == "random_sorted" {
        let mut ks = keys32_build("random");
        ks.sort_unstable();
        assert_eq!(
            ks.len(),
            10_000,
            "random_sorted keeps the random population"
        );
        assert!(
            ks != keys32_build("sequential"),
            "random_sorted must not be the sequential workload (#1455)"
        );
        assert!(
            ks.windows(2).all(|w| w[0] <= w[1]),
            "random_sorted is ascending"
        );
        return ks;
    }
    (0..10_000u32)
        .map(|i| match dist {
            "random" => {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 16) as Key32
            }
            "clustered" => (i / 8) * 4096 + (i % 8),
            "sequential" => 1_000 + i,
            other => panic!("unknown distribution {other}"),
        })
        .collect()
}

fn entries32_build(dist: &str) -> Vec<(Key32, Value32)> {
    keys32_build(dist)
        .into_iter()
        .enumerate()
        .map(|(i, k)| (k, (i * 3) as Value32))
        .collect()
}

#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = keys32_build)]
#[bench::random(args = ("random",), setup = keys32_build)]
#[bench::random_sorted(args = ("random_sorted",), setup = keys32_build)]
fn set32_from_sorted_iter(ks: Vec<Key32>) -> u64 {
    let set = ExpanseSet32::from_sorted_iter(black_box(&ks).iter().copied());
    let n = set.len() as u64;
    core::mem::forget(set);
    drop(ks);
    black_box(n)
}

#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = keys32_build)]
#[bench::random(args = ("random",), setup = keys32_build)]
#[bench::random_sorted(args = ("random_sorted",), setup = keys32_build)]
fn set32_insert_sorted(ks: Vec<Key32>) -> u64 {
    let mut set = ExpanseSet32::new();
    for &k in black_box(&ks) {
        set.insert(k);
    }
    let n = set.len() as u64;
    core::mem::forget(set);
    drop(ks);
    black_box(n)
}

#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = entries32_build)]
#[bench::random(args = ("random",), setup = entries32_build)]
#[bench::random_sorted(args = ("random_sorted",), setup = entries32_build)]
fn map32_from_sorted_iter(es: Vec<(Key32, Value32)>) -> u64 {
    let map = ExpanseMap32::from_sorted_iter(black_box(&es).iter().copied());
    let n = map.len() as u64;
    core::mem::forget(map);
    drop(es);
    black_box(n)
}

#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = entries32_build)]
#[bench::random(args = ("random",), setup = entries32_build)]
#[bench::random_sorted(args = ("random_sorted",), setup = entries32_build)]
fn map32_insert_sorted(es: Vec<(Key32, Value32)>) -> u64 {
    let mut map = ExpanseMap32::new();
    for &(k, v) in black_box(&es) {
        map.insert(k, v);
    }
    let n = map.len() as u64;
    core::mem::forget(map);
    drop(es);
    black_box(n)
}

/// Level-6 expanses the subtree arms drive (METHODOLOGY §7.3, §7.4: E).
const SUBTREE_E: usize = 1_024;
/// Spacing of the driven expanses among the 65,536 2-byte prefixes.
const SUBTREE_STRIDE: usize = 65_536 / SUBTREE_E;
/// The `H1` arm's threshold, `LEAF_CAP - 1` (METHODOLOGY §5.2).
const SUBTREE_T_H1: usize = expanse_trie::types::LEAF_CAP - 1;
/// The `wide` arm's threshold, `LEAF_CAP - 8` (METHODOLOGY §5.2).
const SUBTREE_T_WIDE: usize = expanse_trie::types::LEAF_CAP - 8;
/// Full insert/remove cycles per expanse in the oscillation arm.
const OSC_CYCLES: usize = 8;

/// Key `j` of driven expanse `e`: 2-byte prefix `e * SUBTREE_STRIDE`, a third
/// byte distinct for every `j < 256` (so a cascaded expanse is a branch of
/// single-key children), and 40 low bits from `rng`.
fn subtree_key(e: usize, j: usize, rng: &mut XorShift) -> u64 {
    let prefix = (e * SUBTREE_STRIDE) as u64;
    let third = ((j * 37 + e) & 0xFF) as u64;
    (prefix << 48) | (third << 40) | (rng.next() & ((1u64 << 40) - 1))
}

/// A set whose top two levels are `BranchU` (every one of the 65,536 2-byte
/// prefixes populated) with `SUBTREE_E` driven expanses. Each driven expanse
/// draws `drawn` keys, has the first `insert` of them inserted fresh, and is then
/// drained, highest `j` first, to `keep` keys. Every other prefix holds one
/// key. Returns the set and, per driven expanse, its `drawn` keys in `j` order.
fn subtree_set(drawn: usize, insert: usize, keep: usize) -> (ExpanseSet, Vec<Vec<u64>>) {
    assert!(keep <= insert && insert <= drawn && drawn <= 256);
    let mut rng = XorShift(0x0DDB_1A5E_5EED_0001);
    let mut set = ExpanseSet::new();
    for p in 0..65_536usize {
        if p % SUBTREE_STRIDE != 0 {
            set.insert(((p as u64) << 48) | (rng.next() & ((1u64 << 48) - 1)));
        }
    }
    let mut expanses = Vec::with_capacity(SUBTREE_E);
    for e in 0..SUBTREE_E {
        let ks: Vec<u64> = (0..drawn).map(|j| subtree_key(e, j, &mut rng)).collect();
        for &k in &ks[..insert] {
            assert!(set.insert(k));
        }
        for &k in ks[keep..insert].iter().rev() {
            assert!(set.remove(k));
        }
        expanses.push(ks);
    }
    (set, expanses)
}

/// Oscillation input: the band's lower edge, `LEAF_CAP + 1 - band` keys.
fn osc_setup(band: usize) -> (ExpanseSet, Vec<Vec<u64>>, usize) {
    let cap1 = expanse_trie::types::LEAF_CAP + 1;
    let (set, ex) = subtree_set(cap1, cap1, cap1);
    (set, ex, band)
}

// METHODOLOGY §7.3: every driven expanse cascaded at `LEAF_CAP + 1` keys, then
// `OSC_CYCLES` cycles per expanse of removing its highest `band` keys and
// inserting them again. `band2` crosses `LEAF_CAP + 1 ↔ LEAF_CAP - 1` (H = 1),
// `band9` crosses `LEAF_CAP + 1 ↔ LEAF_CAP - 8` (H = 8). Counted per operation:
// `OSC_CYCLES × SUBTREE_E × 2 × band`.
#[library_benchmark]
#[bench::band2(args = (2,), setup = osc_setup)]
#[bench::band9(args = (9,), setup = osc_setup)]
fn set_subtree_boundary_oscillate(built: (ExpanseSet, Vec<Vec<u64>>, usize)) -> u64 {
    let (mut set, expanses, band) = built;
    let mut sink = 0u64;
    for _ in 0..OSC_CYCLES {
        for ks in &expanses {
            let lo = ks.len() - band;
            for &k in ks[lo..].iter().rev() {
                sink += u64::from(set.remove(black_box(k)));
            }
            for &k in &ks[lo..] {
                sink += u64::from(set.insert(black_box(k)));
            }
        }
    }
    core::mem::forget(set);
    black_box(sink)
}

/// Split pair input: every driven expanse a fresh leaf of `pop` keys (built by
/// insertion only), and the key each measured insert adds.
fn split_leaf_setup(pop: usize) -> (ExpanseSet, Vec<u64>) {
    let (set, ex) = subtree_set(pop + 1, pop, pop);
    let adds = ex.iter().map(|ks| ks[pop]).collect();
    (set, adds)
}

fn insert_each(built: (ExpanseSet, Vec<u64>)) -> u64 {
    let (mut set, adds) = built;
    let mut sink = 0u64;
    for &k in &adds {
        sink += u64::from(set.insert(black_box(k)));
    }
    core::mem::forget(set);
    black_box(sink)
}

// METHODOLOGY §7.4, C_split: one insert into each of `SUBTREE_E` full
// `LEAF_CAP`-key leaves, so every insert cascades its expanse.
#[library_benchmark]
#[bench::e1024(args = (expanse_trie::types::LEAF_CAP,), setup = split_leaf_setup)]
fn set_subtree_split(built: (ExpanseSet, Vec<u64>)) -> u64 {
    insert_each(built)
}

// The control of `set_subtree_split`: one insert into each of `SUBTREE_E`
// `LEAF_CAP - 1`-key leaves, the same slot class, no cascade.
#[library_benchmark]
#[bench::e1024(args = (expanse_trie::types::LEAF_CAP - 1,), setup = split_leaf_setup)]
fn set_subtree_split_control(built: (ExpanseSet, Vec<u64>)) -> u64 {
    insert_each(built)
}

/// Condense pair input: each driven expanse cascaded at `LEAF_CAP + 1` keys
/// and drained to `pop` keys (a `BranchB` of single-key children), and the
/// key each measured remove takes out.
fn condense_setup(pop: usize) -> (ExpanseSet, Vec<u64>) {
    let cap1 = expanse_trie::types::LEAF_CAP + 1;
    let (set, ex) = subtree_set(cap1, cap1, pop);
    let takes = ex.iter().map(|ks| ks[pop - 1]).collect();
    (set, takes)
}

fn remove_each(built: (ExpanseSet, Vec<u64>)) -> u64 {
    let (mut set, takes) = built;
    let mut sink = 0u64;
    for &k in &takes {
        sink += u64::from(set.remove(black_box(k)));
    }
    core::mem::forget(set);
    black_box(sink)
}

// METHODOLOGY §7.4, C_condense: one remove from each of `SUBTREE_E` drained
// expanses at `T + 1` keys, so under the arm with threshold T every remove
// lands on T and condenses. `h1` is T = `LEAF_CAP - 1`, `wide` is
// T = `LEAF_CAP - 8`; the input matching a build's arm is the one its
// C_condense reads.
#[library_benchmark]
#[bench::h1(args = (SUBTREE_T_H1 + 1,), setup = condense_setup)]
#[bench::wide(args = (SUBTREE_T_WIDE + 1,), setup = condense_setup)]
fn set_subtree_condense(built: (ExpanseSet, Vec<u64>)) -> u64 {
    remove_each(built)
}

// The control of `set_subtree_condense`: the same remove from expanses at
// `T + 2` keys, which lands on `T + 1`, not an evaluation point of either arm.
#[library_benchmark]
#[bench::h1(args = (SUBTREE_T_H1 + 2,), setup = condense_setup)]
#[bench::wide(args = (SUBTREE_T_WIDE + 2,), setup = condense_setup)]
fn set_subtree_condense_control(built: (ExpanseSet, Vec<u64>)) -> u64 {
    remove_each(built)
}

// Snapshot by deep copy (#1103): `Clone` rebuilds by ordered iteration, so
// an arm measures iteration plus an ascending insert per key. The original
// is built in `setup`, and both it and the copy are leaked (see `map_get`).
#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = built_map)]
#[bench::random(args = ("random",), setup = built_map)]
fn map_clone(built: (ExpanseMap, Vec<u64>)) -> u64 {
    let (map, _) = built;
    let copy = black_box(&map).clone();
    let n = copy.len();
    core::mem::forget(copy);
    core::mem::forget(map);
    black_box(n)
}

#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = built_set)]
#[bench::random(args = ("random",), setup = built_set)]
fn set_clone(built: (ExpanseSet, Vec<u64>)) -> u64 {
    let (set, _) = built;
    let copy = black_box(&set).clone();
    let n = copy.len();
    core::mem::forget(copy);
    core::mem::forget(set);
    black_box(n)
}

// Full ascending walks. The `_10k` and `sparse` arms are the compare suite's
// iteration cells (#1687); `set_iterate` is the same walk without values.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_map)]
#[bench::sequential(args = ("sequential",), setup = built_map)]
#[bench::clustered(args = ("clustered",), setup = built_map)]
#[bench::sparse(args = ("sparse",), setup = built_map)]
#[bench::random_10k(args = ("random_10k",), setup = built_map)]
#[bench::sparse_10k(args = ("sparse_10k",), setup = built_map)]
fn map_iterate(built: (ExpanseMap, Vec<u64>)) -> u64 {
    let (map, _) = built;
    let mut sink = 0u64;
    for (k, v) in map.iter() {
        sink ^= k ^ v;
    }
    // Leaked — see `map_get`.
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_set)]
#[bench::sequential(args = ("sequential",), setup = built_set)]
#[bench::clustered(args = ("clustered",), setup = built_set)]
#[bench::dense_leaf(args = ("dense_leaf",), setup = built_set)]
#[bench::sparse(args = ("sparse",), setup = built_set)]
#[bench::random_10k(args = ("random_10k",), setup = built_set)]
#[bench::sparse_10k(args = ("sparse_10k",), setup = built_set)]
fn set_iterate(built: (ExpanseSet, Vec<u64>)) -> u64 {
    let (set, _) = built;
    let mut sink = 0u64;
    for k in set.iter() {
        sink ^= k;
    }
    // Leaked — see `map_get`.
    core::mem::forget(set);
    black_box(sink)
}

// The buffered-batch candidate (#1871): the same walks and sinks as
// `map_iterate` / `set_iterate`, through `iter_batched()` (16-entry inline
// buffer, out-of-line refill). The pairs are compared cell by cell.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_map)]
#[bench::sequential(args = ("sequential",), setup = built_map)]
#[bench::clustered(args = ("clustered",), setup = built_map)]
#[bench::sparse(args = ("sparse",), setup = built_map)]
#[bench::random_10k(args = ("random_10k",), setup = built_map)]
#[bench::sparse_10k(args = ("sparse_10k",), setup = built_map)]
fn map_iterate_batched(built: (ExpanseMap, Vec<u64>)) -> u64 {
    let (map, _) = built;
    let mut sink = 0u64;
    for (k, v) in map.iter_batched() {
        sink ^= k ^ v;
    }
    // Leaked — see `map_get`.
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_set)]
#[bench::sequential(args = ("sequential",), setup = built_set)]
#[bench::clustered(args = ("clustered",), setup = built_set)]
#[bench::dense_leaf(args = ("dense_leaf",), setup = built_set)]
#[bench::sparse(args = ("sparse",), setup = built_set)]
#[bench::random_10k(args = ("random_10k",), setup = built_set)]
#[bench::sparse_10k(args = ("sparse_10k",), setup = built_set)]
fn set_iterate_batched(built: (ExpanseSet, Vec<u64>)) -> u64 {
    let (set, _) = built;
    let mut sink = 0u64;
    for k in set.iter_batched() {
        sink ^= k;
    }
    // Leaked — see `map_get`.
    core::mem::forget(set);
    black_box(sink)
}

/// Two sets from one draw of `keys(dist)`: `a` holds the keys at indices
/// divisible by 2, `b` those divisible by 3, so a sixth of the draw is in
/// both and the union is the 33,333 indices divisible by 2 or 3.
fn built_set_pair(dist: &str) -> (ExpanseSet, ExpanseSet) {
    let ks = keys(dist);
    let a: ExpanseSet = ks.iter().step_by(2).copied().collect();
    let b: ExpanseSet = ks.iter().step_by(3).copied().collect();
    (a, b)
}

/// Union cardinality by a `Peekable` merge of two ascending iterators: the
/// composed-operation shape of `expanse_or_count` in the search benches,
/// which #1871 needs `next()` to stay small for.
#[inline(always)]
fn or_count_peekable<I: Iterator<Item = u64>>(a: I, b: I) -> u64 {
    let mut ia = a.peekable();
    let mut ib = b.peekable();
    let mut count = 0u64;
    loop {
        match (ia.peek(), ib.peek()) {
            (Some(&x), Some(&y)) => {
                if x == y {
                    ia.next();
                    ib.next();
                } else if x < y {
                    ia.next();
                } else {
                    ib.next();
                }
                count += 1;
            }
            (Some(_), None) => {
                ia.next();
                count += 1;
            }
            (None, Some(_)) => {
                ib.next();
                count += 1;
            }
            (None, None) => break,
        }
    }
    count
}

// The composed union over the existing iterators, the control of
// `set_or_count_batched` (#1871).
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_set_pair)]
#[bench::sequential(args = ("sequential",), setup = built_set_pair)]
#[bench::clustered(args = ("clustered",), setup = built_set_pair)]
#[bench::sparse(args = ("sparse",), setup = built_set_pair)]
fn set_or_count(pair: (ExpanseSet, ExpanseSet)) -> u64 {
    let (a, b) = pair;
    let n = or_count_peekable(black_box(&a).iter(), black_box(&b).iter());
    // Leaked — see `map_get`.
    core::mem::forget(a);
    core::mem::forget(b);
    black_box(n)
}

// The same composed union over two buffered-batch iterators (#1871).
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_set_pair)]
#[bench::sequential(args = ("sequential",), setup = built_set_pair)]
#[bench::clustered(args = ("clustered",), setup = built_set_pair)]
#[bench::sparse(args = ("sparse",), setup = built_set_pair)]
fn set_or_count_batched(pair: (ExpanseSet, ExpanseSet)) -> u64 {
    let (a, b) = pair;
    let n = or_count_peekable(black_box(&a).iter_batched(), black_box(&b).iter_batched());
    // Leaked — see `map_get`.
    core::mem::forget(a);
    core::mem::forget(b);
    black_box(n)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_map)]
#[bench::sequential(args = ("sequential",), setup = built_map)]
#[bench::clustered(args = ("clustered",), setup = built_map)]
fn map_nav(built: (ExpanseMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for &k in &probes {
        if let Some((next_k, next_v)) = map.next_at_or_after(black_box(k)) {
            sink ^= next_k ^ next_v;
        }
    }
    // Leaked — see `map_get`.
    core::mem::forget(map);
    black_box(sink)
}

// The strict predecessor of a present key. Whenever the probe is the smallest
// key in its terminal, the walk leaves that subtree and descends a sibling to
// its maximum: the backtracking path that `next_at_or_after` on a present key
// never takes, and the one an optimistic ordered read must validate (#900).
// The three key shapes place terminal boundaries differently.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_map)]
#[bench::sequential(args = ("sequential",), setup = built_map)]
#[bench::clustered(args = ("clustered",), setup = built_map)]
fn map_prev(built: (ExpanseMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for &k in &probes {
        if let Some((prev_k, prev_v)) = map.prev_before(black_box(k)) {
            sink ^= prev_k ^ prev_v;
        }
    }
    // Leaked — see `map_get`.
    core::mem::forget(map);
    black_box(sink)
}

// The set twins of `map_nav` and `map_prev` (#900): the single-threaded
// references for a set reader's ordered reads (#1194). Same keys, probe
// stream and ops count as the map arms; every probe is a present key, so every
// `next_at_or_after` answers and every `prev_before` answers except the one
// probe that is the minimum, which the count assertions pin.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_set)]
#[bench::sequential(args = ("sequential",), setup = built_set)]
#[bench::clustered(args = ("clustered",), setup = built_set)]
fn set_nav(built: (ExpanseSet, Vec<u64>)) -> u64 {
    let (set, probes) = built;
    let pop = set.len();
    let mut sink = 0u64;
    let mut found = 0u64;
    for &k in &probes {
        if let Some(next_k) = set.next_at_or_after(black_box(k)) {
            sink ^= next_k;
            found += 1;
        }
    }
    assert_eq!(
        found, pop,
        "every present key answers its own successor query"
    );
    // Leaked — see `map_get`.
    core::mem::forget(set);
    black_box(sink)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_set)]
#[bench::sequential(args = ("sequential",), setup = built_set)]
#[bench::clustered(args = ("clustered",), setup = built_set)]
fn set_prev(built: (ExpanseSet, Vec<u64>)) -> u64 {
    let (set, probes) = built;
    let pop = set.len();
    let mut sink = 0u64;
    let mut found = 0u64;
    for &k in &probes {
        if let Some(prev_k) = set.prev_before(black_box(k)) {
            sink ^= prev_k;
            found += 1;
        }
    }
    assert_eq!(
        found,
        pop - 1,
        "every present key but the minimum has a predecessor"
    );
    // Leaked — see `map_get`.
    core::mem::forget(set);
    black_box(sink)
}

// A full forward scan through the stateful cursor (#1142): one `next` per
// entry, the path kept between steps. The single-threaded reference for a
// concurrent batch cursor; no other arm covers `MapCursor`.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_map)]
#[bench::sequential(args = ("sequential",), setup = built_map)]
#[bench::clustered(args = ("clustered",), setup = built_map)]
fn map_cursor_scan(built: (ExpanseMap, Vec<u64>)) -> u64 {
    let (map, _probes) = built;
    let mut sink = 0u64;
    let mut n = 0usize;
    let mut cur = map.cursor();
    while let Some((k, v)) = cur.next() {
        sink ^= k ^ v;
        n += 1;
    }
    assert_eq!(n, POP, "the scan visits every entry once");
    // Leaked — see `map_get`.
    core::mem::forget(map);
    black_box(sink)
}

// A full forward scan through the bounded range cursor (#1142): one `next` per
// entry, measuring the bounded path under range bounds.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_map)]
#[bench::sequential(args = ("sequential",), setup = built_map)]
#[bench::clustered(args = ("clustered",), setup = built_map)]
fn map_range_cursor_scan(built: (ExpanseMap, Vec<u64>)) -> u64 {
    let (map, _probes) = built;
    let mut sink = 0u64;
    let mut n = 0usize;
    let mut cur = map.range_cursor(..);
    while let Some((k, v)) = cur.next() {
        sink ^= k ^ v;
        n += 1;
    }
    assert_eq!(n, POP, "the range scan visits every entry once");
    // Leaked — see `map_get`.
    core::mem::forget(map);
    black_box(sink)
}

// Rank from each present key (#1144): `nav::count_below` sums sibling
// `pop0` down the descent. The §6 prerequisite for any change to the
// concurrent count path; `one_top_byte` is that issue's worst case for the
// concurrent fold and is measured here on the plain engine as its control.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_map)]
#[bench::sequential(args = ("sequential",), setup = built_map)]
#[bench::one_top_byte(args = ("one_top_byte",), setup = built_map)]
fn map_count_below(built: (ExpanseMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for &k in &probes {
        sink = sink.wrapping_add(map.count_below(black_box(k)));
    }
    // Leaked — see `map_get`.
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_set)]
#[bench::sequential(args = ("sequential",), setup = built_set)]
#[bench::one_top_byte(args = ("one_top_byte",), setup = built_set)]
fn set_count_below(built: (ExpanseSet, Vec<u64>)) -> u64 {
    let (set, probes) = built;
    let mut sink = 0u64;
    for &k in &probes {
        sink = sink.wrapping_add(set.count_below(black_box(k)));
    }
    core::mem::forget(set);
    black_box(sink)
}

/// Inclusive ranges for the `*_count_range` arms, one per probe, and the sum
/// of their counts (computed from ranks in the sorted key list, so each arm
/// can check its total outside the counted loop's per-call cost).
///
/// - `short`: from a probe to the present key 15 ranks above it (16 keys,
///   fewer within 15 ranks of the maximum): both ends share a deep prefix.
/// - `pair`: between a probe and the next probe in the shuffled stream, the
///   `judyl_count_*` shape in `vs_stock.rs`: both ends present, the width
///   uniform over the population.
/// - `whole`: `0..=u64::MAX`, the whole-array count.
fn count_ranges(dist: &str, shape: &str, probes: &[u64]) -> (Vec<(u64, u64)>, u64) {
    let mut sorted = keys(dist);
    sorted.sort_unstable();
    sorted.dedup();
    let rank = |k: u64| sorted.partition_point(|&x| x < k);
    let n = probes.len();
    let ranges: Vec<(u64, u64)> = match shape {
        "short" => probes
            .iter()
            .map(|&a| (a, sorted[(rank(a) + 15).min(sorted.len() - 1)]))
            .collect(),
        "pair" => (0..n)
            .map(|i| {
                let (x, y) = (probes[i], probes[(i + 1) % n]);
                (x.min(y), x.max(y))
            })
            .collect(),
        "whole" => vec![(0, u64::MAX); n],
        other => panic!("unknown count_range shape {other}"),
    };
    let expected = ranges
        .iter()
        .map(|&(a, b)| (sorted.partition_point(|&x| x <= b) - rank(a)) as u64)
        .sum();
    (ranges, expected)
}

fn built_map_ranges(dist: &str, shape: &str) -> (ExpanseMap, Vec<(u64, u64)>, u64) {
    let (map, probes) = built_map(dist);
    let (ranges, expected) = count_ranges(dist, shape, &probes);
    (map, ranges, expected)
}

fn built_set_ranges(dist: &str, shape: &str) -> (ExpanseSet, Vec<(u64, u64)>, u64) {
    let (set, probes) = built_set(dist);
    let (ranges, expected) = count_ranges(dist, shape, &probes);
    (set, ranges, expected)
}

// Inclusive range count (`JudyLCount` / `Judy1Count` in the engine), one call
// per range (#1742's `judyl_count_*` arms in `vs_stock.rs` measure the same
// path through the C ABI). The §6 prerequisite for a change to
// `count_range` or the `nav::count_below` it calls. The total is checked
// against ranks taken in setup.
#[library_benchmark]
#[bench::random_short(args = ("random", "short"), setup = built_map_ranges)]
#[bench::random_pair(args = ("random", "pair"), setup = built_map_ranges)]
#[bench::random_whole(args = ("random", "whole"), setup = built_map_ranges)]
#[bench::sequential_pair(args = ("sequential", "pair"), setup = built_map_ranges)]
#[bench::clustered_short(args = ("clustered", "short"), setup = built_map_ranges)]
fn map_count_range(built: (ExpanseMap, Vec<(u64, u64)>, u64)) -> u64 {
    let (map, ranges, expected) = built;
    let mut sink = 0u64;
    for &(a, b) in &ranges {
        sink = sink.wrapping_add(map.count_range(black_box(a)..=black_box(b)));
    }
    assert_eq!(sink, expected, "range counts match the setup's ranks");
    // Leaked — see `map_get`.
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::random_short(args = ("random", "short"), setup = built_set_ranges)]
#[bench::random_pair(args = ("random", "pair"), setup = built_set_ranges)]
#[bench::random_whole(args = ("random", "whole"), setup = built_set_ranges)]
#[bench::sequential_pair(args = ("sequential", "pair"), setup = built_set_ranges)]
#[bench::clustered_short(args = ("clustered", "short"), setup = built_set_ranges)]
fn set_count_range(built: (ExpanseSet, Vec<(u64, u64)>, u64)) -> u64 {
    let (set, ranges, expected) = built;
    let mut sink = 0u64;
    for &(a, b) in &ranges {
        sink = sink.wrapping_add(set.count_range(black_box(a)..=black_box(b)));
    }
    assert_eq!(sink, expected, "range counts match the setup's ranks");
    core::mem::forget(set);
    black_box(sink)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_map)]
#[bench::sequential(args = ("sequential",), setup = built_map)]
#[bench::clustered(args = ("clustered",), setup = built_map)]
fn map_range(built: (ExpanseMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    // 100 key-WIDTH windows of 100 key units — NOT 100 elements each. The
    // yield depends entirely on the distribution, and was measured (structural
    // counters in `RawIter`, POP = 50 000) as: `random` 1.00 element/window
    // (the probe key itself; density is ~2.7e-15 per key unit, so a 100-wide
    // window holds nothing else — this cell is a seek + one terminating
    // advance, not a scan), `sequential` 101.00, `clustered` 85.90.
    // Only the sequential and clustered cells exercise real scan streaming.
    for &start in probes.iter().take(100) {
        let end = start.saturating_add(100);
        for (k, v) in map.range(black_box(start..=end)) {
            sink ^= k ^ v;
        }
    }
    // Leaked — see `map_get`.
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_set)]
#[bench::sequential(args = ("sequential",), setup = built_set)]
#[bench::clustered(args = ("clustered",), setup = built_set)]
fn set_range(built: (ExpanseSet, Vec<u64>)) -> u64 {
    let (set, probes) = built;
    let mut sink = 0u64;
    // 100 key-WIDTH windows of 100 key units — see the yield note on
    // `map_range`: the `random` cell yields one element per window and so
    // measures seek, not scan streaming.
    for &start in probes.iter().take(100) {
        let end = start.saturating_add(100);
        for k in set.range(black_box(start..=end)) {
            sink ^= k;
        }
    }
    // Leaked — see `map_get`.
    core::mem::forget(set);
    black_box(sink)
}

#[library_benchmark]
#[bench::sensor_timestamps()]
fn set32_insert() -> ExpanseSet32 {
    let mut set = ExpanseSet32::new();
    for i in 0..10_000 {
        set.insert(black_box(1_700_000_000 + i as Key32));
    }
    black_box(set)
}

#[library_benchmark]
#[bench::sensor_timestamps()]
fn map32_insert() -> ExpanseMap32 {
    let mut map = ExpanseMap32::new();
    for i in 0..10_000 {
        map.insert(black_box(1_700_000_000 + i as Key32), i as Value32);
    }
    black_box(map)
}

// Build in `setup` — the same isolation rule as the 64-bit cells (#375).
// Until #375 the builds ran inside the measured region of `map32_get` and
// `blobmap32_scan`, so those cells counted insert work under a get/scan
// label. The first run after this change therefore shows a large one-time
// instruction-count DROP on both cells: build work leaving the measured
// region, not a real get/scan optimization.

/// Prebuilt 32-bit map — the probe stream is regenerated in the body (it
/// is 500 multiply-and-mask steps, negligible next to the lookups).
fn built_map32(_dist: &str) -> ExpanseMap32 {
    let mut map = ExpanseMap32::new();
    for i in 0..500 {
        map.insert((i * 100_007) & 0x1FFF_FFFF, i);
    }
    map
}

/// Prebuilt 32-bit blob map with IPv4-route-shaped keys.
fn built_blobmap32(_dist: &str) -> ExpanseBlobMap32 {
    let mut blobmap = ExpanseBlobMap32::new();
    for i in 0..2_000 {
        let ip = (10 << 24) | ((i as Key32 / 256) << 16) | ((i as Key32 % 256) << 8);
        blobmap
            .insert(ip, &[0xAA, 0xBB, 0xCC], (i % 16) as u16)
            .unwrap();
    }
    blobmap
}

#[library_benchmark]
#[bench::can_dispatch(args = ("can_dispatch",), setup = built_map32)]
fn map32_get(map: ExpanseMap32) -> u64 {
    let mut sum = 0u64;
    for i in 0..500 {
        if let Some(v) = map.get(black_box((i * 100_007) & 0x1FFF_FFFF)) {
            sum += v as u64;
        }
    }
    // Leaked — see `map_get`: dropping the map here would measure teardown
    // under the lookup label.
    core::mem::forget(map);
    black_box(sum)
}

/// Prebuilt 2,000-entry 32-bit map in three key shapes. Ordered iteration
/// is the cell these exist for, and the shapes decide how deep the trie is:
/// sequential packs into few leaves, clustered spreads runs across
/// expanses, and uniform random builds the deepest paths.
fn keys32(dist: &str) -> Vec<Key32> {
    let mut x: u64 = 0x2545_F491_4F6C_DD1D;
    (0..2_000u32)
        .map(|i| match dist {
            "random" => {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 16) as Key32
            }
            "clustered" => (i / 8) * 4096 + (i % 8),
            "sequential" => 1_000 + i,
            other => panic!("unknown distribution {other}"),
        })
        .collect()
}

fn built_map32_dist(dist: &str) -> ExpanseMap32 {
    let mut map = ExpanseMap32::new();
    for (i, k) in keys32(dist).into_iter().enumerate() {
        map.insert(k, (i * 3) as Value32);
    }
    map
}

fn built_map32_remove(dist: &str) -> (ExpanseMap32, Vec<Key32>) {
    let ks = keys32(dist);
    let mut map = ExpanseMap32::new();
    for (i, &k) in ks.iter().enumerate() {
        map.insert(k, (i * 3) as Value32);
    }
    let mut probes = ks;
    let mut rng = XorShift(0x9E37_79B9);
    for i in (1..probes.len()).rev() {
        probes.swap(i, (rng.next() % (i as u64 + 1)) as usize);
    }
    (map, probes)
}

fn built_set32_dist(dist: &str) -> ExpanseSet32 {
    let mut set = ExpanseSet32::new();
    for k in keys32(dist) {
        set.insert(k);
    }
    set
}

fn built_set32_remove(dist: &str) -> (ExpanseSet32, Vec<Key32>) {
    let ks = keys32(dist);
    let mut set = ExpanseSet32::new();
    for &k in &ks {
        set.insert(k);
    }
    let mut probes = ks;
    let mut rng = XorShift(0x9E37_79B9);
    for i in (1..probes.len()).rev() {
        probes.swap(i, (rng.next() % (i as u64 + 1)) as usize);
    }
    (set, probes)
}

// Full ordered iteration over a 32-bit map: the stack walk's own cell
// (#614). Before it, each key cost a fresh root descent through `first_ge`.
#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = built_map32_dist)]
#[bench::clustered(args = ("clustered",), setup = built_map32_dist)]
#[bench::random(args = ("random",), setup = built_map32_dist)]
fn map32_iterate(map: ExpanseMap32) -> u64 {
    let mut sink = 0u64;
    for (k, v) in map.iter() {
        sink = sink.wrapping_add(u64::from(k) ^ u64::from(v));
    }
    // Leaked — see `map_get`.
    core::mem::forget(map);
    black_box(sink)
}

// Ordered navigation on the 32-bit map from each present key, shuffled:
// `next_at_or_after` lands on the probe itself, and `prev_before` crosses to a
// sibling subtree whenever the probe is its terminal's smallest key. The
// 32-bit twins of `map_nav` and `map_prev`, which the concurrent 32-bit
// ordered reads (#900) are measured against.
#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = built_map32_remove)]
#[bench::clustered(args = ("clustered",), setup = built_map32_remove)]
#[bench::random(args = ("random",), setup = built_map32_remove)]
fn map32_nav(built: (ExpanseMap32, Vec<Key32>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for &k in &probes {
        if let Some((nk, nv)) = map.next_at_or_after(black_box(k)) {
            sink ^= u64::from(nk) ^ u64::from(nv);
        }
    }
    // Leaked — see `map_get`.
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = built_map32_remove)]
#[bench::clustered(args = ("clustered",), setup = built_map32_remove)]
#[bench::random(args = ("random",), setup = built_map32_remove)]
fn map32_prev(built: (ExpanseMap32, Vec<Key32>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for &k in &probes {
        if let Some((pk, pv)) = map.prev_before(black_box(k)) {
            sink ^= u64::from(pk) ^ u64::from(pv);
        }
    }
    // Leaked — see `map_get`.
    core::mem::forget(map);
    black_box(sink)
}

// A bounded range walk over the same maps, through the `RawIter32` cursor.
//
// This is NOT the walk the C ABI takes: `expanse_map_for_each_range` reaches
// `trie32::map_for_each_range`, a separate recursive descent that shares this
// shape and none of its code. The comment here used to claim it served that
// entry point, and the claim held long enough for the cursor to lose its
// per-key popcount (#686) while the C ABI path kept one — a −15.29% host win
// next to 0.00% on device. `map32_for_each_range` below covers the other side.
#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = built_map32_dist)]
#[bench::clustered(args = ("clustered",), setup = built_map32_dist)]
#[bench::random(args = ("random",), setup = built_map32_dist)]
fn map32_range(map: ExpanseMap32) -> u64 {
    let mut sink = 0u64;
    for (k, v) in map.range(black_box(0)..=black_box(Key32::MAX / 2)) {
        sink = sink.wrapping_add(u64::from(k) ^ u64::from(v));
    }
    // Leaked — see `map_get`.
    core::mem::forget(map);
    black_box(sink)
}

// The same bounded range, walked the way the 32-bit C ABI walks it (#614).
//
// `expanse_map_for_each_range` -> `ExpanseMap32::try_for_each_range` ->
// `trie32::map_for_each_range`: a recursive descent that visits a bitmap
// leaf's digits directly, where the arm above streams a `LeafCur32` cursor.
// The embedded suite's range aggregation is this path, so an optimisation
// measured only on `map32_range` says nothing about what the device runs.
//
// Same map, same bounds, same sink as `map32_range` so the two are readable
// side by side — the difference between them is the walk, not the workload.
#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = built_map32_dist)]
#[bench::clustered(args = ("clustered",), setup = built_map32_dist)]
#[bench::random(args = ("random",), setup = built_map32_dist)]
fn map32_for_each_range(map: ExpanseMap32) -> u64 {
    let mut sink = 0u64;
    map.try_for_each_range(black_box(0), black_box(Key32::MAX / 2), |k, v| {
        sink = sink.wrapping_add(u64::from(k) ^ u64::from(v));
        true
    });
    // Leaked — see `map_get`.
    core::mem::forget(map);
    black_box(sink)
}

// Ordered iteration and a bounded range over a 32-bit SET.
//
// The set walk had no arm at all: the suite measured `set32_insert` and
// `set32_remove` and nothing that walked one in order. `LeafCur32`'s
// `Kind::SetImmed` branch is reachable only from here, so any change to it was
// unmeasurable — which is the same shape of gap that let the C ABI range walk
// keep a per-key popcount (#690).
#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = built_set32_dist)]
#[bench::clustered(args = ("clustered",), setup = built_set32_dist)]
#[bench::random(args = ("random",), setup = built_set32_dist)]
fn set32_iterate(set: ExpanseSet32) -> u64 {
    let mut sink = 0u64;
    for k in set.iter() {
        sink = sink.wrapping_add(u64::from(k));
    }
    // Leaked — see `map_get`.
    core::mem::forget(set);
    black_box(sink)
}

#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = built_set32_dist)]
#[bench::clustered(args = ("clustered",), setup = built_set32_dist)]
#[bench::random(args = ("random",), setup = built_set32_dist)]
fn set32_range(set: ExpanseSet32) -> u64 {
    let mut sink = 0u64;
    for k in set.range(black_box(0)..=black_box(Key32::MAX / 2)) {
        sink = sink.wrapping_add(u64::from(k));
    }
    // Leaked — see `map_get`.
    core::mem::forget(set);
    black_box(sink)
}

fn built_set32_skip(dist: &str) -> (ExpanseSet32, Vec<Key32>) {
    let mut ks = keys32(dist);
    let mut set = ExpanseSet32::new();
    for &k in &ks {
        set.insert(k);
    }
    ks.sort_unstable();
    ks.dedup();
    let targets: Vec<Key32> = ks.into_iter().step_by(4).take(500).collect();
    assert_eq!(targets.len(), 500);
    (set, targets)
}

fn built_map32_skip(dist: &str) -> (ExpanseMap32, Vec<Key32>) {
    let mut ks = keys32(dist);
    let mut map = ExpanseMap32::new();
    for (i, &k) in ks.iter().enumerate() {
        map.insert(k, (i * 3) as Value32);
    }
    ks.sort_unstable();
    ks.dedup();
    let targets: Vec<Key32> = ks.into_iter().step_by(4).take(500).collect();
    assert_eq!(targets.len(), 500);
    (map, targets)
}

// Paired 32-bit skip-scan arms (#1962): stateless root re-descent
// (`next_at_or_after`) vs stateful tightest-ancestor cursor (`advance_to`)
// over identical ascending stride-4 target streams.
#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = built_set32_skip)]
#[bench::clustered(args = ("clustered",), setup = built_set32_skip)]
#[bench::random(args = ("random",), setup = built_set32_skip)]
fn set32_cursor_advance_stateless(built: (ExpanseSet32, Vec<Key32>)) -> u64 {
    let (set, targets) = built;
    let mut sink = 0u64;
    for &t in &targets {
        if let Some(k) = set.next_at_or_after(black_box(t)) {
            sink = sink.wrapping_add(u64::from(k));
        }
    }
    core::mem::forget(set);
    black_box(sink)
}

#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = built_set32_skip)]
#[bench::clustered(args = ("clustered",), setup = built_set32_skip)]
#[bench::random(args = ("random",), setup = built_set32_skip)]
fn set32_cursor_advance(built: (ExpanseSet32, Vec<Key32>)) -> u64 {
    let (set, targets) = built;
    let mut sink = 0u64;
    let mut cur = set.cursor();
    for &t in &targets {
        if let Some(k) = cur.advance_to(black_box(t)) {
            sink = sink.wrapping_add(u64::from(k));
        }
    }
    core::mem::forget(set);
    black_box(sink)
}

#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = built_map32_skip)]
#[bench::clustered(args = ("clustered",), setup = built_map32_skip)]
#[bench::random(args = ("random",), setup = built_map32_skip)]
fn map32_cursor_advance_stateless(built: (ExpanseMap32, Vec<Key32>)) -> u64 {
    let (map, targets) = built;
    let mut sink = 0u64;
    for &t in &targets {
        if let Some((k, v)) = map.next_at_or_after(black_box(t)) {
            sink = sink.wrapping_add(u64::from(k) ^ u64::from(v));
        }
    }
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = built_map32_skip)]
#[bench::clustered(args = ("clustered",), setup = built_map32_skip)]
#[bench::random(args = ("random",), setup = built_map32_skip)]
fn map32_cursor_advance(built: (ExpanseMap32, Vec<Key32>)) -> u64 {
    let (map, targets) = built;
    let mut sink = 0u64;
    let mut cur = map.cursor();
    for &t in &targets {
        if let Some((k, v)) = cur.advance_to(black_box(t)) {
            sink = sink.wrapping_add(u64::from(k) ^ u64::from(v));
        }
    }
    core::mem::forget(map);
    black_box(sink)
}

// Scattered and sequential removals on ExpanseMap32 and ExpanseSet32:
// guards 32-bit removal descent and demotion unrolls (#617).
#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = built_map32_remove)]
#[bench::clustered(args = ("clustered",), setup = built_map32_remove)]
#[bench::random(args = ("random",), setup = built_map32_remove)]
fn map32_remove(built: (ExpanseMap32, Vec<Key32>)) -> u64 {
    let (mut map, probes) = built;
    let mut removed = 0u64;
    for &k in &probes {
        removed += u64::from(map.remove(black_box(k)).is_some());
    }
    black_box(removed)
}

#[library_benchmark]
#[bench::sequential(args = ("sequential",), setup = built_set32_remove)]
#[bench::clustered(args = ("clustered",), setup = built_set32_remove)]
#[bench::random(args = ("random",), setup = built_set32_remove)]
fn set32_remove(built: (ExpanseSet32, Vec<Key32>)) -> u64 {
    let (mut set, probes) = built;
    let mut removed = 0u64;
    for &k in &probes {
        removed += u64::from(set.remove(black_box(k)));
    }
    black_box(removed)
}

// The single writer of `SyncExpanseMap32` on one thread (#1187): the shared
// instantiation of the 32-bit walks, the per-write reclamation check and the
// seqlock bracket, which no plain `map32_*` arm reaches. The tree is the
// `concurrency` suite's `sync32` shape: `S32W_STABLE` draws over a keyspace
// of twice that, into a wrapper with that suite's arena and `S32W_READERS`
// reader slots, every slot idle (a registered reader outside a walk), so
// reclamation takes its all-readers-outside path.
//
// - `overwrite`: `S32W_OPS` present keys, each given a value it does not hold;
// - `overwrite_same`: the same keys, each given the value it already holds;
// - `churn`: the suite writer's own stream (`S32W_OPS` mutations over the
//   upper half of the keyspace: two inserts of `k -> k`, then a removal).

/// `concurrency.rs`'s `S32_STABLE`: prefill draws, and half the keyspace.
const S32W_STABLE: u32 = 4_096;
/// `concurrency.rs`'s `S32_NODE_CAP` and `S32_MAX_READERS`.
const S32W_NODE_CAP: usize = 16_384;
const S32W_READERS: usize = 16;
/// Mutations per arm.
const S32W_OPS: usize = 2_000;
/// Mutations of the `churn` stream applied in setup: well past the point
/// where every prefill value in the churn range has been overwritten or
/// removed once (the stream's steady mix, derived by replaying it: 44 %
/// overwrites with the value already held, 22 % new keys, 22 % removals of a
/// present key and 11 % of an absent one).
const S32W_WARM: usize = 30_000;

/// One writer operation: `(remove, key, value)`.
type S32Op = (bool, Key32, Value32);

/// The prefilled wrapper and the arm's operation stream.
fn built_sync32_write(arm: &str) -> (expanse_trie::sync32::SyncExpanseMap32, Vec<S32Op>) {
    let mut m = expanse_trie::sync32::SyncExpanseMap32::with_capacity(S32W_NODE_CAP, S32W_READERS);
    let mut present = Vec::new();
    {
        let (mut w, mut pool) = m.split();
        let mut rng = XorShift(0x5CA1_AB1E);
        for _ in 0..S32W_STABLE {
            let k = (rng.next() % (2 * u64::from(S32W_STABLE))) as Key32;
            if w.try_insert(k, !k).expect("prefill").is_none() {
                present.push(k);
            }
        }
        assert!(pool.take().is_some(), "a registered reader");
    }
    let ops: Vec<S32Op> = match arm {
        "overwrite" | "overwrite_same" => {
            assert!(present.len() >= S32W_OPS, "{} present keys", present.len());
            let mut rng = XorShift(0x9E37_79B9);
            for i in (1..present.len()).rev() {
                present.swap(i, (rng.next() % (i as u64 + 1)) as usize);
            }
            let same = arm == "overwrite_same";
            present[..S32W_OPS]
                .iter()
                .map(|&k| (false, k, if same { !k } else { !k ^ 1 }))
                .collect()
        }
        "churn" => {
            let mut rng = XorShift(0x5EED_5EED);
            let mut stream = (0..S32W_WARM + S32W_OPS).map(|n| {
                let k = S32W_STABLE + (rng.next() % u64::from(S32W_STABLE)) as Key32;
                (n % 3 == 2, k, k)
            });
            // The first `S32W_WARM` mutations run here, outside the measured
            // region, so the arm measures the stream's steady mix rather than
            // its first overwrites of prefill values.
            let (mut w, _) = m.split();
            for (remove, k, v) in stream.by_ref().take(S32W_WARM) {
                let r = if remove {
                    w.try_remove(k)
                } else {
                    w.try_insert(k, v)
                };
                r.expect("no refusal with idle readers");
            }
            stream.collect()
        }
        _ => unreachable!("unknown sync32 writer arm {arm}"),
    };
    (m, ops)
}

#[library_benchmark]
#[bench::overwrite(args = ("overwrite",), setup = built_sync32_write)]
#[bench::overwrite_same(args = ("overwrite_same",), setup = built_sync32_write)]
#[bench::churn(args = ("churn",), setup = built_sync32_write)]
fn sync32_map_write(built: (expanse_trie::sync32::SyncExpanseMap32, Vec<S32Op>)) -> u64 {
    let (mut m, ops) = built;
    let mut sink = 0u64;
    {
        let (mut w, _pool) = m.split();
        for &(remove, k, v) in &ops {
            let r = if remove {
                w.try_remove(black_box(k))
            } else {
                w.try_insert(black_box(k), black_box(v))
            };
            sink ^= u64::from(r.expect("no refusal with idle readers").unwrap_or(0));
        }
    }
    // Leaked — see `map_get`.
    core::mem::forget(m);
    black_box(sink)
}

// One `SyncExpanseMap32` reader on one thread (#1274): `try_get`'s pin,
// version sample and validated descent, which no plain `map32_*` arm reaches.
// No writer runs, so every attempt validates; the arm counts the reader path
// a concurrent attempt takes when its seal holds. Each variant fixes which
// leaf kind every probe ends at:
//
// - `bitmap`: the `concurrency` suite's `sync32` shape (`S32W_STABLE` draws
//   over twice that many keys), whose probes all end at map bitmap leaves;
// - `linear`: `S32W_STABLE` draws over `1 << 16` keys, 256 bottom expanses
//   of about 16 keys each, so every probe ends at a linear map leaf holding
//   1-byte keys;
// - `linear_wide`: the same draws over `1 << 24` keys, so most probes end
//   at a linear map leaf holding 2-byte keys, which span word boundaries
//   (the rest end at immediates, or miss in a branch).
//
// Half the probes are present keys in a shuffled order; the other half are
// draws from the same generator rejected on membership (AGENTS.md §8.6),
// interleaved with them.

/// Probes per `sync32_map_get` arm: half hits, half misses.
const S32R_OPS: usize = 4_000;

/// The prefilled wrapper, one reader slot, and the arm's probe stream.
fn built_sync32_read(arm: &str) -> (expanse_trie::sync32::SyncExpanseMap32, Vec<Key32>) {
    let space: u64 = match arm {
        "bitmap" => 2 * u64::from(S32W_STABLE),
        "linear" => 1 << 16,
        "linear_wide" => 1 << 24,
        _ => unreachable!("unknown sync32 reader arm {arm}"),
    };
    let mut m = expanse_trie::sync32::SyncExpanseMap32::with_capacity(S32W_NODE_CAP, 1);
    let mut present = Vec::new();
    {
        let (mut w, _) = m.split();
        let mut rng = XorShift(0x5CA1_AB1E);
        for _ in 0..S32W_STABLE {
            let k = (rng.next() % space) as Key32;
            if w.try_insert(k, !k).expect("prefill").is_none() {
                present.push(k);
            }
        }
    }
    assert!(
        present.len() >= S32R_OPS / 2,
        "{} present keys",
        present.len()
    );
    let mut rng = XorShift(0x1000);
    for i in (1..present.len()).rev() {
        present.swap(i, (rng.next() % (i as u64 + 1)) as usize);
    }
    let member: std::collections::HashSet<Key32> = present.iter().copied().collect();
    let mut probes = Vec::with_capacity(S32R_OPS);
    for &hit in &present[..S32R_OPS / 2] {
        probes.push(hit);
        let miss = loop {
            let k = (rng.next() % space) as Key32;
            if !member.contains(&k) {
                break k;
            }
        };
        probes.push(miss);
    }
    (m, probes)
}

#[library_benchmark]
#[bench::bitmap(args = ("bitmap",), setup = built_sync32_read)]
#[bench::linear(args = ("linear",), setup = built_sync32_read)]
#[bench::linear_wide(args = ("linear_wide",), setup = built_sync32_read)]
fn sync32_map_get(built: (expanse_trie::sync32::SyncExpanseMap32, Vec<Key32>)) -> u64 {
    let (mut m, probes) = built;
    let mut sink = 0u64;
    {
        let (_w, mut pool) = m.split();
        let mut r = pool.take().expect("a reader slot");
        for &k in &probes {
            let v = r.try_get(black_box(k)).expect("no writer, so no busy");
            sink = sink.wrapping_add(u64::from(v.unwrap_or(0)));
        }
    }
    // Leaked — see `map_get`.
    core::mem::forget(m);
    black_box(sink)
}

#[library_benchmark]
#[bench::ipv4_routes(args = ("ipv4_routes",), setup = built_blobmap32)]
fn blobmap32_scan(blobmap: ExpanseBlobMap32) -> usize {
    let mut count = 0;
    blobmap.scan_filtered(
        black_box(10 << 24),
        black_box((10 << 24) | 0x00FF_FFFF),
        |_k, meta| meta < 8,
        |_k, _view, _meta| count += 1,
    );
    // Leaked — see `map_get`.
    core::mem::forget(blobmap);
    black_box(count)
}

/// Deterministic hasher for the JudyHS cells — `RandomState`'s per-process
/// seed would make bucket placement (and instruction counts) depend on the
/// run, defeating callgrind's exact-reproducibility contract.
type DetHasher = std::hash::BuildHasherDefault<std::collections::hash_map::DefaultHasher>;

/// Distinct deterministic hasher for the concurrent bytes map RMW arms (#1194).
///
/// Using a distinct hasher type isolates generic monomorphizations of
/// `SyncExpanseBytesMap` and `BytesReader` in `sync_bytesmap_update` and
/// `sync_bytesmap_compare_exchange` so they do not share generic call sites
/// with `sync_bytesmap_get` or alter LLVM's inlining decisions.
#[derive(Clone, Default)]
struct RmwDefaultHasher(std::collections::hash_map::DefaultHasher);

impl std::hash::Hasher for RmwDefaultHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0.finish()
    }
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        self.0.write(bytes);
    }
}

type RmwDetHasher = std::hash::BuildHasherDefault<RmwDefaultHasher>;

/// Route-shaped string keys (~40 bytes, long shared prefixes): the
/// JudySL working shape — prefix chains, suffix leaves, splits — and a
/// realistic JudyHS byte-key distribution.
fn str_keys(_dist: &str) -> Vec<Vec<u8>> {
    (0..POP)
        .map(|i| format!("/api/v2/tenants/{:06}/resources/{:04}", i / 16, i % 16).into_bytes())
        .collect()
}

/// Prebuilt string map plus shuffled probe order so only lookup is measured.
fn built_strmap(dist: &str) -> (ExpanseStrMap, Vec<Vec<u8>>) {
    let ks = str_keys(dist);
    let mut map = ExpanseStrMap::new();
    for (i, k) in ks.iter().enumerate() {
        map.insert(tk(k), i as u64);
    }
    let mut probes = ks;
    let mut rng = XorShift(0x9E37_79B9);
    for i in (1..probes.len()).rev() {
        probes.swap(i, (rng.next() % (i as u64 + 1)) as usize);
    }
    (map, probes)
}

/// Ports a zmap scan of the `fixed8` shape probes, in its key's port field.
const FIXED8_PORTS: [u16; 4] = [80, 443, 8080, 8443];

/// Draws distinct zmap-shaped 8-byte keys (#1671): zmap's response-dedup
/// key, `target_t { ip, port, status }` with its padding byte, over the
/// 198.18.0.0/15 benchmarking range and four ports, in the pseudo-random
/// order a scan visits them. The address and port are big-endian, status and
/// padding are zero, so 524,288 distinct keys exist. Draws in `reject` are
/// passed over, which is how the misses of the mixed arm come from the same
/// generator as the population and are rejected on membership.
fn fixed8_stream(n: usize, reject: &std::collections::HashSet<[u8; 8]>) -> Vec<[u8; 8]> {
    let mut rng = XorShift(0x2E9A_7C01_D3D0_5EED);
    let mut seen = std::collections::HashSet::with_capacity(n);
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        let r = rng.next();
        let off = (r >> 2) as u32 & 0x1_FFFF;
        let ip = 0xC612_0000u32 | off;
        let port = FIXED8_PORTS[(r & 3) as usize];
        let mut k = [0u8; 8];
        k[..4].copy_from_slice(&ip.to_be_bytes());
        k[4..6].copy_from_slice(&port.to_be_bytes());
        if !reject.contains(&k) && seen.insert(k) {
            out.push(k);
        }
    }
    out
}

/// The `fixed8` population: `POP` keys from [`fixed8_stream`], in draw order.
fn fixed8_keys(_dist: &str) -> Vec<Vec<u8>> {
    fixed8_stream(POP, &Default::default())
        .into_iter()
        .map(|k| k.to_vec())
        .collect()
}

/// The `fixed8` map with its present keys shuffled as probes.
fn built_bytesmap_fixed8(_dist: &str) -> (ExpanseBytesMap<DetHasher>, Vec<Vec<u8>>) {
    let ks = fixed8_keys("fixed8");
    let mut map = ExpanseBytesMap::with_hasher(DetHasher::default());
    for (i, k) in ks.iter().enumerate() {
        map.insert(k, i as u64);
    }
    let mut probes = ks;
    let mut rng = XorShift(0x9E37_79B9);
    for i in (1..probes.len()).rev() {
        probes.swap(i, (rng.next() % (i as u64 + 1)) as usize);
    }
    (map, probes)
}

/// The `fixed8` map probed at a 50% hit rate: every present key and `POP`
/// absent ones, drawn from the same generator and rejected on membership
/// (§8.6), shuffled together.
fn built_bytesmap_fixed8_mixed(_dist: &str) -> (ExpanseBytesMap<DetHasher>, Vec<Vec<u8>>) {
    let (map, mut probes) = built_bytesmap_fixed8("fixed8");
    let present: std::collections::HashSet<[u8; 8]> = probes
        .iter()
        .map(|k| k.as_slice().try_into().expect("8-byte key"))
        .collect();
    probes.extend(fixed8_stream(POP, &present).into_iter().map(|k| k.to_vec()));
    let mut rng = XorShift(0x5851_F42D);
    for i in (1..probes.len()).rev() {
        probes.swap(i, (rng.next() % (i as u64 + 1)) as usize);
    }
    (map, probes)
}

/// Prebuilt byte-string map plus shuffled probe order.
fn built_bytesmap(dist: &str) -> (ExpanseBytesMap<DetHasher>, Vec<Vec<u8>>) {
    let ks = str_keys(dist);
    let mut map = ExpanseBytesMap::with_hasher(DetHasher::default());
    for (i, k) in ks.iter().enumerate() {
        map.insert(k, i as u64);
    }
    let mut probes = ks;
    let mut rng = XorShift(0x9E37_79B9);
    for i in (1..probes.len()).rev() {
        probes.swap(i, (rng.next() % (i as u64 + 1)) as usize);
    }
    (map, probes)
}

#[library_benchmark]
#[bench::routes(args = ("routes",), setup = str_keys)]
fn strmap_insert(ks: Vec<Vec<u8>>) -> u64 {
    let mut map = ExpanseStrMap::new();
    for (i, k) in ks.iter().enumerate() {
        map.insert(black_box(tk(k)), black_box(i as u64));
    }
    let n = map.len();
    core::mem::forget(map);
    black_box(n)
}

// `strmap_insert`'s workload through the plain body alone. `insert` tests
// for a deferred map and otherwise runs the plain body, which is inlined into
// it beside the shared twin; `insert_plain` calls the plain body directly, so
// the difference between the two arms prices that test and whatever the
// shared twin does to `insert`'s codegen (Refs #1586).
#[library_benchmark]
#[bench::routes(args = ("routes",), setup = str_keys)]
fn strmap_insert_plain(ks: Vec<Vec<u8>>) -> u64 {
    let mut map = ExpanseStrMap::new();
    for (i, k) in ks.iter().enumerate() {
        map.insert_plain(black_box(tk(k)), black_box(i as u64));
    }
    let n = map.len();
    core::mem::forget(map);
    black_box(n)
}

#[library_benchmark]
#[bench::routes(args = ("routes",), setup = built_strmap)]
fn strmap_get(built: (ExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for k in &probes {
        sink ^= map.get(black_box(tk(k))).unwrap_or(0);
    }
    core::mem::forget(map);
    black_box(sink)
}

/// Shared-prefix path keys for the prefix-scan arms:
/// `https://example.com/api/v2/objects/` plus 12 hex digits of a 48-bit id,
/// first-seen order, drawn from the `docs/benchmarks/patricia_comparison/`
/// suite's `STRING_SEED`.
///
/// - `paths`: uniform ids — that suite's string workload at this file's
///   population. Bytes 32..40 of a key hold the id's top 20 bits, so at
///   `POP = 50_000` the expected keys per 20-bit bucket is λ = 0.048, and 4.7%
///   of keys share a bucket and sit under a child node.
/// - `paths_dense`: the top 20 bits are restricted to every 20th bucket, which
///   puts λ at 0.954 — the suite's 1M cell, where 61.5% of keys sit under a
///   child node. The terminal-chunk path that dominates the 1M cells is nearly
///   absent from `paths`; this arm exercises it at the same population.
fn path_keys(dist: &str) -> Vec<Vec<u8>> {
    let dense = match dist {
        "paths" => false,
        "paths_dense" => true,
        other => panic!("unknown path-key distribution {other}"),
    };
    let mut rng = XorShift(0x5A71_C1A0_0000_0001);
    let mut seen = std::collections::HashSet::with_capacity(POP);
    let mut out = Vec::with_capacity(POP);
    while out.len() < POP {
        let r = rng.next();
        let id = if dense {
            // 52,428 buckets × stride 20 stays below 2^20 and spans every
            // leading hex digit, so all 64 scan prefixes stay populated.
            let bucket = (r >> 28) % 52_428 * 20;
            (bucket << 28) | (r & 0xFFF_FFFF)
        } else {
            r & 0xFFFF_FFFF_FFFF
        };
        if seen.insert(id) {
            out.push(format!("https://example.com/api/v2/objects/{id:012x}").into_bytes());
        }
    }
    out
}

/// The 64 prefixes the suite's prefix-scan cell walks: the shared prefix plus
/// two hex digits `{:02x}` of `4 * i`, each covering about 1/256 of the keys.
fn scan_prefixes() -> Vec<Vec<u8>> {
    (0..64u32)
        .map(|i| format!("https://example.com/api/v2/objects/{:02x}", (i * 4) as u8).into_bytes())
        .collect()
}

/// Entries the 64 prefixes yield over `path_keys` — the ops counts
/// `scripts/perf_report.py` divides by. `built_path_strmap` asserts them, so a
/// registered count cannot drift from its generator.
fn prefix_scan_entries(dist: &str) -> u64 {
    match dist {
        "paths" => 12_547,
        "paths_dense" => 12_544,
        other => panic!("unknown path-key distribution {other}"),
    }
}

/// Sums the values of every key under `prefix`: one seek, then cursor steps
/// until the first key outside the prefix. Returns (entries, value sum).
#[inline(always)]
fn strmap_prefix_sum(map: &mut ExpanseStrMap, prefix: &[u8]) -> (u64, u64) {
    let mut cur = map.cursor_at_or_after(tk(prefix));
    let (mut n, mut sum) = (0u64, 0u64);
    while let Some((k, slot)) = cur.next() {
        if !k.starts_with(prefix) {
            break;
        }
        // SAFETY: `slot` is the map's live value word, valid until the next
        // structural mutation; the cursor's shared borrow of `map` rules that
        // out for as long as the slot is read.
        sum ^= unsafe { slot.as_ptr().read() };
        n += 1;
    }
    (n, sum)
}

/// Prebuilt shared-prefix map and the scan prefixes; setup also walks every
/// prefix once and checks the entry count, outside the measured region.
fn built_path_strmap(dist: &str) -> (ExpanseStrMap, Vec<Vec<u8>>) {
    let mut map = ExpanseStrMap::new();
    for (i, k) in path_keys(dist).iter().enumerate() {
        map.insert(tk(k), i as u64);
    }
    let prefixes = scan_prefixes();
    let entries: u64 = prefixes
        .iter()
        .map(|p| strmap_prefix_sum(&mut map, p).0)
        .sum();
    assert_eq!(
        entries,
        prefix_scan_entries(dist),
        "prefix-scan population drifted from its registered ops count"
    );
    for p in &prefixes {
        let want = strmap_prefix_sum(&mut map, p);
        let mut cur = map.cursor_prefix(tk(p));
        let (mut n, mut sum) = (0u64, 0u64);
        while let Some((_, slot)) = cur.next() {
            // SAFETY: as in `strmap_prefix_sum`.
            sum ^= unsafe { slot.as_ptr().read() };
            n += 1;
        }
        assert_eq!(
            (n, sum),
            want,
            "cursor_prefix disagrees with the bounded walk"
        );
    }
    (map, prefixes)
}

// The `patricia_comparison` prefix-scan cell (#1096) as a deterministic arm:
// 64 seeks with `cursor_at_or_after` and a bounded cursor walk each, over the
// suite's shared-prefix path keys. Ops = entries yielded, so the report reads
// instructions per scanned entry; the 64 seeks are part of that figure.
// `paths_dense` is the same walk in the 1M cell's key-sharing regime.
#[library_benchmark]
#[bench::paths(args = ("paths",), setup = built_path_strmap)]
#[bench::paths_dense(args = ("paths_dense",), setup = built_path_strmap)]
fn strmap_prefix_scan(built: (ExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (mut map, prefixes) = built;
    let mut sink = 0u64;
    for p in &prefixes {
        let (n, sum) = strmap_prefix_sum(&mut map, black_box(p));
        sink ^= n ^ sum;
    }
    core::mem::forget(map);
    black_box(sink)
}

// The same 64 prefix scans through `cursor_prefix`, which ends each walk at
// the prefix boundary itself: no per-entry `starts_with` in the caller and no
// key built past the prefix. Ops = entries yielded, as for
// `strmap_prefix_scan`, so the two arms read on one scale.
#[library_benchmark]
#[bench::paths(args = ("paths",), setup = built_path_strmap)]
#[bench::paths_dense(args = ("paths_dense",), setup = built_path_strmap)]
fn strmap_prefix_bounded(built: (ExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (map, prefixes) = built;
    let mut sink = 0u64;
    for p in &prefixes {
        let mut cur = map.cursor_prefix(tk(black_box(p)));
        let (mut n, mut sum) = (0u64, 0u64);
        while let Some((_, slot)) = cur.next() {
            // SAFETY: as in `strmap_prefix_sum`.
            sum ^= unsafe { slot.as_ptr().read() };
            n += 1;
        }
        sink ^= n ^ sum;
    }
    core::mem::forget(map);
    black_box(sink)
}

// The fixed per-prefix cost of `strmap_prefix_scan` on its own: 64 seeks,
// each followed by the one step that yields the first entry. Ops = seeks, so
// the report reads instructions per prefix — the intercept of the prefix-scan
// cells, which the per-entry figure of `strmap_prefix_scan` folds in.
#[library_benchmark]
#[bench::paths(args = ("paths",), setup = built_path_strmap)]
#[bench::paths_dense(args = ("paths_dense",), setup = built_path_strmap)]
fn strmap_prefix_seek(built: (ExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (map, prefixes) = built;
    let mut sink = 0u64;
    for p in &prefixes {
        let mut cur = map.cursor_at_or_after(tk(black_box(p)));
        if let Some((k, slot)) = cur.next() {
            // SAFETY: `slot` is the map's live value word, valid until the
            // next structural mutation, which the cursor's borrow rules out.
            sink ^= k.len() as u64 ^ unsafe { slot.as_ptr().read() };
        }
    }
    core::mem::forget(map);
    black_box(sink)
}

// An unbounded cursor walk over every key of the path-key maps: the per-entry
// cost of `StrCursor::next` with no seek and no prefix compare. Ops = POP.
#[library_benchmark]
#[bench::paths(args = ("paths",), setup = built_path_strmap)]
#[bench::paths_dense(args = ("paths_dense",), setup = built_path_strmap)]
fn strmap_cursor_scan(built: (ExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (map, _) = built;
    let (mut n, mut sink) = (0u64, 0u64);
    let mut cur = map.cursor();
    while let Some((k, slot)) = cur.next() {
        // SAFETY: as in `strmap_prefix_seek`.
        sink ^= k.len() as u64 ^ unsafe { slot.as_ptr().read() };
        n += 1;
    }
    drop(cur);
    assert_eq!(n, POP as u64, "cursor walk lost keys");
    core::mem::forget(map);
    black_box(sink)
}

// Same-key reinsert (in-place suffix value update), remove (suffix
// disposal + emptied-node pruning), reinsert — the mutation ladder the
// concurrency work routes through disposal helpers.
#[library_benchmark]
#[bench::routes(args = ("routes",), setup = built_strmap)]
fn strmap_churn(built: (ExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (mut map, probes) = built;
    let mut sink = 0u64;
    for k in &probes {
        sink ^= map.insert(black_box(tk(k)), black_box(7)).unwrap_or(0);
        sink ^= map.remove(black_box(tk(k))).unwrap_or(0);
        map.insert(black_box(tk(k)), black_box(9));
    }
    core::mem::forget(map);
    black_box(sink)
}

// The string-map twins of `map_oscillate`, `map_refill` and
// `map_clear_refill` (#1119).
#[library_benchmark]
#[bench::routes(args = ("routes",), setup = str_keys)]
fn strmap_oscillate(ks: Vec<Vec<u8>>) -> u64 {
    let mut map = ExpanseStrMap::new();
    let mut sink = 0u64;
    for (i, k) in ks.iter().enumerate() {
        map.insert(black_box(tk(k)), black_box(i as u64));
        sink ^= map.remove(black_box(tk(k))).unwrap_or(0);
    }
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::routes(args = ("routes",), setup = built_strmap)]
fn strmap_refill(built: (ExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (mut map, probes) = built;
    let mut sink = 0u64;
    for k in &probes {
        sink ^= map.remove(black_box(tk(k))).unwrap_or(0);
    }
    for (i, k) in probes.iter().enumerate() {
        map.insert(black_box(tk(k)), black_box(i as u64));
    }
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::routes(args = ("routes",), setup = built_strmap)]
fn strmap_clear_refill(built: (ExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (mut map, probes) = built;
    map.clear();
    for (i, k) in probes.iter().enumerate() {
        map.insert(black_box(tk(k)), black_box(i as u64));
    }
    let n = map.len();
    core::mem::forget(map);
    black_box(n)
}

/// The first 1,000 keys of `str_keys` (18 slab pages), drained and refilled
/// 50 times: a tree of a few pages that empties repeatedly, where returning
/// its blocks on every empty and carving them again would show (#1119).
fn small_strmap(_dist: &str) -> (ExpanseStrMap, Vec<Vec<u8>>) {
    let mut ks = str_keys("routes");
    ks.truncate(1_000);
    let mut map = ExpanseStrMap::new();
    for (i, k) in ks.iter().enumerate() {
        map.insert(tk(k), i as u64);
    }
    (map, shuffled_bytes(ks))
}

#[library_benchmark]
#[bench::routes(args = ("routes",), setup = small_strmap)]
fn strmap_refill_small(built: (ExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (mut map, probes) = built;
    let mut sink = 0u64;
    for _ in 0..50 {
        for k in &probes {
            sink ^= map.remove(black_box(tk(k))).unwrap_or(0);
        }
        for (i, k) in probes.iter().enumerate() {
            map.insert(black_box(tk(k)), black_box(i as u64));
        }
    }
    core::mem::forget(map);
    black_box(sink)
}

/// Keys for the order-preserving escape transcoding benchmark arms (#808,
/// `docs/ARCHITECTURE.md` §3.7.6).
///
/// - `clean`: 16-byte keys where every byte is >= 2, measuring the zero-allocation
///   fast path `!k.iter().any(|&b| b <= 1)`.
/// - `escaped`: 16-byte keys containing embedded 0x00 and 0x01 bytes, measuring
///   the slow transcoding path that byte-stuffs `0x00 -> [0x01, 0x01]` and
///   `0x01 -> [0x01, 0x02]`.
fn transcode_keys(dist: &str) -> Vec<Vec<u8>> {
    let escaped = match dist {
        "clean" => false,
        "escaped" => true,
        other => panic!("unknown transcode-key distribution {other}"),
    };
    let mut rng = XorShift(0x5A71_C1A0_0000_0001);
    let mut out = Vec::with_capacity(POP);
    for i in 0..POP as u64 {
        let mut k = Vec::with_capacity(16);
        let idx_bytes = i.to_be_bytes();
        for &b in &idx_bytes {
            if !escaped && b <= 1 {
                k.push(b + 2);
            } else {
                k.push(b);
            }
        }
        let r = rng.next();
        let rand_bytes = r.to_le_bytes();
        for (pos, &b) in rand_bytes.iter().enumerate() {
            if escaped {
                if pos == 0 {
                    k.push(0);
                } else if pos == 1 {
                    k.push(1);
                } else {
                    k.push(b);
                }
            } else if b <= 1 {
                k.push(b + 2);
            } else {
                k.push(b);
            }
        }
        out.push(k);
    }
    out
}

/// Prebuilt string map for transcoding lookups and cursor walks.
fn built_transcode_strmap(dist: &str) -> (ExpanseStrMap, Vec<Vec<u8>>) {
    let ks = transcode_keys(dist);
    let mut map = ExpanseStrMap::new();
    for (i, k) in ks.iter().enumerate() {
        if !k.iter().any(|&b| b <= 1) {
            // SAFETY: `clean` keys contain no byte <= 1, so in particular no NUL.
            let nul_free = unsafe { expanse_trie::strmap::NulFreeStr::new_unchecked(k) };
            map.insert(nul_free, i as u64);
        } else {
            let enc = escape_encode(k);
            // SAFETY: `escape_encode` emits no NUL bytes.
            let nul_free = unsafe { expanse_trie::strmap::NulFreeStr::new_unchecked(&enc) };
            map.insert(nul_free, i as u64);
        }
    }
    (map, shuffled_bytes(ks))
}

// Transcoding insert arm on clean and escaped keys (#808, §3.7.6).
#[library_benchmark]
#[bench::clean(args = ("clean",), setup = transcode_keys)]
#[bench::escaped(args = ("escaped",), setup = transcode_keys)]
fn strmap_transcode_insert(ks: Vec<Vec<u8>>) -> u64 {
    let mut map = ExpanseStrMap::new();
    for (i, k) in ks.iter().enumerate() {
        let val = black_box(i as u64);
        if !k.iter().any(|&b| b <= 1) {
            // SAFETY: `clean` keys contain no byte <= 1.
            let nul_free = unsafe { expanse_trie::strmap::NulFreeStr::new_unchecked(black_box(k)) };
            map.insert(nul_free, val);
        } else {
            let enc = escape_encode(black_box(k));
            // SAFETY: `escape_encode` emits no NUL bytes.
            let nul_free = unsafe { expanse_trie::strmap::NulFreeStr::new_unchecked(&enc) };
            map.insert(nul_free, val);
        }
    }
    let n = map.len();
    core::mem::forget(map);
    black_box(n)
}

// Transcoding point-lookup arm on clean and escaped keys (#808, §3.7.6).
#[library_benchmark]
#[bench::clean(args = ("clean",), setup = built_transcode_strmap)]
#[bench::escaped(args = ("escaped",), setup = built_transcode_strmap)]
fn strmap_transcode_get(built: (ExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for k in &probes {
        let probe = black_box(k);
        let val = if !probe.iter().any(|&b| b <= 1) {
            // SAFETY: `clean` keys contain no byte <= 1.
            let nul_free = unsafe { expanse_trie::strmap::NulFreeStr::new_unchecked(probe) };
            map.get(nul_free).unwrap_or(0)
        } else {
            let enc = escape_encode(probe);
            // SAFETY: `escape_encode` emits no NUL bytes.
            let nul_free = unsafe { expanse_trie::strmap::NulFreeStr::new_unchecked(&enc) };
            map.get(nul_free).unwrap_or(0)
        };
        sink ^= val;
    }
    core::mem::forget(map);
    black_box(sink)
}

// Transcoding cursor-walk arm on clean and escaped keys (#808, §3.7.6).
#[library_benchmark]
#[bench::clean(args = ("clean",), setup = built_transcode_strmap)]
#[bench::escaped(args = ("escaped",), setup = built_transcode_strmap)]
fn strmap_transcode_cursor(built: (ExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (map, _) = built;
    let (mut n, mut sink) = (0u64, 0u64);
    let mut cur = map.cursor();
    while let Some((k, slot)) = cur.next() {
        let decoded = escape_decode(k).expect("valid escaped key");
        // SAFETY: slot pointer is valid while cursor is alive.
        sink ^= decoded.len() as u64 ^ unsafe { slot.as_ptr().read() };
        n += 1;
    }
    drop(cur);
    assert_eq!(n, POP as u64, "cursor walk lost keys");
    core::mem::forget(map);
    black_box(sink)
}

/// Prebuilt ordered bytes map for wrapper lookups and cursor walks (#808).
fn built_ordered_bytesmap(dist: &str) -> (ExpanseOrderedBytesMap, Vec<Vec<u8>>) {
    let ks = transcode_keys(dist);
    let mut map = ExpanseOrderedBytesMap::new();
    for (i, k) in ks.iter().enumerate() {
        map.insert(k, i as u64);
    }
    (map, shuffled_bytes(ks))
}

// Ordered bytes map wrapper insert arm on clean and escaped keys (#808, §3.7.6).
#[library_benchmark]
#[bench::clean(args = ("clean",), setup = transcode_keys)]
#[bench::escaped(args = ("escaped",), setup = transcode_keys)]
fn ordered_bytesmap_insert(ks: Vec<Vec<u8>>) -> u64 {
    let mut map = ExpanseOrderedBytesMap::new();
    for (i, k) in ks.iter().enumerate() {
        let val = black_box(i as u64);
        map.insert(black_box(k), val);
    }
    let n = map.len();
    core::mem::forget(map);
    black_box(n)
}

// Ordered bytes map wrapper point-lookup arm on clean and escaped keys (#808, §3.7.6).
#[library_benchmark]
#[bench::clean(args = ("clean",), setup = built_ordered_bytesmap)]
#[bench::escaped(args = ("escaped",), setup = built_ordered_bytesmap)]
fn ordered_bytesmap_get(built: (ExpanseOrderedBytesMap, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for k in &probes {
        let val = map.get(black_box(k)).unwrap_or(0);
        sink ^= val;
    }
    core::mem::forget(map);
    black_box(sink)
}

// Ordered bytes map wrapper cursor-walk arm on clean and escaped keys (#808, §3.7.6).
#[library_benchmark]
#[bench::clean(args = ("clean",), setup = built_ordered_bytesmap)]
#[bench::escaped(args = ("escaped",), setup = built_ordered_bytesmap)]
fn ordered_bytesmap_cursor(built: (ExpanseOrderedBytesMap, Vec<Vec<u8>>)) -> u64 {
    let (map, _) = built;
    let (mut n, mut sink) = (0u64, 0u64);
    let mut cur = map.cursor();
    while let Some((decoded, val)) = cur.next_owned() {
        sink ^= decoded.len() as u64 ^ val;
        n += 1;
    }
    drop(cur);
    assert_eq!(n, POP as u64, "cursor walk lost keys");
    core::mem::forget(map);
    black_box(sink)
}

// Ordered bytes map wrapper cursor-walk arm decoding into a reusable caller buffer (#808, §3.7.6).
#[library_benchmark]
#[bench::clean(args = ("clean",), setup = built_ordered_bytesmap)]
#[bench::escaped(args = ("escaped",), setup = built_ordered_bytesmap)]
fn ordered_bytesmap_cursor_into(built: (ExpanseOrderedBytesMap, Vec<Vec<u8>>)) -> u64 {
    let (map, _) = built;
    let (mut n, mut sink) = (0u64, 0u64);
    let mut cur = map.cursor();
    let mut buf = [0u8; 64];
    while let Ok(Some((len, val))) = cur.next_entry_decode_into(&mut buf) {
        sink ^= len as u64 ^ val;
        n += 1;
    }
    drop(cur);
    assert_eq!(n, POP as u64, "cursor walk lost keys");
    core::mem::forget(map);
    black_box(sink)
}

/// Prebuilt raw string map for twin baseline lookups and cursor walks (#808).
fn built_raw_strmap(dist: &str) -> (ExpanseStrMap, Vec<Vec<u8>>) {
    let ks = transcode_keys(dist);
    let mut map = ExpanseStrMap::new();
    for (i, k) in ks.iter().enumerate() {
        map.insert(tk(k), i as u64);
    }
    (map, shuffled_bytes(ks))
}

// Raw string map insert twin on clean keys (#808).
#[library_benchmark]
#[bench::clean(args = ("clean",), setup = transcode_keys)]
fn strmap_raw_insert(ks: Vec<Vec<u8>>) -> u64 {
    let mut map = ExpanseStrMap::new();
    for (i, k) in ks.iter().enumerate() {
        let val = black_box(i as u64);
        map.insert(black_box(tk(k)), val);
    }
    let n = map.len();
    core::mem::forget(map);
    black_box(n)
}

// Raw string map point-lookup twin on clean keys (#808).
#[library_benchmark]
#[bench::clean(args = ("clean",), setup = built_raw_strmap)]
fn strmap_raw_get(built: (ExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for k in &probes {
        let val = map.get(black_box(tk(k))).unwrap_or(0);
        sink ^= val;
    }
    core::mem::forget(map);
    black_box(sink)
}

// Raw string map cursor-walk twin on clean keys (#808).
#[library_benchmark]
#[bench::clean(args = ("clean",), setup = built_raw_strmap)]
fn strmap_raw_cursor(built: (ExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (map, _) = built;
    let (mut n, mut sink) = (0u64, 0u64);
    let mut cur = map.cursor();
    while let Some((k, slot)) = cur.next() {
        // SAFETY: as in `strmap_cursor_scan`.
        sink ^= k.len() as u64 ^ unsafe { slot.as_ptr().read() };
        n += 1;
    }
    drop(cur);
    assert_eq!(n, POP as u64, "cursor walk lost keys");
    core::mem::forget(map);
    black_box(sink)
}

/// Prebuilt domain dictionary for lookup benchmarks.
fn built_domain_dict(dist: &str) -> (ExpanseDomainDict, DomainSet, Vec<Vec<u8>>) {
    let ks = str_keys(dist);
    let mut dict = ExpanseDomainDict::new();
    let mut set = dict.new_set();
    for k in &ks {
        dict.insert(&mut set, k).expect("insert failed");
    }
    let probes = shuffled_bytes(ks);
    (dict, set, probes)
}

// Domain dictionary insert arm (#808, `docs/ARCHITECTURE.md` §3.7.6).
#[library_benchmark]
#[bench::routes(args = ("routes",), setup = str_keys)]
fn domain_dict_insert(ks: Vec<Vec<u8>>) -> u64 {
    let mut dict = ExpanseDomainDict::new();
    let mut set = dict.new_set();
    for k in &ks {
        dict.insert(&mut set, black_box(k)).expect("insert failed");
    }
    let n = set.len();
    core::mem::forget(dict);
    core::mem::forget(set);
    black_box(n)
}

// Domain dictionary lookup arm (#808, `docs/ARCHITECTURE.md` §3.7.6).
#[library_benchmark]
#[bench::routes(args = ("routes",), setup = built_domain_dict)]
fn domain_dict_get(built: (ExpanseDomainDict, DomainSet, Vec<Vec<u8>>)) -> u64 {
    let (dict, set, probes) = built;
    let mut sink = 0u64;
    for k in &probes {
        if dict.contains(&set, black_box(k)).unwrap_or(false) {
            sink += 1;
        }
    }
    core::mem::forget(dict);
    core::mem::forget(set);
    black_box(sink)
}

#[library_benchmark]
#[bench::routes(args = ("routes",), setup = str_keys)]
fn bytesmap_insert(ks: Vec<Vec<u8>>) -> u64 {
    let mut map = ExpanseBytesMap::with_hasher(DetHasher::default());
    for (i, k) in ks.iter().enumerate() {
        map.insert(black_box(k), black_box(i as u64));
    }
    let n = map.len();
    core::mem::forget(map);
    black_box(n)
}

#[library_benchmark]
#[bench::routes(args = ("routes",), setup = built_bytesmap)]
fn bytesmap_get(built: (ExpanseBytesMap<DetHasher>, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for k in &probes {
        sink ^= map.get(black_box(k)).unwrap_or(0);
    }
    core::mem::forget(map);
    black_box(sink)
}

// zmap's JudyHS shape (#1671): 8-byte response-dedup keys, insert in draw
// order, get at a 50% hit rate, remove every key shuffled. Separate from the
// `routes` arms so the `sync_bytesmap_*` arms keep their like-for-like
// plain counterparts.
#[library_benchmark]
#[bench::zmap(args = ("zmap",), setup = fixed8_keys)]
fn bytesmap_fixed8_insert(ks: Vec<Vec<u8>>) -> u64 {
    let mut map = ExpanseBytesMap::with_hasher(DetHasher::default());
    for (i, k) in ks.iter().enumerate() {
        map.insert(black_box(k), black_box(i as u64));
    }
    let n = map.len();
    core::mem::forget(map);
    black_box(n)
}

#[library_benchmark]
#[bench::zmap(args = ("zmap",), setup = built_bytesmap_fixed8_mixed)]
fn bytesmap_fixed8_get(built: (ExpanseBytesMap<DetHasher>, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for k in &probes {
        sink ^= map.get(black_box(k)).unwrap_or(0);
    }
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::zmap(args = ("zmap",), setup = built_bytesmap_fixed8)]
fn bytesmap_fixed8_remove(built: (ExpanseBytesMap<DetHasher>, Vec<Vec<u8>>)) -> u64 {
    let (mut map, probes) = built;
    let mut removed = 0u64;
    for k in &probes {
        removed += u64::from(map.remove(black_box(k)).is_some());
    }
    core::mem::forget(map);
    black_box(removed)
}

// The same three zmap arms and the `routes` get on `ExpanseShortBytesMap`
// (#1681), the map behind the JudyHS shim: 8-byte keys take its ordered
// tries, `routes` keys its hashed map after one length compare. Twins of the
// `bytesmap_*` arms, which stay on `ExpanseBytesMap`.
fn built_short_from(
    ks: Vec<Vec<u8>>,
    mixed_with: Option<Vec<Vec<u8>>>,
) -> (ExpanseShortBytesMap<DetHasher>, Vec<Vec<u8>>) {
    let mut map = ExpanseShortBytesMap::with_hasher(DetHasher::default());
    for (i, k) in ks.iter().enumerate() {
        map.insert(k, i as u64);
    }
    let mut probes = ks;
    let seed = if let Some(extra) = mixed_with {
        probes.extend(extra);
        0x5851_F42D
    } else {
        0x9E37_79B9
    };
    let mut rng = XorShift(seed);
    for i in (1..probes.len()).rev() {
        probes.swap(i, (rng.next() % (i as u64 + 1)) as usize);
    }
    (map, probes)
}

fn built_short_fixed8(_dist: &str) -> (ExpanseShortBytesMap<DetHasher>, Vec<Vec<u8>>) {
    built_short_from(fixed8_keys("fixed8"), None)
}

/// 50% hits, as `built_bytesmap_fixed8_mixed`.
fn built_short_fixed8_mixed(_dist: &str) -> (ExpanseShortBytesMap<DetHasher>, Vec<Vec<u8>>) {
    let ks = fixed8_keys("fixed8");
    let present: std::collections::HashSet<[u8; 8]> = ks
        .iter()
        .map(|k| k.as_slice().try_into().expect("8-byte key"))
        .collect();
    let absent = fixed8_stream(POP, &present)
        .into_iter()
        .map(|k| k.to_vec())
        .collect();
    built_short_from(ks, Some(absent))
}

fn built_short_routes(dist: &str) -> (ExpanseShortBytesMap<DetHasher>, Vec<Vec<u8>>) {
    built_short_from(str_keys(dist), None)
}

#[library_benchmark]
#[bench::zmap(args = ("zmap",), setup = fixed8_keys)]
fn short_bytesmap_insert(ks: Vec<Vec<u8>>) -> u64 {
    let mut map = ExpanseShortBytesMap::with_hasher(DetHasher::default());
    for (i, k) in ks.iter().enumerate() {
        map.insert(black_box(k), black_box(i as u64));
    }
    let n = map.len();
    core::mem::forget(map);
    black_box(n)
}

#[library_benchmark]
#[bench::zmap(args = ("zmap",), setup = built_short_fixed8_mixed)]
#[bench::routes(args = ("routes",), setup = built_short_routes)]
fn short_bytesmap_get(built: (ExpanseShortBytesMap<DetHasher>, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for k in &probes {
        sink ^= map.get(black_box(k)).unwrap_or(0);
    }
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::zmap(args = ("zmap",), setup = built_short_fixed8)]
fn short_bytesmap_remove(built: (ExpanseShortBytesMap<DetHasher>, Vec<Vec<u8>>)) -> u64 {
    let (mut map, probes) = built;
    let mut removed = 0u64;
    for k in &probes {
        removed += u64::from(map.remove(black_box(k)).is_some());
    }
    core::mem::forget(map);
    black_box(removed)
}

// Same-key reinsert (in-place value update), remove (bucket
// replacement/removal), reinsert (fresh bucket) — the paths #364
// restructured to publish-replacement-then-dispose.
#[library_benchmark]
#[bench::routes(args = ("routes",), setup = built_bytesmap)]
fn bytesmap_churn(built: (ExpanseBytesMap<DetHasher>, Vec<Vec<u8>>)) -> u64 {
    let (mut map, probes) = built;
    let mut sink = 0u64;
    for k in &probes {
        sink ^= map.insert(black_box(k), black_box(7)).unwrap_or(0);
        sink ^= map.remove(black_box(k)).unwrap_or(0);
        map.insert(black_box(k), black_box(9));
    }
    core::mem::forget(map);
    black_box(sink)
}

// Remove of every present key, shuffled: bucket removal and, as the hash
// trie empties, terminal demotion. `sync_bytesmap_remove` is its twin.
#[library_benchmark]
#[bench::routes(args = ("routes",), setup = built_bytesmap)]
fn bytesmap_remove(built: (ExpanseBytesMap<DetHasher>, Vec<Vec<u8>>)) -> u64 {
    let (mut map, probes) = built;
    let mut removed = 0u64;
    for k in &probes {
        removed += u64::from(map.remove(black_box(k)).is_some());
    }
    core::mem::forget(map);
    black_box(removed)
}

// Insert over a present key, and nothing else: `bytesmap_churn` folds this
// step in with a remove and a fresh insert, so a change to the present-key
// path (the membership probe ahead of the slot insert, #929) moves only part
// of that arm and cannot be read off it. Every probe is a hit; the population
// does not change.
#[library_benchmark]
#[bench::routes(args = ("routes",), setup = built_bytesmap)]
fn bytesmap_overwrite(built: (ExpanseBytesMap<DetHasher>, Vec<Vec<u8>>)) -> u64 {
    let (mut map, probes) = built;
    let mut sink = 0u64;
    for k in &probes {
        sink ^= map.insert(black_box(k), black_box(7)).unwrap_or(0);
    }
    core::mem::forget(map);
    black_box(sink)
}

// ---- Blob map (#929) ------------------------------------------------------
//
// The plain `ExpanseBlobMap` over `keys("random")`, with the payload and
// metadata the `sync_blobmap_*` arms use (`blob_payload`, `blob_meta`, further
// down): 16 bytes, above the 7-byte inline limit, and non-zero 24-bit
// metadata, so every value is an arena record and no insert takes the
// compressed-inline path. Each `sync_blobmap_*` arm is the same body through
// the wrapper, so the difference between a pair is the wrapper's cost.
// `blobmap_insert_inline` is the exception: a 7-byte payload, stored in the
// slot word with no arena allocation.
//
// Every insert result is checked with `expect`, in setup and in the measured
// bodies alike, as the `sync_blobmap_*` arms do: a rejected insert
// (`MetaOverflow`, `AllocationFailed`) would otherwise leave an arm measuring
// an error return under an insert label.

/// Prebuilt blob map plus shuffled probe order.
fn built_blobmap(dist: &str) -> (ExpanseBlobMap, Vec<u64>) {
    let ks = keys(dist);
    let mut map = ExpanseBlobMap::new();
    for &k in &ks {
        map.insert(k, &blob_payload(k), blob_meta(k))
            .expect("blob insert");
    }
    (map, shuffled(ks))
}

/// The inline blob arm's payload for `k`: 7 key-derived bytes, the largest
/// payload the slot word holds.
fn blob_payload_inline(k: u64) -> [u8; 7] {
    let mut out = [0u8; 7];
    out.copy_from_slice(&k.to_le_bytes()[..7]);
    out
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = keys)]
fn blobmap_insert(ks: Vec<u64>) -> u64 {
    let mut map = ExpanseBlobMap::new();
    for &k in &ks {
        map.insert(
            black_box(k),
            black_box(&blob_payload(k)),
            black_box(blob_meta(k)),
        )
        .expect("blob insert");
    }
    let n = map.len();
    core::mem::forget(map);
    black_box(n)
}

// A payload stays in the slot word only with `hot_meta == 0` (#1548), so the
// arm passes 0.
#[library_benchmark]
#[bench::random(args = ("random",), setup = keys)]
fn blobmap_insert_inline(ks: Vec<u64>) -> u64 {
    let mut map = ExpanseBlobMap::new();
    for &k in &ks {
        map.insert(
            black_box(k),
            black_box(&blob_payload_inline(k)),
            black_box(0),
        )
        .expect("blob insert");
    }
    let n = map.len();
    core::mem::forget(map);
    black_box(n)
}

// The payload is dereferenced, not just located: the sink folds in a payload
// byte and the length along with the metadata, so the arena line is read.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_blobmap)]
fn blobmap_get(built: (ExpanseBlobMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for &k in &probes {
        if let Some((view, meta)) = map.get(black_box(k)) {
            let bytes = view.as_bytes();
            sink ^= u64::from(meta)
                ^ bytes.len() as u64
                ^ u64::from(bytes.first().copied().unwrap_or(0));
        }
    }
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_blobmap)]
fn blobmap_remove(built: (ExpanseBlobMap, Vec<u64>)) -> u64 {
    let (mut map, probes) = built;
    let mut removed = 0u64;
    for &k in &probes {
        removed += u64::from(map.remove(black_box(k)));
    }
    core::mem::forget(map);
    black_box(removed)
}

// Insert over a present key with a payload of the same size: the index walk
// that reads the old slot, a fresh arena record, the index walk that stores
// the new slot, and the old record counted as garbage. The arena is
// append-only, so the old bytes stay stranded until a compaction; this arm
// runs none.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_blobmap)]
fn blobmap_overwrite(built: (ExpanseBlobMap, Vec<u64>)) -> u64 {
    let (mut map, probes) = built;
    for &k in &probes {
        map.insert(
            black_box(k),
            black_box(&blob_payload(!k)),
            black_box(blob_meta(!k)),
        )
        .expect("blob replace");
    }
    let n = map.len();
    core::mem::forget(map);
    black_box(n)
}

/// `built_blobmap(dist)` with every key overwritten once by a same-size
/// payload, so half the arena's records are dead.
fn built_blobmap_garbage(dist: &str) -> ExpanseBlobMap {
    let (mut map, probes) = built_blobmap(dist);
    for &k in &probes {
        map.insert(k, &blob_payload(!k), blob_meta(!k))
            .expect("blob replace");
    }
    map
}

// One compaction of the arena (#1300): every live payload copied into a fresh
// arena, every index slot rewritten, the old chunk set freed. Counted per live
// record (50,000). The compacted map is leaked.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_blobmap_garbage)]
fn blobmap_compact(mut map: ExpanseBlobMap) -> u64 {
    let stats = black_box(&mut map).compact().expect("blob compact");
    core::mem::forget(map);
    black_box(stats.live_records_moved as u64)
}

const RECLAIMING_KEYS: u64 = 16;
const RECLAIMING_INSERTS: u64 = 1_000;
const RECLAIMING_EXPECTED_COMPACTIONS: u32 = 10;

/// Setup for `blobmap_insert_reclaiming`: an arena with 4096 B chunks and
/// 16 KiB capacity ceiling prefilled to capacity with 16 keys, then churned
/// to establish dead space while remaining at the ceiling.
fn built_blobmap_reclaiming(_dist: &str) -> (ExpanseBlobMap, u32) {
    let mut map = ExpanseBlobMap::with_chunk_size_and_max_capacity(4096, 16 * 1024);
    for k in 0..RECLAIMING_KEYS {
        map.insert(k, &[k as u8; 128], 1).expect("prefill");
    }
    for i in 0..100u64 {
        let k = i % RECLAIMING_KEYS;
        let data = [(i % 251) as u8; 128];
        let _ = map.insert(k, &data, 1);
    }
    let g0 = map.arena().generation();
    (map, g0)
}

// 1,000 inserts into an arena at the capacity ceiling with dead space (#1320),
// triggering the compaction / reclamation path on refusal. In today's engine
// each refusal executes `reclaim_for_insert` (whole-arena bulk compaction,
// exactly 10 compactions); in the incremental engine it executes bounded
// evacuation. Counted per insert operation (1,000).
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_blobmap_reclaiming)]
fn blobmap_insert_reclaiming(input: (ExpanseBlobMap, u32)) -> u64 {
    let (mut map, g0) = input;
    for i in 0..RECLAIMING_INSERTS {
        let k = i % RECLAIMING_KEYS;
        let data = [((i + 17) % 251) as u8; 128];
        map.insert(black_box(k), black_box(&data), black_box(1))
            .expect("reclaiming insert");
    }
    let reclaims = map.arena().generation() - g0;
    assert_eq!(
        reclaims, RECLAIMING_EXPECTED_COMPACTIONS,
        "expected exactly 10 reclaims triggered"
    );
    let n = map.len();
    core::mem::forget(map);
    black_box(n)
}

// Same-key replace, remove, reinsert: `sync_blobmap_churn`'s ladder on the
// plain map.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_blobmap)]
fn blobmap_churn(built: (ExpanseBlobMap, Vec<u64>)) -> u64 {
    let (mut map, probes) = built;
    let mut sink = 0u64;
    for &k in &probes {
        map.insert(
            black_box(k),
            black_box(&blob_payload(!k)),
            black_box(blob_meta(!k)),
        )
        .expect("blob replace");
        sink ^= u64::from(map.remove(black_box(k)));
        map.insert(
            black_box(k),
            black_box(&blob_payload(k)),
            black_box(blob_meta(k)),
        )
        .expect("blob reinsert");
    }
    core::mem::forget(map);
    black_box(sink)
}

// ---- Concurrent wrappers, one thread (#568) -----------------------------
//
// The same operations through `SyncExpanseMap` / `SyncExpanseSet` on a
// single thread: the uncontended writer mutex, the tree-level bracket,
// every per-node version bracket, deferred reclamation and the epoch
// advance every 32 writes — the `OCC=true` monomorph of the engine, which
// no other arm reaches (`version_begin_if::<false>` compiles the brackets
// out of the plain arms). One thread means no lock is ever contended and
// the advance interval is a constant, so the count is exact. A change to
// the bracket scope (#568) is measured here; the plain arms above are its
// control for the single-threaded engine. `sync_map_get` is the
// optimistic reader (pin, sample, hand-over-hand walk) with no writer.

fn shuffled(ks: Vec<u64>) -> Vec<u64> {
    let mut probes = ks;
    let mut rng = XorShift(0x9E37_79B9);
    for i in (1..probes.len()).rev() {
        probes.swap(i, (rng.next() % (i as u64 + 1)) as usize);
    }
    probes
}

fn built_sync_map(dist: &str) -> (SyncExpanseMap, Vec<u64>) {
    let ks = keys(dist);
    let map = SyncExpanseMap::new();
    for &k in &ks {
        map.insert(k, !k);
    }
    (map, shuffled(ks))
}

/// Keys in the `leaf` variants of the `sync_*` arms: below `ROOT_LEAF_CAP`, so
/// the map or set stays a root leaf throughout, including the churn arms'
/// transient extra key. The root-leaf path is what stage (a) of the #1086
/// class-1 plan converts (`docs/ARCHITECTURE.md` §4.2); every tree-population
/// arm bypasses it. The churn arms' inserts of a present key overwrite in
/// place; their transient key `k ^ 1` sorts next to `k`, and the keys are
/// uniform, so those inserts land at a uniform position in the leaf and shift
/// half of it on average.
const LEAF_POP: usize = 24;
const _: () = assert!(LEAF_POP < expanse_trie::types::ROOT_LEAF_CAP);

/// `LEAF_POP` keys drawn as `keys("random")` draws them, and a probe stream
/// that cycles over them in shuffled order until it is `POP` long, so a
/// `leaf` variant divides by the same op count as its `random` twin.
fn leaf_keys_and_probes() -> (Vec<u64>, Vec<u64>) {
    let ks: Vec<u64> = keys("random").into_iter().take(LEAF_POP).collect();
    let probes: Vec<u64> = ks.iter().copied().cycle().take(POP).collect();
    (ks, shuffled(probes))
}

fn built_sync_map_leaf(_: &str) -> (SyncExpanseMap, Vec<u64>) {
    let (ks, probes) = leaf_keys_and_probes();
    let map = SyncExpanseMap::new();
    for &k in &ks {
        map.insert(k, !k);
    }
    // Built by inserts alone, a map promotes its root leaf to a tree only
    // when an insert takes it past `ROOT_LEAF_CAP`.
    assert_eq!(
        map.len(),
        LEAF_POP as u64,
        "a leaf variant must measure a root leaf"
    );
    (map, probes)
}

fn built_sync_set_leaf(_: &str) -> (SyncExpanseSet, Vec<u64>) {
    let (ks, probes) = leaf_keys_and_probes();
    let set = SyncExpanseSet::new();
    for &k in &ks {
        set.insert(k);
    }
    // As for the map.
    assert_eq!(
        set.len(),
        LEAF_POP as u64,
        "a leaf variant must measure a root leaf"
    );
    (set, probes)
}

/// Keys per terminal of the `immed` variants. Twelve single-byte keys fit one
/// immediate (`ImmedType::max_count(1)` is 15) and, being more than
/// `ImmedType::max_count(2)` (7), would not fit one if their terminal sat a
/// level higher.
const IMMED_GROUP: u64 = 12;

/// Keys whose every terminal is an immediate: `IMMED_GROUP` consecutive low
/// bytes under each value of byte 1. A terminal is an immediate (rather than
/// a leaf) only where one undecoded byte remains, `key_bytes == 1`; that needs
/// a branch at byte 1, which consecutive group numbers supply (256 terminals
/// per such branch). Twelve keys that differ only in byte 0 and share bytes
/// 1 to 3 with no sibling at byte 1 sit under a longer skip: measured as
/// linear leaves, not immediates, when each group differs from the next
/// above byte 3.
fn immed_keys() -> Vec<u64> {
    (0..POP as u64)
        .map(|i| ((i / IMMED_GROUP) << 8) | (i % IMMED_GROUP))
        .collect()
}

/// A set held by a tree whose every terminal is an immediate: the node form
/// the `immed` variants of `sync_set_prev_locked` name. The form is asserted
/// from `stats().node_counts` here, in setup, so a change to the immediate
/// capacity or to the promotion rule fails the arm instead of silently
/// measuring another shape.
fn built_sync_set_immed(_: &str) -> (SyncExpanseSet, Vec<u64>) {
    let ks = immed_keys();
    let set = SyncExpanseSet::new();
    for &k in &ks {
        set.insert(k);
    }
    let counts = set.with_locked(|s| s.stats().node_counts);
    let terminals = POP.div_ceil(IMMED_GROUP as usize);
    assert_eq!(
        counts.immed, terminals,
        "every group of the immed variant must be one immediate edge"
    );
    assert_eq!(
        (counts.leaf_linear, counts.leaf_bitmap, counts.full_expanse),
        (0, 0, 0),
        "no terminal of the immed variant may be a leaf or a full expanse"
    );
    assert!(
        counts.branch_l3 + counts.branch_l7 + counts.branch_b + counts.branch_u > 0,
        "the immed variant must be tree-rooted, not a root leaf"
    );
    (set, shuffled(ks))
}

/// `built_sync_set_leaf` plus the form assertion the leaf variants of the
/// ordered arms rely on: one linear leaf and no branch, the root leaf. The
/// probe stream is `POP` long over `LEAF_POP` keys, so the minimum, whose
/// predecessor query answers `None`, is probed `POP / LEAF_POP` times; the
/// seeded draw puts it at cycle position 8, past the `POP % LEAF_POP` (8)
/// positions that would probe it once more, and this asserts that.
fn built_sync_set_leaf_prev(dist: &str) -> (SyncExpanseSet, Vec<u64>) {
    let (set, probes) = built_sync_set_leaf(dist);
    let counts = set.with_locked(|s| s.stats().node_counts);
    assert_eq!(
        (
            counts.leaf_linear,
            counts.immed,
            counts.branch_l3 + counts.branch_l7 + counts.branch_b + counts.branch_u
        ),
        (1, 0, 0),
        "the leaf variant must be a root leaf"
    );
    let min = *probes.iter().min().expect("probes are not empty");
    assert_eq!(
        probes.iter().filter(|&&k| k == min).count(),
        POP / LEAF_POP,
        "the minimum is probed POP / LEAF_POP times"
    );
    (set, probes)
}

fn built_sync_set(dist: &str) -> (SyncExpanseSet, Vec<u64>) {
    let ks = keys(dist);
    let set = SyncExpanseSet::new();
    for &k in &ks {
        set.insert(k);
    }
    (set, shuffled(ks))
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = keys)]
fn sync_map_insert(ks: Vec<u64>) -> u64 {
    let map = SyncExpanseMap::new();
    for &k in &ks {
        map.insert(black_box(k), black_box(!k));
    }
    let n = map.len();
    // Leaked, as every insert arm is: teardown is a different path.
    core::mem::forget(map);
    black_box(n)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = keys)]
fn sync_set_insert(ks: Vec<u64>) -> u64 {
    let set = SyncExpanseSet::new();
    for &k in &ks {
        set.insert(black_box(k));
    }
    let n = set.len();
    core::mem::forget(set);
    black_box(n)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_map)]
#[bench::leaf(args = ("leaf",), setup = built_sync_map_leaf)]
fn sync_map_get(built: (SyncExpanseMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    let rd = map.reader();
    let mut sink = 0u64;
    for &k in &probes {
        sink ^= rd.get(black_box(k)).unwrap_or(0);
    }
    // Both leaked: the reader's deregistration and the map's teardown are
    // other paths (see `map_get`).
    core::mem::forget(rd);
    core::mem::forget(map);
    black_box(sink)
}

// Ordered navigation on the concurrent map before #900: `with_locked` is the
// only route, and it runs each call with every writer excluded. The
// optimistic ordered reads #900 adds are compared against this cell and
// against `map_prev`.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_map)]
fn sync_map_prev_locked(built: (SyncExpanseMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for &k in &probes {
        if let Some((pk, pv)) = map.with_locked(|m| m.prev_before(black_box(k))) {
            sink ^= pk ^ pv;
        }
    }
    // Leaked — see `map_get`.
    core::mem::forget(map);
    black_box(sink)
}

// The optimistic ordered read (#900): the probes of `sync_map_prev_locked`,
// through a reader handle that does not exclude writers. Prediction P12.3
// (`docs/benchmarks/concurrency/METHODOLOGY.md` §12.3) compares the two.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_map)]
fn sync_map_prev(built: (SyncExpanseMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    let rd = map.reader();
    let mut sink = 0u64;
    for &k in &probes {
        if let Some((pk, pv)) = rd.prev_before(black_box(k)) {
            sink ^= pk ^ pv;
        }
    }
    // Both leaked — see `sync_map_get`.
    core::mem::forget(rd);
    core::mem::forget(map);
    black_box(sink)
}

// A full ascending scan through the optimistic ordered reads (#1142): one
// `next_after` per entry, each a pin, a version sample and a descent from the
// root. The per-element baseline a concurrent batch cursor is predicted
// against; `map_cursor_scan` is its single-threaded twin.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_map)]
#[bench::sequential(args = ("sequential",), setup = built_sync_map)]
#[bench::clustered(args = ("clustered",), setup = built_sync_map)]
fn sync_map_next_after_scan(built: (SyncExpanseMap, Vec<u64>)) -> u64 {
    let (map, _probes) = built;
    let rd = map.reader();
    let mut sink = 0u64;
    let mut n = 0usize;
    let mut at = rd.first();
    while let Some((k, v)) = at {
        sink ^= k ^ v;
        n += 1;
        at = rd.next_after(black_box(k));
    }
    assert_eq!(n, POP, "the scan visits every entry once");
    // Both leaked — see `sync_map_get`.
    core::mem::forget(rd);
    core::mem::forget(map);
    black_box(sink)
}

// Full ascending scan through the concurrent map batch cursor (#1142).
// In Stage 1 (arm registered before engine code per AGENTS.md §6), this
// exercises the baseline scan loop identical to `sync_map_next_after_scan`.
// When the batch cursor lands in Later Stages, this arm calls the batch cursor.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_map)]
#[bench::sequential(args = ("sequential",), setup = built_sync_map)]
#[bench::clustered(args = ("clustered",), setup = built_sync_map)]
fn sync_map_scan(built: (SyncExpanseMap, Vec<u64>)) -> u64 {
    let (map, _probes) = built;
    let rd = map.reader();
    let mut sink = 0u64;
    let mut n = 0usize;
    let cur = rd.cursor();
    for (k, v) in cur {
        sink ^= k ^ v;
        n += 1;
    }
    assert_eq!(n, POP, "the scan visits every entry once");
    // Leaked — see `sync_map_get`.
    core::mem::forget(rd);
    core::mem::forget(map);
    black_box(sink)
}

// The set twins of `sync_map_prev_locked` and `sync_map_next_after_scan`
// (#900), on the locked route: `with_locked`, which runs each call with every
// writer excluded. Hence the `_locked` suffix: `sync_set_prev` and
// `sync_set_next_after_scan` are the optimistic reads, which are compared
// against these arms. Same keys, probe stream and ops count as the map twins.
//
// `leaf` and `immed` are the tiny-set shapes no other ordered arm reads
// (METHODOLOGY.md of the concurrency suite, 36.5): a set held in the root
// leaf, and a tree whose every terminal is an immediate. Each is asserted in
// its setup. `leaf` shares `sync_set_contains/leaf`'s keys and probe stream;
// every probe is a present key.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_set)]
#[bench::leaf(args = ("leaf",), setup = built_sync_set_leaf_prev)]
#[bench::immed(args = ("immed",), setup = built_sync_set_immed)]
fn sync_set_prev_locked(built: (SyncExpanseSet, Vec<u64>)) -> u64 {
    let (set, probes) = built;
    let pop = set.len();
    let mut sink = 0u64;
    let mut found = 0u64;
    for &k in &probes {
        if let Some(pk) = set.with_locked(|s| s.prev_before(black_box(k))) {
            sink ^= pk;
            found += 1;
        }
    }
    // The stream visits each present key `probes.len() / pop` times (once for
    // `random` and `immed`, `POP / LEAF_POP` for `leaf`, whose setup asserts
    // that the minimum gets no extra visit), and the minimum alone has no
    // predecessor.
    let len = probes.len() as u64;
    assert_eq!(
        found,
        len - len / pop,
        "every present key but the minimum has a predecessor"
    );
    // Leaked — see `map_get`.
    core::mem::forget(set);
    black_box(sink)
}

// A full ascending scan, one `with_locked` per `next_after` (the call the
// optimistic arm makes without the lock), `first` to start: the per-element
// baseline for a set reader's `next_after`; `sync_map_next_after_scan` is its
// optimistic map twin.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_set)]
#[bench::sequential(args = ("sequential",), setup = built_sync_set)]
#[bench::clustered(args = ("clustered",), setup = built_sync_set)]
fn sync_set_next_after_scan_locked(built: (SyncExpanseSet, Vec<u64>)) -> u64 {
    let (set, _probes) = built;
    let mut sink = 0u64;
    let mut n = 0usize;
    let mut at = set.with_locked(|s| s.first());
    while let Some(k) = at {
        sink ^= k;
        n += 1;
        at = set.with_locked(|s| s.next_after(black_box(k)));
    }
    assert_eq!(n, POP, "the scan visits every entry once");
    // Leaked — see `sync_map_get`.
    core::mem::forget(set);
    black_box(sink)
}

// The optimistic twins of `sync_set_prev_locked` (#1194, #900): the same
// keys, probe stream and ops count, through a `SetReader` handle that does
// not exclude writers. P36.2 (`docs/benchmarks/concurrency/METHODOLOGY.md`
// §36.5) compares each cell with its `_locked` twin on the same head.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_set)]
#[bench::leaf(args = ("leaf",), setup = built_sync_set_leaf_prev)]
#[bench::immed(args = ("immed",), setup = built_sync_set_immed)]
fn sync_set_prev(built: (SyncExpanseSet, Vec<u64>)) -> u64 {
    let (set, probes) = built;
    let pop = set.len();
    let rd = set.reader();
    let mut sink = 0u64;
    let mut found = 0u64;
    for &k in &probes {
        if let Some(pk) = rd.prev_before(black_box(k)) {
            sink ^= pk;
            found += 1;
        }
    }
    // As in `sync_set_prev_locked`: the minimum alone has no predecessor.
    let len = probes.len() as u64;
    assert_eq!(
        found,
        len - len / pop,
        "every present key but the minimum has a predecessor"
    );
    // Both leaked — see `sync_map_get`.
    core::mem::forget(rd);
    core::mem::forget(set);
    black_box(sink)
}

// The optimistic twin of `sync_set_next_after_scan_locked` (#1194, #900): a
// full ascending scan, `first` then one `next_after` per key, each a pin, a
// version sample and a descent from the root. `sync_map_next_after_scan` is
// its map twin.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_set)]
#[bench::sequential(args = ("sequential",), setup = built_sync_set)]
#[bench::clustered(args = ("clustered",), setup = built_sync_set)]
fn sync_set_next_after_scan(built: (SyncExpanseSet, Vec<u64>)) -> u64 {
    let (set, _probes) = built;
    let rd = set.reader();
    let mut sink = 0u64;
    let mut n = 0usize;
    let mut at = rd.first();
    while let Some(k) = at {
        sink ^= k;
        n += 1;
        at = rd.next_after(black_box(k));
    }
    assert_eq!(n, POP, "the scan visits every entry once");
    // Both leaked — see `sync_map_get`.
    core::mem::forget(rd);
    core::mem::forget(set);
    black_box(sink)
}

// ---- Concurrent counts under a writer (#1144) -----------------------------
//
// Counts on the concurrent map go through `with_locked`, which folds the
// ancestor `pop0` an optimistic writer left stale (the subtrees under the
// top digits marked dirty since the last fold). Three arms over one probe
// stream and one stream of absent keys:
//
// - `sync_map_count_locked`: `count_below` through `with_locked` per probe,
//   no writes, so the dirty mask stays clean after setup's fold;
// - `sync_map_write_twin`: insert an absent key and remove it, per probe;
// - `sync_map_count_after_write`: insert it, count, remove it.
//
// Callgrind counts are additive, so the combined arm minus its two twins is
// the fold's cost (each count refolds the digits the previous step's remove
// and this step's insert marked). `one_top_byte` puts every key under one
// top digit, the issue's worst case. `COUNT_OPS` steps per arm, over the
// 50k-key map.

/// Steps per concurrent count arm. Each `one_top_byte` count after a write
/// refolds the whole tree, so a full `POP` pass would dominate the job; the
/// three arms share this one stream, which keeps the subtraction exact.
const COUNT_OPS: usize = 1_000;

fn built_sync_map_count(dist: &str) -> (SyncExpanseMap, Vec<u64>, Vec<u64>) {
    let (map, mut probes) = built_sync_map(dist);
    let mut fresh = fresh_keys(dist);
    probes.truncate(COUNT_OPS);
    fresh.truncate(COUNT_OPS);
    // Setup ends with a fold, so every arm starts from a clean mask.
    assert_eq!(map.with_locked(|m| m.len()), POP as u64);
    (map, probes, fresh)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_map_count)]
#[bench::sequential(args = ("sequential",), setup = built_sync_map_count)]
#[bench::one_top_byte(args = ("one_top_byte",), setup = built_sync_map_count)]
fn sync_map_count_locked(built: (SyncExpanseMap, Vec<u64>, Vec<u64>)) -> u64 {
    let (map, probes, _fresh) = built;
    let mut sink = 0u64;
    for &k in &probes {
        sink = sink.wrapping_add(map.with_locked(|m| m.count_below(black_box(k))));
    }
    // Leaked — see `sync_map_get`.
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_map_count)]
#[bench::sequential(args = ("sequential",), setup = built_sync_map_count)]
#[bench::one_top_byte(args = ("one_top_byte",), setup = built_sync_map_count)]
fn sync_map_write_twin(built: (SyncExpanseMap, Vec<u64>, Vec<u64>)) -> u64 {
    let (map, _probes, fresh) = built;
    let mut sink = 0u64;
    for &f in &fresh {
        sink ^= map.insert(black_box(f), f).unwrap_or(0);
        sink ^= map.remove(black_box(f)).unwrap_or(0);
    }
    assert_eq!(map.len(), POP as u64);
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_map_count)]
#[bench::sequential(args = ("sequential",), setup = built_sync_map_count)]
#[bench::one_top_byte(args = ("one_top_byte",), setup = built_sync_map_count)]
fn sync_map_count_after_write(built: (SyncExpanseMap, Vec<u64>, Vec<u64>)) -> u64 {
    let (map, probes, fresh) = built;
    let mut sink = 0u64;
    for (&k, &f) in probes.iter().zip(&fresh) {
        sink ^= map.insert(black_box(f), f).unwrap_or(0);
        sink = sink.wrapping_add(map.with_locked(|m| m.count_below(black_box(k))));
        sink ^= map.remove(black_box(f)).unwrap_or(0);
    }
    assert_eq!(map.len(), POP as u64);
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_set)]
#[bench::leaf(args = ("leaf",), setup = built_sync_set_leaf)]
fn sync_set_contains(built: (SyncExpanseSet, Vec<u64>)) -> u64 {
    let (set, probes) = built;
    let rd = set.reader();
    let mut hits = 0u64;
    for &k in &probes {
        hits += u64::from(rd.contains(black_box(k)));
    }
    core::mem::forget(rd);
    core::mem::forget(set);
    black_box(hits)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_map)]
#[bench::leaf(args = ("leaf",), setup = built_sync_map_leaf)]
fn sync_map_churn(built: (SyncExpanseMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    let n0 = map.len();
    let mut sink = 0u64;
    for &k in &probes {
        sink ^= map.insert(black_box(k), black_box(!k)).unwrap_or(0);
        map.insert(black_box(k ^ 1), k);
        sink ^= u64::from(map.remove(black_box(k ^ 1)).is_some());
    }
    // Churn leaves the population as it found it, so a `leaf` variant stays
    // at `LEAF_POP` keys, a root leaf, from its setup to here.
    assert_eq!(map.len(), n0);
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_map)]
fn sync_map_remove(built: (SyncExpanseMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    let mut removed = 0u64;
    for &k in &probes {
        removed += u64::from(map.remove(black_box(k)).is_some());
    }
    core::mem::forget(map);
    black_box(removed)
}

// The read-modify-write a caller builds from the conditional publish: a
// validated read, then `compare_exchange` over the word it returned. One
// thread, so every compare succeeds and every op is one read and one
// optimistic descent that stores in place.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_map)]
fn sync_map_compare_exchange(built: (SyncExpanseMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    let rd = map.reader();
    let mut won = 0u64;
    for &k in &probes {
        let cur = rd.get(black_box(k));
        let next = cur.map(|v| v.wrapping_add(1));
        won += u64::from(map.compare_exchange(black_box(k), cur, next).is_ok());
    }
    // Both leaked — see `sync_map_get`.
    core::mem::forget(rd);
    core::mem::forget(map);
    black_box(won)
}

// The single-key optimistic update on `SyncExpanseMap` (#1194).
// In Stage 1, exercises the closest existing path: an optimistic read followed
// by `compare_exchange`. In Stage 2, will exercise `SyncExpanseMap::update`.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_map)]
fn sync_map_update(built: (SyncExpanseMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    let rd = map.reader();
    let mut won = 0u64;
    for &k in &probes {
        let cur = rd.get(black_box(k));
        let next = cur.map(|v| v.wrapping_add(1));
        won += u64::from(map.compare_exchange(black_box(k), cur, next).is_ok());
    }
    // Both leaked — see `sync_map_get`.
    core::mem::forget(rd);
    core::mem::forget(map);
    black_box(won)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_set)]
#[bench::leaf(args = ("leaf",), setup = built_sync_set_leaf)]
fn sync_set_churn(built: (SyncExpanseSet, Vec<u64>)) -> u64 {
    let (set, probes) = built;
    let n0 = set.len();
    let mut sink = 0u64;
    for &k in &probes {
        sink ^= u64::from(set.insert(black_box(k)));
        set.insert(black_box(k ^ 1));
        sink ^= u64::from(set.remove(black_box(k ^ 1)));
    }
    // Churn leaves the population as it found it, so a `leaf` variant stays
    // at `LEAF_POP` keys, a root leaf, from its setup to here.
    assert_eq!(set.len(), n0);
    core::mem::forget(set);
    black_box(sink)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_set)]
fn sync_set_remove(built: (SyncExpanseSet, Vec<u64>)) -> u64 {
    let (set, probes) = built;
    let mut removed = 0u64;
    for &k in &probes {
        removed += u64::from(set.remove(black_box(k)));
    }
    core::mem::forget(set);
    black_box(removed)
}

// ---- A shared `BranchU` across its demotion floor (#1079) ----------------
//
// An optimistic removal nulls a `BranchU` slot only while the branch stays
// above `BRANCHU_TO_B_DOWN` (160); the removal that would reach it falls back
// (`DemoteU`) and the exclusive remove demotes the branch. The drain arms
// empty a top `BranchU` of `FLOOR_DIGITS` one-key digits, so the measured
// region holds the optimistic null stores above the floor, the crossing, and
// the removals below it, which empty children of a `BranchB` and so fall back
// as `Remove`. The band arm carries a top branch from 193 digits down to 160
// and back every cycle, crossing the 32-digit band both ways: `DemoteU` down,
// `Upgrade` up.

/// Top digits of the drain arms: past the bitmap-to-uncompressed threshold
/// (192), so the top node is a `BranchU` when the measured region starts.
const FLOOR_DIGITS: u64 = 200;
const _: () = assert!(FLOOR_DIGITS > expanse_trie::types::BITMAP_TO_UNCOMPRESSED_THRESHOLD as u64);

/// A key whose top byte is `d`: each digit is one child of the top node.
fn floor_top_key(d: u64) -> u64 {
    (d << 56) | 0x0042
}

fn built_sync_map_floor(_dist: &str) -> (SyncExpanseMap, Vec<u64>) {
    let map = SyncExpanseMap::new();
    for d in 0..FLOOR_DIGITS {
        map.insert(floor_top_key(d), d);
    }
    (
        map,
        shuffled((0..FLOOR_DIGITS).map(floor_top_key).collect()),
    )
}

fn built_sync_set_floor(_dist: &str) -> (SyncExpanseSet, Vec<u64>) {
    let set = SyncExpanseSet::new();
    for d in 0..FLOOR_DIGITS {
        set.insert(floor_top_key(d));
    }
    (
        set,
        shuffled((0..FLOOR_DIGITS).map(floor_top_key).collect()),
    )
}

#[library_benchmark]
#[bench::top(args = ("top",), setup = built_sync_map_floor)]
fn sync_map_drain_floor(built: (SyncExpanseMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    let mut removed = 0u64;
    for &k in &probes {
        removed += u64::from(map.remove(black_box(k)).is_some());
    }
    assert_eq!(removed, FLOOR_DIGITS);
    core::mem::forget(map);
    black_box(removed)
}

#[library_benchmark]
#[bench::top(args = ("top",), setup = built_sync_set_floor)]
fn sync_set_drain_floor(built: (SyncExpanseSet, Vec<u64>)) -> u64 {
    let (set, probes) = built;
    let mut removed = 0u64;
    for &k in &probes {
        removed += u64::from(set.remove(black_box(k)));
    }
    assert_eq!(removed, FLOOR_DIGITS);
    core::mem::forget(set);
    black_box(removed)
}

/// Cycles of the band arm. Each cycle crosses the band twice.
const BAND_CYCLES: u64 = 100;
/// Top digits the band arm's branch holds between cycles: one above the
/// bitmap-to-uncompressed threshold, so it is a `BranchU`.
const BAND_TOP: u64 = expanse_trie::types::BITMAP_TO_UNCOMPRESSED_THRESHOLD as u64 + 1;
/// Top digits at the bottom of a cycle: the demotion floor itself, the first
/// count at which the branch is a `BranchB` again.
const BAND_FLOOR: u64 = expanse_trie::types::BRANCHU_TO_B_DOWN as u64;

fn built_sync_map_band(_dist: &str) -> SyncExpanseMap {
    let map = SyncExpanseMap::new();
    for d in 0..BAND_TOP {
        map.insert(floor_top_key(d), d);
    }
    map
}

// One cycle: `BAND_TOP - BAND_FLOOR` (33) removals take the top `BranchU`
// from 193 digits to 160, the last falling back (`DemoteU`) to the exclusive
// remove that demotes it to a `BranchB`; as many insertions take it back to
// 193, the last falling back (`Upgrade`) to the exclusive insert that
// promotes it. Instructions per crossing: the arm's count over
// `2 * BAND_CYCLES`, which includes the optimistic removals and insertions
// between the two crossings.
#[library_benchmark]
#[bench::top(args = ("top",), setup = built_sync_map_band)]
fn sync_map_branchu_band(map: SyncExpanseMap) -> u64 {
    let mut sink = 0u64;
    for _ in 0..BAND_CYCLES {
        for d in (BAND_FLOOR..BAND_TOP).rev() {
            sink ^= map.remove(black_box(floor_top_key(d))).unwrap_or(0);
        }
        for d in BAND_FLOOR..BAND_TOP {
            sink ^= map.insert(black_box(floor_top_key(d)), d).unwrap_or(0);
        }
    }
    assert_eq!(map.len(), BAND_TOP);
    core::mem::forget(map);
    black_box(sink)
}

// ---- The string wrapper's reader on `short` keys (#730) ------------------
//
// `short` is the key shape of the `masstree_conc_str` cell and of the
// `writer_scaling` `str` arm: random alphanumerics, 8 to 16 bytes. The
// route-shaped `str_keys` above share long prefixes and cross more sub-tries
// per key, so they are a different descent. `sync_strmap_get_short` minus
// `strmap_get_short` is the wrapper's per-probe instruction overhead on that
// shape at POP = 50,000 (pin, version sample, validated cascade), and a lower
// bound for a 2^20 population: trie depth, and with it the validations per
// hop, grows with population. One thread, no writer, so no restart is taken.

/// `short` string keys: random alphanumerics, 8..=16 bytes, the file's
/// XorShift, duplicates dropped in draw order so the population is exactly
/// `POP` distinct keys. NUL-free by construction.
fn short_keys(_dist: &str) -> Vec<Vec<u8>> {
    const ALNUM: &[u8; 62] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut rng = XorShift(0x0DDB_1A5E_5EED_0730);
    // A fixed hasher, not the default per-process one: the set frees 50,000
    // small keys in its iteration order when it drops, so a random seed
    // leaves the allocator's free lists in a different state for every
    // process, and the arms built after it then count slightly differently
    // from run to run.
    let mut seen = std::collections::HashSet::with_capacity_and_hasher(
        POP,
        std::hash::BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default(),
    );
    let mut out = Vec::with_capacity(POP);
    while out.len() < POP {
        let n = 8 + (rng.next() % 9) as usize;
        let k: Vec<u8> = (0..n).map(|_| ALNUM[(rng.next() % 62) as usize]).collect();
        if seen.insert(k.clone()) {
            out.push(k);
        }
    }
    out
}

/// A probe order that is not the build order, for string keys.
fn shuffled_bytes(ks: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let mut probes = ks;
    let mut rng = XorShift(0x9E37_79B9);
    for i in (1..probes.len()).rev() {
        probes.swap(i, (rng.next() % (i as u64 + 1)) as usize);
    }
    probes
}

fn built_strmap_short(dist: &str) -> (ExpanseStrMap, Vec<Vec<u8>>) {
    let ks = short_keys(dist);
    let mut map = ExpanseStrMap::new();
    for (i, k) in ks.iter().enumerate() {
        map.insert(tk(k), i as u64);
    }
    (map, shuffled_bytes(ks))
}

fn built_sync_strmap_short(dist: &str) -> (SyncExpanseStrMap, Vec<Vec<u8>>) {
    let ks = short_keys(dist);
    let map = SyncExpanseStrMap::new();
    for (i, k) in ks.iter().enumerate() {
        map.insert(tk(k), i as u64);
    }
    (map, shuffled_bytes(ks))
}

#[library_benchmark]
#[bench::short(args = ("short",), setup = built_strmap_short)]
fn strmap_get_short(built: (ExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for k in &probes {
        sink ^= map.get(black_box(tk(k))).unwrap_or(0);
    }
    core::mem::forget(map);
    black_box(sink)
}

// ---------------------------------------------------------------------------
// `ExpanseDnsMap`: the three lookups on wire names. Each call converts the
// name to the stored key before it descends, so these arms count the
// conversion with the walk. On x86-64 the conversion is chosen at run time
// (SSSE3 or the general path); Valgrind reports SSSE3, so the counts are the
// shuffle path's there, and NEON's on AArch64.

/// `POP` distinct wire names: a second-level label of 4..=12 lower-case
/// alphanumerics under one of 16 top-level labels, and for half of them a
/// host label of 1..=8 in front. The file's XorShift; duplicates dropped in
/// draw order.
fn dns_wire_names() -> Vec<Vec<u8>> {
    const ALNUM: &[u8; 36] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    const TLDS: [&[u8]; 16] = [
        b"com", b"net", b"org", b"io", b"dev", b"uk", b"de", b"fr", b"jp", b"br", b"info", b"app",
        b"edu", b"gov", b"example", b"cloud",
    ];
    let mut rng = XorShift(0x0D25_0A3E_5EED_1800);
    // A fixed hasher, for the reason `short_keys` gives.
    let mut seen = std::collections::HashSet::with_capacity_and_hasher(
        POP,
        std::hash::BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default(),
    );
    let label = |rng: &mut XorShift, lo: u64, span: u64, out: &mut Vec<u8>| {
        let n = lo + rng.next() % span;
        out.push(n as u8);
        for _ in 0..n {
            out.push(ALNUM[(rng.next() % 36) as usize]);
        }
    };
    let mut out = Vec::with_capacity(POP);
    while out.len() < POP {
        let mut w = Vec::with_capacity(32);
        if rng.next().is_multiple_of(2) {
            label(&mut rng, 1, 8, &mut w);
        }
        label(&mut rng, 4, 9, &mut w);
        let tld = TLDS[(rng.next() % 16) as usize];
        w.push(tld.len() as u8);
        w.extend_from_slice(tld);
        w.push(0);
        if seen.insert(w.clone()) {
            out.push(w);
        }
    }
    out
}

fn built_dnsmap(present: bool) -> (ExpanseDnsMap, Vec<Vec<u8>>) {
    let names = dns_wire_names();
    let mut map = ExpanseDnsMap::new();
    for (i, w) in names.iter().enumerate() {
        map.insert(w, i as u64).expect("a generated name is valid");
    }
    let probes = shuffled_bytes(names);
    if present {
        return (map, probes);
    }
    // A name one label below each stored name: `_` is outside the
    // generator's alphabet, so none of them is stored, each one's closest
    // encloser is the name it was made from, and its predecessor exists.
    let below = probes
        .iter()
        .map(|w| {
            let mut p = Vec::with_capacity(w.len() + 3);
            p.extend_from_slice(b"\x02_x");
            p.extend_from_slice(w);
            p
        })
        .collect();
    (map, below)
}

#[library_benchmark]
#[bench::names(args = (true,), setup = built_dnsmap)]
fn dnsmap_get(built: (ExpanseDnsMap, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for w in &probes {
        sink ^= map.get(black_box(w)).unwrap_or(0);
    }
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::names(args = (false,), setup = built_dnsmap)]
fn dnsmap_closest_encloser(built: (ExpanseDnsMap, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for w in &probes {
        let (offset, value) = map.closest_encloser(black_box(w)).unwrap_or((0, 0));
        sink ^= value.wrapping_add(offset as u64);
    }
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::names(args = (false,), setup = built_dnsmap)]
fn dnsmap_predecessor(built: (ExpanseDnsMap, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for w in &probes {
        sink ^= map.predecessor(black_box(w)).unwrap_or(0);
    }
    core::mem::forget(map);
    black_box(sink)
}

// The same lookups with the name they find written out
// (`ExpanseDnsMap::predecessor_name`, dns_names METHODOLOGY A10).
#[library_benchmark]
#[bench::names(args = (false,), setup = built_dnsmap)]
fn dnsmap_predecessor_name(built: (ExpanseDnsMap, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    let mut owner = [0u8; expanse_trie::dns::WIRE_NAME_MAX];
    for w in &probes {
        if let Some((len, value)) = map.predecessor_name(black_box(w), &mut owner) {
            sink ^= value
                .wrapping_add(len as u64)
                .wrapping_add(u64::from(owner[len.saturating_sub(2)]));
        }
    }
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::short(args = ("short",), setup = built_sync_strmap_short)]
fn sync_strmap_get_short(built: (SyncExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let rd = map.reader();
    let mut sink = 0u64;
    for k in &probes {
        sink ^= rd.get(black_box(tk(k))).unwrap_or(0);
    }
    // Both leaked — see `sync_map_get`.
    core::mem::forget(rd);
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::short(args = ("short",), setup = short_keys)]
fn sync_strmap_insert_short(ks: Vec<Vec<u8>>) -> u64 {
    let map = SyncExpanseStrMap::new();
    for (i, k) in ks.iter().enumerate() {
        map.insert(black_box(tk(k)), black_box(i as u64));
    }
    let n = map.len();
    core::mem::forget(map);
    black_box(n)
}

// The `strmap_churn` ladder through the wrapper: same-key reinsert, remove,
// reinsert, each under the writer mutex and the tree-level bracket.
#[library_benchmark]
#[bench::short(args = ("short",), setup = built_sync_strmap_short)]
fn sync_strmap_churn_short(built: (SyncExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for k in &probes {
        sink ^= map.insert(black_box(tk(k)), black_box(7)).unwrap_or(0);
        sink ^= map.remove(black_box(tk(k))).unwrap_or(0);
        map.insert(black_box(tk(k)), black_box(9));
    }
    core::mem::forget(map);
    black_box(sink)
}

// ---- The coarse-mutex wrappers' mutations, one thread (#929) -------------
//
// `SyncExpanseStrMap`, `SyncExpanseBytesMap` and `SyncExpanseBlobMap` route
// every insert and remove through `Shared::write`: the writer mutex, the
// tree-level version bracket, deferred reclamation through the collector.
// One thread, so no lock is contended and the count is exact. The string and
// byte-string arms run the `str_keys` population their plain twins
// (`strmap_*`, `bytesmap_*`) run, so each difference is the wrapper's cost
// on that path. The blob arms' plain twins are `blobmap_*`; their payloads
// are 16 bytes, above the 7-byte inline limit, with non-zero metadata, so
// every value lives in the arena.
//
// The `get` arms are the optimistic readers (pin, sample, validated walk) with
// no writer, as `sync_map_get` is. The `overwrite` arms are the present-key
// insert alone, which the churn arms fold in with a remove and a reinsert.

fn built_sync_strmap(dist: &str) -> (SyncExpanseStrMap, Vec<Vec<u8>>) {
    let ks = str_keys(dist);
    let map = SyncExpanseStrMap::new();
    for (i, k) in ks.iter().enumerate() {
        map.insert(tk(k), i as u64);
    }
    (map, shuffled_bytes(ks))
}

fn built_sync_bytesmap(dist: &str) -> (SyncExpanseBytesMap<DetHasher>, Vec<Vec<u8>>) {
    let ks = str_keys(dist);
    let map = SyncExpanseBytesMap::with_hasher(DetHasher::default());
    for (i, k) in ks.iter().enumerate() {
        map.insert(k, i as u64);
    }
    (map, shuffled_bytes(ks))
}

fn built_sync_bytesmap_rmw(dist: &str) -> (SyncExpanseBytesMap<RmwDetHasher>, Vec<Vec<u8>>) {
    let ks = str_keys(dist);
    let map = SyncExpanseBytesMap::with_hasher(RmwDetHasher::default());
    for (i, k) in ks.iter().enumerate() {
        map.insert(k, i as u64);
    }
    (map, shuffled_bytes(ks))
}

/// The blob arms' payload for `k`: 16 key-derived bytes, an arena payload.
fn blob_payload(k: u64) -> [u8; 16] {
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&k.to_le_bytes());
    out[8..].copy_from_slice(&(!k).to_le_bytes());
    out
}

/// The blob arms' 24-bit metadata for `k`; never zero, so no insert takes the
/// metadata-free compressed-inline path.
fn blob_meta(k: u64) -> u32 {
    (k as u32 & 0x00FF_FFFF) | 1
}

fn built_sync_blobmap(dist: &str) -> (SyncExpanseBlobMap, Vec<u64>) {
    let ks = keys(dist);
    let map = SyncExpanseBlobMap::new();
    for &k in &ks {
        map.insert(k, &blob_payload(k), blob_meta(k))
            .expect("blob insert");
    }
    (map, shuffled(ks))
}

/// `built_sync_blobmap(dist)` with every key overwritten once, as
/// `built_blobmap_garbage`.
fn built_sync_blobmap_garbage(dist: &str) -> SyncExpanseBlobMap {
    let (map, probes) = built_sync_blobmap(dist);
    for &k in &probes {
        map.insert(k, &blob_payload(!k), blob_meta(!k))
            .expect("blob replace");
    }
    map
}

/// The map `built_sync_blobmap(dist)` builds, probed with `fresh_keys(dist)`:
/// absent keys drawn from the population's distribution and rejected on
/// membership (§8.6 miss shape), so every probe is a removal miss.
fn built_sync_blobmap_misses(dist: &str) -> (SyncExpanseBlobMap, Vec<u64>) {
    let (map, _) = built_sync_blobmap(dist);
    (map, fresh_keys(dist))
}

#[library_benchmark]
#[bench::routes(args = ("routes",), setup = str_keys)]
fn sync_strmap_insert(ks: Vec<Vec<u8>>) -> u64 {
    let map = SyncExpanseStrMap::new();
    for (i, k) in ks.iter().enumerate() {
        map.insert(black_box(tk(k)), black_box(i as u64));
    }
    let n = map.len();
    core::mem::forget(map);
    black_box(n)
}

#[library_benchmark]
#[bench::routes(args = ("routes",), setup = built_sync_strmap)]
fn sync_strmap_remove(built: (SyncExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let mut removed = 0u64;
    for k in &probes {
        removed += u64::from(map.remove(black_box(tk(k))).is_some());
    }
    core::mem::forget(map);
    black_box(removed)
}

// `strmap_churn`'s ladder through the wrapper.
#[library_benchmark]
#[bench::routes(args = ("routes",), setup = built_sync_strmap)]
fn sync_strmap_churn(built: (SyncExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for k in &probes {
        sink ^= map.insert(black_box(tk(k)), black_box(7)).unwrap_or(0);
        sink ^= map.remove(black_box(tk(k))).unwrap_or(0);
        map.insert(black_box(tk(k)), black_box(9));
    }
    core::mem::forget(map);
    black_box(sink)
}

// The single-key update on `SyncExpanseStrMap` (#1194).
// In Stage 1, exercises the closest existing path: `with_exclusive` + `StrExclusive::update`.
// In Stage 2, will exercise optimistic covered `SyncExpanseStrMap::update`.
#[library_benchmark]
#[bench::routes(args = ("routes",), setup = built_sync_strmap)]
fn sync_strmap_update(built: (SyncExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for k in &probes {
        sink ^= map
            .with_exclusive(|tx| tx.update(black_box(tk(k)), |v| v.map(|x| x.wrapping_add(1))))
            .unwrap_or(0);
    }
    core::mem::forget(map);
    black_box(sink)
}

// The conditional publish (compare_exchange) on `SyncExpanseStrMap` (#1194).
// In Stage 1, exercises the closest existing path: optimistic read followed by `with_exclusive` CAS.
// In Stage 2, will exercise optimistic covered `SyncExpanseStrMap::compare_exchange`.
#[library_benchmark]
#[bench::routes(args = ("routes",), setup = built_sync_strmap)]
fn sync_strmap_compare_exchange(built: (SyncExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let rd = map.reader();
    let mut won = 0u64;
    for k in &probes {
        let cur = rd.get(black_box(tk(k)));
        let next = cur.map(|v| v.wrapping_add(1));
        let ok = map.with_exclusive(|tx| {
            let seen = tx.get(black_box(tk(k)));
            if seen == cur {
                match next {
                    Some(v) => {
                        tx.insert(black_box(tk(k)), v);
                    }
                    None => {
                        tx.remove(black_box(tk(k)));
                    }
                }
                true
            } else {
                false
            }
        });
        won += u64::from(ok);
    }
    core::mem::forget(rd);
    core::mem::forget(map);
    black_box(won)
}

// ---- Ascending UUID text keys through the string wrapper (#1162) ---------
//
// The reported workload: canonical lowercase UUIDv4 strings, sorted, inserted
// in order through `SyncExpanseStrMap::insert` on one thread. Ascending order
// makes the engine's optimistic insert fall back to the exclusive path
// repeatedly (linear branches filling one digit at a time, prefix splits),
// and that path used to refold the whole dirty root sub-map on each fallback:
// a per-insert cost that grows with the population. `UUID_POP` is smaller
// than `POP` because the arm is also run against the base commit, where the
// load is quadratic.

/// Population of the ascending-UUID arm.
const UUID_POP: usize = 20_000;

/// `UUID_POP` distinct canonical UUIDv4 strings from a SplitMix64 stream,
/// sorted ascending. NUL-free by construction.
fn uuid_keys_sorted(_dist: &str) -> Vec<Vec<u8>> {
    fn splitmix64(mut z: u64) -> u64 {
        z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    let mut out: Vec<Vec<u8>> = (0..UUID_POP as u64)
        .map(|i| {
            let hi = (splitmix64(i << 1) & 0xFFFF_FFFF_FFFF_0FFF) | 0x4000;
            let lo = (splitmix64((i << 1) | 1) & 0x3FFF_FFFF_FFFF_FFFF) | (1 << 63);
            format!(
                "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
                hi >> 32,
                (hi >> 16) & 0xFFFF,
                hi & 0xFFFF,
                lo >> 48,
                lo & 0xFFFF_FFFF_FFFF
            )
            .into_bytes()
        })
        .collect();
    out.sort();
    out.dedup();
    assert_eq!(out.len(), UUID_POP, "uuid_keys_sorted drew a duplicate");
    out
}

#[library_benchmark]
#[bench::uuid(args = ("uuid",), setup = uuid_keys_sorted)]
fn sync_strmap_insert_sorted(ks: Vec<Vec<u8>>) -> u64 {
    let map = SyncExpanseStrMap::new();
    for (i, k) in ks.iter().enumerate() {
        map.insert(black_box(tk(k)), black_box(i as u64));
    }
    let n = map.len();
    core::mem::forget(map);
    black_box(n)
}

fn built_sync_path_strmap(dist: &str) -> (SyncExpanseStrMap, Vec<Vec<u8>>) {
    let map = SyncExpanseStrMap::new();
    for (i, k) in path_keys(dist).iter().enumerate() {
        map.insert(tk(k), i as u64);
    }
    let prefixes = scan_prefixes();
    (map, prefixes)
}

// Full ascending scan through a shared string map via with_locked (#1143).
// Today's only route for an ordered scan on SyncExpanseStrMap: acquires the writer lock,
// quiesces optimistic writers, and walks the single-threaded StrCursor.
// Baseline for #1143, which `sync_strmap_scan` (the optimistic batch cursor) is
// measured against.
#[library_benchmark]
#[bench::paths(args = ("paths",), setup = built_sync_path_strmap)]
#[bench::paths_dense(args = ("paths_dense",), setup = built_sync_path_strmap)]
fn sync_strmap_scan_locked(built: (SyncExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (map, _) = built;
    let (mut n, mut sink) = (0u64, 0u64);
    map.with_locked(|m| {
        let mut cur = m.cursor();
        while let Some((k, slot)) = cur.next() {
            // SAFETY: as in strmap_cursor_scan.
            sink ^= k.len() as u64 ^ unsafe { slot.as_ptr().read() };
            n += 1;
        }
    });
    assert_eq!(n, POP as u64, "cursor walk lost keys");
    core::mem::forget(map);
    black_box(sink)
}

// Full ascending scan through a shared string map via with_locked, one
// `first` then `next_after` per entry (#1143). The string twin of
// `sync_map_next_after_scan` on today's only ordered route: the writer lock is
// held for the whole walk, and every step is a root descent that allocates
// its result key. The per-element baseline the point ops are predicted
// against; `sync_strmap_scan_locked` is its cursor-walk sibling on the same
// keys.
#[library_benchmark]
#[bench::paths(args = ("paths",), setup = built_sync_path_strmap)]
#[bench::paths_dense(args = ("paths_dense",), setup = built_sync_path_strmap)]
fn sync_strmap_next_after_scan_locked(built: (SyncExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (map, _) = built;
    let (mut n, mut sink) = (0u64, 0u64);
    map.with_locked(|m| {
        let mut at = m.first();
        while let Some((k, slot)) = at {
            // SAFETY: as in sync_strmap_scan_locked.
            sink ^= k.len() as u64 ^ unsafe { slot.as_ptr().read() };
            n += 1;
            at = m.next_after(black_box(tk(&k)));
        }
    });
    assert_eq!(n, POP as u64, "the scan visits every entry once");
    core::mem::forget(map);
    black_box(sink)
}

// Full ascending scan through a shared string map by the validated point ops
// (#1143): one `first` then `next_after` per entry on a `StrReader`, each a
// root descent under the optimistic read protocol that copies its key out.
// The arm `docs/benchmarks/concurrency/METHODOLOGY.md` §33.7.7 names
// `sync_strmap_scan_pointops`; `sync_strmap_scan` stays reserved for the
// batch cursor. Same setup, keys and ops count as `sync_strmap_scan_locked`
// and `sync_strmap_next_after_scan_locked`, its per-element twin under the
// writer lock.
#[library_benchmark]
#[bench::paths(args = ("paths",), setup = built_sync_path_strmap)]
#[bench::paths_dense(args = ("paths_dense",), setup = built_sync_path_strmap)]
fn sync_strmap_scan_pointops(built: (SyncExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (map, _) = built;
    let (mut n, mut sink) = (0u64, 0u64);
    {
        let rd = map.reader();
        let mut at = rd.first();
        while let Some((k, v)) = at {
            sink ^= k.len() as u64 ^ v;
            n += 1;
            at = rd.next_after(black_box(tk(&k)));
        }
    }
    assert_eq!(n, POP as u64, "the scan visits every entry once");
    core::mem::forget(map);
    black_box(sink)
}

// Full ascending scan through a shared string map by the validated batch
// cursor (#1143): `StrReader::cursor`, which copies up to 256 entries and 4 KiB
// of key bytes per optimistic read and resumes by key between batches
// (`docs/benchmarks/concurrency/METHODOLOGY.md` §33.10). The arm §33.5
// registers for P33.2; same setup, keys and ops count as
// `sync_strmap_scan_locked`, its comparator.
#[library_benchmark]
#[bench::paths(args = ("paths",), setup = built_sync_path_strmap)]
#[bench::paths_dense(args = ("paths_dense",), setup = built_sync_path_strmap)]
fn sync_strmap_scan(built: (SyncExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (map, _) = built;
    let (mut n, mut sink) = (0u64, 0u64);
    {
        let rd = map.reader();
        let mut cur = rd.cursor();
        while let Some((k, v)) = cur.next() {
            sink ^= k.len() as u64 ^ v;
            n += 1;
        }
    }
    assert_eq!(n, POP as u64, "the scan visits every entry once");
    core::mem::forget(map);
    black_box(sink)
}

// ---- Short scans through the string batch cursor (#1645) -----------------
//
// A short scan opens a `StrReader::cursor`, calls `advance_to(start)` and
// reads `limit` records: the YCSB workload E shape, limits uniform on
// 1..=100. The cursor's refill copies up to `STR_BATCH_CAP` (256) entries and
// `STR_KEY_ARENA` (4,096 B) of key bytes whatever the caller reads, so with
// the 22-byte keys below a scan's one refill copies min(256, 4096 / 22) = 186
// entries, fewer only when the scan starts within 186 keys of the last one. `sync_strmap_scan` times the full ascending scan, where every
// copied entry is read; this arm is the short-scan shape #1645 asks about.
// Starts are population keys drawn by the file's XorShift, so `advance_to`
// lands on a present key. One thread, no writer, so no attempt restarts.
// Counted per scan (`SHORT_SCANS`): a scan is the unit a refill cap would
// change, and the records it reads are fixed by the setup.

/// Short scans per run of `sync_strmap_short_scan`.
const SHORT_SCANS: usize = 1_000;
/// Records read by the longest short scan (YCSB workload E's maximum).
const SHORT_SCAN_MAX: u64 = 100;

/// 22-byte keys, `user` followed by 18 decimal digits drawn by the file's
/// XorShift: the key length #1645 measured, in the YCSB `user<n>` form.
/// Duplicates dropped in draw order, so the population is exactly `POP`
/// distinct keys. NUL-free by construction.
fn user22_keys() -> Vec<Vec<u8>> {
    let mut rng = XorShift(0x5EED_1645_C0DE_0022);
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::with_capacity(POP);
    while out.len() < POP {
        let k = format!("user{:018}", rng.next() % 1_000_000_000_000_000_000).into_bytes();
        if seen.insert(k.clone()) {
            out.push(k);
        }
    }
    out
}

/// The shared map over `user22_keys`, inserted in draw order, and the scans:
/// `(start, limit)` with `start` a population key and `limit` on
/// `1..=SHORT_SCAN_MAX`. Also returns the records the scans read in total,
/// a scan that starts within `limit` of the last key reading fewer.
fn built_sync_strmap_short_scan(_dist: &str) -> (SyncExpanseStrMap, Vec<(Vec<u8>, u64)>, u64) {
    let ks = user22_keys();
    let map = SyncExpanseStrMap::new();
    for (i, k) in ks.iter().enumerate() {
        map.insert(tk(k), i as u64);
    }
    let mut sorted = ks.clone();
    sorted.sort_unstable();
    let mut rng = XorShift(0x1645_5CA4_0000_0001);
    let mut expected = 0u64;
    let scans = (0..SHORT_SCANS)
        .map(|_| {
            let start = &ks[(rng.next() % POP as u64) as usize];
            let limit = 1 + rng.next() % SHORT_SCAN_MAX;
            let rank = sorted.binary_search(start).expect("a population key") as u64;
            expected += limit.min(POP as u64 - rank);
            (start.clone(), limit)
        })
        .collect();
    (map, scans, expected)
}

#[library_benchmark]
#[bench::user22(args = ("user22",), setup = built_sync_strmap_short_scan)]
fn sync_strmap_short_scan(built: (SyncExpanseStrMap, Vec<(Vec<u8>, u64)>, u64)) -> u64 {
    let (map, scans, expected) = built;
    let (mut n, mut sink) = (0u64, 0u64);
    {
        let rd = map.reader();
        for (start, limit) in &scans {
            let mut cur = rd.cursor();
            if let Some((k, v)) = cur.advance_to(black_box(tk(start))) {
                sink ^= k.len() as u64 ^ v;
            }
            // `advance_to` does not move past the entry it returns, so the
            // first `next` reads the start record.
            for _ in 0..*limit {
                let Some((k, v)) = cur.next() else { break };
                sink ^= k.len() as u64 ^ v;
                n += 1;
            }
        }
    }
    assert_eq!(
        n, expected,
        "every scan reads its limit, or to the last key"
    );
    core::mem::forget(map);
    black_box(sink)
}

// The same scans with the refill capped at the scan's length, the falsifier
// #1645 names: `set_batch_cap(limit)` before `advance_to`. `advance_to`
// does not move past its entry, so the scan reads `limit` entries from the
// start and the one refill holds every one of them. Same setup, ops and assertion as `sync_strmap_short_scan`.
#[library_benchmark]
#[bench::user22(args = ("user22",), setup = built_sync_strmap_short_scan)]
fn sync_strmap_short_scan_capped(built: (SyncExpanseStrMap, Vec<(Vec<u8>, u64)>, u64)) -> u64 {
    let (map, scans, expected) = built;
    let (mut n, mut sink) = (0u64, 0u64);
    {
        let rd = map.reader();
        for (start, limit) in &scans {
            let mut cur = rd.cursor();
            cur.set_batch_cap(*limit as usize);
            if let Some((k, v)) = cur.advance_to(black_box(tk(start))) {
                sink ^= k.len() as u64 ^ v;
            }
            for _ in 0..*limit {
                let Some((k, v)) = cur.next() else { break };
                sink ^= k.len() as u64 ^ v;
                n += 1;
            }
        }
    }
    assert_eq!(
        n, expected,
        "every scan reads its limit, or to the last key"
    );
    core::mem::forget(map);
    black_box(sink)
}

// ---- The string wrapper's memory reading (#1586) -------------------------
//
// `SyncExpanseStrMap::mem_used` took the writer lock and walked every
// `StrNode` shell and suffix leaf until design B (concurrency METHODOLOGY §47),
// which made it a fold over the allocator's per-writer accounting shards, with
// no lock and no walk. This arm counts that read on the two populations the wrapper's write arms
// build: `routes` (`str_keys`, 50k 37-byte keys sharing prefixes, so most
// strings end in terminal chunks below a chain of shells) and `short` (50k
// random 8- to 16-byte keys, most of them a suffix leaf under the root). It is
// what the shard fold costs on those populations. One thread, no writer, so
// the count is exact. Counted per read
// (`MEM_USED_READS`).

/// Reads measured by `sync_strmap_mem_used`. Each one is deterministic,
/// so a few suffice for an exact per-read count.
const MEM_USED_READS: usize = 4;

#[library_benchmark]
#[bench::routes(args = ("routes",), setup = built_sync_strmap)]
#[bench::short(args = ("short",), setup = built_sync_strmap_short)]
fn sync_strmap_mem_used(built: (SyncExpanseStrMap, Vec<Vec<u8>>)) -> u64 {
    let (map, _) = built;
    let first = map.mem_used();
    let mut sink = first as u64;
    for _ in 1..MEM_USED_READS {
        let bytes = black_box(&map).mem_used();
        assert_eq!(bytes, first, "no writer runs, so every read agrees");
        sink ^= bytes as u64;
    }
    assert!(first > 0, "a populated map uses memory");
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::routes(args = ("routes",), setup = str_keys)]
fn sync_bytesmap_insert(ks: Vec<Vec<u8>>) -> u64 {
    let map = SyncExpanseBytesMap::with_hasher(DetHasher::default());
    for (i, k) in ks.iter().enumerate() {
        map.insert(black_box(k), black_box(i as u64));
    }
    let n = map.len();
    core::mem::forget(map);
    black_box(n)
}

#[library_benchmark]
#[bench::routes(args = ("routes",), setup = built_sync_bytesmap)]
fn sync_bytesmap_remove(built: (SyncExpanseBytesMap<DetHasher>, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let mut removed = 0u64;
    for k in &probes {
        removed += u64::from(map.remove(black_box(k)).is_some());
    }
    core::mem::forget(map);
    black_box(removed)
}

// `bytesmap_churn`'s ladder through the wrapper.
#[library_benchmark]
#[bench::routes(args = ("routes",), setup = built_sync_bytesmap)]
fn sync_bytesmap_churn(built: (SyncExpanseBytesMap<DetHasher>, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for k in &probes {
        sink ^= map.insert(black_box(k), black_box(7)).unwrap_or(0);
        sink ^= map.remove(black_box(k)).unwrap_or(0);
        map.insert(black_box(k), black_box(9));
    }
    core::mem::forget(map);
    black_box(sink)
}

#[library_benchmark]
#[bench::routes(args = ("routes",), setup = built_sync_bytesmap)]
fn sync_bytesmap_get(built: (SyncExpanseBytesMap<DetHasher>, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let rd = map.reader();
    let mut sink = 0u64;
    for k in &probes {
        sink ^= rd.get(black_box(k)).unwrap_or(0);
    }
    // Both leaked — see `sync_map_get`.
    core::mem::forget(rd);
    core::mem::forget(map);
    black_box(sink)
}

// `bytesmap_overwrite` through the wrapper.
#[library_benchmark]
#[bench::routes(args = ("routes",), setup = built_sync_bytesmap)]
fn sync_bytesmap_overwrite(built: (SyncExpanseBytesMap<DetHasher>, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for k in &probes {
        sink ^= map.insert(black_box(k), black_box(7)).unwrap_or(0);
    }
    core::mem::forget(map);
    black_box(sink)
}

// The single-key update on `SyncExpanseBytesMap` (#1194).
// In Stage 1, exercises the closest existing path: `with_exclusive` + `BytesExclusive::update`.
// In Stage 2, will exercise optimistic covered `SyncExpanseBytesMap::update`.
#[library_benchmark]
#[bench::routes(args = ("routes",), setup = built_sync_bytesmap_rmw)]
fn sync_bytesmap_update(built: (SyncExpanseBytesMap<RmwDetHasher>, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for k in &probes {
        sink ^= map
            .with_exclusive(|tx| tx.update(black_box(k), |v| v.map(|x| x.wrapping_add(1))))
            .unwrap_or(0);
    }
    core::mem::forget(map);
    black_box(sink)
}

// The conditional publish (compare_exchange) on `SyncExpanseBytesMap` (#1194).
// In Stage 1, exercises the closest existing path: optimistic read followed by `with_exclusive` CAS.
// In Stage 2, will exercise optimistic covered `SyncExpanseBytesMap::compare_exchange`.
#[library_benchmark]
#[bench::routes(args = ("routes",), setup = built_sync_bytesmap_rmw)]
fn sync_bytesmap_compare_exchange(built: (SyncExpanseBytesMap<RmwDetHasher>, Vec<Vec<u8>>)) -> u64 {
    let (map, probes) = built;
    let rd = map.reader();
    let mut won = 0u64;
    for k in &probes {
        let cur = rd.get(black_box(k));
        let next = cur.map(|v| v.wrapping_add(1));
        let ok = map.with_exclusive(|tx| {
            let seen = tx.get(black_box(k));
            if seen == cur {
                match next {
                    Some(v) => {
                        tx.insert(black_box(k), v);
                    }
                    None => {
                        tx.remove(black_box(k));
                    }
                }
                true
            } else {
                false
            }
        });
        won += u64::from(ok);
    }
    core::mem::forget(rd);
    core::mem::forget(map);
    black_box(won)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = keys)]
fn sync_blobmap_insert(ks: Vec<u64>) -> u64 {
    let map = SyncExpanseBlobMap::new();
    for &k in &ks {
        map.insert(
            black_box(k),
            black_box(&blob_payload(k)),
            black_box(blob_meta(k)),
        )
        .expect("blob insert");
    }
    let n = map.with_locked(|m| m.len());
    core::mem::forget(map);
    black_box(n)
}

#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_blobmap)]
fn sync_blobmap_remove(built: (SyncExpanseBlobMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    let mut removed = 0u64;
    for &k in &probes {
        removed += u64::from(map.remove(black_box(k)));
    }
    core::mem::forget(map);
    black_box(removed)
}

// `sync_blobmap_remove` with every probe absent (#1280): the removal miss
// path, which the all-hit arm above never takes.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_blobmap_misses)]
fn sync_blobmap_remove_miss(built: (SyncExpanseBlobMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    let mut removed = 0u64;
    for &k in &probes {
        removed += u64::from(map.remove(black_box(k)));
    }
    core::mem::forget(map);
    black_box(removed)
}

// Same-key replace (a new arena payload, the old one recorded as garbage),
// remove, reinsert: the blob wrapper's mutation ladder.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_blobmap)]
fn sync_blobmap_churn(built: (SyncExpanseBlobMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    let mut sink = 0u64;
    for &k in &probes {
        map.insert(
            black_box(k),
            black_box(&blob_payload(!k)),
            black_box(blob_meta(!k)),
        )
        .expect("blob replace");
        sink ^= u64::from(map.remove(black_box(k)));
        map.insert(
            black_box(k),
            black_box(&blob_payload(k)),
            black_box(blob_meta(k)),
        )
        .expect("blob reinsert");
    }
    core::mem::forget(map);
    black_box(sink)
}

// `blobmap_get` through the wrapper's zero-copy read: one pin per probe, as
// the other readers' `get` takes, then the validated walk and a borrow of the
// epoch-pinned arena bytes. `BlobReader::get` is not used: it copies the
// payload into a fresh `Vec`, and the arm would count the allocator.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_blobmap)]
fn sync_blobmap_get(built: (SyncExpanseBlobMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    let mut rd = map.reader();
    let mut sink = 0u64;
    for &k in &probes {
        let guard = rd.pin();
        if let Some((view, meta)) = guard.get(black_box(k)) {
            let bytes = view.as_bytes();
            sink ^= u64::from(meta)
                ^ bytes.len() as u64
                ^ u64::from(bytes.first().copied().unwrap_or(0));
        }
    }
    // Both leaked — see `sync_map_get`.
    core::mem::forget(rd);
    core::mem::forget(map);
    black_box(sink)
}

// `sync_blobmap_get` through the caller-buffer read (#1194): one pin per
// probe, the same validated walk, and the payload copied into a stack buffer
// under the pin. No allocation: the buffer is the 16 bytes every payload of
// `built_sync_blobmap` has, so no probe is refused: the count of hits is
// asserted after the loop, since a refused or absent probe would otherwise
// leave the arm measuring a shorter path unnoticed. The owned and detached
// readers expand the same macro as `BlobReader::get_into`.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_blobmap)]
fn sync_blobmap_get_into(built: (SyncExpanseBlobMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    let mut rd = map.reader();
    let mut buf = [0u8; 16];
    let mut sink = 0u64;
    let mut hits = 0usize;
    for &k in &probes {
        if let Ok(Some((len, meta))) = rd.get_into(black_box(k), black_box(&mut buf)) {
            sink ^= u64::from(meta) ^ len as u64 ^ u64::from(buf[0]);
            hits += 1;
        }
    }
    assert_eq!(
        hits,
        probes.len(),
        "every probe is a present key whose payload fits the buffer"
    );
    // Both leaked — see `sync_map_get`.
    core::mem::forget(rd);
    core::mem::forget(map);
    black_box(sink)
}

// `blobmap_overwrite` through the wrapper.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_blobmap)]
fn sync_blobmap_overwrite(built: (SyncExpanseBlobMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    for &k in &probes {
        map.insert(
            black_box(k),
            black_box(&blob_payload(!k)),
            black_box(blob_meta(!k)),
        )
        .expect("blob replace");
    }
    let n = map.with_locked(|m| m.len());
    core::mem::forget(map);
    black_box(n)
}

// The conditional publish (compare_exchange) on `SyncExpanseBlobMap` (#1194).
// In Stage 1, exercises the closest existing path: optimistic read of payload and
// metadata followed by `insert`. In Stage 2, will exercise `SyncExpanseBlobMap::compare_exchange`.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_blobmap)]
fn sync_blobmap_compare_exchange(built: (SyncExpanseBlobMap, Vec<u64>)) -> u64 {
    let (map, probes) = built;
    let mut rd = map.reader();
    let mut won = 0u64;
    for &k in &probes {
        let guard = rd.pin();
        let cur = guard.get(black_box(k));
        let expected_meta = blob_meta(k);
        let expected_data = blob_payload(k);
        let matches = match cur {
            Some((data, meta)) => meta == expected_meta && data.as_ref() == expected_data,
            None => false,
        };
        drop(guard);
        if matches {
            let next_payload = blob_payload(!k);
            let next_meta = blob_meta(!k);
            won += u64::from(
                map.insert(black_box(k), black_box(&next_payload), black_box(next_meta))
                    .is_ok(),
            );
        }
    }
    core::mem::forget(rd);
    core::mem::forget(map);
    black_box(won)
}

// `blobmap_compact` through the wrapper: the exclusive section, the writers'
// arena fold, and the old chunk set retired to the epoch collector.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_blobmap_garbage)]
fn sync_blobmap_compact(map: SyncExpanseBlobMap) -> u64 {
    let stats = black_box(&map).compact().expect("blob compact");
    core::mem::forget(map);
    black_box(stats.live_records_moved as u64)
}

/// Setup for `sync_blobmap_insert_reclaiming`: `built_blobmap_reclaiming`'s
/// concurrent twin.
fn built_sync_blobmap_reclaiming(_dist: &str) -> (SyncExpanseBlobMap, u32) {
    let map = SyncExpanseBlobMap::with_chunk_size_and_max_capacity(4096, 16 * 1024);
    for k in 0..RECLAIMING_KEYS {
        map.insert(k, &[k as u8; 128], 1).expect("prefill");
    }
    for i in 0..100u64 {
        let k = i % RECLAIMING_KEYS;
        let data = [(i % 251) as u8; 128];
        let _ = map.insert(k, &data, 1);
    }
    let g0 = map.with_locked(|t| t.arena().generation());
    (map, g0)
}

// `blobmap_insert_reclaiming` through the concurrent wrapper (#1320): 1,000
// inserts into an arena at the capacity ceiling triggering exactly 10 reclaims.
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_blobmap_reclaiming)]
fn sync_blobmap_insert_reclaiming(input: (SyncExpanseBlobMap, u32)) -> u64 {
    let (map, g0) = input;
    for i in 0..RECLAIMING_INSERTS {
        let k = i % RECLAIMING_KEYS;
        let data = [((i + 17) % 251) as u8; 128];
        map.insert(black_box(k), black_box(&data), black_box(1))
            .expect("sync reclaiming insert");
    }
    let reclaims = map.with_locked(|t| t.arena().generation()) - g0;
    assert_eq!(
        reclaims, RECLAIMING_EXPECTED_COMPACTIONS,
        "expected exactly 10 reclaims triggered"
    );
    let n = map.len();
    // Leaked like every other arm's map, so its drop is not measured.
    core::mem::forget(map);
    black_box(n)
}

/// The write paths' epoch-advance interval (`sync::ADVANCE_EVERY`,
/// crate-private; `tests/test_blob_chunk_free_attribution.rs` carries the
/// same copy). With no reader pinned, a retired block is freed by the second
/// advance after its retirement, so within two intervals of the operation
/// that retired it.
const RECLAIM_FREE_ADVANCE_EVERY: u64 = 32;
/// Inserts measured by `sync_blobmap_reclaim_free`: two advance intervals
/// and one, so the advance that frees the retired chunk set lands inside the
/// measured region whatever the countdown's phase.
const RECLAIM_FREE_INSERTS: u64 = 2 * RECLAIM_FREE_ADVANCE_EVERY + 1;
/// Arena chunks the compaction in `built_sync_blobmap_reclaim_free` retires
/// at least: the `reclaim_stall` cap's chunk count, at the smallest chunk.
const RECLAIM_FREE_CHUNKS: usize = 512;
/// The smallest arena chunk (`BlobArena::new` clamps to it).
const RECLAIM_FREE_CHUNK: usize = 4096;

/// Setup for `sync_blobmap_reclaim_free`: an arena of more than
/// `RECLAIM_FREE_CHUNKS` 4 KiB chunks, 63 of every 64 records removed, then
/// compacted, so its old chunk set and chunk table sit retired in the epoch
/// collector. Returns the map, the next free key and `mem_held` before the
/// measured inserts.
fn built_sync_blobmap_reclaim_free(_dist: &str) -> (SyncExpanseBlobMap, u64, usize) {
    let map = SyncExpanseBlobMap::with_chunk_size(RECLAIM_FREE_CHUNK);
    let payload = [0xA5u8; 128];
    let mut key = 0u64;
    while map.with_locked(|m| m.arena().chunks().len()) <= RECLAIM_FREE_CHUNKS {
        map.insert(key, &payload, 1).expect("prefill");
        key += 1;
    }
    for k in 0..key {
        if k % 64 != 0 {
            assert!(map.remove(k), "prefilled key present");
        }
    }
    let stats = map.compact().expect("blob compact");
    assert!(stats.chunks_before > RECLAIM_FREE_CHUNKS);
    let held = map.mem_held();
    (map, key, held)
}

// The free of a compaction's retired chunk set (#1481): the compaction runs
// in setup; the 65 plain inserts measured here reach the epoch advance that
// frees the more than 512 retired 4 KiB chunks and their chunk table, today in
// one `Collector::try_advance` call. Counted per insert (65). The closing
// `mem_held` read confirms that at least half the set's bytes left the
// collector inside the region (chunks the inserts open offset some of it).
#[library_benchmark]
#[bench::random(args = ("random",), setup = built_sync_blobmap_reclaim_free)]
fn sync_blobmap_reclaim_free(input: (SyncExpanseBlobMap, u64, usize)) -> u64 {
    let (map, first, held_before) = input;
    let payload = [0x5Au8; 128];
    for k in first..first + RECLAIM_FREE_INSERTS {
        map.insert(black_box(k), black_box(&payload), black_box(1))
            .expect("plain insert");
    }
    let held_after = map.mem_held();
    assert!(
        held_after + RECLAIM_FREE_CHUNKS * RECLAIM_FREE_CHUNK / 2 <= held_before,
        "the retired chunk set was not freed inside the measured region \
         ({held_before} B held before, {held_after} B after)"
    );
    let n = map.len();
    // Leaked like every other arm's map, so its drop is not measured.
    core::mem::forget(map);
    black_box(n)
}

/// Callgrind simulator settings for this harness.
///
/// **`--cache-sim=yes` is stated here, not inherited.** iai-callgrind's runner
/// already defaults it on (`iai-callgrind-runner` `defaults::CACHE_SIM = true`),
/// which is why the L1/LL/RAM hit counts `scripts/perf_report.py` renders have
/// been in every PR comment all along. Passing it explicitly changes no number
/// and costs nothing; it makes the harness say which instrument it uses instead
/// of depending on a dependency default that a version bump could flip.
///
/// The simulated cache is fixed by the runner and is **not this machine's**:
/// I1 and D1 are 32 KiB 8-way, LL is 8 MiB 16-way, 64-byte lines. Fixed sizes
/// are what make the counts comparable across hosts, and they are also why a
/// question about a real last-level cache — where the L3 cliff sits on the
/// reference host, for instance — cannot be answered here. That needs hardware
/// counters (`scripts/perf_counters.py`).
///
/// **`--branch-sim=yes` is opt-in through `EXPANSE_BRANCH_SIM=1`.** It has no
/// runner default, and it adds a branch-predictor simulation on top of
/// callgrind's own slowdown, so the regression pass — gated on instructions
/// retired, needing no branch column — leaves it off and measures exactly what
/// it measured before. Instruction counts are unaffected either way.
///
/// An unrecognised value is fatal rather than ignored. A mistyped
/// `EXPANSE_BRANCH_SIM=yes` that quietly produced a run with no branch columns
/// would be a run published as a misprediction measurement that never simulated
/// a predictor (`AGENTS.md` section 8.1).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn bench_config() -> LibraryBenchmarkConfig {
    let mut config = LibraryBenchmarkConfig::default();
    let mut args = vec!["--cache-sim=yes"];
    let requested = match std::env::var("EXPANSE_BRANCH_SIM") {
        Ok(v) => v,
        Err(std::env::VarError::NotPresent) => String::new(),
        Err(e) => panic!("EXPANSE_BRANCH_SIM is set but unreadable: {e}"),
    };
    match requested.as_str() {
        "" | "0" => {}
        "1" => args.push("--branch-sim=yes"),
        other => panic!(
            "EXPANSE_BRANCH_SIM={other} is not a recognised value: use 1 to add the \
             branch-predictor simulation, or 0 / unset to leave it off"
        ),
    }
    config.tool(Callgrind::with_args(args));
    config
}

library_benchmark_group!(
    name = cost;
    benchmarks =
        map_insert,
        set_insert,
        map_ins_slot,
        map_small_tree,
        map_get,
        map_get_slot_ptr,
        set_contains,
        map_get_batch,
        set_contains_batch,
        map_churn,
        map_remove,
        map_remove_revgen,
        set_remove,
        map_oscillate,
        set_oscillate,
        map_refill,
        set_refill,
        map_clear_refill,
        set_clear_refill,
        set_remove_partial,
        map_remove_partial,
        set_rebuild_drained,
        map_rebuild_drained,
        set_compact_drained,
        map_compact_drained,
        sync_set_compact_drained,
        sync_map_compact_drained,
        sync_set_compact_baseline,
        sync_map_compact_baseline,
        set32_rebuild_drained,
        map32_rebuild_drained,
        set32_compact_drained,
        map32_compact_drained,
        set_shrink_drained,
        map_shrink_drained,
        map_regrow_after_shrink,
        map_from_sorted_iter,
        map_collect,
        set32_from_sorted_iter,
        set32_insert_sorted,
        map32_from_sorted_iter,
        map32_insert_sorted,
        set_subtree_boundary_oscillate,
        set_subtree_split,
        set_subtree_split_control,
        set_subtree_condense,
        set_subtree_condense_control,
        map_iterate,
        set_iterate,
        map_iterate_batched,
        set_iterate_batched,
        set_or_count,
        set_or_count_batched,
        map_clone,
        set_clone,
        map_nav,
        map_prev,
        set_nav,
        set_prev,
        map_cursor_scan,
        map_range_cursor_scan,
        map_count_below,
        set_count_below,
        map_count_range,
        set_count_range,
        set32_insert,
        map32_insert,
        map32_get,
        map32_iterate,
        map32_nav,
        map32_prev,
        map32_range,
        map32_for_each_range,
        set32_iterate,
        set32_range,
        set32_cursor_advance_stateless,
        set32_cursor_advance,
        map32_cursor_advance_stateless,
        map32_cursor_advance,
        map32_remove,
        set32_remove,
        sync32_map_write,
        sync32_map_get,
        blobmap32_scan,
        strmap_insert,
        strmap_insert_plain,
        strmap_get,
        strmap_churn,
        strmap_oscillate,
        strmap_refill,
        strmap_clear_refill,
        strmap_refill_small,
        strmap_prefix_scan,
        strmap_prefix_bounded,
        strmap_prefix_seek,
        strmap_cursor_scan,
        strmap_transcode_insert,
        strmap_transcode_get,
        strmap_transcode_cursor,
        ordered_bytesmap_insert,
        ordered_bytesmap_get,
        ordered_bytesmap_cursor,
        ordered_bytesmap_cursor_into,
        strmap_raw_insert,
        strmap_raw_get,
        strmap_raw_cursor,
        domain_dict_insert,
        domain_dict_get,
        bytesmap_insert,
        bytesmap_get,
        bytesmap_fixed8_insert,
        bytesmap_fixed8_get,
        bytesmap_fixed8_remove,
        short_bytesmap_insert,
        short_bytesmap_get,
        short_bytesmap_remove,
        bytesmap_churn,
        sync_map_insert,
        sync_set_insert,
        sync_map_get,
        sync_map_prev_locked,
        sync_map_prev,
        sync_map_next_after_scan,
        sync_map_scan,
        sync_set_prev_locked,
        sync_set_next_after_scan_locked,
        sync_set_prev,
        sync_set_next_after_scan,
        sync_map_count_locked,
        sync_map_write_twin,
        sync_map_count_after_write,
        sync_set_contains,
        sync_map_churn,
        sync_map_remove,
        sync_map_compare_exchange,
        sync_map_update,
        sync_set_churn,
        sync_set_remove,
        sync_map_drain_floor,
        sync_set_drain_floor,
        sync_map_branchu_band,
        strmap_get_short,
        sync_strmap_get_short,
        dnsmap_get,
        dnsmap_closest_encloser,
        dnsmap_predecessor,
        dnsmap_predecessor_name,
        sync_strmap_insert_short,
        sync_strmap_churn_short,
        sync_strmap_insert,
        sync_strmap_remove,
        sync_strmap_churn,
        sync_strmap_update,
        sync_strmap_compare_exchange,
        sync_strmap_insert_sorted,
        sync_strmap_scan_locked,
        sync_strmap_next_after_scan_locked,
        sync_strmap_scan_pointops,
        sync_strmap_scan,
        sync_strmap_short_scan,
        sync_strmap_short_scan_capped,
        sync_strmap_mem_used,
        sync_bytesmap_insert,
        sync_bytesmap_remove,
        sync_bytesmap_churn,
        sync_blobmap_insert,
        sync_blobmap_remove,
        sync_blobmap_remove_miss,
        sync_blobmap_churn,
        bytesmap_remove,
        bytesmap_overwrite,
        blobmap_insert,
        blobmap_insert_inline,
        blobmap_get,
        blobmap_remove,
        blobmap_overwrite,
        blobmap_churn,
        blobmap_compact,
        blobmap_insert_reclaiming,
        sync_bytesmap_get,
        sync_bytesmap_overwrite,
        sync_bytesmap_update,
        sync_bytesmap_compare_exchange,
        sync_blobmap_get,
        sync_blobmap_get_into,
        sync_blobmap_overwrite,
        sync_blobmap_compare_exchange,
        sync_blobmap_compact,
        sync_blobmap_insert_reclaiming,
        sync_blobmap_reclaim_free
);

library_benchmark_group!(
    name = range_cost;
    benchmarks =
        map_range,
        set_range
);

#[cfg(target_os = "linux")]
main!(config = bench_config(); library_benchmark_groups = cost, range_cost);

#[cfg(not(target_os = "linux"))]
fn main() {
    println!("iai-callgrind instruction benchmarks run on Linux only.");
}
