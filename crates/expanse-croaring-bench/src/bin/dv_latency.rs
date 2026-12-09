//! Deletion-vector cells: build, membership probe and ordered iteration.
//!
//! `docs/benchmarks/search_inverted_index/METHODOLOGY.md` §7.4 items 2-4.
//! One round per process (`--round K` rotates the arm order); the runner
//! (`scripts/run_all.py --dv`) starts the processes and forms the paired
//! per-round ratios. Before any arm is timed, every arm's whole-set read is
//! checked against the positions, and every arm's hit count on the probes
//! against the 50% the generator built in.
//!
//! # Workload shape
//!
//! | Property | Value |
//! |---|---|
//! | `workload_id` | `search_dv_latency` |
//! | `group` | 7 |
//! | `population` | Deleted row positions of one data file of 10⁶ or 10⁷ rows: `sparse` f ∈ {0.1%, 1%, 10%}, `clustered` f ∈ {1%, 10%} × L ∈ {32, 1024}, `prefix` f ∈ {1%, 10%, 50%} (`scripts/dv_bounds.py::gen_positions`, Rust twin in `src/lib.rs`); `--quick`: 10⁶ rows, one cell per shape |
//! | `insertion_order` | both: the build cells time a `sorted` (ascending, the order Velox's writer receives deletes in, METHODOLOGY §7.2) and a `shuffled` (Fisher–Yates from the suite PRNG) build, one cell each; the probe and iteration cells read the `sorted` build |
//! | `probes_and_reuse` | Build: k inserts per repetition into a fresh structure. Probe: 2m probes, m = min(k, 131072), in one fixed permutation, reused across repetitions. Iteration: one whole-set ascending read per repetition. Repetitions calibrated to the 20 ms `MIN_WINDOW` |
//! | `hit_rate` | Probe: exactly 50% (m hits, m misses). Build and iteration: n/a |
//! | `miss_gen_method` | The population's own generator rule on a separate stream (`MISS_SEED`), rejected on membership: further uniform draws (`sparse`), positions of further runs (`clustered`), the continuation `[k, k + m)` of the append stream (`prefix`) |
//! | `value_dereference` | Sets carry no value: each probe's answer, and each iteration's position sum, go to `black_box` |
//! | `measured_region` | Build: the inserts and, for `_run` arms, `run_optimize()`; each repetition's structure is kept in a vector reserved before the window and dropped after it. Probe and iteration: the probe or read loop only; builds, generation, validation and drops are outside the window; one discarded warm-up pass per arm |
//! | `arm_symmetry` | Identical positions, build order and probe order on every arm; one insert per position. Reads differ by interface: the Expanse and `roaring-rs` arms are read by their Rust iterators, the CRoaring arms by the C batch read (`next_many`, 256 values a call), because CRoaring's per-value iterator crosses the FFI boundary once per value. A CRoaring membership test is one C call with no cross-language inlining, where a Rust arm's may be inlined. 32-bit arms hold and probe the same positions as `u32` |
//! | `statistics` | One round per process, arm order rotated by the round; `run_all.py --dv` runs 12 processes (3 under `--quick`) and publishes the geometric mean of per-round ratios with a BCa 95% interval on the per-round log ratios |
//! | `verdict` | **PASS** `[verified: CODE READ]`: clean timed regions, same-generator misses rejected on membership, both build orders, every arm's read-back and hit count checked before timing. |

use expanse_croaring_bench::{
    ARMS, Arm, C32, C64, DvSet, ExpSet, ExpSet32, Rs32, RsTreemap, build_order, cell_key, cli,
    deleted_count, emit, fingerprint, pass_build, pass_iter, pass_probe, positions, probes,
    time_round,
};
use serde_json::{Value, json};

/// Checks an arm against the positions and the probes before anything is timed.
fn validate<S: DvSet>(s: &S, want: (u64, u64), probes: &[u64]) {
    assert_eq!(s.fold(), want, "{}: read back a different set", S::NAME);
    let hits = probes.iter().filter(|&&p| s.has(p)).count();
    assert_eq!(hits * 2, probes.len(), "{}: hit count", S::NAME);
}

fn build_arms<'a>(order: &'a [u64]) -> Vec<Arm<'a>> {
    vec![
        Arm {
            name: ExpSet::NAME,
            pass: Box::new(move |r| pass_build::<ExpSet>(order, r)),
        },
        Arm {
            name: ExpSet32::NAME,
            pass: Box::new(move |r| pass_build::<ExpSet32>(order, r)),
        },
        Arm {
            name: RsTreemap::NAME,
            pass: Box::new(move |r| pass_build::<RsTreemap>(order, r)),
        },
        Arm {
            name: Rs32::NAME,
            pass: Box::new(move |r| pass_build::<Rs32>(order, r)),
        },
        Arm {
            name: C64::<false>::NAME,
            pass: Box::new(move |r| pass_build::<C64<false>>(order, r)),
        },
        Arm {
            name: C64::<true>::NAME,
            pass: Box::new(move |r| pass_build::<C64<true>>(order, r)),
        },
        Arm {
            name: C32::<false>::NAME,
            pass: Box::new(move |r| pass_build::<C32<false>>(order, r)),
        },
        Arm {
            name: C32::<true>::NAME,
            pass: Box::new(move |r| pass_build::<C32<true>>(order, r)),
        },
    ]
}

/// The eight arms built once from the sorted order, for the read cells.
struct Built {
    e: ExpSet,
    e32: ExpSet32,
    rt: RsTreemap,
    r32: Rs32,
    c64: C64<false>,
    c64r: C64<true>,
    c32: C32<false>,
    c32r: C32<true>,
}

impl Built {
    /// Builds every arm in an order rotated by `round`, so no arm is always
    /// the first to touch a fresh heap.
    fn new(order: &[u64], round: usize) -> Self {
        let (mut e, mut e32, mut rt, mut r32) = (None, None, None, None);
        let (mut c64, mut c64r, mut c32, mut c32r) = (None, None, None, None);
        for i in 0..8 {
            match (round + i) % 8 {
                0 => e = Some(ExpSet::build(order)),
                1 => e32 = Some(ExpSet32::build(order)),
                2 => rt = Some(RsTreemap::build(order)),
                3 => r32 = Some(Rs32::build(order)),
                4 => c64 = Some(C64::build(order)),
                5 => c64r = Some(C64::build(order)),
                6 => c32 = Some(C32::build(order)),
                _ => c32r = Some(C32::build(order)),
            }
        }
        Self {
            e: e.expect("built"),
            e32: e32.expect("built"),
            rt: rt.expect("built"),
            r32: r32.expect("built"),
            c64: c64.expect("built"),
            c64r: c64r.expect("built"),
            c32: c32.expect("built"),
            c32r: c32r.expect("built"),
        }
    }

    fn validate(&self, want: (u64, u64), pr: &[u64]) {
        validate(&self.e, want, pr);
        validate(&self.e32, want, pr);
        validate(&self.rt, want, pr);
        validate(&self.r32, want, pr);
        validate(&self.c64, want, pr);
        validate(&self.c64r, want, pr);
        validate(&self.c32, want, pr);
        validate(&self.c32r, want, pr);
    }

    fn probe_arms<'a>(&'a self, pr: &'a [u64]) -> Vec<Arm<'a>> {
        vec![
            Arm {
                name: ExpSet::NAME,
                pass: Box::new(move |r| pass_probe(&self.e, pr, r)),
            },
            Arm {
                name: ExpSet32::NAME,
                pass: Box::new(move |r| pass_probe(&self.e32, pr, r)),
            },
            Arm {
                name: RsTreemap::NAME,
                pass: Box::new(move |r| pass_probe(&self.rt, pr, r)),
            },
            Arm {
                name: Rs32::NAME,
                pass: Box::new(move |r| pass_probe(&self.r32, pr, r)),
            },
            Arm {
                name: C64::<false>::NAME,
                pass: Box::new(move |r| pass_probe(&self.c64, pr, r)),
            },
            Arm {
                name: C64::<true>::NAME,
                pass: Box::new(move |r| pass_probe(&self.c64r, pr, r)),
            },
            Arm {
                name: C32::<false>::NAME,
                pass: Box::new(move |r| pass_probe(&self.c32, pr, r)),
            },
            Arm {
                name: C32::<true>::NAME,
                pass: Box::new(move |r| pass_probe(&self.c32r, pr, r)),
            },
        ]
    }

    fn iter_arms(&self) -> Vec<Arm<'_>> {
        vec![
            Arm {
                name: ExpSet::NAME,
                pass: Box::new(move |r| pass_iter(&self.e, r)),
            },
            Arm {
                name: ExpSet32::NAME,
                pass: Box::new(move |r| pass_iter(&self.e32, r)),
            },
            Arm {
                name: RsTreemap::NAME,
                pass: Box::new(move |r| pass_iter(&self.rt, r)),
            },
            Arm {
                name: Rs32::NAME,
                pass: Box::new(move |r| pass_iter(&self.r32, r)),
            },
            Arm {
                name: C64::<false>::NAME,
                pass: Box::new(move |r| pass_iter(&self.c64, r)),
            },
            Arm {
                name: C64::<true>::NAME,
                pass: Box::new(move |r| pass_iter(&self.c64r, r)),
            },
            Arm {
                name: C32::<false>::NAME,
                pass: Box::new(move |r| pass_iter(&self.c32, r)),
            },
            Arm {
                name: C32::<true>::NAME,
                pass: Box::new(move |r| pass_iter(&self.c32r, r)),
            },
        ]
    }
}

fn cell(base: &Value, op: &str, ops: usize, rows: Vec<Value>) -> Value {
    let mut c = base.clone();
    let o = c.as_object_mut().expect("cell object");
    o.insert("op".into(), json!(op));
    o.insert("ops".into(), json!(ops));
    o.insert("rounds_raw".into(), json!(rows));
    c
}

fn main() {
    let cli = cli();
    let mut cells = Vec::new();
    for &rows in &cli.rows {
        for &shape in &cli.shapes {
            let k = deleted_count(rows, shape.frac);
            let (pos, present) = positions(shape, rows, k);
            let pr = probes(shape, rows, &pos, &present);
            drop(present);
            let want = (pos.iter().fold(0u64, |a, &p| a.wrapping_add(p)), k);
            let mut base = cell_key(shape, rows, k);
            base.as_object_mut()
                .expect("cell object")
                .insert("fingerprint".into(), fingerprint(&pos));

            for order in ["sorted", "shuffled"] {
                let b = build_order(&pos, order);
                let rws = time_round(build_arms(&b), k as usize, cli.round);
                cells.push(cell(&base, &format!("build_{order}"), k as usize, rws));
            }

            let built = Built::new(&pos, cli.round);
            built.validate(want, &pr);
            let rws = time_round(built.probe_arms(&pr), pr.len(), cli.round);
            cells.push(cell(&base, "probe", pr.len(), rws));
            let rws = time_round(built.iter_arms(), k as usize, cli.round);
            cells.push(cell(&base, "iterate", k as usize, rws));
            drop(built);
        }
    }
    assert!(
        cells
            .iter()
            .all(|c| c["rounds_raw"].as_array().map(Vec::len) == Some(ARMS.len()))
    );
    emit("search_dv_latency", &cli, "cells", cells);
}
