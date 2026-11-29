//! DNS-shaped keys: exact lookup, 50% hit, against Knot DNS's qp-trie.
//!
//! `docs/benchmarks/dns_names/METHODOLOGY.md` amendment A3. The loop, names,
//! probe classes and Rust arms of `crates/expanse/benches/dns_get.rs`, with
//! `knot_qp` (Knot DNS's `trie_get_try`, called through the C ABI) in place
//! of `btreemap`. The two miss classes are separate rows, never averaged.
//!
//! Built with the crate's `bind` feature (amendment A4) the binary also times
//! BIND 9's qp-trie: `bind_qp` (`dns_qp_getname`, which converts the name to a
//! trie key on every call) and `bind_qp_keyed` (`dns_qp_getkey`, the key
//! computed outside the window), and amendment A5's `expanse_dns`:
//! `ExpanseDnsMap::get` on the wire name, which parses the name and writes
//! its stored key inside the window.
//!
//! One process times one round (`--round K`): every arm once, arm order
//! rotated by `K`. The suite runner starts one process per round.
//!
//! # Workload shape
//!
//! | Property | Value |
//! |---|---|
//! | `workload_id` | `dns_c_get` |
//! | `group` | 7 |
//! | `population` | 1k, 10k, 100k and 1M synthetic names (`dns_common::World`, the generator of `scripts/dns_name_bounds.py`); 1k and 10k under `--quick` |
//! | `insertion_order` | both: `sorted` is ascending key order, `shuffled` a Fisher–Yates permutation from the suite PRNG; one row per order |
//! | `probes_and_reuse` | N/2 present names (a uniformly drawn half) with N/2 absent names of one miss class, in a fixed permutation; repetitions calibrated to the 20 ms `MIN_WINDOW` |
//! | `hit_rate` | 50% hit / 50% miss, per miss class |
//! | `miss_gen_method` | `miss_new_sld`: the continuation of the population's generator stream, whose second-level names the population does not hold. `miss_under_sld`: a generator-rule label in front of a uniformly drawn present two-label name, rejected on membership |
//! | `value_dereference` | `black_box` of the returned value or 0 |
//! | `measured_region` | Probe passes only; name generation, key encoding, builds, validation and drops are outside the window; one discarded warm-up pass per arm |
//! | `arm_symmetry` | Identical names, values, build order and probe order on every arm, `u64` payload on all five; `knot_qp` and `qp_trie` read `key_nul`, and `knot_qp` copies its keys as `qp_trie` owns them; `knot_qp` is reached through one C call per lookup with no cross-language inlining, where a Rust arm's lookup may be inlined; `expanse_direct` and `expanse_ordered_pre_encoded` as in `dns_get`; with the `bind` feature, `bind_qp` and `bind_qp_keyed` read the same names as prepared `dns_name_t`s or as precomputed trie keys, through two calls per lookup, from a trie that holds no key bytes and keeps one name record per leaf, and `expanse_dns` reads the same names in wire form and converts each to its stored key inside the window, where `knot_qp` is handed its key and `bind_qp` a prepared `dns_name_t`; all arms built before any is timed, the BIND trie last; every timed pass reads its probes from one contiguous buffer (`Block`, amendment A6), as the BIND arms read their names from one shared block |
//! | `statistics` | One round per process, arm order rotated by the round; `run_all.py` runs 12 processes and publishes the geometric mean of the per-round ratio of each arm to `knot_qp` with a BCa 95% interval on the per-round log ratios |
//! | `verdict` | **PASS** `[verified: CODE READ]`: clean timed region, same-generator misses rejected on membership, both insertion orders, every arm's hits and value sum checked before timing. |

#[cfg(feature = "bind")]
use expanse_dns_bench::bind::{BindNames, build_bind, population_wires};
use expanse_dns_bench::dns_common::{
    Arm, ORDERS, World, assert_nul_free, build_direct, build_ordered, build_qp, cli,
    emit_with_twins, nul_free, time_round,
};
use expanse_dns_bench::{Block, TWINS, build_knot};
#[cfg(feature = "bind")]
use expanse_dns_bench::{build_dns, wire_from_key_nul};
use expanse_trie::domain::escape_encode;
use serde_json::json;
use std::hint::black_box;
use std::time::{Duration, Instant};

/// One timed pass: `reps` repetitions of a lookup of every probe.
#[inline(never)]
fn pass_get<F: Fn(&[u8]) -> Option<u64>>(probes: &Block, reps: usize, get: F) -> Duration {
    let start = Instant::now();
    for _ in 0..reps {
        for k in probes.iter() {
            black_box(get(black_box(k)).unwrap_or(0));
        }
    }
    start.elapsed()
}

/// [`pass_get`] for an arm whose probes are addressed by position.
#[cfg(feature = "bind")]
#[inline(never)]
fn pass_idx<F: Fn(usize) -> Option<u64>>(n: usize, reps: usize, get: F) -> Duration {
    let start = Instant::now();
    for _ in 0..reps {
        for i in 0..n {
            black_box(get(black_box(i)).unwrap_or(0));
        }
    }
    start.elapsed()
}

/// [`census`] by position.
#[cfg(feature = "bind")]
fn census_idx<F: Fn(usize) -> Option<u64>>(n: usize, get: F) -> (usize, u64) {
    (0..n).fold((0, 0u64), |(h, s), i| match get(i) {
        Some(v) => (h + 1, s.wrapping_add(v)),
        None => (h, s),
    })
}

/// Hits and the sum of the values found, for the cross-arm check.
fn census<F: Fn(&[u8]) -> Option<u64>>(probes: &[Vec<u8>], get: F) -> (usize, u64) {
    probes.iter().fold((0, 0u64), |(h, s), k| match get(k) {
        Some(v) => (h + 1, s.wrapping_add(v)),
        None => (h, s),
    })
}

fn main() {
    let cli = cli();
    let mut cells = Vec::new();
    for &n in &cli.pops {
        let w = World::new(n);
        #[cfg(feature = "bind")]
        let wires = population_wires(&w);
        for order in ORDERS {
            let build = w.build_order(order);
            // Every arm is built before any is timed, in the round's order.
            let mut ordered = None;
            let mut direct = None;
            let mut qp = None;
            let mut knot = None;
            for i in 0..4 {
                match (cli.round + i) % 4 {
                    0 => ordered = Some(build_ordered(&w, &build)),
                    1 => direct = Some(build_direct(&w, &build)),
                    2 => qp = Some(build_qp(&w, &build)),
                    _ => knot = Some(build_knot(&w, &build)),
                }
            }
            let (ordered, direct) = (ordered.expect("built"), direct.expect("built"));
            let (qp, knot) = (qp.expect("built"), knot.expect("built"));
            #[cfg(feature = "bind")]
            let bind = build_bind(&w, &wires, &build);
            #[cfg(feature = "bind")]
            let dnsmap = build_dns(&w, &wires, &build);

            for (class, misses) in [
                ("hit+miss_new_sld", &w.new_sld),
                ("hit+miss_under_sld", &w.under_sld),
            ] {
                let probes = w.get_probes(misses, false);
                let probes_direct = w.get_probes(misses, true);
                assert_nul_free(&probes_direct);
                let probes_pre: Vec<Vec<u8>> = probes.iter().map(|k| escape_encode(k)).collect();
                assert_nul_free(&probes_pre);
                let stored = ordered.as_inner();
                // What the timed passes read (A6): each probe set in one buffer.
                let blk_probes = Block::new(&probes);
                let blk_probes_direct = Block::new(&probes_direct);
                let blk_probes_pre = Block::new(&probes_pre);

                let want = census(&probes, |k| ordered.get(k));
                assert_eq!(want.0, w.hit_idx.len(), "{class}: hit count");
                for (arm, got) in [
                    (
                        "expanse_ordered_pre_encoded",
                        census(&probes_pre, |k| stored.get(nul_free(k))),
                    ),
                    (
                        "expanse_direct",
                        census(&probes_direct, |k| direct.get(nul_free(k))),
                    ),
                    ("qp_trie", census(&probes, |k| qp.get(k).copied())),
                    ("knot_qp", census(&probes, |k| knot.get(k))),
                ] {
                    assert_eq!(got, want, "{class}: {arm} disagrees");
                }
                #[cfg(feature = "bind")]
                let (bnames, bkeys) = {
                    let names = BindNames::from_keys_nul(&probes);
                    let keys = names.keys();
                    assert_eq!(
                        census_idx(probes.len(), |i| bind.get(names.get(i))),
                        want,
                        "{class}: bind_qp disagrees"
                    );
                    assert_eq!(
                        census_idx(probes.len(), |i| bind.get_key(&keys, i)),
                        want,
                        "{class}: bind_qp_keyed disagrees"
                    );
                    (names, keys)
                };
                #[cfg(feature = "bind")]
                let probes_wire: Vec<Vec<u8>> =
                    probes.iter().map(|k| wire_from_key_nul(k)).collect();
                #[cfg(feature = "bind")]
                let blk_probes_wire = Block::new(&probes_wire);
                #[cfg(feature = "bind")]
                assert_eq!(
                    census(&probes_wire, |k| dnsmap.get(k)),
                    want,
                    "{class}: expanse_dns disagrees"
                );

                #[allow(unused_mut)]
                let mut arms = vec![
                    Arm {
                        name: "expanse_ordered",
                        pass: Box::new(|r| pass_get(&blk_probes, r, |k| ordered.get(k))),
                    },
                    Arm {
                        name: "expanse_ordered_pre_encoded",
                        pass: Box::new(|r| {
                            pass_get(&blk_probes_pre, r, |k| stored.get(nul_free(k)))
                        }),
                    },
                    Arm {
                        name: "expanse_direct",
                        pass: Box::new(|r| {
                            pass_get(&blk_probes_direct, r, |k| direct.get(nul_free(k)))
                        }),
                    },
                    Arm {
                        name: "qp_trie",
                        pass: Box::new(|r| pass_get(&blk_probes, r, |k| qp.get(k).copied())),
                    },
                    Arm {
                        name: "knot_qp",
                        pass: Box::new(|r| pass_get(&blk_probes, r, |k| knot.get(k))),
                    },
                ];
                #[cfg(feature = "bind")]
                arms.extend([
                    Arm {
                        name: "bind_qp",
                        pass: Box::new(|r| pass_idx(probes.len(), r, |i| bind.get(bnames.get(i)))),
                    },
                    Arm {
                        name: "bind_qp_keyed",
                        pass: Box::new(|r| pass_idx(probes.len(), r, |i| bind.get_key(&bkeys, i))),
                    },
                    Arm {
                        name: "expanse_dns",
                        pass: Box::new(|r| pass_get(&blk_probes_wire, r, |k| dnsmap.get(k))),
                    },
                ]);
                let rows = time_round(arms, probes.len(), cli.round);
                cells.push(json!({
                    "population": n,
                    "order": order,
                    "probe_class": class,
                    "probes": probes.len(),
                    "hits": want.0,
                    "rounds_raw": rows,
                }));
            }
            drop((ordered, direct, qp, knot));
            #[cfg(feature = "bind")]
            drop((bind, dnsmap));
        }
    }
    emit_with_twins("dns_c_get", &cli, "cells", cells, &TWINS);
}
