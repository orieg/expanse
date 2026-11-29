//! DNS-shaped keys: closest encloser, against Knot DNS's qp-trie.
//!
//! `docs/benchmarks/dns_names/METHODOLOGY.md` amendment A3. The loop and
//! probes of `crates/expanse/benches/dns_closest_encloser.rs` (strip the
//! leftmost label of an absent name until a lookup hits, one exact lookup per
//! label on every arm), with `knot_qp` in place of `btreemap`. A probe sits k
//! labels below a present two-label name, k uniform in 1..=3, so it costs
//! k + 1 lookups and only the last one hits.
//!
//! Built with the crate's `bind` feature (amendment A4) the binary also times
//! BIND 9's qp-trie twice: `bind_qp` runs the same loop with one
//! `dns_qp_getname` per label, and `bind_qp_lookup` makes one `dns_qp_lookup`
//! on the full name, which returns the closest ancestor itself. The second is
//! one of the two arms that do not run the loop. The other is amendment A5's
//! `expanse_dns`: one `ExpanseDnsMap::closest_encloser` on the full wire
//! name, converted to its stored key inside the window.
//!
//! One process times one round (`--round K`): every arm once, arm order
//! rotated by `K`. The suite runner starts one process per round.
//!
//! # Workload shape
//!
//! | Property | Value |
//! |---|---|
//! | `workload_id` | `dns_c_closest_encloser` |
//! | `group` | 7 |
//! | `population` | 1k, 10k, 100k and 1M synthetic names (`dns_common::World`); 1k and 10k under `--quick` |
//! | `insertion_order` | both: `sorted` is ascending key order, `shuffled` a Fisher–Yates permutation from the suite PRNG; one row per order |
//! | `probes_and_reuse` | N/2 `encloser` probes in a fixed permutation, k + 1 lookups each (3 on average); the reported figure is ns per probe, not per lookup; repetitions calibrated to the 20 ms `MIN_WINDOW` |
//! | `hit_rate` | Per probe, k misses then one hit; over a pass, one lookup in three hits on average |
//! | `miss_gen_method` | Generator-rule labels in front of a uniformly drawn present two-label name; the name one label below the present one is rejected on membership, and deeper names cannot be present (the population holds no name of four labels) |
//! | `value_dereference` | `black_box` of the encloser's value |
//! | `measured_region` | Probe passes only; generation, encoding, cut offsets, builds, validation and drops are outside the window; one discarded warm-up pass per arm |
//! | `arm_symmetry` | Identical names, values, build order, probe order and loop on every arm; `u64` payload on all four; `knot_qp` is reached through one C call per lookup with no cross-language inlining, and its wildcard-aware lookup is not used; `expanse_direct` reads the NUL-free key form, validated once outside the window; with the `bind` feature, `bind_qp` runs the loop over `dns_name_t`s prepared for every cut and `bind_qp_lookup` replaces the loop by BIND's single closest-ancestor call, both through two calls per lookup, and `expanse_dns` replaces the loop by one call on the wire name, which it parses and converts inside the window; every timed pass reads its probes from one contiguous buffer (`Block`, amendment A6), as the BIND arms read their names from one shared block |
//! | `statistics` | One round per process, arm order rotated by the round; `run_all.py` runs 12 processes and publishes the geometric mean of the per-round ratio of each arm to `knot_qp` with a BCa 95% interval on the per-round log ratios |
//! | `verdict` | **PASS** `[verified: CODE READ]`: clean timed region; every arm's encloser and lookup count checked before timing. |

#[cfg(feature = "bind")]
use expanse_dns_bench::bind::{BindNames, build_bind, population_wires};
use expanse_dns_bench::dns_common::{
    Arm, EncloserProbe, ORDERS, World, build_direct, build_ordered, build_qp, cli, emit_with_twins,
    key_direct, key_nul, nul_free, time_round,
};
use expanse_dns_bench::{Block, TWINS, build_knot};
#[cfg(feature = "bind")]
use expanse_dns_bench::{build_dns, wire_from_key_nul};
use expanse_trie::strmap::NulFreeStr;
use serde_json::json;
use std::hint::black_box;
use std::time::{Duration, Instant};

/// The value of the first name that is present, trying each cut in turn, and
/// the number of lookups made.
#[inline(always)]
fn encloser<F: Fn(&[u8]) -> Option<u64>>(p: &EncloserProbe, key: &[u8], get: &F) -> (u64, usize) {
    for (i, &cut) in p.cuts[..p.tries].iter().enumerate() {
        if let Some(v) = get(&key[..cut as usize]) {
            return (v, i + 1);
        }
    }
    (u64::MAX, p.tries)
}

/// One timed pass: `reps` repetitions of the encloser walk of every probe.
#[inline(never)]
fn pass_encloser<F: Fn(&[u8]) -> Option<u64>>(
    probes: &[EncloserProbe],
    keys: &Block,
    reps: usize,
    get: F,
) -> Duration {
    let start = Instant::now();
    for _ in 0..reps {
        for (j, p) in probes.iter().enumerate() {
            black_box(encloser(black_box(p), black_box(keys.get(j)), &get).0);
        }
    }
    start.elapsed()
}

/// One timed pass of an arm that answers a probe by its position.
#[cfg(feature = "bind")]
#[inline(never)]
fn pass_idx<F: Fn(usize) -> u64>(n: usize, reps: usize, answer: F) -> Duration {
    let start = Instant::now();
    for _ in 0..reps {
        for j in 0..n {
            black_box(answer(black_box(j)));
        }
    }
    start.elapsed()
}

/// Checks that an arm finds every probe's encloser at its last cut; returns
/// the lookups one pass makes.
fn check<F: Fn(&[u8]) -> Option<u64>>(arm: &str, probes: &[EncloserProbe], get: F) -> usize {
    let mut lookups = 0;
    for p in probes {
        let (v, tries) = encloser(p, &p.key, &get);
        assert_eq!(v, p.answer, "{arm}: wrong closest encloser");
        assert_eq!(tries, p.tries, "{arm}: encloser found at the wrong label");
        lookups += tries;
    }
    lookups
}

fn main() {
    let cli = cli();
    let mut cells = Vec::new();
    for &n in &cli.pops {
        let w = World::new(n);
        let probes = w.encloser_probes(key_nul);
        let probes_direct = w.encloser_probes(key_direct);
        assert!(
            probes_direct
                .iter()
                .all(|p| NulFreeStr::new(&p.key).is_some()),
            "a key_direct probe holds a NUL"
        );
        // One prepared name per cut, the cuts of probe `j` at `base[j]..`.
        #[cfg(feature = "bind")]
        let (wires, bnames, base) = {
            let mut cuts: Vec<&[u8]> = Vec::new();
            let mut base = Vec::with_capacity(probes.len());
            for p in &probes {
                base.push(cuts.len());
                cuts.extend(p.cuts[..p.tries].iter().map(|&c| &p.key[..c as usize]));
            }
            (population_wires(&w), BindNames::from_keys_nul(&cuts), base)
        };
        // The full name of each probe in wire form, and where its closest
        // encloser starts in it.
        #[cfg(feature = "bind")]
        let probes_wire: Vec<(Vec<u8>, usize)> = probes
            .iter()
            .map(|p| {
                let full = wire_from_key_nul(&p.key);
                let encloser = wire_from_key_nul(&p.key[..p.cuts[p.tries - 1] as usize]);
                let offset = full.len() - encloser.len();
                (full, offset)
            })
            .collect();
        // What the timed passes read (A6): each probe set's keys in one buffer.
        let key_of = |ps: &[EncloserProbe]| -> Block {
            Block::new(&ps.iter().map(|p| p.key.as_slice()).collect::<Vec<_>>())
        };
        let blk_probes = key_of(&probes);
        let blk_probes_direct = key_of(&probes_direct);
        #[cfg(feature = "bind")]
        let blk_probes_wire = Block::new(
            &probes_wire
                .iter()
                .map(|(full, _)| full.as_slice())
                .collect::<Vec<_>>(),
        );
        for order in ORDERS {
            let build = w.build_order(order);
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

            let lookups = check("expanse_ordered", &probes, |k| ordered.get(k));
            for got in [
                check("expanse_direct", &probes_direct, |k| {
                    direct.get(nul_free(k))
                }),
                check("qp_trie", &probes, |k| qp.get(k).copied()),
                check("knot_qp", &probes, |k| knot.get(k)),
            ] {
                assert_eq!(got, lookups, "arms disagree on the lookup count");
            }
            #[cfg(feature = "bind")]
            let bind = build_bind(&w, &wires, &build);
            #[cfg(feature = "bind")]
            let bind_loop = |j: usize| -> (u64, usize) {
                for t in 0..probes[j].tries {
                    if let Some(v) = bind.get(bnames.get(base[j] + t)) {
                        return (v, t + 1);
                    }
                }
                (u64::MAX, probes[j].tries)
            };
            #[cfg(feature = "bind")]
            {
                let mut made = 0;
                for (j, p) in probes.iter().enumerate() {
                    assert_eq!(bind_loop(j), (p.answer, p.tries), "bind_qp: wrong encloser");
                    assert_eq!(
                        bind.ancestor(bnames.get(base[j])),
                        Some(p.answer),
                        "bind_qp_lookup: wrong closest ancestor"
                    );
                    made += p.tries;
                }
                assert_eq!(made, lookups, "bind_qp disagrees on the lookup count");
            }
            #[cfg(feature = "bind")]
            let dnsmap = build_dns(&w, &wires, &build);
            #[cfg(feature = "bind")]
            for (p, (full, offset)) in probes.iter().zip(&probes_wire) {
                assert_eq!(
                    dnsmap.closest_encloser(full),
                    Some((*offset, p.answer)),
                    "expanse_dns: wrong closest encloser"
                );
            }

            #[allow(unused_mut)]
            let mut arms = vec![
                Arm {
                    name: "expanse_ordered",
                    pass: Box::new(|r| pass_encloser(&probes, &blk_probes, r, |k| ordered.get(k))),
                },
                Arm {
                    name: "expanse_direct",
                    pass: Box::new(|r| {
                        pass_encloser(&probes_direct, &blk_probes_direct, r, |k| {
                            direct.get(nul_free(k))
                        })
                    }),
                },
                Arm {
                    name: "qp_trie",
                    pass: Box::new(|r| {
                        pass_encloser(&probes, &blk_probes, r, |k| qp.get(k).copied())
                    }),
                },
                Arm {
                    name: "knot_qp",
                    pass: Box::new(|r| pass_encloser(&probes, &blk_probes, r, |k| knot.get(k))),
                },
            ];
            #[cfg(feature = "bind")]
            arms.extend([
                Arm {
                    name: "bind_qp",
                    pass: Box::new(|r| pass_idx(probes.len(), r, |j| bind_loop(j).0)),
                },
                Arm {
                    name: "bind_qp_lookup",
                    pass: Box::new(|r| {
                        pass_idx(probes.len(), r, |j| {
                            bind.ancestor(bnames.get(base[j])).unwrap_or(u64::MAX)
                        })
                    }),
                },
                Arm {
                    name: "expanse_dns",
                    pass: Box::new(|r| {
                        pass_idx(probes.len(), r, |j| {
                            dnsmap
                                .closest_encloser(blk_probes_wire.get(j))
                                .map_or(u64::MAX, |(_, v)| v)
                        })
                    }),
                },
            ]);
            let rows = time_round(arms, probes.len(), cli.round);
            cells.push(json!({
                "population": n,
                "order": order,
                "probe_class": "encloser",
                "probes": probes.len(),
                "lookups_per_pass": lookups,
                "rounds_raw": rows,
            }));
            #[cfg(feature = "bind")]
            drop((bind, dnsmap));
            drop((ordered, direct, qp, knot));
        }
    }
    emit_with_twins("dns_c_closest_encloser", &cli, "cells", cells, &TWINS);
}
