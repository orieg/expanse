//! Dependent node visits per probe, counted on the **real** lookup descent,
//! for the lookup arms of `benches/instructions.rs` (Refs #1249).
//!
//! Needs the `descent-visits` feature, which compiles per-thread counters into
//! `get` and `contains`; the default build has none. For every probe it also
//! runs the validator walker (`probe_visits`) and exits non-zero if the two
//! records disagree, so a printed table is also a walker-drift check over the
//! arm's whole probe set.
//!
//! # Diagnostic disclosure
//!
//! **NOT A GATE.** Visits per probe stand in for the length of a probe's chain
//! of dependent loads. There is no evidence yet that the figure predicts wall
//! clock; it is not citable until compared with measured latency across the
//! `map_get` distributions on the reference host (#1249).
//!
//! # Usage
//!
//! ```bash
//! cargo run --release -p expanse-trie --features descent-visits --example descent_visits
//! cargo run --release -p expanse-trie --features descent-visits --example descent_visits -- --quick
//! ```
//!
//! `--quick` skips `sm_1m` (a 1,000,000-draw build).
//!
//! The populations and probe orders are copies of `instructions.rs`'s
//! `keys`, `built_map`, `built_set` and `built_sm_map`; a change there needs
//! the same change here.
//!
//! # Workload shape
//!
//! | Property | Value |
//! |---|---|
//! | `workload_id` | `example_descent_visits` |
//! | `group` | 5 |
//! | `population` | 8 arms: `map_get` × {`sequential`, `random`, `clustered`, `dense_leaf`, `linear_leaf`, `sm_10k`, `sm_1m`} and `set_contains/random`; 50,000 keys per distribution as in `instructions.rs`; `sm_10k` / `sm_1m` keep the distinct keys of 10,000 / 1,000,000 draws |
//! | `insertion_order` | generator — `instructions.rs`'s build order |
//! | `probes_and_reuse` | the arm's own probe list: 50,000 shuffled present keys, or for `sm_*` the draws again in order then as many fresh draws |
//! | `hit_rate` | 100%; `sm_*` 50% |
//! | `miss_gen_method` | `sm_*`: fresh draws from the `(x, y)` generator rejected on membership, as in `instructions.rs` |
//! | `value_dereference` | every probe's value or membership is compared with the walker's |
//! | `measured_region` | n/a — counts, no timing |
//! | `arm_symmetry` | n/a — one engine; the walker is a cross-check, not a competitor |
//! | `statistics` | exact deterministic counts (means per probe, hit and miss split) |
//! | `verdict` | **PENDING**: diagnostic for #1249; not a gate and not citable until compared with reference-host wall clock |

use expanse_trie::descent_visits::{self, DescentVisits};
use expanse_trie::map::ExpanseMap;
use expanse_trie::set::ExpanseSet;
use std::process::ExitCode;

#[path = "../benches/workload_common/mod.rs"]
mod workload_common;
use workload_common::XorShift;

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
        "dense_leaf" => {
            for _ in 0..(POP / 32) {
                let prefix = rng.next() & !0xFF;
                for j in 0..32 {
                    out.push(prefix | (j as u64));
                }
            }
        }
        "linear_leaf" => {
            for _ in 0..(POP / 15) {
                let prefix = rng.next() & !0xFF;
                for j in 0..15 {
                    out.push(prefix | (j as u64));
                }
            }
        }
        other => panic!("unknown distribution {other}"),
    }
    out
}

fn shuffled(mut probes: Vec<u64>) -> Vec<u64> {
    let mut rng = XorShift(0x9E37_79B9);
    for i in (1..probes.len()).rev() {
        probes.swap(i, (rng.next() % (i as u64 + 1)) as usize);
    }
    probes
}

fn built_map(dist: &str) -> (ExpanseMap, Vec<u64>) {
    let ks = keys(dist);
    let mut map = ExpanseMap::new();
    for &k in &ks {
        map.insert(k, !k);
    }
    (map, shuffled(ks))
}

fn built_set(dist: &str) -> (ExpanseSet, Vec<u64>) {
    let ks = keys(dist);
    let mut set = ExpanseSet::new();
    for &k in &ks {
        set.insert(k);
    }
    (set, shuffled(ks))
}

fn sm_shape(dist: &str) -> (usize, u64) {
    match dist {
        "sm_10k" => (10_000, 500),
        "sm_1m" => (1_000_000, 100_000),
        other => panic!("not an sm_* distribution: {other}"),
    }
}

fn sm_key(rng: &mut XorShift, size: u64) -> u64 {
    let x = rng.next() % size;
    let y = rng.next() % size;
    (x << 32) | y
}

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

/// Per-class sums over an arm's probes.
#[derive(Default)]
struct Sums {
    n: u64,
    v: DescentVisits,
    min: u64,
    max: u64,
}

impl Sums {
    fn add(&mut self, d: DescentVisits) {
        let t = d.total();
        if self.n == 0 {
            self.min = t;
        }
        self.min = self.min.min(t);
        self.max = self.max.max(t);
        self.n += 1;
        self.v.edges_followed += d.edges_followed;
        self.v.branch_b_subarrays += d.branch_b_subarrays;
        self.v.leaf_loads += d.leaf_loads;
    }

    fn row(&self, arm: &str, class: &str) {
        if self.n == 0 {
            return;
        }
        let n = self.n as f64;
        println!(
            "{arm:<24} {class:<5} {:>9} {:>8.3} {:>8.3} {:>8.3} {:>8.3} {:>4}..{:<4}",
            self.n,
            self.v.total() as f64 / n,
            self.v.edges_followed as f64 / n,
            self.v.branch_b_subarrays as f64 / n,
            self.v.leaf_loads as f64 / n,
            self.min,
            self.max,
        );
    }
}

fn walker_tuple(v: expanse_trie::validate::ProbeVisits) -> DescentVisits {
    DescentVisits {
        edges_followed: v.edges_followed as u64,
        branch_b_subarrays: v.branch_b_subarrays as u64,
        leaf_loads: v.leaf_loads as u64,
    }
}

/// Probes `map` in `probes` order through `get`; returns the number of probes
/// on which the real descent and the walker disagree.
fn map_arm(arm: &str, map: &ExpanseMap, probes: &[u64]) -> usize {
    let (mut hit, mut miss) = (Sums::default(), Sums::default());
    let mut disagree = 0;
    for &k in probes {
        // The walker flushes the insert path cursor; run it first so `get`
        // sees the same tree.
        let w = map.probe_visits(k);
        let (got, real) = descent_visits::measure(|| map.get(k));
        if real != walker_tuple(w) || got != w.value {
            disagree += 1;
        }
        let class = if got.is_some() { &mut hit } else { &mut miss };
        class.add(real);
    }
    hit.row(arm, "hit");
    miss.row(arm, "miss");
    disagree
}

fn set_arm(arm: &str, set: &ExpanseSet, probes: &[u64]) -> usize {
    let (mut hit, mut miss) = (Sums::default(), Sums::default());
    let mut disagree = 0;
    for &k in probes {
        let w = set.probe_visits(k);
        let (got, real) = descent_visits::measure(|| set.contains(k));
        if real != walker_tuple(w) || got != w.found {
            disagree += 1;
        }
        let class = if got { &mut hit } else { &mut miss };
        class.add(real);
    }
    hit.row(arm, "hit");
    miss.row(arm, "miss");
    disagree
}

fn main() -> ExitCode {
    let quick = std::env::args().any(|a| a == "--quick");
    println!("Dependent node visits per probe on the real descent (Refs #1249).");
    println!(
        "Diagnostic only: not a gate, not citable until compared with reference-host wall clock."
    );
    println!();
    println!(
        "{:<24} {:<5} {:>9} {:>8} {:>8} {:>8} {:>8} {:>10}",
        "arm", "class", "probes", "total", "edges", "bb_sub", "leaf", "min..max"
    );

    let mut disagree = 0;
    for dist in [
        "sequential",
        "random",
        "clustered",
        "dense_leaf",
        "linear_leaf",
    ] {
        let (map, probes) = built_map(dist);
        disagree += map_arm(&format!("map_get/{dist}"), &map, &probes);
    }
    for dist in ["sm_10k", "sm_1m"] {
        if quick && dist == "sm_1m" {
            println!("map_get/sm_1m             skipped (--quick)");
            continue;
        }
        let (map, probes) = built_sm_map(dist);
        disagree += map_arm(&format!("map_get/{dist}"), &map, &probes);
    }
    let (set, probes) = built_set("random");
    disagree += set_arm("set_contains/random", &set, &probes);

    println!();
    if disagree > 0 {
        eprintln!("FAIL: the real descent and the walker disagree on {disagree} probe(s)");
        return ExitCode::FAILURE;
    }
    println!("walker cross-check: every probe agreed with the real descent");
    ExitCode::SUCCESS
}
