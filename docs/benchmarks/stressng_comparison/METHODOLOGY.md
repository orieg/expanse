# stress-ng × Judy: methodology and pre-registration

This is the pre-registration for item 4 of [#1666](https://github.com/orieg/expanse/issues/1666): the re-measure of stress-ng's Judy stressors after items 1–3 (AGENTS.md §8.8 commit 2). It is committed before the first timed process of this measurement and is frozen from then on. Outcomes go in [`README.md`](README.md) and are never reconciled into this file. A bound, method, arm or sample size changed after timed data exists relabels the result `INTERMEDIATE` and needs fresh runs (AGENTS.md §8.19).

## 1. The question

stress-ng links libJudy for two stressors. When the stock library is swapped for `libexpanse` at runtime (the same binary, a different `libJudy.so.1`), how do stress-ng's own per-phase rates and its resident memory compare on two hosts of different microarchitecture?

An earlier evaluation answered this at Expanse `82eb56af`, on the reference host only, with nothing committed. Its findings are the basis of #1666 items 1–3. This measurement repeats it on the current main and adds a second host. Its artifacts carry AGENTS.md §8.17 provenance, and its workloads carry §8.12 shapes.

## 2. Inputs, frozen

| Item | Value |
|---|---|
| stress-ng | `github.com/ColinIanKing/stress-ng` at `d5f8133a0cc5d2fa91695c6ac5c28f5cc4a3bdf5` (V0.22.02-39), built in `ubuntu:22.04` with gcc 11.4.0 and glibc 2.35, using stress-ng's default flags against the distro `Judy.h` (`scripts/build.sh`). Its `DT_NEEDED` is `libJudy.so.1`. |
| Stock libJudy | Ubuntu jammy `libjudydebian1_1.0.5-5_amd64.deb` and `libjudy-dev_1.0.5-5_amd64.deb`, extracted with `dpkg-deb -x` (no install); `libJudy.so.1.0.3`. |
| Expanse | `libexpanse.so` from main `6ec29a656`, built with `EXPANSE_LINK_SONAME=1 cargo build --release -p expanse-capi` (rustc 1.98.1), giving `DT_SONAME libexpanse.so.1`. It is laid out as the `libjudy-compat` package installs it: `libexpanse.so.1.0.0`, `libexpanse.so.1`, `libexpanse.so`, and `libJudy.so.1 → libexpanse.so.1`. sha256 `da5814a70f316a4114449a51d53ec7798d20d2376a0ec652218b124a9627804a`. |
| Change since `82eb56af` on the paths stress-ng calls | None. `crates/expanse/src` is unchanged. In `crates/expanse-capi` only `Judy1Count`/`JudyLCount` (their zero-count `JError`, #1673) and the SONAME link argument (#1667) changed, and stress-ng calls neither function. |

The binary, both library files and their hashes are recorded in each run's provenance.

## 3. Hosts

| Label | Host | Pin (one thread per physical core) | Governor |
|---|---|---|---|
| `ref` | Reference host: Intel Core i9-12900F (8 P-cores + 8 E-cores, 24 threads), Ubuntu 22.04, Linux 6.8 | `0,2,4,6,8,10,12,14` (P-cores, one SMT sibling each) | as found and recorded per CPU (`powersave` at the earlier evaluation) |
| `zen5` | Second host: AMD Ryzen 9 9955HX (16 cores, 32 threads; SMT siblings `N` and `N+16`), Ubuntu 24.04 | `0-7` | `performance` for the runs, recorded per CPU |

Pins are applied through `scripts/bench_pin.sh` with `EXPANSE_BENCH_PIN`. Every stress-ng worker is an independent busy process, so one CPU per worker is the right pin (AGENTS.md §8.20.5 step 0). The second host runs only with the owner's approval for the governor change and for stopping that host's CI runner during the timed rounds. Without that approval the `zen5` half is not run, and the README says so.

## 4. Arms

- **S (stock):** the binary above with `LD_LIBRARY_PATH=<stock libdir>`.
- **E (Expanse):** **the same binary** with `LD_LIBRARY_PATH=<expanse libdir>`, so `libJudy.so.1` resolves to `libexpanse.so.1.0.0`. The library is the only variable. The inlined Judy macros are the same object code in both arms.

Which library actually loaded is shown per run, by reading `/proc/<worker>/maps` of one live worker per arm in a probe before the timed rounds (`run.sh`).

## 5. Workloads (AGENTS.md §8.12)

Common to every workload:
- `insertion_order`: `generator` (stress-ng's own order).
- `value_dereference`: find writes nothing; sparsematrix get reads `*pvalue`.
- `measured_region`: stress-ng's own per-phase timers (`stress_time_now()` around each loop) for the per-operation rates, and the whole process for wall clock.
- `arm_symmetry`: same binary, same seed, same operations; only the shared library differs.
- `statistics`: two-sample BCa 95% interval on the ratio of means E/S, 2,000 resamples, seed 42 (`scripts/bca_bootstrap.py::bca_bootstrap_ratio_ci_with_method`), per run.
- `verdict`: §8.

| workload_id | stressor arguments | population | probes and reuse | hit rate | miss generation |
|---|---|---|---|---|---|
| `sng_judy_1k` | `--judy W --judy-size 1024 --judy-ops 5000·W` | 1,024 keys per worker | each bogo op: n `JLI` in index order, n `JLG` in the same order, n `JLD` in reverse order; the array is rebuilt from empty every bogo op | 100% (find and delete) | none |
| `sng_judy_256k` | `--judy-size 262144 --judy-ops 40·W` | 262,144 | as above | 100% | none |
| `sng_judy_4m` | `--judy-size 4194304 --judy-ops 3·W` | 4,194,304 (the stressor's maximum) | as above | 100% | none |
| `sng_sm_judy_default` | `--sparsematrix W --sparsematrix-method judy --sparsematrix-ops 1000·W` | ≤ 10,000 random (x, y) in 500 × 500, key `x << 32 \| y` | per bogo op: n get-then-put, n verified gets, n random gets, n get-then-zero; `JLMU` and `JLFA` at the end | put phase mostly misses; verify phase 100%; random-get phase mostly misses | stress-ng's PRNG, `--seed 12345` |
| `sng_sm_judy_big` | `… --sparsematrix-items 1000000 --sparsematrix-size 100000 --sparsematrix-ops 4·W` | ≤ 1,000,000 in 10⁵ × 10⁵ | as above | as above | as above |
| `sng_sm_hashjudy_default` | `--sparsematrix-method hashjudy --sparsematrix-ops 100·W` | 500 JudyL arrays (one per x), key y | as above, but stress-ng's `hashjudy_destroy` calls `JLMU` and never `JLFA`, so the arrays leak every bogo op in both arms | as above | as above |
| `sng_sm_hashjudy_big` | `… 1000000 items, size 100000, --sparsematrix-ops 1·W` | 100,000 JudyL arrays | as above | as above | as above |

- **Worker counts:** `sng_judy_*` at W ∈ {1, 2, 4, 8}; `sng_sm_judy_*` at W ∈ {1, 8}; `sng_sm_hashjudy_*` at W ∈ {1, 4}. The hashjudy operations and W are bounded because of the leak, which reached about 86 GB at W = 8 in the earlier evaluation's smoke test.
- **Weak scaling:** `--ops` scales with W, so each worker does the same work.
- **What W means:** each stress-ng worker is a separate process with its own array. This measures single-threaded per-process Judy cost under 1–8 co-running copies, not Expanse's concurrent mode.
- **Fixed `--ops` rather than `--timeout`:** on a timeout, stress-ng's find loop stops early but still credits all n finds. Every process gets `-t 300` as a safety bound only.

## 6. Metrics

**Primary**, per cell: stress-ng's YAML metric, the harmonic mean over instances as stress-ng reports it.
- `sng_judy_*`: `judy-insert-operations-per-sec`, `judy-find-operations-per-sec`, `judy-delete-operations-per-sec`.
- `sng_sm_judy_*`: `judy-puts-per-sec`, `judy-gets-per-sec`.
- `sng_sm_hashjudy_*`: `hashjudy-puts-per-sec`, `hashjudy-gets-per-sec`.

**Secondary:**
- `bogo-ops-per-second-real-time`;
- stress-ng's `max-rss`;
- the process wall clock, measured outside stress-ng (`time.monotonic` around `wait4`), as a cross-check of stress-ng's timer. A cell where the wall-clock ratio and the inverse bogo-ops/s ratio differ by more than 5% is reported as such.

## 7. Sample, order, independence and host hygiene (AGENTS.md §8.17)

- **Runs:** two independent runs per host, each a separate `run.sh` invocation holding the host bench lock for its whole duration. A run is 10 rounds. Each round runs every (cell, arm) once, one stress-ng process each. The cell order is shuffled per round (seed = run number · 1000 + round), and the arm order alternates by round. So n = 10 per arm per cell per run. Every process is a fresh start, and no warm-up is excluded.
- **Refusals before a run starts:**
  - a running container, or a sibling or foreign workload (`zmap`, `mysqld`, `mariadbd`, `kvbench`, the host's CI runner);
  - less than 20 GB free on the result volume;
  - load1 above 1.5 after a bounded 15-minute wait for decay;
  - a bench workflow in flight (checked by the operator with `gh run list`). Dispatch avoids the reference host's hourly maintenance rsync.
- **Per-process load window:** `bench_provenance.begin_cell` / `end_cell` around every process. The process's foreign load is the host's busy CPU over the process wall time minus the runner's children's CPU, in core-equivalents.
- **Discards and voids:**
  - a process with foreign load above 0.5 core-equivalents is **discarded**: kept in the raw rows, flagged, excluded from statistics and disclosed;
  - a cell-arm with fewer than 8 valid samples in a run is `INCONCLUSIVE` for that run;
  - a run in which load1 exceeds half the host's logical CPUs at any snapshot is void.

## 8. Decision rule

Per host, per cell and per primary metric, on R = E/S (higher means Expanse is faster):

1. **FASTER:** the BCa lower bound is above 1.00 in both runs.
2. **SLOWER:** the BCa upper bound is below 1.00 in both runs.
3. **EQUIVALENT:** both runs' intervals lie inside [0.95, 1.05].
4. Otherwise **INCONCLUSIVE**, which includes runs that disagree in direction.

**Headline H:** "Expanse is a performance-neutral-or-better runtime drop-in for stress-ng's Judy users." Per host, H holds if and only if no primary cell-metric is SLOWER with an upper bound below 0.95 in both runs. Every SLOWER cell is reported, whatever its size.

## 9. Predictions (written before any timed data of this measurement)

The engine is unchanged on every path stress-ng calls (§2), so the reference-host predictions are a replication of the `82eb56af` evaluation. They are therefore informed by its results and are not blind.

- **R1 (reference host):** every primary cell-metric's verdict equals its `82eb56af` verdict:
  - `sng_judy_*` insert FASTER at 1k and 256k, SLOWER at 4m;
  - find FASTER at 1k and 256k; at 4m INCONCLUSIVE at W ≤ 2 and FASTER at W ≥ 4;
  - delete SLOWER at every size;
  - `sng_sm_judy_*` gets SLOWER; `sng_sm_judy_big` puts FASTER; `sng_sm_judy_default` puts SLOWER by less than 5%;
  - `sng_sm_hashjudy_*` puts SLOWER; `sng_sm_hashjudy_default` gets FASTER; `sng_sm_hashjudy_big` gets SLOWER.

  A cell whose verdict differs is reported as a failed replication, cell by cell. The earlier evaluation ran hashjudy at `--sparsematrix-ops` 100·W and 1·W, the same as §5.
- **R2 (reference host):** H is NOT MET, through the same 26 cell-metrics.
- **Z1 (second host):** every primary cell-metric whose reference-host interval lay entirely outside [0.95, 1.05] in both `82eb56af` runs keeps its direction (FASTER or SLOWER).
- **Z2 (second host):** H is NOT MET. Magnitudes and the remaining cells are not predicted.
- **Not predicted:** W-dependence on the second host, and every RSS ratio on the second host.

## 10. Instruments and artifacts

- `run.sh <run> <host-label>`:
  - takes the host bench lock (`scripts/bench_lock.py`) and the pin (`scripts/bench_pin.sh`);
  - refuses on the §7 conditions;
  - proves the loaded library per arm;
  - runs `scripts/driver.py`, which writes one raw row per process plus the run's provenance.
- `scripts/analyze.py <host-label> <run1> <run2>`:
  - writes `results/baseline_<host-label>_run{1,2}.json`, each carrying `provenance` (host facts, estimators, load snapshots with busy-CPU deltas) and per-cell `rounds_raw`, with every interval's `ci_method`;
  - prints the §8 verdict table that the README carries.
- The independent, non-LLM review that #1666 item 4 requires before any statement to stress-ng or to distribution packagers is outside this suite. Its absence is stated in the README until it happens.

## 11. An analyzer option outside this registration: `--short-window=round`

Added after timed data of this measurement existed. **It is not a registered rule of this document.** §7's validity rule is unchanged, it is what both analyzers apply by default, and every artifact committed under §10 was written by it.

- **What it does.** `bench_provenance` gives no busy-CPU figure over a window shorter than `MIN_WINDOW_S`, so a process shorter than that has no foreign-load reading and §7 discards it. With `--short-window=round`, `scripts/analyze.py` and `scripts/diag_increment_analyze.py` judge such a process on its **round window** instead: the span from the load snapshot before the first arm of its (cell, W, round) to the first snapshot after the last arm, recomputed from the `provenance.loads` the driver already records. A process that has its own reading keeps it. The drivers and the other `diag_*_analyze.py` scripts are unchanged.
- **How a reader sees it.** The round-window number is never written into a row's `foreign_busy_cpus`. It sits in the row's `load_fallback` block, every `rounds_raw` row names its rule in `load_rule`, `provenance.short_window` counts the rows per rule, and the analyzer prints that count per run. The option refuses to replace an artifact that was written without it. `scripts/short_window.py --self-test` pins the arithmetic, the labels and both analyzers' use of them; `scripts/short_window.py --census <artifact>` prints what the rule would read on a committed artifact and writes nothing.
- **Status of a result read with it.** Diagnostic. The option changes which processes count as valid after timed data existed, so by AGENTS.md §8.19 a verdict read with it is `INTERMEDIATE` at best: it is not a §8 verdict, it does not enter H, and it supports no §8.4 claim. A registered result needs a registration that names the rule before its timed data, and fresh runs.
- **The dilution.** A round window is longer than the process it stands in for, and its figure is the mean over all of it. Foreign CPU that fell entirely inside the short process reads lower by the ratio of the two wall times, which each fallback row carries as `dilution`. At a dilution of 7, a burst of 3.0 core-equivalents confined to the process reads 3.0 / 7 = 0.43 and passes the 0.5 bound that would have discarded the process on a window of its own (arithmetic, not a measurement). The reading can therefore accept a process that §7's rule, could it resolve the window, would discard. In the other direction, the runner's own CPU between two processes lies inside the round window and is not a child's, so it counts as foreign.

## 12. Pre-registration: a 512 B first slab page per class ([#1669](https://github.com/orieg/expanse/issues/1669) option D, [#1742](https://github.com/orieg/expanse/issues/1742))

A frozen record (AGENTS.md §8.8 commit 2), never reconciled in place with what the runs measure. It is written under the owner's exemption of 2026-11-15: a change may cost instructions on named Callgrind arms, up to a stated bound, when a cell measured in a real program gains wall clock or resident memory with a BCa 95% bound clear of 1 in two runs.

**The change under test** is commit `976348246`: a tree's allocator carves a 512 B first page for each slab class of 256 B or less and 4 KiB pages after it; the page size is recorded per page; `NodeAlloc` gains one word of per-class bits, so `size_of::<ExpanseMap>()` goes from 712 B to 720 B. No API, C ABI, node encoding or OCC protocol changes. It is the approach of the closed PR [#1670](https://github.com/orieg/expanse/pull/1670) at `196f9003f`, ported to main without change.

**Observed before this commit, and therefore not evidence for it.**
- Deterministic allocator accounting on this commit (`cargo run --release -p expanse-trie --example bytes_per_key`): a 20-key JudyL array holds 2,944 B where main holds 20,864 B, and a 1-key array 512 B where main holds 4,096 B. `mem_used` is unchanged (384 B and 16 B).
- Callgrind on the earlier base `467968370`, from #1670's body (an x86-64 build host, not CI; 283 arms): 90 arms moved by 0.1% or more; above 0.5%, 7 rose and 43 fell. The seven: `set_subtree_condense/wide` +4.06%, `strmap_oscillate/routes` +1.05%, `set_subtree_condense/h1` +0.84%, `strmap_prefix_seek/paths` +0.69%, `set_subtree_boundary_oscillate/band9` +0.65%, `set_insert/random` +0.53%, `set_refill/random` +0.52%. `map_small_tree/hashjudy` fell 77.57%. The allocator has changed on main since (#1719, #1720), and [#1675](https://github.com/orieg/expanse/issues/1675) records that the inlined carve moves arms through the code of the walks it is inlined into, so which arms move on this base is not known.
- The hashjudy cells on main (README, "The hashjudy cells on main"): against stock, puts 0.105–0.157×, max-rss 49–77×.
- Nothing has been measured on this commit beyond the accounting rows above: no instruction count, no stress-ng run, no zmap run.

**Derived, not measured.** Per 20-key array the tree's pages and handle go from 20,864 + 712 = 21,576 B to 2,944 + 720 = 3,664 B, a ratio of 0.170. Process resident memory also holds stress-ng's own tables and allocator overhead, so the max-rss ratio is expected above 0.170 and well below 1. Against stock (about 400 B per array, #1666) the change is not expected to reach parity.

**Definitions.** G, M, S, the intervals, the verdict categories and the void rule are those of `scripts/diag_increment.py` and §7–§8 above: G this change's library, M its merge base's, S stock, two-sample BCa 95% of the ratio of means over a run's 12 rounds. The real-program cells are `sng_sm_hashjudy_default` and `sng_sm_hashjudy_big`, each at W = 1 and W = 4.

**Target, all of which must hold (the exemption's condition).**
- T1, resident memory: `max-rss` G/M upper end below 1.0 in both runs, at all four hashjudy cells.
- T2, rate: `hashjudy-puts-per-sec` G/M lower end above 1.0 in both runs, at all four hashjudy cells.
- T3, deterministic: the `bytes_per_key` small-array rows read 512 B and 2,944 B `mem_held`.

Reference host (Intel Core i9-12900F) first, two runs. The second host (AMD Ryzen 9 9955HX) is the same target; if its bench lock is not free it is pending and the verdict says so.

**Instruction bounds.** They apply to the x86-64 deterministic, x86-64 smoke and AArch64 Callgrind jobs against main, and to wasm32 and wasm64 fuel against main's run at the merge base, by arm name.

| arms | bound |
|---|---|
| `set_subtree_condense/wide` | ≤ +5.0% |
| `set_subtree_condense/h1`, `strmap_oscillate/routes` | ≤ +1.5% each |
| `strmap_prefix_seek/*`, `set_subtree_boundary_oscillate/*`, `set_insert/random`, `set_refill/random` | ≤ +1.0% each |
| class W, every other arm that is not class R | ≤ +0.5% each |
| class R, read-only arms: every arm whose group name contains `get`, `contains`, `iterate`, `nav`, `prev`, `range`, `count`, `scan`, `cursor`, `prefix_sum`, `prefix_bounded` or `mem_used`, and the C ABI harness's lookup, test, count and iteration arms | ≤ +0.1% each, the standing rule |
| class W as a whole, x86-64 deterministic | the sum of its arms' instruction counts does not rise |
| `map_small_tree/hashjudy` | falls by at least 50% |

Class W is every arm whose measured region can allocate: the insert, remove, churn, oscillate, refill, clear, rebuild, compact, shrink, regrow, collect, clone, subtree, overwrite, update, compare-exchange, drain and reclaim groups of `instructions.rs` on every container, plain and `sync_*`, and the C ABI harness's insert and delete arms. Naming a class rather than a short list is deliberate and is the widest reading of the exemption: #1675 shows the cost is code generation spread over the walks the carve is inlined into, and no run on this base says which. An arm above its bound is a FAIL, whichever class it is in.

**Other bounds, every one of which must hold.**

| instrument | arm or cell | bound |
|---|---|---|
| stress-ng, both hosts | every primary cell-metric (L1b) | not all three of: M/S FASTER or EQUIVALENT; G/S SLOWER; G/M SLOWER |
| stress-ng, both hosts | every primary cell-metric (L2) | G/M upper end not below 0.98 in both runs |
| stress-ng, both hosts | `max-rss`, every cell | G/M lower end not above 1.02 in both runs |
| `compare` | every lookup and iteration cell (C1, C2) | as `scripts/compare_shift.py` states them |
| `memory-budget` | every row | no row rises; the handle's 8 B (`JudyLMemUsed` 728 → 736 B at 1 key, 1,096 → 1,104 B at 20) is the one named cost |
| CI | full workspace tests (`PROPTEST_CASES=500`), Tier-1 Miri, the differential oracle against stock | pass |
| `git diff` | `crates/expanse-capi`, `include/` | empty |

**Reported, not gated.** zmap's peak resident memory on sparse responders, head against base, if its rig is available; the hashjudy cells against stock (G/S), under the labels BEAT (puts lower end above 1.0 and max-rss upper end below 1.0 at all four cells in both runs), NOT MET otherwise. Not predicted to be met.

**Runs, fixed here.** Two runs per host of `run.sh <run> <host> increment`, 12 rounds, analysed by `scripts/diag_increment_analyze.py --l1-separated` with the T2 targets; T1 and the max-rss bound are read from the same artifacts. A void run is discarded, disclosed and repeated; no valid run is repeated or dropped.

**Verdict.** PASS only if every target and every bound holds. Otherwise FAIL: the change is not landed, and the record names the arm or cell that broke its bound. No bound is moved (AGENTS.md §8.19). A PASS with the second host pending is recorded as PASS on the reference host only. On a PASS the pull request carries an `allow-regression:` line naming the arms above the CI gate's thresholds and citing this section and the measuring runs.

## 13. Pre-registration: entering a tree below its one-child top node ([#1682](https://github.com/orieg/expanse/issues/1682), [#1680](https://github.com/orieg/expanse/issues/1680))

A frozen record (AGENTS.md §8.8 commit 2), never reconciled in place with what the runs measure. It lives in `results/root_skip_1682_preregistration.yaml`; its Step 0 bounds are computed by `scripts/root_skip_bounds.py` from committed artifacts. Committed before any engine code for the change.

- **The change:** a tree whose keys share their high bytes is entered at the highest level where they differ, and the one-child branches above that level are not built.
- **Targets:** against main, the sparsematrix `judy` gets and the 4 Mi deletes at 1, 2 and 4 workers; against stock, the `big` sparsematrix gets at 8 workers and the same deletes. Both hosts, two runs each.
- **Not targets:** the `default` sparsematrix gets and the 4 Mi inserts against stock. The Step 0 bounds do not predict them, and the record says so before any run.
- **Bounds:** the suite's L1b and L2, peak memory, instruction counts on every arm, layout pins, the public surface and saved images, as the file states them.

## 14. Pre-registration: a `BranchU` slot bound in the parent edge ([#1679](https://github.com/orieg/expanse/issues/1679))

A frozen record (AGENTS.md §8.8 commit 2), never reconciled in place with what the runs measure. Committed before the engine change and before any measurement of it.

**The change under test.** A plain-tree removal that nulls a slot of a `BranchU` at level 6 or below decides whether the branch is empty or at its demotion floor from a lower bound on the branch's non-null slots kept in the spare aux byte of the parent edge (`aux[6]`), instead of from `BranchU::digits_lower` in the branch's header line. The bound and the edge's `pop0` fall together in the one aux-word store the removal already makes. Inserts are unchanged; a promotion to `BranchU` starts the bound at 0. Level-7 branches and every shared-tree walk keep `digits_lower`. No API, C ABI, saved-image or OCC change. The 32-bit engine is out of scope.

**Observed before this record, and therefore not evidence for it.**
- The 4 Mi delete rate against stock, hot-layout build at `ae81e5b60` (README, "Re-measure: #1864's `BranchU` demotion …"): 0.985–0.989× at W = 1, 0.989–0.995× at W = 2, about 1.03× at W = 4 and 8.
- #1864's estimate that skipping the header line saves about 0.38 simulated L1D misses per delete is a projection from an attribution, not a measurement (AGENTS.md §6). It is not used as a target here, and no wall-clock magnitude is predicted.

**Callgrind predictions** (the `instruction-counts` job, PR head against main; deterministic).
- P1: `map_remove_revgen/gen_256k` and `map_remove_revgen/gen_4m` fall. The removals that null a level-6-or-below `BranchU` slot drop the header load and store and fold the bound into the `pop0` store.
- P2: `map_remove_revgen/gen_1k` does not rise by more than 0.1%. Whether its tree holds a `BranchU` below level 7 is not predicted.
- P3, the bound: every other arm, on every Callgrind job and on wasm fuel, stays within +0.1% of main. No `allow-regression:` line is used. An arm above +0.1% is attributed from a base-against-head profile before any fix (AGENTS.md §6), and a fix is one increment, measured on its own.

**Wall-clock gate**, verbatim from #1679: the stress-ng delete cells' BCa 95% intervals at or above 1.0× stock.
- T1: `sng_judy_4m` `judy-delete-operations-per-sec`, G/S lower end ≥ 1.0 at W = 1 and at W = 2, in both runs on the reference host.
- T2, no losing cell elsewhere: no primary cell-metric of §5 with G/M upper end below 1.0 in both runs, and no `sng_judy_*` delete cell at any size or W with G/S upper end below 1.0 in both runs.
- Instrument, fixed here: as the "Re-measure: #1864 …" record in the README. `run.sh <run> ref increment`, every cell of §5, two runs of 12 rounds. Arms G (this change's head), M (its merge base) and S (stock), G and M built by `scripts/build_layout_lib.sh` with the same flags as that record. Analysis by `scripts/diag_increment_analyze.py --l1-separated --short-window=round` with the four 4 Mi delete cells as `--target`. Host hygiene and void rules as §7. A void run is discarded, disclosed and repeated; no valid run is dropped.
- The second host is not part of this gate. If it is run, its result is reported, not gated.

**Verdict.** PASS only if P1, P3, T1 and T2 all hold. If any fails, the change is not landed and #1679's remaining delete gap is recorded as a characterised limitation, with the numbers. No bound or threshold is moved after a run (AGENTS.md §8.19).

## 15. Pre-registration: process-wide slab pooling behind `slab-pooling` (R6, [#1742](https://github.com/orieg/expanse/issues/1742))

A frozen record (AGENTS.md §8.8 commit 2), never reconciled in place with what the runs measure. Committed after the bounds (`scripts/slab_pooling_bounds.py`, commit 1) and before any code of the change.

**The change under test.** A cargo feature `slab-pooling` on `expanse-trie`, off by default, requiring `std`, forwarded by `expanse-capi`. With it on, the 4 KiB slab pages of the classes of 256 B or less belong to one process-wide arena per class, each behind its own `std::sync::Mutex`, shared by every plain tree in the process; a tree no longer carves pages of its own.
- A tree's per-class freelists stay its hot path: the pop and the push are unchanged. On a freelist miss the tree takes **one** block from its class's arena through an out-of-line call that takes the class lock. Nothing on a read path or on the freelist hit path takes a lock.
- Blocks go back to the arena on `Drop`, `release_free`, `clear` and `shrink_to_fit` (the last two reach it through `release_free`). An arena page whose every block has come back is freed, except that each class keeps at most one empty page cached, so a tree that is created and dropped in a loop does not allocate and free a page per lifetime. A diagnostic call frees the cached pages.
- Arena pages are 4 KiB-aligned, so a returned block finds its page by masking its address. Pages are allocated uninitialised; a block is zeroed when it is handed out, as every block is today.
- A tree that has taken an arena block is refused by `defer_to`, as a tree that carved a page is today, so shared (`Sync*`) trees are untouched. A tree dropped while it still holds live blocks (a panic mid-operation) leaves those blocks, and so their pages, in the arena; every container frees its nodes before its allocator drops.
- With the feature off no line of the compiled code changes.

**Observed before this record, and therefore not evidence for it.** The per-class census of one array on main `26554c53e` (the inputs of `CENSUS_MAIN`); the small-array table pinned in `crates/expanse-capi/tests/test_judyl_small_array_bytes.rs`; the §12 increment's FAIL, which removed most of the per-array floor with a 512 B first page and lost 2–7% on the plain `judy` delete cells.

**Derived, not measured** (`python3 scripts/slab_pooling_bounds.py`, bytes per array held from the allocator; identical arrays of the keys `(i + 1) · 0x9E3779B97F4A7C15`, built and kept, then counted):

| arrays × keys | main | pooled | main / pooled | X1 | X1 + pooled |
|---|---:|---:|---:|---:|---:|
| 100,000 × 1 | 4,808 | 728.26 | 6.602 | 512 | 512 |
| 100,000 × 10 | 21,192 | 1,153.02 | 18.380 | 512 | 512 |
| 100,000 × 20 | 21,576 | 1,537.02 | 14.038 | 512 | 512 |
| 100,000 × 31 | 21,704 | 1,665.02 | 13.035 | 512 | 512 |
| 20,000 × 50 | 29,384 | 2,666.00 | 11.022 | 29,384 | 2,666.00 |
| 10,000 × 100 | 30,408 | 5,055.81 | 6.014 | 30,408 | 5,055.81 |

X1 is `expanse-capi`'s `small-array-fast-path`: at 31 keys or fewer an array is one 512 B box with no tree, so pooling is predicted to change nothing there, and above that band X1 delegates to the mainline map.

**Bars, every one of which must hold for a deterministic PASS.**
- **B1, census.** A counting global allocator, one process, the arrays built through `JudyLIns` and kept: pooled bytes per array at most one tenth of main's at 100,000 × 10 and 100,000 × 20. Falsifier: either ratio below 10.
- **B2, X1 band.** With `small-array-fast-path` on, pooled and unpooled bytes per array are equal at 1, 10, 20 and 31 keys; above the band, X1 + pooled at most one quarter of X1 at 20,000 × 50 and 10,000 × 100. Falsifier: any difference inside the band, either ratio above the band below 4. <!-- docs-lint: allow (a ratio, not a duration) -->
- **B3, no leak.** On the feature build, after `JudyLFreeArray` on every array, after `clear`, after `shrink_to_fit` on an emptied map, after `release_free` on a partly emptied map, and after removing every key and dropping: the arena holds no block that no tree owns, and after the diagnostic release of cached pages the process's live bytes are back to their value before the build. Each of these is a test, and each test is shown to fail with the block return removed from the path it covers (§2.3 fail-then-pass, recorded in the pull request).
- **B4, default build.** Callgrind, x86-64, the workspace `bench` profile: every arm of `crates/expanse/benches/instructions.rs` and `crates/expanse-capi/benches/vs_stock.rs` retires exactly as many instructions at the change's head as at its merge base. Falsifier: any arm differs.
- **B5, feature build.** The same harnesses, head with `slab-pooling` against head without: no arm rises by more than 5.0%; every read-only arm (class R of §12) within 0.1%; `map_small_tree/hashjudy` falls. Expected losses: arms that grow trees pay one call and one uncontended lock per freelist miss, so the insert, refill, regrow and bulk-construction arms are expected to rise. Their magnitudes are not predicted.
- **B6, resident memory.** `scripts/memprobe.c` against libexpanse built from the head with and without the feature, one fresh process per shape and arm, Linux: RSS per array after the build phase, pooled at most one fifth of unpooled at 100,000 × 1 on `[0, 500)`, and at most one eighth at 100,000 × 20 on `[0, 500)` and 100,000 × 10 on `[0, 100,000)`. Falsifier: any ratio short of its bar. This is a count of resident pages, not a timing, so it carries no interval and may run on a shared build host.
- **CI-equivalent gates** on the build host: fmt, clippy `-D warnings` with and without the feature, the workspace tests (`PROPTEST_CASES=500`, `expanse-php` and `expanse-py` excluded as AGENTS.md §5 states), the feature build's tests, and the Tier-1 Miri filter with the feature on.

**Reported, not gated here.** Every pooled census cell against its prediction above (the model holds within 5% or the deviation is stated); `bytes_held` and `census` of a pooled tree; the feature build's arm-by-arm Callgrind table.

**Wall clock, pending.** Not run for this record and not part of its verdict. When run, on the reference host only, as the §12 record: `run.sh <run> ref increment`, two runs of 12 rounds, G the head built by `scripts/build_layout_lib.sh` with the trie feature `slab-pooling`, M the head built without it, S stock; analysed by `scripts/diag_increment_analyze.py --l1-separated` with the four `sng_sm_hashjudy_*` cells as targets. Its targets: `hashjudy-puts-per-sec` G/M lower end above 1.0 and `max-rss` G/M upper end below 1.0 in both runs at all four hashjudy cells. Its bound: every other primary cell-metric G/M upper end not below 0.98 in both runs (L2 of §12). No speedup is predicted numerically.

**Verdict.** Deterministic PASS only if B1–B6 and the CI-equivalent gates all hold; the change then goes to a draft pull request with the wall-clock run stated as pending. Otherwise FAIL: nothing is pushed, and the record names the bar that broke. No bar is moved after a measurement (AGENTS.md §8.19).

### 15.1 Outcome: FAIL

The §15 record above stands unedited; this states what the runs gave against it. Artifact: `results/slab_pooling_1742/summary.json` and the four Callgrind tables beside it (measured: build host 2x Xeon E5-2697 v4, the commit that adds them; no timing is published).

- **B1 PASS.** Bytes per array, main / pooled: 21,192 / 1,153.02 at 100,000 × 10 (18.38), 21,576 / 1,537.02 at 100,000 × 20 (14.04). Every pooled cell equals the derived figure at 1 to 31 keys; at 50 and 100 keys it sits 4.95% and 2.6% above it.
- **B2 PASS.** 512 B per array in both builds at 1, 10, 20 and 31 keys; above the band X1 / X1 + pooled is 9.03 at 20,000 × 50 and 5.42 at 10,000 × 100.
- **B3 PASS.** Each of the three return sites removed in turn fails a test: from `release_all_unused` the clear, shrink and threaded scenarios; from `release_free`'s pooled branch the `release_free` scenario and its unit test; from `Drop` both `JudyLFreeArray` census tests and every scenario that drops a tree.
- **B4 FAIL as worded.** 9 `instructions` arms and 4 `vs_stock` arms differ between the merge base and the head's default build, by at most +0.014%. The disassembly of both default binaries is identical once addresses and LLVM's anonymous-symbol hashes are normalised, so the differences come from addresses, not code; the bar asked for exact equality and is not moved.
- **B5 FAIL.** Eleven arms rise above +5.0% with the feature on: `judyl_free` +17.0%, `judy1_free` +16.4%, `judysl_free` +7.0% (each in both linkages), `map_compact_drained` +7.5%, `set_compact_drained` +6.2%, `set_rebuild_drained` +6.1%, `map_regrow_after_shrink` +5.6%, `strmap_raw_insert clean` +5.2%. Class R arms stay within 0.1%; `map_small_tree/hashjudy` falls 73.6%.
- **B6 PASS.** RSS per array after the build, unpooled / pooled: 6.45 at 100,000 × 1, 13.67 at 100,000 × 20, 17.63 at 100,000 × 10 on `[0, 100,000)`.

The wall-clock run was not dispatched. The losing arms free or move whole trees").
Artifact to commit beside it: results/slab_pooling_1742/profile.json (scratchpad r6_profile.json).

The wall-clock run was not dispatched.

**Attribution.** A per-function Callgrind profile of the head's default and pooled builds, same commit, splits every losing arm's delta by mechanism to within 0.2% (`results/slab_pooling_1742/profile.json`, same build host). The class lock is not the cost: its lock, unlock and poison check come to about 15 instructions per acquisition, and on `judyl_free`, which locks once per class, the mutex totals 238 instructions. Two per-block costs carry the losses.

- **Return.** `give` takes the lock once per class chain and then walks the chain, updating each block's page header, at 16.3 to 16.5 instructions per block. The unpooled build frees whole pages instead. 9,145 blocks give `judyl_free` its +150,780; 90,675 give `map_compact_drained` +1,492,085, against 403,067 of page zeroing it no longer does.
- **Take.** On a freelist miss `take` hands out one block per call at 71 to 77 instructions, where the unpooled build carves a whole page into the tree's freelist and zeroes it. `strmap_raw_insert clean` takes 51,998 blocks (+3,960,275) and saves 1,782,085 of zeroing; `map_insert linear_leaf` takes 5,217 and falls 3.5%, so the take side loses only where a small class misses many times per page.
- **Unattributed.** In `map_regrow_after_shrink` the caller `map_insert_with_path_flat` rises by 1,190,612 instructions with no source change; its disassembly was not read.

Handing out several blocks per lock would reach the take side only (unmeasured). Derived from the figures above: `judyl_free` and `judy1_free` stay within +5.0% only if the return walk falls below about 4.9 instructions per block, under a third of what was measured, so a take-side retry measured against the §15 bars fails B5 on the free arms.

The change is not landed: the bounds script and these artifacts are, the engine code is not.

The B2 line of §15 carries a `docs-lint: allow` comment (its "one quarter" is a ratio); it is the only byte added to the record above.

## 16. Pre-registration: per-tree `512 B` shared multi-class root-leaf nursery `SlabPage` ([#1742](https://github.com/orieg/expanse/issues/1742))

A frozen record (AGENTS.md §8.8 commit 2), never reconciled in place with what the runs measure. Committed after the math-first bounds (`scripts/root_leaf_nursery_bounds.py`, commit 1) and before any engine code of the change.

- **Novelty tier claimed:** `Engineering` — integrates a per-tree `512 B` shared multi-class nursery `SlabPage` (`NURSERY_PAGE_SIZE = 512`, `NURSERY_CLASS = usize::MAX`, inverse diagnostic feature `ablation-no-slab-nursery`) dedicated to plain-tree (`OCC = false`) root-leaf allocations (`alloc_root_leaf*` in `crates/expanse/src/{alloc,map,set}.rs`).
- **Mechanism and codegen isolation (`#1675`):**
  - `alloc_raw_body!`, `free_raw`, all trie node/leaf walks (`mutate.rs`, `mutate_map.rs`), all shared (`Sync*`) root-leaf and OLC monomorphs, and `size_of::<ExpanseMap>()` (`712 B`) stay untouched; nursery metadata (`nursery_bump`, `nursery_count`, `nursery_classes`) fits inside `SlabPage`'s existing `64 B` (`CACHE_LINE`) header (`size_of::<SlabPage>() <= 64`).
  - No thread-local storage (`0` `%fs:` reads) and no cross-tree locks: outgrown root-leaf nursery blocks recycle on the tree's own `freelists[class]` (preserving 2-instruction inline pops on `0 <-> 1` oscillation), and `Drop` / `clear` / `shrink_to_fit` deallocate the `512 B` page directly to the global allocator with zero retained process memory.
  - For `ExpanseSet`, prefix reclamation reuses `[64..280)` (`216 B >= 192 B`) at `pop = 16 -> 17` while `[280..408)` (`128 B`) is the sole live block, keeping all `1..=31`-key `ExpanseSet` root-leaf classes inside one `512 B` nursery page.
  - At `pop = 31 -> 32` (`promote_leaf` to `Root::Tree`), when the system-allocated 31-key root leaf (`512 B` on `ExpanseMap`, `256 B` on `ExpanseSet`) is the handle's sole live allocation (`0` live nursery blocks), `retire_nursery_if_sole_live` unlinks the nursery blocks from `freelists` and frees the `512 B` nursery page before trie construction, leaving every standalone `N >= 32` tree with `0` nursery bytes and `mem_held()` identical to `main`.
- **Substitution-twin winning regime (`ablation-no-slab-nursery`):** on a single standalone plain tree that grows monotonically from empty past `31` keys into a large population (`N >= 10,000`, e.g. `map_insert/random`) and subsequently touches all five raw root-leaf classes (`16, 32, 64, 128, 192 B`) as trie leaves, the `4 KiB`-only twin avoids the transient `512 B` nursery `alloc_zeroed` + `dealloc` across `pop = 31 -> 32` (`~1` allocator round-trip per tree, bounded within `<= +0.10%` under `N4`).

**Derived predictions** (`python3 scripts/root_leaf_nursery_bounds.py`):

| `JudyL` keys | `main` total B (blocks) | nursery total B (blocks) | total ratio | `main` `mem_held` B | nursery `mem_held` B | carve link stores | zeroed slab B |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 1 | 4,808 (2) | 1,224 (2) | 3.928× | 4,096 | 512 | 251 → 0 | 4,112 → 512 |
| 10 | 21,192 (6) | 1,224 (2) | 17.314× | 20,480 | 512 | 488 → 0 | 20,912 → 512 |
| 20 | 21,576 (7) | 1,608 (3) | 13.418× | 20,864 | 896 | 488 → 0 | 20,912 → 512 |
| 31 | 21,704 (7) | 1,736 (3) | 12.502× | 20,992 | 1,024 | 488 → 0 | 20,912 → 512 |

**Deterministic gates, every one of which must hold (`PASS` iff `N1` through `N4` all hold on the PR's full CI run):**
- **N1, exact byte & block census.**
  - `crates/expanse-capi/tests/test_judyl_small_array_bytes.rs` pins `(1, 1_224, 2)`, `(10, 1_224, 2)`, `(20, 1_608, 3)`, `(31, 1_736, 3)` on the default build and `(1, 4_808, 2)`, `(10, 21_192, 6)`, `(20, 21_576, 7)`, `(31, 21_704, 7)` under `ablation-no-slab-nursery`, with `live() == (0, 0)` after both `JudyLFreeArray` and key-by-key `JudyLDel`.
  - `crates/expanse/examples/bytes_per_key.rs` (`memory-budget` CI job) enforces `(1, 16, 512)` and `(20, 384, 896)` on the small-array rows, with `0.00 B/key` delta on every `1k..2M` distribution row.
  - `size_of::<ExpanseMap>() == 712`, and a standalone `ExpanseMap` or `ExpanseSet` promoted to `>= 32` keys holds `nursery_bytes == 0`.
- **N2, reclamation & fail-first discrimination.** `test_intmap_drain_release`, `test_strmap_drain_release`, `test_mem_held`, `no_heap_churn`, and Tier-1 Miri (`with_pooling()`) pass with `c.used() == bytes_in_use()` and `c.held() == bytes_held()`; fail-first discrimination (§2.3) is demonstrated and recorded in the PR body.
- **N3, targeted small-array Callgrind reductions.**
  - `map_small_tree/hashjudy` (`benches/instructions.rs`, workload: `core_instructions`) retires **`<= 0.35 ×`** `main`'s instructions (`>= 65.0%` reduction).
  - `judyl_small_array_expanse` and `judyl_small_array_expanse_dl` at `k1`, `k10`, `k20`, and `k31` (`benches/vs_stock.rs`, workload: `capi_vs_stock`) each retire **strictly fewer instructions than `main` (`< 0.0%`)**, and `map_oscillate/random` and `set_oscillate/random` each retire **`<= 0.0%`** vs `main`.
- **N4, one-sided `<= +0.10%` untargeted upper bound.** Every other arm across `instructions`, `vs_stock` (including `k32` and `k64`), `search_instructions`, `rmw_instructions`, `smoke_instructions` (x86-64 and AArch64), and `wasm-fuel` (`wasm32` and `wasm64`) stays within **`<= +0.10%`** of `main`, with **zero `allow-regression:` overrides**.

**Wall-clock follow-up.** Reference-host `stressng_comparison` (`sng_sm_hashjudy_default`, `sng_sm_hashjudy_big`, and `L1b`/`L2` on `sng_judy_*`) and reference-host `vs_stock` re-measurement remain gated on a separate reference-host run; `docs/BENCHMARKING.md` notes that the reference-host `vs_stock` small-array rows (`efc59aed`) predate this change (§8.7). If any of `N1`–`N4` fails, the change is not merged and no bound is moved (§8.19).
