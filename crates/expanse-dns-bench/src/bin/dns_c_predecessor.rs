//! DNS-shaped keys: the largest name at or before an absent name, against
//! `BTreeMap` and Knot DNS's qp-trie.
//!
//! `docs/benchmarks/dns_names/METHODOLOGY.md` amendment A3. The probes and
//! Rust arms of `crates/expanse/benches/dns_predecessor.rs`, with `knot_qp`
//! (Knot DNS's `trie_get_leq`) added. Key and value are both read by the sink
//! on every arm. Knot's call returns the value and not the key, so the
//! `knot_qp` arm reads the key from the harness's own table of names through
//! the index it stored as the value.
//!
//! Built with the crate's `bind` feature (amendment A4) the binary also times
//! BIND 9's qp-trie: `bind_qp` calls `dns_qp_lookup` with an iterator and
//! reads the leaf the iterator rests on, the key again through the index. A
//! probe below the smallest name has no predecessor; BIND's iterator then
//! rests on another leaf, whose value the arm folds where the other arms fold
//! nothing. Those probes are counted per cell (`no_predecessor`). Amendment
//! A5's `expanse_dns` calls `ExpanseDnsMap::predecessor` on the wire name,
//! which returns the value alone; the key is read through it in the same way.
//!
//! One process times one round (`--round K`): every arm once, arm order
//! rotated by `K`. The suite runner starts one process per round.
//!
//! # Workload shape
//!
//! | Property | Value |
//! |---|---|
//! | `workload_id` | `dns_c_predecessor` |
//! | `group` | 7 |
//! | `population` | 1k, 10k, 100k and 1M synthetic names (`dns_common::World`); 1k and 10k under `--quick` |
//! | `insertion_order` | both: `sorted` is ascending key order, `shuffled` a Fisher–Yates permutation from the suite PRNG; one row per order |
//! | `probes_and_reuse` | N/2 absent names of one miss class in a fixed permutation, each class a row of its own; repetitions calibrated to the 20 ms `MIN_WINDOW` |
//! | `hit_rate` | 0% exact hits: every probe is absent, and every probe has a predecessor except those below the smallest name |
//! | `miss_gen_method` | `miss_new_sld`: the continuation of the population's generator stream. `miss_under_sld`: a generator-rule label in front of a uniformly drawn present two-label name, rejected on membership |
//! | `value_dereference` | `black_box` of value + returned key length + the key's last byte |
//! | `measured_region` | Probe passes only; generation, encoding, builds, validation and drops are outside the window; one discarded warm-up pass per arm |
//! | `arm_symmetry` | Identical names, values, build order and probe order; `u64` payload on every arm. The arms differ in how the key reaches the sink, which is what the row measures: the Expanse arms rebuild it into a 512-byte stack buffer, `btreemap` returns a borrowed key, and `knot_qp` returns the value alone, the key being read from the harness's table of names through it; `knot_qp` is reached through one C call per lookup with no cross-language inlining; with the `bind` feature, `bind_qp` returns the index alone through two calls per lookup and its key is read the same way, and on the `no_predecessor` probes it folds a leaf where the other arms fold nothing; `expanse_dns` takes the wire name, converts it inside the window and returns the value alone, its key read the same way; `expanse_dns_name` (amendment A10) takes the same wire name and has the map write the predecessor's wire name into a 255-octet stack buffer, reading no table, and folds the value, the returned length and the name's last label octet; every timed pass reads its probes from one contiguous buffer (`Block`, amendment A6), as the BIND arms read their names from one shared block |
//! | `statistics` | One round per process, arm order rotated by the round; `run_all.py` runs 12 processes and publishes the geometric mean of the per-round ratio of each arm to `knot_qp` with a BCa 95% interval on the per-round log ratios |
//! | `verdict` | **PASS** `[verified: CODE READ]`: clean timed region, every arm's answer checked against `BTreeMap`'s before timing. |

#[cfg(feature = "bind")]
use expanse_dns_bench::bind::{BindNames, build_bind, population_wires};
use expanse_dns_bench::dns_common::{
    Arm, ORDERS, World, assert_nul_free, build_btree, build_direct, build_ordered, cli,
    emit_with_twins, key_direct, key_nul, nul_free, time_round,
};
use expanse_dns_bench::{Block, KnotTrie, TWINS, build_knot};
#[cfg(feature = "bind")]
use expanse_dns_bench::{build_dns, wire_from_key_nul};
use expanse_trie::ExpanseOrderedBytesMap;
#[cfg(feature = "bind")]
use expanse_trie::dns::WIRE_NAME_MAX;
use expanse_trie::strmap::ExpanseStrMap;
use serde_json::json;
use std::collections::BTreeMap;
use std::hint::black_box;
use std::ops::Bound;
use std::time::{Duration, Instant};

/// Decode buffer: the longest generated key is under 80 bytes.
const BUF: usize = 512;

/// One timed pass: `reps` repetitions of a predecessor lookup of every probe.
/// `pred` returns the fold of value, key length and the key's last byte.
#[inline(never)]
fn pass_pred<F: FnMut(&[u8]) -> u64>(probes: &Block, reps: usize, mut pred: F) -> Duration {
    let start = Instant::now();
    for _ in 0..reps {
        for k in probes.iter() {
            black_box(pred(black_box(k)));
        }
    }
    start.elapsed()
}

#[inline(always)]
fn fold(value: u64, key: &[u8]) -> u64 {
    value
        .wrapping_add(key.len() as u64)
        .wrapping_add(u64::from(key[key.len() - 1]))
}

#[inline(always)]
fn ordered_into(m: &ExpanseOrderedBytesMap, k: &[u8], buf: &mut [u8; BUF]) -> u64 {
    match m.prev_at_or_before_entry_decode_into(k, buf) {
        Ok(Some((len, v))) => fold(v, &buf[..len]),
        Ok(None) => 0,
        Err(e) => panic!("decode buffer too small: {e:?}"),
    }
}

#[inline(always)]
fn direct_into(m: &ExpanseStrMap, k: &[u8], buf: &mut [u8; BUF]) -> u64 {
    match m.prev_at_or_before_into(nul_free(k), buf) {
        Some(Ok((len, slot))) => {
            // SAFETY: `m` is borrowed shared for the call, so no mutation can
            // move or free the slot, and the engine returns a valid, aligned,
            // initialised `u64`.
            let v = unsafe { slot.as_ptr().read() };
            fold(v, &buf[..len])
        }
        Some(Err(need)) => panic!("decode buffer too small: {need} bytes needed"),
        None => 0,
    }
}

#[inline(always)]
fn btree_pred(m: &BTreeMap<Vec<u8>, u64>, k: &[u8]) -> u64 {
    match m
        .range::<[u8], _>((Bound::Unbounded, Bound::Included(k)))
        .next_back()
    {
        Some((key, v)) => fold(*v, key),
        None => 0,
    }
}

/// Knot returns the value; the key is the harness's own copy of that name.
#[inline(always)]
fn knot_pred(t: &KnotTrie, names: &[Vec<u8>], k: &[u8]) -> u64 {
    match t.get_leq(k) {
        Some(v) => fold(v, &names[v as usize]),
        None => 0,
    }
}

/// One timed pass of an arm that answers a probe by its position.
#[cfg(feature = "bind")]
#[inline(never)]
fn pass_idx<F: Fn(usize) -> u64>(n: usize, reps: usize, pred: F) -> Duration {
    let start = Instant::now();
    for _ in 0..reps {
        for i in 0..n {
            black_box(pred(black_box(i)));
        }
    }
    start.elapsed()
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
            let mut ordered = None;
            let mut direct = None;
            let mut btree = None;
            let mut knot = None;
            for i in 0..4 {
                match (cli.round + i) % 4 {
                    0 => ordered = Some(build_ordered(&w, &build)),
                    1 => direct = Some(build_direct(&w, &build)),
                    2 => btree = Some(build_btree(&w, &build)),
                    _ => knot = Some(build_knot(&w, &build)),
                }
            }
            let (ordered, direct) = (ordered.expect("built"), direct.expect("built"));
            let (btree, knot) = (btree.expect("built"), knot.expect("built"));
            #[cfg(feature = "bind")]
            let bind = build_bind(&w, &wires, &build);
            #[cfg(feature = "bind")]
            let dnsmap = build_dns(&w, &wires, &build);

            for (class, misses) in [
                ("miss_new_sld", &w.new_sld),
                ("miss_under_sld", &w.under_sld),
            ] {
                let probes = w.miss_probes(misses, key_nul);
                let probes_direct = w.miss_probes(misses, key_direct);
                assert_nul_free(&probes_direct);

                // Every arm must name BTreeMap's entry: same value, and for
                // the key_nul arms the same key bytes.
                let mut buf = [0u8; BUF];
                let mut answered = 0usize;
                for (k, kd) in probes.iter().zip(&probes_direct) {
                    let want = btree
                        .range::<[u8], _>((Bound::Unbounded, Bound::Included(k.as_slice())))
                        .next_back();
                    let got = ordered
                        .prev_at_or_before_entry_decode_into(k, &mut buf)
                        .expect("decode buffer");
                    assert_eq!(
                        got.map(|(len, v)| (&buf[..len], v)),
                        want.map(|(key, v)| (key.as_slice(), *v)),
                        "{class}: expanse_ordered disagrees with btreemap"
                    );
                    let dv = direct
                        .prev_at_or_before(nul_free(kd))
                        // SAFETY: `direct` is borrowed shared; the slot is a
                        // valid, aligned, initialised `u64`.
                        .map(|(key, slot)| (key.len(), unsafe { slot.as_ptr().read() }));
                    assert_eq!(
                        dv,
                        want.map(|(key, v)| (key.len(), *v)),
                        "{class}: expanse_direct disagrees with btreemap"
                    );
                    assert_eq!(
                        knot.get_leq(k)
                            .map(|v| (w.keys_nul[v as usize].as_slice(), v)),
                        want.map(|(key, v)| (key.as_slice(), *v)),
                        "{class}: knot_qp disagrees with btreemap"
                    );
                    answered += usize::from(want.is_some());
                }

                #[cfg(feature = "bind")]
                let probes_wire: Vec<Vec<u8>> =
                    probes.iter().map(|k| wire_from_key_nul(k)).collect();
                #[cfg(feature = "bind")]
                for (k, kw) in probes.iter().zip(&probes_wire) {
                    let want = btree
                        .range::<[u8], _>((Bound::Unbounded, Bound::Included(k.as_slice())))
                        .next_back();
                    assert_eq!(
                        dnsmap.predecessor(kw),
                        want.map(|(_, v)| *v),
                        "{class}: expanse_dns disagrees with btreemap"
                    );
                    let mut owner = [0u8; WIRE_NAME_MAX];
                    assert_eq!(
                        dnsmap
                            .predecessor_name(kw, &mut owner)
                            .map(|(len, v)| (owner[..len].to_vec(), v)),
                        want.map(|(key, v)| (wire_from_key_nul(key), *v)),
                        "{class}: expanse_dns_name disagrees with btreemap"
                    );
                }
                #[cfg(feature = "bind")]
                let bnames = BindNames::from_keys_nul(&probes);
                #[cfg(feature = "bind")]
                for (i, k) in probes.iter().enumerate() {
                    let want = btree
                        .range::<[u8], _>((Bound::Unbounded, Bound::Included(k.as_slice())))
                        .next_back();
                    // Where no predecessor exists BIND's iterator rests on
                    // another leaf; that answer is counted, not checked.
                    if let Some((_, v)) = want {
                        assert_eq!(
                            bind.predecessor(bnames.get(i)),
                            Some(*v),
                            "{class}: bind_qp disagrees with btreemap"
                        );
                    }
                }

                // What the timed passes read (A6): each probe set in one buffer.
                let blk_probes = Block::new(&probes);
                let blk_probes_direct = Block::new(&probes_direct);
                #[cfg(feature = "bind")]
                let blk_probes_wire = Block::new(&probes_wire);
                let mut buf_o = [0u8; BUF];
                let mut buf_d = [0u8; BUF];
                #[allow(unused_mut)]
                let mut arms = vec![
                    Arm {
                        name: "expanse_ordered",
                        pass: Box::new(|r| {
                            pass_pred(&blk_probes, r, |k| ordered_into(&ordered, k, &mut buf_o))
                        }),
                    },
                    Arm {
                        name: "expanse_direct",
                        pass: Box::new(|r| {
                            pass_pred(&blk_probes_direct, r, |k| {
                                direct_into(&direct, k, &mut buf_d)
                            })
                        }),
                    },
                    Arm {
                        name: "btreemap",
                        pass: Box::new(|r| pass_pred(&blk_probes, r, |k| btree_pred(&btree, k))),
                    },
                    Arm {
                        name: "knot_qp",
                        pass: Box::new(|r| {
                            pass_pred(&blk_probes, r, |k| knot_pred(&knot, &w.keys_nul, k))
                        }),
                    },
                ];
                #[cfg(feature = "bind")]
                arms.push(Arm {
                    name: "expanse_dns",
                    pass: Box::new(|r| {
                        pass_pred(&blk_probes_wire, r, |k| match dnsmap.predecessor(k) {
                            Some(v) => fold(v, &w.keys_nul[v as usize]),
                            None => 0,
                        })
                    }),
                });
                #[cfg(feature = "bind")]
                arms.push(Arm {
                    name: "expanse_dns_name",
                    pass: Box::new({
                        // The closure owns its buffer, as a caller would.
                        let (map, blk) = (&dnsmap, &blk_probes_wire);
                        let mut owner = [0u8; WIRE_NAME_MAX];
                        move |r| {
                            pass_pred(blk, r, |k| match map.predecessor_name(k, &mut owner) {
                                Some((len, v)) => v
                                    .wrapping_add(len as u64)
                                    .wrapping_add(u64::from(owner[len.saturating_sub(2)])),
                                None => 0,
                            })
                        }
                    }),
                });
                #[cfg(feature = "bind")]
                arms.push(Arm {
                    name: "bind_qp",
                    pass: Box::new(|r| {
                        pass_idx(probes.len(), r, |i| match bind.predecessor(bnames.get(i)) {
                            Some(v) => fold(v, &w.keys_nul[v as usize]),
                            None => 0,
                        })
                    }),
                });
                let rows = time_round(arms, probes.len(), cli.round);
                #[allow(unused_mut)]
                let mut cell = json!({
                    "population": n,
                    "order": order,
                    "probe_class": class,
                    "probes": probes.len(),
                    "answered": answered,
                    "rounds_raw": rows,
                });
                #[cfg(feature = "bind")]
                cell.as_object_mut()
                    .expect("cell object")
                    .insert("no_predecessor".into(), json!(probes.len() - answered));
                cells.push(cell);
            }
            #[cfg(feature = "bind")]
            drop((bind, dnsmap));
            drop((ordered, direct, btree, knot));
        }
    }
    emit_with_twins("dns_c_predecessor", &cli, "cells", cells, &TWINS);
}
