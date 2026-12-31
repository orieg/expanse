# Benchmarking Guidelines

> Canonical benchmarking doc. Design targets: [ARCHITECTURE.md](ARCHITECTURE.md) §6 · Testing: [TESTING.md](TESTING.md) · CI: [CI.md](CI.md)

Performance claims are this project's reason to exist, so they follow the strictest discipline in the repo: **no claim without a measurement, no measurement without methodology.**

## Harness and metrics

- Criterion benches live in `crates/expanse/benches/`; C-comparison benches drive both sides through the C surface once `expanse-capi` exports it.
- Key distributions: the same matrix as [TESTING.md](TESTING.md) (sequential, random, clustered, sparse/pathological, boundary) — performance work that only measures random keys is rejected.

| Metric | Definition |
|---|---|
| Lookup latency | ns/op, hit and miss measured separately, per distribution × population size |
| Insert/delete throughput | Mops/s, cold-build and steady-state (interleaved ins/del) measured separately |
| Memory footprint | bytes/key at population checkpoints, via allocator instrumentation (counting `GlobalAlloc` wrapper), cross-checked against `MemUsed` |
| Scan throughput | keys/s for full-order iteration |

## Which instrument fits the change

| The change | Primary instrument |
|---|---|
| Removes work — fewer comparisons, fewer allocations, shorter descent | Callgrind instruction count |
| Reshapes the code of a lookup — branch form, inlining, layout, dispatch — without removing a step of the descent | Cycles on the reference host in the release layout ([rule 20](#methodology-rules-binding)); the instruction count is the alarm, not the verdict |
| Overlaps or hides stalls — memory-level parallelism, batching, prefetch, TLB/page-size work | Wall clock with BCa 95% CIs on the reference host |
| Changes what memory is touched, not how much work is done — node layout, address-dependency chains, terminal search shape | Hardware counters on the reference host (`/benchmark point_lookup_counters`); Callgrind's modelled cache columns for the machine-independent half; see [Hardware counters and cache simulation](#hardware-counters-and-cache-simulation) |
| Both | Both; state which the claim rests on |
| Touches the wasm surface or is measured on a wasm target | wasmtime fuel via `scripts/wasm_fuel.py` (exact, per executed wasm instruction, gated in CI); see [`benchmarks/wasm/`](benchmarks/wasm/README.md). Callgrind cannot see a `.wasm`, and V8 wall clock on a shared runner gates nothing |

Callgrind cannot see TLB misses, memory-level parallelism or frequency effects. It is the right instrument because it ignores them, and the wrong one when they are the point. For a latency-hiding change a flat or increased instruction count is the expected shape, not a failed optimisation.

Wall clock is not a licence: the quiet-host and provenance requirements in [Methodology rules](#methodology-rules-binding) apply unchanged. See the `memcmp` episode below — a 7–11% lookup win a second run erased.

Three cases in this repo:

- **Work removed.** The three engine optimisations at §"Instruction counts": 2.3%–17.0% fewer instructions across all 14 arms.
- **Retracted — the two halves are different experiments.** (workloads differ: `capi_vs_stock` vs `capi_bench_vs_libjudy`) This entry previously read "libexpanse retires 0.55× the instructions of stock libjudy on random 1M lookup and is 1.11× slower in wall clock. The arm is memory-latency-bound." Neither half describes the other's workload. The instruction figure is `judyl_get/random_big` in [`vs_stock.rs`](../crates/expanse-capi/benches/vs_stock.rs): **1.5M keys, all 1.5M probed once, value slot dereferenced**. The wall-clock figure is [`bench_vs_libjudy.rs`](../crates/expanse-capi/examples/bench_vs_libjudy.rs): **1M keys, 4,096 distinct probes sampled with replacement, eight passes, pointer returned but not dereferenced** — a working set of roughly 2 MiB against a 30 MiB L3, i.e. cache-resident, not memory-latency-bound. Probe cardinality differs by 366×. There is no arm on which both were observed.
  The "memory-latency-bound" clause additionally asserted a microarchitectural cause with no counter behind it, which [AGENTS.md](../AGENTS.md) §8.9 forbids: no `perf stat` run exists anywhere in this repository. Tracked in [#453](https://github.com/orieg/expanse/issues/453) and [#454](https://github.com/orieg/expanse/issues/454).
- **Measured negative.** Software prefetch in the descent loops ([HARDWARE.md](HARDWARE.md) §1.5) was a no-op: prefetch distance cannot be predetermined inside a dependent chain. That closes prefetch within one lookup, not overlapping stalls across independent lookups.
- **Open, and owed.** The batched descent ([ALGORITHMS.md](ALGORITHMS.md) §4c, [#430](https://github.com/orieg/expanse/issues/430)) overlaps those stalls *across* independent lookups. Its mechanism-side quantity — mean descents in flight — is measured and machine-independent; whether that converts into elapsed time is not, and is the second row of the table above. Nothing has been measured for it on the reference host, so **no speed claim for `get_batch` / `contains_batch` is on the record**, and an instruction-count increase on the batched arms is the expected shape rather than a regression. What settles it is `batch_lookup`, either from a maintainer PR comment:

  ```text
  /benchmark batch_lookup
  ```

  or directly on the reference host:

  ```bash
  cargo bench -p expanse-trie --bench batch_lookup
  ```

  The `scalar` arm in each group is the twin; `batch/1` is the driver at one lane, which separates its bookkeeping from the interleaving. A width wins only if its BCa 95% CI lower bound (`scripts/bca_bootstrap.py`) clears the `scalar` arm on `cold_dram` **and** it does not regress the cache-resident `warm` control — a gain on one bought with a loss on the other is a trade to state, not a win. The `cold_dram` population also sits far past STLB reach, so a result there mixes DRAM latency with page-walk cost; it does not attribute cleanly to DRAM alone.

Also available: `bca_bootstrap.py` for any continuous metric reaching a published claim; the Callgrind L1/LL/RAM columns, which do exist; and `perf stat` counters via the `point_lookup_counters` suite.

**Cache simulation is on.** `iai-callgrind-runner` defaults `CACHE_SIM = true`, which is why `Estimated Cycles` (`L1 + 5·LL + 35·RAM`) differs from `Instructions`. The harnesses state the flag rather than inherit it, so a dependency bump cannot silently turn the instrument off.

What the simulated columns can and cannot answer is a narrower point, and the one that matters. The runner fixes the modelled hierarchy at I1/D1 32 KiB 8-way and **LL 8 MiB** 16-way, deliberately, so counts stay comparable across machines. That is not the reference host, whose L3 is 30 MiB. The columns answer "how does this behave on a standard modelled hierarchy"; they cannot locate the host's L3 cliff or attribute a wall-clock stall to it. That gap is what `point_lookup_counters` exists for. See [#455](https://github.com/orieg/expanse/issues/455).

### Measured: libexpanse vs stock libjudy

Two runs of the harness on the reference host, same commit, same harness (workload: `capi_bench_vs_libjudy`). Ratios are `expanse_dl / stock`; below 1.000 means libexpanse is faster. `expanse_dl` is the like-for-like arm — both sides `dlopen`'d through the identical C surface. Stock is Ubuntu 24.04's `libjudydebian1` 1.0.5-5.1build1, the package CI installs, pinned by hash in `scripts/bench_host/toolchain.env`. libexpanse is the plain release build, the one a source build reproduces; [`results/vs_libjudy_remeasure_preregistration.yaml`](../results/vs_libjudy_remeasure_preregistration.yaml) fixed that choice, the predictions and the outcome rule before any build. A cell is a win or a loss when both runs' intervals are on that side of 1.000, and a boundary otherwise. The last column is the figure this table carried before, at `a26609bb`; it is superseded, kept beside its replacement so the change is visible (AGENTS.md §8.7).

| dist | pop | metric | run 1: ratio [BCa 95% CI] | run 2: ratio [BCa 95% CI] | verdict | superseded (`a26609bb`, runs 1 / 2, verdict) |
|---|---:|---|---|---|---|---|
| `sequential` | 100,000 | ins | 0.510 [0.505, 0.519] | 0.508 [0.502, 0.514] | win | 0.543 [0.533, 0.551] / 0.532 [0.523, 0.541], win |
| `sequential` | 100,000 | get | 1.215 [1.208, 1.219] | 1.233 [1.229, 1.238] | **loss** | 1.225 [1.219, 1.234] / 1.214 [1.210, 1.221], **loss** |
| `sequential` | 1,000,000 | ins | 0.440 [0.437, 0.443] | 0.436 [0.435, 0.439] | win | 0.440 [0.437, 0.448] / 0.430 [0.427, 0.436], win |
| `sequential` | 1,000,000 | get | 0.985 [0.981, 0.989] | 0.982 [0.977, 0.985] | win | 0.992 [0.988, 1.003] / 0.988 [0.983, 0.996], boundary |
| `random` | 100,000 | ins | 0.927 [0.923, 0.931] | 0.924 [0.919, 0.928] | win | 0.951 [0.933, 0.975] / 0.953 [0.934, 0.976], win |
| `random` | 100,000 | get | 1.064 [1.060, 1.067] | 1.067 [1.065, 1.069] | **loss** | 1.115 [1.113, 1.117] / 1.113 [1.109, 1.117], **loss** |
| `random` | 1,000,000 | ins | 0.807 [0.802, 0.809] | 0.809 [0.807, 0.810] | win | 0.832 [0.829, 0.841] / 0.830 [0.827, 0.834], win |
| `random` | 1,000,000 | get | 0.863 [0.859, 0.866] | 0.872 [0.869, 0.874] | win | 0.896 [0.892, 0.899] / 0.894 [0.883, 0.898], win |
| `clustered` | 100,000 | ins | 0.885 [0.876, 0.893] | 0.814 [0.804, 0.824] | win | 0.876 [0.872, 0.883] / 0.883 [0.875, 0.893], win |
| `clustered` | 100,000 | get | 0.990 [0.981, 0.995] | 0.997 [0.994, 0.999] | win | 1.006 [1.004, 1.008] / 1.004 [1.000, 1.006], boundary |
| `clustered` | 1,000,000 | ins | 0.895 [0.892, 0.899] | 0.830 [0.828, 0.832] | win | 0.905 [0.901, 0.910] / 0.904 [0.902, 0.907], win |
| `clustered` | 1,000,000 | get | 1.013 [1.012, 1.016] | 1.014 [1.012, 1.016] | **loss** | 1.044 [1.039, 1.048] / 1.041 [1.038, 1.053], **loss** |

*(measured: Intel Core i9-12900F reference host, P-cores, `powersave` governor, `c3ec4534`, rustc 1.98.1; 15 paired rounds per run, 50% hit rate, `2 × population` distinct probes at reuse 1.0; one load window per cell, worst foreign load 0.01 core-equivalents across both runs. Superseded column: `a26609bb`, `performance` governor, runs [46219824728](https://github.com/orieg/expanse/actions/runs/46219824728) and [46219986645](https://github.com/orieg/expanse/actions/runs/46219986645), [`results/stock_library/vs_libjudy_a26609bb_ubuntu2404_run1.json`](../results/stock_library/vs_libjudy_a26609bb_ubuntu2404_run1.json) and [`_run2`](../results/stock_library/vs_libjudy_a26609bb_ubuntu2404_run2.json). Two sessions are not a paired comparison (rule 18), so no difference between the columns is claimed.)*

Per-round ratios, every interval with the construction that produced it, the per-cell load windows, the stock build's hash and the byte counts are committed in [`results/baseline_vs_libjudy.json`](../results/baseline_vs_libjudy.json) (run 1) and [`results/baseline_vs_libjudy_run2.json`](../results/baseline_vs_libjudy_run2.json) (run 2), folded by `scripts/harvest_vs_libjudy.py`, so each figure here can be re-derived with `scripts/bca_bootstrap.py` without re-running the benchmark.

**Nine wins, three losses.** Every insert cell wins, and random 1M, sequential 1M and clustered 100k `get`. The losses are sequential 100k `get`, 1.215 [1.208, 1.219] and 1.233 [1.229, 1.238]; random 100k `get`, 1.064 [1.060, 1.067] and 1.067 [1.065, 1.069]; and clustered 1M `get`, 1.013 [1.012, 1.016] and 1.014 [1.012, 1.016]. The clustered 100k `get` win is inside the noise: a byte-identical copy of the same library, run in the same session, reads 0.996 and 0.997 and is a boundary. Predictions: P1 (sequential and random 100k `get` stay losses), P2 (the six inserts and random 1M `get` stay wins) and P4 (no new lookup loss in the release build) hold; P3 (clustered 1M `get` is not a loss) is refuted. In run 2 both clustered `ins` cells read lower than in run 1 (0.814 and 0.830 against 0.885 and 0.895); stock is what moved, 19.4 to 21.1 ns and 19.4 to 20.9 ns, while libexpanse held at 17.1 ns and 17.4 to 17.3 ns ([`run1-P.txt`](../results/vs_libjudy_remeasure/run1-P.txt), [`run2-P.txt`](../results/vs_libjudy_remeasure/run2-P.txt)), and the identical copy's runs do not repeat it. The spread between runs is larger than either interval; its cause is unmeasured. Both runs are wins.

**Where the lookup losses come from (#1759).** Hardware counters per lookup on the harness's own get loop, three runs of 10 paired processes per cell, 50% hits, `expanse_dl` minus stock, against the same Ubuntu package (workload: `capi_bench_vs_libjudy`). Rule and predictions were fixed before any run in [`results/judyl_get_1759_preregistration.yaml`](../results/judyl_get_1759_preregistration.yaml): a top-down category carries a cell iff its interval's lower end is at least half the mean cycle difference in every run. Lowest run mean to highest, BCa 95% intervals per run in the artifact:

| dist | pop | verdict (`perf stat` counters, `cpu_core`) | cycles | instructions | `topdown-fe-bound` (cycles) | `topdown-bad-spec` (cycles) | `topdown-be-bound` (cycles) | `br_misp_retired.all_branches` |
|---|---:|---|---|---|---|---|---|---|
| `sequential` | 100,000 | `topdown-fe-bound` | +12.71 to +13.28 | −11.89 to −11.87 | +21.49 to +21.81 | +0.52 to +0.76 | −5.81 to −5.28 | +0.327 to +0.329 |
| `random` | 100,000 | `MIXED` (front end, bad speculation) | +12.48 to +13.30 | −29.73 | +38.63 to +39.04 | +10.65 to +10.90 | −31.37 to −30.96 | +0.534 to +0.536 |
| `clustered` | 1,000,000 | `NOT_REPRODUCED` (two of three cycle intervals contain 0) | +1.51 to +2.64 | −0.94 to −0.51 | +13.59 to +13.76 | −3.87 to −3.52 | −7.70 to −6.53 | +0.026 |

*(measured: Intel Core i9-12900F reference host, P-cores, `6362f3376`; [`results/judyl_get_counters_6362f3376.json`](../results/judyl_get_counters_6362f3376.json) from [`results/judyl_get_counters/`](../results/judyl_get_counters/), `scripts/judyl_get_counters_analyze.py`; every counter 100% running, worst foreign load 0.16 core-equivalents. The probe vector is run 20 times at 100,000 keys and 3 times at 1,000,000, where the timed mode runs it once.)*

libexpanse retires fewer instructions and spends more cycles front-end bound (`topdown-fe-bound`) on all three. Predictions: the cost above zero on all three cells (P0) is falsified by the clustered cell; front end on both 100,000-key cells (P1) holds, though on `random` bad speculation also clears the bar; back end on none (P2) holds; **no more mispredicts than stock (P3) is falsified on all three**; the sequential loss present at 100% and at 0% hits (P4) holds. On the two 100,000-key cells the extra mispredicts are mostly on lookups that hit: at 100% hits libexpanse mispredicts 0.399–0.402 more branches per lookup on `sequential` (stock: 0.000) and 0.788–0.790 more on `random`, against 0.013–0.015 and 0.235–0.238 at 0% hits (`br_misp_retired.all_branches`). It also takes 17.0 branches per lookup against stock's 8.5 on `sequential`, and 14.6 against 9.2 on `random` (`br_inst_retired.near_taken`, 50% hits, run 1). How much of the front-end share follows from the mispredicts is unmeasured.

**Which branches mispredict (diagnostic).** Precise samples of libexpanse's own code in the same get loop, three repeats per cell that agree within 0.03 per lookup on every site named here, in mispredicts per lookup (workload: `capi_bench_vs_libjudy`; `br_misp_retired.all_branches`; sites named from the disassembly of libexpanse at the commit):

| dist, 100,000 keys | hits | in `JudyLGet` | sites |
|---|---:|---:|---|
| `sequential` | 100% | 0.395–0.399 | `BranchL3` `digits[0] == digit`: 0.395–0.399, which is all of them |
| `sequential` | 50% | 0.850–0.852 | `BranchL3` presence filter 0.352–0.365, `digits[0] == digit` 0.322–0.336, `BranchB` bitmap test 0.156–0.161 |
| `sequential` | 0% | 0.334–0.336 | `BranchL3` presence filter 0.332–0.334 |
| `random` | 100% | 1.210–1.217 | leaf population below 3 (`map_keys_offset`) 0.342–0.353, leaf key 0 equal 0.282–0.287, node-form dispatch 0.212–0.229, `BranchU` child is a `BranchU` 0.126–0.130, leaf key 1 equal 0.125–0.127 |
| `random` | 50% | 1.349–1.356 | node-form dispatch 0.409–0.416, leaf population below 3 0.297–0.306, leaf key 0 equal 0.142–0.150, leaf key 1 equal 0.145–0.149, `BranchU` child is a `BranchU` 0.129–0.131 |
| `random` | 0% | 1.083–1.095 | node-form dispatch 0.556–0.586, leaf population below 3 0.201–0.216, `BranchU` child is a `BranchU` 0.136–0.138 |

*(measured: Intel Core i9-12900F reference host, CPU 2, `6362f3376`; [`results/judyl_get_branch_sites_6362f3376.json`](../results/judyl_get_branch_sites_6362f3376.json), `scripts/judyl_get_branch_sites.sh` and `.py`. The per-lookup totals match the counter runs above: 0.85 and 0.40 on `sequential`.)*

On `sequential` the digit compare costs 0.322–0.336 mispredicts per lookup at 50% hits, the size of the whole excess over stock (+0.327 to +0.329); stock's own sites were not sampled, so this is a match in size and not an attribution of the difference. It is not the whole loss: at 0% hits libexpanse mispredicts 0.013–0.015 more than stock and still spends 8.5–8.8 more cycles, with `topdown-fe-bound` 10.4–10.9 cycles higher (`br_misp_retired.all_branches`, `topdown-fe-bound`). There the difference is 6.6 more taken branches per lookup (`br_inst_retired.near_taken`), and which of them cost cycles is unmeasured. The `BranchL3` path takes three branches per digit-0 hit (the compare, a jump to the shared slot arithmetic, the jump back to the dispatch), 5.2–5.3 of the 16.2–16.3 taken branches per lookup at 100% hits on `sequential`; the dispatch jump is another 3.9–4.0.

**A branch-free `BranchL3` step: measured, rejected.** [`results/judyl_get_l3_select_preregistration.yaml`](../results/judyl_get_l3_select_preregistration.yaml) bounded a rewrite of that arm in `get::locate_slot` (no presence filter, the slot computed, one compare) to no arm above +0.1%. Callgrind, `.so` `JudyLGet` against main: sequential −2.14%, clustered −1.37%, **random +0.82%**; the one further form the file allows reads −3.57%, −1.85%, **+0.82%**. CI counts `blobmap_get/random` +0.47% and the two `blobmap_compact` arms +0.26%. The random cost is one instruction per lookup; in the first form's library it is an alignment `nop` ahead of the `BranchU` loop of the same function, placed there because the code before it changed size. Both forms fail the bound, so neither was timed and neither is merged; whether fewer mispredicts would have paid in cycles is unmeasured. *(measured: Callgrind, `cd4712ca5` against the candidate, CI run [46293678179](https://github.com/orieg/expanse/actions/runs/46293678179); [`results/judyl_get_l3_select_result.json`](../results/judyl_get_l3_select_result.json); workload: `capi_vs_stock`)*

**The same step behind a loop-free `BranchU` step: measured, rejected.** [`results/judyl_get_placement_preregistration.yaml`](../results/judyl_get_placement_preregistration.yaml) allowed one form: the `BranchU` arm as two steps in line with no loop to align, plus the select. On x86-64 it meets the bound on every arm counted, `.so` `JudyLGet` sequential −1.43%, random −2.75%, clustered −0.51%, and the walk holds no `nop`. **On AArch64 it fails**: `judyl_get` sequential +2.19%, clustered +1.72%, random +1.52% against the bound of +0.1%. The select alone left these AArch64 arms flat or lower (CI run [46293678179](https://github.com/orieg/expanse/actions/runs/46293678179)); which AArch64 instructions the loop-free step adds was not read. Nothing was timed and nothing is merged. *(measured: Callgrind, main against `3e8b039e2`, x86-64 container and the CI Neoverse N2 job of PR 1829; [`results/judyl_get_placement_result.json`](../results/judyl_get_placement_result.json); workload: `capi_vs_stock`)*

**Both steps on x86-64 only: instruction bounds met, rejected on cycles.** [`results/judyl_get_x86_preregistration.yaml`](../results/judyl_get_x86_preregistration.yaml) kept main's code on every other target. In CI no arm rises above +0.002% and no AArch64 arm moves (run [46317711846](https://github.com/orieg/expanse/actions/runs/46317711846)). On the reference host, three pairs of main and head runs in alternating order, head minus main, `expanse_dl`, lowest pair mean to highest (workload: `capi_bench_vs_libjudy`):

| cell | hits | instructions | cycles | `br_misp_retired.all_branches` | `topdown-bad-spec` (cycles) | `topdown-fe-bound` (cycles) |
|---|---:|---:|---:|---:|---:|---:|
| `sequential` 100k | 50% | −5.0 | **+16.13 to +16.43** | −0.001 to 0.000 | +14.43 to +14.55 | +1.10 to +1.47 |
| `sequential` 100k | 100% | −9.0 | **+10.38 to +11.09** | −0.008 to −0.005 | +6.93 to +7.05 | +2.00 to +2.23 |
| `sequential` 100k | 0% | −1.0 | **+7.23 to +7.62** | −0.008 to −0.006 | +4.86 to +5.10 | +2.02 to +2.31 |
| `sequential` 1M | 50% | −4.5 to −4.4 | **+4.34 to +6.21** | −0.003 | +3.33 to +3.58 | +0.79 to +0.96 |
| `random` 100k | 50% | −5.4 | −4.16 to −3.75 | −0.001 to 0.000 | +2.27 to +2.28 | −6.03 to −5.76 |
| `random` 1M | 50% | −6.1 to −5.9 | −6.16 to −5.28 | +0.003 to +0.005 | +2.30 to +2.42 | −8.93 to −8.19 |
| `clustered` 1M | 50% | −3.8 to −3.4 | −5.06 to −2.54 | −0.014 | −0.68 to −0.52 | −1.18 to −0.71 |

*(measured: Intel Core i9-12900F reference host, P-cores, main `78b2feb35` against `0f8a62a14`; [`results/judyl_get_x86_host_result.json`](../results/judyl_get_x86_host_result.json) from [`results/judyl_get_x86_host/`](../results/judyl_get_x86_host/), `scripts/judyl_get_head_vs_base.py`; every counter 100% running, worst foreign load 0.16 core-equivalents; BCa 95% intervals per pair in the artifact.)*

H1 (0.2 fewer mispredicts), H2 (fewer cycles) and H3 (no other cell slower in all pairs: `sequential` 100k at 0% and `sequential` 1M at 50% are) all fail, so H4's wall-clock runs were not taken and the change is not merged. The computed slot removed the compare's branch and not the mispredict (`br_misp_retired.all_branches` unchanged), and each one costs more (`topdown-bad-spec`). A hypothesis that fits, unmeasured: the two children have different forms, so the dispatch jump takes over the misprediction the compare had made, and resolves later. The random cells take fewer cycles; which of the two steps does that is unmeasured.

**The loop-free step alone, x86-64 only: rejected on cycles.** [`results/judyl_get_loop_preregistration.yaml`](../results/judyl_get_loop_preregistration.yaml) drops the `BranchL3` select and allows `judyl_get` sequential and clustered one more instruction per lookup. Those limits are met (CI run [46347281190](https://github.com/orieg/expanse/actions/runs/46347281190): sequential and clustered 0.998 more, no other arm above +0.003%; `JudyLGet` through the `.so`, against a local count of main, takes 1.0 more on both). On the reference host, as above, head minus main, `expanse_dl`, lowest pair mean to highest (workload: `capi_bench_vs_libjudy`):

| cell | hits | instructions | cycles | `br_misp_retired.all_branches` | `topdown-bad-spec` (cycles) | `topdown-fe-bound` (cycles) |
|---|---:|---:|---:|---:|---:|---:|
| `sequential` 100k | 50% | −0.8 | **+1.81 to +2.16** | −0.004 to −0.002 | −0.79 to −0.64 | +2.56 to +2.75 |
| `sequential` 100k | 100% | −1.6 | **+1.66 to +2.16** | −0.025 to −0.021 | −2.11 to −1.80 | +4.92 to +5.05 |
| `random` 100k | 50% | −5.4 | −1.27 to −0.63 | −0.003 to −0.001 | −0.21 to +0.21 | −0.30 to +0.09 |
| `random` 1M | 50% | −6.0 to −5.8 | −1.83 to −0.74 | +0.002 to +0.004 | +0.64 to +1.20 | −1.32 to −0.49 |
| `clustered` 1M | 50% | −3.6 to −3.4 | −2.02 to −0.57 | +0.001 | −1.32 to −1.22 | +3.48 to +3.78 |

*(measured: Intel Core i9-12900F reference host, P-cores, main `780eb6701` against `8e35dd502`; [`results/judyl_get_loop_host_result.json`](../results/judyl_get_loop_host_result.json) from [`results/judyl_get_loop_host/`](../results/judyl_get_loop_host/), `scripts/judyl_get_head_vs_base.py --study loop`; every counter 100% running, worst foreign load 0.16 core-equivalents; BCa 95% intervals per pair in the artifact.)*

H2 holds: `random` 100k takes fewer cycles in every pair. H3 fails: `sequential` 100k is slower in all three pairs at 50% and at 100% hits, so H4's wall-clock runs were not taken and the change is not merged. Prediction P3 (under 1.5 cycles on `sequential` 100k) is wrong. The extra cycles sit in `topdown-fe-bound` while mispredicts and `topdown-bad-spec` fall; why the front end delivers less is unmeasured. The random cells gain less here than with the select (above, another pair of commits).

**A shorter path into the walk: the jumps go, the instructions rise, rejected.** [`results/judyl_get_entry_preregistration.yaml`](../results/judyl_get_entry_preregistration.yaml) fixed three forms that remove jumps between `JudyLGet` and the tree walk and allowed no arm above +0.1%. Form E1 inlines `get::locate_slot` (the runtime check and a jump) into its callers, E2 also tests `Root::Tree` first in `ExpanseMap::get_slot_ptr`, and E3 moves the other roots out of line. Taken branches before the walk on a tree fall from three to two, one and one, and the walk's own code is unchanged. Every form pushes three registers on entry and pops them before the jump, so `.so` `JudyLGet` rises (Callgrind, against main): sequential +2.86%, +1.43% and +0.71%; random +3.27%, +1.63% and +0.82%; clustered +3.45%, +1.72% and +0.86%. The `judyl_small_array` arms rise by up to +0.71%, +0.71% and +1.78%, and `map_get`, which does not call `locate_slot`, by +0.44% to +0.89% in all three (cause not read). Lower under E2 and E3: `blobmap_get` −4.21% and −4.68%, `map_get_slot_ptr` −0.44%, `JudyHSGet` through the `.so` −1.86% and −2.32%. No form meets the bound, so the rule ended the study before CI and before any timing; whether fewer taken branches would pay in cycles is unmeasured. *(measured: Callgrind, x86-64 container, `03c43d3f0` (main `297e87325`'s `crates/`); every arm in [`results/judyl_get_entry_result.json`](../results/judyl_get_entry_result.json).)*

**The shorter entry path without the frame: counts met, rejected on cycles.** [`results/judyl_get_entry2_preregistration.yaml`](../results/judyl_get_entry2_preregistration.yaml) allowed one form: `ExpanseMap::get_slot_ptr` tests `Root::Tree` first and, once the runtime check has found `popcnt`, calls the walk directly. Taken branches before the walk on a tree fall from three to one, no register is pushed, and the walk's own code is unchanged. `.so` `JudyLGet` takes 4.0 fewer instructions per lookup (Callgrind, against main: sequential −2.86%, random −3.27%, clustered −3.45%, random 1.5M −2.01%), no counted arm rises above +0.012%, and CI raises none (run [46478240442](https://github.com/orieg/expanse/actions/runs/46478240442); [`results/judyl_get_entry2_result.json`](../results/judyl_get_entry2_result.json)). On the reference host, as above, head minus main, `expanse_dl`, lowest pair mean to highest (workload: `capi_bench_vs_libjudy`):

| cell | hits | instructions | cycles | `br_misp_retired.all_branches` | `topdown-bad-spec` (cycles) | `topdown-fe-bound` (cycles) |
|---|---:|---:|---:|---:|---:|---:|
| `sequential` 100k | 50% | −4.0 | −0.91 to −0.71 | −0.007 to −0.005 | −0.71 to −0.56 | +0.09 to +0.38 |
| `sequential` 100k | 100% | −4.0 | **+1.87 to +2.14** | −0.011 to −0.010 | −1.46 to −1.35 | +4.24 to +4.39 |
| `sequential` 1M | 50% | −4.1 to −3.9 | −1.22 to −0.82 | −0.001 | −0.72 to −0.54 | +0.13 to +0.50 |
| `random` 100k | 50% | −4.0 | −5.00 to −4.74 | +0.003 to +0.007 | +3.99 to +4.84 | −10.69 to −9.66 |
| `random` 100k | 100% | −4.0 | −4.15 to −3.00 | +0.011 | +2.65 to +3.06 | −8.23 to −7.92 |
| `random` 1M | 50% | −4.1 to −3.8 | −8.07 to −6.25 | +0.007 to +0.009 | +3.44 to +3.64 | −14.58 to −14.40 |
| `clustered` 1M | 50% | −4.4 to −3.7 | −3.03 to −1.67 | −0.000 to +0.001 | +0.35 to +0.54 | −2.34 to −2.10 |

*(measured: Intel Core i9-12900F reference host, P-cores, main `ad905b1aa` against `871be0eb6`; [`results/judyl_get_entry2_host_result.json`](../results/judyl_get_entry2_host_result.json) from [`results/judyl_get_entry2_host/`](../results/judyl_get_entry2_host/), `scripts/judyl_get_head_vs_base.py --study entry`; every counter 100% running, worst foreign load 0.69 core-equivalents; BCa 95% intervals per pair in the artifact.)*

H2 holds: `sequential` 100k and `random` 100k at 50% hits take fewer cycles in every pair. H3 fails on one cell: `sequential` 100k at 100% hits is slower in all three pairs, so H4's wall-clock runs were not taken and the change is not merged. That cell retires fewer instructions and fewer taken branches and mispredicts less, while `topdown-fe-bound` rises; why is unmeasured. The walk's own code is unchanged, so where the linker puts it is one hypothesis that fits; the addresses were not compared, and this study, on the plain build only, cannot separate placement from the change.

**The same entry change in the layout that ships: no harm, merged without a speed claim.** [`results/judyl_get_entry3_preregistration.yaml`](../results/judyl_get_entry3_preregistration.yaml) is a new study of that code under rule 20, fixed before any build or run of it with the plain-build deltas above known; the verdict above stands for the plain build. It built both sides in the release layout (r), in the same layout with every script offset moved by 0x40 (s1) and 0x800 (s2), and as the `x86-64-v3` package (v, reported only), then took one host session: three counter blocks of ten paired processes and two wall-clock runs per side. The band is the widest difference between the base's own r, s1 and s2 means. `expanse_dl`, head minus base cycles per lookup, % of the base in that layout (workload: `capi_bench_vs_libjudy`):

| cell | hits | band, % | r, release | s1 | s2 | v, v3 release |
|---|---:|---:|---:|---:|---:|---:|
| `sequential` 100k | 0% | 0.46 | −3.63 [−4.47, −2.69] | −4.93 [−5.67, −4.10] | −3.65 [−4.32, −2.86] | −1.60 [−2.54, −0.54] |
| `sequential` 100k | 50% | 0.30 | −2.91 [−3.19, −2.65] | −3.04 [−3.41, −2.71] | −3.42 [−3.64, −3.21] | −2.29 [−2.53, −2.08] |
| `sequential` 100k | 100% | 0.55 | −3.63 [−4.19, −2.96] | −3.88 [−4.54, −3.18] | −3.97 [−4.66, −3.25] | −4.81 [−16.28, −1.77] |
| `random` 100k | 0% | 0.17 | −3.25 [−3.68, −2.87] | −3.16 [−3.60, −2.73] | −3.27 [−3.68, −2.95] | −1.36 [−1.81, −0.92] |
| `random` 100k | 50% | 0.07 | −2.47 [−2.67, −2.28] | −2.47 [−2.69, −2.28] | −2.50 [−2.95, −2.26] | −1.48 [−1.67, −1.30] |
| `random` 100k | 100% | 0.27 | −2.88 [−3.29, −2.49] | −2.67 [−3.17, −2.24] | −2.42 [−2.75, −2.08] | −2.20 [−2.60, −1.70] |
| `clustered` 1M | 0% | 9.54 | −4.96 [−15.39, +4.68] | −7.44 [−19.88, +3.28] | −15.97 [−25.88, −6.62] | −4.13 [−14.62, +4.83] |
| `clustered` 1M | 50% | 1.84 | −5.65 [−7.99, −3.06] | −2.99 [−4.67, −1.08] | −3.23 [−4.90, −1.76] | +0.84 [−2.08, +3.52] |
| `clustered` 1M | 100% | 1.89 | −1.39 [−6.37, +3.11] | −0.16 [−4.32, +4.37] | −1.46 [−6.55, +3.80] | +0.80 [−4.03, +4.76] |
| `sequential` 1M | 0% | 4.27 | −2.75 [−15.84, +7.77] | +2.65 [−7.97, +14.51] | +2.53 [−13.89, +14.68] | −8.28 [−17.04, +0.27] |
| `sequential` 1M | 50% | 0.82 | −2.81 [−5.73, +0.04] | −2.72 [−4.45, −1.28] | −3.28 [−6.09, −0.45] | −0.85 [−2.39, +0.97] |
| `sequential` 1M | 100% | 4.18 | −1.94 [−6.34, +1.80] | −2.24 [−6.91, +2.94] | +2.30 [−2.80, +8.24] | −1.10 [−5.91, +3.34] |
| `random` 1M | 0% | 0.80 | −1.67 [−3.72, +0.66] | −0.96 [−3.24, +1.47] | −0.56 [−2.24, +1.20] | −0.86 [−2.68, +1.03] |
| `random` 1M | 50% | 0.37 | −0.91 [−1.65, −0.16] | −1.90 [−2.77, −0.77] | −1.68 [−2.51, −0.84] | −1.02 [−1.73, −0.26] |
| `random` 1M | 100% | 1.64 | +1.85 [−0.01, +3.84] | −0.86 [−2.11, +0.36] | −0.45 [−2.84, +1.46] | −0.20 [−2.72, +2.14] |

*(measured: Intel Core i9-12900F reference host, P-cores, `powersave` governor, `918a5d9cc` against `7104de26b`, rustc 1.98.1; [`results/judyl_get_entry3_result.json`](../results/judyl_get_entry3_result.json) from [`results/judyl_get_entry3_host/`](../results/judyl_get_entry3_host/), `scripts/judyl_get_entry3.py`; every counter 100% running, worst foreign load 0.53 core-equivalents, nothing void or repeated; BCa 95% over 30 block-and-process-paired values.)*

Verdict NO_HARM. No cell has its lower bound above +max(1%, band) in all three gated layouts, the `sequential` 100k 100% band is 0.55% (the study could see the plain-build loss, limit 3%), and `br_inst_retired.near_taken` falls by 1.99 to 2.01 per lookup on every cell. The cycle half of WIN needs both targets below −max(2%, band) in all three layouts: `random` 100k at 50% hits meets it, `clustered` 1M at 50% does not (upper bounds −1.08% in s1 and −1.76% in s2). The change is merged under rule 20 item 4, on its lower count, with no speed claim. Predictions: P1, P2, P4 and P5 hold; P3 (clustered misses) holds in its outcome and not in its reason, the band being 1.84% and not above 3%. The `sequential` 100k loss of the plain-build study does not recur in any of the four layouts; what caused it there is unmeasured.

The wall-clock runs of the same r libraries, `expanse_dl` get over stock, runs 1 / 2 (workload: `capi_bench_vs_libjudy`):

| dist | pop | base | with the change |
|---|---:|---|---|
| `sequential` | 100,000 | 1.187 [1.179, 1.196] / 1.192 [1.187, 1.206] | 1.135 [1.043, 1.172] / 1.168 [1.163, 1.173] |
| `sequential` | 1,000,000 | 0.971 [0.956, 0.977] / 0.975 [0.965, 0.989] | 0.949 [0.948, 0.951] / 0.949 [0.948, 0.950] |
| `random` | 100,000 | 1.089 [1.086, 1.091] / 1.089 [1.087, 1.094] | 1.064 [1.061, 1.067] / 1.064 [1.056, 1.070] |
| `random` | 1,000,000 | 0.885 [0.883, 0.887] / 0.885 [0.884, 0.887] | 0.870 [0.868, 0.872] / 0.870 [0.867, 0.871] |
| `clustered` | 100,000 | 0.990 [0.985, 0.992] / 0.993 [0.990, 0.998] | 0.966 [0.957, 0.969] / 0.965 [0.960, 0.969] |
| `clustered` | 1,000,000 | 1.020 [1.014, 1.024] / 1.026 [1.023, 1.030] | 0.998 [0.996, 1.001] / 0.995 [0.993, 0.997] |

*(measured: same host, commits and artifacts; stock Ubuntu 24.04 `libjudydebian1` 1.0.5-5.1build1; 15 paired rounds per run.)* Both targets read below the base in both runs and no cell above it in both; this wall-clock condition of WIN is met and does not replace the cycle condition that is not. The shipped-builds table that follows was re-measured after the change at `c3ec4534` ([#1759](https://github.com/orieg/expanse/issues/1759), [`results/vs_libjudy_remeasure_result.json`](../results/vs_libjudy_remeasure_result.json)); the `cbbc762a` and `a26609bb` stock-build comparison below it predates the change.

**The same cells in the libraries that ship.** The published table is a plain release build. Released x86-64 Linux libraries add 64-byte function alignment and `hot_layout.ld`, and the package also carries an `x86-64-v3` variant that glibc loads on this host. The pre-registration fixed four builds (plain P, an identical copy A for the noise, release R, v3 release V), two runs in opposite orders, the published outcome rule, and when a layout counts as faster or slower than P (intervals apart in both runs and the gap above A's noise). `expanse_dl` over stock, runs 1 / 2 (workload: `capi_bench_vs_libjudy`):

| dist | pop | metric | P, plain | R, release | V, v3 release | R against P | V against P |
|---|---:|---|---|---|---|---|---|
| `sequential` | 100,000 | ins | 0.510 [0.505, 0.519] / 0.508 [0.502, 0.514] WIN | 0.503 [0.485, 0.514] / 0.499 [0.491, 0.508] WIN | 0.466 [0.459, 0.473] / 0.467 [0.460, 0.474] WIN | NONE | FASTER |
| `sequential` | 100,000 | get | 1.215 [1.208, 1.219] / 1.233 [1.229, 1.238] LOSS | 1.132 [1.048, 1.154] / 1.171 [1.159, 1.219] LOSS | 1.249 [1.244, 1.253] / 1.240 [1.233, 1.246] LOSS | FASTER | NONE |
| `sequential` | 1,000,000 | ins | 0.440 [0.437, 0.443] / 0.436 [0.435, 0.439] WIN | 0.445 [0.441, 0.450] / 0.429 [0.427, 0.432] WIN | 0.406 [0.404, 0.407] / 0.404 [0.403, 0.406] WIN | NONE | FASTER |
| `sequential` | 1,000,000 | get | 0.985 [0.981, 0.989] / 0.982 [0.977, 0.985] WIN | 0.955 [0.952, 0.960] / 0.954 [0.951, 0.957] WIN | 0.980 [0.975, 0.985] / 0.983 [0.979, 0.986] WIN | FASTER | NONE |
| `random` | 100,000 | ins | 0.927 [0.923, 0.931] / 0.924 [0.919, 0.928] WIN | 0.925 [0.922, 0.932] / 0.922 [0.918, 0.925] WIN | 0.879 [0.877, 0.881] / 0.883 [0.880, 0.885] WIN | NONE | FASTER |
| `random` | 100,000 | get | 1.064 [1.060, 1.067] / 1.067 [1.065, 1.069] LOSS | 1.059 [1.056, 1.061] / 1.056 [1.046, 1.062] LOSS | 1.080 [1.076, 1.083] / 1.086 [1.083, 1.091] LOSS | NONE | SLOWER |
| `random` | 1,000,000 | ins | 0.807 [0.802, 0.809] / 0.809 [0.807, 0.810] WIN | 0.815 [0.814, 0.816] / 0.815 [0.813, 0.817] WIN | 0.813 [0.808, 0.815] / 0.810 [0.806, 0.814] WIN | SLOWER | NONE |
| `random` | 1,000,000 | get | 0.863 [0.859, 0.866] / 0.872 [0.869, 0.874] WIN | 0.877 [0.875, 0.880] / 0.871 [0.870, 0.873] WIN | 0.889 [0.886, 0.891] / 0.891 [0.886, 0.901] WIN | NONE | SLOWER |
| `clustered` | 100,000 | ins | 0.885 [0.876, 0.893] / 0.814 [0.804, 0.824] WIN | 0.877 [0.863, 0.888] / 0.863 [0.855, 0.871] WIN | 0.805 [0.798, 0.811] / 0.807 [0.799, 0.815] WIN | NONE | NONE |
| `clustered` | 100,000 | get | 0.990 [0.981, 0.995] / 0.997 [0.994, 0.999] WIN | 0.967 [0.964, 0.970] / 0.966 [0.959, 0.969] WIN | 1.012 [1.004, 1.015] / 1.018 [1.015, 1.022] LOSS | FASTER | SLOWER |
| `clustered` | 1,000,000 | ins | 0.895 [0.892, 0.899] / 0.830 [0.828, 0.832] WIN | 0.907 [0.895, 0.919] / 0.878 [0.875, 0.881] WIN | 0.815 [0.813, 0.818] / 0.817 [0.815, 0.820] WIN | NONE | NONE |
| `clustered` | 1,000,000 | get | 1.013 [1.012, 1.016] / 1.014 [1.012, 1.016] LOSS | 0.992 [0.982, 0.996] / 0.989 [0.986, 0.993] WIN | 1.002 [0.998, 1.007] / 1.012 [1.010, 1.013] BOUNDARY | FASTER | NONE |

*(measured: Intel Core i9-12900F reference host, P-cores, `powersave` governor, `c3ec4534`, rustc 1.98.1, stock Ubuntu 24.04 `libjudydebian1` 1.0.5-5.1build1; [`results/vs_libjudy_remeasure_result.json`](../results/vs_libjudy_remeasure_result.json) from [`results/vs_libjudy_remeasure/`](../results/vs_libjudy_remeasure/), `scripts/release_layout_vs_libjudy.py`; BCa 95% over 15 paired rounds.)*

**Which losses hold in the shipped builds.** P gives 9 wins and 3 losses, R 10 wins and 2 losses, V 8 wins, 3 losses and 1 boundary. Sequential and random 100,000-key lookup lose in all three. Clustered 1,000,000-key lookup wins in R, 0.992 [0.982, 0.996] and 0.989 [0.986, 0.993], and is a boundary in V; V loses clustered 100,000-key lookup. R is faster than P on four lookup cells and slower on random 1,000,000-key insert; V is faster on three inserts and slower on three lookups. Why is unmeasured. On the two clustered `ins` cells P's noise against its copy is 0.06, so no layout effect can be read there. The headline quotes P, as fixed before the run. The previous table (`463b0c60`, the engine of `a26609bb`: P 9 wins and 3 losses, R 8 wins, 3 losses and 1 boundary, V 8 wins and 4 losses; [`results/release_layout_vs_libjudy_result.json`](../results/release_layout_vs_libjudy_result.json)) is superseded.

**Correction: the stock build moved the result.** At `cbbc762a` against the local build this table recorded eleven wins and one loss. Re-running that same commit against the Ubuntu package separates the library from the engine (workload: `capi_bench_vs_libjudy`):

| dist | pop | metric | `cbbc762a`, local build, runs 1 / 2 | `cbbc762a`, Ubuntu package, runs 1 / 2 | `a26609bb`, Ubuntu package, runs 1 / 2 |
|---|---:|---|---|---|---|
| `sequential` | 100,000 | ins | 0.442 [0.439, 0.444] / 0.441 [0.435, 0.451] | 0.500 [0.495, 0.504] / 0.497 [0.491, 0.503] | 0.543 [0.533, 0.551] / 0.532 [0.523, 0.541] |
| `sequential` | 100,000 | get | 1.102 [1.099, 1.107] / 1.098 [1.097, 1.100] | 1.279 [1.270, 1.293] / 1.258 [1.253, 1.261] | 1.225 [1.219, 1.234] / 1.214 [1.210, 1.221] |
| `sequential` | 1,000,000 | ins | 0.379 [0.378, 0.380] / 0.379 [0.378, 0.380] | 0.431 [0.429, 0.433] / 0.436 [0.434, 0.437] | 0.440 [0.437, 0.448] / 0.430 [0.427, 0.436] |
| `sequential` | 1,000,000 | get | 0.853 [0.850, 0.855] / 0.849 [0.845, 0.853] | 1.000 [0.997, 1.004] / 1.005 [1.000, 1.011] | 0.992 [0.988, 1.003] / 0.988 [0.983, 0.996] |
| `random` | 100,000 | ins | 0.913 [0.896, 0.935] / 0.915 [0.899, 0.937] | 0.947 [0.929, 0.970] / 0.946 [0.929, 0.968] | 0.951 [0.933, 0.975] / 0.953 [0.934, 0.976] |
| `random` | 100,000 | get | 0.978 [0.972, 0.983] / 0.983 [0.978, 0.991] | 1.103 [1.097, 1.108] / 1.103 [1.101, 1.106] | 1.115 [1.113, 1.117] / 1.113 [1.109, 1.117] |
| `random` | 1,000,000 | ins | 0.786 [0.783, 0.788] / 0.785 [0.783, 0.787] | 0.816 [0.815, 0.817] / 0.817 [0.814, 0.819] | 0.832 [0.829, 0.841] / 0.830 [0.827, 0.834] |
| `random` | 1,000,000 | get | 0.825 [0.821, 0.827] / 0.828 [0.825, 0.832] | 0.889 [0.878, 0.893] / 0.894 [0.892, 0.898] | 0.896 [0.892, 0.899] / 0.894 [0.883, 0.898] |
| `clustered` | 100,000 | ins | 0.824 [0.821, 0.827] / 0.829 [0.824, 0.835] | 0.829 [0.820, 0.839] / 0.849 [0.840, 0.861] | 0.876 [0.872, 0.883] / 0.883 [0.875, 0.893] |
| `clustered` | 100,000 | get | 0.893 [0.891, 0.895] / 0.891 [0.889, 0.894] | 1.007 [1.005, 1.010] / 1.010 [1.006, 1.013] | 1.006 [1.004, 1.008] / 1.004 [1.000, 1.006] |
| `clustered` | 1,000,000 | ins | 0.794 [0.792, 0.796] / 0.796 [0.793, 0.797] | 0.817 [0.815, 0.820] / 0.884 [0.880, 0.890] | 0.905 [0.901, 0.910] / 0.904 [0.902, 0.907] |
| `clustered` | 1,000,000 | get | 0.884 [0.881, 0.892] / 0.879 [0.876, 0.882] | 1.046 [1.039, 1.050] / 1.050 [1.045, 1.054] | 1.044 [1.039, 1.048] / 1.041 [1.038, 1.053] |

*(measured: same host; `cbbc762a` local build [43689413621](https://github.com/orieg/expanse/actions/runs/43689413621) and [43689749825](https://github.com/orieg/expanse/actions/runs/43689749825), Ubuntu package [46220192466](https://github.com/orieg/expanse/actions/runs/46220192466) and [46220349674](https://github.com/orieg/expanse/actions/runs/46220349674); per-round data under [`results/stock_library/`](../results/stock_library/).)*

At one engine commit, the library swap raises the ratio on 10 of the 12 cells, with disjoint intervals in every pairing of the runs; random and clustered 100k `ins` overlap. All six `get` cells are among the ten. The engine commit is a smaller effect. Fifteen runs against the one package, over eight commits from `cbbc762a` to `a26609bb`, are committed in [`results/stock_library/vs_libjudy_run_series.json`](../results/stock_library/vs_libjudy_run_series.json) (workload: `capi_bench_vs_libjudy`):

- **Sequential `ins` has run states an interval within one run does not cover.** At `a26609bb` sequential 100k `ins` reads 0.543 [0.533, 0.551], 0.532 [0.523, 0.541] and 0.516 [0.509, 0.524] in three runs; at `864f8e00` it reads 0.611 [0.583, 0.636], 0.511 [0.506, 0.516] and 0.509 [0.502, 0.517]. The slow runs are slow in the `rlib` arm too and the stock arm does not move. The cause is unmeasured. Every state is a win; the table above carries the first two runs, the slower of the three. The foreign load was 0.03 core-equivalents in each of the three slow runs.
- **The remaining differences are in the `.so` arm, repeat at one commit, and are not monotone across commits.** Random 100k `get` reads 1.103 at `cbbc762a` (both runs) and 1.113–1.115 at `a26609bb` (three runs); random 1M `ins` 0.816 and 0.817 against 0.830–0.832; clustered 1M `ins` 0.817 and 0.884 against 0.904–0.908; the `rlib` arm's nanoseconds stay within 1.8% across all fifteen runs on these cells. Callgrind counts the `.so`'s sequential, random and clustered `JudyLIns` within 0.02% of each other between the two commits (6,139,494 and 6,138,550 instructions for sequential; runs [43689888414](https://github.com/orieg/expanse/actions/runs/43689888414) and [46218913542](https://github.com/orieg/expanse/actions/runs/46218913542)), so the engine does not execute more work. Code placement in the `.so` would produce this shape; it is unmeasured.

**Correction.** This paragraph previously said that the engine change between the two commits raises five cells, sequential 100k `ins` among them. The sequential cell does not reproduce as an engine effect; the others are the `.so` differences described above.

**Bytes per key** are exact `JudyLMemUsed` accounting, identical in every round of both runs, so they carry no interval (§8.4), and identical against both stock builds. `expanse_dl` over stock: sequential 1.019× (100k) and 1.029× (1M), random 0.996× and 0.995×, clustered 0.973× and 0.925×. The B/key figures published before `cbbc762a` had no committed source (#1662); the random 1M figure among them, 16.70 B/key against 17.67, is superseded by 17.58 against 17.67.

Linkage makes little difference: `expanse_rlib` (statically linked, LTO) and `expanse_dl` land within 0.019 of each other on every cell of run 1, the widest being sequential 1M `ins`, 0.420 against 0.440 (workload: `capi_bench_vs_libjudy`).

#### Instructions retired, same surface (workload: `capi_vs_stock`)

Callgrind counts through the same C ABI, in millions of instructions, from `crates/expanse-capi/benches/vs_stock.rs`. `.so` is `libexpanse.so` `dlopen`'d exactly as stock is, the like-for-like arm; `rlib` is the Rust library linked into the harness with LTO. Counts are exact integers, so they carry no interval. libexpanse's JudyHS hashes keys longer than 8 bytes with `std`'s `RandomState`; the harness defines and exports `getrandom`, which `std` binds through a weak symbol, so both Expanse arms run the shipped hasher with the same keys and every count is reproducible (#1761).

| Operation | Keys | libexpanse `.so` | libexpanse rlib | stock libjudy | `.so` / stock | rlib / stock |
|---|---:|---:|---:|---:|---:|---:|
| `JudyLIns`, sequential | 30,000 | **6.14** | 6.00 | 12.99 | **0.473×** | 0.462× |
| `JudyLIns`, random | 30,000 | **17.11** | 16.67 | 18.05 | **0.948×** | 0.924× |
| `JudyLIns`, clustered | 30,000 | **11.05** | 10.74 | 12.16 | **0.909×** | 0.883× |
| `JudyLGet`, sequential | 30,000 | **4.08** | 4.32 | 5.07 | **0.805×** | 0.852× |
| `JudyLGet`, random | 30,000 | **3.55** | 3.79 | 5.09 | **0.698×** | 0.745× |
| `JudyLGet`, clustered | 30,000 | **3.36** | 3.60 | 4.24 | **0.793×** | 0.850× |
| `JudyLGet`, random | 1,500,000 | **290.27** | 302.27 | 403.15 | **0.720×** | 0.750× |
| `JudyLDel`, random | 30,000 | **14.31** | 13.98 | 22.82 | **0.627×** | 0.612× |
| `JudyLDel`, clustered | 30,000 | **12.19** | 11.87 | 18.97 | **0.643×** | 0.626× |
| `JudyL` churn (upsert, insert neighbour, delete it), random | 30,000 | **38.35** | 36.72 | 51.65 | **0.742×** | 0.711× |
| `JudyLFirst`, random | 30,000 | **9.86** | 9.85 | 17.82 | **0.553×** | 0.553× |
| `JudyLNext`, random | 30,000 | **9.77** | 9.76 | 12.13 | **0.805×** | 0.805× |
| `JudyLLast`, random | 30,000 | **10.28** | 10.22 | 17.31 | **0.594×** | 0.591× |
| `JudyLPrev`, random | 30,000 | **10.19** | 10.04 | 11.84 | **0.861×** | 0.848× |
| `JudyLPrev`, sequential | 30,000 | **5.34** | 5.25 | 5.71 | **0.936×** | 0.920× |
| `JudyLPrev`, clustered | 30,000 | **4.59** | 4.50 | 4.71 | **0.974×** | 0.955× |
| `JudyLFirstEmpty`, clustered | 30,000 | **0.377** | 0.352 | 0.744 | **0.507×** | 0.473× |
| `JudyLNextEmpty`, clustered | 30,000 | **0.378** | 0.353 | 0.672 | **0.564×** | 0.526× |
| `JudyLLastEmpty`, clustered | 30,000 | **0.391** | 0.366 | 0.910 | **0.429×** | 0.402× |
| `JudyLPrevEmpty`, clustered | 30,000 | **0.392** | 0.368 | 0.838 | **0.468×** | 0.439× |
| `JudyLCount`, random | 30,000 | **108.44** | 108.53 | 252.72 | **0.429×** | 0.429× |
| `JudyLByCount`, random | 30,000 | **136.89** | 136.80 | 244.49 | **0.560×** | 0.560× |
| `JudyLFreeArray`, random | 30,000 | **0.857** | 0.854 | 2.46 | **0.348×** | 0.347× |
| `JudyL` small-array lifetimes | 1,000 arrays × 1 | 7.77 | 7.62 | **0.817** | 9.517×, **loss** | 9.325×, **loss** |
| `JudyL` small-array lifetimes | 1,000 arrays × 10 | 35.29 | 35.10 | **7.72** | 4.570×, **loss** | 4.544×, **loss** |
| `JudyL` small-array lifetimes | 1,000 arrays × 20 | 43.51 | 43.20 | **15.33** | 2.837×, **loss** | 2.817×, **loss** |
| `JudyL` small-array lifetimes | 1,000 arrays × 31 | 51.94 | 51.73 | **23.68** | 2.193×, **loss** | 2.185×, **loss** |
| `JudyL` small-array lifetimes | 1,000 arrays × 32 | 100.20 | 99.43 | **42.18** | 2.376×, **loss** | 2.357×, **loss** |
| `JudyL` small-array lifetimes | 1,000 arrays × 64 | 140.94 | 140.57 | **86.10** | 1.637×, **loss** | 1.633×, **loss** |
| `Judy1Set`, random | 30,000 | **13.42** | 13.55 | 15.97 | **0.840×** | 0.848× |
| `Judy1Set`, clustered | 30,000 | **6.79** | 6.87 | 10.54 | **0.644×** | 0.652× |
| `Judy1Unset`, random | 30,000 | **14.01** | 13.92 | 19.37 | **0.723×** | 0.718× |
| `Judy1Unset`, clustered | 30,000 | **8.53** | 8.35 | 15.21 | **0.561×** | 0.549× |
| `Judy1Test`, random | 30,000 | **3.88** | 3.88 | 3.97 | **0.978×** | 0.978× |
| `Judy1First`, random | 30,000 | **11.97** | 11.70 | 16.46 | **0.727×** | 0.711× |
| `Judy1Next`, random | 30,000 | **8.92** | 8.80 | 11.71 | **0.761×** | 0.751× |
| `Judy1Last`, random | 30,000 | **10.49** | 9.95 | 16.14 | **0.650×** | 0.616× |
| `Judy1Prev`, random | 30,000 | **10.28** | 9.80 | 11.41 | **0.901×** | 0.859× |
| `Judy1FirstEmpty`, clustered | 30,000 | **0.114** | 0.115 | 0.163 | **0.701×** | 0.707× |
| `Judy1NextEmpty`, clustered | 30,000 | **0.117** | 0.117 | 0.118 | **0.987×** | 0.987× |
| `Judy1LastEmpty`, clustered | 30,000 | **0.110** | 0.111 | 0.161 | **0.683×** | 0.690× |
| `Judy1PrevEmpty`, clustered | 30,000 | **0.113** | 0.113 | 0.116 | **0.975×** | 0.972× |
| `Judy1Count`, random | 30,000 | **116.43** | 116.52 | 270.23 | **0.431×** | 0.431× |
| `Judy1ByCount`, random | 30,000 | **138.38** | 138.35 | 264.63 | **0.523×** | 0.523× |
| `Judy1FreeArray`, random | 30,000 | **0.466** | 0.463 | 1.03 | **0.451×** | 0.447× |
| `Judy1` breadth-first colouring | 10,000 vertices | 21.93 | 22.00 | **20.71** | 1.059×, **loss** | 1.062×, **loss** |
| `Judy1` breadth-first colouring | 100,000 vertices | **251.45** | 251.04 | 260.19 | **0.966×** | 0.965× |
| `JudySLIns`, sequential | 30,000 | **26.58** | 25.11 | 32.37 | **0.821×** | 0.776× |
| `JudySLIns`, random | 30,000 | **40.80** | 39.48 | 40.96 | **0.996×** | 0.964× |
| `JudySLIns`, clustered | 30,000 | **30.04** | 28.34 | 38.05 | **0.789×** | 0.745× |
| `JudySLGet`, sequential | 30,000 | **16.16** | 15.59 | 18.88 | **0.856×** | 0.825× |
| `JudySLGet`, random | 30,000 | **14.57** | 14.14 | 15.05 | **0.968×** | 0.940× |
| `JudySLGet`, clustered | 30,000 | **20.67** | 20.10 | 23.64 | **0.875×** | 0.850× |
| `JudySLDel`, random | 30,000 | **39.51** | 38.45 | 56.26 | **0.702×** | 0.683× |
| `JudySLFirst`, random | 30,000 | **26.32** | 26.13 | 47.14 | **0.558×** | 0.554× |
| `JudySLNext`, random | 30,000 | **25.29** | 25.11 | 34.43 | **0.734×** | 0.729× |
| `JudySLLast`, random | 30,000 | **26.75** | 25.99 | 46.99 | **0.569×** | 0.553× |
| `JudySLPrev`, random | 30,000 | **25.72** | 24.97 | 34.29 | **0.750×** | 0.728× |
| `JudySLFreeArray`, random | 30,000 | **8.85** | 8.84 | 22.61 | **0.392×** | 0.391× |
| `JudyHSIns`, fixed 8-byte keys | 30,000 | **25.20** | 24.72 | 26.64 | **0.946×** | 0.928× |
| `JudyHSGet`, fixed 8-byte keys | 30,000 | **12.68** | 12.98 | 23.30 | **0.544×** | 0.557× |
| `JudyHSDel`, fixed 8-byte keys | 30,000 | **20.73** | 19.69 | 43.75 | **0.474×** | 0.450× |
| `JudyHSIns`, route keys | 30,000 | **37.79** | 35.31 | 42.98 | **0.879×** | 0.822× |
| `JudyHSGet`, route keys | 30,000 | **29.38** | 29.37 | 42.99 | **0.683×** | 0.683× |
| `JudyHSDel`, route keys | 30,000 | **38.16** | 37.76 | 72.89 | **0.523×** | 0.518× |

*(measured: Intel Core i9-12900F reference host, `efc59aed`, stock Ubuntu 24.04 `libjudydebian1` 1.0.5-5.1build1, [run 47161105242](https://github.com/orieg/expanse/actions/runs/47161105242); [`results/baseline_vs_stock.json`](../results/baseline_vs_stock.json), 195 arms, 65 operations.)*

Seven operations retire more instructions than stock through the `.so`, and the other 58 retire fewer: the six `JudyL` small-array lifetimes, 1.637× to 9.517× (the many-small-arrays shape of [#1742](https://github.com/orieg/expanse/issues/1742); note §8.7: these reference-host rows at `efc59aed` predate the per-tree 512 B shared root-leaf nursery `SlabPage` and are pending a reference-host `vs_stock` re-run (#1742)), and the 10,000-vertex `Judy1` colouring, 1.059×.

**The ratios depend on the stock build.** With one harness binary and one libc, exchanging only the stock `.so` (Ubuntu 24.04's package against 22.04's) moves every one of the 65 stock counts, median 7.8% and up to 38.8%; the 24.04 package reproduces CI's 65 counts within 0.02%, 43 of them exactly (local x86-64 containers, [`results/stock_library/vs_stock_library_swap.json`](../results/stock_library/vs_stock_library_swap.json); workload: `capi_vs_stock`). On the reference host the pinned package agrees with CI within 0.5% on 51 of 65 arms, worst 6.5%; what separates the remaining 14 is not established.

**Correction.** At `5e62cfbb` ([run 47056937997](https://github.com/orieg/expanse/actions/runs/47056937997)) this table predated the `BranchU` demotion of [#1864](https://github.com/orieg/expanse/pull/1864) (`ae81e5b6`) and the bitmap-branch child count of [#1865](https://github.com/orieg/expanse/pull/1865) (`efc59aed`); it is re-measured at `efc59aed`. Between the two runs every stock count is identical and 16 libexpanse counts moved, all down: `Judy1Set` random `.so` −5.25% and rlib −5.04%, `Judy1Set` clustered −0.04% to −0.05%, and the `JudyHSDel`, `Judy1Unset`, `JudyLDel` and `Judy1` colouring arms by 0.005% to 0.018%. No operation changed between loss and win. The `5e62cfbb` counts are superseded, not adjusted.

**Correction.** At `36ec7833` ([run 47019053538](https://github.com/orieg/expanse/actions/runs/47019053538)) this table predated the `Judy1Next` slot walk of [#1856](https://github.com/orieg/expanse/pull/1856) (`d11a663b`); it is re-measured at `5e62cfbb`, which also carries [#1851](https://github.com/orieg/expanse/pull/1851). Between the two runs every stock count is identical and 2 libexpanse counts moved, both `Judy1Next` random: `.so` −24.16% and rlib −23.41%. `Judy1Next` random changed from loss to win, on both columns. The `36ec7833` counts are superseded, not adjusted.

**Correction.** At `1705d53b` ([run 46843956761](https://github.com/orieg/expanse/actions/runs/46843956761)) this table predated the `JudyLNext`/`JudyLFirst` slot walk of [#1852](https://github.com/orieg/expanse/pull/1852) and the all-ones guard of [#1854](https://github.com/orieg/expanse/pull/1854) in the `JudyLPrev`/`JudyLLast` walk (`36ec7833`). Between the two runs every stock count is identical and 20 libexpanse counts moved: `JudyLNext` random `.so` −21.38% and rlib −19.70%, `JudyLFirst` random `.so` −21.79% and rlib −20.14%, `JudyLPrev` and `JudyLLast` random up 0.58% to 0.60% on both columns (the guard), and the twelve small-array lifetimes down 0.01% to 1.97%. `JudyLPrev` sequential and clustered did not move. `JudyLNext` random changed from loss to win, on both columns. [Run 47018239043](https://github.com/orieg/expanse/actions/runs/47018239043) at the same commit was voided by the host guard and is not used. The `1705d53b` counts are superseded, not adjusted.

**Correction.** At `f21bdd94` ([run 46765608957](https://github.com/orieg/expanse/actions/runs/46765608957)) this table predated the `JudyLPrev`/`JudyLLast` slot walk of [#1848](https://github.com/orieg/expanse/pull/1848) (`1705d53b`). Between the two runs every stock count is identical and 8 libexpanse counts moved, all of them `JudyLPrev` and `JudyLLast`: `JudyLPrev` through the `.so` −50.96% sequential, −45.74% clustered and −9.33% random (rlib −52.70%, −47.82% and −8.45%), `JudyLLast` random `.so` −9.97% and rlib −8.32%. `JudyLPrev` on sequential and clustered keys changed from loss to win, on both columns. The `f21bdd94` counts are superseded, not adjusted.

**Correction.** At `a26609bb` ([run 46218913542](https://github.com/orieg/expanse/actions/runs/46218913542)) this table predated the frame-free `JudyLGet` entry (`13d37ca8`). Between the two runs every stock count is identical and 27 libexpanse counts moved: `JudyLGet` through the `.so` −3.45% clustered, −3.27% random, −2.86% sequential and −2.03% at 1,500,000 keys (rlib −0.49% to −0.83%), `JudyHSGet` on fixed 8-byte keys `.so` −2.31% and rlib −1.37%, small-array lifetimes −0.06% to −0.35%, and ten insert counts up by at most 0.013%. No operation changed between win and loss. [Run 46764662439](https://github.com/orieg/expanse/actions/runs/46764662439) at the same commit was voided by the host guard and is not used; its 195 counts are identical. The `a26609bb` counts are superseded, not adjusted.

**Correction.** At `31d493da` ([run 46172054502](https://github.com/orieg/expanse/actions/runs/46172054502), [`results/stock_library/vs_stock_31d493da_local.json`](../results/stock_library/vs_stock_31d493da_local.json)) this table divided by a local GCC 11.4 build of stock 1.0.5 and recorded eight losses. Between that run and this one all 65 stock counts changed, the worst by 45.4%, because the host's stock library was replaced, and two libexpanse counts moved, `Judy1Unset` random, −0.619% (`.so`) and −0.623% (rlib). `JudyLNext` random, `Judy1Next` random and the 10,000-vertex colouring were wins at 0.942×, 0.915× and 0.778× against the local build and are losses against the package. The `31d493da` ratios are superseded, not adjusted.

**Correction.** At `7c7914ca` ([run 45880115469](https://github.com/orieg/expanse/actions/runs/45880115469)) this table held 189 arms. Between that run and `31d493da` every stock count is identical, and 54 libexpanse counts moved, 47 down and 7 up; the largest rise is `JudyLCount` random rlib, +0.223%. The largest falls are `Judy1Unset` (`.so` −4.72% clustered and −4.75% random, rlib −7.15% and −6.19%), `JudyLPrev` random `.so` −1.73%, `JudyLLast` random `.so` −1.70%, the `Judy1` breadth-first colouring (−1.17% to −1.62%) and `Judy1Count` random (`.so` −1.06%). No operation changed between win and loss. The `7c7914ca` counts are superseded, not adjusted.

**Correction.** At `0b5d5b82` ([run 45754654605](https://github.com/orieg/expanse/actions/runs/45754654605)) this table recorded eight losses, among them `Judy1NextEmpty` and `Judy1PrevEmpty` clustered at 1.092× and 1.095× stock through the `.so` (0.133 M and 0.129 M instructions) and 1.015× and 1.016× through the rlib. [#1795](https://github.com/orieg/expanse/pull/1795) inlined the engine's empty search into the `Judy1*Empty` entry points and moved the rank-bisection fallback out of line; at `7c7914ca` they read 0.961× and 0.964× (0.117 M and 0.113 M), and 0.961× each through the rlib. Between the two runs exactly eight libexpanse counts moved, all downward, the four `Judy1*Empty` searches through both builds: `.so` −12.01% to −13.29%, rlib −5.33% to −5.57%; every stock count and every other libexpanse count is identical. The `0b5d5b82` counts are superseded, not adjusted.

At `864f8e00` ([run 45709424282](https://github.com/orieg/expanse/actions/runs/45709424282)) this table recorded nine losses, among them `JudyLPrev` random at 1.058× stock through the `.so` (13.25 M instructions) and 1.006× through the rlib. [#1793](https://github.com/orieg/expanse/pull/1793) moved the slot walk behind `JudyLPrev` and `JudyLLast` to the in-place backward form; at `0b5d5b82` `JudyLPrev` random reads 0.908× (11.37 M) and 0.876×. Between the two runs exactly four libexpanse counts moved, all downward: `JudyLPrev` random `.so` −14.18% and rlib −12.97%, `JudyLLast` random `.so` −13.99% and rlib −12.79%; every stock count and every other libexpanse count is identical. The `864f8e00` counts are superseded, not adjusted.

**Correction.** This table previously held 75 arms (25 operations) at commit `cbbc762a` ([run 43689888414](https://github.com/orieg/expanse/actions/runs/43689888414)) and recorded one loss: `JudyHSIns` on route keys at 1.076× through the `.so` and 1.047× through the rlib. At `864f8e00` that operation reads 0.839× and 0.784×. The stock counts of the 75 shared arms are identical in both runs. The libexpanse counts that moved by more than 0.1% are `JudyHSIns` on route keys (`.so` −22.0%), `JudyHSDel` on route keys (`.so` −25.1%) and `Judy1Set` random (`.so` −0.104%); route-key `JudyHSGet` is within 0.01%. Between the two commits the harness changed how the route-key arms seed the shipped hasher (#1762, #1764) and the engine changed how a collision bucket is allocated (#1770); no run isolates which of the two moved the route-key counts. The 25-operation table is superseded, not adjusted; it is replaced by the full harness surface, which it did not cover and which carries the nine losses above.

**Correction.** `results/baseline_vs_stock.json` previously held 33 arms at commit `d1fde746` ([run 33422776469](https://github.com/orieg/expanse/actions/runs/33422776469)); it is replaced by the 75-arm run above, which adds the `JudySL*`, `JudyHS*` and `Judy1` colouring arms. On the 33 arms the two runs share, the stock counts agree to within 0.01%, every libexpanse `JudyLIns`, `JudyLGet`, churn and `Judy1Set` count is lower, and `Judy1Test` is within 0.005% (179 instructions): `.so` `JudyLGet` random 30k went from 4.10 M to 3.67 M, `JudyLIns` sequential from 6.43 M to 6.14 M, and `JudyLGet` random 1.5M from 306.52 M to 296.27 M. The `d1fde746` counts are superseded, not adjusted.

### Measured: the batched descent (`get_batch` / `contains_batch`)

Width sweep against the scalar descent over identical probes. Ratios are `width / scalar`; below 1.000 the batched path is faster.

| group | scalar (ns) | `W = 2` (best) | `W = 8` (was default) | verdict at best width |
|---|---:|---|---:|---|
| `map_get_batch/cold_dram/4000000` | 39346.3 | 1.015 [1.014, 1.016] | 1.108 | loss |
| `map_get_batch/warm/100000` | 19350.0 | 0.975 [0.974, 0.976] | 1.378 | win |
| `set_contains_batch/cold_dram/4000000` | 33778.8 | 1.026 [1.024, 1.032] | 1.128 | loss |
| `set_contains_batch/warm/100000` | 19083.3 | 0.959 [0.958, 0.959] | 1.550 | win |

*(measured: 12th Gen Intel Core i9-12900F, 24 threads, 30 MiB L3, Linux 6.8.0; commit `65fe26b0`; [run 33153486450](https://github.com/orieg/expanse/actions/runs/33153486450). Per-width intervals: [`results/baseline_batch_lookup.json`](../results/baseline_batch_lookup.json).)*

**No width beats the scalar descent on cold DRAM**, which is the arm this machinery exists to serve. `W = 2` is closest at 1.015x and its interval still excludes parity. The previous default of `8` was the worst shipped choice at every population and distribution swept.

Interleaving pays when there are several serialised DRAM misses to overlap. This descent has roughly one — the ladder resolves the upper levels out of cache, so only the terminal access is a genuine long-latency miss. [#455](https://github.com/orieg/expanse/issues/455) reached the same conclusion from emitted code rather than wall clock.

**The cost is branch misprediction, not memory.** The sweep is non-monotonic with a ~40% discontinuity between `W = 2` and `W = 3`. Hardware counters on the reference host, pinned to one P-core, locate it:

| counter | `W = 2` | `W = 3` | delta |
|---|---:|---:|---:|
| cycles | 1.989e9 | 2.733e9 | +37.4% |
| instructions | 3.149e9 | 3.232e9 | +2.7% |
| L1-dcache-loads | 7.022e8 | 7.024e8 | +0.04% |
| L1-dcache-load-misses | 2.868e7 | 3.181e7 | +10.9% |
| **branch-misses** | **2.403e7** | **4.998e7** | **+108%** |

*(measured: reference host, `taskset -c 0`, `cpu_core` PMU only, 20,000 iterations of the warm arm.)*

Mispredictions double while instruction count and L1 traffic stay flat. The 744M extra cycles over 26M extra mispredicts is ~28.6 cycles each — a pipeline flush, plus a little L2 from the L1 delta.

The source is the driver's retirement branch: `step` returns `None` to continue or `Some` to retire, at a depth that varies per key. Two interleaved streams stay within the predictor's reach; three do not. **The interleaving meant to overlap memory stalls instead introduces control flow the front end cannot follow, and it costs more than the stalls it hides.**

Three other explanations were tested and refuted: codegen (emitted `get_batch_width::<W>` grows smoothly on x86-64 — 793, 768, 792, 800, 834 instructions for `W` = 1, 2, 3, 4, 8 — and on AArch64, with a frame growing a uniform 32 bytes per lane); chunk alignment (`CHUNK` is 1024, so the drain runs once per chunk at any width); and the benchmark's own miss distribution (the cliff survives replacing the fixed-XOR misses at `batch_lookup.rs:72` with rejection sampling — 0.987 then 1.411; that defect is real and tracked in [#454](https://github.com/orieg/expanse/issues/454), but it is not this).

Making this path win is a redesign — branchless retirement, or fixed-depth stepping that retires lanes predictably — not a width choice. `BATCH_WIDTH` stays at `8` rather than moving to the best-measured `2`: no width wins on cold DRAM, and the ordering reflects predictor behaviour rather than the mechanism this was built for.

### Pre-registration: the level-synchronous driver (`lockstep/<G>/<mode>`)

Fixed before any reference-host data for these arms. A change to a gate, cell, estimator or sample size after the first reference-host result is read relabels the outcome `INTERMEDIATE` and needs fresh runs (AGENTS.md §8.19). The driver is described in [ALGORITHMS.md](ALGORITHMS.md) §4c; it is the redesign named in the paragraph above (fixed-depth stepping with branch-free retirement), not a width choice.

**Build.** One build of branch `perf/batch-group-prefetch` carries every arm: `scalar`, `batch/<W>` (the shipped round-robin driver) and `lockstep/<G>/<mode>`. Cost and benefit therefore come from the same build (AGENTS.md §8.22.2).

**Cells.** The six groups of `benches/batch_lookup.rs`: `map_get_batch` and `set_contains_batch` over `cold_dram/4000000`, `warm/100000` and `dense_sorted`. `dense_sorted` is the population on which a prefetching path could repeat the recorded set-algebra loss (ALGORITHMS.md §3.4): every probe re-requests a resident line.

**Primary arm, named before data:** `lockstep/64/adaptive_scalar`. A group of 64 keys advances one level per sweep with line-targeted hints, and a group under one level-2 subtree runs the unchanged single-key walk instead. Every other `lockstep` arm is exploratory: reported, not gated. `batch/2`, the best measured round-robin width, is kept for context.

**Statistic.** Per group, the ratio `R = t(arm) / t(scalar)` over the same probes, with a BCa 95% interval over criterion per-sample times (`scripts/bca_bootstrap.py` defaults, 2,000 resamples), the estimator of `results/baseline_batch_lookup.json`. Sample size is the harness's criterion configuration, unchanged.

**Gates, all on the primary arm:**

- **G1, benefit.** `cold_dram`, both flavours: the upper bound of `R` is below 1.000.
- **G2, no warm loss.** `warm`, both flavours: the upper bound of `R` is at most 1.020.
- **G3, no dense loss.** `dense_sorted`, both flavours: the upper bound of `R` is at most 1.020.
- **G4, replication** (rule 18). G1–G3 hold in two separate dispatches of `/benchmark batch_lookup` at the same commit, and a cell is claimed only if it moved in the same direction in both.
- **G5, single-threaded bound** (AGENTS.md §2.7.4, §6). In the PR's `instruction-counts` job, every existing arm (`map_get/*`, `set_contains/*`, `sync_*` lookups, and the shipped `map_get_batch/*`, `set_contains_batch/*`) is within 0.1% of main.

`PASS` iff G1–G5. G1 met with G2 or G3 failed is a trade and is reported as one, not as a win. A `PASS` would justify a follow-up that switches `get_batch` / `contains_batch` to the new driver; it does not switch them by itself.

**Not evaluated by these dispatches.** The mechanism predictions (fewer branch misses per probe than `scalar`, more misses in flight, fewer L3-miss stalls than `lockstep/<G>/none`) need pinned `perf stat` counter runs. They are a separate step, and no mechanism is claimed for a G1 result until it has run (AGENTS.md §8.9).

### Result: the level-synchronous driver

**Verdict: a trade, not a `PASS`.** On the primary arm `lockstep/64/adaptive_scalar`, G1 (cold-DRAM benefit) and G3 (no dense loss) are met in both dispatches, G2 (no warm loss) fails in both, and G5 was not evaluated: the pull request is still a draft, so its `instruction-counts` job has not run. Every primary cell moved in the same direction in both runs, so G4's replication condition holds for the outcome as reported, including the G2 failure. Under the pre-registration a G1 result with G2 failed is reported as a trade, and it does not justify switching `get_batch` / `contains_batch` to this driver.

Ratios are `R = t(arm) / t(scalar)` with the pre-registered BCa 95% interval (`scripts/bca_bootstrap.py` ratio, 2,000 resamples, seed 42) over criterion's 20 per-sample times per arm; below 1.000 the arm is faster (workload: `core_batch_lookup`).

| gate | group | run 1 `R` [95% CI] | run 2 `R` [95% CI] | bound on the upper end | verdict |
|---|---|---|---|---|---|
| G1 | `map_get_batch/cold_dram/4000000` | 0.710 [0.704, 0.713] | 0.714 [0.712, 0.715] | < 1.000 | met, both runs |
| G1 | `set_contains_batch/cold_dram/4000000` | 0.770 [0.768, 0.772] | 0.772 [0.770, 0.775] | < 1.000 | met, both runs |
| G2 | `map_get_batch/warm/100000` | 1.280 [1.278, 1.281] | 1.281 [1.279, 1.283] | ≤ 1.020 | **failed**, both runs |
| G2 | `set_contains_batch/warm/100000` | 1.201 [1.200, 1.203] | 1.192 [1.191, 1.194] | ≤ 1.020 | **failed**, both runs |
| G3 | `map_get_batch/dense_sorted/4000632` | 0.939 [0.935, 0.941] | 0.940 [0.938, 0.941] | ≤ 1.020 | met, both runs |
| G3 | `set_contains_batch/dense_sorted/4000632` | 0.957 [0.954, 0.960] | 0.962 [0.957, 0.967] | ≤ 1.020 | met, both runs |
| G5 | `instruction-counts`, every existing lookup arm | — | — | within 0.1% of main | not evaluated |

The shipped round-robin driver at its best measured width, `batch/2`, from the same build and runs, for context: cold DRAM 1.022 [1.013, 1.025] and 1.023 [1.020, 1.026] (map), 1.016 [1.012, 1.018] and 1.015 [1.011, 1.018] (set); warm 0.977 [0.975, 0.979] and 0.978 [0.976, 0.981] (map), 0.944 [0.943, 0.946] and 0.943 [0.942, 0.945] (set); dense 1.073 [1.069, 1.075] and 1.075 [1.073, 1.077] (map), 1.108 [1.104, 1.112] and 1.114 [1.108, 1.120] (set). These are figures for this build at `94c51dc8`; the width-sweep table above is at `65fe26b0` and is not restated (workload: `core_batch_lookup`).

*(measured: 12th Gen Intel Core i9-12900F, 24 threads, 30 MiB L3, Linux 6.8.0, pinned to CPUs 0-15; commit `94c51dc8`; run 1 [run 48163832354](https://github.com/orieg/expanse/actions/runs/48163832354), artifact [`results/baseline_batch_lookup_lockstep_run1.json`](../results/baseline_batch_lookup_lockstep_run1.json); run 2 [run 48175090027](https://github.com/orieg/expanse/actions/runs/48175090027), artifact [`results/baseline_batch_lookup_lockstep_run2.json`](../results/baseline_batch_lookup_lockstep_run2.json). Both runs were judged undisturbed by the host watcher, with a worst foreign load of 0.09 and 0.11 core-equivalents; neither overlapped another run.)*

No mechanism is claimed for any of these cells. No counter run has been taken for this driver, so the warm loss and the cold gain are measured outcomes only, with their causes unmeasured (AGENTS.md §8.9).

**Exploratory arms, not gated.** The pre-registration named one primary arm; every other `lockstep` arm is reported here and decides nothing. A claim about any of them needs its own pre-registration and fresh runs (AGENTS.md §8.19). `lockstep/64/none`, which issues no hints, measured cold DRAM 0.639 [0.633, 0.641] and 0.643 [0.641, 0.645] (map), 0.639 [0.636, 0.641] and 0.639 [0.637, 0.641] (set); warm 0.944 [0.942, 0.945] and 0.950 [0.948, 0.954] (map), 0.983 [0.982, 0.984] and 0.981 [0.980, 0.983] (set); dense 1.003 [0.998, 1.005] and 1.012 [1.010, 1.014] (map, whose first-run interval contains 1.000, so it has no direction across the two runs), 1.251 [1.246, 1.256] and 1.251 [1.244, 1.256] (set) (workload: `core_batch_lookup`). The remaining exploratory arms (`lockstep/64/line`, `lockstep/32/line`, `lockstep/64/adaptive`, `lockstep/64/dedup`) are in the two artifacts and are not summarised here.

### Pre-registration: the no-hint lockstep arm (`lockstep/<G>/scalar_nohint`)

Fixed before any reference-host data for this arm. A change to a gate, cell, estimator or sample size after the first reference-host result is read relabels the outcome `INTERMEDIATE` and needs fresh runs (AGENTS.md §8.19).

**Not blind.** The mode was designed after reading the exploratory `lockstep/64/none` and the primary `lockstep/64/adaptive_scalar` readings of runs [48163832354](https://github.com/orieg/expanse/actions/runs/48163832354) and [48175090027](https://github.com/orieg/expanse/actions/runs/48175090027) at `94c51dc8` (previous section). Those two runs therefore cannot count toward this pre-registration. The test is two fresh dispatches of `/benchmark batch_lookup` at the commit that carries this section.

**Mode.** `get::PF_SCALAR_NOHINT` combines the two existing branches: a group whose first and last keys agree above the two low bytes runs the unchanged single-key walk, exactly as under `PF_ADAPTIVE_SCALAR`; every other group runs the lockstep sweep with no hints, exactly as under `PF_NONE`. No existing mode, the shipped `get_batch` / `contains_batch`, or any non-batch path changes.

**Build.** One build of branch `perf/batch-group-prefetch` carries every arm, so cost and benefit come from the same build (AGENTS.md §8.22.2).

**Primary arm, named before data:** `lockstep/64/scalar_nohint`. Secondary, reported and not gated: `lockstep/32/scalar_nohint`, `lockstep/64/none`, `lockstep/64/adaptive_scalar`.

**Cells and statistic.** Unchanged from the previous pre-registration: the six groups of `benches/batch_lookup.rs` (`map_get_batch` and `set_contains_batch` over `cold_dram/4000000`, `warm/100000` and `dense_sorted`), and per group the ratio `R = t(arm) / t(scalar)` with a BCa 95% interval (`scripts/bca_bootstrap.py` ratio defaults, 2,000 resamples, seed 42) over criterion's per-sample times. Sample size is the harness's criterion configuration, unchanged.

**Gates, all on the primary arm, with the bounds of the previous pre-registration:**

- **G1, benefit.** `cold_dram`, both flavours: the upper bound of `R` is below 1.000.
- **G2, no warm loss.** `warm`, both flavours: the upper bound of `R` is at most 1.020.
- **G3, no dense loss.** `dense_sorted`, both flavours: the upper bound of `R` is at most 1.020.
- **G4, replication** (rule 18). G1–G3 hold in two separate dispatches at the same commit, and a cell is claimed only if it moved in the same direction in both.
- **G5, single-threaded bound** (AGENTS.md §2.7.4, §6). In the PR's `instruction-counts` job, every existing arm (`map_get/*`, `set_contains/*`, `sync_*` lookups, and the shipped `map_get_batch/*`, `set_contains_batch/*`) is within 0.1% of main.

`PASS` iff G1–G5. G1 met with G2 or G3 failed is a trade and is reported as one, not as a win. A `PASS` would justify a follow-up pull request that switches `get_batch` / `contains_batch` to this mode; it does not switch them by itself.

**Group census (measured, deterministic).** The mode's branch depends only on the probe stream, so which groups take the single-key walk is counted rather than predicted. The harness prints, at sweep setup and outside the timed region, how many of the `G`-aligned groups its timed loop visits (every whole 1,024-probe chunk) pass the first/last test. `cargo test --bench batch_lookup -p expanse-trie -- --nocapture lockstep/64/scalar_nohint` at `70f2ef66`, the code commit before this section, printed:

| cells | `G = 32` | `G = 64` |
|---|---|---|
| `cold_dram/4000000` | 0 of 65,536 | 0 of 32,768 |
| `warm/100000` | 0 of 8,192 | 0 of 4,096 |
| `dense_sorted` | 249,984 of 249,984 | 124,992 of 124,992 |

Both flavours of a cell read the same probes, so one count covers both. On these cells the mode therefore runs exactly the `PF_NONE` sweep on every cold and warm group and exactly the single-key walk on every dense group.

**Predictions (unmeasured expectations, derived only from the census and the two earlier runs).** Each names the observation that would falsify it. The earlier figures are those of the previous section, from [`results/baseline_batch_lookup_lockstep_run1.json`](../results/baseline_batch_lookup_lockstep_run1.json) and [`results/baseline_batch_lookup_lockstep_run2.json`](../results/baseline_batch_lookup_lockstep_run2.json) (workload: `core_batch_lookup`).

- **P1, cold.** With no cold group clustered, `lockstep/64/scalar_nohint` runs the `lockstep/64/none` code on every cold group and is expected near that arm's 0.639–0.643 (map) and 0.639 (set). Falsified if, in either dispatch, its cold point estimate differs from the same run's `lockstep/64/none` point estimate by more than 0.02 in `R`, in either flavour.
- **P2, warm.** With no warm group clustered, it is expected near `lockstep/64/none`'s 0.944–0.950 (map) and 0.981–0.983 (set). Falsified on the same criterion against the same run's `lockstep/64/none` warm cells.
- **P3, dense.** With every dense group clustered, it runs the `lockstep/64/adaptive_scalar` code on every dense group and is expected near that arm's 0.939–0.940 (map) and 0.957–0.962 (set). Falsified on the same criterion against the same run's `lockstep/64/adaptive_scalar` dense cells.

The predictions are not gates; the verdict is G1–G5. A P1–P3 failure with the gates met is reported beside the verdict, since identical code on identical groups reading differently in the same run would point at a defect in the harness or the mode.

**Not evaluated by these dispatches.** No mechanism is claimed for any outcome; the counter predictions of the previous pre-registration need pinned `perf stat` runs (AGENTS.md §8.9).

### Result: the no-hint lockstep arm

**Verdict: `PASS` as pre-registered, for the arm as a spike; no switch.** On the primary arm `lockstep/64/scalar_nohint`, G1 (cold-DRAM benefit), G2 (no warm loss) and G3 (no dense loss) are met in both dispatches at `0ae5ee5a`, the commit that carries the pre-registration. Every primary cell's interval lies below 1.000 in both runs, so each moved in the same direction twice and G4 holds. G5 is met at `afabf5f4`, where the shipped `get_batch` / `contains_batch` still ran the round-robin driver: it bounds the instructions the spike's code adds to the existing arms, and says nothing about a switch, under which the `map_get_batch` and `set_contains_batch` arms run the new driver. A switch was measured on this pull request and is not shipped: it regressed `map_get_batch/random` by 3.86% and `set_contains_batch/random` by 4.76% against main (measured: `instruction-counts`, commit `88581eb1`, [run 48465391441](https://github.com/orieg/expanse/actions/runs/48465391441)), and was reverted. Under the pre-registration a `PASS` justifies a follow-up pull request that switches `get_batch` / `contains_batch` to this mode; that pull request pre-registers its own gates, against the round-robin `batch/8` driver as well as the scalar walk, and names the Callgrind arms the switch is expected to lose with a bound for each.

Ratios are `R = t(arm) / t(scalar)` with the pre-registered BCa 95% interval (`scripts/bca_bootstrap.py` ratio, 2,000 resamples, seed 42) over criterion's 20 per-sample times per arm; below 1.000 the arm is faster (workload: `core_batch_lookup`).

| gate | group | run 1 `R` [95% CI] | run 2 `R` [95% CI] | bound on the upper end | verdict |
|---|---|---|---|---|---|
| G1 | `map_get_batch/cold_dram/4000000` | 0.628 [0.625, 0.630] | 0.627 [0.623, 0.629] | < 1.000 | met, both runs |
| G1 | `set_contains_batch/cold_dram/4000000` | 0.636 [0.633, 0.640] | 0.636 [0.632, 0.638] | < 1.000 | met, both runs |
| G2 | `map_get_batch/warm/100000` | 0.992 [0.991, 0.994] | 0.984 [0.980, 0.987] | ≤ 1.020 | met, both runs |
| G2 | `set_contains_batch/warm/100000` | 0.981 [0.980, 0.983] | 0.979 [0.978, 0.981] | ≤ 1.020 | met, both runs |
| G3 | `map_get_batch/dense_sorted/4000632` | 0.952 [0.950, 0.954] | 0.949 [0.947, 0.951] | ≤ 1.020 | met, both runs |
| G3 | `set_contains_batch/dense_sorted/4000632` | 0.929 [0.925, 0.933] | 0.928 [0.924, 0.934] | ≤ 1.020 | met, both runs |
| G4 | the six cells above | — | — | same direction in both runs | met |
| G5 | `instruction-counts`, every existing lookup arm | — | — | within 0.1% of main | met at `afabf5f4`, before any switch: 0 regressed arms ([run 48385651700](https://github.com/orieg/expanse/actions/runs/48385651700)) |

**Predictions.** Each is the primary arm's point estimate minus the reference arm's point estimate from the same run, against the pre-registered tolerance of ±0.02 in `R`. All three hold in both runs and both flavours (workload: `core_batch_lookup`).

| prediction | reference arm | group | run 1 difference | run 2 difference | holds |
|---|---|---|---|---|---|
| P1 | `lockstep/64/none` | `map_get_batch/cold_dram/4000000` | −0.014 | −0.014 | yes |
| P1 | `lockstep/64/none` | `set_contains_batch/cold_dram/4000000` | +0.000 | −0.002 | yes |
| P2 | `lockstep/64/none` | `map_get_batch/warm/100000` | +0.007 | +0.005 | yes |
| P2 | `lockstep/64/none` | `set_contains_batch/warm/100000` | −0.004 | −0.001 | yes |
| P3 | `lockstep/64/adaptive_scalar` | `map_get_batch/dense_sorted/4000632` | +0.001 | −0.001 | yes |
| P3 | `lockstep/64/adaptive_scalar` | `set_contains_batch/dense_sorted/4000632` | +0.010 | +0.012 | yes |

The tolerance is met, but on three cells the primary arm's interval does not overlap its reference arm's in either run, although the census says both run the same code on the same groups: cold-DRAM `map_get_batch`, where `lockstep/64/none` measured 0.642 [0.638, 0.644] and 0.641 [0.637, 0.644]; warm `map_get_batch`, 0.985 [0.983, 0.986] and 0.979 [0.974, 0.982]; and dense `set_contains_batch`, where `lockstep/64/adaptive_scalar` measured 0.919 [0.915, 0.924] and 0.917 [0.913, 0.921] (workload: `core_batch_lookup`). The pre-registration fixed the ±0.02 criterion, not interval overlap, so these separations do not falsify P1–P3. Their cause is unmeasured; the per-group branch the mode adds is one candidate and arm-specific code placement is another, and neither has been tested (AGENTS.md §8.9).

*(measured: 12th Gen Intel Core i9-12900F, 24 threads, 30 MiB L3, Linux 6.8.0, pinned to CPUs 0-15; commit `0ae5ee5a`; run 1 [run 48195248303](https://github.com/orieg/expanse/actions/runs/48195248303), artifact [`results/baseline_batch_lookup_nohint_run1.json`](../results/baseline_batch_lookup_nohint_run1.json); run 2 [run 48203800148](https://github.com/orieg/expanse/actions/runs/48203800148), artifact [`results/baseline_batch_lookup_nohint_run2.json`](../results/baseline_batch_lookup_nohint_run2.json). Both runs were judged undisturbed by the host watcher, with a worst foreign load of 0.14 and 0.12 core-equivalents; neither overlapped another run.)*

**Secondary arms, not gated.** `lockstep/32/scalar_nohint` measured cold DRAM 0.658 [0.654, 0.660] and 0.657 [0.653, 0.659] (map), 0.678 [0.673, 0.680] and 0.678 [0.674, 0.681] (set); warm 0.984 [0.983, 0.986] and 0.979 [0.974, 0.982] (map), 0.970 [0.969, 0.972] and 0.968 [0.966, 0.969] (set); dense 0.974 [0.972, 0.976] and 0.970 [0.968, 0.972] (map), 0.965 [0.959, 0.971] and 0.952 [0.947, 0.958] (set). In the same runs `lockstep/64/adaptive_scalar` again lost on `warm`, 1.331 [1.329, 1.333] and 1.322 [1.315, 1.325] (map), 1.190 [1.188, 1.191] and 1.190 [1.188, 1.191] (set), and `lockstep/64/none` again lost on `dense_sorted`, 1.037 [1.035, 1.038] and 1.035 [1.033, 1.037] (map), 1.381 [1.376, 1.388] and 1.371 [1.366, 1.377] (set) (workload: `core_batch_lookup`). These arms decide nothing here.

No mechanism is claimed for any cell. No counter run has been taken for this mode (AGENTS.md §8.9).


### Attribution: the instruction cost of switching the shipped batch entries

This section records a Callgrind attribution of the reverted switch (previous section). It is commit 1 of the switch study, and it sets that study's instruction bounds; it gates nothing itself. Two replica trees were built: `afabf5f4`, the round-robin driver, and `88581eb1`, `get_batch` / `contains_batch` on `*_batch_lockstep::<64, PF_SCALAR_NOHINT>`. They ran with CI's compiler and the bench profile with line info. Their deltas match the `instruction-counts` job of [run 48465391441](https://github.com/orieg/expanse/actions/runs/48465391441) to 0.01 percentage points.

| arm (50,000 probes) | round-robin Ir | lockstep Ir | change | per probe |
|---|---|---|---|---|
| `map_get_batch/random` | 8,534,782 | 8,864,081 | +3.86% | +6.59 |
| `map_get_batch/random_miss50` | 7,434,202 | 7,712,750 | +3.75% | +5.57 |
| `map_get_batch/seq_sorted` | 9,888,069 | 6,851,502 | −30.71% | −60.73 |
| `set_contains_batch/random` | 8,372,803 | 8,771,378 | +4.76% | +7.97 |
| `set_contains_batch/random_miss50` | 7,413,122 | 7,766,775 | +4.77% | +7.07 |
| `set_contains_batch/seq_sorted` | 8,498,408 | 5,606,116 | −34.03% | −57.85 |

*(measured: x86_64 Linux build host, Callgrind through iai-callgrind-runner 0.16.1, rustc 1.100.1; commits `afabf5f4` and `88581eb1`; artifact [`results/batch_switch_callgrind_attribution.json`](../results/batch_switch_callgrind_attribution.json).)* Callgrind counts are exact, so no interval applies. The scalar `map_get` and `set_contains` arms are identical between the two builds.

On the random arms, every 64-key group takes the lockstep sweep, because none falls under one level-2 subtree. On `map_get_batch/random`:

- **Removed:** the round-robin loop, 1.82M Ir, plus 0.37M of inlined range checks.
- **Added:** the sweep, 1.20M; its unchecked index helpers, 0.45M; per-group lane setup, 0.40M; lane write-backs in the step, 0.15M.
- **Unattributed:** 0.42M sits on instructions with no debug line.
- **Saved by the dropped read hint:** 0.08M of prefetches and 0.15M in `node.rs`. That offsets part of the added cost, not all of it.

`set_contains_batch/random` has the same shape. On `seq_sorted`, every group passes the group test and runs the single-key walk. The whole 31–34% reduction comes from that fallback, not from the sweep.

The sweep's per-step bookkeeping is therefore the cost, and removing it means changing the sweep, not the step functions. That last point is a reading of these counts only. No counter run has been taken, and nothing here says what these instructions cost in cycles.

### Pre-registration: switching the shipped batch entries to the no-hint lockstep driver

Fixed before any reference-host data for this build. A change to a gate, cell, estimator or sample size after the first reference-host result is read relabels the outcome `INTERMEDIATE` and needs fresh runs (AGENTS.md §8.19).

**Change under test.** `ExpanseMap::get_batch`, `ExpanseSet::contains_batch`, `get::get_map_batch` and `get::test_set_batch` call `*_batch_lockstep::<64, PF_SCALAR_NOHINT>` in place of the round-robin `*_batch_w::<BATCH_WIDTH>`. The `ablation-roundrobin-batch` feature restores the round-robin driver. One build carries the switch, every arm and the gates, so cost and benefit come from the same build (AGENTS.md §8.22.2).

**Not blind.** Three earlier readings are known:

- The two dispatches at `0ae5ee5a` ([*Result: the no-hint lockstep arm*](#result-the-no-hint-lockstep-arm)) measured `lockstep/64/scalar_nohint` against `batch/8` in the same runs. As ratios of per-arm sample means, which are not the gate estimator, they read 0.578 on cold-DRAM `map_get_batch`, 0.579 on `set_contains_batch`, 0.737–0.739 and 0.662 on warm, and 0.981–0.996 and 0.791–0.794 on dense (`results/baseline_batch_lookup_nohint_run1.json`, `results/baseline_batch_lookup_nohint_run2.json`). Dense `map_get_batch` sits near the S3 bound below.
- A switch build at `88581eb1` retired 3.86% more instructions on `map_get_batch/random` and 4.76% more on `set_contains_batch/random` than its parent ([run 48465391441](https://github.com/orieg/expanse/actions/runs/48465391441)).
- Its attribution (previous section) was read before the S7 bounds below were set, and they were set from it.

None of the earlier runs counts toward these gates. The test is two fresh dispatches of `/benchmark batch_lookup` at the commit that carries the switch.

**Arms.** In every group, `shipped` calls `get_batch` / `contains_batch` themselves, so in this build it measures the switched entry. The comparator is `batch/8`, the round-robin driver at the width the entry shipped with, which it replaces. `scalar` is reported for context. The gate statistic is `R = t(shipped) / t(batch/8)` over the same probes, with a BCa 95% interval (`scripts/bca_bootstrap.py` ratio, 2,000 resamples, seed 42) over criterion's 20 per-sample times per arm. Below 1.000, the switched entry is faster.

**Cells.** These are the six groups of the earlier pre-registrations (`cold_dram/4000000`, `warm/100000` and `dense_sorted`, each for map and set), plus the `switch_*` groups of `benches/batch_lookup.rs`:

- `switch_sorted_sparse`: the cold-DRAM stream, sorted.
- `switch_all_hit`: 100% hits.
- `switch_calls_8`, `switch_calls_32`, `switch_calls_64`: the cold-DRAM stream passed 8, 32 or 64 keys per call.
- `switch_half_clustered`: 64-key groups alternating between a clustered and a scattered group over the dense population.

**Group census.** The harness prints this census at setup. It is recorded here from `cargo test --bench batch_lookup -p expanse-trie -- --nocapture` at the commit carrying this section:

| groups | 64-key groups of the probe stream passing the group test |
|---|---|
| `cold_dram/4000000`, `warm/100000` | 0 of 32,768 and 0 of 4,096 |
| `dense_sorted` | 124,992 of 124,992 |
| `switch_sorted_sparse`, `switch_all_hit` | 0 of 32,768 each |
| `switch_half_clustered` | 16,516 of 32,768 |

The census reads the stream in 64-key slices. In `switch_calls_8` and `switch_calls_32` each call is its own group, which the census does not count. `switch_half_clustered` passes 16,516 groups rather than 16,384, because the test compares only a group's first and last key: about 0.8% of its scattered groups pass by chance (2^16 / 8,000,000 × 16,384 ≈ 134). The harness prints `G = 32` as well; it is not used here.

**Gates, all on `shipped` against `batch/8`:**

- **S1, benefit.** `cold_dram`, both flavours: the upper bound of `R` is below 1.000.
- **S2, no warm loss.** `warm`, both flavours: the upper bound of `R` is at most 1.020.
- **S3, no dense loss.** `dense_sorted`, both flavours: the upper bound of `R` is at most 1.020.
- **S4, no loss in the new regimes.** Every `switch_*` group, both flavours: the upper bound of `R` is at most 1.020.
- **S5, replication** (rule 18). S1–S4 hold in both dispatches at the same commit, and a cell is claimed only if it moved in the same direction in both.
- **S6, untargeted instructions** (AGENTS.md §2.7.4, §6). In the pull request's `instruction-counts` job, every arm other than `map_get_batch/*` and `set_contains_batch/*` is within 0.1% of main.
- **S7, targeted instructions.** Each `map_get_batch/*` and `set_contains_batch/*` arm stays within the bound commit 1 set for it:

| arm | measured cost (commit 1) | bound on the change against main |
|---|---|---|
| `map_get_batch/random` | +3.86% | at most +4.5% |
| `map_get_batch/random_miss50` | +3.75% | at most +4.5% |
| `set_contains_batch/random` | +4.76% | at most +5.5% |
| `set_contains_batch/random_miss50` | +4.77% | at most +5.5% |
| `map_get_batch/seq_sorted` | −30.71% | at most −25% |
| `set_contains_batch/seq_sorted` | −34.03% | at most −25% |

The margins over the commit-1 costs absorb codegen drift between the replica commits and this branch. They are not a target. These four losing arms exceed the automated gate's 0.5% floor, so the pull request body carries an `allow-regression:` line. That line names the four arms, cites this section, and cites the pull request's own `instruction-counts` run that measured them.

`PASS` iff S1–S7. A failure on any gate leaves the shipped entries on the round-robin driver, and the switch commit is reverted before merge. S1 met with S2, S3 or S4 failed is a trade. It is reported as a trade, not as a win, and it does not switch the entries.

**Not gated, reported.** One pinned counter run: `cycles`, `instructions`, `l1d_pend_miss.pending_cycles` and `br_misp_retired.all_branches` per probe on `shipped` and `batch/8`, cold and warm, on P-cores and E-cores separately. The event groups are split so `cycle_activity.stalls_l3_miss` is not co-scheduled to zero. No mechanism is claimed for any cell until that run is read (AGENTS.md §8.9). No AArch64 cell is in scope: a `PASS` holds for x86_64 on the reference host, and the pull request says so.

### Result: switching the shipped batch entries

**Verdict: not `PASS`; a trade, and no switch.** S4 is not met. On `switch_calls_8`, where every call passes 8 keys, the switched entry is slower than `batch/8` in both flavours and both dispatches, with upper bounds of 1.115 and 1.116 against the 1.020 bound. Every other cell's interval lies below 1.000 in both runs. S1, S2, S3 and the other ten S4 cells are met, and every cell moved in the same direction in both runs (S5). S6 and S7 are met (below). Under the pre-registration, S1 met with S4 not met is a trade, and it does not switch the entries. The switch commit `cca0db50` is reverted on this pull request, and `get_batch` / `contains_batch` stay on the round-robin driver.

Ratios are `R = t(shipped) / t(batch/8)`, with the pre-registered BCa 95% interval: `scripts/bca_bootstrap.py` ratio, 2,000 resamples, seed 42, over criterion's 20 per-sample times per arm. Below 1.000, the switched entry is faster (workload: `core_batch_lookup`).

| gate | group | run 1 `R` [95% CI] | run 2 `R` [95% CI] | bound on the upper end | verdict |
|---|---|---|---|---|---|
| S1 | `map_get_batch/cold_dram/4000000` | 0.567 [0.565, 0.570] | 0.568 [0.567, 0.569] | < 1.000 | met, both runs |
| S2 | `map_get_batch/warm/100000` | 0.730 [0.729, 0.731] | 0.732 [0.731, 0.734] | ≤ 1.020 | met, both runs |
| S3 | `map_get_batch/dense_sorted/4000632` | 0.987 [0.985, 0.990] | 0.987 [0.986, 0.988] | ≤ 1.020 | met, both runs |
| S4 | `map_get_batch/switch_sorted_sparse/4000000` | 0.608 [0.607, 0.609] | 0.607 [0.605, 0.610] | ≤ 1.020 | met, both runs |
| S4 | `map_get_batch/switch_all_hit/4000000` | 0.915 [0.911, 0.917] | 0.911 [0.909, 0.913] | ≤ 1.020 | met, both runs |
| S4 | `map_get_batch/switch_half_clustered/4000632` | 0.944 [0.936, 0.947] | 0.946 [0.943, 0.949] | ≤ 1.020 | met, both runs |
| S4 | `map_get_batch/switch_calls_8/4000000` | 1.110 [1.107, 1.115] | 1.113 [1.110, 1.116] | ≤ 1.020 | **not met**, both runs |
| S4 | `map_get_batch/switch_calls_32/4000000` | 0.730 [0.729, 0.732] | 0.725 [0.722, 0.727] | ≤ 1.020 | met, both runs |
| S4 | `map_get_batch/switch_calls_64/4000000` | 0.612 [0.611, 0.614] | 0.611 [0.609, 0.613] | ≤ 1.020 | met, both runs |
| S1 | `set_contains_batch/cold_dram/4000000` | 0.564 [0.562, 0.570] | 0.559 [0.555, 0.561] | < 1.000 | met, both runs |
| S2 | `set_contains_batch/warm/100000` | 0.635 [0.634, 0.636] | 0.635 [0.634, 0.636] | ≤ 1.020 | met, both runs |
| S3 | `set_contains_batch/dense_sorted/4000632` | 0.769 [0.768, 0.771] | 0.780 [0.777, 0.785] | ≤ 1.020 | met, both runs |
| S4 | `set_contains_batch/switch_sorted_sparse/4000000` | 0.610 [0.609, 0.611] | 0.609 [0.605, 0.611] | ≤ 1.020 | met, both runs |
| S4 | `set_contains_batch/switch_all_hit/4000000` | 0.913 [0.911, 0.916] | 0.915 [0.912, 0.917] | ≤ 1.020 | met, both runs |
| S4 | `set_contains_batch/switch_half_clustered/4000632` | 0.956 [0.954, 0.958] | 0.956 [0.953, 0.958] | ≤ 1.020 | met, both runs |
| S4 | `set_contains_batch/switch_calls_8/4000000` | 1.111 [1.106, 1.115] | 1.113 [1.111, 1.116] | ≤ 1.020 | **not met**, both runs |
| S4 | `set_contains_batch/switch_calls_32/4000000` | 0.747 [0.745, 0.748] | 0.743 [0.741, 0.745] | ≤ 1.020 | met, both runs |
| S4 | `set_contains_batch/switch_calls_64/4000000` | 0.605 [0.601, 0.608] | 0.609 [0.608, 0.611] | ≤ 1.020 | met, both runs |
| S5 | every cell above | — | — | same direction in both runs | met |
| S6 | `instruction-counts`, the 381 untargeted arms | — | — | within 0.1% of main | met: 0.0000% on every arm ([run 48508484137](https://github.com/orieg/expanse/actions/runs/48508484137)) |
| S7 | `map_get_batch/*`, `set_contains_batch/*` | — | — | the bounds commit 1 set | met: map then set, `random` +3.86% and +4.76%, `random_miss50` +3.75% and +4.77%, `seq_sorted` −30.71% and −34.03% ([run 48508484137](https://github.com/orieg/expanse/actions/runs/48508484137)) |

*(measured: 12th Gen Intel Core i9-12900F, 24 threads, 30 MiB L3, Linux 6.8.0, pinned to CPUs 0-15; commit `cca0db50`; run 1 [run 48523802794](https://github.com/orieg/expanse/actions/runs/48523802794), artifact [`results/baseline_batch_lookup_switch_run1.json`](../results/baseline_batch_lookup_switch_run1.json); run 2 [run 48534236587](https://github.com/orieg/expanse/actions/runs/48534236587), artifact [`results/baseline_batch_lookup_switch_run2.json`](../results/baseline_batch_lookup_switch_run2.json). Both runs were judged undisturbed by the host watcher, with a worst foreign load of 0.14 and 0.11 core-equivalents; neither overlapped another run.)*

**Discarded run.** An earlier dispatch at the same commit, [run 48513360223](https://github.com/orieg/expanse/actions/runs/48513360223), was voided by the host watcher. Within its first two minutes, the host's `apt-daily` timer put up to 1.02 core-equivalents of foreign load on the pinned CPUs, across six samples. None of its numbers were read, and none are reported (AGENTS.md §8.17).

**What the loss is not.** The `switch_calls_32` and `switch_calls_64` cells, with 32 and 64 keys per call, are met with room. The census does not count 8-key calls as groups, so the loss is not a group-test effect. Its cause is unmeasured: one candidate is the per-call setup of a 64-lane sweep over 8 keys, and nothing here tests it (AGENTS.md §8.9). The pre-registered counter run was not taken, because the verdict does not depend on it.

A follow-up that switches only calls at or above some length would be a new design. It would need its own pre-registration and fresh runs, and these cells cannot select its threshold after the fact (AGENTS.md §8.19).

## Benchmark suite vocabulary


The suites below are declared once, in [`.github/bench-suites.json`](../.github/bench-suites.json). The workflow's resolver, this table, and the `workflow_dispatch` dropdown all derive from that file, and `scripts/check_bench_suites.py` (run by the `lint` CI job) fails when any of them disagree.

<!-- BEGIN GENERATED: bench-suites -->
<!-- Generated from `.github/bench-suites.json` by
     `python3 scripts/check_bench_suites.py --write`. Do not hand-edit:
     the `lint` CI job fails when this block and the manifest disagree. -->

`/bench` with no argument runs `all`. The argument is matched as a whole token against this table — never as a substring — and an unrecognised argument is refused by name with no benchmark run.

| Suite | Instrument | What it runs |
|---|---|---|
| `all` | Callgrind | Default for a bare `/bench`: dual-pass Callgrind over `instructions` and `vs_stock`, the two B/key examples, the paired `bench_vs_libjudy` wall-clock comparison, and the fast comparative sweep. |
| `extended` (alias `full`) | Callgrind | Everything in `all`, plus the multi-population scaling sweep and the microarchitecture target-CPU matrix (`bench_report.py --extended --arch-sweep`). |
| `vs_stock` | Callgrind | C ABI drop-in parity against the stock oracle (`expanse-capi`), dual-pass against the base ref. |
| `instructions` | Callgrind | Core deterministic Callgrind instruction counters plus the 64-bit and 32-bit B/key examples, dual-pass against the base ref. |
| `vs_libjudy` | wall-clock | Paired wall-clock comparison of `libexpanse` against a dlopen'd stock libjudy through the identical C surface, arms interleaved per round (`bench_vs_libjudy`). |
| `comparative` | wall-clock | Wall-clock head-to-head against hashbrown / BTreeMap, with the `bench_report.py --quick` markdown table. |
| `ycsb` | wall-clock | YCSB core workloads A–F on uniform-random and dense clustered keys (`benches/ycsb.rs`, `benches/ycsb_dense.rs`) through `scripts/ycsb_bench.py --suite core`: 100k, 1M and 10M populations, both insertion orders, one process per round with BCa intervals and paired per-round ratios. |
| `concurrency` | wall-clock | `Sync*` mixed read/write instrument (`benches/concurrency.rs` through `mixed_concurrency.py`): interleaved barrier-started rounds with BCa intervals on a reduced thread/workload sweep; report-only until a gate is pre-registered on it. |
| `mixed_concurrency_step2_gate` | wall-clock | #568 Step 2 gate run (`METHODOLOGY.md` §13) through `mixed_concurrency.py --step2-gate`: the head against `1edfa952` built with the head's `benches/concurrency.rs`, one process per window, `map` and `set` at 50/50 on 1 and 16 threads, 48 rounds, pin `0-15`; writes `baseline_concurrent_step2_gate.json`. |
| `concurrency_update_cells` | wall-clock | #1417 contended `update` cells (`METHODOLOGY.md` §39) through `mixed_concurrency.py --update-cells`: `update` against a held reader + `compare_exchange` loop on `map`, `str` and `bytes` at 1, 2, 4 and 8 threads, 0% read, one process per window, 36 rounds, pin `0,2,4,6,8,10,12,14`; writes `baseline_concurrent_update_cells.json`. |
| `concurrency_update_cells_fix` | wall-clock | #1417 change-build runs of the §39 cells (`METHODOLOGY.md` §40, amended in §40.8) through `mixed_concurrency.py --update-cells --change-build`: the same cells, rounds and pin as `concurrency_update_cells`, without the §39.5 void on the held arm measuring slower than `update`; writes `baseline_concurrent_update_cells_fix.json`, read against the §39.9 base pair by `--update-fix`. |
| `concurrency_update_cells_blob` | wall-clock | #1575 base-build runs of the blob map's contended `update` pair (`METHODOLOGY.md` §41) through `mixed_concurrency.py --update-cells --blob`: `SyncExpanseBlobMap::update` against a held reader + `compare_exchange` loop at 1, 2, 4 and 8 threads, 0% read, one process per window, 36 rounds, pin `0,2,4,6,8,10,12,14`; writes `baseline_concurrent_update_cells_blob.json`. |
| `concurrency_update_cells_blob_fix` | wall-clock | #1575 change-build runs of the blob pair (`METHODOLOGY.md` §41) through `mixed_concurrency.py --update-cells --blob --change-build`: the cells, rounds and pin of `concurrency_update_cells_blob`, without the §39.5 void on the held arm measuring slower than `update` (§41.4); writes `baseline_concurrent_update_cells_blob_fix.json`. |
| `writer_scaling` | wall-clock | Expanse-native multi-writer scaling sweep W in {1, 2, 4, 8} on physical cores; no third-party link. |
| `writer_scaling_diagnostic` | `perf stat` | Expanse multi-writer scaling diagnostic suite with hardware PMU frequency droop and perf c2c cache contention passes (Phase 1.5D, Refs #568); outputs diagnostic_writer_scaling.json. |
| `writer_scaling_ablation_unpadded_lock` | wall-clock | Expanse multi-writer scaling, default build vs the unpadded writer state (inverse of the promoted padding, Refs #568, #930); outputs ablation_unpadded_lock_writer_scaling.json. |
| `writer_scaling_ablation_unsharded_alloc` | wall-clock | Expanse multi-writer scaling, default build vs shared allocator accounting counters (Hypothesis D arm a inverse, Refs #568, #930); outputs ablation_unsharded_alloc_writer_scaling.json. |
| `writer_scaling_ablation_unstriped_freelist` | wall-clock | Expanse multi-writer scaling, default build vs unstriped collector freelists (Hypothesis D arm c unstriped, Refs #568); outputs ablation_unstriped_freelist_writer_scaling.json. |
| `writer_scaling_ablation_blob_shared_arena` | wall-clock | Expanse multi-writer scaling diagnostic: default build vs ablation-blob-shared-arena on the blob arm (Refs #929); outputs ablation_blob_shared_arena_writer_scaling.json. |
| `writer_scaling_ordered_readers` | wall-clock | Ordered readers on SyncExpanseMap: optimistic prev_before against with_locked over probe x (W, R) cells under the pin 0,2,4,6,8,10,12,14, with the P12.4 and P12.5 verdicts (#900, concurrency METHODOLOGY.md §12.4); outputs ordered_readers_writer_scaling.json. |
| `writer_scaling_set_ordered_readers` | wall-clock | Ordered readers on SyncExpanseSet (#1194, concurrency METHODOLOGY.md §36.6): optimistic prev_before against with_locked over probe x (W, R) cells under the pin 0,2,4,6,8,10,12,14, with the §36.8 run verdict; needs a harness with the set reader mode, so dispatch with ref set to the engine change's head SHA; outputs ordered_readers_set_writer_scaling.json. |
| `writer_scaling_band` | wall-clock | A shared BranchU crossing its demotion floor (#1208, concurrency METHODOLOGY.md §24): band and twin cells, default build and ablation-one-digit-band, over (W, R) under the pin 0,2,4,6,8,10,12,14, with the per-crossing band excess and P24.1; outputs branchu_band_writer_scaling.json. |
| `writer_scaling_count_cells` | wall-clock | Concurrent count under a writer (#1144, concurrency METHODOLOGY.md §23): uniform and one_top_byte probe modes over (W, R) in {(0,1), (1,0), (1,1), (4,0), (4,1)} under the pin 0,2,4,6,8,10,12,14; outputs count_cells_writer_scaling.json. |
| `writer_scaling_readers_only` | wall-clock | Readers-only scaling at W = 0 (#730): SyncExpanseMap, SyncExpanseSet and SyncExpanseStrMap readers at R in {1, 2, 4, 8}, one process per cell, throughput and occ-stats counters passes, under the applied pin; outputs baseline_readers_only_writer_scaling.json. No verdict until the #730 pre-registration exists. |
| `writer_scaling_scan` | wall-clock | Batch cursor scan on SyncExpanseMap (#1142, concurrency METHODOLOGY.md §32.5): scan vs next_after across probe x (W, R) cells under pin 0,2,4,6,8,10,12,14 with P32.3 ratios; outputs scan_cells_writer_scaling.json. |
| `writer_scaling_929_str_gate` | wall-clock | The #929 SyncExpanseStrMap multi-writer gate (concurrency METHODOLOGY.md §17.3): the str arm, default build vs ablation-str-serial-writers, interleaved (build x W) rounds at the registered 8 rounds and W in {1, 2, 4, 8}, one process per cell, under the applied pin (dispatch once per pin per run); outputs gate_929_str_writer_scaling.json with this run's §17.9 verdicts. |
| `writer_scaling_929_str_gate_v2` | wall-clock | The second #929 SyncExpanseStrMap multi-writer gate (concurrency METHODOLOGY.md §19.4): the same str cells as writer_scaling_929_str_gate (default build vs ablation-str-serial-writers, 8 interleaved rounds, W in {1, 2, 4, 8}, one process per cell, under the applied pin), read as G1 scaling, G2 level against the serialised build's best cell at any writer count, and G3 the single-writer price floor; outputs gate_929_str_v2_writer_scaling.json. |
| `writer_scaling_929_blob_gate` | wall-clock | The #929 SyncExpanseBlobMap multi-writer gate (concurrency METHODOLOGY.md §21.4): blob cells (default build vs ablation-blob-serial-writers, 8 interleaved rounds, W in {1, 2, 4, 8}, one process per cell, under the applied pin), read as G1 scaling, G2 level against the serialised build's best cell at any writer count, G3 the single-writer price floor, and zero-restart tripwire; outputs gate_929_blob_writer_scaling.json. |
| `writer_scaling_929_bytes_gate` | wall-clock | The #929 SyncExpanseBytesMap multi-writer gate (concurrency METHODOLOGY.md §22.4): bytes cells (default build vs ablation-bytes-serial-writers, 8 interleaved rounds, W in {1, 2, 4, 8}, one process per cell, under the applied pin), read as G1 scaling, G2 level against the serialised build's best cell at any writer count, G3 the single-writer price floor, G4 overwrite under skew, and zero-restart tripwire; outputs gate_929_bytes_writer_scaling.json. |
| `ycsb_concurrent` | wall-clock | Concurrent YCSB benchmark suite over SyncExpanseMap across competitor arms (Zipfian θ = 0.99 and uniform, read-latest and read-modify-write, METHODOLOGY.md §20, Refs #1006); outputs baseline_ycsb_concurrent.json. |
| `reclaim_stall` | wall-clock | The stall and the memory peak of blob-arena reclamation at the 1 GiB cap: per-operation insert and read latencies across triggered compactions on ExpanseBlobMap and SyncExpanseBlobMap, and refusals at a full arena (METHODOLOGY.md §29, Refs #1300); outputs baseline_reclaim_stall.json. |
| `reclaim_stall_free_gate` | wall-clock | G2 and G3 of the bounded chunk free (METHODOLOGY.md §42.3, Refs #1481): the SyncExpanseBlobMap W = 1, R = 2 overwrite cells at 200,000 and 3,600,000 live on the merge base and the head in one run, 5 interleaved rounds per (build, cell), the largest non-compaction insert latency and the peak heap; outputs gate_1481_reclaim_free.json. |
| `reclaim_stall_wait_share` | wall-clock | #1479 diagnostic on main (METHODOLOGY.md §51): the occ-stats build of the reclaim_stall harness over the SyncExpanseBlobMap cells, 5 rotated rounds, one process per (cell, round), and the share of the windows' thread CPU time spent in the three spin waits against the §51.3 threshold; no timed pass; dispatch once per cpu_pin (0-15 and 0,2,4,6,8,10,12,14); outputs diag_1479_wait_share.json. |
| `strmap_poll_stall` | wall-clock | The stall a periodic SyncExpanseStrMap::mem_used() reading puts on W inserting writers (METHODOLOGY.md §44, Refs #1586): arms none / len / mem_used interleaved per round at N = 2e6 and 2e7, W in {1, 4, 8}, T in {1 s, 100 ms}, 5 rounds, insert latency percentiles and per-poll durations, plus an untimed occ-stats counter pass; outputs baseline_strmap_poll_stall.json. |
| `strmap_poll_stall_g47` | wall-clock | G-stall of #1586 design B (METHODOLOGY.md §47): the §44 M1 cell (N = 2e7, W = 4, T = 1 s, both shapes) and a constant-N churn cell, arms none / len / mem_used interleaved per round, 5 rounds; PASS iff the BCa upper bound of the mem_used arm's per-round largest insert latency is at most 3 x the len arm's upper bound in every cell; dispatch with ref set to the change's head; outputs gate_1586_strmap_poll_stall.json. |
| `strmap_branchb_remove_g53` | wall-clock | G53-wall of the optimistic BranchB empty-child removal (METHODOLOGY.md §53, Refs #1610): the §52 churn cell (W = 4, 30 s, arm none) on short keys at N = 1e7 and 2e7, gated, and on routes keys at 2e7 as a control, on the merge base's build (carrying the head's harness) and the head's, 8 rounds with the build order alternating; PASS iff the BCa lower bound of the per-round head/base churn throughput ratio is at least 1.10 on both short cells; two dispatches make the gate; outputs gate_1610_strmap_branchb_remove.json. |
| `strmap_remove_split_g52` | wall-clock | Which removals take the serialised BranchSplitKind::Remove fallback on a SyncExpanseStrMap (METHODOLOGY.md §52, Refs #1610): the §47 churn cell (W = 4, 30 s, arm none) on both shapes at N in {2e6, 5e6, 1e7, 2e7, 5e7}, 5 rotated rounds, occ-stats build only; per round the Remove share of removals and its sub-split, BCa intervals over rounds; D1 classifies the cause at short N = 2e7, D2 compares the short share at 2e6 and 2e7; a cell whose projected memory MemAvailable does not cover is skipped and recorded; outputs diagnostic_1610_strmap_remove_split.json. |
| `writer_scaling_1586_str_vs_base` | wall-clock | G-scale of #1586 design B (METHODOLOGY.md §47): the str writer arm, the merge base's build (carrying the head's harness) against the head's, 8 interleaved (build x W) rounds, W in {1, 2, 4, 8}, one process per cell, under the applied pin; the paired C_head(W) / C_base(W) interval against the 0.90 floor; two dispatches make the gate; outputs gate_1586_str_writer_scaling.json. |
| `point_lookup_counters` | `perf stat` | Hardware performance counters (`perf stat`) over the random point-lookup path — `probe` minus `build`, with a BCa 95% interval per counter. Diagnostic only: it gates nothing, and it is the instrument the Callgrind `Ir` gate structurally cannot be. |
| `search_instructions` | Callgrind | Callgrind instruction counters for the inverted-index search kernels, dual-pass against the base ref. |
| `smoke_instructions` | Callgrind | Scaled-down Callgrind smoke counters, dual-pass against the base ref. The same instrument as the `callgrind-smoke` CI job, on the reference host. |
| `rmw_instructions` | Callgrind | Callgrind counts of the shipped `compare_exchange` and `update` entry points on `SyncExpanseMap`, `SyncExpanseStrMap`, `SyncExpanseBytesMap` and `SyncExpanseBlobMap`, the bytes map's value-to-absent exchange, and the absent-to-value (insert-if-absent) exchange on the map, string map and bytes map. A second binary, so its call sites cannot move the arms of `instructions` (Refs #1395); dual-pass against the base ref. |
| `leaf_cap_cascaded` | Callgrind | Callgrind `contains` / `get`, hit and miss, over 1M keys at 63 bits (λ = 30.52): the read path where `LEAF_CAP` changes the structure. Single-build; the cap-32 / cap-48 pair is two runs of it (`docs/benchmarks/hot_comparison/METHODOLOGY.md` §9.10.5). |
| `domain` | wall-clock | Interned set domain: posting-list algebra zero-overhead, ingestion, and zero-copy resolution. |
| `search_boolean` | wall-clock | Boolean posting-list intersection and union against the search baselines. |
| `search_wand` | wall-clock | WAND / top-k scoring over the inverted index. |
| `search_memory` | wall-clock | Live-heap footprint of the inverted index against the search baselines. |
| `search_inverted_index_dv` | wall-clock | The inverted-index suite's deletion-vector cells (METHODOLOGY section 7) through `docs/benchmarks/search_inverted_index/scripts/run_all.py --dv`: `ExpanseSet` and `ExpanseSet32` against `roaring-rs` and CRoaring with and without `run_optimize`, linked by the detached `crates/expanse-croaring-bench`, on sparse, clustered and prefix row-position sets of 10^6- and 10^7-row data files; build in both insertion orders, membership probes at 50% hit, ordered iteration, and a requested-bytes census checked against `scripts/dv_bounds.py`; one process per round (12 rounds) with BCa intervals on paired per-round ratios; writes `results/baseline_dv_*.json`. |
| `zset_zadd` | wall-clock | Sorted-set insert/update throughput against the skiplist baseline. |
| `zset_range` | wall-clock | Sorted-set range scans, forward and reverse. |
| `zset_rank` | wall-clock | Sorted-set rank and select queries. |
| `zset_memory` | wall-clock | Live-heap footprint of the sorted-set representation against the skiplist baseline. |
| `hashbrown_native_suite` | wall-clock | Core point-operation comparison against hashbrown. |
| `hashbrown_ycsb` | wall-clock | YCSB workloads on the hashbrown comparison arms (`benches/hashbrown_ycsb.rs`) through `scripts/ycsb_bench.py --suite hashbrown`: both insertion orders, one process per round with BCa intervals and paired per-round ratios. |
| `hashbrown_tail_latency` | wall-clock | Tail-latency percentiles against hashbrown, including rehash spikes. |
| `hashbrown_container_dists` | wall-clock | Key-distribution sensitivity sweep against hashbrown. |
| `hashbrown_pop_sweep` | wall-clock | Log-spaced population sweep (16 to 4M keys) of hit and miss lookup and live heap bytes/key against hashbrown and BTreeMap, locating the crossovers; one round per process, so the BCa intervals come from `hashbrown_comparison`. |
| `hashbrown_fifo_churn` | wall-clock | Constant-size FIFO churn (insert a batch of 128, remove the 128 oldest) against hashbrown and BTreeMap, below and above the LLC; one round per process, so the BCa intervals come from `hashbrown_comparison`. |
| `hashbrown_memory_alloc` | wall-clock | Live-heap and allocation-count comparison against hashbrown. |
| `large_values` | wall-clock | Blob-arena storage paths for values above the immediate capacity. |
| `python_concurrency` | wall-clock | Python multi-core read scaling across the pyo3 `py.detach` GIL-releasing path, against a GIL-serialised `dict` twin (`bindings/python/bench_concurrency.py`). |
| `rocksdb` | wall-clock | RocksDB pluggable MemTable: fillrandom / readrandom / seek / scan and RAM bytes-per-key against a fair variable-height skiplist baseline (`integrations/rocksdb`, C++ built against release libexpanse). |
| `rocksdb_concurrent` | wall-clock | RocksDB pluggable MemTable concurrent read scaling: readers 1..7 against an idle, paced and free-running writer, pre-registered in the suite's METHODOLOGY section 5 (#802). |
| `rocksdb_locate_profile` | `perf stat` | LBR call-graph sampling (`perf record --call-graph lbr`) of one idle reader in the RocksDB MemTable concurrent harness: the share of a Get inside the locked region and inside the trie call, the inputs the #802 narrowed-mutex arm is pre-registered on. Diagnostic only. |
| `rocksdb_concurrent_counters` | `perf stat` | Per-thread hardware counters (`perf stat --per-thread`) and a `perf c2c` round on the RocksDB MemTable concurrent arm: idle and paced writers at R = 1, 2 and 7 (#802, AGENTS.md section 8.20.5 steps 3-5). Diagnostic only, nothing is gated on a counter; dispatch once per `cpu_pin`. |
| `rocksdb_concurrent_heldout` | wall-clock | RocksDB pluggable MemTable concurrent read scaling with an idle writer only, readers 1..7 interleaved per round: the held-out reader counts (R = 3, 5, 6) the #802 idle-curve model check is evaluated on, pre-registered in the suite's METHODOLOGY section 5.12. Dispatch with `cpu_pin=0,2,4,6,8,10,12,14`. |
| `rocksdb_concurrent_narrowed` | wall-clock | RocksDB pluggable MemTable concurrent read scaling under two seek lock scopes, interleaved per round: `full` (the mutex over the whole locate phase) and `trie` (the mutex only around `expanse_map_prev_at_or_before`), idle and paced writers, readers 1, 2, 4, 7. The #802 narrowed-mutex arm, pre-registered in the suite's METHODOLOGY section 5.14. Dispatch once per `cpu_pin`. |
| `rocksdb_concurrent_optimistic_counters` | `perf stat` | Per-thread hardware counters on the #802 optimistic-seek arm: paced writer at R = 1 and R = 7 under the `full`, `trie` and `opt` seek lock scopes, 5 rounds per cell, with `ld_blocks.store_forward` added (METHODOLOGY section 5.16). Reported and never gated; the engine's read-fallback rate is named unavailable. Dispatch once per `cpu_pin`, never beside a timing run. |
| `rocksdb_concurrent_optimistic` | wall-clock | RocksDB pluggable MemTable concurrent read scaling under three seek lock scopes, interleaved per round: `full`, `trie` and `opt` (the locate phase takes no lock and reads an `expanse_sync_map_t` through a per-thread reader handle), idle and paced writers, readers 1, 2, 4, 7, 78 rounds per cell. The #802 optimistic-seek arm, pre-registered in the suite's METHODOLOGY section 5.16. Dispatch once per `cpu_pin`, after the single-threaded bound and the soundness gates pass on the measured head. |
| `embedded` | wall-clock | 32-bit embedded trie surface (`trie32` / `set32` / `map32` / `blobmap32`). |
| `embedded_memtable` | wall-clock | 32-bit embedded telemetry memtable & BLE tracker registry vs competitor baselines. |
| `batch_lookup` | wall-clock | Interleave-width sweep for the batched descent, on a cold-DRAM population and a cache-resident control. |
| `compare` | wall-clock | Standing container comparison harness across the core map and set types. |
| `bench_grammar_masks` | wall-clock | Grammar-constrained decoding mask cache and set algebra against roaring and dense bitmaps. |
| `art_lookup_hit` | wall-clock | Adaptive Radix Tree (ART) vs Expanse point lookup on 100% hit rate across key distributions. |
| `art_lookup_miss` | wall-clock | Adaptive Radix Tree (ART) vs Expanse point lookup on 50% hit / 50% rejection-sampled miss rate. |
| `art_insert` | wall-clock | Adaptive Radix Tree (ART) vs Expanse dynamic insertion throughput into cold structures. |
| `art_scan` | wall-clock | Adaptive Radix Tree (ART) vs Expanse ordered range scan and full container iteration. |
| `art_memory` | wall-clock | Adaptive Radix Tree (ART) vs Expanse live heap memory allocation census across population scales. |
| `art_small_payload` | wall-clock | Adaptive Radix Tree (ART) vs Expanse small-payload regime (<= 7 keys) lookups, inserts, and memory census. |
| `patricia_comparison` | wall-clock | Expanse vs three radix tries (`patricia_tree`, `fast_radix_trie`, `qp-trie`) through `docs/benchmarks/patricia_comparison/scripts/run_all.py`: live-heap census (requested and usable bytes), point lookup at 100% and 50% hit, cold-build insert in both orders, shared-prefix string lookup across four prefix lengths, full traversal and prefix scan; paired per-round ratios with BCa intervals; writes `results/baseline_*.json`. |
| `dns_names` | wall-clock | `ExpanseOrderedBytesMap` vs `BTreeMap` and `qp-trie` on DNS-shaped keys through `docs/benchmarks/dns_names/scripts/run_all.py`: exact lookup at 50% hit, predecessor, closest encloser, concurrent predecessor readers and a live-heap census, both insertion orders; one process per round (12 rounds, 8 for the concurrent readers) with BCa intervals on paired per-round ratios; writes `results/baseline_*.json`. |
| `dns_names_c` | wall-clock | The DNS-shaped key suite's C qp-trie arm (METHODOLOGY amendment A3) through `docs/benchmarks/dns_names/scripts/run_all.py --c-arms`: Knot DNS's qp-trie, linked from the pinned `third_party/knot` submodule by the detached `crates/expanse-dns-bench`, against the Expanse arms, `BTreeMap` and `qp-trie` on exact lookup, predecessor, closest encloser and a requested-bytes census; one process per round (12 rounds) with BCa intervals on per-round ratios over `knot_qp`; writes `results/baseline_c_*.json`. |
| `dns_names_c_bind` | wall-clock | The DNS-shaped key suite's BIND 9 qp-trie arm (METHODOLOGY amendment A4) through `docs/benchmarks/dns_names/scripts/run_all.py --c-arms --bind`: the `dns_names_c` binaries built with the `bind` feature, after `scripts/fetch_bind.sh` downloads a pinned BIND release and the -dev packages its build needs and builds libisc and libdns under the crate's target directory (nothing is installed); adds `bind_qp`, its pre-keyed lookup and BIND's one-call closest-ancestor lookup; writes `results/baseline_c_bind_*.json`. |
| `dns_names_c_dns` | wall-clock | The DNS-shaped key suite's `expanse_dns` arm (METHODOLOGY amendment A5) through `docs/benchmarks/dns_names/scripts/run_all.py --c-arms --dns`: `ExpanseDnsMap` on wire-form names (exact lookup, one-call closest encloser, predecessor), timed in the `dns_names_c_bind` build beside Knot DNS's and BIND 9's qp-tries and paired over each, with `expanse_dns_name` (`predecessor_name`, amendment A10) beside it on the predecessor lookup, then that build's live-heap census with the map's row and its row after `shrink_to_fit` (amendment A11); writes `results/baseline_c_dns_a11_*.json`. |
| `hashbrown_comparison` | wall-clock | ExpanseMap vs hashbrown (foldhash) vs BTreeMap through `docs/benchmarks/hashbrown_comparison/scripts/run_all.py --skip-ycsb`: the native, tail-latency, key-distribution and memory pillars, one process per round with BCa intervals and paired per-round ratios; writes `results/baseline_*.json`. |
| `patricia_d2_paging` | `perf stat` | Diagnostic D2 hardware PMU counters over 1M prefix scan (strmap_prefix_scan and strmap_prefix_scan_sorted) under normal 4 KiB vs 2 MiB transparent huge pages (GLIBC_TUNABLES=glibc.malloc.hugetlb=1) on the P-core PMU; evaluates dTLB elimination, L3 miss retention and surviving cycle gap (Refs #1096). |
| `hot_string_memory` | wall-clock | String-key live-heap census: HOT's C-string configuration vs ExpanseStrMap and ExpanseBytesMap, three columns per cell (index, external key storage, ownership). Driven by `docs/benchmarks/hot_comparison/run.sh strings --sensitivity` after the pinned `third_party/hot` submodule is fetched (needs an x86-64 host with AVX2 and BMI2, one process per cell); that one invocation also writes the insertion-order `baseline_string_sensitivity.json` and the `hot_string_latency` artifact, so the two tokens run the same command. |
| `hot_string_latency` | wall-clock | String-key point lookup (100% and 50% hit), cold-build insertion and ordered scan: HOT's C-string configuration vs ExpanseStrMap and ExpanseBytesMap; HOT's 255-byte key window reported per cell as a predicate. Driven by `docs/benchmarks/hot_comparison/run.sh strings --sensitivity` after the pinned `third_party/hot` submodule is fetched (needs an x86-64 host with AVX2 and BMI2, one process per cell); that one invocation also writes the insertion-order `baseline_string_sensitivity.json` and the `hot_string_memory` artifact, so the two tokens run the same command. |
| `masstree_string_latency` | wall-clock | Masstree vs ExpanseStrMap on byte-string keys: point lookup, insertion and ordered scan; Masstree's 255-byte key limit reported per cell as a predicate. Driven by `docs/benchmarks/masstree_comparison/run.sh` after the pinned `third_party/hot` and `third_party/masstree` submodules are fetched (x86-64 with AVX2 and BMI2; validation gate first, one process per cell); that invocation writes every single-threaded artifact of the suite, so `masstree_memory` runs the same command. |
| `masstree_memory` | wall-clock | Masstree vs Expanse live-heap census on two instruments — the shared allocator interposition (slab-quantized on Masstree, flagged where the quantum dominates) and each engine's own node census. Driven by `docs/benchmarks/masstree_comparison/run.sh` after the pinned `third_party/hot` and `third_party/masstree` submodules are fetched (x86-64 with AVX2 and BMI2; validation gate first, one process per cell); that invocation writes every single-threaded artifact of the suite, so `masstree_string_latency` runs the same command. |
| `masstree_concurrent` | wall-clock | Masstree vs SyncExpanseMap / SyncExpanseStrMap: writer throughput as writer count scales, reader throughput alongside, and the Expanse protocol's restart/fallback shares — the second route to the write-concurrency loss. Driven by `docs/benchmarks/masstree_comparison/run.sh --only-concurrent` after the pinned `third_party/hot` and `third_party/masstree` submodules are fetched (x86-64 with AVX2 and BMI2); writes `results/baseline_concurrent.json`. |
| `allocator_overhead` | wall-clock | Allocator overhead and RSS census at N = 10^7 on main and candidate head (two runs each): pre-shrink RSS across all shapes and shrink_to_fit RSS recovery fraction (Issue #1108, Gate G1). |

Bench targets deliberately **not** reachable from a slash command:

| Target | Why |
|---|---|
| `concurrency_blob_peak` | On hold: the registered cells cannot decide the question (`docs/benchmarks/concurrency/METHODOLOGY.md` section 34b: thread placement is not controlled or recorded, no cell separates thread count from core sharing, no counters are attached). Tracked in #1280; make the suite available in the change that registers the amended design. |
| `writer_scaling_padded` | The padded writer state landed as the production default (Refs #568, #930). Use writer_scaling_ablation_unpadded_lock to measure the packed layout it replaced. |
| `writer_scaling_ablation_alloc` | Arm (a) sharded allocator accounting counters landed as the production default (Refs #568, #930). Use writer_scaling_ablation_unsharded_alloc to measure the shared counters they replaced. |
| `writer_scaling_ablation_epoch` | Arm (b) slot-striped epoch bins landed as the production default standard with S=16 stripes and thread-exit slot recycling (Refs #568). Use writer_scaling to measure multi-writer performance on the reference host. |
| `writer_scaling_ablation_freelist` | Arm (c) per-stripe collector freelists landed as the production default standard (Refs #568). Use writer_scaling_ablation_unstriped_freelist to measure unstriped freelist contention. |
| `leaf_cap_cascaded_wallclock` | the measurement is a pair — the shipped `LEAF_CAP` against a `LEAF_CAP = 48` build-time patch — interleaved A/B/A/B under one lock and pin with a same-build A/A repeat; a single `cargo bench` measures one build and cannot produce it. Driven by `docs/benchmarks/hot_comparison/scripts/leaf_cap_cascaded_wallclock.sh` on the reference host. |
| `bench_llm_datastore` | needs the generated corpus under `docs/benchmarks/llm_inference/data/`, which is materialized by that suite's Python driver; run `docs/benchmarks/llm_inference/run.sh` instead. |
| `wasm_fuel` | runs on every PR in `ci.yml`'s `wasm-fuel` job against `results/baseline_wasm_fuel.json`; it needs no bare-metal host, so `/benchmark wasm_fuel` is refused by name and points here. |
| `domain_aarch64` | aarch64 arm; the /bench host is self-hosted x86-64. Run `.github/workflows/bench_aarch64.yml` via workflow_dispatch. Report-only: a shared hosted runner cannot resolve the provenance-check overhead, so no parity ratio may be quoted from it. |
| `rcpc_ab_aarch64` | needs a Linux AArch64 host with `lrcpc`; the /bench host is self-hosted x86-64. Run `.github/workflows/aarch64_rcpc_ab.yml` via workflow_dispatch, twice (docs/BENCHMARKING.md rule 18). |
| `avx512_bitmap` | needs `avx512vpopcntdq`, which the bare-metal reference host does not have (Alder Lake fuses AVX-512 off); on that host the sweep would report only its scalar arm. Run it on the AVX-512 lane instead — `.github/workflows/bench_avx512.yml`, `runs-on: [avx512]`. |
| `hot_memory_curve` | needs an initialised `third_party/hot` submodule and an x86-64 host with AVX2 and BMI2 — HOT does not build otherwise — and each cell must run in its own process because HOT's node pool is a process-global `static` (a warm pool undercounts memory by up to 3.3x). It is driven by `docs/benchmarks/hot_comparison/run.sh`, which takes the host-wide benchmark lock and sweeps expanse occupancy, not by `cargo bench`. |
| `hot_latency` | needs an initialised `third_party/hot` submodule and an x86-64 host with AVX2 and BMI2 — HOT does not build otherwise — and each cell must run in its own process because HOT's node pool is a process-global `static` (a warm pool undercounts memory by up to 3.3x). It is driven by `docs/benchmarks/hot_comparison/run.sh`, which takes the host-wide benchmark lock and sweeps expanse occupancy, not by `cargo bench`. |
| `hot_concurrent` | needs an initialised `third_party/hot` submodule plus HOT's nested `third-party/tbb` submodule (libtbb is built from it into the cargo build dir; no system package) and an x86-64 host with AVX2 and BMI2. Each cell runs in its own process because ROWEX's reclamation state is process-global, and all threads must sit inside the P-core pin. It is driven by `docs/benchmarks/hot_comparison/run.sh --only-concurrent`, which takes the host-wide benchmark lock, not by `cargo bench`. |
| `masstree_latency` | needs both `third_party/hot` and `third_party/masstree` submodules initialised and an x86-64 host with AVX2 and BMI2 (the crate also builds the HOT shim, and both arms are bound to `-march=haswell`). Each cell runs in its own process on a fresh Masstree thread slot because Masstree's pools and RCU limbo are per thread and outlive every table. It is driven by `docs/benchmarks/masstree_comparison/run.sh`, which runs the validation gate first and takes the host-wide benchmark lock, not by `cargo bench`. |
| `remove_retention` | a deterministic `mem_used()` census from an example, not a `[[bench]]` target: it needs no bare-metal host and reproduces to the byte on any 64-bit machine. Run `cargo run --release -p expanse-trie --example remove_retention -- --json <path>` (`docs/benchmarks/remove_retention/README.md`; pre-registration in `METHODOLOGY.md` there). |
<!-- END GENERATED: bench-suites -->

## Comparison targets

1. **C libjudy** — the headline comparison ("faster than the original, or explain why").
2. `std::collections::BTreeMap` / `HashMap` — the "why not just use std" baseline.
3. **Adaptive Radix Tree (ART)** (`blart` 0.5.0) — modern trie baseline ([#387](https://github.com/orieg/expanse/issues/387), `docs/benchmarks/art_comparison/`).
4. **Roaring Bitmaps** (`roaring` / `croaring`) — integer set and posting list baseline.
5. **Swiss Tables** (`hashbrown::HashMap`) — flat SIMD hash map baseline.
6. **Concurrent Maps** (`crossbeam-skiplist`, `dashmap`, `parking_lot::RwLock<BTreeMap>`) — multithreaded scalability baseline.
7. **HOT (Height Optimized Trie)** ([`speedskater/hot`](https://github.com/speedskater/hot) `96bf6fb`, C++ through FFI) — height-optimized trie baseline ([#660](https://github.com/orieg/expanse/issues/660), [`docs/benchmarks/hot_comparison/`](benchmarks/hot_comparison/README.md)). Memory is published as a curve across expanse occupancy rather than a cell per distribution: Arm A's winner changes three times across the swept range, so no single population identifies the comparison.
8. **Masstree** ([`kohler/masstree-beta`](https://github.com/kohler/masstree-beta) `1119842`, C++ through FFI, both the single-threaded and the concurrent configuration of its template) — trie-of-B+-trees baseline and the second measurement of write concurrency ([#661](https://github.com/orieg/expanse/issues/661), [`docs/benchmarks/masstree_comparison/`](benchmarks/masstree_comparison/README.md)). Its memory census carries two instruments — the shared allocator interposition, quantized to Masstree's 2 MiB pool slab, and Masstree's own node census — and insertion order is published as a sensitivity dimension because a B+-tree's insertion cost, leaf fill and footprint depend on it, and so do the trie's insertion cost and allocator footprint; only the trie's own node census is order-invariant.

## Methodology rules (binding)

0. **State the measured region, and verify it with an instrument.** Every
   benchmark's doc comment says exactly what is inside the timed window and
   what is in `setup`/`teardown`. Every other rule below governs how a number
   is interpreted; this one governs whether it measures what its name says.

   **How it is upheld.** Setup runs through the harness's own `setup =`
   parameter so it is structurally outside the timed window; containers are
   leaked rather than dropped, so `Drop` cannot land inside it. Neither is
   machine-checked — verify with `callgrind_annotate` per-function output, not
   by reading the source: a `free_subtree` or key-generation symbol inside an
   arm named `map_get` is unmissable there, and was missed four times in review
   when the same fact was only stated in prose.

   **Symmetric contamination is not harmless contamination.** Work charged to
   both arms equally still corrupts the comparison, by pulling every ratio
   toward 1.00 — which is why it survives review.

   The same discipline applies to **provenance**: a mislabelled commit misleads
   exactly as much as a mismeasured region. Figures withdrawn for either reason
   are registered in [`.github/superseded-figures.json`](../.github/superseded-figures.json),
   which `scripts/check_docs_hygiene.py` enforces against every tracked document
   so a withdrawn number cannot be republished.

0b. **Both arms must be the same shape.** A comparison is only valid between
   binaries built and reached the same way. An LTO'd rlib called directly
   against a PIC shared object reached through `dlopen` grants cross-object
   inlining and direct calls that stock structurally cannot have. Every
   vs-stock arm now has an `*_expanse_dl` twin that loads `libexpanse.so`
   exactly as stock is loaded; the PR comment reports the `.so` ratio as the
   headline and the rlib−`.so` difference as an explicit correction factor
   (measured at **1.06× median, range 0.95–1.08×** — stable across two code
   states, which is what a ratio between two builds of the same code should do).

0c. **The estimated-cycles column is a regression alarm, never an
   adjudicator across inlining changes.** Callgrind's model
   (`cycles = L1hits + 5·LLhits + 35·RAMhits`) charges every instruction
   fetch one cycle with zero overlap. It over-punishes outlining (fetch
   *volume* rises even when misses are flat) and cannot see latency wins
   at all (replacing a 12-instruction serially dependent SWAR chain with
   one 3-cycle `popcnt` barely moves it). PR #19 measured this concretely:
   +9% "cycles" on arms whose misses were flat, from outlining alone. Use
   est-cycles to compare same-shape code; the moment a change moves code
   across an inlining boundary, decide on instruction counts plus real
   hardware counters, not on this model.

1. **Interleaved A/B arms.** Any A-vs-B comparison (regression check, libjudy comparison, before/after a change) alternates arms per benchmark group over several rounds — never suite-A-then-suite-B. Runner/thermal drift then hits both arms and cancels in the paired ratio. (Learned the hard way in php-judy — back-to-back suites reported false regressions; see php-judy issue #87 and its `bench-compare` harness.)
2. **System-load hygiene.** Before the first run and between comparison runs, snapshot load (`ps -A -o %cpu,%mem,command | sort -rn | head`; load average vs core count). A non-target process above ~100% CPU, or a load-average shift > 2 between arms, contaminates the run: discard it, don't reinterpret it. Laptops running concurrent sessions are shared infrastructure. The snapshot is not advisory: it is recorded in the artifact and gated (`AGENTS.md` §8.17, `scripts/check_bench_provenance.py`), because a load average lags a newly started process by about thirty seconds and a green pre-check can sit in front of a contended run. A bare-metal suite that runs as one bench process takes its snapshots inside the process: its `.github/bench-suites.json` entry names a `windows` mode, and `scripts/bench_windowed.py` builds the target, runs the binary once, and records the host's busy CPU and the harness's own CPU around every timed case — from criterion's progress lines (`criterion`) or from the `BENCH_WINDOW` markers a custom-main harness prints (`markers`). The record is the `load-<suite>.json` artifact, folded into `baseline-<suite>.json` by the harvest; a case whose window could not attribute makes it inadmissible, and the job fails on that after the harvest, never before it. `bench_vs_libjudy`, an example rather than a bench target, runs through the same driver (`--example`) with one window per (distribution, population) cell, recorded in `load-vs_libjudy.json` for every suite that runs it. `scripts/bench_report.py` builds each sweep variant before its first cell and takes one window per harness process, recorded in `head-to-head-load.json`. The local runners that write committed artifacts take the same windows: `art_comparison` and `hashbrown_comparison` one per bench process (`bench_windowed.run_bench_window`), judged by `check_bench_provenance.findings_for` before the run reports success, and `set_algebra/run.sh` one per criterion case through the driver, carried per repetition by its harvest. The gate also governs `results/baseline_comparative.json`, the `compare` pair `results/baseline_compare.json` and `results/baseline_compare_run2.json`, and `results/baseline_vs_libjudy.json`, so a re-harvest of any of them carries the same record.

   **The reference host is a hybrid part, and the wall-clock arms pin to its
   performance cores.** It is a 12th Gen Intel Core i9-12900F. Its core
   topology is recorded here, not only its part number, so that a rotation
   onto a homogeneous machine is a visible change rather than a silent one
   ([#639](https://github.com/orieg/expanse/issues/639)):

   | Core class | Kernel PMU | Logical CPUs | Physical cores | SMT | Clock |
   |---|---|---:|---:|---|---|
   | Performance (P) | `cpu_core` | 0–15 | 8 | 2 siblings per core | 5.0–5.1 GHz |
   | Efficiency (E) | `cpu_atom` | 16–23 | 8 | none | 3.8 GHz |

   *(measured: reference host, `/sys/devices/cpu_core/cpus`,
   `/sys/devices/cpu_atom/cpus` and `cpufreq` at commit `c4b1817`; 24 logical
   CPUs total.)* `scripts/bench_pin.sh` reads the same two `sysfs` files at run
   time, so the pin and this table cannot drift apart, and neither can the pin
   and the one `scripts/perf_counters.py` has always applied.

   **What core placement costs, measured before anything was pinned.** One
   criterion arm — `raw_expanse_set_intersection/100000` from the `domain`
   harness — run under three conditions interleaved P/unpinned/E per round, 6
   rounds, host idle throughout (load average 0.00–1.21):

   | Condition | n | mean ns | CV | 95% bootstrap interval |
   |---|---:|---:|---:|---|
   | P-cores (`taskset -c 0-15`) | 6 | 16,575.3 | 0.27% | [16549.0, 16611.7] |
   | Unpinned (the behaviour this replaces) | 6 | 16,603.5 | 0.52% | [16547.2, 16670.5] |
   | E-cores (`taskset -c 16-23`) | 6 | 26,117.3 | 0.24% | [26072.3, 26164.0] |

   *(measured: reference host — Intel i9-12900F, 24 threads, 30 MiB L3, Linux
   6.8, `rustc 1.98.1`, commit `c4b1817`; `cargo bench -p expanse-trie --bench
   domain`, `--measurement-time 5 --warm-up-time 2`; n is round means, and the
   interval is a percentile bootstrap over those 6 means rather than a BCa
   interval over pooled per-iteration samples, because only the per-round
   summaries were retained — [`results/pin_exposure_639.json`](../results/pin_exposure_639.json).)*

   `scripts/pin_exposure.py` runs these same three conditions, interleaved
   within each round with a rotating order so none of them systematically goes
   first, and reports both ratios and both interval readings. It emits the
   pooled per-iteration form — BCa intervals over criterion samples — that this
   session did not retain, so the committed artifact above and the script's own
   `--json` output are deliberately two different schemas rather than one
   backfilled into the other. `--condition NAME=CPULIST` (repeatable) replaces
   the three fixed conditions with caller-chosen affinity masks, the first
   named being the reference — the form the SMT question below was measured
   with — and writes a third schema, `expanse.pin_exposure.conditions.v1`, so a
   masks comparison can never be read as a core-class one.

   Two readings, and they point in different directions
   (workload: `domain_interned_set`; both ratios are within that one arm).
   **E versus P is 1.576×, intervals separated** — that is the exposure
   ceiling at this invocation's 2-second warm-up, and it is larger than the
   5.1/3.8 GHz clock ratio of 1.34× alone predicts. The warm-up is load-bearing
   and the decomposition below is where that is established; at criterion's
   3-second default the same arm on the same host reads ~1.39×. Why the residual exists is **unmeasured**: no counter run
   separates frequency from per-cycle throughput on the E-cores, so the
   earlier reading of "roughly 74% of the P-core clock" understates the effect
   for a reason this measurement does not identify. **Unpinned versus P is
   1.0017×, intervals overlapping** — indistinguishable. On an idle host the
   scheduler kept the work on the P-cores, and in these 6 rounds the hazard
   did not fire. That is not a proof that it cannot: placement depends on what
   else the host is doing, and the pre-existing figures in this document were
   harvested under conditions no longer observable.

   **The ceiling is warm-up-dependent, and 1.576× is its value at a
   2-second warm-up.** The invocation above passes `--warm-up-time 2`, one
   second below criterion's default. Re-running the same arm under the same
   three conditions across a 2×2 of commit × warm-up shows that this setting,
   not the commit, is what sets the ceiling
   (workload: `domain_interned_set`; all four rows are that one arm):

   | Commit | Warm-up | P-cores ns | Unpinned ns | E-cores ns | E ÷ P | Unpinned ÷ P |
   |---|---|---:|---:|---:|---:|---:|
   | `c4b1817` | 3s (criterion default) | 14,051 [13801, 14314] | 14,223 [13973, 14495] | 19,517 [19173, 19898] | 1.389× | 1.012× |
   | `c4b1817` | 2s (the invocation above) | 14,049 [13796, 14313] | 14,133 [13881, 14397] | 22,948 [22551, 23334] | 1.633× | 1.006× |
   | `638f66e5` | 3s (criterion default) | 14,051 [13797, 14314] | 14,227 [13975, 14495] | 19,442 [19097, 19813] | 1.384× | 1.013× |
   | `638f66e5` | 2s | 14,052 [13798, 14313] | 14,098 [13846, 14356] | 22,959 [22574, 23350] | 1.634× | 1.003× |

   *(measured: reference host — Intel i9-12900F, 8 P-cores + 8 E-cores, 24
   logical CPUs, 30 MiB L3, Linux 6.8, `rustc 1.98.1`, commits `c4b1817` and
   `638f66e5`; `scripts/pin_exposure.py --bench domain -p expanse-trie
   --rounds 6`, 600 pooled criterion per-iteration samples per condition, BCa
   95% over 2000 resamples; host idle throughout —
   [`results/pin_exposure_639_c4b1817_warmup3.json`](../results/pin_exposure_639_c4b1817_warmup3.json),
   [`_c4b1817_warmup2`](../results/pin_exposure_639_c4b1817_warmup2.json),
   [`_638f66e5_warmup3`](../results/pin_exposure_639_638f66e5_warmup3.json),
   [`_638f66e5_warmup2`](../results/pin_exposure_639_638f66e5_warmup2.json).)*

   **Holding the commit and varying the warm-up moves the ceiling by +0.244
   and +0.250; holding the warm-up and varying the commit moves it by −0.005
   and +0.000.** The commit interval spans a ~508-line rewrite of
   `crates/expanse/src/algebra.rs`, the module this arm exercises, and it is a
   null here. **The whole effect sits on the E-cores**: the P-core arm reads
   14,049–14,052 ns across all four runs, a 0.03% spread, while the E-core arm
   is 17.8% slower at the 2s warm-up than at the 3s one. **It is not the
   clock** ([#679](https://github.com/orieg/expanse/issues/679)).
   `scripts/warmup_ramp.py` runs the arm under `perf stat -I 100` on the
   pinned class's own PMU, reading `cycles`, `instructions` and `ref-cycles`
   per 100 ms, and samples cpufreq's `scaling_cur_freq` alongside: on both
   classes and at both warm-ups the effective clock is at its steady value in
   the **first** busy interval — E-cores 1.565× the TSC-nominal rate
   (cpufreq: 3.73–3.74 GHz), P-cores 2.09× (5.00–5.03 GHz) — and stays flat
   through warm-up and measurement, with criterion choosing the identical
   plan (141 k iterations) at both settings *(measured: reference host,
   commit `c4b1817`, 3 interleaved reps per cell —
   [`results/warmup_ramp_679_c4b1817.json`](../results/warmup_ramp_679_c4b1817.json))*.
   What moves is **where the run crosses the allocator regime switch**
   described under #678 above. Every filtered run of this arm has the same
   two regimes — on the E-cores ~16.2 µs and ~26.9 µs per iteration, on the
   P-cores ~10.7 and ~17.4 — and the warm-up only sets the sample at which
   the switch occurs: on the E-cores sample 37 (batch of 1,064 iterations) at
   2 s and sample 73 (2,072) at 3 s, on the P-cores sample 47 (2,016) at
   either setting. A 2 s warm-up on the E-cores therefore leaves most of the
   measurement in the slow regime, a 3 s one leaves most of it in the fast
   one, and the P-cores sit at the same switch point regardless. **With the
   allocator policy pinned (#701) the warm-up dependence is gone**: the same
   probe on the fixed harness reads 16,918 ns at 2 s and 16,969 ns at 3 s on
   the E-cores, 10,956 and 10,924 ns on the P-cores, at the same flat clocks
   *(measured: reference host, commit `fcca1c0d`, 3 interleaved reps per
   cell —
   [`results/warmup_ramp_701_fcca1c0d.json`](../results/warmup_ramp_701_fcca1c0d.json))*.
   The effect was the harness's allocator regime, selected by how far the
   warm-up carried the process into it, not a property of the E-cores; why
   the warm-up length set that point is left as it was — a hypothesis about
   glibc's adaptive thresholds — because the defect is removed rather than
   explained further. With it removed, E ÷ P on this arm is **1.54–1.55×**
   (16,918 / 10,956 and 16,969 / 10,924), against the 1.576×, 1.633× and
   1.673× readings taken over mixtures of the two regimes.

   Two consequences. The 1.576× above is **not withdrawn**: at its own
   settings the ceiling reproduces at 1.633×/1.634×. But it is a property of
   this hardware **and** of the warm-up it was taken at, so quoting it without
   the setting overstates the ceiling by roughly a sixth against a
   default-configured run. The decision it supports is unchanged either way:
   E and P separate at both warm-up settings, so the pin is warranted at
   either.

   **The original session's absolutes are reproduced, and both offsets that
   hid them are measured** ([#678](https://github.com/orieg/expanse/issues/678)).
   At the same commit and criterion arguments the decomposition's P-core
   figure sat 15% below the original's (14,049 against 16,575 ns) while the
   ratio agreed. Two independent effects stack to produce that, and the
   original artifact's recorded invocation is inconsistent with its own values
   (workload: `domain_interned_set`; every figure in this block is the
   `raw_expanse_set_intersection/100000` arm at commit `c4b1817`,
   `--measurement-time 5 --warm-up-time 2`, host idle, lock held).

   *Estimator.* Criterion's `time:` line is its **slope** estimate — a
   regression of sample time on iteration count, weighted toward the largest
   batches — not the mean. Read from one and the same filtered run, criterion's
   own `estimates.json` gives `mean` = 14,242.6 ns, equal to the pooled
   per-iteration mean `scripts/pin_exposure.py` and `scripts/bench_baseline.py`
   report, and `slope` = 16,710.7 ns, which is what the `time:` line prints. The
   two differ because per-iteration cost drifts with batch size inside that
   run: the smallest quarter of the samples averages 10,647 ns and the largest
   quarter 17,449 ns. Across five filtered runs today the slope reads
   16,711–16,821 ns (P) and 25,796–26,415 ns (E); the original session's
   16,575 / 26,117 are those slopes. The #672 figures are the means. On an arm
   whose per-iteration cost drifts, a figure has to say which of the two it is
   *(measured: reference host, commit `c4b1817`, same-run
   `sample.json` / `estimates.json` under
   [`results/pin_exposure_678_c4b1817_samples/`](../results/pin_exposure_678_c4b1817_samples/),
   summarised in [`results/pin_exposure_678_c4b1817_estimators.txt`](../results/pin_exposure_678_c4b1817_estimators.txt))*.

   *Filter.* The drift itself is an artefact of running the arm alone in its
   process. Filtered to the single arm, the pooled mean reads 14,148.6 ns
   [13,893.6, 14,415.5] and, an hour later, 14,101.3 ns; with the whole
   `domain` harness in the same invocation the identical arm reads
   **10,836.7 ns [10,827.0, 10,849.5]**, an interval eighteen times narrower
   *(measured: reference host, commit `c4b1817`, `scripts/pin_exposure.py`, 6
   interleaved rounds, 600 pooled samples per condition, BCa 95% —
   [`results/pin_exposure_678_c4b1817_filtered_a.json`](../results/pin_exposure_678_c4b1817_filtered_a.json),
   [`_filtered_c`](../results/pin_exposure_678_c4b1817_filtered_c.json),
   [`_unfiltered`](../results/pin_exposure_678_c4b1817_unfiltered.json))*.
   The mechanism is page faults inside the measured region, and it is
   counted, not inferred: the filtered process takes 3.20 M page faults and
   33 M dTLB store misses over the run and its `time:` reads 16.8 µs; the same
   invocation with glibc's heap trimming disabled
   (`MALLOC_TRIM_THRESHOLD_=4294967295 MALLOC_TOP_PAD_=268435456`) takes
   105 k page faults and 3.3 M dTLB store misses and reads 10.86 µs; running
   the arm's 10k twin first in the same process reads 10.93–11.01 µs with no
   environment change; and a syscall census of a filtered run with one second each of
   warm-up and measurement shows ~21.7 k `brk` calls — the heap top being
   trimmed and regrown between samples. In the group context there is no drift at all
   (10,878 → 10,982 ns across the quartiles; `mean` and `slope` agree within
   0.3%) *(measured: reference host, commit `c4b1817`, `perf stat -e
   page-faults,cpu_core/dTLB-store-misses/…`, `strace -c` —
   [`results/pin_exposure_678_c4b1817_filter_diagnostic.txt`](../results/pin_exposure_678_c4b1817_filter_diagnostic.txt))*.
   The arm's `iter_batched` keeps every result set of a batch alive until the
   batch is timed, so the live heap of a sample grows with its iteration count
   and, past a size the allocator then trims back to the OS, every later
   batch first-touches its pages inside the window. That is a §8.6
   measured-region defect of the `domain` intersection arms when they are run
   in isolation, and it is why the original session — whose `invocation`
   field records no filter — cannot have come from an unfiltered run: an
   unfiltered run read through the slope gives 10.9–11.1 µs, not 16.6.
   **Fixed under [#701](https://github.com/orieg/expanse/issues/701)**:
   `benches/domain.rs` pins the process's allocator policy at start (glibc
   heap trimming off, a 256 MiB top pad), symmetric across every arm and
   with no workload change. The isolated arm then reads 10.93 µs with 105 k
   page faults, criterion's slope and mean agree within 0.8%, and the
   smallest and largest quartiles of samples sit at 10.7 and 11.0 µs
   *(measured: reference host, commit `fcca1c0d` —
   [`results/pin_exposure_701_fcca1c0d_verification.txt`](../results/pin_exposure_701_fcca1c0d_verification.txt))*.
   The set-algebra suite's cells were re-measured on the fixed harness in the
   same change ([`docs/benchmarks/set_algebra/README.md`](benchmarks/set_algebra/README.md) §3).

   What the ceiling is once neither effect is in the way: within the same
   runs, the E-core and P-core samples in the fast regime sit at 16,206 and
   10,647 ns and in the slow regime at 26,917 and 17,449 ns, so **E ÷ P is
   1.52–1.54× in either regime** — the 1.576×, 1.633× and 1.673× readings are that
   ratio taken over different mixtures of the two regimes. None of this
   reopens the pin: the classes separate in every configuration measured.

   **The wall-clock arms are pinned anyway, and #639 closes as a change rather
   than a note.** The overlap says the defect was not firing, not that the
   instrument would catch it if it did — a BCa interval is blind to this
   failure exactly where it matters, staying narrow and clean when no
   migration happens and narrow and wrong when one does, because a migrated
   round is not noise around the truth but a different machine. Pinning
   converts a load-dependent tail risk into a guarantee, and it costs nothing
   measurable: P-only is what the idle host already does, and the P-versus-
   unpinned intervals overlap. `scripts/bench_pin.sh` is sourced by every
   wall-clock `docs/benchmarks/*/run.sh` and by the bare-metal and AVX-512
   workflow bench steps, so it confines the *runner's* shell and every
   benchmark process spawned under it. Two suites are exempt, each carrying its
   reason in `EXEMPT_SUITES`: `stm32h747` times its region on the MCU rather
   than on a host core, and `wasm` publishes exact wasmtime fuel integers,
   which do not vary with the core that executes them. An exemption is for a
   suite the pin cannot help, never for a host-side wall-clock arm. Nothing is added to a harness, and a benchmark landing
   later inherits the pin without knowing about it;
   `scripts/check_bench_pin.py` fails the `lint` job for a runner that drops
   it. On a host with one core class it applies nothing and says so. Its
   refusals are loud (AGENTS.md §8.1): a hybrid host with no `taskset`, an
   affinity call that does not take, or a requested CPU list that includes an
   efficiency core all stop the run rather than produce numbers whose core
   class is unknown. `EXPANSE_BENCH_PIN=off` opts out deliberately and prints
   that it did — `scripts/pin_exposure.py`, which must measure unpinned, is
   the caller that needs it.

   **SMT is left as it is, and that is a decision, not an omission.** The mask
   is `0-15`: 8 physical P-cores with both hyperthread siblings, matching
   `perf_counters.py` exactly so the wall-clock and counter lanes stay
   comparable. One sibling per core (`0,2,4,6,8,10,12,14`) would remove a
   second variance source — a single-threaded arm sharing a physical core with
   another runnable thread — but it would also halve the machine every
   published figure was measured on, and the multi-threaded `concurrency`
   suite sweeps to 16 reader threads and would no longer have 16 logical CPUs
   to sweep onto. The host-wide lock (rule 8) already guarantees no second
   suite is running, which is the co-tenant that would matter most. Whether
   sibling contention moves any arm on this host was then measured
   ([#680](https://github.com/orieg/expanse/issues/680)):
   `scripts/pin_exposure.py --condition p_smt=0-15 --condition
   p_one_sibling=0,2,4,6,8,10,12,14`, both masks interleaved over 6 rounds
   with a rotating lead, on the arm built to exceed the LLC — random point
   lookup over 4 M keys (workload: `core_compare`) — and on the algebra arm
   above (workload: `domain_interned_set`). One sibling per core against both
   siblings: cold-DRAM hit 50.85 against 50.94 ns (0.998×, BCa 95% intervals
   overlap), cold-DRAM miss 23.66 against 23.53 ns (1.005×, intervals
   separated by 0.03 ns with widths of 0.2–0.5%), set intersection 14,076
   against 14,154 ns (0.994×, overlap). The effect of sibling contention on a
   single-threaded arm on the idle, locked host is therefore bounded at about
   0.5% and is in neither direction consistently, and the mask stays `0-15`
   *(measured: reference host, commit `c4b1817`, 60 pooled samples per
   condition on the cold-DRAM arms and 600 on the algebra arm —
   [`results/pin_exposure_680_c4b1817_cold_dram.json`](../results/pin_exposure_680_c4b1817_cold_dram.json),
   [`results/pin_exposure_680_c4b1817_domain.json`](../results/pin_exposure_680_c4b1817_domain.json))*.

   **One consequence to disclose.** `available_parallelism()` honours the
   affinity mask, so under the pin the `concurrency` suite sees 16 logical
   CPUs where it previously saw 24, and its reader threads no longer land on
   efficiency cores. Its published figures are **not withdrawn** — nothing
   shows they are wrong — but they were harvested on a 24-CPU machine and a
   post-pin harvest is not a like-for-like comparator for them (§8.3). Compare
   post-pin against post-pin. Every single-threaded wall-clock suite is
   unaffected in shape: it used one core before and uses one core now.
3. **CI benches detect changes, not truths.** CI runners produce paired ratios good for regression alarms. Publishable absolute numbers (README/claims) come from a dedicated quiet host with the hardware named.
4. **Tag every number.** Performance figures in docs are tagged `(measured: <machine, commit>)` or `(target)`. Untagged numbers are lint errors in review. The two architecture KPIs (<15 ns random point lookup; <9.5 B/key dense) are `(target)` until measured.
5. **Report distributions, not just means.** Criterion medians + CIs; a claim that A beats B requires the CI bounds to separate, not the point estimates.
6. **Fixed seeds, recorded populations.** Every bench names its RNG seed and population sizes so runs are reproducible bit-for-bit.
7. **No time estimates, no projections-as-results** — per repo-wide discipline (CLAUDE.md).

8. **One suite per machine at a time on a quiet host — enforced, not
   coordinated.** Three mechanisms, all in `scripts/`:
   - **The lock.** Every `docs/benchmarks/**` runner and both bare-metal
     workflows re-run themselves under
     [`scripts/bench_lock.py`](../scripts/bench_lock.py), which holds
     `flock(2)` on `$EXPANSE_BENCH_FLOCK` (unset: the host's shared
     `/run/expanse-bench/expanse-bench.flock` when it exists, else
     `/tmp/expanse-bench.flock`) for the
     whole run and refuses with exit 75 after `EXPANSE_BENCH_LOCK_WAIT`
     seconds (0 by default; the workflow waits 600), naming the holder. The
     kernel releases the lock when its holder dies. The `mkdir` lock it
     replaced was removed by a shell trap, which a cancelled run's SIGKILL
     skips, and one leaked lock refused every later run (#1210). The lock
     runs its command with no inherited descriptor, so no daemon or detached
     grandchild can keep the host locked. The lock file must be a regular
     file owned by the caller, or the shared lock root provisions for the
     runner's service account and the humans who benchmark
     ([`docs/CI.md`](CI.md), "The benchmark lock"); a symlink or another
     non-root user's file is refused (exit 78). An ad-hoc `cargo bench` on the
     host takes the same lock:
     `python3 scripts/bench_lock.py --suite <what> -- <command>`, or
     `flock "${EXPANSE_BENCH_FLOCK:-/tmp/expanse-bench.flock}" <command>`.
   - **The legacy mirror.** While the lock is held, the old
     `${EXPANSE_BENCH_LOCK:-${TMPDIR:-/tmp}/expanse-bench.lock}` directory is
     kept too, so a checkout that predates the wrapper still sees the host as
     busy. A leftover directory whose owner is not running is reclaimed.
     *Remove the mirror when no checkout on a benchmark host predates
     `scripts/bench_lock.py`.*
   - **The host guard.** A lock excludes only the runs that take it; the v0.9
     campaign's contaminants — a kvbench container, `cc1plus`, `rustc` — took
     none. [`scripts/bench_host_guard.py`](../scripts/bench_host_guard.py)
     reads `/proc` live (never `ps`, whose %CPU is a lifetime average) and
     splits foreign load — the CPU of every task outside the run's own
     process tree, plus interrupt, softirq and steal time — into the part on
     the pinned CPUs and the rest. It is a sum of what ran, not the CPU
     counters less the run's own time: that difference read between -0.20 and
     +0.44 core-equivalents with no foreign task recorded (cause not
     established), so it is recorded and not judged. A task's own CPU counts
     on the pinned CPUs when any of its threads last ran there at a sample;
     the CPU of processes that exited inside a window counts there always,
     since nothing records where they ran. A scan that cannot see every
     process, or a record with a gap of more than three sampling intervals,
     is refused. The guard measures CPU use only: it does not read run-queue
     delay or pressure totals, and interrupt time charged to the interrupted
     task is invisible to it. Before anything is built,
     `check` requires `START_QUIET_WINDOWS` = 3 consecutive 1 s windows with
     foreign load ≤ `START_FOREIGN_MAX` = 0.5 and on-pin foreign load ≤
     `START_ON_PIN_MAX` = 0.1 core-equivalents, and no foreign process at or
     above `START_PROCESS_MAX_PCT` = 50 % of a CPU. Otherwise it refuses and
     names each offender by command, PID, elapsed time and container id.
     During the run, `watch` samples every `WATCH_INTERVAL_S` = 2 s from CPUs
     outside the pin set, and `summarize` discards the run (section 8.17)
     when any sample shows foreign load above `RUN_FOREIGN_VOID` = 1.0,
     on-pin foreign load above `RUN_ON_PIN_VOID` = 0.25, a foreign process at
     or above `RUN_PROCESS_VOID_PCT` = 100 %, or a governor change on the
     pinned CPUs. For the `patricia_d2_paging` suite, `attach` then writes
     the start gate's verdict and `summarize`'s judgement into each
     artifact's `provenance.host_guard`, which is what that suite's evaluator
     admits a dispatch on (`docs/benchmarks/patricia_comparison/METHODOLOGY.md`,
     errata A5). The values live in `scripts/bench_provenance.py` and are
     fixed before any run they judge (AGENTS.md section 8.19). The workflow
     runs all three; `bench_baremetal.yml` publishes the guard's sample and
     the run's host-activity record with the report, and uploads both as
     `host-guard.json` and `host-activity.jsonl`. A runner outside the
     workflow records its load per cell through `bench_provenance` (rule 2).
     - *The on-pin boundary is not yet set from measurement.* A controlled
       experiment injected 0.10, 0.25 and 0.50 CPU on the pinned CPUs and
       read the `concurrency` suite's cells
       ([`concurrency/METHODOLOGY.md`](benchmarks/concurrency/METHODOLOGY.md)
       §25). It was `INCONCLUSIVE`: the uninjected control drifted between
       blocks by as much as the injected levels moved the cells, so under its
       pre-registered rule `RUN_ON_PIN_VOID` stays 0.25 and
       `START_ON_PIN_MAX` stays 0.1
       ([`concurrency/README.md`](benchmarks/concurrency/README.md) §25,
       `results/gate_host_guard_sensitivity.json`). The same run's negative
       control, 1.00 CPU injected, was voided on every sample.
     - *The two operands are read together.* On-pin foreign load is the
       pinned CPUs' busy time less the run's own tree's CPU, so the guard
       reads the own tree immediately after `/proc/stat`. It first read it
       during a whole-process scan after `/proc/stat`, and when that scan ran
       late at one sample the own tree's CPU fell into the neighbouring
       window. In the seven `concurrency` runs it voided on 2026-09-28, 50 %
       to 53 % of each run's samples read *negative* on-pin foreign load (as
       low as −0.40), which no foreign process can produce. Eleven of the
       twelve samples over the boundary came right after one reading −0.20 to
       −0.40; in ten of those eleven no foreign process reached 1 % of a CPU,
       and in the eleventh `sshd` and `rsync` together used 0.10 of one. The
       twelfth was real load: a `cron`-started `hdparm` at 63 % of a CPU. The
       three runs it admitted at the same refs read as low as −0.34 as well
       *(measured: `host-activity.jsonl` of voided runs
       [36401373828](https://github.com/orieg/expanse/actions/runs/36401373828),
       [36419777123](https://github.com/orieg/expanse/actions/runs/36419777123),
       [36452009138](https://github.com/orieg/expanse/actions/runs/36452009138),
       [36456913612](https://github.com/orieg/expanse/actions/runs/36456913612),
       [36459335554](https://github.com/orieg/expanse/actions/runs/36459335554),
       [36464205972](https://github.com/orieg/expanse/actions/runs/36464205972),
       [36466620921](https://github.com/orieg/expanse/actions/runs/36466620921)
       and admitted runs
       [36454440196](https://github.com/orieg/expanse/actions/runs/36454440196),
       [36461783455](https://github.com/orieg/expanse/actions/runs/36461783455),
       [36469013416](https://github.com/orieg/expanse/actions/runs/36469013416),
       i9-12900F reference host)*. Each sample now records how long after
       the CPU counters the own tree was read (`own_read_lag_s`), and a void
       prints the reading at the three decimals it was compared at (run
       36466620921 printed `0.25 > 0.25` for 0.252).
     - *Attribution.* Every sample splits its foreign load by task class —
       kernel threads (kworker, ksoftirqd, rcu, migration, other), the
       runner's own processes (the run's cgroup, outside its tree), the guard
       itself, user processes — each with its sum, host-wide and on the
       pinned CPUs (placed by the CPU a task last ran on), plus interrupt,
       softirq and steal time from the per-CPU counters and the remainder
       none of those explains. `summarize` prints that breakdown under every
       sample it voids a run for, so a void names what it saw even when no
       single process reached 1 % of a CPU.
     - *What counts as foreign: everything outside the run's own process
       tree, with no class exempted.* Kernel threads, interrupt time on the
       pinned CPUs and the runner's own processes all count. The guard cannot
       tell a softirq or kworker that serviced the benchmark from one that
       serviced another process's transfer, and the runner's processes are
       not pinned: when they run on a pinned CPU they take its time like any
       other process. Exempting a class would loosen the gate by that class
       without a measurement showing it cannot move a result, and the voids
       that prompted the question came from the guard's reading order, which
       no exemption would have fixed (#1270). The attribution is a report; the
       void rule does not read it.
   - **The frequency policy.** The workflow holds the pinned CPUs at the
     `performance` governor for the run (`scripts/bench_governor.py`, #1213):
     before any build it records each CPU's governor and energy/performance
     preference, sets `performance` through the host's root-owned helper
     ([`docs/CI.md`](CI.md#frequency-policy-helper-required-on-the-reference-host)),
     reads every CPU back, and refuses (`governor_unavailable`) when that
     fails, when turbo is off, or when the performance range is capped. After
     the run it restores each CPU's own recorded policy, inside the lock, and
     reports any thermal-throttle events during the run. `host-governor.json`
     carries the before/during/after record. **Artifacts measured before
     this change ran under `powersave` (`balance_performance`), and a pair
     across the change is not like-for-like (AGENTS.md section 8.3):**
     compare post-change with post-change. Frequency droop under load is
     still measured, never assumed away (`cycles / ref-cycles`, section
     8.20.2), since `performance` fixes the request, not the delivered clock.

9. **Fail-loud harness execution (zero silent fallbacks).** If a benchmark
   dependency, runtime, or native extension (`libexpanse.so`, Node addon, Python
   wheel) is missing or fails to build, the benchmark harness MUST exit non-zero
   immediately (`panic!`, `sys.exit(1)`, `b.Fatalf`). Never catch a compilation
   or runtime failure to substitute placeholder numbers or fake loops. In CI
   workflows where a failure is intentionally non-fatal (e.g. historical
   unbuildable base commit), the degradation must surface prominently (`⚠️ NO
   BASELINE — regression gate did not run`, matching `perf_report.py`) and
   must never render as success.
10. **Dynamic report derivation (zero hardcoded findings).** Reporting scripts
    (`bench_report.py`, `perf_report.py`, `generate_charts.py`) must never
    stamp hardcoded summary constants (e.g. `"4× to 10× faster"`). All published
    tables, speedup ratios, badges, and findings statements must be computed
    dynamically from the parsed results of that specific run.
11. **Symmetric substitution-twin discipline.** Baselines must represent
    production-grade configurations (e.g. InlineSkipList-equivalent
    variable-height node allocation — not a strawman embedding all 16 tower
    pointers statically at 146.7 B/entry, the audited anti-example; the fair
    baseline's actual footprint is established by measurement, #372). Workload predicates
    must be identical across arms (e.g. matching 50% filter selectivity in YCSB
    Workload E), PRNG algorithms and seeds must match across all languages (e.g.
    XorShift64), and memory accounting must measure live heap via allocator
    hooks (`TrackingAlloc`/`GlobalAlloc`) symmetrically across arms.
12. **Metric-scoped statistical gating (CI lower bound $\ge$ floor).** Sharpens
    rule 5: Continuous
    and wall-clock sampling distributions pass iff the **BCa 95% bootstrap CI
    lower bound $\ge$ floor** (≥1,000 resamples), NOT iff point estimate $\ge$
    floor. Point estimates and CIs must use identical definitions (macro-mean
    with macro-CI). Overlapping intervals must be labeled `BOUNDARY_RESULT` or
    `INTERMEDIATE_floor_within_ci`. Exact Callgrind instruction counts (zero
    sampling variance) are evaluated against the deterministic threshold
    contract.
13. **In-repo scratch path isolation.** Quick or developmental sweeps
    (`--quick`) must write strictly to gitignored scratch paths (e.g.
    `results/quick/` or `scratch/`) and must never overwrite canonical committed
    `results/baseline_*.json` or committed SVGs.
14. **Workload realism & DCE prevention.** Inner loops must consume every
    returned value via `std::hint::black_box`, `b.Fatalf`, or an accumulator
    sink to prevent Dead-Code Elimination. Read workloads must test realistic
    hit rates (e.g. 50% hit / 50% miss), never probing unbounded 64-bit random
    keys against sparse structures (~0% hit rate) unless explicitly evaluating
    the miss path.
15. **Provenance and pre-registration integrity.** Extends rule 4: every
    published number must carry a provenance tag `(measured: host, commit)`
    that additionally resolves to a committed JSON artifact or cited CI run. Pre-registration sections, hypotheses,
    claims ceilings, and expected loss matrices must never be backfilled or
    reconciled in place with observed results; unexpected outcomes must be
    published honestly under their strict pre-registered verdict label.
16. **Random point-lookup work is exempt from the `Ir` gate.** The instruction
    count stays the gate everywhere else — insert, churn, `strmap`, `bytesmap`,
    the search and sorted-set kernels — and stays reported on the lookup arms.
    It does not decide them. The two mechanisms
    [#455](https://github.com/orieg/expanse/issues/455) documents on that path
    change cache line fills and intra-lookup address dependencies: removing a
    serialised address dependency adds no instructions and removes none, and
    one of the proposed fixes retires roughly twice the instructions by design.
    `Ir` cannot see the benefit and can only see the cost, so gating on it
    rejects the class of change the workload needs. A random point-lookup claim
    is decided by hardware counters and wall clock, both with intervals; the
    `Ir` number is published beside it as cost, not as verdict. Scope is exactly
    the random arms of `map_get`, `set_contains` and their C-ABI twins — an
    instruction regression anywhere else is a regression.
17. **Per-key memory figures state their expanse occupancy.** For any workload
    whose occupancy per 2-byte-prefix expanse is not fixed by construction —
    `random` in the committed census, any full-width uniform draw — a
    `bytes/key` figure carries its λ = N / 2^(w−48) beside N, and two figures
    are compared only at the same λ. Keyspace width and population are one
    knob ([`ARCHITECTURE.md` §3.5](ARCHITECTURE.md#35-per-key-memory-is-a-sawtooth-in-expanse-occupancy-and-leaf_cap-sets-the-tooth)):
    halving the keyspace is doubling N, and the curve is a sawtooth whose
    tooth sits at λ ≈ `LEAF_CAP`, so without λ a reader cannot tell a design
    change from a move along the curve. The `memory-budget` ceiling is
    calibrated at λ = 15.26 and is population-specific for the same reason;
    changing its N means re-deriving the ceiling, not raising it. Suites
    comparing memory against a competitor publish a curve across λ, not a
    cell ([`hot_comparison`](benchmarks/hot_comparison/README.md) is the
    reference shape). The tooth repeats one byte level down at
    λ ≈ 256 × `LEAF_CAP`, so a λ in the thousands is not "past the curve";
    and a figure read from the *C-allocator* instrument (bytes held while the
    structure is live) also states its **insertion order**: the engine's
    `mem_used()` is order-independent, allocator-held bytes are not — 12.62
    versus 8.14 B/key for the same 1M @64 `ExpanseSet` inserted in generator
    order versus sorted order (workload: `hot_instrument_bridge`;
    [`METHODOLOGY.md` §9.10](benchmarks/hot_comparison/METHODOLOGY.md)).

18. **A published cell is replicated before its level is quoted.** Within-run
    BCa intervals do not bound between-run spread. They are not wrong — they
    describe round-to-round variation inside one run, which is genuinely tiny —
    they simply measure something narrower than the question "would another run
    of this code agree?". Both comparative FFI suites have now measured the gap,
    in their concurrent arms and again in their single-threaded ones, so it is
    not a property of concurrency. The `masstree_comparison` concurrent arm was
    run twice and two C2 reader cells moved past their own intervals — string
    W = 1 R = 8 from 0.114 [0.095, 0.129] to 0.228 [0.212, 0.241], integer
    W = 4 R = 8 from 0.697 [0.683, 0.710] to 0.472 [0.455, 0.494] *(measured:
    reference host, `82966aae` and `2ce92b7f`)*. The `hot_comparison`
    HOT-ROWEX arm was then run twice for the same reason and four of its ten
    C2 reader cells, and five of its ten C1 writer cells, did the same
    *(measured: reference host, `5232af74` and `134a0471`,
    [`hot_comparison/METHODOLOGY.md` §12](benchmarks/hot_comparison/METHODOLOGY.md))*.
    In both arms **every direction and every verdict held**; it is the level
    that does not replicate.

    **A before/after claim on a concurrent cell therefore takes the two-commit
    form.** The FFI concurrent runners accept a base build of the same harness
    (`run_all.py --ab-base-bin <binary> --ab-base-commit <sha>`) and alternate
    the base and head processes round by round inside every cell (the harness's
    `--rounds 1 --round-offset K`, so the arm order stays the interleaving the
    single-build cell uses), reducing each build's rounds separately into
    `results/baseline_concurrent_ab*.json`. Two such runs make the pair; the
    base half must reproduce the committed pair's union before the head half
    means anything (`docs/benchmarks/concurrency/METHODOLOGY.md` §8.4). A head
    run interleaved against nothing — or against a base run taken on another
    day — is measuring the host.

    **Single-threaded latency cells do it too, at a measured background rate.**
    Two full sweeps of `masstree_comparison` at the *same commit* separate on
    **13 of 72** cells, median absolute delta 3.7%; two sweeps of
    `hot_comparison` separate on **24 of 144** *(measured: reference host,
    `ae0c610d` twice)*. `scan` cells dominate both counts because their
    intervals are the tightest in the suite — tightness is what makes a cell
    prone to this, not immunity from it.

    One of those cells shows why the interval cannot be the guard on its own:
    `lookup_miss · map · random · 10⁶` read 142.02 ns/op with its fifteen
    rounds spanning 141.2–142.8 — cv under 0.5% — while the committed artifact,
    a second sweep and a 60-round standalone reproduction all agree at
    120–122. A tight interval around a wrong number is the failure this rule
    exists to catch, and the §8.17 load snapshot for that phase read 1.01
    busy core-equivalents and saw nothing. Why is a **separate, unmeasured
    question** ([#783](https://github.com/orieg/expanse/issues/783)).

    **The inference this forbids** is the tempting one: comparing a new
    artifact against the committed one and reading non-overlapping intervals
    as evidence that a change moved the cell. At a background separation rate
    near a sixth of cells, that test reports movement that is not there. It was
    used exactly that way while re-measuring #760 and had to be retracted.

    So, binding on any arm publishing concurrent throughput:
    - **Two runs**, on the reference host, under the standing conditions
      (host lock, P-core pin, load snapshot before each).
    - **The claim ceiling is the union of the two intervals**, never one
      run's.
    - **A cell whose two runs do not overlap is reported as direction-only** —
      "readers collapse under one writer" is admissible, "readers fall to
      0.136× under one writer" is not; quote a range and name both commits.
    - Both runs' artifacts are committed, side by side, and the README carries
      a between-run spread paragraph naming the cells that moved.
    - Whether the spread is the host or the engine is a **separate, unmeasured
      question**; attributing it needs counters
      ([#568](https://github.com/orieg/expanse/issues/568),
      [#737](https://github.com/orieg/expanse/issues/737)), not a third run.

    And binding on any **cross-run** comparison of latency cells, concurrent or
    not — a re-measurement against a committed artifact, or a suite re-run after
    a harness change:
    - **Interval separation between two runs is not evidence of a change.**
      Confirm with a second run and claim only cells both runs moved, in the
      same direction; a cell one run moved is reported as unconfirmed or not at
      all. This is what #760's re-measurement ended up publishing.
    - Where only one run exists, the honest statement is that the cells were
      re-measured, not that particular cells moved.

19. **Insertion order is a workload dimension, declared and — where it
    matters — measured in both.** The shared generators of
    `crates/expanse-hot-bench` sort the population after drawing it
    (`workload.rs` by value, `strings.rs` byte-lexicographically), and both
    comparative FFI suites build in that order. Ascending insertion is a
    B+-tree's best case: the key appends to the rightmost leaf and a split
    leaves a maximal key alone in the new one. It is not a neutral default,
    and the numbers say so. The Masstree sensitivity set measured leaf fill
    100% sorted against 70.7% shuffled, 22.76 against 33.10 B/key structural,
    and the `random` integer insert ratio 0.755 [0.749, 0.761] sorted against
    1.877 [1.856, 1.907] shuffled — a loss and a win on one cell *(measured:
    reference host, `docs/benchmarks/masstree_comparison/results/baseline_sensitivity.json`
    at harness commit `82966aae`; workloads differ: `masstree_memory` vs
    `masstree_latency` — the fill and byte figures are the memory census, the
    ratios the latency pillar)*. Lookup ratios move too (3.186 sorted, 3.546
    shuffled on the same cell, workload `masstree_latency`). That pre-registration had been informed
    by a shuffled Step 0 build and was evaluated on sorted cells; one of its
    ten unpredicted losses traces to the mismatch and the mechanism is
    plausible for two more
    ([`masstree_comparison/METHODOLOGY.md`](benchmarks/masstree_comparison/METHODOLOGY.md)
    §10.2). So, binding:
    - **Every harness declares `insertion_order`** in its workload shape
      table, opening with one of `both`, `sorted`, `shuffled`, `generator` or
      `n/a`. `scripts/check_bench_shapes.py` rejects anything else, and its
      globs reach `crates/expanse-hot-bench/src/bin/` — where the competitor
      arms live — as well as the benches and examples.
    - **A competitor whose cost or footprint is order-sensitive is measured in
      both orders**: the generator's sorted order and a Fisher–Yates
      permutation from the suite PRNG. Every result row records which. This is
      a review judgement, not something the linter decides; a B+-tree, a
      skip list and any structure with a rightmost-append path are the obvious
      cases, and "we did not check" is not a reason to declare `sorted`.
    - **The pre-registration states which order each prediction is evaluated
      on**, and a prediction formed on one order is not evaluated on the other.
    - **`mem_used` is the order-invariant instrument of the pair.** A digital
      trie's node census is fixed by the key set, so it must be identical in
      both orders; the allocator census is not, and moved 16.67 → 23.62 B/key
      on the same population. The invariant is pinned as an exact equality in
      [`crates/expanse/tests/test_mem_used_order_invariant.rs`](../crates/expanse/tests/test_mem_used_order_invariant.rs),
      not left to prose.
    - **Only `expanse-hot-bench` sorts.** `art_common`, `search_common` and the
      criterion harnesses insert in generator draw order, and `zset_common`
      shuffles deliberately so neither engine sees a favourable monotonic
      build. The declarations say so per harness; do not generalise one
      suite's regime to another.
20. **A lookup change is judged by cycles in the layout that ships.** Applies to
    a change to lookup code whose pre-registration is committed after this rule;
    a frozen one keeps its own gate. Instruction counts have failed as the
    verdict here in both directions: in
    [`judyl_get_x86_host_result.json`](../results/judyl_get_x86_host_result.json)
    all 15 cells retire fewer instructions, five take fewer cycles in every
    pair and four take more, up to 24% (workload: `capi_bench_vs_libjudy`).
    1. The CI gate is unchanged. On an arm the change does not target, a rise
       above +0.1% is explained in the PR. A rise confined to the benchmark's
       own loop, with every engine function's disassembly unchanged, is
       disclosed and does not fail the change.
    2. Before any code, the pre-registration names the target cells, the
       mechanism and its hardware counter, and the arms that may rise, by at
       most two instructions per primitive call each. AArch64 and wasm arms
       are held to +0.1%. The approved rises on one arm, summed over the changes
       merged under this rule, stay within +1% of that arm's count when the
       first of them was measured.
    3. Both sides are built with the x86-64 Linux release flags (64-byte
       function alignment and `hot_layout.ld`), in three layouts: the release
       one and two pre-named shifts of it by multiples of 64 bytes. Identical
       code is compared with itself across those layouts in the same session;
       the widest difference on a cell is its noise band. **Win:** on every
       target cell the BCa 95% upper bound of the cycle change lies below
       −max(2%, band) in every layout, and two `vs_libjudy` runs agree.
       **Harm:** on any pre-named cell the lower bound lies above
       +max(1%, band) in every layout. A wide band raises the bar for both; it
       never removes a cell from the harm check.
    4. A claim of speed needs the win, even when instructions fall. A change
       that uses no allowance of item 2, lowers the count and shows no harm may
       merge without a speed claim.
    5. One owner-approved host session, at most three candidates against one
       base, no retries. A microbenchmark win counts only on a cell published as
       a loss. A verdict holds for the architecture it was measured on.

    The 1%, 2% and two-instruction figures are choices, not measurements; they
    are fixed before a candidate is timed, and a change after data relabels the
    result INTERMEDIATE.

## Bench matrix

| Bench | Status | Notes |
|---|---|---|
| Lookup latency grid (hit/miss × distribution × population) | landed (`benches/compare.rs`) | vs `BTreeSet`/`BTreeMap`, `HashSet`/`HashMap`; measured on the reference host — see "vs stdlib" section below |
| Insert throughput (cold build per distribution) | landed (`benches/compare.rs`) | measured on the reference host — see "vs stdlib" section below |
| bytes/key | landed (`examples/bytes_per_key.rs`) | deterministic allocator accounting — load-immune, results below; **gates CI** via the `memory-budget` job |
| Instruction/cache counts | landed (`benches/instructions.rs`, iai-callgrind) | deterministic via callgrind — load-immune and resolves ~1% changes; **posted as a PR comment with head-vs-base deltas** by the `instruction-counts` job |
| Lookup attribution | landed (`examples/lookup_profile.rs`) | sampling profile of a `get`-only loop — *where* time goes, not how long; sample distribution inside one process is far less load-sensitive than a cross-binary ratio |
| Concurrent read scaling (1..N threads) | landed (`benches/concurrency.rs`) | Read-only and write-churn mixes; the per-node-OCC go/no-go instrument |
| JudySL/JudyHS instruction cells | landed (`benches/instructions.rs`, `benches/smoke_instructions.rs`) | Route-shaped string keys through `ExpanseStrMap`/`ExpanseBytesMap` insert/get/churn; the smoke cells gate every PR automatically |
| Comparative benchmarks vs 3rd-party | landed (`benches/comparative.rs`) | `RoaringBitmap`, `hashbrown::HashMap` across lookups, insertions, ranges, and sparse/clustered/dense distributions |
| Automated Comparative Report Tool | landed (`scripts/bench_report.py`, `examples/bench_lookup_compare.rs`) | Standalone fast head-to-head comparison generator vs `hashbrown`, `BTreeMap`, and `libjudy` with GFM output |
| Standardized YCSB Suite (Workloads A-F) | landed (`benches/ycsb.rs` on uniform-random keys, `benches/ycsb_dense.rs` on dense clustered keys, driven by `scripts/ycsb_bench.py`) | vs `BTreeMap`, `crossbeam_skiplist::SkipMap` (RocksDB MemTable); Zipfian $\theta=0.99$, $`N \in \{100\text{k}, 1\text{M}, 10\text{M}\}`$, both insertion orders, 128B blobs |
| Adaptive Radix Tree (ART) comparison | landed (`docs/benchmarks/art_comparison/`) | Pure-Rust ART (`blart` 0.5.0) comparison across point lookups, dynamic growth, range scans, and memory census |
| Domain comparative suites (search, sorted-set, hash-map) | landed (`docs/benchmarks/*`) | self-contained reproducible suites with pre-registered hypotheses — see "Comparative benchmark suites" below |

## Harness audit: workload shape and claim provenance

A per-harness inventory of what each benchmark actually measures, and a map from
every published number to the harness that produced it.

**Why this exists.** The vs-libjudy harness published a figure for months while
probing 4,096 distinct keys eight times against a 1M-key structure — roughly
2 MiB against a 30 MiB L3 — and describing the result as memory-latency-bound.
Repairing it and re-measuring moved the deficit from a published
`1.11x` to a measured `1.031x [1.024, 1.038]`. Fixing it cost one PR. Finding
out *which published figures depended on it* cost far more, because nothing
recorded that mapping. This section is that record.

**Read the verification tag on every row.** `[verified: RUN]` means the harness
was executed and its output observed. `[verified: CODE READ]` means the verdict
comes from reading the source and is a hypothesis until run. Most rows are the
latter — that is honest, not a defect of the audit, and it is the difference
between a file that was exercised and one that was merely inspected.

**State of this table.** The verdicts below are the audit's findings, with
each remediated row marked `RESOLVED in #470` and its original finding kept as
history. Nothing here describes a live defect in the harnesses; the numbers a
row's harness produced *before* its fix are separately tracked for
re-measurement in #382. A row still reading `PASS` on a `CODE READ` tag means
the file was inspected and found clean, not that it was exercised.

**Two known gaps this table does not close.** `hashbrown_container_dists` and
`hashbrown_native_suite` publish raw ns/op with no interval (class 7); they are
accepted as-is because no published claim quotes them — if one ever does, §8.4
applies and `check_docs_hygiene.py` now enforces it. And 29 of 37 rows are
`CODE READ`, so this is an inspection record, not an execution record.

**Generated table.** Every timed harness declares its own workload shape in a
machine-readable form in its module doc comments (`//!`), and
[`scripts/check_bench_shapes.py`](../scripts/check_bench_shapes.py) asserts it (discharging
the superseded-when condition from #453 item A). This table is generated by
`python3 scripts/check_bench_shapes.py --write`.

<!-- BEGIN HARNESS AUDIT TABLE (generated by scripts/check_bench_shapes.py --write) -->

### Group 1: C-API Benches & Examples (`crates/expanse-capi/`)

| File | Population ($N$) | Insertion Order | Probes & Reuse | Hit Rate | Miss Gen Method | Value Dereference | Measured Region | Arm Symmetry | Statistics | Verdict & Notes |
|---|---|---|---|---|---|---|---|---|---|---|
| [`crates/expanse-capi/benches/smoke_instructions.rs`](../crates/expanse-capi/benches/smoke_instructions.rs) | 10k | generator draw order — the population is inserted as drawn, neither sorted nor shuffled; the shuffle in this file is applied to the probe stream, not to the build | 10k (shuffled), reuse 1.0 | 100% | None (hits only) | `sink ^= *slot` | Clean (setup in setup) | Self (C ABI) | iai Callgrind exact counts | **PASS** `[verified: RUN (CI callgrind-smoke)]` |
| [`crates/expanse-capi/benches/vs_stock.rs`](../crates/expanse-capi/benches/vs_stock.rs) | `POP = 30_000`, `POP_BIG = 1_500_000`; the `judysl_*`, `judyhs_*` and `judyhs_long_*` arms use `POP`; the `judy1_colour_*` arms (#1682) replay one breadth-first search over 10k (`n10k`) or 100k (`n100k`) vertices; the `judyl_small_array_*` arms (#1742) run 1,000 arrays of 1, 10, 20, 31, 32 or 64 keys (`k1` to `k64`) | generator draw order — the population is inserted as drawn, neither sorted nor shuffled; the shuffle in this file is applied to the probe stream, not to the build; `judy1_colour_*` set vertex ids in breadth-first visit order; `judyl_small_array_*` inserts each array's keys as drawn | 30k / 1.5M, reuse 1.0; `judy1_colour_*`: the search's 12n + 2 Judy1 calls, once; `judyl_next_*` and `judyl_prev_*` one whole traversal (`judyl_prev_*` over all three distributions), the four `judyl_*_empty_*` families every 64th probe (469 searches), `judyl_free_*` one call; the `judy1_*` and `judysl_*` neighbour, traversal, empty-index and free arms count as their `judyl_*` twins do (`judysl_*` has no count or empty-index search); `judyl_small_array_*`: per array k inserts, 2k lookups, one traversal, one count, one by-count, one `JudyLMemUsed`, k or k/2 deletes and one `JudyLFreeArray` | 100% / mixed; `judyhs_get_*` and `judyhs_long_get_*` 50% (every present key and `POP` absent ones, shuffled together); `judy1_colour_*` as the search produces it; `judyl_small_array_*` lookups 50% (each array's k keys and k absent ones) | Interleaved keys; `judyhs_get_*` continues `fixed8_stream` past the population, rejected on membership; `judyhs_long_get_*` continues `route_keys` past the population (an injective generator, so absent by construction); `judyl_small_array_*` continues its key generator past the population, rejected on membership | `*slot` dereferenced | Deliberately leaks to exclude drop; `judyl_del_*`, `judyl_free_*`, `judy1_unset_*`, `judy1_free_*`, `judysl_del_*`, `judysl_free_*` and `judyl_small_array_*` measure teardown itself, so they free | **Three arms**: `*_expanse` (rlib, LTO-linked), `*_expanse_dl` (dlopen'd cdylib), and `*_stock` (dlopen'd libjudy). `*_expanse_dl` vs `*_stock` is symmetric; `*_expanse` vs `*_stock` is asymmetric (LTO bias). libexpanse's JudyHS hashes keys longer than 8 bytes with `std`'s `RandomState`; the harness defines and exports `getrandom`, which writes zeros, so both Expanse arms run the shipped hasher with the same keys and every count repeats between runs | iai Callgrind exact counts (simulated 8 MiB LL) | **PASS** `[verified: RUN (CI instruction-counts)]`: Carrying both `expanse` and `expanse_dl` isolates LTO delta; 1.5M population is load-bearing in #456. |
| [`crates/expanse-capi/examples/bench_vs_libjudy.rs`](../crates/expanse-capi/examples/bench_vs_libjudy.rs) | 100k, 1M | generator draw order — the population is inserted as drawn, neither sorted nor shuffled; the shuffle in this file is applied to the probe stream, not to the build | $2 \times N$ distinct, reuse 1.0 | 50% | Independent PRNG + membership rejection | `*(pval as *mut Word)` read | Clean (timing outside setup/drop) | Symmetric (`dlopen` vs `dlopen`) | Paired ratio + BCa bootstrap 95% CI | **PASS** `[verified: RUN (reference host, results/baseline_vs_libjudy.json)]`: Gold standard reference after #457. |
| [`crates/expanse-capi/examples/colour_map.rs`](../crates/expanse-capi/examples/colour_map.rs) | 10k and 100k vertices (`EXPANSE_PERF_POP` in counter mode) | generator — breadth-first visit order of a fixed graph (four out-edges per vertex: three from an LCG, plus `v + 1`), from vertex 0 | one search's tape: 8 tests, 4 set or unset calls per vertex and 2 frees; replayed `--reps` times per sample (fresh arrays each time) | as the search produces it: a test of a vertex already gray or black hits | n/a — no separate miss stream; every test is the search's own colour read | every return value summed into a sink | the replays only; the tape is recorded and the library resolved before timing | Symmetric (`dlopen` vs `dlopen`); `expanse_rlib` is LTO-linked and reported for its correction factor only | Paired ratio per round; BCa 95% over the rounds via `scripts/bca_bootstrap.py` | **PENDING** `[unverified: reference-host run pending, #1682]`: Instrument added before any engine change on this path. |

---

### Group 2: Core Point/Batch Lookup & Micro-Benches (`crates/expanse/benches/`)

| File | Population ($N$) | Insertion Order | Probes & Reuse | Hit Rate | Miss Gen Method | Value Dereference | Measured Region | Arm Symmetry | Statistics | Verdict & Notes |
|---|---|---|---|---|---|---|---|---|---|---|
| [`crates/expanse/benches/batch_lookup.rs`](../crates/expanse/benches/batch_lookup.rs) | 100k, 4M random; about 4M dense (`dense_sorted` and `switch_half_clustered`: each key of `0..8,000,000` kept on one generator draw); the `switch_*` groups other than `switch_half_clustered` use the 4M random population | generator draw order — the population is inserted as drawn, neither sorted nor shuffled; the shuffle in this file is applied to the probe stream, not to the build | 2M random probes (CHUNK 1024 rolling); `dense_sorted` probes the whole 8M span in ascending order, one pass per 7,812 chunks; `switch_sorted_sparse` is the 2M random stream sorted; `switch_all_hit` is 2M present keys drawn with replacement; `switch_calls_{8,32,64}` read the 2M random stream in calls of that many keys; `switch_half_clustered` is 2M probes in 64-key groups alternating between an ascending run of the span and 64 uniform draws over it | 50% (`dense_sorted` and `switch_half_clustered`: 50% in expectation, the generator's keep rate; `switch_all_hit`: 100%) | Same uniform-random generator as the population under a different seed, rejected on membership, bounded budget that panics on exhaustion (`generate_miss_keys`); `dense_sorted` and `switch_half_clustered`: the span keys the population's own draws rejected; `switch_all_hit` draws no misses | `black_box(&out[..CHUNK])` | Clean rolling offset | Symmetric (scalar vs batch lanes); every arm of a group reads the same probes and writes the same outputs | Criterion estimate | ✅ **RESOLVED in #470 — was DEFECT (Class 3)** `[verified: CODE READ]`: Fixed high-bit XOR alternating pattern corrupts batched descent depth (though #467 confirmed not the root of the 40% jump). |
| [`crates/expanse/benches/comparative.rs`](../crates/expanse/benches/comparative.rs) | 10k, 100k | generator draw order — the population is inserted as drawn, neither sorted nor shuffled | `pop` pre-built shuffled probes per cell, wrapping counter (no `%`) | 50% (`contains`, `rank`, map lookup); N/A for `select` (probed by index) and `scan` (full iteration) | Same generator as the population, rejected on membership, bounded budget that panics on exhaustion; monotonic `sparse`/`dense` start the candidate stream at offset >= N | `black_box(contains)` / `black_box(get().copied())` | Clean: containers, key vectors and probe streams built outside `b.iter`; the insert cell uses `iter_batched(PerIteration)` and returns the container so Drop lands post-batch | Key and payload widths symmetric (`u64` keys, `u64` values across Expanse / hashbrown / `BTreeMap`); rank aligned (`count_below(k+1)` is exactly Roaring's inclusive `rank(k)`); one shared probe stream per cell. **Disclosed and NOT eliminated**: the key domain is 32-bit because `RoaringBitmap` is definitionally a `u32` set. Nothing is truncated (every cast widens), but zero-extension gives the Expanse arm four degenerate single-child levels before a discriminating byte, a cost Roaring does not pay — so **no cell here is comparable to a 64-bit cell elsewhere in the repo**. `sparse` here is a stride of 1000 in a 32-bit space, not the `i << 40` the rest of the repo means by the word | Criterion estimate | ⚠️ **PARTIAL — probe defects fixed, domain asymmetry disclosed** `[verified: CODE READ + RUN]`: was **DEFECT (Class 2, 5)**. Fixed: 100% hit rate on every lookup cell (now a pre-built, pre-shuffled 50/50 stream), the loop-carried `%` inside every timed window, `HashMap<u32, u32>` against `u64`-keyed rivals (§8.16), and `count_below` vs inclusive `rank` comparing two different quantities. **Not fixed**: "32-bit key truncation" was a mis-diagnosis — there is no truncation — and the real 32-bit *domain* asymmetry is inherent to pairing against Roaring, so it is disclosed in `arm_symmetry`, not removed. |
| [`crates/expanse/benches/compare.rs`](../crates/expanse/benches/compare.rs) | 10k, 1M, 4M. Distributions: the four TESTING.md classes everywhere; the point-lookup groups (`set_lookup`, `map_get`) also run `rand22`, `rand22_bswap`, `ascii_upper`, `ascii_alnum` and `stride64` (`workload_common::KeyGen`). The two 22-bit classes draw with repetition, so from the shared seed their 1M populations hold 890,427 distinct keys and their 10k ones 9,986 (pinned in `tests/test_workload_common.rs`) | generator draw order — the population is inserted as drawn, neither sorted nor shuffled; the shuffle in this file is applied to the probe stream, not to the build | 4096 (10k/1M) / 2M (4M), looped | Hit and miss measured as separate arms (`hit`, `miss`): 100% and 0% per arm, `set_lookup` and `map_get` both; `map_get_cold_dram` likewise | Same generator as the population, resumed at offset >= N, rejected on membership, bounded budget that panics on exhaustion (`generate_miss_keys`) | `black_box(get())` | Clean: `bench_insert` uses `iter_batched(PerIteration)` and returns the built container, so Drop lands post-batch | Asymmetric: `std::collections` `HashSet`/`HashMap` with the default `RandomState` (SipHash-1-3, not a fast hasher; every published `core_compare` table names it) vs `BTree` vs `Expanse`. The foldhash hashbrown baseline is `hashbrown_*` | Criterion estimate | ✅ **RESOLVED in #470 — was DEFECT (Class 1, 2, 3, 4, 5)** `[verified: CODE READ]`: 4k probes fit in L1/L2; XOR misses; Drop inside timed insert. |
| [`crates/expanse/benches/concurrency.rs`](../crates/expanse/benches/concurrency.rs) | Half the keyspace, distinct keys drawn until present: 1M over 2M (map, set), 200k over 400k (blob arms), 100k over 200k route strings (string arms) — the occupancy the mixed workloads' write bit holds; `SyncExpanseMap32` arm: 4,096 draws over an 8k keyspace whose upper 4,096 keys the writer churns (32-bit); update arms: the map, string and blob prefills above | generator draw order — the population is inserted as drawn, neither sorted nor shuffled; prefill and the concurrent stream both draw from the bounded-keyspace PRNG | Continuous stream, a fresh one per window; `EXPANSE_BENCH_ROUNDS` interleaved 500 ms windows per thread count (Williams order), all on one prefilled structure per engine and workload, run by one worker pool | 50% at 100% read (half the keyspace is present). Under a mix a write inserts or removes a uniform key on an independent coin, so occupancy stays at half and 0.25 of writes remove a present key; `mixed_concurrency.py` refuses a window more than 0.05 from that share (#1280). Until #1280 writes inserted even keys and removed odd ones, which left every removal a miss and every insert an overwrite after the first window. Update arms: 100% — every update's key is drawn from the prefill and nothing removes it | Bounded keyspace random stream | `black_box(sink)` | Clean (`run_rounds`): a window starts at a barrier after thread creation and per-thread setup, and its rates divide by its own elapsed time; the `sync32` arm reads each thread's CPU and core before the barrier and after the timed loop (#1292) | Symmetric within three key types, not across them: u64 → u64 (`SyncExpanseMap`, `SyncExpanseSet`, with no third-party arm), u64 → 128-byte payload and u32 (`SyncExpanseBlobMap`, `Mutex<ExpanseBlobMap>`, `RwLock<BTreeMap>`, `SkipMap`), and 37-byte string keys → u64 (`SyncExpanseStrMap`, `SyncExpanseBytesMap`, their `Mutex` twins, `DashMap`). Compare arms only within a key type. Reclamation differs by arm and is inside every rate: `BTreeMap` frees a replaced or removed `Vec` inline under its write lock, `SkipMap` defers node reclamation to crossbeam-epoch collection on the worker threads, and the two Expanse blob arms compact their arena on the shared trigger `BLOB_COMPACT_APPENDS` (count and arena bytes published per window). `DashMap` clones its key on every insert; the `Mutex` string arms draw their op choice inside the lock. The update arms pair within an engine (`<e>_update` against `<e>_update_held`): identical prefill, key stream, read function, exchange and retry loop, and one registered reader per thread in both; they differ by the per-call registration and drop `update` makes. The blob pair (`blob_update` against `blob_update_held`) is symmetric the same way, on the blob key type: the same copy-and-advance closure, the same owned-copy read, and the same compaction trigger in both arms. | Tables: mean ops/sec over a thread count's windows; `EXPANSE_BENCH_SAMPLES` carries every window for BCa 95% intervals (`docs/benchmarks/concurrency/scripts/mixed_concurrency.py`); update arms: per-round paired `T_held / T_update` with a BCa 95% interval (`mixed_concurrency.py --update-cells`) | **MEASURED** `[verified: RUN (reference host, runs 36658309874 and 36661955960, commit f9853201)]`: every cell of both runs, with its BCa interval, is in `docs/benchmarks/concurrency/README.md` §12; report-only, no gate is pre-registered on it. No run before #1280 measured this workload. Update arms: **PENDING** — pre-registered in `docs/benchmarks/concurrency/METHODOLOGY.md` §39, no reference-host run yet ([#1417](https://github.com/orieg/expanse/issues/1417)); blob update arms: **PENDING** — pre-registered in `METHODOLOGY.md` §41, no reference-host run yet ([#1575](https://github.com/orieg/expanse/issues/1575)) |
| [`crates/expanse/benches/embedded.rs`](../crates/expanse/benches/embedded.rs) | 500, 2k, 10k | generator draw order — the population is inserted as drawn, neither sorted nor shuffled | 500, 2k, 10k, looped | 100% | None | `matched += 1` / `sum += v` | **LEAKY DROP**: `bench_sensor_indexing` drops set inside `b.iter` (L35, L46) | Symmetric (BTree vs HashBrown vs Expanse32) | Criterion estimate | ✅ **RESOLVED in #470 — was DEFECT (Class 4, 6)** `[verified: CODE READ]`: Drops set in timed loop; does not touch blob payload in scan. |
| [`crates/expanse/benches/embedded_memtable.rs`](../crates/expanse/benches/embedded_memtable.rs) | 500, 2k, 5k | generator draw order — the population is inserted as drawn, neither sorted nor shuffled | 500, 2k, 5k, looped | 100% hits on present timestamps/IDs; 50% hits on mixed point lookups | None | direct integer reading and 28-byte slab/arena tracking payload dereference | timed inner loop over operations (allocations and setup outside) | symmetric random key sequences, matching 28-byte BLE tracking payload layout across all arms | Criterion estimate | ✅ Verified symmetric workloads with BCa CIs on reference host |
| [`crates/expanse/benches/instructions.rs`](../crates/expanse/benches/instructions.rs) | 50k; the `sync_*` arms' `leaf` variants build `LEAF_POP` (24) keys, below `ROOT_LEAF_CAP`, so the map or set stays a root leaf; `sync_strmap_insert_sorted` builds `UUID_POP` (20k) UUIDv4 strings; `sync_strmap_short_scan` and `sync_strmap_short_scan_capped` build 50k 22-byte `user<18 digits>` keys; the remove-retention arms: `*_remove_partial` builds 200k random 60-bit keys, `*_rebuild_drained` and `*_compact_drained` the same tree drained to 62.5k by those removes (or 200k random 28-bit keys drained to 62.5k on 32-bit types), the `set_subtree_*` arms 64,512 one-key prefixes plus `SUBTREE_E` (1,024) driven level-6 expanses of 25–33 keys; the `BranchU` floor arms (#1079) build `FLOOR_DIGITS` (200) one-key top digits (drain) or `BAND_TOP` (193) (band); `sync32_map_write` builds the `concurrency` suite's `sync32` shape, 4,096 draws over an 8,192-key 32-bit keyspace; `sync32_map_get` the same draws over 8,192 (`bitmap`), `1 << 16` (`linear`) or `1 << 24` (`linear_wide`) keys; `sync_set_prev_locked/immed` and its optimistic twin `sync_set_prev/immed` build 50k keys in groups of `IMMED_GROUP` (12) consecutive low bytes under consecutive byte-1 values, a tree whose 4,167 terminals are all immediates; the stress-ng `judy` arms (#1666), `map_ins_slot/gen_4m` and `map_remove_revgen`, build `gen_index(i)` for `i` below 1,024 (`gen_1k`), 262,144 (`gen_256k`) or 4,194,304 (`gen_4m`); `map_small_tree` builds `SMALL_TREES` (500) maps of `SMALL_KEYS` (20) distinct keys uniform on `[0, 500)`; the stress-ng `sparsematrix` arm `map_get_slot_ptr` (#1680) builds `x << 32 | generator draw order — the population is inserted as drawn, neither sorted nor shuffled; the shuffle in this file is applied to the probe stream, not to the build. Exceptions: `sync_strmap_insert_sorted` inserts its keys sorted ascending, the order #1162 reported; the bulk-construction pair (`map_from_sorted_iter`, `map_collect`) takes its `random_sorted` entries sorted ascending, so the builder's no-sort path is measured on a random shape; the `gen_*` arms insert in order of `i`, stress-ng's order, which is not sorted by key (bits 24..31 carry the complement of `i`'s low byte); `map_small_tree` inserts each tree's keys as drawn; `map_get_slot_ptr` inserts its draws as drawn, skipping a draw already present; the `bytesmap_fixed8_*` arms insert in draw order, a scan's pseudo-random visit order | 50k (shuffled), reuse 1.0; the `seq_sorted` cases of `map_get`, `set_contains`, `map_get_batch` and `set_contains_batch` probe the `sequential` population in ascending order (the dense, sorted batch), and their `random_miss50` cases probe 25k shuffled present keys interleaved with 25k misses; `leaf` variants cycle their 24 keys to 50k probes (reuse ≈ 2,083); in the `sync_set_prev_locked` and `sync_set_prev` arms every probe is a present key, so every call answers except the probes of the minimum (1 for `random` and `immed`, 2,083 for `leaf`), each answering `None`; the concurrent count arms take the first `COUNT_OPS` (1,000); the `*_count_range` arms make one inclusive count per probe, 50k ranges: `short` from the probe to the present key 15 ranks above it, `pair` between the probe and the next probe of the shuffled stream (`vs_stock.rs`'s `judyl_count_*` shape), `whole` `0..=u64::MAX` 50k times; `*_remove_partial` removes 137,500 keys in a Fisher–Yates order; `*_rebuild_drained` clones the drained tree once (62,500 keys) and drops the drained one (both 64-bit and 32-bit types); `*_compact_drained` compacts it in place once; `blobmap_compact` and `sync_blobmap_compact` overwrite every key of the 50k blob map once in setup and compact its arena once; `sync_blobmap_reclaim_free` compacts, in setup, an arena of more than 512 4 KiB chunks with 63 of every 64 records removed, then makes `RECLAIM_FREE_INSERTS` (65) plain inserts of fresh keys, two epoch-advance intervals and one, so the advance that frees the retired chunk set falls inside them; the `set_subtree_*` arms make one operation per driven expanse, or `OSC_CYCLES` (8) cycles of 2 × band operations per expanse; the floor drain arms remove their 200 keys once in a shuffled order, and the band arm runs `BAND_CYCLES` (100) cycles of 33 removals and 33 reinsertions of the same 33 keys; `sync32_map_write` makes `S32W_OPS` (2,000) mutations, overwrites of shuffled present keys or the `concurrency` suite writer's own insert/remove stream after `S32W_WARM` (30,000) of its mutations in setup; the bulk-construction pair builds one map from its 50k entries once; `sync32_map_get` makes `S32R_OPS` (4,000) `try_get` probes, shuffled present keys interleaved with misses; `sync_strmap_mem_used` reads `mem_used` `MEM_USED_READS` (4) times over the built `routes` or `short` map, with no probe; `sync_strmap_short_scan` and `sync_strmap_short_scan_capped` make `SHORT_SCANS` (1,000) scans, each from a population key drawn by the file's XorShift (with replacement) reading `limit` records, `limit` uniform on 1..=100, the capped arm with the refill capped at `limit`; `map_remove_revgen` removes every key once in reverse insert order (stress-ng's delete phase) and drops the emptied map inside the arm; `map_small_tree` runs each tree's whole life once — a boxed map, 20 `ins_slot_plain`, `mem_used`, `clear_plain`, drop — counted per tree; `map_get_slot_ptr` probes its draws again in draw order (repeats included), then as many fresh draws, one `get_slot_ptr` each, and `map_get/sm_*` makes the same probes through `get` over the same map; `set_or_count` and `set_or_count_batched` make one `Peekable` merge of the two sets' ascending iterators, one step per union key (33,333), the first through `iter()` and the second through `iter_batched()` | 100%, except the `random_miss50` cases of `map_get`, `set_contains`, `map_get_batch` and `set_contains_batch` (50%), `sync_blobmap_remove_miss`, whose 50k removal probes are all absent (0%), `sync32_map_get` (50%), `map_get_slot_ptr` and `map_get/sm_*` (50%), and `bytesmap_fixed8_get` (50%: every present key and 50k absent ones, shuffled together); the `*_count_range` arms' range ends are present keys, except `whole`'s, `0` and `u64::MAX`, which the `random` population does not hold; `dnsmap_closest_encloser`, `dnsmap_predecessor` and `dnsmap_predecessor_name` probe 50k absent names, each one label below a stored name (0% exact hit; every probe has a stored closest encloser and a predecessor) | None for reads, except the `random_miss50` lookup cases, whose misses are `random` draws rejected on membership (`fresh_keys`); the concurrent count arms write, and `sync_blobmap_remove_miss` removes, absent keys drawn from the population's distribution and rejected on membership (`fresh_keys`); `sync32_map_get`'s misses are draws from its keyspace rejected on membership, and so are `map_get_slot_ptr`'s, from its `(x, y)` generator; `bytesmap_fixed8_get`'s and `short_bytesmap_get/zmap`'s misses continue `fixed8_stream` past the population, rejected on membership; the three `dnsmap_*` arms above prefix a label holding `_`, which the name generator's alphabet lacks, to each stored name, so absence holds by construction | `black_box` on retrieved values | Clean (setup in setup) | Internal trie paths | iai Callgrind exact counts | **PASS** `[verified: RUN (CI instruction-counts)]`: Canonical instruction reference. |
| [`crates/expanse/benches/leaf_cap_cascaded.rs`](../crates/expanse/benches/leaf_cap_cascaded.rs) | 1,000,000 uniform random keys masked to 63 bits (λ = N / 2^(63−48) = 30.52; the 2M @64 cell at half the N) | generator draw order — the population is inserted as drawn, neither sorted nor shuffled; the shuffle in this file is applied to the probe stream, not to the build | 1,000,000 hit probes (the population, fixed-seed Fisher-Yates shuffle) and 1,000,000 miss probes, each probed once; reuse 1.0 | 100% on the `hit` arms, 0% on the `miss` arms (separate arms, so each Ir/probe is one descent shape) | Rejection-sampled from the same XorShift64 generator at the same 63-bit width under a second seed, rejected on membership and deduplicated (§8.6) | `hits += contains(k)` / `sink ^= get(k).unwrap_or(0)`, both through `black_box` | Clean (build, shuffle and miss sampling in `setup`; structure leaked, not dropped) | Set and map arms probe bit-identical key vectors; across a cap-32 / cap-48 pair the only variable is `LEAF_CAP` (build-time patch) | iai Callgrind exact counts | **PASS** `[verified: RUN (c81eaf5d, x86_64 dev host, Callgrind in a container)]`: Cascaded-regime read path; the cap-32 / cap-48 pair is published in `docs/benchmarks/hot_comparison/results/leaf_cap_cascaded_callgrind.json`. |
| [`crates/expanse/benches/leaf_cap_cascaded_wallclock.rs`](../crates/expanse/benches/leaf_cap_cascaded_wallclock.rs) | 1,000,000 uniform random keys masked to 63 bits (λ = N / 2^(63−48) = 30.52) | generator draw order — the population is inserted as drawn, neither sorted nor shuffled; the shuffle in this file is applied to the probe stream, not to the build | 65,536 hit probes (drawn from the population under a fixed seed) and 65,536 miss probes, cycled by criterion; reuse > 1 | 100% on the `hit` arms, 0% on the `miss` arms (separate arms) | Rejection-sampled from the same XorShift64 generator at the same 63-bit width under a second seed, rejected on membership and deduplicated (§8.6) | `black_box(contains(k))` / `black_box(get(k))` | Clean (build and probe generation before the group; `b.iter` holds one lookup) | Set and map arms probe bit-identical key vectors; across a cap-32 / cap-48 pair the only variable is `LEAF_CAP` (build-time patch), the same binary layout otherwise | criterion, n = 100 samples per arm; BCa 95% via `scripts/bench_baseline.py` | **PASS** `[verified: RUN (fa1704d4, hybrid reference host, P-core pinned)]`: five-run pair published in `docs/benchmarks/hot_comparison/results/leaf_cap_cascaded_contains_cap{32,48}_{a,repeat,b}.json`; cap 48 at 0.82–0.86× of cap 32 on every arm, same-build repeat within 0.5% (METHODOLOGY §9.10.5). |
| [`crates/expanse/benches/rmw_instructions.rs`](../crates/expanse/benches/rmw_instructions.rs) | `POP` (50k) keys per arm, above `ROOT_LEAF_CAP`, so every arm walks the tree and none takes the root-leaf short-circuit; `SyncExpanseMap` and `SyncExpanseBlobMap` take 50k random 64-bit keys, `SyncExpanseStrMap` and `SyncExpanseBytesMap` 50k route-shaped ASCII keys (~40 bytes, long shared prefixes) | generator draw order — the population is inserted as drawn, neither sorted nor shuffled; the shuffle is applied to the probe stream, not to the build | 50k (shuffled), reuse 1.0: each present key is exchanged or updated exactly once; `sync_bytesmap_cas_remove` removes each key once, so the map is empty at the end; each `*_cas_insert` arm probes 50k absent keys once each, so the map holds 100k keys at the end | 100% on every arm but the `*_cas_insert` arms: every `compare_exchange` carries the value the key holds, so every exchange succeeds (one thread, no concurrent writer), and every `update` replaces a present key. The `*_cas_insert` arms are 0% hit by construction: every probe is absent and every exchange inserts | Only the `*_cas_insert` arms probe absent keys, drawn from the population's own generator and never present: `SyncExpanseMap` continues the population's `XorShift` stream past its first `POP` draws and rejects any draw that is a member or a repeat; the string and bytes arms continue the route generator at index `POP..2*POP`, which no population key has. Not a transform of a present key | `black_box` on every key, expected value and inserted value passed in, and on the success count returned | Build and shuffle outside the region; the map and the probe stream are both leaked with `mem::forget`, so no teardown is counted. One `assert_eq!` on the success count is inside it | Internal trie paths; no competitor arm | iai Callgrind exact counts | **MEASURED** by the `instruction-counts` job: instruction counts per arm, exact, one thread. They are a regression tripwire for these entry points, not their cost under contention (see *What the arms do not measure*) |
| [`crates/expanse/benches/smoke_instructions.rs`](../crates/expanse/benches/smoke_instructions.rs) | 10k | generator draw order — the population is inserted as drawn, neither sorted nor shuffled; the shuffle in this file is applied to the probe stream, not to the build | 10k, reuse 1.0 | 100% | None | `sink ^= map.get().unwrap_or(0)` | Clean (setup in setup) | Internal trie paths | iai Callgrind exact counts | **PASS** `[verified: RUN (CI callgrind-smoke)]`: Fast smoke gate. |
| [`crates/expanse/examples/line_transfer.rs`](../crates/expanse/examples/line_transfer.rs) | one 128-byte-aligned `AtomicU64`; no keys | n/a — no data structure is built | `round_trips` (argument, default 200,000) hand-overs per direction, after a 10% warm-up of the same shape | n/a | n/a | the turn number is loaded with `Acquire` and compared on every wait; the final value is `black_box`ed | from both threads passing a barrier to A observing the last reply; thread spawn, affinity calls and warm-up are outside | both threads run the same loop with roles swapped; `spin` and `park` differ only in how the waiter waits; `pause` has one thread and no transfer; the pair (a, b) is measured once per invocation and the driver covers every unordered pair of physical P-cores | one point per invocation; the driver repeats and takes BCa 95% intervals (§8.4) | pending measurement |

---

### Group 3: Hashbrown Comparison Suite (`crates/expanse/benches/`)

| File | Population ($N$) | Insertion Order | Probes & Reuse | Hit Rate | Miss Gen Method | Value Dereference | Measured Region | Arm Symmetry | Statistics | Verdict & Notes |
|---|---|---|---|---|---|---|---|---|---|---|
| [`crates/expanse/benches/hashbrown_container_dists.rs`](../crates/expanse/benches/hashbrown_container_dists.rs) | 500k draws (50k under `--quick`) per distribution. `zipfian`, `rand22` and `rand22_bswap` draw with repetition, so they hold fewer distinct keys than draws: 471,413 for the two 22-bit classes at 500k | generator draw order — the population is inserted as drawn, neither sorted nor shuffled | Two probe orders over the same build, 500k probes each (100k under `--quick`), cycling the stream: `lookup_mops` walks the inserted key sequence in draw order, `lookup_shuffled_mops` walks a Fisher–Yates permutation of it drawn from the suite PRNG (`shuffled`, seed `0x5EED_F15E_0000_0001`). On `sequential` the draw order is `0, 1, 2, ...`, so consecutive probes land in the same or the adjacent leaf; the permutation removes that locality from every arm alike | 100% on both hit passes; a third pass (`lookup_miss_mops`) is 0% | Same generator as the population (`KeyGen` of the distribution, seed `0x0BAD_5EED_0000_0001`), resumed at index N and rejected on membership (`miss_keys_from`), N distinct misses (500k; 50k under `--quick`) cycled over the probe count. `zipfian` has no miss pass: a Zipf draw over `1..=N` is the only shape of its own generator, and N draws leave too few of its values absent to supply N misses | `black_box(get)` | Clean: each arm's build and its lookup loop are timed separately; key generation is outside the clock and the round's maps are dropped after it | Symmetric | `run_all.py` runs one process per round (`--round K`, 9 rounds; 3 under `--quick`), each timing every arm once with the arm order rotated by `K`; it publishes per-arm round means, the rows as `rounds_raw`, BCa 95% intervals and paired per-round ratios | **PASS** `[verified: CODE READ]`: clean timing; rounds and intervals (#1214). |
| [`crates/expanse/benches/hashbrown_fifo_churn.rs`](../crates/expanse/benches/hashbrown_fifo_churn.rs) | N = 100,000 (below the reference host's 30 MiB LLC for every arm) and N = 4,194,304 (above it for every arm); 10,000 and 100,000 under `--quick`. Held constant through the churn | generator draw order — the build and every batch insert the next keys of one stream as drawn, neither sorted nor shuffled; FIFO removal deletes the oldest `B` keys of that stream, so on `sequential` it deletes a contiguous prefix | No lookups. Untimed warm-up of N/B batches (every built key replaced once), then a timed region of 8,192 batches of B = 128 pairs (1,048,576 pairs; 1,024 batches under `--quick`). Each key is inserted once and removed once; none is reused | N/A (every remove deletes a present key, every insert adds an absent one; both asserted outside the clock on the first batch) | N/A: fresh keys are the next draws of the population's own generator (`KeyGen`, `random` and `sequential`), so no insert hits a present key (`random` draws are distinct over the stream; asserted) | `black_box` on every `insert` and `remove` return value | Clean: key generation, the build and the warm-up are untimed; the timed region is the 8,192 batches alone, and the map is dropped after the clock stops | Symmetric: one key stream per cell for all three arms; hashbrown uses its default hasher (foldhash) | `run_all.py` runs one process per round (`--round K`, 9 rounds; 3 under `--quick`), arm order rotated by `K`; it publishes per-arm round means of ns per pair, the rows as `rounds_raw`, BCa 95% intervals and paired per-round ratios. Live heap bytes per key are exact counts from a `GlobalAlloc` hook, required identical across rounds | **PASS** `[verified: CODE READ]`: clean timing; rounds and intervals; memory census checked for identity across rounds. |
| [`crates/expanse/benches/hashbrown_memory_alloc.rs`](../crates/expanse/benches/hashbrown_memory_alloc.rs) | 1k to 500k | generator draw order — the population is inserted as drawn, neither sorted nor shuffled | N/A (Memory) | N/A | N/A | Live bytes tracked | Clean `GlobalAlloc` hook | Symmetric keys | Exact byte count, one per cell; published under `memory`, the gate's census key (no rounds) | **PASS** `[verified: CODE READ]`: Deterministic memory allocator census. |
| [`crates/expanse/benches/hashbrown_native_suite.rs`](../crates/expanse/benches/hashbrown_native_suite.rs) | 10k, 100k, 500k | generator draw order — the population is inserted as drawn, neither sorted nor shuffled | Sub-slice `iters < pop` sequential index | 100% hit / 100% miss arms | Separate PRNG seed (no membership check) | `black_box(get)` | Lookups and scans: the loop of `iters` / `reps` ops. `insert_growing`: each build is timed alone and its map dropped after the clock stops (`bench_grow_op`). Map prepopulation is outside the window | Symmetric | `run_all.py` runs one process per round (`--round K`, 9 rounds; 3 under `--quick`), each timing every arm once with the arm order rotated by `K`; it publishes per-arm round means, the rows as `rounds_raw`, BCa 95% intervals and paired per-round ratios | **PASS / MINOR (Class 2)** `[verified: CODE READ]`: drop outside the timed build (#470), rounds and intervals (#1214); lookups still walk the first `iters` keys in index order. |
| [`crates/expanse/benches/hashbrown_pop_sweep.rs`](../crates/expanse/benches/hashbrown_pop_sweep.rs) | `POPS`: 16, 24, 31, 32, 48, 64, then four log-spaced points per decade from 100 to 3,162,278, and 4,194,304 draws (26 points; eight from 16 to 1,000 under `--quick`). `rand22_bswap` draws with repetition, so its large populations hold fewer distinct keys than draws; bytes/key divides by the distinct count | generator draw order — the population is inserted as drawn, neither sorted nor shuffled | 1,048,576 probes per pass (65,536 under `--quick`), drawn uniformly with replacement from the inserted keys by the suite PRNG (`XorShift(0x5EED_5EEB_0000_0001)`), never in draw order; the stream is cycled | 100% on the hit pass (`hit_mops`), 0% on the miss pass (`miss_mops`) | Same generator as the population (`KeyGen` of the distribution, seed `0x0BAD_5EED_0000_0002`), resumed at index N and rejected on membership (`miss_keys_from`); `min(N, 65,536)` distinct misses, drawn into the probe stream uniformly with replacement | `black_box(get)` | Clean: each arm's build is untimed and its two lookup passes are timed separately; key, probe and miss generation are outside the clock, and the round's maps are dropped after its cell | Symmetric: one key set, one probe stream and one miss stream per cell for all three arms; hashbrown uses its default hasher (foldhash) | `run_all.py` runs one process per round (`--round K`, 9 rounds; 3 under `--quick`), arm order rotated by `K`; it publishes per-arm round means, the rows as `rounds_raw`, BCa 95% intervals and paired per-round ratios per cell. Live heap bytes per key are exact counts from a `GlobalAlloc` hook (requested `Layout::size`), recorded by every round and required identical across them | **PASS** `[verified: CODE READ]`: clean timing; rounds and intervals; memory census checked for identity across rounds. |
| [`crates/expanse/benches/hashbrown_tail_latency.rs`](../crates/expanse/benches/hashbrown_tail_latency.rs) | 1M (100k under `--quick`) | generator draw order — the population is inserted as drawn, neither sorted nor shuffled | `population` inserts per arm per round, the same key sequence every round | N/A | N/A | Records clamped latency | `Instant::now()` bracket per insert, uncalibrated (the bracket's own cost is inside every sample); the three maps of a round are dropped after the round's last window | Symmetric | HdrHistogram percentiles per arm per round; `run_all.py` runs one process per round (`--round K`, 9 rounds; 3 under `--quick`), each timing every arm once with the arm order rotated by `K`; it publishes per-arm round means, the rows as `rounds_raw`, BCa 95% intervals and paired per-round ratios | **PASS / MINOR** `[verified: CODE READ]`: rounds and intervals (#1214); the per-op timer bracket is not calibrated, so the low percentiles carry its cost. |
| [`crates/expanse/benches/hashbrown_ycsb.rs`](../crates/expanse/benches/hashbrown_ycsb.rs) | 500k dense sequential keys `1..=N` (`--quick`: 50k; `--population` overrides), recorded in every row | both — every cell is built once ascending and once Fisher–Yates shuffled from the suite PRNG, the order recorded in every row; the operation stream is the same for both | 100k ops per cell (`--quick`: 20k; `--ops` overrides); one seeded stream per workload, reused across arms, orders and rounds | 100% on reads — Zipfian θ = 0.99 over the population (workload D: Zipfian over recency, in-run inserts first) | n/a — no miss probes; every read key is present | `black_box` on op results; values are `u64`, so there is no payload to dereference | Op loop only: the population is built before the timer starts and dropped after it stops | One op stream for every arm; a per-cell work checksum asserted equal across arms; hashbrown is disqualified from E (no ordered scan) and reported as such, never as zero | Per-round Mops/s rows; BCa 95% intervals and paired per-round ratios are computed by `scripts/ycsb_bench.py` | **PASS** `[verified: RUN (21a382f3, the reference host)]`: 8-round bare-metal measurements with BCa 95% intervals and paired per-round ratios; runs 35419619726 and 35419623818. |

---

### Group 4: Workloads & Domain Suites (`crates/expanse/benches/`)

| File | Population ($N$) | Insertion Order | Probes & Reuse | Hit Rate | Miss Gen Method | Value Dereference | Measured Region | Arm Symmetry | Statistics | Verdict & Notes |
|---|---|---|---|---|---|---|---|---|---|---|
| [`crates/expanse/benches/art_insert.rs`](../crates/expanse/benches/art_insert.rs) | 10k to 1M | generator draw order — ascending on `sequential` and `sparse`, draw order on `random`, `clustered` and `zipfian`; `art_common` neither sorts nor shuffles, and `dedupe_preserve_order` keeps first-seen order | Fresh cold build per round | 0% (Fresh distinct insertions) | None | Insertion return value `black_box`'d | Cold build loop | All containers grow cold from empty; identical key sequences | Median + BCa 95% Bootstrap CI over paired rounds | **PASS** `[verified: CODE READ]`: ART comparison dynamic insertion benchmark. |
| [`crates/expanse/benches/art_lookup_hit.rs`](../crates/expanse/benches/art_lookup_hit.rs) | 10k to 1M | generator draw order — ascending on `sequential` and `sparse`, draw order on `random`, `clustered` and `zipfian`; `art_common` neither sorts nor shuffles, and `dedupe_preserve_order` keeps first-seen order | Interleaved shuffled probe stream | 100% Hit | None | `black_box(*val)` | Clean lookup loop | Symmetric keys, cold insertion, identical PRNG | Median + BCa 95% Bootstrap CI over paired rounds | **PASS** `[verified: CODE READ]`: ART comparison point lookup hit benchmark. |
| [`crates/expanse/benches/art_lookup_miss.rs`](../crates/expanse/benches/art_lookup_miss.rs) | 10k to 1M | generator draw order — ascending on `sequential` and `sparse`, draw order on `random`, `clustered` and `zipfian`; `art_common` neither sorts nor shuffles, and `dedupe_preserve_order` keeps first-seen order | 50% hit / 50% miss interleaved stream | 50% Hit / 50% Miss | Same-distribution rejection sampling (`gen_distribution_misses`) | `black_box(*val)` on hit | Clean lookup loop over mixed probe stream | Symmetric keys, cold insertion, identical PRNG | Median + BCa 95% Bootstrap CI over paired rounds | **PASS** `[verified: CODE READ]`: ART comparison point lookup miss benchmark. |
| [`crates/expanse/benches/art_memory.rs`](../crates/expanse/benches/art_memory.rs) | 1k to 1M | generator draw order — ascending on `sequential` and `sparse`, draw order on `random`, `clustered` and `zipfian`; `art_common` neither sorts nor shuffles, and `dedupe_preserve_order` keeps first-seen order | N/A (Memory) | N/A | None | Live layout bytes tracked via TrackingAlloc | Clean GlobalAlloc hook | Symmetric keys and cold insertion | Exact deterministic byte count | **PASS** `[verified: CODE READ]`: ART comparison memory footprint benchmark. |
| [`crates/expanse/benches/art_scan.rs`](../crates/expanse/benches/art_scan.rs) | 10k to 1M | generator draw order — ascending on `sequential` and `sparse`, draw order on `random`, `clustered` and `zipfian`; `art_common` neither sorts nor shuffles, and `dedupe_preserve_order` keeps first-seen order | Full iteration, and bounded scans from `max(1000, 10^6/k)` shuffled starts per timed window | 100% (Existing keys in populated range) | None | `black_box(k ^ v)` during traversal | Clean scan loop; starts and population built outside it | Symmetric keys, PRNG and starts; visited-element counts compared per round and the cell voided when they differ | Median + BCa 95% Bootstrap CI over paired rounds, arms rotated round-robin; every cell carries `rounds_raw` | **PASS** `[verified: RUN (b447dbc0, reference host)]`: every `k > 0` cell at 1M reverses to Expanse under scan starts that scale with `k`; the `k = 0` control reproduces the superseded run within 2%. |
| [`crates/expanse/benches/art_small_payload.rs`](../crates/expanse/benches/art_small_payload.rs) | 1 to 7 keys | generator draw order — ascending; `gen_sequential` is the only generator at this population | Looped probe stream (10k lookups) & batched builds (1k constructions) | 100% Hit & 50/50 Rejection Miss & Dynamic Insertion | Rejection sampling | `black_box(*val)` / insertion sink | Clean lookup & cold build loops | Symmetric keys and PRNG | Median + BCa 95% Bootstrap CI over paired rounds; exact byte and allocation census | Empirically measured in baseline_small_payload.json |
| [`crates/expanse/benches/bench_grammar_masks.rs`](../crates/expanse/benches/bench_grammar_masks.rs) | 32k vocab | generator draw order — the population is inserted as drawn, neither sorted nor shuffled | 32k, looped | 100% | None | `black_box(matches)` | Clean | Symmetric (Roaring vs Expanse) | Raw ns (no CI) | **PASS** `[verified: CODE READ]`: Domain-specific LLM mask benchmark. |
| [`crates/expanse/benches/bench_llm_datastore.rs`](../crates/expanse/benches/bench_llm_datastore.rs) | 100k tokens | generator draw order — the population is inserted as drawn, neither sorted nor shuffled; the token stream is ingested in stream order, and the sort in this file is the sorted-window competitor building its own index | Prefix search | 100% | None | `black_box(search)` | Clean | Symmetric | Raw ns (no CI) | **PASS** `[verified: CODE READ]`: Domain-specific datastore benchmark. |
| [`crates/expanse/benches/dns_closest_encloser.rs`](../crates/expanse/benches/dns_closest_encloser.rs) | 1k, 10k, 100k and 1M synthetic names (`dns_common::World`); 1k and 10k under `--quick` | both: `sorted` is ascending key order, `shuffled` a Fisher–Yates permutation from the suite PRNG; one row per order | N/2 `encloser` probes in a fixed permutation, k + 1 lookups each (3 on average); the reported figure is ns per probe, not per lookup; repetitions calibrated to the 20 ms `MIN_WINDOW` | Per probe, k misses then one hit; over a pass, one lookup in three hits on average | Generator-rule labels in front of a uniformly drawn present two-label name; the name one label below the present one is rejected on membership, and deeper names cannot be present (the population holds no name of four labels) | `black_box` of the encloser's value | Probe passes only; generation, encoding, cut offsets, builds, validation and drops are outside the window; one discarded warm-up pass per arm | Identical names, values, build order, probe order and loop on every arm; `u64` payload on all four; `expanse_direct` reads the NUL-free key form, validated once outside the window | One round per process, arm order rotated by the round; `run_all.py` runs 12 processes and publishes the geometric mean of the per-round Expanse/twin ratio with a BCa 95% interval on the per-round log ratios | **PASS** `[verified: CODE READ]`: clean timed region; every arm's encloser and lookup count checked before timing. |
| [`crates/expanse/benches/dns_get.rs`](../crates/expanse/benches/dns_get.rs) | 1k, 10k, 100k and 1M synthetic names (`dns_common::World`, the generator of `scripts/dns_name_bounds.py`); 1k and 10k under `--quick` | both: `sorted` is ascending key order, `shuffled` a Fisher–Yates permutation from the suite PRNG; one row per order | N/2 present names (a uniformly drawn half) with N/2 absent names of one miss class, in a fixed permutation; repetitions calibrated to the 20 ms `MIN_WINDOW` | 50% hit / 50% miss, per miss class | `miss_new_sld`: the continuation of the population's generator stream, whose second-level names the population does not hold. `miss_under_sld`: a generator-rule label in front of a uniformly drawn present two-label name, rejected on membership | `black_box` of the returned value or 0 | Probe passes only; name generation, key encoding, builds, validation and drops are outside the window; one discarded warm-up pass per arm | Identical names, values, build order and probe order on every arm, `u64` payload on all five; `expanse_direct` reads the same names in the NUL-free key form `ExpanseStrMap` requires, validated once outside the window; `expanse_ordered_pre_encoded` reads `expanse_ordered`'s map with the same probes escape-encoded outside the window; all arms built before any is timed | One round per process, arm order rotated by the round; `run_all.py` runs 12 processes and publishes the geometric mean of the per-round Expanse/twin ratio with a BCa 95% interval on the per-round log ratios | **PASS** `[verified: CODE READ]`: clean timed region, same-generator misses rejected on membership, both insertion orders. |
| [`crates/expanse/benches/dns_memory.rs`](../crates/expanse/benches/dns_memory.rs) | 1k, 10k, 100k and 1M synthetic names (`dns_common::World`); 1k and 10k under `--quick` | both: `sorted` is ascending key order, `shuffled` a Fisher–Yates permutation from the suite PRNG; one row per order. The Expanse node census does not depend on the order; the allocator census of `BTreeMap` does | None: a census, no probe | n/a (no lookup) | n/a (no lookup) | n/a; every key is read back once after the census, outside it | Nothing is timed. The byte window opens on an empty structure and closes when the last insert returns; names, keys and the build order exist before it opens and are not counted | Identical names, values and build order; `u64` payload on every arm. Each arm is charged the keys it stores: `BTreeMap` and `qp-trie` own one `Vec<u8>` per key, cloned at its exact length; the Expanse arms store key bytes in their nodes | Exact byte and allocation counts, one per cell, no interval | **PASS** `[verified: CODE READ]`: requested bytes of the build alone, per arm, in both orders. |
| [`crates/expanse/benches/dns_predecessor.rs`](../crates/expanse/benches/dns_predecessor.rs) | 1k, 10k, 100k and 1M synthetic names (`dns_common::World`); 1k and 10k under `--quick` | both: `sorted` is ascending key order, `shuffled` a Fisher–Yates permutation from the suite PRNG; one row per order | N/2 absent names of one miss class in a fixed permutation, each class a row of its own; repetitions calibrated to the 20 ms `MIN_WINDOW` | 0% exact hits: every probe is absent, and every probe has a predecessor except those below the smallest name | `miss_new_sld`: the continuation of the population's generator stream. `miss_under_sld`: a generator-rule label in front of a uniformly drawn present two-label name, rejected on membership | `black_box` of value + returned key length + the key's last byte | Probe passes only; generation, encoding, builds, validation and drops are outside the window; one discarded warm-up pass per arm | Identical names, values, build order and probe order; `u64` payload on every arm; the Expanse arms rebuild the key into a 512-byte stack buffer where `BTreeMap` returns a borrowed key, which is the difference the row measures | One round per process, arm order rotated by the round; `run_all.py` runs 12 processes and publishes the geometric mean of the per-round Expanse/twin ratio with a BCa 95% interval on the per-round log ratios | **PASS** `[verified: CODE READ]`: clean timed region, every arm's answer checked against `BTreeMap`'s before timing. |
| [`crates/expanse/benches/dns_predecessor_concurrent.rs`](../crates/expanse/benches/dns_predecessor_concurrent.rs) | 1M synthetic names (`dns_common::World`); 10k under `--quick` | sorted: ascending key order, the one build §5 pre-registers; the readers never write | N/2 `miss_under_sld` names in a fixed permutation for the predecessor arms and N/2 present names for the two `get` arms; each reader cycles the stream from its own offset for a 1 s window (0.1 s under `--quick`) | Predecessor arms: 0% exact hits, every probe absent. `sync_get` and `sync_reader_get`: 100% | A generator-rule label in front of a uniformly drawn present two-label name, rejected on membership | Each reader folds value, key length and the key's last byte (the `get` arms: the value) into an accumulator that reaches `black_box` | Each reader's loop between a start barrier and a stop flag read every 64 operations; builds, probe encoding, thread spawn and join are outside it; one discarded single-reader warm-up per arm | One name set, one build order and one probe stream; the same inherited affinity mask for every arm; the two predecessor arms decode into a per-thread 512-byte buffer. `clone_per_reader` holds W copies of the map, made before the cell and outside its window, where the `sync` arms hold one; `sync_get` and `sync_reader_get` are a different operation and each is compared only with itself across W | One round per process; `run_all.py` runs 8 processes and publishes S(W) = throughput(W) / throughput(1) per round with a BCa 95% interval over rounds | **PASS** `[verified: CODE READ]`: read-only cells under one recorded affinity mask, with a control arm. |
| [`crates/expanse/benches/domain.rs`](../crates/expanse/benches/domain.rs) | 10k, 50k, 100k | generator draw order — the population is inserted as drawn, neither sorted nor shuffled | Domain sets and key slices | 100% hits on insertion & resolution; 50% overlap on intersections | None | direct byte slice reading via `resolve()` | timed inner loop over operations (allocations and setup outside); glibc heap trimming disabled for the process so a batch's freed result sets are not returned to the OS and re-faulted inside the window (#701) | symmetric key sequences across DomainSet and ExpanseSet | Criterion estimate | **PASS** `[verified: CODE READ]`: Interned domain posting-list algebra and ingestion. |
| [`crates/expanse/benches/large_values.rs`](../crates/expanse/benches/large_values.rs) | 10k, 14k, 50k, 262k | generator draw order — the population is inserted as drawn, neither sorted nor shuffled, except the cold-DRAM predicate-scan sweep, which inserts shuffled on purpose so an ordered key scan touches arena offsets out of order and the prefetcher cannot hide the DRAM latency | Full scan | Selective $\sigma$ | Uniform meta filter | `view.len()` only in `bench_inline_vs_heap` (L80) & `selectivity_sweep` (L144); fixed in `cold_dram_large` | **LEAKY DROP**: `bench_inline_vs_heap` drops map inside `b.iter` (L43, L58) | Symmetric | Criterion estimate | ✅ **RESOLVED in #470 — was DEFECT (Class 4, 6)** `[verified: CODE READ]`: Retains uncorrected `selectivity_sweep` & `inline_vs_heap` beside corrected `cold_dram_large`. |
| [`crates/expanse/benches/patricia_insert.rs`](../crates/expanse/benches/patricia_insert.rs) | 10k to 1M | both — generator draw order and a Fisher–Yates permutation under `PROBE_SHUFFLE_SEED`, timed as separate arms in the same rounds | Every unique key inserted once per repetition into a fresh structure; repetitions calibrated to `MIN_WINDOW` | N/A (all inserts are new keys) | None | `black_box` of each insert's previous-value result | Insert loops only; each empty map is constructed before its window and dropped after it; one discarded warm-up pass per arm | Identical keys, values and orders; arm order rotates per round | Median per arm + geometric-mean paired ratios (Expanse/twin per order, generator/shuffled per arm) with BCa 95% CI on per-round log ratios | **PENDING** `[unmeasured]`: no committed run yet. |
| [`crates/expanse/benches/patricia_lookup_hit.rs`](../crates/expanse/benches/patricia_lookup_hit.rs) | 10k to 1M | both — generator draw order (ascending on `sequential` and `sparse_stride`) and a Fisher–Yates permutation under `PROBE_SHUFFLE_SEED`; one row per order | Every present key once per repetition, shuffled; repetitions calibrated so each timed pass is at least `MIN_WINDOW` | 100% | None | `black_box` of the returned value | Probe passes only; builds, validation and key encoding outside the window; one discarded warm-up pass per arm | Identical keys, values, probe order and build order; arms built separately; arm order rotates per round | Median per arm + geometric-mean Expanse/twin ratio with BCa 95% CI on per-round log ratios | **PENDING** `[unmeasured]`: no committed run yet. |
| [`crates/expanse/benches/patricia_lookup_miss.rs`](../crates/expanse/benches/patricia_lookup_miss.rs) | about n keys: a random half of the distinct keys of a 2n generator draw, n from 10k to 1M | both — generator draw order of the kept half and a Fisher–Yates permutation under `PROBE_SHUFFLE_SEED`; one row per order | Half the population (random) + as many held-out keys, shuffled; repetitions calibrated to `MIN_WINDOW` | 50% hit / 50% miss | Held-out random half of the same generator draw (`split_half`), so misses interleave the population | `black_box` of the returned value or 0 | Probe passes only; builds, validation and key encoding outside the window; one discarded warm-up pass per arm | Identical keys, values, probe order and build order; arms built separately; arm order rotates per round | Median per arm + geometric-mean Expanse/twin ratio with BCa 95% CI on per-round log ratios | **PENDING** `[unmeasured]`: no committed run yet. |
| [`crates/expanse/benches/patricia_memory.rs`](../crates/expanse/benches/patricia_memory.rs) | 1k to 1M | both — `u64`: generator order and a Fisher–Yates permutation under `PROBE_SHUFFLE_SEED`; strings: generator (random ids) and sorted; per-order counts on every row | N/A (memory) | N/A | None | None; counters read from the allocator hook | Build loop only; each structure dropped before the next is built | Identical key sets and values, one allocator hook for all arms; every arm owns its key bytes | Exact deterministic byte counts (requested and usable) | **PENDING** `[unmeasured]`: no committed run yet. |
| [`crates/expanse/benches/patricia_scan.rs`](../crates/expanse/benches/patricia_scan.rs) | 10k to 1M | both — `u64`: generator order and a Fisher–Yates permutation; strings: generator (random ids) and sorted; one row per order | Full traversal once per repetition; 64 fixed prefixes per repetition; repetitions calibrated to `MIN_WINDOW` | N/A (scans) | None | Every visited value summed; the sum reaches `black_box` | Scan passes only; builds and validation outside the window; one discarded warm-up pass per arm | Identical keys, values and build order; arms built separately; arm order rotates per round; the two twins without a borrowing prefix read pay an owned key per entry (disclosed); prefix cells add `expanse_unbounded`, the earlier Expanse walk, on its own map | Median per arm + geometric-mean Expanse/twin ratio with BCa 95% CI on per-round log ratios | **PENDING** `[unmeasured]`: no committed run yet. |
| [`crates/expanse/benches/patricia_string.rs`](../crates/expanse/benches/patricia_string.rs) | 10k to 1M, at each of four prefix lengths | both — generator order (random ids) and sorted byte order; one row per order | Half the population (random) + as many absent keys, shuffled; repetitions calibrated to `MIN_WINDOW` | 50% hit / 50% miss | Same generator, independent seed, rejected on membership (`gen_path_misses`) | `black_box` of the returned value or 0 | Probe passes only; builds, validation, NUL checks and probe assembly outside the window; one discarded warm-up pass per arm | Identical keys, values, probe order and build order; arms built separately; arm order rotates per round | Median per arm + geometric-mean Expanse/twin ratio with BCa 95% CI on per-round log ratios | **PENDING** `[unmeasured]`: no committed run yet. |
| [`crates/expanse/benches/reclaim_stall.rs`](../crates/expanse/benches/reclaim_stall.rs) | 200,000 or 3,600,000 live keys (`--live`); in `full` mode, as many distinct keys as the 1 GiB arena admits | generator — the prefill inserts keys `0..L` in order; overwrites and reads draw keys uniformly from them with a per-thread XorShift64, each thread seeded through SplitMix64's finaliser so no two threads share a stream (checked at startup) | `overwrite`: 2.2 append cycles of overwrites split across the writers; `full`: fresh keys for `--seconds`; readers read live keys throughout | reads 100 % (every read key is live) | N/A | reads take a pinned zero-copy view and consume its length | `Instant::now()` around each insert and each read, uncalibrated; the prefill and fill are outside every histogram | N/A — one map per process; the two maps are compared only on their own predictions (§29.3) | HdrHistogram (3 significant figures) per operation kind per process, plus the 8 largest insert latencies (with `--noncompact-top 1`, also the 8 largest of the inserts that ran no compaction) and a counting allocator's peak heap; the driver runs 5 rounds per cell as separate processes and computes BCa intervals over rounds | **PRE-REGISTERED** — METHODOLOGY §29; read by the driver |
| [`crates/expanse/benches/search_boolean.rs`](../crates/expanse/benches/search_boolean.rs) | Synthetic postings | sorted ascending — a posting list is an ordered docID set by definition (`search_common` sorts and dedups), so no second order exists to measure | Postings sets | Intersection | N/A | `black_box(result)` | Clean | Symmetric (Roaring vs Expanse) | Raw ms (no CI) | **PASS** `[verified: CODE READ]`: Boolean index evaluation. |
| [`crates/expanse/benches/search_instructions.rs`](../crates/expanse/benches/search_instructions.rs) | 1k, 10k, 100k | sorted ascending — a posting list is an ordered docID set by definition (`search_common` sorts and dedups), so no second order exists to measure | Postings pairs | Intersection | N/A | `black_box(count)` | Clean (setup in setup) | Symmetric | iai Callgrind exact counts | **PASS** `[verified: CODE READ]`: Deterministic boolean instructions. |
| [`crates/expanse/benches/search_memory.rs`](../crates/expanse/benches/search_memory.rs) | Synthetic postings | sorted ascending — a posting list is an ordered docID set by definition (`search_common` sorts and dedups), so no second order exists to measure | N/A (Memory) | N/A | N/A | Live bytes tracked | Clean `GlobalAlloc` hook | Symmetric | Exact byte count | **PASS** `[verified: CODE READ]`: Memory census. |
| [`crates/expanse/benches/search_wand.rs`](../crates/expanse/benches/search_wand.rs) | 100k postings | sorted ascending — a posting list is an ordered docID set by definition (`search_common` sorts and dedups), so no second order exists to measure | Monotonic targets | Skip scan | N/A | `black_box(skipscan)` | Clean | Symmetric (Roaring vs Expanse) | Throughput Mops/s | **PASS** `[verified: CODE READ]`: WAND skip-scan comparison. |
| [`crates/expanse/benches/strmap_poll_stall.rs`](../crates/expanse/benches/strmap_poll_stall.rs) | `--keys` prefilled keys, 2,000,000 or 20,000,000 (METHODOLOGY §44.3), plus the fresh keys the writers insert during the window (`--workload growth`), or held at `--keys` by one removal per insert (`--workload churn`, METHODOLOGY §47); `len()` is recorded before and after the window | generator — the prefill inserts keys in draw order: `routes` key `i` for `i` in `0..N`, `short` the file's XorShift stream with repeats skipped; writers insert fresh keys in their own draw order; under `--workload churn` keys are indexed, the prefill inserts indices `0..N` in order and writer `w` inserts index `N + w + k × W` and removes index `w + k × W` | writers: fresh keys for `--seconds`, each inserted once (reuse 1.0); `routes` writer `w` takes indices `N + w + k × W`, `short` writer `w` draws from its own XorShift stream; under `--workload churn` each insert is followed by the removal of the oldest key of the writer's residue class; the poller makes one reading per `--period-ms` | inserts 0 % — every insert is of a key absent at draw time; a draw already present (`contains_key`) is rejected before the timed insert and counted, and an insert that finds its key present anyway (two writers drew it) is counted as an overwrite; churn removals 100 % — each removes a key present by construction, and a removal that finds none is counted | fresh keys drawn from the population's generator and rejected on membership (`contains_key`), outside the timed call (AGENTS.md §8.6) | the insert's previous value is consumed (overwrite count); each reading's returned value is recorded | `Instant::now()` around each insert, each churn removal (recorded apart from the inserts) and each reading, uncalibrated; the prefill, key generation and membership check are outside it | the three arms run the same prefill, writers, placement and window; they differ only in the poller, and `len` is the poller-presence control for `mem_used` | HdrHistogram (3 significant figures) of insert latencies, the 8 largest insert latencies, every reading's offset, duration and value; the driver runs 5 rounds per (cell, arm) as separate processes and computes BCa intervals over rounds | **PRE-REGISTERED** — METHODOLOGY §44 (S1, M1) and §47 (G-stall); read by the driver |
| [`crates/expanse/benches/ycsb.rs`](../crates/expanse/benches/ycsb.rs) | 100k by default; 1M and 10M opt-in through `YCSB_POPULATIONS`, recorded in every bench id and result row | both — every cell is built once sorted ascending and once Fisher–Yates shuffled from the suite PRNG, the order recorded in every bench id and result row; the operation stream is generated from the canonical draw order and is identical across the two | 20,000 ops per criterion iteration; 200,000 ops per cell in the rounds/latency report (`YCSB_OPS` overrides); one deterministic stream per workload, reused across engines, orders and rounds | 100% on reads — every read targets a present key, Zipfian θ = 0.99 over the canonical draw order (workload D: Zipfian over recency, in-run inserts first) | n/a — no miss probes; every read key is drawn from the population or from the stream's own earlier inserts | blob arms read byte 0 of the 128 B payload on every read and scanned record; the `ExpanseMap` arm holds `u64` values and has no payload to dereference | Op loop only. Criterion routines return the structure so its drop is outside the timed region; the report builds and drops outside the runner's timer. Latency percentiles are window means (64 ops per `Instant` pair), never a per-op bracket | One op stream for every arm; key-parity scan predicate (selectivity identical by construction); a per-cell work checksum (`consumed`) asserted equal across arms | Criterion for local iteration; published cells come from per-round samples with BCa 95% intervals and paired per-round ratios (`scripts/ycsb_bench.py`) | **PASS** `[verified: RUN (21a382f3, the reference host)]`: 8-round bare-metal measurements across 100k, 1M, 10M populations, sorted and shuffled orders, with BCa 95% intervals, paired per-round ratios, and 64-op window-mean latencies (refuting 38 µs tail); runs 35419627251 and 35419631571. |
| [`crates/expanse/benches/ycsb_dense.rs`](../crates/expanse/benches/ycsb_dense.rs) | 100k by default; 1M and 10M opt-in through `YCSB_POPULATIONS`, recorded in every bench id and result row | both — every cell is built once sorted ascending and once Fisher–Yates shuffled from the suite PRNG, the order recorded in every bench id and result row; the operation stream is generated from the canonical draw order and is identical across the two | 20,000 ops per criterion iteration; 200,000 ops per cell in the rounds/latency report (`YCSB_OPS` overrides); one deterministic stream per workload, reused across engines, orders and rounds | 100% on reads — every read targets a present key, Zipfian θ = 0.99 over the canonical draw order (workload D: Zipfian over recency, in-run inserts first) | n/a — no miss probes; every read key is drawn from the population or from the stream's own earlier inserts | blob arms read byte 0 of the 128 B payload on every read and scanned record; the `ExpanseMap` arm holds `u64` values and has no payload to dereference | Op loop only. Criterion routines return the structure so its drop is outside the timed region; the report builds and drops outside the runner's timer. Latency percentiles are window means (64 ops per `Instant` pair), never a per-op bracket | One op stream for every arm; key-parity scan predicate (every other key of a dense run, identical across arms); a per-cell work checksum (`consumed`) asserted equal across arms | Criterion for local iteration; published cells come from per-round samples with BCa 95% intervals and paired per-round ratios (`scripts/ycsb_bench.py`) | **PASS** `[verified: RUN (21a382f3, the reference host)]`: dense clustered key shape confirms range scan inversion on dense keys: at 1M sorted ExpanseBlobMap leads BTreeMap 1.027x [1.026, 1.029] and at 10M sorted 1.157x [1.155, 1.158]; runs 35419627251 and 35419631571. |
| [`crates/expanse/benches/zset_memory.rs`](../crates/expanse/benches/zset_memory.rs) | 10k, 100k | shuffled — `zset_common::shuffled_members` builds through a Fisher-Yates permutation so neither engine sees a favourable monotonic build | N/A (Memory) | N/A | N/A | Live bytes tracked | Clean `GlobalAlloc` hook | Symmetric (SkipList vs Expanse) | Exact byte count | **PASS** `[verified: CODE READ]`: Memory census. |
| [`crates/expanse/benches/zset_range.rs`](../crates/expanse/benches/zset_range.rs) | 10k, 100k | shuffled — `zset_common::shuffled_members` builds through a Fisher-Yates permutation so neither engine sees a favourable monotonic build | Range windows | Range scan | Bounded score window | `black_box((m, sc))` | Clean | Symmetric | Median reduction | **PASS** `[verified: CODE READ]`: Range scan benchmark. |
| [`crates/expanse/benches/zset_rank.rs`](../crates/expanse/benches/zset_rank.rs) | 10k, 100k | shuffled — `zset_common::shuffled_members` builds through a Fisher-Yates permutation so neither engine sees a favourable monotonic build | Rank queries | Rank queries | Bounded score window | `black_box(acc)` | Clean | Symmetric | Median reduction | **PASS** `[verified: CODE READ]`: Rank query benchmark. |
| [`crates/expanse/benches/zset_zadd.rs`](../crates/expanse/benches/zset_zadd.rs) | 10k, 100k | shuffled — `zset_common::shuffled_members` builds through a Fisher-Yates permutation so neither engine sees a favourable monotonic build | Ops stream | Churn | Bounded score stream | `black_box(len)` | Clean | Symmetric | Median reduction | **PASS** `[verified: CODE READ]`: ZADD churn benchmark. |

---

### Group 5: Standalone Examples & Profile Drivers (`crates/expanse/examples/`)

| File | Population ($N$) | Insertion Order | Probes & Reuse | Hit Rate | Miss Gen Method | Value Dereference | Measured Region | Arm Symmetry | Statistics | Verdict & Notes |
|---|---|---|---|---|---|---|---|---|---|---|
| [`crates/expanse/benches/avx512_bitmap.rs`](../crates/expanse/benches/avx512_bitmap.rs) | 256 to 4,194,304 bitmap pairs (16 KiB to 256 MiB) | n/a — bitmap pairs are filled by index and no keyed population is built; the pointer-chase permutation is a traversal order, not an insertion order | Whole buffer traversed per iteration; buffer reused across arms | N/A (cardinality kernel, every pair is visited) | N/A | Every `count_and` result accumulated and `black_box`ed | Clean — buffers and permutation built in setup, outside `iter` | All four arms read the identical buffers in the identical order, with unaligned loads and an accumulator reduced once outside the loop; `scalar_popcnt` is the production-configuration baseline the vector arms are rated against | Criterion sampling; BCa 95% intervals via `scripts/bench_baseline.py --harvest` | **REPORT-ONLY** `[verified: RUN (Zen 5 AVX-512 host)]`: ceiling probe; gates nothing. |
| [`crates/expanse/benches/leaf_layout_timing.rs`](../crates/expanse/benches/leaf_layout_timing.rs) | 10^7 keys per arm (the census's `orders` and uniform `composite`, text or 7-bit ids against aligned base-32) | both — `sorted` (the key file's order) or `shuffled` (a Fisher–Yates permutation from the suite PRNG, the same for every arm and round) | per thread `--ops` probes (default 2,000,000) of a pre-generated index stream; 16 threads | 100% in the hit phase, 0% in the miss phase | drawn from each shape's own generator and absent by construction (`dump_keys` in `leaf_layout_census.rs`): `orders` a tenant and an id rejected when present, `composite` a name's ids continued past its population (§8.6) | every lookup's value is summed into a `black_box` sink | Clean: the key file read, the shuffle and the probe streams are generated before each timed region; teardown follows the last one | every arm runs the same code on its own key file; the probe stream is a Zipfian (θ = 0.99) rank over a fixed permutation of the arm's keys, with the same seeds | per-process means; the driver pairs arms by round and reports BCa 95% intervals of the ratios, with an A/A control | **PENDING**: W3 instrument for #1257; results in docs/ARCHITECTURE.md §3.6 once two runs agree. |
| [`crates/expanse/examples/allocator_overhead.rs`](../crates/expanse/examples/allocator_overhead.rs) | N keys per shape (default 1,000,000; first argument) | generator draw order — each key is inserted as drawn, neither sorted nor shuffled | N/A (Memory) | N/A | N/A | `mem_used()` accounting beside allocator-reported usable bytes and RSS | Clean: keys generated into a reused buffer, one tree live at a time | One `ExpanseMap` or `ExpanseStrMap` per shape, 8-byte values | Exact byte counts; RSS is a single reading per shape | Diagnostic census; no gate. |
| [`crates/expanse/examples/avx512_probe.rs`](../crates/expanse/examples/avx512_probe.rs) | 1 probe | n/a — a CPUID query and one instruction; no population | Single CPUID query, optional single instruction | N/A | N/A | CPUID probe | Clean — untimed | Diagnostic check | Boolean status | **PASS** `[verified: RUN (Zen 5 AVX-512 host, native and under Callgrind)]`: CPUID masking and SIGILL both reproduced. |
| [`crates/expanse/examples/bench_lookup_compare.rs`](../crates/expanse/examples/bench_lookup_compare.rs) | 10k, 100k, 500k, 1M | generator draw order — the population is inserted as drawn, neither sorted nor shuffled; the shuffle in this file is applied to the probe stream, not to the build | $\min(N, 1\text{M})$, sampled with replacement | 50% hit / 50% miss | **DEGENERATE XOR**: `hit_k ^ (1<<63) ^ 0x5A5A_...` (L249) | Dereferences `*pval` for JudyL; `black_box(v)` for others | Clean (Instant outside build/drop) | **ASYMMETRIC**: `dlsym` function pointer for JudyL vs static Rust inlining | Raw medians (no BCa CI) | ✅ **RESOLVED in #470 — was DEFECT (Class 3, 5, 7)** `[verified: CODE READ]`: Source of `bench_report.py` table; degenerate XOR misses, dynamic fn ptr dispatch bias, no BCa CIs. |
| [`crates/expanse/examples/bytes_per_key.rs`](../crates/expanse/examples/bytes_per_key.rs) | 1k to 1M census; the `random` gate also samples 2M; 131,072 (2^17) keys per cell on the short-payload blob arms; the small-array rows (#1666) build `SMALL_ARRAYS` (1,000) maps of 1 and of 20 distinct keys uniform on `[0, 500)` | generator draw order — the population is inserted as drawn, neither sorted nor shuffled | N/A (Memory) | N/A | N/A | `mem_used()` accounting | Clean | Pure 64-bit census; the short-payload blob arms differ only in `hot_meta` (0 against non-zero), with the same keys and payloads | Exact byte count | **PASS** `[verified: RUN (6c63826a)]`: Deterministic memory density census. |
| [`crates/expanse/examples/bytes_per_key_32.rs`](../crates/expanse/examples/bytes_per_key_32.rs) | 10k; 5k on the uniform-random arm; 4,096 keys per cell on the short-payload blob arms | generator draw order — the population is inserted as drawn, neither sorted nor shuffled | N/A (Memory) | N/A | N/A (no probes; the uniform-random arm rejects duplicates on insert) | `mem_used()` accounting; requested heap bytes from a counting allocator on the blob arms, which have no `mem_used()` | Clean | Pure 32-bit census; the short-payload blob arms differ only in `hot_meta` (0 against non-zero), with the same keys and payloads | Exact byte count | **PASS** `[verified: RUN (4733dca5)]`: Deterministic 32-bit memory census. The uniform-random arm is the measured source of the sparse constant in `scripts/embedded_envelope.py`. |
| [`crates/expanse/examples/concurrent_scaling.rs`](../crates/expanse/examples/concurrent_scaling.rs) | 1M | generator draw order — the population is inserted as drawn, neither sorted nor shuffled | Continuous stream in 500ms window | ~50% | Bounded keyspace | `black_box(sink)` | Clean | Symmetric across thread counts | Throughput ops/sec | **PASS** `[verified: CODE READ]`: Multi-threaded scaling driver. |
| [`crates/expanse/examples/descent_visits.rs`](../crates/expanse/examples/descent_visits.rs) | 8 arms: `map_get` × {`sequential`, `random`, `clustered`, `dense_leaf`, `linear_leaf`, `sm_10k`, `sm_1m`} and `set_contains/random`; 50,000 keys per distribution as in `instructions.rs`; `sm_10k` / `sm_1m` keep the distinct keys of 10,000 / 1,000,000 draws | generator — `instructions.rs`'s build order | the arm's own probe list: 50,000 shuffled present keys, or for `sm_*` the draws again in order then as many fresh draws | 100%; `sm_*` 50% | `sm_*`: fresh draws from the `(x, y)` generator rejected on membership, as in `instructions.rs` | every probe's value or membership is compared with the walker's | n/a — counts, no timing | n/a — one engine; the walker is a cross-check, not a competitor | exact deterministic counts (means per probe, hit and miss split) | **PENDING**: diagnostic for #1249; not a gate and not citable until compared with reference-host wall clock |
| [`crates/expanse/examples/fallback_maturity.rs`](../crates/expanse/examples/fallback_maturity.rs) | 0 / 10k / 100k / 1M prefill x 63- and 64-bit keyspace, 50k measured inserts per cell | generator draw order — the population is inserted as drawn, neither sorted nor shuffled | none — insert-only, each key drawn once | n/a — no read probes | n/a — measured keys are the tail of the same single draw, so they are disjoint from the prefill by construction rather than by rejection | n/a — counter census, no payload read | counter delta around the measured inserts; prefill and teardown are outside it | map and set share one generator and seed, and are swept over the same keyspace widths | exact deterministic event counters; no interval (§8.4) | **PASS** `[verified: CODE READ]`: deterministic attribution census. |
| [`crates/expanse/examples/keyspace_density.rs`](../crates/expanse/examples/keyspace_density.rs) | 100k to 2.6M at 64 bits; 100k to 2M at 63 and 62 bits (plus exact-λ 27/40/58 cells); 2M at 58, 57 and 55 bits and 1.2M to 2.7M at 56 bits | generator draw order — the population is inserted as drawn, neither sorted nor shuffled | N/A (Memory) | N/A | N/A | `mem_used()` accounting | Clean | Same PRNG and seed at every width; the width is the only variable | Exact byte count | **PASS** `[verified: RUN (fcca1c0d)]`: Deterministic density sweep; reproduces the §9.4 sweep of the HOT suite. |
| [`crates/expanse/examples/leaf_layout_census.rs`](../crates/expanse/examples/leaf_layout_census.rs) | 10^6 per synthetic shape; the #1257 string case also at 10^7 (`--quick`: 10^5); each SOSD dataset whole (`--sosd`); the downstream `orders` and `composite` (uniform and skewed) cells at 10^7 (`--downstream`); both composite distributions under each id encoding, and `orders` as text and transcoded to base 32, at 10^7 (`--encodings`) | generator — each shape is inserted in its generator's order, stated per shape in the JSON; SOSD files in file order, which is sorted; the downstream and `--encodings` cells sorted, and shuffled by a Fisher–Yates permutation from the suite PRNG | N/A (Memory) | N/A | N/A | `mem_used()` accounting | Clean | One engine build; candidate layouts are priced from its census by the model, not built | Exact byte count | **PENDING**: census instrument for #1257; no layout verdict rests on it alone. |
| [`crates/expanse/examples/lookup_profile.rs`](../crates/expanse/examples/lookup_profile.rs) | 1M | generator draw order — the population is inserted as drawn, neither sorted nor shuffled; the shuffle in this file is applied to the probe stream, not to the build | 1M (shuffled), reuse 1.0 | 100% | None | Accumulates checksum | Clean | Internal attribution only | Diagnostic checksum | **PASS** `[verified: CODE READ]`: Sampling profiler attribution harness. |
| [`crates/expanse/examples/occ_stats_probe.rs`](../crates/expanse/examples/occ_stats_probe.rs) | 1M | generator draw order — the population is inserted as drawn, neither sorted nor shuffled | Continuous stream | ~50% | Bounded keyspace | Counted atomic stats | Clean | Protocol event counts | Exact event counters | **PASS** `[verified: CODE READ]`: Deterministic event counter probe. |
| [`crates/expanse/examples/perf_point_lookup.rs`](../crates/expanse/examples/perf_point_lookup.rs) | 1M (configurable via `EXPANSE_PERF_POP`); the string arms draw the suites' `short` (mean 12.0 B) and `counter` (12 B) shapes | both — the lookup arms insert in generator draw order (the shuffle in this file is applied to the probe stream, not to the build); the prefix-scan arms insert in generator order (`strmap_prefix_scan`) or sorted (`strmap_prefix_scan_sorted`) | 1M distinct per pass, reuse 1.0 | 100% default (configurable via `EXPANSE_PERF_HIT_PCT`) | Independent PRNG + membership rejection; the string arms continue the shape's own generator past the population and reject on membership (§8.6) | `sink ^= *pval`; the string and set arms add rather than XOR, since values `0..pop` XOR back to zero over a full pass and the sink would stop seeing its own loop | Phase differencing (`probe - build`) | Twin to Callgrind `core_instructions`; `hashmap_get` / `hashset_contains` are the `core_compare` hash competitors, with std's SipHash-1-3 under fixed keys in place of `RandomState` | `perf stat` hardware counters | **PASS** `[verified: RUN (reference host, results/baseline_perf_counters.json)]`: Gold standard hardware counter reference. |
| [`crates/expanse/examples/popcnt_probe.rs`](../crates/expanse/examples/popcnt_probe.rs) | 1 probe | n/a — a single instruction; no population | Single instruction | N/A | N/A | CPUID probe | Clean | Diagnostic check | Boolean status | **PASS** `[verified: RUN (CI instruction-counts)]`: CPUID popcnt verification. |
| [`crates/expanse/examples/probe_visits.rs`](../crates/expanse/examples/probe_visits.rs) | 50,000 keys per distribution (`sequential`, `random`, `clustered`, `dense_leaf`, `linear_leaf`) matching `instructions.rs` | generator — keys generated and inserted in deterministic generator order | 50,000 probes per distribution, 100% of inserted population probed | 100% hits | N/A | walker validates value match against `get(k)` | Clean | Diagnostic walker mirroring `get` traversal | Exact deterministic load counts (mean, min, max, depth histogram) | **PENDING**: diagnostic instrument for #1249; NOT a performance gate and not citable until compared with reference-host wall clock. |
| [`crates/expanse/examples/remove_retention.rs`](../crates/expanse/examples/remove_retention.rs) | N = 3.2M removed to M = 1M at the headline cell (random @64, λ 48.8 → 15.3 keys per 2-byte expanse); random @64 also at 2M → 1M (λ 30.5 → 15.3), 4M → 1M (λ 61.0 → 15.3), 3.2M → 2M, 3.2M → 320k and 1M → 312.5k; random @62 and @56, sequential, sparse and clustered at 3.2M → 1M; the `model_pins` shapes hold at most 433 keys | generator — the population is inserted in draw order; removal order is the declared per-cell variable (`shuffled`, `sorted`, `range`) | N/A (Memory) | N/A — every removal hits a present key | N/A | `mem_used()` / `mem_held()` accounting, `ExpanseStats::node_bytes` per form, `NodeAlloc::census` per slab class (with the allocator's live and total allocation counts), requested heap bytes from a counting global allocator | Clean: readings taken after the build, after the removals, after `shrink_to_fit()`, on a separate fresh build, on the rebuilt tree after `clone()` and after the drained tree is dropped, and on a second drained tree after `compact()`; each heap peak spans exactly the `clone()` or `compact()` call | The drained tree, the fresh build, the rebuilt tree and the compacted tree hold the identical key set (asserted); `shuffled` and `sorted` remove the identical set | Exact byte and page counts; no interval (deterministic accounting) | Diagnostic census; the Step 0a gate reads the headline cell (`docs/benchmarks/remove_retention/METHODOLOGY.md`). |
| [`crates/expanse/examples/strmap_drain_retention.rs`](../crates/expanse/examples/strmap_drain_retention.rs) | G × R keys (default G = 1,000, R = 1,000) | sorted — groups ascending, keys ascending within a group | N/A (Memory) | N/A | N/A | `mem_used()` / `mem_held()` beside counted live heap bytes, `mallinfo2` and RSS | Clean: one variant per process; readings after `malloc_trim(0)` | Same keys, values and order in every variant; only the second map and the scan buffers differ | Exact byte counts; RSS is a single reading per point | Diagnostic census; no gate. |
| [`crates/expanse/examples/value_compression_eval.rs`](../crates/expanse/examples/value_compression_eval.rs) | 100k per dataset | generator draw order — the population is inserted as drawn, neither sorted nor shuffled; datasets are consumed in file order | 100k samples per shape | 100% | N/A (Evaluation census) | Codec round-trip verification | Offline codec census | Symmetric comparison across datasets | Exact count and promotion ratio | **PASS** `[verified: RUN (Phase 0)]`: Empirical evaluation of value compression crossover. |
| [`crates/expanse/examples/writer_scaling.rs`](../crates/expanse/examples/writer_scaling.rs) | prefill 2^20 keys (1M), plus 2^20 fresh keys inserted concurrently by W writers; reader mode (map, and the set's ordered-reader cells over its 63-bit draws) adds 256 hotspot keys, one at offset 1 of every terminal byte of a 2^16-wide expanse, to every cell's prefill, and a hotspot cell's writers insert that expanse's other 65,280 keys instead of the 2^20 fresh keys; readers-only mode (set, str) prefills the arm's 2^20-key writer-sweep prefill and inserts nothing; a `one_top_byte` cell (#1144) prefills 2^20 keys under one top byte and inserts 2^20 fresh keys of that shape, with no hotspot keys. Band mode (#1208) holds one branch of 193 (duty 1) or 194 + band-span (duty 0) one-key digits under one top byte and inserts nothing it does not remove. Writer mode's `bytes` arm uses the `str` arm's `short` keys under a fixed-key SipHash hasher; its `blob` arm uses the map arm's 64-bit keys with a 32-byte key-derived arena payload and non-zero 24-bit metadata; the blob and bytes overwrite cells prefill the same 2^20 keys and perform 2^20 overwrites of them, inserting no fresh key | sorted — prefill ascending (reader mode: the sorted union with the hotspot keys), matching expanse-hot-bench; fresh stream in generator draw order; hotspot fresh keys Fisher–Yates shuffled; blob overwrite targets in per-writer stream draw order over a Fisher–Yates rank table; band mode prefills its digits ascending and the owner removes them descending and reinserts them ascending | writer mode: none (R = 0), insert-only; the blob overwrite cell re-targets prefilled keys, uniformly or Zipfian θ = 0.99 over the rank table, each writer on its own stream. Reader mode: R readers, each cycling its own Fisher–Yates permutation of the present uniform prefill (`uniform`) or of the 255 hotspot keys above the expanse's first terminal byte (`hotspot`); `get` or `prev_before` on a reader handle, or `prev_before` or `count_below` under `with_locked`, over the identical stream (the set's ordered-reader cells: `prev_before` on a `SetReader` handle or under `with_locked`); a `one_top_byte` cell's readers cycle permutations of its own prefill; a `count_locked` cell may run with R = 0 as its writers-only control. Readers-only mode (set, str): R readers, each walking its own Fisher–Yates permutation of the prefill once, `contains` or `get` on a reader handle. Band mode: one owner writer cycles its band (or twin) digits `--cycles` times, W − 1 writers overwrite fixed-digit values and R readers `get` fixed-digit keys, each in its own Fisher–Yates order, cycled until the owner joins | writer mode: n/a. Reader mode: 100% — every probe is a present key; a hotspot `prev_before` fails in its own terminal byte and answers from the sibling below, until a writer inserts that byte's offset-0 key. Readers-only mode: 100%. Band mode: 100% — owner removals and overwrites target present keys, owner insertions absent ones, readers fixed keys; every answer is checked | same-generator rejection sampling against prefill; reader probes draw no misses | map arms check stored values against key-derived expectation; the blob arm checks payload bytes and metadata, and its overwrite cell that each read-back key holds its prefill or exactly one overwrite that targeted it; reader results fold key and value into a `black_box` accumulator | writer mode: barrier release to last-writer join; the blob overwrite cell's prefill, Zipfian table, rank draws and read-back check are outside. Reader mode: barrier release to the last writer join (writers) and to the last reader join (readers); with W ≥ 1 readers stop once the writers have joined, with W = 0 each makes 2^20 probes; prefill, workload generation, reader registration, answer checks and teardown outside (on the set also the shape assertion before the window and the node counts read after it); every reader-mode throughput row also records each reader's own loop time. Band mode: barrier release to the owner's join; prefill, node-form checks, answer checks and teardown outside | symmetric across thread counts; W in {1, 2, 4, 8} on physical P-cores; reader mode: `prev` and `prev_locked` run the same per-reader probe stream over the same tree, on the map and on the set, interleaved within each round by the driver; readers-only mode: the map (reader mode W = 0 `get`), set and str arms at R in {1, 2, 4, 8}, the R cells of each arm interleaved within each round by the driver; band mode: duty 1 and its duty-0 twin at the same owner operation count, both builds, interleaved within each round by the driver | throughput ops/sec emitted raw, paired bootstrap BCa 95% CI for C(N); lock fallbacks and their six causes (partition-checked per row) from the occ-stats counters pass; reader mode: reader Mops/s with a BCa 95% CI per cell, the P12.5 per-round paired `prev` / `prev_locked` ratio with a BCa 95% CI, the #1144 per-round paired writer Mops/s with and without a counting reader with a BCa 95% CI, and P12.4's summed `read_fallbacks ÷ read_ops` from the counters pass; readers-only mode: reader Mops/s with a BCa 95% CI per (arm, R), S(R) = T(R) / T(1) paired within each round with a BCa 95% CI, slowest-over-mean reader loop time per round, and summed read counters; band mode: the per-round paired band excess per crossing `(t_band - t_twin) / crossings` and `t_band / t_twin` with BCa 95% CIs, and DemoteU / Upgrade per owner cycle from the counters pass | pending measurement |
| [`crates/expanse/examples/ycsb_concurrent.rs`](../crates/expanse/examples/ycsb_concurrent.rs) | prefill 2^20 keys (1,048,576 keys) drawn from XorShift64 over the full 64-bit space, distinct, present before the window opens; A-dram and C-dram prefill 2^24 keys (16,777,216 keys); quick runs prefill 4,096 keys | sorted — prefill ascending in every arm, matching expanse-hot-bench and writer_scaling convention | T concurrent worker threads executing the family mix across pre-generated operation streams; point lookups and updates/inserts/RMW | 100% — every point read names a present key, and the harness counts misses and reports a cell with any as void; miss_gen_method is n/a | n/a | every read folds its value into a per-thread accumulator passed to black_box after the window; every write's return value is folded likewise (the previous value for a map insert and for fetch_add; a value-cell store returns nothing and folds 0); the post-window oracle checks every population key against the per-thread last writes, the per-key RMW counts and the final count | barrier release to join of last thread, with each thread's own loop timed between two instants taken before anything it owns can drop; prefill, stream generation, Zipfian tables, reader-handle registration and deregistration, stream deallocation, post-run checks and teardown outside | symmetric across arms and thread counts T in {1, 2, 4, 8} (and extra load points T in {3, 6} for olc and mutex on families A and B); one generic operation loop serves every arm | throughput total M ops/s emitted raw, paired bootstrap BCa 95% CI across interleaved Williams rounds; lock fallbacks and their causes, lock restarts, read-validation failures and stripe contended acquisitions from the occ-stats build, which emits no timing | pending measurement |

---

### Group 6: WebAssembly Instruments (`crates/expanse-wasm-fuel/`, `crates/expanse-wasm/tests/`)

| File | Population ($N$) | Insertion Order | Probes & Reuse | Hit Rate | Miss Gen Method | Value Dereference | Measured Region | Arm Symmetry | Statistics | Verdict & Notes |
|---|---|---|---|---|---|---|---|---|---|---|
| [`crates/expanse-wasm-fuel/src/lib.rs`](../crates/expanse-wasm-fuel/src/lib.rs) | 10,000 keys per arm (the driver's default); `sequential` is 0..N, `clustered` is runs of 8 keys 4,096 apart, `random` is XorShift64 seed `0x0DDB_1A5E_5EED_0001` truncated to the key width, duplicates dropped | generator draw order — the population is inserted as drawn, neither sorted nor shuffled; the sorted copy in this file computes the range windows and is not the build | 10,000 probes per arm in a seeded Fisher-Yates order, each once; reuse 1.0; `iterate` walks every key once; `range` is 100 windows that together cover the key space once | `insert` and `remove`: 100%, every key exactly once; `get` and `contains`: 50% hit / 50% miss | misses are drawn from the same XorShift64 stream after the population and rejected on membership; never a transform of a present key | every value, key and count the loop produces is XORed or added into the `u64` the export returns | fuel of phase 1 minus fuel of phase 0, exact integers; the build and the probe selection are in both phases and cancel; the tree is leaked, never dropped, in both phases, so no teardown is metered | identical key stream, probe order and windows for the map and set arms and for both targets; the module source is byte-identical across wasm32 and wasm64 | none needed: wasmtime fuel is deterministic per module and runtime version; the driver runs every export twice and refuses to publish unless both runs agree to the unit | Callgrind analogue for the wasm targets. Fewer fuel units is better; `scripts/wasm_fuel.py --check-baseline` gates a change the way `perf_report.py` gates instruction counts |
| [`crates/expanse-wasm/tests/bench.js`](../crates/expanse-wasm/tests/bench.js) | 50,000 keys (`--quick`: 10,000); `random` is XorShift64 seed `0x0DDB_1A5E_5EED_0001` (u32 rows: low 32 bits, duplicates dropped; legacy rows: full u64), `sequential` is 0..N, `clustered` is runs of 8 keys 4,096 apart | generator draw order — the population is inserted as drawn, neither sorted nor shuffled — `sequential` is 0..N, `random` and `clustered` are inserted as generated | N probes per arm in a seeded Fisher-Yates order, each once; reuse 1.0; `iter` walks every key once; `range` is 100 windows of N/100 entries that together cover the key space once | `lookup_hit50`: 50% hit / 50% miss; legacy `lookup`: 100% hit (kept for baseline continuity, labelled as such); `insert` and `remove`: every key once | misses drawn from the continuation of the same XorShift64 stream and rejected on membership; never a transform of a present key | every returned value, key and count is folded into `sink_checksum`, which is emitted in the JSON | the arm's loop only; structures are built before the timer and dropped after it; the legacy `insert` row clears and refills inside the timer as it always has | identical keys, probe order and windows for every structure in a row. The Expanse `iter` cell crosses the JS boundary once per element (`first`/`next`; the package has no batch walk), so it measures the boundary as much as the engine; `WasmBTreeMap32` has no ordered walk in its JS surface so its `iter` cell is n/a and its `range` uses the same in-wasm `batch_range_scan` as the Expanse class; JS `Map`/`Set` have no ordered operations | min of `--rounds` (default 3) interleaved rounds per cell, single process; no interval and no gate — publish only with BCa 95% CIs from the quiet host (§8.4) | indicative only; the cross-language nightly reads the legacy rows, `docs/benchmarks/wasm/README.md` explains what each family can and cannot claim |

---

### Group 7: Comparative FFI Suites (`crates/expanse-hot-bench/src/bin/`, `crates/expanse-dns-bench/src/bin/`, `crates/expanse-croaring-bench/src/bin/`)

| File | Population ($N$) | Insertion Order | Probes & Reuse | Hit Rate | Miss Gen Method | Value Dereference | Measured Region | Arm Symmetry | Statistics | Verdict & Notes |
|---|---|---|---|---|---|---|---|---|---|---|
| [`crates/expanse-croaring-bench/src/bin/dv_latency.rs`](../crates/expanse-croaring-bench/src/bin/dv_latency.rs) | Deleted row positions of one data file of 10⁶ or 10⁷ rows: `sparse` f ∈ {0.1%, 1%, 10%}, `clustered` f ∈ {1%, 10%} × L ∈ {32, 1024}, `prefix` f ∈ {1%, 10%, 50%} (`scripts/dv_bounds.py::gen_positions`, Rust twin in `src/lib.rs`); `--quick`: 10⁶ rows, one cell per shape | both: the build cells time a `sorted` (ascending, the order Velox's writer receives deletes in, METHODOLOGY §7.2) and a `shuffled` (Fisher–Yates from the suite PRNG) build, one cell each; the probe and iteration cells read the `sorted` build | Build: k inserts per repetition into a fresh structure. Probe: 2m probes, m = min(k, 131072), in one fixed permutation, reused across repetitions. Iteration: one whole-set ascending read per repetition. Repetitions calibrated to the 20 ms `MIN_WINDOW` | Probe: exactly 50% (m hits, m misses). Build and iteration: n/a | The population's own generator rule on a separate stream (`MISS_SEED`), rejected on membership: further uniform draws (`sparse`), positions of further runs (`clustered`), the continuation `[k, k + m)` of the append stream (`prefix`) | Sets carry no value: each probe's answer, and each iteration's position sum, go to `black_box` | Build: the inserts and, for `_run` arms, `run_optimize()`; each repetition's structure is kept in a vector reserved before the window and dropped after it. Probe and iteration: the probe or read loop only; builds, generation, validation and drops are outside the window; one discarded warm-up pass per arm | Identical positions, build order and probe order on every arm; one insert per position. Reads differ by interface: the Expanse and `roaring-rs` arms are read by their Rust iterators, the CRoaring arms by the C batch read (`next_many`, 256 values a call), because CRoaring's per-value iterator crosses the FFI boundary once per value. A CRoaring membership test is one C call with no cross-language inlining, where a Rust arm's may be inlined. 32-bit arms hold and probe the same positions as `u32` | One round per process, arm order rotated by the round; `run_all.py --dv` runs 12 processes (3 under `--quick`) and publishes the geometric mean of per-round ratios with a BCa 95% interval on the per-round log ratios | **PASS** `[verified: CODE READ]`: clean timed regions, same-generator misses rejected on membership, both build orders, every arm's read-back and hit count checked before timing. |
| [`crates/expanse-croaring-bench/src/bin/dv_memory.rs`](../crates/expanse-croaring-bench/src/bin/dv_memory.rs) | Deleted row positions of one data file of 10⁶ or 10⁷ rows: `sparse` f ∈ {0.1%, 1%, 10%}, `clustered` f ∈ {1%, 10%} × L ∈ {32, 1024}, `prefix` f ∈ {1%, 10%, 50%} (`scripts/dv_bounds.py::gen_positions`, Rust twin in `src/lib.rs`); `--quick`: 10⁶ rows, one cell per shape | both: `sorted` is ascending position order (the order Velox's writer receives deletes in, METHODOLOGY §7.2), `shuffled` a Fisher–Yates permutation from the suite PRNG; one row per order | None: a census, no probe | n/a (no lookup) | n/a (no lookup) | n/a (sets carry no value); every arm's count and position sum are read back once after the census, outside it | Nothing is timed. The byte window opens on an empty structure and closes when the build (and `run_optimize` for `_run` arms, `shrink_to_fit` for `_shrunk` rows) returns; positions and the build order exist before it opens and are not counted | Identical positions and build order on every arm; one insert per position on every arm. Requested bytes on every arm: `Layout::size` for the Rust arms (`ExpanseSet`, `ExpanseSet32`, `RoaringTreemap`, `RoaringBitmap`), the `size` CRoaring passes its memory hook for the four CRoaring arms; the hook's 16-byte header is not counted. `_run` arms call `run_optimize()` once after the build; no arm calls `shrink_to_fit` except the `_shrunk` rows, which are extra rows and never replace a built arm. 32-bit arms hold the same positions as `u32` (every cell is below 2³²) | Exact byte and allocation counts, one per cell, no interval | **PASS** `[verified: CODE READ]`: requested bytes of the build alone, per arm, in both orders; the CRoaring counters are checked to return to zero. |
| [`crates/expanse-dns-bench/src/bin/dns_c_closest_encloser.rs`](../crates/expanse-dns-bench/src/bin/dns_c_closest_encloser.rs) | 1k, 10k, 100k and 1M synthetic names (`dns_common::World`); 1k and 10k under `--quick` | both: `sorted` is ascending key order, `shuffled` a Fisher–Yates permutation from the suite PRNG; one row per order | N/2 `encloser` probes in a fixed permutation, k + 1 lookups each (3 on average); the reported figure is ns per probe, not per lookup; repetitions calibrated to the 20 ms `MIN_WINDOW` | Per probe, k misses then one hit; over a pass, one lookup in three hits on average | Generator-rule labels in front of a uniformly drawn present two-label name; the name one label below the present one is rejected on membership, and deeper names cannot be present (the population holds no name of four labels) | `black_box` of the encloser's value | Probe passes only; generation, encoding, cut offsets, builds, validation and drops are outside the window; one discarded warm-up pass per arm | Identical names, values, build order, probe order and loop on every arm; `u64` payload on all four; `knot_qp` is reached through one C call per lookup with no cross-language inlining, and its wildcard-aware lookup is not used; `expanse_direct` reads the NUL-free key form, validated once outside the window; with the `bind` feature, `bind_qp` runs the loop over `dns_name_t`s prepared for every cut and `bind_qp_lookup` replaces the loop by BIND's single closest-ancestor call, both through two calls per lookup, and `expanse_dns` replaces the loop by one call on the wire name, which it parses and converts inside the window; every timed pass reads its probes from one contiguous buffer (`Block`, amendment A6), as the BIND arms read their names from one shared block | One round per process, arm order rotated by the round; `run_all.py` runs 12 processes and publishes the geometric mean of the per-round ratio of each arm to `knot_qp` with a BCa 95% interval on the per-round log ratios | **PASS** `[verified: CODE READ]`: clean timed region; every arm's encloser and lookup count checked before timing. |
| [`crates/expanse-dns-bench/src/bin/dns_c_get.rs`](../crates/expanse-dns-bench/src/bin/dns_c_get.rs) | 1k, 10k, 100k and 1M synthetic names (`dns_common::World`, the generator of `scripts/dns_name_bounds.py`); 1k and 10k under `--quick` | both: `sorted` is ascending key order, `shuffled` a Fisher–Yates permutation from the suite PRNG; one row per order | N/2 present names (a uniformly drawn half) with N/2 absent names of one miss class, in a fixed permutation; repetitions calibrated to the 20 ms `MIN_WINDOW` | 50% hit / 50% miss, per miss class | `miss_new_sld`: the continuation of the population's generator stream, whose second-level names the population does not hold. `miss_under_sld`: a generator-rule label in front of a uniformly drawn present two-label name, rejected on membership | `black_box` of the returned value or 0 | Probe passes only; name generation, key encoding, builds, validation and drops are outside the window; one discarded warm-up pass per arm | Identical names, values, build order and probe order on every arm, `u64` payload on all five; `knot_qp` and `qp_trie` read `key_nul`, and `knot_qp` copies its keys as `qp_trie` owns them; `knot_qp` is reached through one C call per lookup with no cross-language inlining, where a Rust arm's lookup may be inlined; `expanse_direct` and `expanse_ordered_pre_encoded` as in `dns_get`; with the `bind` feature, `bind_qp` and `bind_qp_keyed` read the same names as prepared `dns_name_t`s or as precomputed trie keys, through two calls per lookup, from a trie that holds no key bytes and keeps one name record per leaf, and `expanse_dns` reads the same names in wire form and converts each to its stored key inside the window, where `knot_qp` is handed its key and `bind_qp` a prepared `dns_name_t`; all arms built before any is timed, the BIND trie last; every timed pass reads its probes from one contiguous buffer (`Block`, amendment A6), as the BIND arms read their names from one shared block | One round per process, arm order rotated by the round; `run_all.py` runs 12 processes and publishes the geometric mean of the per-round ratio of each arm to `knot_qp` with a BCa 95% interval on the per-round log ratios | **PASS** `[verified: CODE READ]`: clean timed region, same-generator misses rejected on membership, both insertion orders, every arm's hits and value sum checked before timing. |
| [`crates/expanse-dns-bench/src/bin/dns_c_memory.rs`](../crates/expanse-dns-bench/src/bin/dns_c_memory.rs) | 1k, 10k, 100k and 1M synthetic names (`dns_common::World`); 1k and 10k under `--quick` | both: `sorted` is ascending key order, `shuffled` a Fisher–Yates permutation from the suite PRNG; one row per order | None: a census, no probe | n/a (no lookup) | n/a (no lookup) | n/a; every key is read back once after the census, outside it | Nothing is timed. The byte window opens on an empty structure and closes when the last insert returns; names, keys and the build order exist before it opens and are not counted | Identical names, values and build order; `u64` payload on every arm. Each arm is charged the keys it stores: `BTreeMap` and `qp-trie` own one `Vec<u8>` per key, cloned at its exact length; `knot_qp` copies each key itself; the Expanse arms store key bytes in their nodes, `expanse_dns` after encoding each wire name itself. `expanse_dns_shrunk` (amendment A11) is `expanse_dns` after `shrink_to_fit()`, counted after the map gave its empty pages back, as `bind_qp` is counted after BIND's compaction; `knot_qp` and the other arms have no such step. Requested bytes on every arm: `Layout::size` for the Rust arms, the `len` Knot passes its allocator for `knot_qp`; the 16-byte size header the counting context puts in front of each Knot block is not counted; with the `bind` feature, `bind_qp` is charged `isc_mem_inuse` of its own context, which holds the trie and the per-leaf name records it needs in place of key bytes | Exact byte and allocation counts, one per cell, no interval | **PASS** `[verified: CODE READ]`: requested bytes of the build alone, per arm, in both orders; the Knot counters are checked to return to zero. |
| [`crates/expanse-dns-bench/src/bin/dns_c_predecessor.rs`](../crates/expanse-dns-bench/src/bin/dns_c_predecessor.rs) | 1k, 10k, 100k and 1M synthetic names (`dns_common::World`); 1k and 10k under `--quick` | both: `sorted` is ascending key order, `shuffled` a Fisher–Yates permutation from the suite PRNG; one row per order | N/2 absent names of one miss class in a fixed permutation, each class a row of its own; repetitions calibrated to the 20 ms `MIN_WINDOW` | 0% exact hits: every probe is absent, and every probe has a predecessor except those below the smallest name | `miss_new_sld`: the continuation of the population's generator stream. `miss_under_sld`: a generator-rule label in front of a uniformly drawn present two-label name, rejected on membership | `black_box` of value + returned key length + the key's last byte | Probe passes only; generation, encoding, builds, validation and drops are outside the window; one discarded warm-up pass per arm | Identical names, values, build order and probe order; `u64` payload on every arm. The arms differ in how the key reaches the sink, which is what the row measures: the Expanse arms rebuild it into a 512-byte stack buffer, `btreemap` returns a borrowed key, and `knot_qp` returns the value alone, the key being read from the harness's table of names through it; `knot_qp` is reached through one C call per lookup with no cross-language inlining; with the `bind` feature, `bind_qp` returns the index alone through two calls per lookup and its key is read the same way, and on the `no_predecessor` probes it folds a leaf where the other arms fold nothing; `expanse_dns` takes the wire name, converts it inside the window and returns the value alone, its key read the same way; `expanse_dns_name` (amendment A10) takes the same wire name and has the map write the predecessor's wire name into a 255-octet stack buffer, reading no table, and folds the value, the returned length and the name's last label octet; every timed pass reads its probes from one contiguous buffer (`Block`, amendment A6), as the BIND arms read their names from one shared block | One round per process, arm order rotated by the round; `run_all.py` runs 12 processes and publishes the geometric mean of the per-round ratio of each arm to `knot_qp` with a BCa 95% interval on the per-round log ratios | **PASS** `[verified: CODE READ]`: clean timed region, every arm's answer checked against `BTreeMap`'s before timing. |
| [`crates/expanse-hot-bench/src/bin/hot_concurrent.rs`](../crates/expanse-hot-bench/src/bin/hot_concurrent.rs) | prefill 2^20 uniform random keys (λ = 16 at 64 bits; 63-bit domain on the set arm), plus 2^20 fresh keys inserted concurrently by W writers | sorted ascending — the shared generator sorts and dedups the population (`workload.rs`); this harness takes no `order` token | R readers cycle a shuffled 2^20-probe stream against the prefill until the writers finish; at W = 0 each reader makes exactly one pass; hits strided across the whole sorted population, not its prefix (§8.6) | 50% against the prefill; some misses become hits as writers land, identically on both arms | same-generator rejection sampling (§8.6); fresh writer keys rejected on prefill membership | map arm fetches the stored value on both sides and checks it against its key-derived expectation; set arm checks presence of every prefill probe | barrier release to last-writer join (writers) and to last-reader join (readers); prefill, teardown and population walks outside | identical prefill, probe and fresh-key streams; both arms below any external lock through their native concurrent APIs (§8.16, §11.3 decision 4); same ISA target; W + R ≤ 16 inside the P-core pin, which is 16 logical CPUs on 8 physical P-cores — a cell with W + R > 8 places two threads per physical core (SMT siblings), and no interval says so | per-round throughput emitted raw, arms interleaved per round (`--rounds N --round-offset K` runs rounds K..K+N of that interleaving in one process, so a two-commit runner can alternate two builds round by round with the arm order continuous across them — the only before/after form docs/BENCHMARKING.md rule 18 admits); BCa 95% CIs on the Expanse ÷ ROWEX ratio computed by the runner (§8.4); every row carries the harness's own operation counts (`*_read_ops` = probes completed by the readers, `*_write_ops` = fresh keys inserted) as the divisor for any per-operation figure (§8.9 principle 5); `--health` emits event ratios from a diagnostic build and never a timing; `--arm <expanse or rowex>` runs one arm alone and emits `counters` rows (`read_ops`, `write_ops`, elapsed) for `scripts/bench_counters.py`'s per-thread `perf stat` attach, never a comparison | pending measurement |
| [`crates/expanse-hot-bench/src/bin/hot_latency.rs`](../crates/expanse-hot-bench/src/bin/hot_latency.rs) | selected per invocation; `random` cells also carry λ | both — the shared generator sorts and dedups (`workload.rs`), and the trailing `order` token selects that or a Fisher-Yates permutation from the suite PRNG; the runner sweeps both and every result row carries the order (§12.2) | shuffled stream, one pass, `population`-many probes; `scan` takes `max(1000, 10⁶ / k)` starts from that stream, cycling it when shorter (§12.1); hits strided across the whole sorted population, not its prefix (§8.6) | 100% for `lookup_hit`, 50% for `lookup_miss`, n/a otherwise | same-generator rejection sampling (§8.6) | Arm B fetches the stored value on both sides and sinks it (§9.8) | probe loop only; build and teardown outside the timed window; the arm timed first alternates per round and is recorded as `first_arm` (§12.1) | identical key and probe streams within a pairing; same ISA target; both arms see the same insertion order, `sorted` unless the cell says `shuffled` (§12.2) | per-round medians emitted raw; BCa 95% CIs computed by the harvester (§8.4) | pending measurement |
| [`crates/expanse-hot-bench/src/bin/hot_memory_curve.rs`](../crates/expanse-hot-bench/src/bin/hot_memory_curve.rs) | swept; reported as λ, not as N (§9.6); `rowex_set` / `rowex_map` arms (feature `rowex`) census ROWEX against `SyncExpanseSet` / `SyncExpanseMap` on the same λ targets, build-only, single writer (§11.3 decision 1) | both — the shared generator sorts and dedups (`workload.rs`), and the trailing `order` token selects that or a Fisher-Yates permutation from the suite PRNG; the runner sweeps both and every result row carries the order (§12.2) | N/A (memory census) | N/A | N/A | N/A — live bytes held from the C allocator | build only; census armed around the build, teardown excluded | one allocator interposition measures both arms (§9.1); identical key streams within a pairing; both arms see the same insertion order, `sorted` unless the cell says `shuffled` (§12.2) | exact byte counts, deterministic — no interval (§8.4) | pending measurement |
| [`crates/expanse-hot-bench/src/bin/hot_string_latency.rs`](../crates/expanse-hot-bench/src/bin/hot_string_latency.rs) | selected per invocation; mean key length reported per cell | both — `strings.rs` sorts byte-lexicographically, and the trailing `order` token selects that or a Fisher-Yates permutation from the suite PRNG; the runner sweeps both and every result row carries the order | shuffled stream, one pass, `population`-many probes, every probe its own allocation; `scan` takes `max(1000, 10⁶ / k)` starts from that stream, cycling it when shorter (§12.1); hits strided across the whole sorted population, not its prefix (§8.6) | 100% for `lookup_hit`, 50% for `lookup_miss`, n/a otherwise | same-generator rejection sampling (§8.6) | both sides return the stored word and fold it; Arm C/E sinks must be equal (§10.2) | probe loop only; string generation, build and teardown outside the timed window; the arm timed first alternates per round and is recorded as `first_arm` (§12.1) | identical strings and probe stream within a pairing; same ISA target (§3.3); HOT column withheld where the §10.4 predicate fails; both arms see the same insertion order, `sorted` unless the cell says `shuffled` (§12.2) | per-round medians emitted raw; BCa 95% CIs computed by the harvester (§8.4) | pending measurement |
| [`crates/expanse-hot-bench/src/bin/hot_string_memory.rs`](../crates/expanse-hot-bench/src/bin/hot_string_memory.rs) | swept by the runner (§10.5); one cell per invocation | both — `strings.rs` sorts byte-lexicographically, and the trailing `order` token selects that or a Fisher-Yates permutation from the suite PRNG; the runner sweeps both and every result row carries the order | N/A (memory census) | N/A | N/A | N/A — live bytes held from the C allocator | build only; census armed around each index build and, separately, around the string table; teardown excluded | one allocator interposition measures both indexes (§9.1); the harness-owned strings are counted on neither side and published as their own column (§10.3); both arms see the same insertion order, `sorted` unless the cell says `shuffled` (§12.2) | exact byte counts, deterministic — no interval (§8.4) | pending measurement |
| [`crates/expanse-hot-bench/src/bin/hot_string_validate.rs`](../crates/expanse-hot-bench/src/bin/hot_string_validate.rs) | 100k per shape for fidelity; 50k for the allocation-count checks; 1k for the truncation finding | sorted byte-lexicographic — `strings.rs` sorts the population; a fidelity gate, not a timing | 50/50 shuffled stream, one pass, every probe its own allocation; hits strided across the whole sorted population, not its prefix (§8.6) | 50% | same-generator rejection sampling (§8.6) | both sides return the stored word and the two sinks are compared | N/A — deterministic checks, no timing | identical strings and probe stream on both sides of every pairing | exact counts; no interval (§8.4) | gate — pass/fail, never a published figure |
| [`crates/expanse-hot-bench/src/bin/masstree_concurrent.rs`](../crates/expanse-hot-bench/src/bin/masstree_concurrent.rs) | prefill 2^20 keys (uniform random u64 at 64 bits, or `short` strings), plus 2^20 fresh keys inserted concurrently by W writers | sorted ascending — the shared generator sorts and dedups the population (`workload.rs`); this harness takes no `order` token | R readers cycle a shuffled 2^20-probe stream against the prefill until the writers finish; at W = 0 each reader makes exactly one pass; hits strided across the whole sorted population, not its prefix (§8.6) | 50% against the prefill; some misses become hits as writers land, identically on both arms | same-generator rejection sampling (§8.6); fresh writer keys rejected on prefill membership | both sides fetch the stored value and check it against its key-derived expectation | barrier release to last-writer join (writers) and to last-reader join (readers); prefill, teardown and walks outside; Masstree's per-64-op `quiesce` inside its threads (§3.2) | identical prefill, probe and fresh-key streams; both arms below any external lock through their native concurrent APIs (§8.16); one thread slot per Masstree thread; same ISA target; W + R ≤ 16 inside the P-core pin, which is 16 logical CPUs on 8 physical P-cores — a cell with W + R > 8 places two threads per physical core (SMT siblings), and no interval says so | per-round throughput emitted raw, arms interleaved per round (`--rounds N --round-offset K` runs rounds K..K+N of that interleaving in one process, so a two-commit runner can alternate two builds round by round with the arm order continuous across them — the only before/after form docs/BENCHMARKING.md rule 18 admits); BCa 95% CIs on the Expanse ÷ Masstree ratio computed by the runner (§8.4); every row carries the harness's own operation counts (`*_read_ops` = probes completed by the readers, `*_write_ops` = fresh keys inserted) as the divisor for any per-operation figure (§8.9 principle 5); `--health` emits event ratios from a diagnostic build and never a timing; `--arm <expanse or masstree>` runs one arm alone and emits `counters` rows (`read_ops`, `write_ops`, elapsed) for `scripts/bench_counters.py`'s per-thread `perf stat` attach, never a comparison | pending measurement |
| [`crates/expanse-hot-bench/src/bin/masstree_latency.rs`](../crates/expanse-hot-bench/src/bin/masstree_latency.rs) | selected per invocation; `random` cells also carry λ | both — the shared generator sorts and dedups (`workload.rs`), and the trailing `order` token selects that or a Fisher-Yates permutation from the suite PRNG; the runner sweeps both and every result row carries the order (§12.2) | shuffled stream, one pass, `population`-many probes; scan: `max(1000, 10⁶ / k)` starts cycled from the probe stream; hits strided across the whole sorted population, not its prefix (§8.6) | 100% for `lookup_hit`, 50% for `lookup_miss`, n/a otherwise | same-generator rejection sampling (§8.6) | both sides fetch the stored value and fold it; the two sinks must agree | probe loop only; build and teardown outside the timed window; Masstree's per-64-op `quiesce` inside its loop (§3.2); the arm timed first alternates per round | identical key and probe streams, full 64-bit domain; same ISA target (§3.5) | per-round medians emitted raw; BCa 95% CIs computed by the harvester (§8.4) | pending measurement |
| [`crates/expanse-hot-bench/src/bin/masstree_memory.rs`](../crates/expanse-hot-bench/src/bin/masstree_memory.rs) | swept by the runner: λ targets on `random` u64 (§5), one N = 10⁶ cell per structured distribution, the string population sweep; one cell per invocation | both — the shared generator sorts and dedups (`workload.rs`), and the trailing `order` token selects that or a Fisher-Yates permutation from the suite PRNG; the runner sweeps both and every result row carries the order (§12.2) | N/A (memory census) | N/A | N/A | N/A — live bytes held from the C allocator, and each engine's own node census | build only; the census is armed before the thread slot and table are created and disarmed after the walk; teardown excluded | one allocator interposition measures both arms; Masstree's figure is slab-quantized and carries its measured slack and the `QUANTUM_DOMINATED` flag; Masstree `json_stats` beside Expanse `mem_used` (§3.3) | exact byte counts, deterministic — no interval (§8.4) | pending measurement |
| [`crates/expanse-hot-bench/src/bin/masstree_string_latency.rs`](../crates/expanse-hot-bench/src/bin/masstree_string_latency.rs) | selected per invocation; mean key length reported per cell | both — `strings.rs` sorts byte-lexicographically, and the trailing `order` token selects that or a Fisher-Yates permutation from the suite PRNG; the runner sweeps both and every result row carries the order | shuffled stream, one pass, `population`-many probes, every probe its own allocation; scan: `max(1000, 10⁶ / k)` starts cycled from the probe stream; hits strided across the whole sorted population, not its prefix (§8.6) | 100% for `lookup_hit`, 50% for `lookup_miss`, n/a otherwise | same-generator rejection sampling (§8.6) | both sides fetch the stored value and fold it; the two sinks must agree | probe loop only; string generation, build and teardown outside; Masstree's per-64-op `quiesce` inside its loop (§3.2); the arm timed first alternates per round | identical strings and probe stream; both sides copy key bytes into their own nodes (§4); same ISA target; Masstree column withheld where the §3.4 predicate fails | per-round medians emitted raw; BCa 95% CIs computed by the harvester (§8.4) | pending measurement |
| [`crates/expanse-hot-bench/src/bin/masstree_validate.rs`](../crates/expanse-hot-bench/src/bin/masstree_validate.rs) | 200k per integer distribution and 100k per string shape for fidelity; 1k for the key-length finding; 200k prefill + 200k fresh for the threaded checks; 100k for the census | sorted — `workload.rs` sorts the integer population and `strings.rs` the string shapes; a fidelity gate, not a timing | 50/50 shuffled stream, one pass, every string probe its own allocation; hits strided across the whole sorted population, not its prefix (§8.6) | 50% | same-generator rejection sampling (§8.6) | both sides return the stored value and the two sinks are compared | N/A — deterministic checks, no timing | identical keys and probe stream on both sides of every pairing | exact counts; no interval (§8.4) | gate — pass/fail, never a published figure |

---

### Group 8: RocksDB MemTable Integration (`integrations/rocksdb/benches/`)

| File | Population ($N$) | Insertion Order | Probes & Reuse | Hit Rate | Miss Gen Method | Value Dereference | Measured Region | Arm Symmetry | Statistics | Verdict & Notes |
|---|---|---|---|---|---|---|---|---|---|---|
| [`integrations/rocksdb/benches/bench_memtable.cc`](../integrations/rocksdb/benches/bench_memtable.cc) | 100,000 entries: 16-byte user key (`usr_` + 12 zero-padded digits of `rng() % 10^10`), 64-byte value, `mt19937_64` seed 1337. Each arm encodes its own copy into its own `Arena`, so no arm reads another's bytes | generator — inserted in the draw order of the suite PRNG; no sort and no shuffle is applied | 50,000 probes drawn as `keys[rng() % N]`, so every probe names a key that IS in the structure. The same probe vector is reused by `readrandom` and `seekrandom`, and by all three arms | **~9% (measured 8.98%)**, not ~100% as "every probe names a present key" suggests. Entries carry `seq = 1000 + i` for i in [0, 100000), so sequence numbers run 1,000..100,999, while every `LookupKey` is built at snapshot 10,000. MVCC hides every entry newer than the query, so only the 9,001 keys with `1000 + i <= 10000` can be found — 9.001% of the population, and 8.98% of probes hit in practice. `readrandom` is therefore predominantly a miss-path measurement | n/a — no miss keys are generated. The ~91% of probes that miss are *present* keys made invisible by the snapshot above, which descends to the key's own leaf and fails on sequence rather than terminating early in a different expanse. That is a different shape from a key-space miss and is not the same thing AGENTS.md §8.6's miss-shape rule asks for | none — the `Get` callback takes `const char*` unnamed and only increments a counter, so no arm reads the stored value. In `--arm` mode that counter is printed as the `consumed` column, so the probe loop's result is consumed; in the human-readable mode it is not printed at all, and the loop survives only because `Get` is a virtual call into a separate object file. `seekrandom` consumes nothing in either mode: `Seek` returns void and the cursor it moves is never read | `chrono::high_resolution_clock` around each benchmark's probe or insert loop. Entry encoding, `LookupKey` construction and iterator construction are outside it. The three reps live to the end of `main`, so no destructor runs inside a timed window. In `--arm <phase>` mode the fixture build still runs in full (it is what the read phases need) and only the named phase is timed and reported, so each phase starts from the same state instead of being warmed by the phases before it in a single process | identical `BenchBytewiseComparator`, identical probe and key streams, one `Arena` per arm. `ReferenceSkipListRep` models a variable-height `InlineSkipList` tower (8 B key pointer + `height` × 8 B, E[height] = 4/3) after the #372 strawman retraction; `ReferenceVectorRep` models an unindexed append vector. All three implementations of a phase are timed inside ONE invocation, so a published ratio's two arms share one host state; the `consumed` column is the same for all of them and the driver refuses a round where it is not, which is what makes a scan that terminated early visible rather than merely fast. Within `prefixscan` the iterator arm runs before the batch arm and warms the data for it — pre-existing, and unchanged here. Single-threaded throughout: no arm is thread-safe and none is driven concurrently (see `bench_memtable_concurrent.cc` for the concurrent arm) | point estimates only; this binary emits no interval. `docs/benchmarks/rocksdb_memtable/scripts/single_threaded_bench.py` owns the rounds — one `--arm <phase>` process per measured cell, phases interleaved within each round — and turns them into BCa 95% per-arm intervals plus **paired** per-round ratio intervals, with a load snapshot and a busy-CPU delta per cell (#868) | published in `docs/benchmarks/rocksdb_memtable/METHODOLOGY.md` §6 — two runs at `7cd5140e`, pin `0-15`, through `docs/benchmarks/rocksdb_memtable/scripts/single_threaded_bench.py` (#868), artifacts `results/baseline_rocksdb.json` and `results/baseline_rocksdb_run2.json`. §2's `6cb64b45` wall-clock figures are superseded by them and stay in place as that run's record. §6.2 reads every row against `docs/BENCHMARKING.md` rule 18: point lookup and its vs-VectorRep twin move up in both runs, batch scan against SkipList moves **down** in both, and no other cell is confirmed as moved |
| [`integrations/rocksdb/benches/bench_memtable_concurrent.cc`](../integrations/rocksdb/benches/bench_memtable_concurrent.cc) | 100,000 keys, 16-byte user key, 64-byte value — the same fixture `bench_memtable.cc` builds, so both are read on one workload | generator — keys are inserted in the draw order of the suite PRNG (mt19937_64, seed 1337), exactly as `bench_memtable.cc` does; no sort and no shuffle is applied | R reader threads cycle a per-thread shuffled stream of the pre-populated keys for the cell's whole window; each reader has its own stream and offset so readers do not share a cursor. Probes are drawn ONLY from the pre-populated set, never from keys the writer adds during the cell, so the hit rate does not drift with the writer's progress | 50% by construction against the pre-populated set: half the probes are present keys, half are same-generator misses | same-generator rejection sampling (§8.6) — miss keys are drawn from the same `mt19937_64` stream that built the population and rejected on membership, never a transform of a present key | every `Get` callback reads the entry pointer and accumulates its first payload byte into a per-thread sink consumed after the join, so no probe is dead code | barrier release to the cell's deadline, readers only. Population build, thread spawn, probe-stream generation, the writer's pacing sleeps and all teardown are outside it | single-arm: this is an Expanse self-scaling curve, not a comparison. `ReferenceSkipListRep` and `ReferenceVectorRep` in `bench_memtable.cc` are not thread-safe (raw `Node* next[]` with a non-atomic `count_`; `EnsureSorted` sorts through a `const_cast` in a `const` method with no lock), so a concurrent cell against either would be a data race rather than a baseline — see METHODOLOGY §5.5 | ONE cell per process invocation, emitted as a single raw CSV row; the driver orders invocations so `(writer-mode × R)` interleaves within each round (§8.20.2) and computes the paired BCa 95% interval on `S(R) = T(R)/T(1)` across rounds (§8.4). This binary emits no interval and no ratio | pending measurement |

<!-- END HARNESS AUDIT TABLE -->

---


Every published performance claim in the documentation has been traced verbatim to its originating document line and harness:


| Published Claim / Verbatim Document Citation | Originating File | Status / Verification Finding | Action Required |
|---|---|---|---|
| **docs/DATABASE.md (L184, L502)**: `"• Latency: ~4.2–9.8 ns"` and `"~4.2–9.8 ns (clustered/sequential) / up to 38.6 ns (1M uniform-random DRAM)"` | `compare.rs` / `bench_lookup_compare.rs` | ✅ **RESOLVED in #470 — was COMPROMISED**: 4096-probe working set in `compare.rs` fit in L1/L2 cache; `bench_lookup_compare.rs` used XOR misses; `bench_cold_dram_lookup` used XOR misses. | Update citation to reflect measured `bench_vs_libjudy.rs` / `vs_stock.rs` numbers (5.39–9.96 ns baseline, ~4.2–7.5 ns on `x86-64-v3`). |
| **README.md (L37) & docs/BENCHMARKING.md**: JudyL random 1M `get` at `"1.031x, BCa 95% CI [1.024, 1.038]"` | `bench_vs_libjudy.rs` (`results/baseline_vs_libjudy.json`) | ⚠️ **SUPERSEDED**: measured at `4c4e852a`; the re-run at `c3ec4534` against Ubuntu 24.04's stock package measures 0.863× [0.859, 0.866] and 0.872× [0.869, 0.874], a win ([§ Measured: libexpanse vs stock libjudy](#measured-libexpanse-vs-stock-libjudy)). | README and this file carry the `c3ec4534` figures. |
| **docs/BENCHMARKING.md (L1089–L1100)**: `"5.39 ns / 185.4 Mops (clustered), 9.96 ns / 100.4 Mops (random), 5.34 ns / 187.3 Mops (sequential)"` (workload: `capi_vs_stock`) | `vs_stock.rs` / `bench_vs_libjudy.rs` | ✅ **VERIFIED**: Reference host quiet baseline. Teardown excluded from timed loop. | None — exact quiet-host baseline. |
| **docs/BENCHMARKING.md**: 22 Callgrind Instruction Arms | `crates/expanse/benches/instructions.rs` | ✅ **VERIFIED**: Deterministic instruction counts; iai Callgrind runner. | None — exact instruction baseline. |
| **docs/DATABASE.md (L516–L526)**: YCSB Workloads A–F Throughput Table | `crates/expanse/benches/ycsb.rs` | ✅ **RESOLVED in #1005 — was IMPACTED**: Re-measured on the reference host across 8 paired rounds, 100k/1M/10M populations, both insertion orders and two key shapes with BCa 95% intervals (see "Standardized YCSB Workload Suite", §2). | None — re-measurement completed in #1005. |
| **docs/DATABASE.md (L455)**: RocksDB MemTable Density (1.42x) | `crates/expanse/examples/bytes_per_key.rs` & `ycsb.rs` | ✅ **VERIFIED**: Structural memory accounting. | None — structural byte count. |
| **docs/design/large-values.md (L1391–L1410)**: Predicate Scan (10.7x @ $\sigma=0.001$, 6.37x @ $\sigma=0.05$) | `crates/expanse/benches/large_values.rs` (`cold_dram_large`) | ✅ **VERIFIED**: Repaired in #355 with payload dereferencing and >LLC arena. | Deprecate/remove legacy uncorrected `selectivity_sweep`. |

---


## Comparative benchmark suites (`docs/benchmarks/`)

**Index: [`docs/benchmarks/README.md`](benchmarks/README.md)** — generated from
`.github/bench-suites.json`, one row per suite with its `/benchmark` tokens, so the
token vocabulary and the suite that owns each result cannot drift apart.

Each domain suite is a self-contained directory with the same shape: `README.md`
(results), `METHODOLOGY.md` (Step-0 pre-registered hypotheses, claims ceiling,
expected losses), `run.sh` (one-command reproduction on the reference host),
`scripts/` (JSON → tables/SVG), and `results/` (raw criterion/JSON output and
dual-theme charts). The criterion benches live under `crates/expanse/benches/`
and are registered in `crates/expanse/Cargo.toml`. All methodology rules above
apply; every losing cell is published, and a suite whose Step-0 hypothesis was
refuted says so in its README.

| Suite | Directory | Benches | Competitor(s) | Outcome at last measurement |
|---|---|---|---|---|
| Hash-map comparison | [`hashbrown_comparison/`](benchmarks/hashbrown_comparison/README.md) | `hashbrown_native_suite`, `hashbrown_ycsb`, `hashbrown_tail_latency`, `hashbrown_container_dists`, `hashbrown_memory_alloc` | `hashbrown::HashMap` (SwissTable), `std::BTreeMap` | see suite README (point/insert/YCSB/tail-latency/memory cells) |
| Search inverted index | [`search_inverted_index/`](benchmarks/search_inverted_index/README.md) | `search_boolean`, `search_wand`, `search_memory`, `search_instructions` | `roaring` 0.10 (`RoaringTreemap`) | Boolean pillar mixed (native kernels #339/#347, materialization #348, re-measured at commit `9c0026c8`): native cardinality within 3.84× of Roaring and **faster on 15 of 48 symmetric cells**; materialization v2 is 7×–225× faster than the v1 insert path but still loses the dense/clustered/sparse symmetric cells to Roaring; WAND: the #340 stateful cursor (re-measured at commit `5bd7bdda`) **beats or ties Roaring on all 6 dense cells** and clustered shallow/medium (down to 0.53× — 1.9× faster), within 1.2× in 14/18 cells, only sparse deep-skip trails (1.40×–1.64×); memory: Expanse wins shard-clustered 1e5, ties dense 1e6 |
| Redis ZSET engine | [`redis_zset_engine/`](benchmarks/redis_zset_engine/README.md) | `zset_zadd`, `zset_range`, `zset_rank`, `zset_memory` | `crossbeam_skiplist` + hash dict (Redis/Valkey ZSET design) | Expanse dual-trie wins 9 of 13 cells at the pre-#341 baseline (forward range ~5.5×); the #341 `range_rev` reverse iterator (re-measured at commit `ad540acc`) **flipped both pre-registered reverse-range losses into wins** (2.70× / 1.63× over the skip list; reverse now within 1.2× of forward); remaining loss: a rank-select dead heat |
| RocksDB MemTable | [`rocksdb_memtable/`](benchmarks/rocksdb_memtable/README.md) | `benches/bench_memtable.cc` (`integrations/rocksdb`) | `ReferenceSkipListRep` (fair variable-height `InlineSkipList` equivalent), `VectorRep` | 1.42× higher RAM key density (13.2 vs 18.7 B/entry; #372 strawman retracted, and reproduced byte-for-byte at `7cd5140e`); at `7cd5140e`, two runs each — sequential scan 3.1426× [3.1061, 3.2269] and 3.0744× [3.0480, 3.1095], batch scan 2.1376× [2.0452, 2.3111] and 2.1301× [2.0820, 2.1930], point lookup 1.4915× [1.4901, 1.4939] and 1.4985× [1.4913, 1.5073], range seek 1.5318× [1.5225, 1.5377] and 1.5348× [1.5268, 1.5414], insert 1.4734× [1.4414, 1.4856] and 1.4757× [1.4609, 1.4859]; VectorRep ceiling 10.5 B/entry. The `6cb64b45` figures are superseded; batch scan is the one cell both runs move clear of them, and it moves **down** (a loss). §6 of the suite METHODOLOGY reads each row against rule 18 |
| Embedded memtable shapes (host) | [`embedded/`](benchmarks/embedded/README.md) | `embedded_memtable` (`embedded_tsdb_ingest_and_flush`, `embedded_can_dispatch_lookup`, `embedded_ble_point_lookup`, `embedded_ble_ttl_eviction`) | `std::BTreeMap`, `hashbrown::HashMap` | see `docs/DATABASE.md` §5.4: ingest and point lookup lost to both twins as pre-registered; steady-state ordered eviction won 3.08× over the hash scan; bulk eviction lost 3.5× |
| STM32H747I-DISCO on-target (hardware) | [`stm32h747/`](benchmarks/stm32h747/README.md) | `integrations/stm32h747` firmware, both cores | sorted array + `bsearch`/`memmove`, open-addressing hash, newlib `tsearch`; `cpsid`/`cpsie` critical section (ISR); HSEM lock (cross-core) | see suite README: cache-line geometry confirmed (1.7–1.9× cache-on/off at 2:1 core:bus, all of it `LSUCNT` at an identical instruction count); ISR entry latency bounded 29–103× (M7) / 53–54× (M4) tighter than masking; loses point lookup and unordered ingest to the hash table (5.1× / 12×) and sorted array, wins steady-state expiry (3.7×) and bytes/key on dense keys; cross-core correct only with an uncached heap — the unsupported cacheable case returned wrong values in two of eight captures, so it does not fail safe |
| WebAssembly (wasm32 + wasm64) | [`wasm/`](benchmarks/wasm/README.md) | `crates/expanse-wasm-fuel` under wasmtime fuel (`scripts/wasm_fuel.py`, deterministic, gated in CI); `crates/expanse-wasm/tests/bench.js` (Node wall clock, indicative, unpublished) | the two engines against each other: wasm32 runs the 32-bit engine, wasm64 the 64-bit engine, same source; Node harness adds JS `Map`/`Set`, a JS sorted array and the in-wasm `std::BTreeMap` | see suite README: the 64-bit engine consumes less fuel on 29 of 30 arms (0.18×–0.91×; `map_insert/random` 1.07×), the 32-bit engine stores a map key in 52–54% of the bytes; both exact, artifact `results/baseline_wasm_fuel.json` |
| LLM inference & speculative decoding | [`llm_inference/`](benchmarks/llm_inference/README.md) | `bench_draft_quality`, `bench_llm_datastore`, `bench_grammar_masks`, `bench_prefix_lru` | HuggingFace PromptLookup (adaptive/fixed), Static Sorted Window Index, Dense Bitmask (`[u64]`), `roaring::Bitmap`, `collections.OrderedDict` | Draft quality: Expanse LSM yields modest +2.6% tok/s gain on Code (below 5% gate; lookup drafting accepts ~1 tok/step), dead heat on Summary, +8.8% on small-N JSON; Dynamic datastore: Expanse wins streaming updates whenever batch B < 73k; Grammar masks: Roaring wins 2.66x lower RAM; Prefix LRU: 9.5x lower RAM (cross-accounting; see suite caveat) + 1.98M-2.16M/s rank-eviction (baseline twin pending) |
| Set algebra & interned set domain | [`set_algebra/`](benchmarks/set_algebra/README.md) | `domain` (owned); routes to `search_boolean`, `search_instructions`, `bench_grammar_masks`, `avx512_bitmap` | raw `ExpanseSet` twin arms (scalar vs batched ingestion) | entry point for `algebra.rs`; owns the interned-domain arms and routes to the four algebra harnesses other suites own |
| Adaptive Radix Tree (ART) | [`art_comparison/`](benchmarks/art_comparison/README.md) | `art_lookup_hit`, `art_lookup_miss`, `art_insert`, `art_scan`, `art_memory` | `blart` 0.5.0 (`blart::TreeMap`), `std::collections::BTreeMap`, `hashbrown::HashMap` | see suite README (Expanse wins dense/clustered/stride memory 4.6× lower RAM, insertion throughput 4.0×–4.8×, full iteration up to 11.0×, and structured point lookups; unpredicted loss on short range scans k=10; random 1M lookup refuted in Expanse's favour 1.54×) |
| Masstree | [`masstree_comparison/`](benchmarks/masstree_comparison/README.md) | `masstree_latency`, `masstree_string_latency`, `masstree_memory`, `masstree_concurrent` (crate `expanse-hot-bench`, feature `masstree`) | `kohler/masstree-beta` `1119842` through a C++ FFI shim, `concurrent = false` against `ExpanseMap` / `ExpanseStrMap` and `concurrent = true` against `SyncExpanseMap` / `SyncExpanseStrMap` | see suite README (Expanse wins integer point lookup 3.2×–12.4× and every integer scan; Masstree wins write concurrency from two writers on integers and one on strings, readers under any writer, every string scan and every string insert, and sorted-order integer insertion on `random`/`sparse`/`clustered`; memory splits by density and by insertion order) |

Feature work that a suite gates (#339, #340, #341) re-runs the suite's `run.sh`
on the reference host at the feature commit and refreshes that suite's
`results/` and README in the same PR; the "Outcome" column here is updated
only from those re-measured tables.

**Running a suite over `ssh`.** A non-interactive shell does not read an
interactive profile, so `ssh host 'nohup docs/benchmarks/<suite>/run.sh …'`
resolves `cargo` to whatever the distribution ships — on the reference host that
is Cargo 1.75, which cannot parse an edition-2024 manifest and fails the build
step with a message that names neither the cause nor the fix. Put the toolchain
on `PATH` in the command itself, as the AGENTS.md §6 remote recipe does:
`export PATH="$HOME/.cargo/bin:$PATH"`. `scripts/bench_pin.sh` — sourced by
every wall-clock runner before anything is built — checks the resolved `cargo`
against the workspace's own `rust-version` and refuses by name if it is below
it (#728), so the failure arrives before the build rather than inside it.

**Suite layout and artifacts split.** Every comparative suite lives under `docs/benchmarks/<suite>/` containing its results `README.md`, pre-registration `METHODOLOGY.md`, reproduction `run.sh`, and `results/` artifacts. Top-level `results/` is reserved strictly for CI regression gate baselines (`baseline_*.json` consumed by `scripts/bench_baseline.py`), separating gate inputs from comparative suite deliverables. Integration guides under `integrations/<x>/README.md` focus on building, linking, and integrating Expanse, with a concise summary and a pointer to the suite under `docs/benchmarks/<x>/`. A suite's chart renderer lives in that suite's own `scripts/generate_charts.py`, alongside the data it renders (#643, #654); only cross-suite renderers such as `scripts/generate_asset_svgs.py` remain in top-level `scripts/`, or in the integration's `scripts/` (`integrations/rocksdb/scripts/generate_bench_svg.py`).

## Automated Benchmark Comparison Report Tool (`scripts/bench_report.py`)

To generate instant head-to-head benchmark comparison tables ready for PR descriptions and documentation, use `scripts/bench_report.py`. The tool executes a fast standalone Rust harness (`crates/expanse/examples/bench_lookup_compare.rs`) comparing `ExpanseMap`, `hashbrown::HashMap`, `std::collections::BTreeMap`, and stock `libjudy` across key distributions.

Every arm is measured over `--rounds` rounds and reduced by the per-metric
median, and the arms' execution order is rotated once per round so no arm is
permanently pinned to the coldest position — rule 1 of
[Methodology rules (binding)](#methodology-rules-binding). The rotation covers
every position evenly only when `--rounds` is a multiple of the arm count (3 or
4 arms depending on whether stock `libjudy` is loadable), so at the default it
reduces the residual position bias rather than cancelling it. The harness
records the round count it actually ran in its
JSON (`"rounds"`), and the generated report's methodology line is rendered from
that field rather than stamped, so the two cannot drift apart. The harness
rejects any argument it does not recognise (exit `2`) rather than ignoring it.

### Reading the generated tables

Each distribution renders two tables rather than one nine-column row:

- **Measurements** — absolute values, one row per container, every header
  carrying its unit *and* its direction (`ns` and `B/key` are lower-better,
  `Mops/s` is higher-better). Point-lookup throughput is not printed alongside
  point-lookup latency: they are reciprocals of one measurement pointing in
  opposite directions, and the latency column is the one the comparison divides.
- **Point-lookup comparison** — one row per baseline, so the baseline anchor is
  the row label instead of a `Baseline` cell that moves column-to-column.

Every ratio is `subject ÷ baseline` in the baseline's own unit, and the header
says so — the same division as `results/baseline_vs_libjudy.json`
(`"denominator_arm": "stock"`), so a figure means the same thing here and in
[Measured: libexpanse vs stock libjudy](#measured-libexpanse-vs-stock-libjudy).
On a lower-is-better column a ratio **below** 1.000 is the win; the marker is
chosen from the column's declared direction, never from whether the ratio
exceeds 1. An arm the run did not measure renders as *not measured* — never as
`0.00`, and never as a figure carried in from another run (§8.1).

These tables carry no confidence interval (median of interleaved rounds is not
a sampling distribution), so a ratio inside the ±5% parity band is marked
parity here even where the BCa interval in `results/baseline_vs_libjudy.json`
resolves the same arm to a loss. Pass `--baseline results/baseline_*.json` to
append the interval-bearing section.

### Usage

```bash
# Fast smoke run (< 2s, N = 10,000 keys)
python3 scripts/bench_report.py --quick

# Extended multi-population scaling sweep (N = 10k, 100k, 1M keys)
python3 scripts/bench_report.py --extended

# Microarchitecture target CPU scaling sweep (baseline generic vs x86-64-v2 vs x86-64-v3 vs native)
python3 scripts/bench_report.py --arch-sweep

# Target-specific microarchitecture compilation
python3 scripts/bench_report.py --target-cpu x86-64-v3 --quick

# Full population sweep (N = 1,000,000 keys, all distributions)
python3 scripts/bench_report.py --pop 1000000 --dist all --format markdown

# Single distribution in terminal table format
python3 scripts/bench_report.py --dist random --format table

# Export raw JSON for artifact logging
python3 scripts/bench_report.py --pop 100000 --format json --output bench_results.json
```

### CLI Flags

| Flag | Description | Default |
|---|---|---|
| `--quick` | Fast smoke mode ($N = 10,000$ keys) | `false` |
| `--extended` | Multi-population sweep ($N \in [10\text{k}, 100\text{k}, 1\text{M}]$); combine with `--arch-sweep` for the microarchitecture matrix (the `/bench extended` CI trigger passes both) | `false` |
| `--arch-sweep` | Target CPU microarchitecture sweep (baseline, v2, v3, native) | `false` |
| `--target-cpu <cpu>` | Specific target CPU architecture (e.g. `x86-64-v3`, `native`) | `None` (generic baseline) |
| `--pop <N>` | Target key population | `1,000,000` |
| `--pop-sweep <list>` | Comma-separated populations to sweep (e.g. `10000,100000,1000000`) | `None` |
| `--dist <dist>` | Key distribution (`sequential`, `random`, `clustered`, `sparse`, `all`) | `all` |
| `--format <fmt>` | Output format (`markdown`, `json`, `table`) | `markdown` |
| `--output <file>` | Output destination file path | `stdout` |
| `--rounds <N>` | Interleaved benchmark rounds per arm, per-metric median reported (arm order rotates each round) | `3` |
| `--input <file>` | Render tables from precomputed JSON artifact | `None` |
| `--baseline <file>` | Append the BCa interval table from a `results/baseline_*.json` (see below) | `None` |
| `--self-test` | Run unit-style checks on the rendering helpers (parity band vs legend, ratio direction and marker grading, unmeasured-arm rendering, derived summary) and exit | `false` |

This harness reports the **median of interleaved rounds**. A median of three
rounds is not a sampling distribution, so its tables carry no confidence
interval and cannot on their own support a rule-12 wall-clock claim; the report
says so in print. The interval-bearing arms come from the criterion suites via
`scripts/bench_baseline.py`, and `--baseline` folds that table into the same
report.

## Wall-clock baselines and CI gating (`scripts/bench_baseline.py`)

Rule 12 gates a wall-clock claim on a BCa interval, and rule 15 requires the
number to resolve to a committed artifact. `scripts/bench_baseline.py` is the
path between them:

```
target/criterion/**/<run>/sample.json   ->  per-iteration samples
                                        ->  BCa 95% CI (scripts/bca_bootstrap.py)
                                        ->  results/baseline_<suite>.json
                                        ->  interval table in the PR comment
                                        ->  gate on the interval, not the point
```

### Where the samples come from

Criterion 0.8 writes four files per arm under
`target/criterion/<directory_name>/<run>/`, where `<run>` is `new` for a plain
`cargo bench` and the `--save-baseline` name otherwise (criterion copies `new/`
into the saved directory verbatim):

| File | Contents |
|---|---|
| `benchmark.json` | `group_id`, `function_id`, `value_str`, `throughput`, `full_id`, `directory_name`, `title` |
| `sample.json` | `sampling_mode` (`Linear`/`Flat`), `iters[]`, `times[]` — **the raw data** |
| `estimates.json` | `mean`/`median`/`median_abs_dev`/`slope`/`std_dev`, each with criterion's own bootstrap interval |
| `tukey.json` | four outlier fences |

`times[i]` is the wall time for `iters[i]` iterations, so the per-iteration
sample is `times[i] / iters[i]` — the same quotient criterion analyses
internally. The harvest therefore reproduces criterion's own
`mean.point_estimate` exactly, and asserts that equality per arm: a mismatch
means the on-disk layout moved, and the harvest fails rather than publishing an
interval over misparsed numbers. **No bench had to change to expose samples** —
criterion has always written `sample.json`; nothing read it.

### The artifact

`results/baseline_<suite>.json` (`schema: expanse.baseline.v1`) records, per
arm: the raw `samples_ns`, `n`, `sampling_mode`, the point estimate, the BCa
bounds and width, criterion's own interval for cross-reference, and a `status`.
Above it sit `provenance` (anonymised `host_description`, `commit`, `run_id`,
load average at harvest) and `statistics` (estimator, method, `confidence`,
`num_resamples`, `seed`, `min_n`). The raw samples are kept deliberately: they
make the interval recomputable by anyone with the file, which is what turns a
provenance tag into a verifiable one. `--summary-only` drops them and forfeits
that.

Top-level `results/` is reserved strictly for these CI gate baselines;
domain comparative suite artifacts live in their respective
`docs/benchmarks/<suite>/results/` directories.

`results/quick/` and `results/scratch/` are gitignored per rule 13; the tool
additionally refuses to write a `--fixture` artifact to a canonical
`results/baseline_*.json` path.

### Gating

Verdicts are exactly the rule-12 vocabulary. For a `higher_is_better` metric a
claim passes iff the **CI lower bound** clears the floor; for `lower_is_better`
(criterion's ns/iter) the same rule applied to the interval's unfavourable end
is: pass iff the **CI upper bound** clears the ceiling. Neither gates on the
point estimate.

| Verdict | When |
|---|---|
| `PASS` | the interval's unfavourable bound clears the threshold |
| `INTERMEDIATE_floor_within_ci` | the point clears it, the interval spans it |
| `BOUNDARY_RESULT` | the point does not clear it, the interval spans it |
| `FAIL` | the whole interval is on the failing side |
| `INSUFFICIENT_SAMPLES` | `n` below `--min-n`; reported, never silently passed |

A head-vs-baseline speedup is a ratio of two independently sampled means, so
`--against` uses a two-sample BCa (`bca_bootstrap_ratio_ci_with_method`) and
gates the speedup's CI lower bound against `--floor-speedup`. Speedup is defined
so higher is always better, which makes rule 12 apply verbatim.

### Which construction produced an interval (`ci_method`)

BCa's two corrections can each degenerate on a sample, and
`scripts/bca_bootstrap.py`'s defensive clamps then bound the interval rather
than failing. The clamps land on the right answer, but a three-value return
could not say *which* construction produced the endpoints, so "this is a BCa
interval" was an assumption a reader made rather than something the artifact
stated. The `*_with_method` entry points return that as a fourth value, from the
`CI_METHOD_*` vocabulary:

| `ci_method` | What happened |
|---|---|
| `bca` | neither correction degenerated |
| `bc` | the jackknife acceleration denominator vanished; what remains is Efron's bias-corrected percentile interval, one correction short of BCa |
| `clamped` | a defensive clamp bound the result — the observed statistic sits outside the bootstrap support, or the adjusted-percentile denominator was pinned away from zero |
| `degenerate` | the bootstrap distribution is a single point; both endpoints are that point and the corrections are vacuous rather than wrong |

Precedence is most-degraded-first, so the label names the worst degradation the
sample caused. Every producer records it beside the interval, as
`<prefix>ci_method` next to `<prefix>ci_lower`, or next to a `<prefix>ci: [lo, hi]`
pair — `ci_method`,
`writer_ci_method`, `scaling_factor_c_n_ci_method`, `{role}_ci_method` — and
`null` where no interval was resampled at all (`C(1)` is 1.0 by definition; a
column withheld because the competitor cannot represent the keys has no
interval to label). `scripts/check_bench_provenance.py` holds the census: every
module importing the estimator is declared a producer or exempt with a reason, a
producer cannot call the bare three-value entry point or drop the fourth value,
and an artifact that labels one interval labels all of them.

**Artifacts measured before this existed are not relabelled.** Their intervals
can be recomputed from `rounds_raw`, and they do reproduce exactly — all 1,230
of them, across 32 committed artifacts in five suites, every one labelled `bca` —
but only with CPython's pre-3.12 `sum()` accumulation restored.

That caveat is the reason, and it is worth knowing on its own: **a committed
interval is not interpreter-independent.** CPython 3.12 gave `sum()` Neumaier
compensated summation for floats, which moves `theta_hat = sum(data) / n` by up
to a ULP — and a ULP there moves the bias correction's `less_count`, hence `z0`,
hence the *selected percentile index*, which is a jump rather than a rounding
difference. Recomputing the same 1,230 cells on Python 3.14 with no shim
reproduces 976 and moves 254; most of those move in the last bit, but one
`baseline_concurrent_reads` CI lower bound moves 4.5394 → 4.5349, about 0.1%.

Two consequences. A recomputation script (`art_comparison`'s
`recompute_and_patch_json.py` rewrites its artifacts in place) is **not** a safe
tidy-up pass over published numbers — run it only as part of a re-measurement
published under a fresh provenance tag (§8.7). And backfilling the construction
label into already-published artifacts would mean committing a second
accumulation path for the estimator, which is the duplication #880 removed, in
order to add a field whose derived value is `bca` on every cell. So the label
arrives with each suite's next re-run instead, and the gate's output names the
artifacts still waiting for it.

`--num-resamples` below 1,000 is rejected rather than defaulted around, and
`n < 3` cannot form a jackknife at all — both surface as errors or an explicit
`INSUFFICIENT_SAMPLES` row.

### Stale arms on a persistent runner

The bare-metal runner keeps `target/` between jobs, so `target/criterion` can
hold arms from an earlier suite at an earlier commit. `--newer-than <epoch>`
excludes anything predating the run and names what it skipped; the workflow
stamps that timestamp at the start of the head pass. `--allow-empty` then lets a
suite with no criterion arms say so and write nothing, instead of failing or
publishing someone else's numbers under this run's commit.

### Usage

```bash
# on the reference host, after `cargo bench` has run a criterion suite
python3 scripts/bench_baseline.py --harvest \
    --criterion-dir target/criterion \
    --suite comparative \
    --host-desc "<CPU model> (<threads> threads, <L3> L3, <kernel>)" \
    --run-id "<CI run URL>" \
    --out results/baseline_comparative.json

# render the interval table
python3 scripts/bench_baseline.py --input results/baseline_comparative.json

# gate declared claims, non-zero exit on anything that is not PASS
python3 scripts/bench_baseline.py --input results/baseline_comparative.json \
    --floors docs/benchmarks/floors/<issue>.json --fail-on-gate

# gate a head run's speedup against the committed baseline
python3 scripts/bench_baseline.py --input head.json \
    --against results/baseline_comparative.json --floor-speedup 1.05 --fail-on-gate
```

A floors file declares what the gate stands behind:

```json
{"floors": [{"arm": "map_get/random/1000000/expanse",
             "direction": "lower_is_better",
             "threshold_ns": 95.0,
             "claim": "point lookup stays under the 95 ns/iter ceiling"}]}
```

A floor naming an arm the run did not produce is a `FAIL`, not a skip.

### Populating a baseline

`/bench comparative` (or any suite with criterion arms) harvests automatically:
the bare-metal workflow runs the harvest after the benches, folds the interval
table into the PR comment, and uploads `baseline-<suite>.json` as a workflow
artifact. The maintainer downloads it, moves it to
`results/baseline_<suite>.json`, and commits it in the PR that makes the claim —
the runner cannot commit to a protected branch. `host_description` comes from
the runner's own `lscpu`/`uname` (CPU model and kernel, never a hostname) and
`run_id` is the run URL, satisfying rule 15 on both halves.

## Hardware counters and cache simulation

### What the Callgrind harnesses actually simulate

[#453](https://github.com/orieg/expanse/issues/453) recorded that neither
`instructions.rs` nor `vs_stock.rs` passes `--cache-sim=yes`, and concluded the
L1/LL/RAM columns had never existed. The first half is true of the harness
sources. The conclusion is not: **iai-callgrind's runner defaults cache
simulation on** — `defaults::CACHE_SIM = true` in `iai-callgrind-runner`, which
this workspace pins at 0.16 — so callgrind has been running with it the whole
time. The columns are in `perf_report.py`'s *Callgrind-Modeled Memory Hierarchy
Simulation* section of every PR comment, and `Estimated Cycles` has been the
weighted `L1 hits + 5·LL hits + 35·RAM hits` figure rather than a copy of the
instruction count, which is what the two columns differing shows.

Both harnesses now pass `--cache-sim=yes` explicitly. That changes no number and
costs nothing — it is the value already in force — and it stops the instrument
being an inherited dependency default that a version bump could flip silently.

The simulated hierarchy is fixed by the runner and is **not the host's**:

| Level | Modelled as |
|---|---|
| I1 / D1 | 32 KiB, 8-way, 64-byte lines |
| LL | 8 MiB, 16-way, 64-byte lines |

Fixed sizes are deliberate — they are what makes a count comparable between a
CI runner and the reference host. They are also the boundary of what this
instrument can be asked. A question about a *real* last-level cache — where the
L3 cliff sits on a 30 MiB part, whether a population straddles it
— is not answerable from a
model of an 8 MiB one. That needs hardware counters.

### Dependent node visits per probe (`descent-visits`, Refs #1249)

Callgrind counts executed instructions, not the length of a lookup's chain of
dependent loads. Two records of that chain exist. `probe_visits` is a walker in
`validate.rs` that mirrors `get` and `contains` (example `probe_visits`). The
`descent-visits` feature compiles per-thread counters into the real descent
itself — the shared walks behind `get::get_map` and `get::test_set`, and the
root-leaf arms of `ExpanseMap::get` and `ExpanseSet::contains` — read through
`descent_visits::measure`. Without the feature every counting site expands to
no tokens, and the default build's assembly is unchanged apart from panic
location line numbers.

`tests/test_descent_visits.rs` pins the real descent's counts per node form
and asserts the real descent and the walker agree on every probe of the
`instructions.rs` lookup distributions, so a change to either that the other
does not mirror fails a test. The batched, `get_slot_ptr`, navigation and
32-bit walks are not instrumented.

```bash
cargo run --release -p expanse-trie --features descent-visits --example descent_visits
```

prints visits per probe for the `map_get` and `set_contains` arms of
`instructions.rs`, split into hits and misses, and exits non-zero on any
walker disagreement. The figure is diagnostic only: it is not a gate and is not
cited until compared with wall clock across the `map_get` distributions on the
reference host.

### Branch simulation (`EXPANSE_BRANCH_SIM=1`)

`--branch-sim=yes` has no runner default and is opt-in:

```bash
# default: the modelled cache columns, no branch-predictor columns
cargo bench --bench instructions -p expanse-trie

# diagnostic: adds Bc / Bcm / Bi / Bim
EXPANSE_BRANCH_SIM=1 cargo bench --bench instructions -p expanse-trie
```

It is off by default because it adds a predictor simulation on top of
callgrind's own slowdown and the regression pass needs no branch column: that
pass is gated on instructions retired, which are identical either way. An
unrecognised value of the variable is fatal rather than ignored — a mistyped
`EXPANSE_BRANCH_SIM=yes` that quietly produced a run with no branch columns
would be a run published as a misprediction measurement that never simulated a
predictor.

*(unverified until a run on the reference host: neither valgrind nor callgrind
runs on arm64 macOS, so the exact column set iai-callgrind renders with branch
simulation on has not been observed here — only the flag it passes. The
cache-simulation half above is not a prediction: it is read off the CI
comment.)*

**What Callgrind simulation can answer:** whether a change moves modelled cache
traffic, exactly and reproducibly, on a hierarchy that is the same everywhere.
**What it cannot:** anything about the real machine. The model has no
prefetcher, no memory-level parallelism, no TLB, no frequency scaling, and an LL
that is not the host's. Rule 0c already says the derived cycle estimate is an
alarm and not an adjudicator; the same applies to every column the simulator
produces.

### Hardware counters (`scripts/perf_counters.py`)

`perf stat` over the random point-lookup path, on the bare-metal reference host:

```text
/benchmark point_lookup_counters
```

or directly on that host, after `cargo build --release -p expanse-trie --example perf_point_lookup`:

```bash
python3 scripts/perf_counters.py --pops 262144,1048576,4194304 --runs 10
```

The workload is `crates/expanse/examples/perf_point_lookup.rs`: uniform-random
64-bit keys, every key probed once per pass in an order that is not the build
order, at 100% and 50% hit rates, with misses drawn from an independent PRNG
stream and checked absent. `perf stat` counts a whole process and cannot
bracket a region inside one the way iai-callgrind's `setup =` does, so the
binary runs in two phases — `build` stops after the structure and the probe
vector are built, `probe` continues into the probe loop — and the driver
reports `probe - build`. That differencing is the instrument's main limitation:
two processes do not cancel exactly, which is why every figure carries a BCa
95% interval over paired runs rather than a single number, and why the per-run
values are kept in the JSON artifact so any interval can be recomputed.

`--workload colour_map` wraps `crates/expanse-capi/examples/colour_map.rs`
instead (#1682), built with `cargo build --release -p expanse-capi --example
colour_map`: MariaDB OQGraph's two-bit colour map, one breadth-first search's
Judy1 calls recorded as a tape and replayed against fresh arrays, through stock
libjudy (`stock`) or `libexpanse` (`expanse_dl`, which needs `EXPANSE_CDYLIB`).
`build` records the tape and resolves the library; `probe` also replays it, so
`probe - build` is the replay. `--pops` is the vertex count (default 10k and
100k) and `--hit-pcts` must stay 100, because a test hits as the search makes
it. The same binary without `EXPANSE_PERF_PHASE` is the wall-clock harness:
interleaved rounds, a paired `expanse_dl / stock` ratio per round, written for
`scripts/bca_bootstrap.py`. The `judy1_colour_*` arms of `vs_stock` count the
same tape's instructions.

Counter availability is probed per event against the host **and against the PMU
the run counts on**, and the unavailable ones are listed in the report rather
than left as gaps in the table. `cycle_activity.stalls_l3_miss`,
`mem_load_retired.l3_miss` and `br_misp_retired.all_branches` are Intel-specific
and do not exist on other microarchitectures; on a hybrid Intel part the first
two are P-core-only, so availability is a property of the (event, PMU) pair and
an event the selected PMU serves is never written off because the other PMU
reported `<not supported>`. A host where `perf` is absent, or where the kernel
refuses to open a counter, stops the run with the cause and the fix named — it
never produces a report that reads as complete.

Availability alone does not make an event trustworthy inside the set. `perf`
can return a count of 0 at 100% running, with no `<not counted>` marker, for
an event it programmed beside others: on the reference host's P-cores
`cycle_activity.stalls_l3_miss` does so once five or more other
general-purpose-counter events share the PMU, whatever the order. So after the
per-event probe the driver counts the whole available set once over the same
probe, and an event that counted on its own but reads exactly 0 together is
moved to the unavailable list with both counts named; count it in a smaller
`--events` set. During the sweep, a counter whose raw count is 0 in every run of
both phases is reported as not counted, with no point and no interval, never as
a measured 0.

The driver only ever counts a process it starts itself. That is the per-process
path, which `kernel.perf_event_paranoid = 1` permits; the stricter gate governs
system-wide counting, which this does not do, so a refused counter and a raised
paranoid level are not interchangeable diagnoses. An event that `perf` counted
but whose name the driver could not match is reported as an event-naming
mismatch and explicitly not as a permissions problem — prescribing `setcap` for
that case sends the reader to reconfigure a host that was never misconfigured.

**Hybrid CPUs.** The reference host is an Alder-Lake-class part with two core
PMUs — `cpu_core` (P-cores) and `cpu_atom` (E-cores). `perf` answers one
requested event with one row per PMU (`cpu_core/instructions/`,
`cpu_atom/instructions/`) and emits no row under the bare event name. Those two
rows count two different microarchitectures over two different sets of cores, so
the driver never sums them: it selects one core PMU (`--pmu`, defaulting to the
performance-core PMU), confines the workload to that PMU's CPUs with `taskset`,
reads only that PMU's rows, and names the PMU, its CPU list and the pin command
in the JSON artifact and in the rendered table header. The pin is what makes the
number comparable between runs — unpinned, the scheduler is free to move a
single-threaded workload onto the other core type mid-run, where the selected
PMU stops counting it and the total silently under-reports. A sibling core PMU
that reports non-zero work while the pin is in force stops the run: the pin did
not hold, so the counts straddle two machines and describe neither. Measuring
the other core type is a separate, separately-labelled run (`--pmu cpu_atom`).

*(unverified until a run on the reference host: `perf` is Linux-only, so on a
macOS development machine the driver refuses to run rather than approximating
one. Covered by `--self-test` against recorded fixtures, and run in the `lint`
job: CSV parsing including the PMU-qualified event names a hybrid host emits,
PMU selection and its refusal to guess, the pin-integrity check, the "an
unsupported counter is `None`, never `0`" rule, the separation of a refused
counter from an unmatched event name, and the rendering. Settled by the first
`point_lookup_counters` run on that host and by nothing before it: that
`taskset` pins as intended under its kernel, the exact CSV `perf` there emits
for each requested event, per-PMU counter availability, and the size of the
`probe - build` residual.)*

**What it can answer:** whether a change moves cycles, cache line fills,
translation misses, stall cycles or branch mispredictions on this path, with an
interval. **What it cannot:** decide anything by itself. Counters are sampled,
not deterministic; a claim needs the interval, and per rule 2 a contaminated
host invalidates the run regardless of what the counters say.

## Reading perf results in a PR

Every pull request gets a single updating comment from the `instruction-counts` job, featuring three distinct comparisons:

1. **Head-to-Head Standard Baselines** (generated via `scripts/bench_report.py`):
   Instant comparative breakdown of point lookup hit latency (ns/op), lookup throughput (Mops/s), and full iteration (Mops/s) against `hashbrown::HashMap` and `std::collections::BTreeMap` across sequential, random, and clustered distributions.
2. **vs stock libjudy** (leads the instruction report): identical C ABI calls and
   key streams through libexpanse and through a `dlopen`'d stock
   libjudy, in instructions retired (`crates/expanse-capi/benches/vs_stock.rs`).
   This is the drop-in question — is the replacement competitive — and
   it is the project's headline claim. Ratio below 1.00 means libexpanse
   does less work.
3. **vs the merge base**: the same engine measured against its own
   merge-base commit on the base branch (`crates/expanse/benches/instructions.rs` via `--save-baseline=main_base` and `--baseline=main_base`). This is
   the regression question — did this change make the engine do more
   work — reported at Callgrind's deterministic `0.1%` measurement
   resolution. The **automated gate** (`scripts/perf_report.py
   --fail-on-regression`) fails the job at a `>5%` single-worst regression
   or ≥2 arms regressed above the `0.5%` noise floor; anything above
   `0.1%` remains a *review* blocker per AGENTS.md §6, and the only
   automated override is a literal `allow-regression: <reason>` line in
   the PR body.

All three tables are paired with collapsed sections for cache line / RAM traffic breakdowns and the deterministic bytes/key allocator memory budget tables.

---

## Callgrind Benchmark Suite Catalog (`crates/expanse/benches/instructions.rs`)

The deterministic Callgrind matrix evaluates instructions retired and cache line traffic across all engine operations and key distributions (50,000 keys per benchmark):

### 1. Operations Evaluated

| Benchmark Arm | Operation Description | Measured Scope & Invariants |
|---|---|---|
| `map_insert/*` | Cold insertion into `ExpanseMap` | Evaluates allocation, compression ladder climbs, and leaf building. Key generation is isolated in `setup`. |
| `set_insert/*` | Cold insertion into `ExpanseSet` | Evaluates bitset transitions, immediate-edge packaging, and `FullExpanse` upgrades. |
| `map_ins_slot/*` | Single-walk `JudyLIns` slot insertion | Measures the fused `locate_or_insert` path returning a writable value pointer. |
| `map_get/*` | Point lookup on prebuilt map | Evaluates pointer descent and leaf probe without measuring structure teardown (`core::mem::forget`). |
| `set_contains/*` | Point membership on prebuilt set | Evaluates bitset testing and immediate matching. |
| `map_get_batch/*` | Batched point lookup, same map and probe order as `map_get` | Evaluates the interleaved descent ([ALGORITHMS.md](ALGORITHMS.md) §4c). **A higher count than `map_get` is the expected shape**: the path overlaps dependent misses rather than removing work, so this arm reports the overlap's instruction cost and wall clock decides it. |
| `set_contains_batch/*` | Batched membership, twin of `set_contains` | As above, set flavor. |
| `map_churn/*` | Steady-state upsert/insert/delete mix | Crosses capacity-class boundaries in steady state (`k ^ 1` fresh neighbor insertion and removal). |
| `map_remove/*` | Key removal and tree condensation | Evaluates 1-index hysteresis and node compaction back down the compression ladder. |
| `map_iterate/*` | Full-order traversal | Measures iterator state machine and stackless trie traversal. |
| `map_iterate_batched/*` · `set_iterate_batched/*` | The same walks through `iter_batched()` (#1871, #1923) | A 64-entry inline buffer (`iter_batch::DEFAULT_BATCH`; split key and value arrays on `MapIterBatched`) read by `next()` and an out-of-line `refill`; compared cell by cell with `map_iterate` / `set_iterate`. |
| `set_or_count/*` · `set_or_count_batched/*` | Union cardinality by a `Peekable` merge of two sets' ascending iterators | The composed-operation shape #1871 needs `next()` to stay small for; the first arm drives `iter()`, the second `iter_batched()`, over the same pair. |
| `map_clone/*` · `set_clone/*` | Deep-copy snapshot (`Clone`, #1103) of a prebuilt 50k-key map or set | Ordered iteration plus an ascending rebuild (the map through the sequential-run insert bypass, the set through `from_sorted_iter`); the cost of a checkpoint snapshot per key. |
| `set_rebuild_drained/*` · `map_rebuild_drained/*` | `clone()` of the `*_remove_partial` tree after its removes (200k grown, 62.5k kept), then drop of the drained tree | The rebuild arm of the remove-retention census ([`remove_retention/README.md`](benchmarks/remove_retention/README.md), "Allocator census and rebuild"): the copy's iteration and build plus the old tree's free, per surviving key. |
| `set_compact_drained/*` · `map_compact_drained/*` | `compact()` of the `*_remove_partial` tree after its removes (200k grown, 62.5k kept), in place | The compact arm of the remove-retention suite ([`remove_retention/METHODOLOGY.md`](benchmarks/remove_retention/METHODOLOGY.md) §12): the ordered walk, the bottom-up build of the new tree (the set through `from_sorted_iter`'s builder, the map through its bulk builder) and the drop of the old one. G-cost compares it with the rebuild arm of the same run. |
| `map_nav/*` | Ordered navigation (`next_at_or_after`) | Evaluates cursor bounding and successor searching across multi-level branches. |
| `map_prev/*` | Strict predecessor (`prev_before`) from each present key | The backtracking path: a probe that is its terminal's smallest key descends a sibling subtree to its maximum. The single-threaded reference for #900's optimistic ordered reads. |
| `set_nav/*` · `set_prev/*` | `next_at_or_after` and `prev_before` from each present key of an `ExpanseSet` | The set twins of `map_nav` and `map_prev` (#900), same keys, probe stream and ops count: the single-threaded references for a set reader's ordered reads (#1194). |
| `map32_nav/*` · `map32_prev/*` | 32-bit `next_at_or_after` and `prev_before` from each `keys32` probe | The 32-bit twins of `map_nav` and `map_prev`. |
| `sync_map_prev_locked/*` | `prev_before` on `SyncExpanseMap` through `with_locked` | The only ordered route on the concurrent map before #900; the optimistic reads are compared against it. |
| `sync_map_prev/*` | `prev_before` through a `SyncExpanseMap` reader handle, by the validated ordered walk | The optimistic ordered read (#900); prediction P12.3 compares it with `sync_map_prev_locked` on the same head. |
| `sync_set_prev_locked/*` | `prev_before` on `SyncExpanseSet` through `with_locked`, from each present key | The locked ordered route on the concurrent set (#900); the set twin of `sync_map_prev_locked` and the comparator of `sync_set_prev`. `leaf` (a set held in the root leaf, 24 keys cycled) and `immed` (a tree whose 4,167 terminals are all immediates) are the tiny-set shapes; each asserts its node form in setup. |
| `sync_set_next_after_scan_locked/*` | Full ascending scan of a `SyncExpanseSet`, `first` then `next_after`, each call through `with_locked` | The per-element baseline for a set reader's `next_after` (#900): the scan of `sync_set_next_after_scan` with every call under the lock. |
| `sync_set_prev/*` | `prev_before` through a `SetReader` handle, by the validated ordered walk, over the keys and probe stream of `sync_set_prev_locked` | The optimistic ordered read on the set (#1194); prediction P36.2 (`docs/benchmarks/concurrency/METHODOLOGY.md` §36.5) compares each of `random`, `leaf` and `immed` with its `_locked` twin on the same head. |
| `sync_set_next_after_scan/*` | Full ascending scan of a `SyncExpanseSet` through a `SetReader` handle, `first` then one `next_after` per key | The optimistic twin of `sync_set_next_after_scan_locked` (#1194), the other three cells of P36.2; the set twin of `sync_map_next_after_scan`. |
| `map_cursor_scan/*` | Full forward scan of a prebuilt map through `MapCursor::next` | The single-threaded reference for a concurrent batch cursor (#1142); asserts every entry is visited once. |
| `map_range_cursor_scan/*` | Full forward scan of a prebuilt map through `MapRangeCursor::next` | The bounded reference for `MapRangeCursor` (#1142); asserts every entry is visited once under range bounds. |
| `sync_map_next_after_scan/*` | Full ascending scan of a `SyncExpanseMap` by `first` then `next_after` on a reader handle | One pin, version sample and root descent per entry: the per-element baseline a concurrent batch cursor is predicted against (#1142). |
| `sync_map_scan/*` | Full ascending scan of a `SyncExpanseMap` through the validated batch cursor | The batch cursor (#1142); in Stage 1 baseline, falls back to ordered reads. |
| `sync_strmap_scan_locked/*` | Full ascending scan of a `SyncExpanseStrMap` through `with_locked` and `StrCursor::next` | Today's only route for an ordered string scan on a shared map (#1143); acquires the writer lock and quiesces writers. |
| `sync_strmap_next_after_scan_locked/*` | Full ascending scan of a `SyncExpanseStrMap` through `with_locked`, `first` then `next_after` per entry | The per-element baseline for the string point ops (#1143): one root descent and one result-key allocation per entry under the writer lock; same keys and ops count as `sync_strmap_scan_locked`. |
| `sync_strmap_scan_pointops/*` | Full ascending scan of a `SyncExpanseStrMap` through one `StrReader`, `first` then `next_after` per entry | The validated string point ops (#1143): one optimistic root descent with a retained read set and one result-key allocation per entry, no writer lock; same keys and ops count as `sync_strmap_scan_locked`. Named by `docs/benchmarks/concurrency/METHODOLOGY.md` §33.7.7; `sync_strmap_scan` stays the batch cursor's arm. |
| `sync_strmap_short_scan/*` | `SHORT_SCANS` (1,000) short scans of a `SyncExpanseStrMap` over 50k 22-byte `user<18 digits>` keys: a fresh `StrReader::cursor`, `advance_to` a population key, then `limit` reads, `limit` uniform on 1..=100 (YCSB workload E) | The short-scan shape of #1645: each scan's one refill copies min(256, 4096 / 22) = 186 entries whatever `limit` is (fewer only for a start within 186 keys of the last). Counted per scan, the unit a refill cap would change; asserts the records read equal the setup's total. |
| `sync_strmap_short_scan_capped/*` | The same scans with `SyncStrMapCursor::set_batch_cap(limit)` set before `advance_to` | The falsifier #1645 names: each scan's one refill copies `limit` entries, every one of which it reads. Same setup, ops count and assertion as `sync_strmap_short_scan`, so the two arms' difference is the refill cap alone. |
| `map_count_below/*` · `set_count_below/*` | `count_below` (rank) from each present key | `nav::count_below`, summing sibling `pop0` down the descent; the plain-engine control for the concurrent count arms (#1144). |
| `map_count_range/*` · `set_count_range/*` | `count_range` (inclusive count) over 50k ranges: `short` (a probe to the key 15 ranks above), `pair` (two consecutive shuffled probes, the `judyl_count_*` shape of `vs_stock.rs`), `whole` (`0..=u64::MAX`) | `JudyLCount` / `Judy1Count` in the engine: today two `nav::count_below` descents and one point lookup per call; the total is checked against ranks taken in setup. |
| `sync_map_count_locked/*` | `count_below` through `with_locked`, no writes | The lock, the writer quiesce and the count, with the dirty mask clean after setup's fold (#1144). |
| `sync_map_write_twin/*` | Insert an absent key and remove it | The writes of `sync_map_count_after_write` without its count (#1144). |
| `sync_map_count_after_write/*` | Insert an absent key, `count_below` through `with_locked`, remove it | Minus `sync_map_count_locked` and `sync_map_write_twin` (same probe and absent-key streams, `COUNT_OPS` = 1,000 steps each), the fold of the ancestor `pop0` the writes left stale (#1144). |

### 2. Key Distributions & Targeted Node Forms

| Distribution Name | Pattern Generation | Targeted Compression Forms & Algorithms Exercised |
|---|---|---|
| `sequential` | Contiguous integers: `0..50000` | Exercises monotonic append fast paths, `LeafB1` (256-bit bitmaps), and level 1 `FullExpanse` transitions. |
| `random` | 64-bit uniform pseudorandom keys | Exercises 6-byte immediates (~66% of terminals), linear `Leaf6` leaves, and multi-level `BranchL3`/`BranchL7` fanouts. |
| `clustered` | Runs of 256 keys with shared 56-bit prefixes | Exercises narrow-pointer skip decoding and branch placement at divergence levels. |
| `small` | Modular keys: `(i % 12) \| ((i / 12) << 32)` | Exercises root leaves ($\text{pop} \le 31$) and compact immediates. |
| `dense_leaf` | Runs of 32 keys sharing prefixes | Crosses `LEAF_CAP` (25) to exercise `LeafB1` (256-bit bitmap leaves at level 1). |
| `linear_leaf` | Runs of 15 keys sharing prefixes | Locks population into the 16-slot capacity class ($13 \le \text{pop} \le 16$) to exercise 128-bit AVX2/SSE2 vector search and `lower_bound` scans in `Leaf1`. |
| `one_top_byte` | 64-bit uniform keys under one top byte: `0xA5 << 56 \| (r >> 8)` | Every key shares `digit(key, 8)`, so the concurrent map's per-top-digit dirty mask has one bit for the whole population (#1144): each count after a write refolds the whole tree. |

### 3. Arm Inventory (generated)

<!-- BEGIN ARM INVENTORY TABLE (generated by scripts/check_bench_shapes.py --write) -->

Every deterministic Callgrind arm, and the ops count `perf_report.py` divides it by. Generated by `python3 scripts/check_bench_shapes.py --write`; do not hand-edit.

**`N` is keys, not engine calls.** It is the arm's operation count, which is what `Ins / Op` divides by. How often an operation reaches a given engine function is a separate question — for inserts, [ALGORITHMS.md](ALGORITHMS.md) §3.2.

#### [`crates/expanse-capi/benches/smoke_instructions.rs`](../crates/expanse-capi/benches/smoke_instructions.rs)

| Group | Benchmark | Arms | `N` per arm |
|---|---|---|---:|
| `smoke_capi_cost` | `judy1_set` | `sequential`, `random`, `clustered` | 10,000 |
| `smoke_capi_cost` | `judy1_test` | `sequential`, `random`, `clustered` | 10,000 |
| `smoke_capi_cost` | `judyl_get` | `sequential`, `random`, `clustered` | 10,000 |
| `smoke_capi_cost` | `judyl_insert` | `sequential`, `random`, `clustered` | 10,000 |
| `smoke_capi_cost` | `judysl_get` | `routes` | 10,000 |
| `smoke_capi_cost` | `judysl_insert` | `routes` | 10,000 |

#### [`crates/expanse-capi/benches/vs_stock.rs`](../crates/expanse-capi/benches/vs_stock.rs)

| Group | Benchmark | Arms | `N` per arm |
|---|---|---|---:|
| `vs_stock` | `judy1_by_count_expanse` | `random` | 30,000 |
| `vs_stock` | `judy1_by_count_expanse_dl` | `random` | 30,000 |
| `vs_stock` | `judy1_by_count_stock` | `random` | 30,000 |
| `vs_stock` | `judy1_colour_expanse` | `n10k`, `n100k` | `n10k` 120,002, `n100k` 1,200,002 |
| `vs_stock` | `judy1_colour_expanse_dl` | `n10k`, `n100k` | `n10k` 120,002, `n100k` 1,200,002 |
| `vs_stock` | `judy1_colour_stock` | `n10k`, `n100k` | `n10k` 120,002, `n100k` 1,200,002 |
| `vs_stock` | `judy1_count_expanse` | `random` | 30,000 |
| `vs_stock` | `judy1_count_expanse_dl` | `random` | 30,000 |
| `vs_stock` | `judy1_count_stock` | `random` | 30,000 |
| `vs_stock` | `judy1_first_empty_expanse` | `clustered` | 469 |
| `vs_stock` | `judy1_first_empty_expanse_dl` | `clustered` | 469 |
| `vs_stock` | `judy1_first_empty_stock` | `clustered` | 469 |
| `vs_stock` | `judy1_first_expanse` | `random` | 30,000 |
| `vs_stock` | `judy1_first_expanse_dl` | `random` | 30,000 |
| `vs_stock` | `judy1_first_stock` | `random` | 30,000 |
| `vs_stock` | `judy1_free_expanse` | `random` | 30,000 |
| `vs_stock` | `judy1_free_expanse_dl` | `random` | 30,000 |
| `vs_stock` | `judy1_free_stock` | `random` | 30,000 |
| `vs_stock` | `judy1_last_empty_expanse` | `clustered` | 469 |
| `vs_stock` | `judy1_last_empty_expanse_dl` | `clustered` | 469 |
| `vs_stock` | `judy1_last_empty_stock` | `clustered` | 469 |
| `vs_stock` | `judy1_last_expanse` | `random` | 30,000 |
| `vs_stock` | `judy1_last_expanse_dl` | `random` | 30,000 |
| `vs_stock` | `judy1_last_stock` | `random` | 30,000 |
| `vs_stock` | `judy1_next_empty_expanse` | `clustered` | 469 |
| `vs_stock` | `judy1_next_empty_expanse_dl` | `clustered` | 469 |
| `vs_stock` | `judy1_next_empty_stock` | `clustered` | 469 |
| `vs_stock` | `judy1_next_expanse` | `random` | 30,000 |
| `vs_stock` | `judy1_next_expanse_dl` | `random` | 30,000 |
| `vs_stock` | `judy1_next_stock` | `random` | 30,000 |
| `vs_stock` | `judy1_prev_empty_expanse` | `clustered` | 469 |
| `vs_stock` | `judy1_prev_empty_expanse_dl` | `clustered` | 469 |
| `vs_stock` | `judy1_prev_empty_stock` | `clustered` | 469 |
| `vs_stock` | `judy1_prev_expanse` | `random` | 30,000 |
| `vs_stock` | `judy1_prev_expanse_dl` | `random` | 30,000 |
| `vs_stock` | `judy1_prev_stock` | `random` | 30,000 |
| `vs_stock` | `judy1_set_expanse` | `random`, `clustered` | 30,000 |
| `vs_stock` | `judy1_set_expanse_dl` | `random`, `clustered` | 30,000 |
| `vs_stock` | `judy1_set_stock` | `random`, `clustered` | 30,000 |
| `vs_stock` | `judy1_test_expanse` | `random` | 30,000 |
| `vs_stock` | `judy1_test_expanse_dl` | `random` | 30,000 |
| `vs_stock` | `judy1_test_stock` | `random` | 30,000 |
| `vs_stock` | `judy1_unset_expanse` | `random`, `clustered` | 30,000 |
| `vs_stock` | `judy1_unset_expanse_dl` | `random`, `clustered` | 30,000 |
| `vs_stock` | `judy1_unset_stock` | `random`, `clustered` | 30,000 |
| `vs_stock` | `judyhs_del_expanse` | `fixed8` | 30,000 |
| `vs_stock` | `judyhs_del_expanse_dl` | `fixed8` | 30,000 |
| `vs_stock` | `judyhs_del_stock` | `fixed8` | 30,000 |
| `vs_stock` | `judyhs_get_expanse` | `fixed8` | 60,000 |
| `vs_stock` | `judyhs_get_expanse_dl` | `fixed8` | 60,000 |
| `vs_stock` | `judyhs_get_stock` | `fixed8` | 60,000 |
| `vs_stock` | `judyhs_insert_expanse` | `fixed8` | 30,000 |
| `vs_stock` | `judyhs_insert_expanse_dl` | `fixed8` | 30,000 |
| `vs_stock` | `judyhs_insert_stock` | `fixed8` | 30,000 |
| `vs_stock` | `judyhs_long_del_expanse` | `routes` | 30,000 |
| `vs_stock` | `judyhs_long_del_expanse_dl` | `routes` | 30,000 |
| `vs_stock` | `judyhs_long_del_stock` | `routes` | 30,000 |
| `vs_stock` | `judyhs_long_get_expanse` | `routes` | 60,000 |
| `vs_stock` | `judyhs_long_get_expanse_dl` | `routes` | 60,000 |
| `vs_stock` | `judyhs_long_get_stock` | `routes` | 60,000 |
| `vs_stock` | `judyhs_long_insert_expanse` | `routes` | 30,000 |
| `vs_stock` | `judyhs_long_insert_expanse_dl` | `routes` | 30,000 |
| `vs_stock` | `judyhs_long_insert_stock` | `routes` | 30,000 |
| `vs_stock` | `judyl_by_count_expanse` | `random` | 30,000 |
| `vs_stock` | `judyl_by_count_expanse_dl` | `random` | 30,000 |
| `vs_stock` | `judyl_by_count_stock` | `random` | 30,000 |
| `vs_stock` | `judyl_churn_expanse` | `random` | 30,000 |
| `vs_stock` | `judyl_churn_expanse_dl` | `random` | 30,000 |
| `vs_stock` | `judyl_churn_stock` | `random` | 30,000 |
| `vs_stock` | `judyl_count_expanse` | `random` | 30,000 |
| `vs_stock` | `judyl_count_expanse_dl` | `random` | 30,000 |
| `vs_stock` | `judyl_count_stock` | `random` | 30,000 |
| `vs_stock` | `judyl_del_expanse` | `random`, `clustered` | 30,000 |
| `vs_stock` | `judyl_del_expanse_dl` | `random`, `clustered` | 30,000 |
| `vs_stock` | `judyl_del_stock` | `random`, `clustered` | 30,000 |
| `vs_stock` | `judyl_first_empty_expanse` | `clustered` | 469 |
| `vs_stock` | `judyl_first_empty_expanse_dl` | `clustered` | 469 |
| `vs_stock` | `judyl_first_empty_stock` | `clustered` | 469 |
| `vs_stock` | `judyl_first_expanse` | `random` | 30,000 |
| `vs_stock` | `judyl_first_expanse_dl` | `random` | 30,000 |
| `vs_stock` | `judyl_first_stock` | `random` | 30,000 |
| `vs_stock` | `judyl_free_expanse` | `random` | 30,000 |
| `vs_stock` | `judyl_free_expanse_dl` | `random` | 30,000 |
| `vs_stock` | `judyl_free_stock` | `random` | 30,000 |
| `vs_stock` | `judyl_get_expanse` | `sequential`, `random`, `clustered`, `random_big` | `sequential` 30,000, `random` 30,000, `clustered` 30,000, `random_big` 1,500,000 |
| `vs_stock` | `judyl_get_expanse_dl` | `sequential`, `random`, `clustered`, `random_big` | `sequential` 30,000, `random` 30,000, `clustered` 30,000, `random_big` 1,500,000 |
| `vs_stock` | `judyl_get_stock` | `sequential`, `random`, `clustered`, `random_big` | `sequential` 30,000, `random` 30,000, `clustered` 30,000, `random_big` 1,500,000 |
| `vs_stock` | `judyl_insert_expanse` | `sequential`, `random`, `clustered` | 30,000 |
| `vs_stock` | `judyl_insert_expanse_dl` | `sequential`, `random`, `clustered` | 30,000 |
| `vs_stock` | `judyl_insert_stock` | `sequential`, `random`, `clustered` | 30,000 |
| `vs_stock` | `judyl_last_empty_expanse` | `clustered` | 469 |
| `vs_stock` | `judyl_last_empty_expanse_dl` | `clustered` | 469 |
| `vs_stock` | `judyl_last_empty_stock` | `clustered` | 469 |
| `vs_stock` | `judyl_last_expanse` | `random` | 30,000 |
| `vs_stock` | `judyl_last_expanse_dl` | `random` | 30,000 |
| `vs_stock` | `judyl_last_stock` | `random` | 30,000 |
| `vs_stock` | `judyl_next_empty_expanse` | `clustered` | 469 |
| `vs_stock` | `judyl_next_empty_expanse_dl` | `clustered` | 469 |
| `vs_stock` | `judyl_next_empty_stock` | `clustered` | 469 |
| `vs_stock` | `judyl_next_expanse` | `random` | 30,000 |
| `vs_stock` | `judyl_next_expanse_dl` | `random` | 30,000 |
| `vs_stock` | `judyl_next_stock` | `random` | 30,000 |
| `vs_stock` | `judyl_prev_empty_expanse` | `clustered` | 469 |
| `vs_stock` | `judyl_prev_empty_expanse_dl` | `clustered` | 469 |
| `vs_stock` | `judyl_prev_empty_stock` | `clustered` | 469 |
| `vs_stock` | `judyl_prev_expanse` | `sequential`, `random`, `clustered` | 30,000 |
| `vs_stock` | `judyl_prev_expanse_dl` | `sequential`, `random`, `clustered` | 30,000 |
| `vs_stock` | `judyl_prev_stock` | `sequential`, `random`, `clustered` | 30,000 |
| `vs_stock` | `judyl_small_array_expanse` | `k1`, `k10`, `k20`, `k31`, `k32`, `k64` | 1,000 |
| `vs_stock` | `judyl_small_array_expanse_dl` | `k1`, `k10`, `k20`, `k31`, `k32`, `k64` | 1,000 |
| `vs_stock` | `judyl_small_array_stock` | `k1`, `k10`, `k20`, `k31`, `k32`, `k64` | 1,000 |
| `vs_stock` | `judysl_del_expanse` | `random` | 30,000 |
| `vs_stock` | `judysl_del_expanse_dl` | `random` | 30,000 |
| `vs_stock` | `judysl_del_stock` | `random` | 30,000 |
| `vs_stock` | `judysl_first_expanse` | `random` | 30,000 |
| `vs_stock` | `judysl_first_expanse_dl` | `random` | 30,000 |
| `vs_stock` | `judysl_first_stock` | `random` | 30,000 |
| `vs_stock` | `judysl_free_expanse` | `random` | 30,000 |
| `vs_stock` | `judysl_free_expanse_dl` | `random` | 30,000 |
| `vs_stock` | `judysl_free_stock` | `random` | 30,000 |
| `vs_stock` | `judysl_get_expanse` | `sequential`, `random`, `clustered` | 30,000 |
| `vs_stock` | `judysl_get_expanse_dl` | `sequential`, `random`, `clustered` | 30,000 |
| `vs_stock` | `judysl_get_stock` | `sequential`, `random`, `clustered` | 30,000 |
| `vs_stock` | `judysl_insert_expanse` | `sequential`, `random`, `clustered` | 30,000 |
| `vs_stock` | `judysl_insert_expanse_dl` | `sequential`, `random`, `clustered` | 30,000 |
| `vs_stock` | `judysl_insert_stock` | `sequential`, `random`, `clustered` | 30,000 |
| `vs_stock` | `judysl_last_expanse` | `random` | 30,000 |
| `vs_stock` | `judysl_last_expanse_dl` | `random` | 30,000 |
| `vs_stock` | `judysl_last_stock` | `random` | 30,000 |
| `vs_stock` | `judysl_next_expanse` | `random` | 30,000 |
| `vs_stock` | `judysl_next_expanse_dl` | `random` | 30,000 |
| `vs_stock` | `judysl_next_stock` | `random` | 30,000 |
| `vs_stock` | `judysl_prev_expanse` | `random` | 30,000 |
| `vs_stock` | `judysl_prev_expanse_dl` | `random` | 30,000 |
| `vs_stock` | `judysl_prev_stock` | `random` | 30,000 |

#### [`crates/expanse/benches/instructions.rs`](../crates/expanse/benches/instructions.rs)

| Group | Benchmark | Arms | `N` per arm |
|---|---|---|---:|
| `cost` | `blobmap32_scan` | `ipv4_routes` | 2,000 |
| `cost` | `blobmap_churn` | `random` | 50,000 |
| `cost` | `blobmap_compact` | `random` | 50,000 |
| `cost` | `blobmap_get` | `random` | 50,000 |
| `cost` | `blobmap_insert` | `random` | 50,000 |
| `cost` | `blobmap_insert_inline` | `random` | 50,000 |
| `cost` | `blobmap_insert_reclaiming` | `random` | 1,000 |
| `cost` | `blobmap_overwrite` | `random` | 50,000 |
| `cost` | `blobmap_remove` | `random` | 50,000 |
| `cost` | `bytesmap_churn` | `routes` | 50,000 |
| `cost` | `bytesmap_fixed8_get` | `zmap` | 100,000 |
| `cost` | `bytesmap_fixed8_insert` | `zmap` | 50,000 |
| `cost` | `bytesmap_fixed8_remove` | `zmap` | 50,000 |
| `cost` | `bytesmap_get` | `routes` | 50,000 |
| `cost` | `bytesmap_insert` | `routes` | 50,000 |
| `cost` | `bytesmap_overwrite` | `routes` | 50,000 |
| `cost` | `bytesmap_remove` | `routes` | 50,000 |
| `cost` | `dnsmap_closest_encloser` | `names` | 50,000 |
| `cost` | `dnsmap_get` | `names` | 50,000 |
| `cost` | `dnsmap_predecessor` | `names` | 50,000 |
| `cost` | `dnsmap_predecessor_name` | `names` | 50,000 |
| `cost` | `domain_dict_get` | `routes` | 50,000 |
| `cost` | `domain_dict_insert` | `routes` | 50,000 |
| `cost` | `map32_compact_drained` | `random28` | 62,500 |
| `cost` | `map32_cursor_advance` | `sequential`, `clustered`, `random` | 500 |
| `cost` | `map32_cursor_advance_stateless` | `sequential`, `clustered`, `random` | 500 |
| `cost` | `map32_for_each_range` | `sequential`, `clustered`, `random` | `sequential` 2,000, `clustered` 2,000, `random` 1,007 |
| `cost` | `map32_from_sorted_iter` | `sequential`, `random`, `random_sorted` | 10,000 |
| `cost` | `map32_get` | `can_dispatch` | 500 |
| `cost` | `map32_insert` | `sensor_timestamps` | 10,000 |
| `cost` | `map32_insert_sorted` | `sequential`, `random`, `random_sorted` | 10,000 |
| `cost` | `map32_iterate` | `sequential`, `clustered`, `random` | 2,000 |
| `cost` | `map32_nav` | `sequential`, `clustered`, `random` | 2,000 |
| `cost` | `map32_prev` | `sequential`, `clustered`, `random` | 2,000 |
| `cost` | `map32_range` | `sequential`, `clustered`, `random` | `sequential` 2,000, `clustered` 2,000, `random` 1,007 |
| `cost` | `map32_rebuild_drained` | `random28` | 62,500 |
| `cost` | `map32_remove` | `sequential`, `clustered`, `random` | 2,000 |
| `cost` | `map_churn` | `random` | 50,000 |
| `cost` | `map_clear_refill` | `random` | 50,000 |
| `cost` | `map_clone` | `sequential`, `random` | 50,000 |
| `cost` | `map_collect` | `sequential`, `random`, `random_sorted` | 50,000 |
| `cost` | `map_compact_drained` | `random60` | 62,500 |
| `cost` | `map_count_below` | `random`, `sequential`, `one_top_byte` | 50,000 |
| `cost` | `map_count_range` | `random_short`, `random_pair`, `random_whole`, `sequential_pair`, `clustered_short` | 50,000 |
| `cost` | `map_cursor_scan` | `random`, `sequential`, `clustered` | 50,000 |
| `cost` | `map_from_sorted_iter` | `sequential`, `random`, `random_sorted` | 50,000 |
| `cost` | `map_get` | `sequential`, `random`, `clustered`, `dense_leaf`, `linear_leaf`, `sm_10k`, `sm_1m`, `seq_sorted`, `random_miss50` | `sequential` 50,000, `random` 50,000, `clustered` 50,000, `dense_leaf` 50,000, `linear_leaf` 50,000, `sm_10k` 20,000, `sm_1m` 2,000,000, `seq_sorted` 50,000, `random_miss50` 50,000 |
| `cost` | `map_get_batch` | `random`, `seq_sorted`, `random_miss50` | 50,000 |
| `cost` | `map_get_slot_ptr` | `sm_10k`, `sm_1m` | `sm_10k` 20,000, `sm_1m` 2,000,000 |
| `cost` | `map_ins_slot` | `random`, `gen_4m` | `random` 50,000, `gen_4m` 4,194,304 |
| `cost` | `map_insert` | `sequential`, `random`, `clustered`, `small`, `dense_leaf`, `linear_leaf` | 50,000 |
| `cost` | `map_iterate` | `random`, `sequential`, `clustered`, `sparse`, `random_10k`, `sparse_10k` | `random` 50,000, `sequential` 50,000, `clustered` 50,000, `sparse` 50,000, `random_10k` 10,000, `sparse_10k` 10,000 |
| `cost` | `map_iterate_batched` | `random`, `sequential`, `clustered`, `sparse`, `random_10k`, `sparse_10k` | `random` 50,000, `sequential` 50,000, `clustered` 50,000, `sparse` 50,000, `random_10k` 10,000, `sparse_10k` 10,000 |
| `cost` | `map_nav` | `random`, `sequential`, `clustered` | 50,000 |
| `cost` | `map_oscillate` | `random` | 50,000 |
| `cost` | `map_prev` | `random`, `sequential`, `clustered` | 50,000 |
| `cost` | `map_range_cursor_scan` | `random`, `sequential`, `clustered` | 50,000 |
| `cost` | `map_rebuild_drained` | `random60` | 62,500 |
| `cost` | `map_refill` | `random` | 100,000 |
| `cost` | `map_regrow_after_shrink` | `random60` | 137,500 |
| `cost` | `map_remove` | `random` | 50,000 |
| `cost` | `map_remove_partial` | `random60` | 137,500 |
| `cost` | `map_remove_revgen` | `gen_1k`, `gen_256k`, `gen_4m` | `gen_1k` 1,024, `gen_256k` 262,144, `gen_4m` 4,194,304 |
| `cost` | `map_shrink_drained` | `random60` | 62,500 |
| `cost` | `map_small_tree` | `hashjudy` | 500 |
| `cost` | `ordered_bytesmap_cursor` | `clean`, `escaped` | 50,000 |
| `cost` | `ordered_bytesmap_cursor_into` | `clean`, `escaped` | 50,000 |
| `cost` | `ordered_bytesmap_get` | `clean`, `escaped` | 50,000 |
| `cost` | `ordered_bytesmap_insert` | `clean`, `escaped` | 50,000 |
| `cost` | `set32_compact_drained` | `random28` | 62,500 |
| `cost` | `set32_cursor_advance` | `sequential`, `clustered`, `random` | 500 |
| `cost` | `set32_cursor_advance_stateless` | `sequential`, `clustered`, `random` | 500 |
| `cost` | `set32_from_sorted_iter` | `sequential`, `random`, `random_sorted` | 10,000 |
| `cost` | `set32_insert` | `sensor_timestamps` | 10,000 |
| `cost` | `set32_insert_sorted` | `sequential`, `random`, `random_sorted` | 10,000 |
| `cost` | `set32_iterate` | `sequential`, `clustered`, `random` | 2,000 |
| `cost` | `set32_range` | `sequential`, `clustered`, `random` | `sequential` 2,000, `clustered` 2,000, `random` 1,007 |
| `cost` | `set32_rebuild_drained` | `random28` | 62,500 |
| `cost` | `set32_remove` | `sequential`, `clustered`, `random` | 2,000 |
| `cost` | `set_clear_refill` | `random` | 50,000 |
| `cost` | `set_clone` | `sequential`, `random` | 50,000 |
| `cost` | `set_compact_drained` | `random60` | 62,500 |
| `cost` | `set_contains` | `random`, `seq_sorted`, `random_miss50` | 50,000 |
| `cost` | `set_contains_batch` | `random`, `seq_sorted`, `random_miss50` | 50,000 |
| `cost` | `set_count_below` | `random`, `sequential`, `one_top_byte` | 50,000 |
| `cost` | `set_count_range` | `random_short`, `random_pair`, `random_whole`, `sequential_pair`, `clustered_short` | 50,000 |
| `cost` | `set_insert` | `sequential`, `random`, `clustered`, `dense_leaf`, `linear_leaf`, `sparse` | 50,000 |
| `cost` | `set_iterate` | `random`, `sequential`, `clustered`, `dense_leaf`, `sparse`, `random_10k`, `sparse_10k` | `random` 50,000, `sequential` 50,000, `clustered` 50,000, `dense_leaf` 49,984, `sparse` 50,000, `random_10k` 10,000, `sparse_10k` 10,000 |
| `cost` | `set_iterate_batched` | `random`, `sequential`, `clustered`, `dense_leaf`, `sparse`, `random_10k`, `sparse_10k` | `random` 50,000, `sequential` 50,000, `clustered` 50,000, `dense_leaf` 49,984, `sparse` 50,000, `random_10k` 10,000, `sparse_10k` 10,000 |
| `cost` | `set_nav` | `random`, `sequential`, `clustered` | 50,000 |
| `cost` | `set_or_count` | `random`, `sequential`, `clustered`, `sparse` | 33,333 |
| `cost` | `set_or_count_batched` | `random`, `sequential`, `clustered`, `sparse` | 33,333 |
| `cost` | `set_oscillate` | `random` | 50,000 |
| `cost` | `set_prev` | `random`, `sequential`, `clustered` | 50,000 |
| `cost` | `set_rebuild_drained` | `random60` | 62,500 |
| `cost` | `set_refill` | `random` | 100,000 |
| `cost` | `set_remove` | `random` | 50,000 |
| `cost` | `set_remove_partial` | `random60` | 137,500 |
| `cost` | `set_shrink_drained` | `random60` | 62,500 |
| `cost` | `set_subtree_boundary_oscillate` | `band2`, `band9` | `band2` 32,768, `band9` 147,456 |
| `cost` | `set_subtree_condense` | `h1`, `wide` | 1,024 |
| `cost` | `set_subtree_condense_control` | `h1`, `wide` | 1,024 |
| `cost` | `set_subtree_split` | `e1024` | 1,024 |
| `cost` | `set_subtree_split_control` | `e1024` | 1,024 |
| `cost` | `short_bytesmap_get` | `zmap`, `routes` | `zmap` 100,000, `routes` 50,000 |
| `cost` | `short_bytesmap_insert` | `zmap` | 50,000 |
| `cost` | `short_bytesmap_remove` | `zmap` | 50,000 |
| `cost` | `strmap_churn` | `routes` | 50,000 |
| `cost` | `strmap_clear_refill` | `routes` | 50,000 |
| `cost` | `strmap_cursor_scan` | `paths`, `paths_dense` | 50,000 |
| `cost` | `strmap_get` | `routes` | 50,000 |
| `cost` | `strmap_get_short` | `short` | 50,000 |
| `cost` | `strmap_insert` | `routes` | 50,000 |
| `cost` | `strmap_insert_plain` | `routes` | 50,000 |
| `cost` | `strmap_oscillate` | `routes` | 50,000 |
| `cost` | `strmap_prefix_bounded` | `paths`, `paths_dense` | `paths` 12,547, `paths_dense` 12,544 |
| `cost` | `strmap_prefix_scan` | `paths`, `paths_dense` | `paths` 12,547, `paths_dense` 12,544 |
| `cost` | `strmap_prefix_seek` | `paths`, `paths_dense` | 64 |
| `cost` | `strmap_raw_cursor` | `clean` | 50,000 |
| `cost` | `strmap_raw_get` | `clean` | 50,000 |
| `cost` | `strmap_raw_insert` | `clean` | 50,000 |
| `cost` | `strmap_refill` | `routes` | 100,000 |
| `cost` | `strmap_refill_small` | `routes` | 100,000 |
| `cost` | `strmap_transcode_cursor` | `clean`, `escaped` | 50,000 |
| `cost` | `strmap_transcode_get` | `clean`, `escaped` | 50,000 |
| `cost` | `strmap_transcode_insert` | `clean`, `escaped` | 50,000 |
| `cost` | `sync32_map_get` | `bitmap`, `linear`, `linear_wide` | 4,000 |
| `cost` | `sync32_map_write` | `overwrite`, `overwrite_same`, `churn` | 2,000 |
| `cost` | `sync_blobmap_churn` | `random` | 50,000 |
| `cost` | `sync_blobmap_compact` | `random` | 50,000 |
| `cost` | `sync_blobmap_compare_exchange` | `random` | 50,000 |
| `cost` | `sync_blobmap_get` | `random` | 50,000 |
| `cost` | `sync_blobmap_get_into` | `random` | 50,000 |
| `cost` | `sync_blobmap_insert` | `random` | 50,000 |
| `cost` | `sync_blobmap_insert_reclaiming` | `random` | 1,000 |
| `cost` | `sync_blobmap_overwrite` | `random` | 50,000 |
| `cost` | `sync_blobmap_reclaim_free` | `random` | 65 |
| `cost` | `sync_blobmap_remove` | `random` | 50,000 |
| `cost` | `sync_blobmap_remove_miss` | `random` | 50,000 |
| `cost` | `sync_bytesmap_churn` | `routes` | 50,000 |
| `cost` | `sync_bytesmap_compare_exchange` | `routes` | 50,000 |
| `cost` | `sync_bytesmap_get` | `routes` | 50,000 |
| `cost` | `sync_bytesmap_insert` | `routes` | 50,000 |
| `cost` | `sync_bytesmap_overwrite` | `routes` | 50,000 |
| `cost` | `sync_bytesmap_remove` | `routes` | 50,000 |
| `cost` | `sync_bytesmap_update` | `routes` | 50,000 |
| `cost` | `sync_map_branchu_band` | `top` | 200 |
| `cost` | `sync_map_churn` | `random`, `leaf` | 50,000 |
| `cost` | `sync_map_compact_baseline` | `random60` | 62,500 |
| `cost` | `sync_map_compact_drained` | `random60` | 62,500 |
| `cost` | `sync_map_compare_exchange` | `random` | 50,000 |
| `cost` | `sync_map_count_after_write` | `random`, `sequential`, `one_top_byte` | 1,000 |
| `cost` | `sync_map_count_locked` | `random`, `sequential`, `one_top_byte` | 1,000 |
| `cost` | `sync_map_drain_floor` | `top` | 200 |
| `cost` | `sync_map_get` | `random`, `leaf` | 50,000 |
| `cost` | `sync_map_insert` | `random` | 50,000 |
| `cost` | `sync_map_next_after_scan` | `random`, `sequential`, `clustered` | 50,000 |
| `cost` | `sync_map_prev` | `random` | 50,000 |
| `cost` | `sync_map_prev_locked` | `random` | 50,000 |
| `cost` | `sync_map_remove` | `random` | 50,000 |
| `cost` | `sync_map_scan` | `random`, `sequential`, `clustered` | 50,000 |
| `cost` | `sync_map_update` | `random` | 50,000 |
| `cost` | `sync_map_write_twin` | `random`, `sequential`, `one_top_byte` | 1,000 |
| `cost` | `sync_set_churn` | `random`, `leaf` | 50,000 |
| `cost` | `sync_set_compact_baseline` | `random60` | 62,500 |
| `cost` | `sync_set_compact_drained` | `random60` | 62,500 |
| `cost` | `sync_set_contains` | `random`, `leaf` | 50,000 |
| `cost` | `sync_set_drain_floor` | `top` | 200 |
| `cost` | `sync_set_insert` | `random` | 50,000 |
| `cost` | `sync_set_next_after_scan` | `random`, `sequential`, `clustered` | 50,000 |
| `cost` | `sync_set_next_after_scan_locked` | `random`, `sequential`, `clustered` | 50,000 |
| `cost` | `sync_set_prev` | `random`, `leaf`, `immed` | 50,000 |
| `cost` | `sync_set_prev_locked` | `random`, `leaf`, `immed` | 50,000 |
| `cost` | `sync_set_remove` | `random` | 50,000 |
| `cost` | `sync_strmap_churn` | `routes` | 50,000 |
| `cost` | `sync_strmap_churn_short` | `short` | 50,000 |
| `cost` | `sync_strmap_compare_exchange` | `routes` | 50,000 |
| `cost` | `sync_strmap_get_short` | `short` | 50,000 |
| `cost` | `sync_strmap_insert` | `routes` | 50,000 |
| `cost` | `sync_strmap_insert_short` | `short` | 50,000 |
| `cost` | `sync_strmap_insert_sorted` | `uuid` | 20,000 |
| `cost` | `sync_strmap_mem_used` | `routes`, `short` | 4 |
| `cost` | `sync_strmap_next_after_scan_locked` | `paths`, `paths_dense` | 50,000 |
| `cost` | `sync_strmap_remove` | `routes` | 50,000 |
| `cost` | `sync_strmap_scan` | `paths`, `paths_dense` | 50,000 |
| `cost` | `sync_strmap_scan_locked` | `paths`, `paths_dense` | 50,000 |
| `cost` | `sync_strmap_scan_pointops` | `paths`, `paths_dense` | 50,000 |
| `cost` | `sync_strmap_short_scan` | `user22` | 1,000 |
| `cost` | `sync_strmap_short_scan_capped` | `user22` | 1,000 |
| `cost` | `sync_strmap_update` | `routes` | 50,000 |
| `range_cost` | `map_range` | `random`, `sequential`, `clustered` | 10,000 |
| `range_cost` | `set_range` | `random`, `sequential`, `clustered` | 10,000 |

#### [`crates/expanse/benches/leaf_cap_cascaded.rs`](../crates/expanse/benches/leaf_cap_cascaded.rs)

| Group | Benchmark | Arms | `N` per arm |
|---|---|---|---:|
| `cascaded` | `cascaded_map_get` | `hit`, `miss` | 1,000,000 |
| `cascaded` | `cascaded_set_contains` | `hit`, `miss` | 1,000,000 |

#### [`crates/expanse/benches/rmw_instructions.rs`](../crates/expanse/benches/rmw_instructions.rs)

| Group | Benchmark | Arms | `N` per arm |
|---|---|---|---:|
| `rmw` | `sync_blobmap_cas` | `random` | 50,000 |
| `rmw` | `sync_blobmap_update_rmw` | `random` | 50,000 |
| `rmw` | `sync_bytesmap_cas` | `routes` | 50,000 |
| `rmw` | `sync_bytesmap_cas_insert` | `routes` | 50,000 |
| `rmw` | `sync_bytesmap_cas_remove` | `routes` | 50,000 |
| `rmw` | `sync_bytesmap_update_rmw` | `routes` | 50,000 |
| `rmw` | `sync_map_cas` | `random` | 50,000 |
| `rmw` | `sync_map_cas_insert` | `random` | 50,000 |
| `rmw` | `sync_map_update_rmw` | `random` | 50,000 |
| `rmw` | `sync_strmap_cas` | `routes` | 50,000 |
| `rmw` | `sync_strmap_cas_insert` | `routes` | 50,000 |
| `rmw` | `sync_strmap_update_rmw` | `routes` | 50,000 |

#### [`crates/expanse/benches/search_instructions.rs`](../crates/expanse/benches/search_instructions.rs)

| Group | Benchmark | Arms | `N` per arm |
|---|---|---|---:|
| `boolean` | `expanse_composed_and` | `dense`, `clustered`, `sparse`, `zipfian` | 1 |
| `boolean` | `expanse_native_and` | `dense`, `clustered`, `sparse`, `zipfian` | 1 |
| `boolean` | `roaring_and` | `dense`, `clustered`, `sparse`, `zipfian` | 1 |
| `boolean_andnot` | `expanse_composed_andnot` | `dense`, `clustered`, `sparse`, `zipfian` | 1 |
| `boolean_andnot` | `expanse_native_andnot` | `dense`, `clustered`, `sparse`, `zipfian` | 1 |
| `boolean_andnot` | `roaring_andnot` | `dense`, `clustered`, `sparse`, `zipfian` | 1 |
| `boolean_or` | `expanse_composed_or` | `dense`, `clustered`, `sparse`, `zipfian` | 1 |
| `boolean_or` | `expanse_native_or` | `dense`, `clustered`, `sparse`, `zipfian` | 1 |
| `boolean_or` | `roaring_or` | `dense`, `clustered`, `sparse`, `zipfian` | 1 |
| `materialize` | `expanse_materialize` | `dense`, `clustered`, `sparse`, `zipfian` | 1 |
| `materialize` | `roaring_materialize` | `dense`, `clustered`, `sparse`, `zipfian` | 1 |
| `wand` | `expanse_wand` | `dense`, `clustered`, `sparse` | 1 |
| `wand` | `roaring_wand` | `dense`, `clustered`, `sparse` | 1 |

#### [`crates/expanse/benches/smoke_instructions.rs`](../crates/expanse/benches/smoke_instructions.rs)

| Group | Benchmark | Arms | `N` per arm |
|---|---|---|---:|
| `smoke_cost` | `bytesmap_churn` | `routes` | 10,000 |
| `smoke_cost` | `bytesmap_get` | `routes` | 10,000 |
| `smoke_cost` | `bytesmap_insert` | `routes` | 10,000 |
| `smoke_cost` | `map_churn` | `random` | 10,000 |
| `smoke_cost` | `map_get` | `sequential`, `random`, `clustered` | 10,000 |
| `smoke_cost` | `map_ins_slot` | `random` | 10,000 |
| `smoke_cost` | `map_insert` | `sequential`, `random`, `clustered` | 10,000 |
| `smoke_cost` | `set_contains` | `sequential`, `random`, `clustered` | 10,000 |
| `smoke_cost` | `set_insert` | `sequential`, `random`, `clustered` | 10,000 |
| `smoke_cost` | `strmap_churn` | `routes` | 10,000 |
| `smoke_cost` | `strmap_get` | `routes` | 10,000 |
| `smoke_cost` | `strmap_insert` | `routes` | 10,000 |

#### Timed harnesses with no statically listed arms

| Harness | Why its arms are not listed |
|---|---|
| [`crates/expanse-capi/examples/bench_vs_libjudy.rs`](../crates/expanse-capi/examples/bench_vs_libjudy.rs) | standalone driver: no declared arms |
| [`crates/expanse-capi/examples/colour_map.rs`](../crates/expanse-capi/examples/colour_map.rs) | standalone driver: no declared arms |
| [`crates/expanse-croaring-bench/src/bin/dv_latency.rs`](../crates/expanse-croaring-bench/src/bin/dv_latency.rs) | FFI suite binary: arm names are associated constants of the arm types |
| [`crates/expanse-croaring-bench/src/bin/dv_memory.rs`](../crates/expanse-croaring-bench/src/bin/dv_memory.rs) | FFI suite binary: arm names are associated constants of the arm types |
| [`crates/expanse-dns-bench/src/bin/dns_c_closest_encloser.rs`](../crates/expanse-dns-bench/src/bin/dns_c_closest_encloser.rs) | FFI suite binary: arm names are built at run time |
| [`crates/expanse-dns-bench/src/bin/dns_c_get.rs`](../crates/expanse-dns-bench/src/bin/dns_c_get.rs) | FFI suite binary: arm names are built at run time |
| [`crates/expanse-dns-bench/src/bin/dns_c_memory.rs`](../crates/expanse-dns-bench/src/bin/dns_c_memory.rs) | FFI suite binary: arm names are built at run time |
| [`crates/expanse-dns-bench/src/bin/dns_c_predecessor.rs`](../crates/expanse-dns-bench/src/bin/dns_c_predecessor.rs) | FFI suite binary: arm names are built at run time |
| [`crates/expanse-hot-bench/src/bin/hot_concurrent.rs`](../crates/expanse-hot-bench/src/bin/hot_concurrent.rs) | FFI suite binary: arms are selected by CLI arguments |
| [`crates/expanse-hot-bench/src/bin/hot_latency.rs`](../crates/expanse-hot-bench/src/bin/hot_latency.rs) | FFI suite binary: arms are selected by CLI arguments |
| [`crates/expanse-hot-bench/src/bin/hot_memory_curve.rs`](../crates/expanse-hot-bench/src/bin/hot_memory_curve.rs) | FFI suite binary: arms are selected by CLI arguments |
| [`crates/expanse-hot-bench/src/bin/hot_string_latency.rs`](../crates/expanse-hot-bench/src/bin/hot_string_latency.rs) | FFI suite binary: arms are selected by CLI arguments |
| [`crates/expanse-hot-bench/src/bin/hot_string_memory.rs`](../crates/expanse-hot-bench/src/bin/hot_string_memory.rs) | FFI suite binary: arms are selected by CLI arguments |
| [`crates/expanse-hot-bench/src/bin/hot_string_validate.rs`](../crates/expanse-hot-bench/src/bin/hot_string_validate.rs) | FFI suite binary: arms are selected by CLI arguments |
| [`crates/expanse-hot-bench/src/bin/masstree_concurrent.rs`](../crates/expanse-hot-bench/src/bin/masstree_concurrent.rs) | FFI suite binary: arms are selected by CLI arguments |
| [`crates/expanse-hot-bench/src/bin/masstree_latency.rs`](../crates/expanse-hot-bench/src/bin/masstree_latency.rs) | FFI suite binary: arms are selected by CLI arguments |
| [`crates/expanse-hot-bench/src/bin/masstree_memory.rs`](../crates/expanse-hot-bench/src/bin/masstree_memory.rs) | FFI suite binary: arms are selected by CLI arguments |
| [`crates/expanse-hot-bench/src/bin/masstree_string_latency.rs`](../crates/expanse-hot-bench/src/bin/masstree_string_latency.rs) | FFI suite binary: arms are selected by CLI arguments |
| [`crates/expanse-hot-bench/src/bin/masstree_validate.rs`](../crates/expanse-hot-bench/src/bin/masstree_validate.rs) | FFI suite binary: arms are selected by CLI arguments |
| [`crates/expanse-wasm-fuel/src/lib.rs`](../crates/expanse-wasm-fuel/src/lib.rs) | wasm fuel instrument: each arm is a `#[no_mangle]` export that `scripts/wasm_fuel.py` instantiates under wasmtime and reads fuel back from, so the arm list is that script's, not an iai attribute's |
| [`crates/expanse-wasm/tests/bench.js`](../crates/expanse-wasm/tests/bench.js) | Node wall-clock harness: rows are JS objects built at run time, and the deterministic wasm instrument is the fuel crate above |
| [`crates/expanse/benches/art_insert.rs`](../crates/expanse/benches/art_insert.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/art_lookup_hit.rs`](../crates/expanse/benches/art_lookup_hit.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/art_lookup_miss.rs`](../crates/expanse/benches/art_lookup_miss.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/art_memory.rs`](../crates/expanse/benches/art_memory.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/art_scan.rs`](../crates/expanse/benches/art_scan.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/art_small_payload.rs`](../crates/expanse/benches/art_small_payload.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/avx512_bitmap.rs`](../crates/expanse/benches/avx512_bitmap.rs) | criterion: arm ids are built at run time |
| [`crates/expanse/benches/batch_lookup.rs`](../crates/expanse/benches/batch_lookup.rs) | criterion: arm ids are built at run time |
| [`crates/expanse/benches/bench_grammar_masks.rs`](../crates/expanse/benches/bench_grammar_masks.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/bench_llm_datastore.rs`](../crates/expanse/benches/bench_llm_datastore.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/comparative.rs`](../crates/expanse/benches/comparative.rs) | criterion: arm ids are built at run time |
| [`crates/expanse/benches/compare.rs`](../crates/expanse/benches/compare.rs) | criterion: arm ids are built at run time |
| [`crates/expanse/benches/concurrency.rs`](../crates/expanse/benches/concurrency.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/dns_closest_encloser.rs`](../crates/expanse/benches/dns_closest_encloser.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/dns_get.rs`](../crates/expanse/benches/dns_get.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/dns_memory.rs`](../crates/expanse/benches/dns_memory.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/dns_predecessor.rs`](../crates/expanse/benches/dns_predecessor.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/dns_predecessor_concurrent.rs`](../crates/expanse/benches/dns_predecessor_concurrent.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/domain.rs`](../crates/expanse/benches/domain.rs) | criterion: arm ids are built at run time |
| [`crates/expanse/benches/embedded.rs`](../crates/expanse/benches/embedded.rs) | criterion: arm ids are built at run time |
| [`crates/expanse/benches/embedded_memtable.rs`](../crates/expanse/benches/embedded_memtable.rs) | criterion: arm ids are built at run time |
| [`crates/expanse/benches/hashbrown_container_dists.rs`](../crates/expanse/benches/hashbrown_container_dists.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/hashbrown_fifo_churn.rs`](../crates/expanse/benches/hashbrown_fifo_churn.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/hashbrown_memory_alloc.rs`](../crates/expanse/benches/hashbrown_memory_alloc.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/hashbrown_native_suite.rs`](../crates/expanse/benches/hashbrown_native_suite.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/hashbrown_pop_sweep.rs`](../crates/expanse/benches/hashbrown_pop_sweep.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/hashbrown_tail_latency.rs`](../crates/expanse/benches/hashbrown_tail_latency.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/hashbrown_ycsb.rs`](../crates/expanse/benches/hashbrown_ycsb.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/large_values.rs`](../crates/expanse/benches/large_values.rs) | criterion: arm ids are built at run time |
| [`crates/expanse/benches/leaf_cap_cascaded_wallclock.rs`](../crates/expanse/benches/leaf_cap_cascaded_wallclock.rs) | criterion: arm ids are built at run time |
| [`crates/expanse/benches/leaf_layout_timing.rs`](../crates/expanse/benches/leaf_layout_timing.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/patricia_insert.rs`](../crates/expanse/benches/patricia_insert.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/patricia_lookup_hit.rs`](../crates/expanse/benches/patricia_lookup_hit.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/patricia_lookup_miss.rs`](../crates/expanse/benches/patricia_lookup_miss.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/patricia_memory.rs`](../crates/expanse/benches/patricia_memory.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/patricia_scan.rs`](../crates/expanse/benches/patricia_scan.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/patricia_string.rs`](../crates/expanse/benches/patricia_string.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/reclaim_stall.rs`](../crates/expanse/benches/reclaim_stall.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/search_boolean.rs`](../crates/expanse/benches/search_boolean.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/search_memory.rs`](../crates/expanse/benches/search_memory.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/search_wand.rs`](../crates/expanse/benches/search_wand.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/strmap_poll_stall.rs`](../crates/expanse/benches/strmap_poll_stall.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/ycsb.rs`](../crates/expanse/benches/ycsb.rs) | criterion: arm ids are built at run time |
| [`crates/expanse/benches/ycsb_dense.rs`](../crates/expanse/benches/ycsb_dense.rs) | criterion: arm ids are built at run time |
| [`crates/expanse/benches/zset_memory.rs`](../crates/expanse/benches/zset_memory.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/zset_range.rs`](../crates/expanse/benches/zset_range.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/zset_rank.rs`](../crates/expanse/benches/zset_rank.rs) | standalone driver: no declared arms |
| [`crates/expanse/benches/zset_zadd.rs`](../crates/expanse/benches/zset_zadd.rs) | standalone driver: no declared arms |
| [`crates/expanse/examples/allocator_overhead.rs`](../crates/expanse/examples/allocator_overhead.rs) | standalone driver: no declared arms |
| [`crates/expanse/examples/avx512_probe.rs`](../crates/expanse/examples/avx512_probe.rs) | standalone driver: no declared arms |
| [`crates/expanse/examples/bench_lookup_compare.rs`](../crates/expanse/examples/bench_lookup_compare.rs) | standalone driver: no declared arms |
| [`crates/expanse/examples/bytes_per_key.rs`](../crates/expanse/examples/bytes_per_key.rs) | standalone driver: no declared arms |
| [`crates/expanse/examples/bytes_per_key_32.rs`](../crates/expanse/examples/bytes_per_key_32.rs) | standalone driver: no declared arms |
| [`crates/expanse/examples/concurrent_scaling.rs`](../crates/expanse/examples/concurrent_scaling.rs) | standalone driver: no declared arms |
| [`crates/expanse/examples/descent_visits.rs`](../crates/expanse/examples/descent_visits.rs) | standalone driver: no declared arms |
| [`crates/expanse/examples/fallback_maturity.rs`](../crates/expanse/examples/fallback_maturity.rs) | standalone driver: no declared arms |
| [`crates/expanse/examples/keyspace_density.rs`](../crates/expanse/examples/keyspace_density.rs) | standalone driver: no declared arms |
| [`crates/expanse/examples/leaf_layout_census.rs`](../crates/expanse/examples/leaf_layout_census.rs) | standalone driver: no declared arms |
| [`crates/expanse/examples/line_transfer.rs`](../crates/expanse/examples/line_transfer.rs) | standalone driver: no declared arms |
| [`crates/expanse/examples/lookup_profile.rs`](../crates/expanse/examples/lookup_profile.rs) | standalone driver: no declared arms |
| [`crates/expanse/examples/occ_stats_probe.rs`](../crates/expanse/examples/occ_stats_probe.rs) | standalone driver: no declared arms |
| [`crates/expanse/examples/perf_point_lookup.rs`](../crates/expanse/examples/perf_point_lookup.rs) | standalone driver: no declared arms |
| [`crates/expanse/examples/popcnt_probe.rs`](../crates/expanse/examples/popcnt_probe.rs) | standalone driver: no declared arms |
| [`crates/expanse/examples/probe_visits.rs`](../crates/expanse/examples/probe_visits.rs) | standalone driver: no declared arms |
| [`crates/expanse/examples/remove_retention.rs`](../crates/expanse/examples/remove_retention.rs) | standalone driver: no declared arms |
| [`crates/expanse/examples/strmap_drain_retention.rs`](../crates/expanse/examples/strmap_drain_retention.rs) | standalone driver: no declared arms |
| [`crates/expanse/examples/value_compression_eval.rs`](../crates/expanse/examples/value_compression_eval.rs) | standalone driver: no declared arms |
| [`crates/expanse/examples/writer_scaling.rs`](../crates/expanse/examples/writer_scaling.rs) | standalone driver: no declared arms |
| [`crates/expanse/examples/ycsb_concurrent.rs`](../crates/expanse/examples/ycsb_concurrent.rs) | standalone driver: no declared arms |
| [`integrations/rocksdb/benches/bench_memtable.cc`](../integrations/rocksdb/benches/bench_memtable.cc) | standalone driver: no declared arms |
| [`integrations/rocksdb/benches/bench_memtable_concurrent.cc`](../integrations/rocksdb/benches/bench_memtable_concurrent.cc) | standalone driver: no declared arms |

<!-- END ARM INVENTORY TABLE -->

---

## Bare-Metal Hardware Benchmarks

The self-hosted runner provisioning, the dual-pass baseline pipeline, the `/bench`
and `/benchmark` PR-comment triggers, `workflow_dispatch`, and how to read a
dispatched run honestly now live in **[`docs/CI.md`](CI.md#bare-metal-benchmark-runner)**,
which owns CI infrastructure. What decides *which* instrument a change needs stays
here; how the runner is stood up and triggered is an operations concern.

## Measured results

### bytes/key (measured: deterministic allocation accounting via `NodeAlloc`, commit with this section; machine-independent)

> Produced by `cargo run --release -p expanse-trie --example bytes_per_key`. `test_memory_budget_matches_engine` recomputes every cell in-process and asserts [`docs/visualizer_data.json`](visualizer_data.json) matches, so that artifact is the gated copy and this table must agree with it. Regenerate both from the example rather than editing either by hand.

| dist | set 1k | set 100k | set 1M | map 1M | |
|---|---|---|---|---|---|
| sequential | 0.26 | 0.07 | **0.06** | 8.56 | full-expanse + bitmap-leaf compression; was 0.32 / 0.07 / 0.07 while a full bitmap leaf split down to level 1 kept its node instead of becoming `FullExpanse` (#1918) |
| clustered 256-run | 0.38 | 0.37 | **0.36** | 8.61 | was 1.34 before leaf-targeted narrow pointers — a 3.7× improvement |
| clustered 4096-run | 0.26 | 0.10 | **0.10** | 8.60 | was 0.64 / 0.20 / 0.19 before **branch-targeted** narrow pointers (divergence-level branch placement + `split_skip`), and 0.32 / 0.12 / 0.12 before the split converted a full bitmap leaf to `FullExpanse` (#1918) |
| random | 13.50 | 14.85 | 8.21 | 17.58 | not part of the dense/clustered target. **Density-dependent** — the only row that is: λ = N / 2¹⁶ = 0.02 · 1.53 · **15.26** (48% of `LEAF_CAP`); see below |
| sparse `i << 40` | 16.83 | 16.32 | **16.31** | 16.31 | one 16-byte edge per isolated key — the structural floor, not a chain cost (immediates absorb the remainders) |

The set columns are key presence only (`ExpanseSet`); the map column is `ExpanseMap` with an 8-byte value per key (the 1k and 100k map cells are in `docs/visualizer_data.json` → `memory_budget`). On the packed distributions the map pays its value word on top of the set figure, so it cannot go below 8 B/key; on `sparse` the two flavors measure the same 16.31 B/key, and which node form absorbs the value there is not established by this table. The `< 9.5 B/key dense+clustered` architecture target is **met** on the distributions it names.

**Density of each cell.** Per-key cost on `random` keys is a sawtooth in expanse occupancy λ = N / 2¹⁶, not a monotone function of N ([`ARCHITECTURE.md` §3.5](ARCHITECTURE.md#35-per-key-memory-is-a-sawtooth-in-expanse-occupancy-and-leaf_cap-sets-the-tooth)): keyspace width and population are one knob, and the `LEAF_CAP = 32` overflow cascade puts the tooth at λ ≈ `LEAF_CAP`. The three `random` cells sit at λ = 0.02 (top two key bytes unsaturated — most keys alone in their expanse), 1.53 and 15.26. The 1M cell, at 48% of `LEAF_CAP`, is in the trough of that curve; the same generator at N = 2M (λ = 30.5, 95% of `LEAF_CAP`) measures **13.74 B/key set / 19.78 B/key map**, and at λ = 61 (the 1M @62 cell, which the width rule equates with 4M @64) 19.66 / 23.16 *(measured: deterministic `mem_used()` accounting, host-independent; `crates/expanse/examples/keyspace_density.rs` at commit `66a355f9`; workload: `example_keyspace_density`; `docs/assets/data/bench_assets.json` → `density_sweep`, the λ = 30.52 and λ = 61.04 rows of `ARCHITECTURE.md` §3.5)*. The other four rows have occupancy fixed by construction — `sequential` and `clustered` are packed, `sparse` puts exactly 256 keys in every 2-byte expanse and so is permanently cascaded — and do not move with N. Read a change in the `random` row against its λ before reading it as a design change. The finer 64-bit ladder puts the trough at N = 1.3M (7.96 B/key, λ = 19.8) and the knee at N ≈ 1.8M (10.72, λ = 27.5); one byte level down the same tooth repeats at λ ≈ 256 × `LEAF_CAP`, with a second trough of 7.08 B/key at λ = 4,688 and a second peak of 20.99 at λ = 10,547 *(measured: same deterministic instrument at commit `66a355f9`; workload: `example_keyspace_density`; `docs/assets/data/bench_assets.json` → `density_sweep`)*.

**The `memory-budget` gate is calibrated in that trough.** Its `random` ceiling — `("random", 1_000_000, 9.00, 18.00)` in `examples/bytes_per_key.rs` — sits 10% above the 8.21 B/key it guards, which reads as headroom in bytes. It is not: it is headroom in N, and less than 2× of it — the 64-bit cells stay under 9.00 through 1.6M (8.75 B/key) and cross it by 1.8M (10.72). At N = 2M the same workload breaches the set ceiling by 53% (13.74 against 9.00) and the map ceiling by 10% (19.78 against 18.00) with no code change, because the node ladder is behaving as designed. Anyone changing the gate's population re-derives its ceiling from the curve rather than raising the number until green. Because a regression that manifests only in the cascade regime — a `Leaf6` packing change, an immediate-edge cost change on the level-5 children — is invisible at λ = 15.26, the gate samples `random` at a **second density**: `("random", 2_000_000, 15.00, 21.00)`, λ = 30.5 (95% of `LEAF_CAP`, 35% of expanses cascaded by census), the steepest part of the curve and so the most sensitive point for those regressions. Its ceilings sit a little above the measured 13.74 set / 19.78 map under the same policy as the other rows. The two `random` cells are two points on one curve, not a before/after (workload: `example_bytes_per_key`). Unit-level anchor for the branch-targeted work: two 512-key clusters cost 192 structural bytes vs 960 under per-level chains (workload: `example_bytes_per_key`; `branch_skip_clusters` tests, both flavors).

### What the process pays beyond `mem_used()` (measured: Intel Xeon E5-2697 v4, glibc 2.41, commit 7e922d52)

> Produced by `cargo run --release -p expanse-trie --example allocator_overhead -- 10000000`, one process per shape; artifact [`results/allocator_overhead_7e922d52.txt`](../results/allocator_overhead_7e922d52.txt), which also carries the 1e6 run and the request sizes behind each term (workload: `example_allocator_overhead`). Every column except RSS is exact byte accounting; RSS is one reading per shape.

`mem_used()` counts the bytes of the tree's live nodes. The table above is that figure. The process pays more, in three terms. **Engine retention** is `mem_held()` minus `mem_used()`: a plain tree keeps every freed block on its per-tree size-class freelists and carves small classes from 4 KiB slab pages, and both stay allocated until the tree is dropped or cleared, or `shrink_to_fit()` returns them, so `malloc_trim` cannot recover them. **Allocator overhead** is the system allocator's usable bytes plus one 8-byte chunk header per live allocation, minus `mem_held()` (the usable size is measured through `malloc_usable_size`; the header is derived from glibc's 64-bit chunk layout). **Residual** is RSS minus both. Bytes/key, 10⁷ keys, 8-byte values:

| shape | `mem_used` | `mem_held` | RSS | gap | engine retention | allocator overhead | residual |
|---|---:|---:|---:|---:|---:|---:|---:|
| sequential u64 | 8.56 | 8.59 | 9.11 | 0.55 | 0.03 | 0.50 | 0.02 |
| timestamp-like u64 | 20.92 | 21.47 | 21.83 | 0.91 | 0.55 | 0.09 | 0.27 |
| random u64 | 22.69 | 32.70 | 33.69 | 11.00 | 10.01 | 0.71 | 0.28 |
| `tNNN:orders:N` strings | 38.76 | 40.40 | 47.24 | 8.48 | 1.64 | 6.81 | 0.03 |
| UUIDv4 strings | 60.86 | 66.81 | 87.10 | 26.24 | 5.95 | 20.12 | 0.17 |

Engine retention is 91% of the random-u64 gap: random inserts grow leaves through size classes, and each outgrown block stays on its freelist. On strings the allocator term dominates (77% of the UUID gap), because each suffix leaf is its own global allocation: a 44-byte UUID suffix occupies 56 usable bytes plus its header. Compare `mem_held()`, not `mem_used()`, with resident memory; the allocator term is allocator-specific and is left to this census. Returning retained blocks and packing suffix leaves are tracked in [#1095](https://github.com/orieg/expanse/issues/1095).

**Two remedies, measured when both were opt-in** *(measured: same host, commit 7685ab6b; artifact [`results/allocator_overhead_7685ab6b.txt`](../results/allocator_overhead_7685ab6b.txt); workload: `example_allocator_overhead`)*. `shrink_to_fit()` returns free blocks of the system-served classes and every slab page with no live node to the system allocator; nothing moves. The `packed-suffix` cargo feature allocates string suffix leaves from the tree's size classes instead of one global allocation each, which saves glibc's header and 16-byte rounding where the suffix length makes them bite: a suffix of `s` bytes costs `round_up(s + 8, 16)` from glibc and `round_up(s, 16)` from a class, 16 bytes less when `s mod 16` is 0 or 9–15 and the same otherwise (derived). Bytes/key at 10⁷ keys, RSS after `malloc_trim(0)`:

| shape | default `mem_held` | default RSS | after `shrink_to_fit`: `mem_held` | RSS | `packed-suffix`: `mem_held` | RSS |
|---|---:|---:|---:|---:|---:|---:|
| sequential u64 | 8.59 | 9.11 | 8.58 | 9.11 | — | — |
| timestamp-like u64 | 21.47 | 21.82 | 21.47 | 21.83 | — | — |
| random u64 | 32.70 | 33.72 | 28.39 | 32.24 | — | — |
| `tNNN:orders:N` strings | 40.40 | 47.24 | 39.14 | 47.24 | 46.72 | 49.38 |
| UUIDv4 strings | 66.81 | 87.14 | 65.71 | 87.14 | 69.71 | 70.64 |

`shrink_to_fit()` gives back 4.31 B/key of `mem_held` on random keys but only 1.48 B/key of RSS. The released blocks become glibc free chunks: after `shrink_to_fit()` and `malloc_trim(0)`, glibc's free-chunk bytes (`mallinfo2().fordblks`) stand 4.61 B/key above the start of the run *(measured: same host, commit a4b03ad5; [`results/allocator_overhead_a4b03ad5.txt`](../results/allocator_overhead_a4b03ad5.txt), `free/shr` column; workload: `example_allocator_overhead`)*. So the memory is reusable by the rest of the process but stays resident, and `malloc_trim` hands the kernel only whole OS pages inside free chunks. Slab pages the tree could return whole are tracked in [#1108](https://github.com/orieg/expanse/issues/1108). What stays retained sits on pages that still hold a live node, and returning it means moving nodes, which `shrink_to_fit()` never does: the value-pointer contract (`docs/COMPAT.md`) keeps a slot pointer valid until the next structural mutation. The 64-bit `ExpanseSet::compact()` / `ExpanseMap::compact()` do move nodes, under their own contract (every value pointer invalidated, O(n), a transient peak of old plus new); their measurements are in [`benchmarks/remove_retention/README.md`](benchmarks/remove_retention/README.md) §4. `packed-suffix` takes UUID keys from 87.14 to 70.64 B/key RSS (−18.9%) and costs the prefix shape 2.14 B/key (+4.5%): its suffix allocations are mostly 19 and 40 bytes, sizes glibc already rounds as tightly as a class does, and the feature raises that shape's engine retention (`mem_held − mem_used`) from 1.64 to 3.64 B/key. It was off by default for that reason when measured. Since design B ([#1586](https://github.com/orieg/expanse/issues/1586), concurrency `METHODOLOGY.md` §47) packed suffix leaves are the default in every build, accepted with that `prefix` cost named in §47's G-density bound, and the diagnostic `ablation-unpacked-suffix` restores the global allocation. The figures above compare the two forms at `7685ab6b` and are kept as measured. The default build since design B, re-measured on another host:

| shape | `mem_used` | `mem_held` | RSS | after `shrink_to_fit`: `mem_held` | RSS |
|---|---:|---:|---:|---:|---:|
| `tNNN:orders:N` strings | 45.27 | 49.12 | 50.39 | 47.85 | 50.20 |
| UUIDv4 strings | 64.89 | 69.72 | 71.61 | 68.62 | 71.49 |

*(measured: i9-12900F reference host, 24 threads, Linux 6.8, pin 0-15, commit e93c6310, whose `crates/` and `include/` are those of `c1b604ad`; run [42484368920](https://github.com/orieg/expanse/actions/runs/42484368920), two runs of the head build and two of a base build with the same engine; artifact [`results/allocator_overhead_e93c6310.txt`](../results/allocator_overhead_e93c6310.txt); workload: `example_allocator_overhead`.)*

Every `mem_used` and `mem_held` cell is identical in all four runs, and RSS varies by at most 0.01 B/key. These cells come from a different host and allocator build than the table above, so they are not a paired comparison with its columns. `mem_used` on strings moved because design B counts shells and suffix leaves at their accounted size: 38.76 → 45.27 on the prefix shape and 60.86 → 64.89 on UUIDs, against the `7e922d52` table at the head of this section. Engine retention is 3.85 B/key on the prefix shape and 4.83 on UUIDs. The integer rows are unchanged by design B and are not repeated. Size classes at 8-byte granularity, which would also help the short suffixes, are tracked in [#1109](https://github.com/orieg/expanse/issues/1109).

**A drained map returns its memory on `shrink_to_fit()` or `clear()`** *(measured: Intel Xeon E5-2697 v4, glibc 2.41, commit dabd13f8; artifact [`results/strmap_drain_retention_dabd13f8.txt`](../results/strmap_drain_retention_dabd13f8.txt); workload: `example_strmap_drain_retention`)*. `examples/strmap_drain_retention.rs` builds 1,000 groups of R 17-byte keys and drains them group by group: an ordered scan of the group, then its keys removed in order. The drained map reports `mem_used()` 0 and still holds 262, 352, 1,548 and 12,165 B/group for R = 10, 100, 1,000 and 10,000 — the counted live heap equals `mem_held()` in every variant, with or without a second `ExpanseMap` and scan buffers beside it, so the retention is the engine's, not the allocator's. RSS after `malloc_trim(0)` stands at 905, 1,139, 3,564 and 24,973 B/group; at R = 10,000 about half of that is the retained pages themselves and the rest is free memory glibc cannot return while those pages sit between it (derived: 24,973 − 12,165). One `shrink_to_fit()` after the drain brings RSS to 610, 565, 586 and 639 B/group, the same as dropping the map; that remainder is present after the map is dropped too, so it is the allocator's, not the map's. All three map types keep a drained tree's blocks for its next insert and return them on `shrink_to_fit()` or `clear()`. Returning them automatically when `remove` takes the last key was measured and not adopted: for the integer maps it cost +0.25% on `map_remove` and +0.19% on `sync_set_remove` without attribution *(measured: `instruction-counts` CI job, run [35954949332](https://github.com/orieg/expanse/actions/runs/35954949332) with the release against run [35954172250](https://github.com/orieg/expanse/actions/runs/35954172250) without it)*, and for the string map, which shipped it in 0.8.1, it made a map that repeatedly empties release and re-carve its pages every cycle: +2,015% on `strmap_oscillate`, +4.00% on `strmap_refill` and +16.5% on `strmap_refill_small` against the same tree without it, and keeping up to eight slab pages instead still cost +44.9%, +1.35% and +6.58%, above the bounds fixed before measuring (5%, 1%, 1%) *(measured: `instruction-counts` CI job, deterministic Callgrind counts on each head: run [36005265036](https://github.com/orieg/expanse/actions/runs/36005265036/job/107652724138) (its Callgrind job; the run itself was cancelled after the job completed) with the release, run [36005344509](https://github.com/orieg/expanse/actions/runs/36005344509) without it, run [36005348087](https://github.com/orieg/expanse/actions/runs/36005348087) with the eight-page variant)*. `tests/test_strmap_drain_release.rs` and `tests/test_intmap_drain_release.rs` pin the behaviour on counted live bytes.

### Instruction counts: issue #1 items 1-3 (measured: callgrind via the `instruction-counts` CI job; deterministic, so these are exact — commit with this section)

Controlled A/B against a branch with all three items reverted, same harness and job. Instructions retired, 50k keys per benchmark; negative is less work.

| benchmark | instructions | est. cycles |
|---|---:|---:|
| `set_insert/random` | **−16.95%** | −17.62% |
| `map_iterate/random` | −14.47% | −15.42% |
| `set_contains/random` | −14.11% | −14.95% |
| `map_ins_slot/random` | −12.28% | −12.62% |
| `map_insert/random` | −12.06% | −12.49% |
| `set_insert/sequential` | −10.73% | −11.42% |
| `map_get/random` | −10.43% | −10.98% |
| `map_insert/small` | −8.90% | −9.95% |
| `map_insert/sequential` | −8.07% | −8.18% |
| `map_remove/random` | −7.44% | −8.36% |
| `set_insert/clustered` | −6.88% | −7.83% |
| `map_get/sequential` | −6.02% | −6.28% |
| `map_insert/clustered` | −2.98% | −3.95% |
| `map_get/clustered` | −2.26% | −3.08% |

All 14 benchmarks improved; nothing regressed. The three changes were: the per-level OCC check hoisted into a const generic (removing ~10 atomic loads per mutation), immediate-edge key handling moved from `Vec` to a stack buffer (removing a malloc/free per insert into an immediate), and width-monomorphized packed key access (`read_packed`/`write_packed`/`lower_bound`).

Two things this table is **not**. It is not a wall-clock claim: instructions are cost, and how much of it a machine hides needs a quiet host to answer. It is also not comparable to the vs-stock ratios, which are wall-clock on different hardware. What it is: reproducible evidence that the engine does measurably less work, at a resolution (0.1%) neither available environment can reach with a timer. Contrast the `memcmp` episode below, where wall-clock at n=1 suggested a 7-11% lookup win that a second run erased.

### Attribution findings (measured: M1 MacBook Pro under load — attribution only, no timing claim; commit with this section)

Profiling a 1M-key random `get` loop (`examples/lookup_profile.rs`, macOS `sample`) attributed **~6% of lookup samples to `memcmp` reached through a dynamic-linker stub**: the linear-leaf key comparison used a runtime-width slice compare, which lowers to a libc call rather than inline code. Monomorphizing the scan over the key width (`leaf::search_fixed::<KB>`) removed the call — the re-profiled binary contains **zero** `memcmp` references on that path. This is a *structural* claim (the call no longer exists), independent of machine load. A controlled A/B through the `bench-report` job could **not** resolve a wall-clock effect: within-arm spread (up to 0.32 on a ~1.5 ratio) matched the between-arm difference. The change is kept because it strictly removes work from the innermost loop, but **no speedup is claimed**.

Callgrind attribution on `map_insert/random` puts **~16% of the arm inside the allocator** (`_int_malloc` 11.2%, `_mid_memalign` 4.7%) — the measured cost of 64-byte alignment taking glibc off its fast `malloc` route, and the case for alignment size classes.

**The CI runner's noise floor.** Across four runs the same ratio varied by up to ±10%, and absolute ns by ±40%, on freshly booted runners at load < 1.7. That puts the minimum detectable effect for this setup around **15–20% at n=2**: fine for catching a structural regression, useless for validating incremental optimization. Adding runs to CI buys little, because the variance is between runner instances rather than within a run. Incremental perf work needs a dedicated quiet host with many rounds and reported confidence intervals; absent that, prefer changes justified *structurally* (work removed, allocations avoided, cache lines not touched) over changes justified by a measured delta this environment cannot resolve.

Method note: attribution is done inside a single process, so co-resident load shifts *how many* samples land, not *where* they land. A/B wall-clock ratios do not share that property and stay deferred (rule 2).

### Concurrent read scaling (`benches/concurrency.rs`, all `Sync*` arms)

*(measured: reference host — Intel i9-12900F, pin `0-15`, governor `powersave`;
commit `76432c5c`; two dispatches of the `concurrency` suite, runs [34881026495](https://github.com/orieg/expanse/actions/runs/34881026495) and
[34882381735](https://github.com/orieg/expanse/actions/runs/34882381735); threads 1, 4 and 16, 18 interleaved rounds of 500 ms windows per
cell, largest foreign busy CPUs over a group 0.04 in both runs;
`docs/benchmarks/concurrency/results/baseline_concurrent_mixed.json` and
`results/baseline_concurrent_mixed_run2.json`)* (workload: `core_concurrency`)

`docs/benchmarks/concurrency/scripts/mixed_concurrency.py` runs the bench as an
instrument: one prefilled structure per engine and workload, whole Williams
cycles of rounds with one window per thread count, each window started at a
barrier after its threads' setup and divided by its own elapsed time. A cell is
the mean over its windows with a BCa 95% interval; C(16) = T(16) / T(1) is
paired within each round, T being read plus write operations per second. Every
cell of both runs, the four-thread counts included, is in
[`docs/benchmarks/concurrency/README.md` §12](benchmarks/concurrency/README.md).
This section's previous figures came from one window per cell that started
before its threads were spawned and divided by the window constant; they are
withdrawn, not comparable with these, and listed in
`.github/superseded-figures.json`.

The same driver's `--step2-gate` mode is the two-build instrument that
[`docs/benchmarks/concurrency/METHODOLOGY.md` §13](benchmarks/concurrency/METHODOLOGY.md)
pre-registers for #568 Step 2 (the `mixed_concurrency_step2_gate` suite). It
builds the head and `1edfa952`, the latter with the head's
`benches/concurrency.rs`. It runs every 50/50 window of `map` and `set` at 1 and
16 threads in its own process with a fresh prefill, and writes the per-round
head / baseline ratio with its BCa interval and §13.4's per-run verdict to
`results/baseline_concurrent_step2_gate.json`.

Its `--update-cells` mode is the #1417 instrument
[`METHODOLOGY.md` §39](benchmarks/concurrency/METHODOLOGY.md) pre-registers (the
`concurrency_update_cells` suite). It runs the bench's opt-in update arms, which
an unset `EXPANSE_BENCH_ENGINES` leaves out: `update` on `map`, `str` and
`bytes` against the same read-then-exchange loop on a reader each thread
registered once, every write a read-modify-write of a present key, at 0% read
and 1, 2, 4 and 8 threads under the pin `0,2,4,6,8,10,12,14`, one process per
window. It writes the per-round paired ratio held / update and its ratio to the
one-thread round, each with its BCa interval, and §39.4's per-run verdict to
`results/baseline_concurrent_update_cells.json`. With `--blob` it runs the same
design on `SyncExpanseBlobMap`'s pair alone (#1575,
[`METHODOLOGY.md` §41](benchmarks/concurrency/METHODOLOGY.md); the
`concurrency_update_cells_blob` and `concurrency_update_cells_blob_fix` suites)
and writes `results/baseline_concurrent_update_cells_blob.json`.

Every arm probes a bounded keyspace (`2 × POP`) since
[#375](https://github.com/orieg/expanse/issues/375), so it measures descent
through a populated tree rather than a miss walk. The prefill inserts 1,000,000
draws over 2,000,000 keys, so at 100% read about 39% of probes hit (derived:
1 − e^(−1/2)); under a mix, writes insert even keys and remove odd ones, which
moves occupancy toward half. Every thread picks a read or a write per operation,
so under a mix the total is a mixed-operation rate, not read scaling.

**`SyncExpanseMap32` arm — the 32-bit protocol-health instrument.** The
single-writer / many-reader `sync32` wrapper has no lock to contend on, so
throughput alone cannot say whether the optimistic path is healthy: a read path
that degrades to permanent `Busy` still "scales". The arm therefore fixes the
roles by protocol — one writer inserting and removing over the upper 4,096 keys
of an 8,192-key space, `N` readers probing all of it with `try_get` after a
prefill of 4,096 draws — and sweeps the **writer's duty** instead of a read
percentage: full duty (the Busy ceiling, not a health number) and 1M, 100k and
10k mutations/s, deadline-paced (a saturated CAN bus is ~10k frames/s). It
reports the **Busy rate** — the share of read attempts abandoned to an open
write bracket — and the writer's **refused** mutations (`ArenaFull` /
`ReclaimBacklog`, the signal of a reader stalling reclamation). The collapse to
watch for is a Busy rate approaching 100% at a paced duty, not a throughput
number.

![sync32 protocol health: Busy rate per writer duty and reader count](./assets/bench_sync32_health.svg)

*(Drawn by `scripts/generate_asset_svgs.py` from the `sync32_health` block of
`docs/assets/data/bench_assets.json`, which `mixed_concurrency.py --write-assets`
writes from the two artifacts and CI's `lint` job checks against them with
`--check-assets` — no value in the chart is typed by hand.)*

| writer duty | readers | validated reads M/s, run 1 [BCa 95%] | writes M/s, run 1 | Busy rate, run 1 | run 2 | refused writes, runs 1 + 2 |
|---|--:|---|---|--:|--:|--:|
| full | 1 | 0.143 [0.129, 0.159] | 12.0 | 99.5% | 99.4% | 0 |
| full | 4 | 1.09 [0.98, 1.22] | 7.49 | 98.2% | 98.2% | 0 |
| full | 16 | 15.7 [14.5, 17.5] | 3.42 | 90.6% | 86.8% | 0 |
| 1M/s | 1 | 36.9 [36.7, 37.1] | 1.00 | 19.3% | 20.9% | 0 |
| 1M/s | 4 | 129 [127, 130] | 1.00 | 18.3% | 19.4% | 0 |
| 1M/s | 16 | 321 [299, 326] | 1.00 | 15.6% | 21.3% | 0 |
| 100k/s | 1 | 49.7 [49.7, 49.8] | 0.100 | 1.81% | 1.85% | 0 |
| 100k/s | 4 | 193 [193, 193] | 0.100 | 1.4% | 1.49% | 0 |
| 100k/s | 16 | 465 [457, 470] | 0.100 | 2.21% | 1.05% | 0 |
| 10k/s | 1 | 51.5 [51.4, 51.7] | 0.010 | 0.159% | 0.156% | 0 |
| 10k/s | 4 | 201 [201, 201] | 0.010 | 0.119% | 0.119% | 0 |
| 10k/s | 16 | 484 [481, 487] | 0.010 | 0.114% | 0.113% | 0 |

Refusals are zero at every duty and reader count in both runs. At the 10k/s duty
the Busy rate is 0.113%–0.159% across both runs, so reads validate at least
99.8% of the time. The paced 1M/s and 100k/s Busy rates move between the
runs — 15.6% and 21.3% with sixteen readers at 1M/s, 2.21% and
1.05% at 100k/s — so those are a band, not a level (rule 18). Before
[#594](https://github.com/orieg/expanse/issues/594) the sixteen-reader rows
refused mutations at full duty and at the 1M/s and 100k/s paces (run
[33556060582](https://github.com/orieg/expanse/actions/runs/33556060582),
measured with the previous single-window harness).

**100% read** (read + write M ops/s):

| arm | keys → values | 1 thread, run 1 | 16 threads, run 1 [BCa 95%] | run 2 | C(16), run 1 [paired BCa 95%] | run 2 |
|---|---|---:|---|---|---|---|
| `SyncExpanseMap` | u64 → u64, 1M draws | 38.2 | 361 [360, 361] | 361 [360, 361] | 9.44 [9.43, 9.46] | 9.44 [9.43, 9.46] |
| `SyncExpanseSet` | u64, 1M draws | 76.4 | 562 [554, 570] | 415 [333, 493] | 7.36 [7.25, 7.46] | 5.44 [4.37, 6.47] |
| `SyncExpanseBlobMap` | u64 → 128-byte payload, 200k draws | 31.0 | 306 [305, 307] | 307 [306, 307] | 9.86 [9.84, 9.88] | 9.87 [9.84, 9.89] |
| `SkipMap<u64, Vec<u8>>` | u64 → 128-byte payload, 200k draws | 3.46 | 38.3 [38.2, 38.4] | 38.4 [38.3, 38.5] | 11.05 [11.01, 11.08] | 11.10 [11.06, 11.14] |
| `RwLock<BTreeMap<u64, (Vec<u8>, u32)>>` | u64 → 128-byte payload, 200k draws | 10.5 | 15.3 [15.2, 15.3] | 16.0 [15.9, 16.0] | 1.45 [1.45, 1.46] | 1.52 [1.52, 1.52] |
| `Mutex<ExpanseBlobMap>` | u64 → 128-byte payload, 200k draws | 41.2 | 5.41 [5.36, 5.45] | 5.27 [5.21, 5.33] | 0.13 [0.13, 0.13] | 0.13 [0.13, 0.13] |
| `SyncExpanseBytesMap` | 37-byte string → u64, 100k draws | 11.4 | 126 [126, 127] | 126 [125, 126] | 11.08 [11.05, 11.11] | 11.03 [10.99, 11.06] |
| `SyncExpanseStrMap` | 37-byte string → u64, 100k draws | 6.89 | 73.3 [71.8, 74.6] | 75.6 [74.1, 76.0] | 10.63 [10.42, 10.82] | 10.99 [10.79, 11.06] |
| `DashMap<Vec<u8>, u64>` | 37-byte string → u64, 100k draws | 15.4 | 130 [130, 130] | 129 [129, 130] | 8.46 [8.44, 8.48] | 8.39 [8.36, 8.45] |
| `Mutex<ExpanseBytesMap>` | 37-byte string → u64, 100k draws | 12.1 | 3.39 [3.37, 3.41] | 3.49 [3.47, 3.51] | 0.28 [0.28, 0.28] | 0.29 [0.29, 0.29] |
| `Mutex<ExpanseStrMap>` | 37-byte string → u64, 100k draws | 8.88 | 2.68 [2.67, 2.69] | 2.67 [2.66, 2.68] | 0.30 [0.30, 0.30] | 0.30 [0.30, 0.30] |

**50% read / 50% write** (read + write M ops/s). These cells ran the harness before #1280: writes inserted even keys and removed odd ones, so after the first window every removal missed, and the two Expanse blob arms timed an insert that failed once their arena reached its cap, so their cells are withdrawn. The repaired workload's cells are in [`docs/benchmarks/concurrency/README.md`](benchmarks/concurrency/README.md) §12.

| arm | keys → values | 1 thread, run 1 | 16 threads, run 1 [BCa 95%] | run 2 | C(16), run 1 [paired BCa 95%] | run 2 |
|---|---|---:|---|---|---|---|
| `SyncExpanseMap` | u64 → u64, 1M draws | 28.0 | 62.5 [53.7, 67.9] | 62.2 [54.6, 66.9] | 2.23 [1.92, 2.43] | 2.23 [1.96, 2.40] |
| `SyncExpanseSet` | u64, 1M draws | 42.9 | 82.9 [76.5, 88.9] | 84.8 [77.4, 91.1] | 1.93 [1.78, 2.07] | 1.98 [1.81, 2.12] |
| `SyncExpanseBlobMap` | u64 → 128-byte payload, 200k draws | withdrawn (#1280) | withdrawn | withdrawn | withdrawn | withdrawn |
| `SkipMap<u64, Vec<u8>>` | u64 → 128-byte payload, 200k draws | 2.05 | 17.5 [17.2, 17.6] | 17.5 [17.3, 17.7] | 8.54 [8.31, 8.69] | 8.54 [8.34, 8.69] |
| `RwLock<BTreeMap<u64, (Vec<u8>, u32)>>` | u64 → 128-byte payload, 200k draws | 8.50 | 3.64 [3.63, 3.64] | 3.55 [3.54, 3.55] | 0.43 [0.43, 0.43] | 0.42 [0.42, 0.42] |
| `Mutex<ExpanseBlobMap>` | u64 → 128-byte payload, 200k draws | withdrawn (#1280) | withdrawn | withdrawn | withdrawn | withdrawn |
| `SyncExpanseBytesMap` | 37-byte string → u64, 100k draws | 4.81 | 3.12 [3.10, 3.14] | 3.11 [3.10, 3.14] | 0.65 [0.63, 0.66] | 0.65 [0.63, 0.66] |
| `SyncExpanseStrMap` | 37-byte string → u64, 100k draws | 6.21 | 4.06 [4.05, 4.07] | 4.03 [4.02, 4.03] | 0.65 [0.65, 0.66] | 0.65 [0.65, 0.65] |
| `DashMap<Vec<u8>, u64>` | 37-byte string → u64, 100k draws | 10.7 | 83.6 [82.6, 85.0] | 83.6 [82.5, 85.1] | 7.80 [7.65, 7.95] | 7.77 [7.60, 7.90] |
| `Mutex<ExpanseBytesMap>` | 37-byte string → u64, 100k draws | 6.25 | 2.52 [2.51, 2.52] | 2.86 [2.86, 2.87] | 0.40 [0.39, 0.41] | 0.46 [0.45, 0.46] |
| `Mutex<ExpanseStrMap>` | 37-byte string → u64, 100k draws | 7.50 | 2.31 [2.31, 2.31] | 2.36 [2.35, 2.36] | 0.31 [0.31, 0.31] | 0.31 [0.31, 0.31] |

**What both runs show.** The arms fall into three key types, and a comparison holds only within one: u64 → u64 over 1M draws (`SyncExpanseMap`, `SyncExpanseSet`, with no third-party arm), u64 → 128-byte payload over 200k (`SyncExpanseBlobMap`, `Mutex<ExpanseBlobMap>`, `RwLock<BTreeMap>`, `SkipMap`), and 37-byte string keys → u64 over 100k (`SyncExpanseStrMap`, `SyncExpanseBytesMap`, their `Mutex` twins, `DashMap`). At 100% read every `Sync*` arm scales to sixteen threads and every `Mutex<Expanse*>` arm falls below its own one-thread throughput: `SyncExpanseMap` reaches C(16) = 9.44 [9.43, 9.46] in both runs; `SyncExpanseBlobMap` 9.86–9.87 against `SkipMap`'s 11.05–11.10, at 306–307 against 38.3–38.4 M ops/s; `SyncExpanseStrMap` 10.63–10.99 and `SyncExpanseBytesMap` 11.03–11.08 against `DashMap`'s 8.39–8.46, which serves the higher level (129–130 against 126 M ops/s for `SyncExpanseBytesMap`); the mutex arms 0.13–0.30 (workload: `core_concurrency`). At 50/50 the two arms that admit concurrent writers scale — `SyncExpanseMap` C(16) = 2.23 [1.92, 2.43] in run 1 and `SyncExpanseSet` 1.93 [1.78, 2.07], with run 2's estimates inside both intervals — and the three that serialise writers lose throughput as threads are added while the concurrent-write structures of their key types scale: `SyncExpanseStrMap` and `SyncExpanseBytesMap` 0.65 against `DashMap`'s 7.77–7.80; the blob arms' 50/50 cells are withdrawn (#1280). `SyncExpanseSet` and `SyncExpanseMap` take writers through optimistic lock coupling on per-node version words (`docs/ARCHITECTURE.md` §4.2); the blob, string and bytes wrappers serialise writers on one mutex. The integer arms have no baseline of their key type in this harness, and what limits their 50/50 scaling is unmeasured.

**What they do not.** `SyncExpanseSet` at 100% read does not reproduce between
the runs: sixteen threads measured 562 M ops/s in run 1 and
415 in run 2, C(16) = 7.36 [7.25, 7.46] against 5.44 [4.37, 6.47]. Run 2 holds one
contiguous episode: in rounds 3–9 every sixteen-thread window
measured 183–201 M ops/s against 541–567 M in its other rounds, and
4 of those rounds' four-thread windows 87–94 M against 287–292 M,
while every one-thread window stayed at 76 M; the group's foreign busy-CPU
delta was 0.01. The cause is unmeasured, so the cell's level is not
claimed. The `sync32` full-duty cell is heavy-tailed in run 2 (3 of its
18 sixteen-reader windows at 59–127 M ops/s against
13–24 M). Across every cell, 22 of 78 throughput intervals do
not overlap between the runs: the `SyncExpanseSet` 100%-read cells move by up to
26%, and the other 19 by at most 13.8%, the
between-run spread rule 18 describes
(`results/baseline_concurrent_mixed.json`).

**Mechanism.** The Step 0 counters describe the single-writer engine: with one
writer and eight readers the readers spent 53–60% of their time spinning on the
odd tree-level version (P0.1 `CONFIRMED` on every integer cell, both runs), the
writer's RFO misses per insert rose ~6× on flat instructions (P0.2
`CONFIRMED`), and `perf c2c` placed about half of the contended-line samples on
the line holding the tree version and the writer mutex *(measured: reference
host, tree at `a1982ff2`; every table generated from the artifacts in
`docs/benchmarks/concurrency/`)*. Multi-writer optimistic lock coupling on
`SyncExpanseSet` and `SyncExpanseMap` followed (`docs/ARCHITECTURE.md` §4.2); its
gates are pre-registered in `docs/benchmarks/concurrency/METHODOLOGY.md` §10 and
evaluated in that suite's README §9, and no counter here attributes the 50/50
scaling above to it. Single-threaded trees skip the version brackets entirely
(`NodeAlloc::occ_enabled`), so the classic engine pays nothing.

### Cortex-M7 on-target

Moved to the suite that owns it:
**[`docs/benchmarks/stm32h747/README.md`](benchmarks/stm32h747/README.md)**.
Every figure, its provenance tag and the surrounding caveats moved verbatim;
nothing was re-measured or re-worded.

### vs stdlib & 3rd-party collections

**`benches/compare.rs` (workload: `core_compare`)** *(measured: 12th Gen Intel Core i9-12900F, 24 threads, 30 MiB L3, Linux 6.8.0, pinned to CPUs 0-15; commit `82eb56af`; runs [42686709479](https://github.com/orieg/expanse/actions/runs/42686709479) and [42691800559](https://github.com/orieg/expanse/actions/runs/42691800559); artifacts [`results/baseline_compare.json`](../results/baseline_compare.json) and [`results/baseline_compare_run2.json`](../results/baseline_compare_run2.json))*. Every cell is the union of the two runs' BCa 95% intervals of the mean (rule 18: the claim ceiling is the union, never one run's interval), in ns per operation unless the header says otherwise. Each artifact carries criterion's 100 per-iteration samples per arm and a load window per arm; the worst foreign load in any window was 0.04 core-equivalents in run 1 and 0.03 in run 2. `HashSet`/`HashMap` are `std::collections`'s, with the default `RandomState` hasher (SipHash-1-3), not a fast hasher: the ratios against them describe a Swiss table paying for SipHash on every probe, not hashbrown with its default foldhash, which the hashbrown comparison suite measures (`docs/benchmarks/hashbrown_comparison/`). Ratios are Expanse's time over the competitor's, so below 1 means Expanse is faster; each is the union of the two runs' two-sample BCa intervals of the ratio of means (`bca_bootstrap_ratio_ci`, the construction `gate_speedup` uses), recomputed from the committed samples. One of those 138 ratio intervals is not a plain BCa interval: `set_insert_build/sequential` against `HashSet` and against `BTreeSet` came out bias-corrected (`bc`) in one run.

**Between-run spread.** The two runs measured the same commit, and 56 of the 106 cells' intervals do not overlap between them (marked †), with a median absolute difference of 0.33% across all 106; the largest are `map_iter/sparse/10000/btree` (+7.7%) and `map_iter/sequential/10000/btree` (−6.4%). Whether that spread is the host or the engine is not measured. **Every head-to-head direction held:** in all 69 Expanse-vs-competitor pairs, both runs' ratio intervals sit on the same side of 1.

**Point lookup, hit, 1,000,000 keys:**

| dist | `ExpanseSet` | `BTreeSet` | `HashSet` (SipHash) | `ExpanseMap` | `BTreeMap` | `HashMap` (SipHash) |
|---|---:|---:|---:|---:|---:|---:|
| sequential | [5.72, 5.76] | [97.74, 98.32] | [11.78, 11.84] † | [11.46, 11.91] † | [106.4, 107.4] | [12.06, 12.25] † |
| random | [36.53, 37.01] † | [104.3, 104.8] | [11.51, 11.74] † | [40.36, 40.87] † | [109.2, 110.2] † | [12.10, 12.20] † |
| clustered | [7.97, 8.03] † | [101.9, 102.7] | [11.78, 11.93] † | [12.79, 12.85] | [107.7, 108.5] | [12.21, 12.36] † |
| sparse | [7.39, 7.44] † | [103.0, 104.2] † | [11.70, 11.78] | [8.34, 8.53] † | [108.8, 109.4] | [11.93, 12.06] † |

**Point lookup, hit, 10,000 keys:**

| dist | `ExpanseSet` | `BTreeSet` | `HashSet` (SipHash) | `ExpanseMap` | `BTreeMap` | `HashMap` (SipHash) |
|---|---:|---:|---:|---:|---:|---:|
| sequential | [4.85, 4.87] | [43.85, 44.02] | [8.73, 8.79] † | [7.12, 7.14] | [45.35, 45.66] | [8.77, 8.82] |
| random | [9.14, 9.30] † | [45.97, 46.19] | [8.76, 8.79] | [10.08, 10.24] † | [45.22, 45.96] † | [8.78, 8.84] † |
| clustered | [5.25, 5.37] † | [45.77, 45.99] | [8.80, 8.84] | [7.30, 7.34] | [46.01, 46.29] | [8.76, 8.86] † |
| sparse | [5.73, 5.78] | [44.30, 44.74] † | [8.76, 8.79] | [7.14, 7.16] | [45.70, 46.02] | [8.77, 8.80] |

**Lookup time ratios, hit (Expanse ÷ competitor):**

| dist | set 10k ÷ `BTreeSet` | set 10k ÷ `HashSet` (SipHash) | set 1M ÷ `BTreeSet` | set 1M ÷ `HashSet` (SipHash) | map 10k ÷ `BTreeMap` | map 10k ÷ `HashMap` (SipHash) | map 1M ÷ `BTreeMap` | map 1M ÷ `HashMap` (SipHash) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| sequential | [0.110, 0.111] | [0.553, 0.558] | [0.058, 0.059] | [0.484, 0.488] | [0.156, 0.157] | [0.807, 0.813] | [0.107, 0.112] | [0.936, 0.986] |
| random (superseded, see the correction below) | [0.198, 0.202] | [1.041, 1.060] | [0.349, 0.354] | [3.139, 3.180] | [0.222, 0.224] | [1.142, 1.164] | [0.367, 0.374] | [3.315, 3.375] |
| clustered | [0.114, 0.117] | [0.594, 0.610] | [0.078, 0.079] | [0.668, 0.682] | [0.158, 0.159] | [0.826, 0.836] | [0.118, 0.119] | [1.037, 1.050] |
| sparse | [0.128, 0.130] | [0.653, 0.659] | [0.071, 0.072] | [0.628, 0.635] | [0.155, 0.156] | [0.812, 0.815] | [0.076, 0.078] | [0.697, 0.709] |

**Correction: the random row is superseded.** The tables above measure `82eb56af`. [#1705](https://github.com/orieg/expanse/pull/1705) (`0df5e2502`, the branchless lower bound for linear leaves of 5 to 24 keys) changed the leaf search every lookup cell reaches, so every lookup row above predates it (AGENTS.md §8.7). The random cells moved most (#1705's outcome record below), and they are restated here; the other rows are not restated cell by cell. The trie-adversarial pair below ran at `4659016f`, after #1705, and re-measured these arms with the same probe streams (workload: `core_compare`) *(measured: 12th Gen Intel Core i9-12900F, Linux 6.8.0, `performance` governor, pinned to CPUs 0-15; commit `4659016f`; runs [43126394060](https://github.com/orieg/expanse/actions/runs/43126394060) and [43133695465](https://github.com/orieg/expanse/actions/runs/43133695465); artifacts [`results/baseline_compare_adversarial.json`](../results/baseline_compare_adversarial.json) and [`results/baseline_compare_adversarial_run2.json`](../results/baseline_compare_adversarial_run2.json))*. Its random cells, built as above (union of the two runs' two-sample BCa 95% ratio intervals, recomputed from the committed samples; every interval `bca`; worst foreign load in any compared arm's window 0.03 core-equivalents; † where the two runs' intervals do not overlap):

| random cell | ÷ `BTreeSet` / `BTreeMap` | ÷ `HashSet` / `HashMap` (SipHash) | superseded ÷ hash at `82eb56af` |
|---|---:|---:|---:|
| set 10k hit | [0.205, 0.207] | [1.022, 1.036] | [1.041, 1.060] |
| set 10k miss | [0.156, 0.157] | [0.722, 0.743] | [0.702, 0.710] |
| set 1M hit | [0.203, 0.207] | [1.752, 1.784] | [3.139, 3.180] |
| set 1M miss | [0.202, 0.204] | [2.137, 2.196] | [3.898, 3.951] |
| map 10k hit | [0.219, 0.221] | [1.117, 1.134] | [1.142, 1.164] |
| map 1M hit | [0.224, 0.226] | [1.940, 2.051] † | [3.315, 3.375] |

The two columns come from different sessions, so no difference between them is claimed here (rule 18); #1705's paired measurement of the change is its outcome record below. On the other three distributions the map's side against `HashMap` is unchanged at `4659016f`: faster on sequential ([0.769, 0.785] at 10k, [0.957, 0.979] at 1M) and sparse ([0.784, 0.806], [0.685, 0.694]) keys, and on clustered keys faster at 10k ([0.795, 0.817]) and slower at 1M ([1.030, 1.080]).

- **vs `BTreeMap`/`BTreeSet`, Expanse is faster in every lookup cell**, from 2.7× (map, random, 1M: ratio [0.367, 0.374], at `82eb56af`; [0.224, 0.226] after #1705, above) to 17× (set, sequential, 1M: ratio [0.058, 0.059]).
- **vs `HashMap`/`HashSet`, it depends on the key distribution and the population.** On hits, uniform-random keys lose at both sizes: after #1705, 1.02–1.13× slower at 10k and 1.75–2.05× slower at 1M (the correction above; 1.04–1.16× and 3.1–3.4× at `82eb56af`, superseded). Sequential, clustered and sparse keys win, except the map at 1M on clustered keys (ratio [1.037, 1.050]), where `HashMap` is faster. On sequential keys at 1M the map is faster in both runs, ratio [0.936, 0.986]. An earlier pair of runs at the same commit, whose artifacts carried no load window and are not committed (below), put that cell's point estimates on opposite sides of parity, so its direction rests on these two runs alone.
- **Random lookup gets worse with scale.** Against `HashMap` the random-key ratio goes from [1.117, 1.134] at 10k keys to [1.940, 2.051] at 1M after #1705 (from [1.142, 1.164] to [3.315, 3.375] at `82eb56af`, superseded). Never quote a random-key ratio without its population. Misses do not follow the hit pattern: a random-key set miss is faster than `HashSet` at 10k ([0.722, 0.743] after #1705) and slower at 1M ([2.137, 2.196]). At 4M keys, on the `82eb56af` pair, `ExpanseMap` is marginally faster than `HashMap` on hits and 1.6× slower on misses (table below). #1705 did not move that miss cell in the pair of runs it took before and after the change, [1.570, 1.593] and [1.559, 1.605] (runs [42913420303](https://github.com/orieg/expanse/actions/runs/42913420303) and [42917800666](https://github.com/orieg/expanse/actions/runs/42917800666), workload: `core_compare`).
- **What the 1M gap is made of, after #1705.** `scripts/perf_counters.py` on `crates/expanse/examples/perf_point_lookup.rs` in the compare suite's shape (4096 probes looped, 500 passes, 100% hit, 10 paired build/probe runs per cell, BCa 95%, `cpu_core` pin), at `fbf4fd0ff` (workload: `example_perf_point_lookup`), a pre-rebase head of #1705 whose `leaf.rs` is identical to the merged change, cycles per probe at 1M are 108.7 [107.8, 109.7] and 108.4 [107.5, 109.1] for `ExpanseMap` against 54.7 [52.9, 57.4] and 52.9 [50.7, 54.5] for `HashMap`. Of that, `cycle_activity.stalls_l2_miss` (cycles stalled with a demand load missing L2 outstanding) is 25.5 [24.8, 26.3] and 25.0 [24.4, 25.4] against 2.2 [1.3, 3.2] and 1.4 [0.2, 1.9]: about 23.4–23.6 of the 54.1–55.5 extra cycles, derived from the point estimates *(measured: reference host, P-cores, `powersave` governor, `fbf4fd0ff`; [`results/counters_point_lookup_stalls_fbf4fd0ff_probes4096_run1.json`](../results/counters_point_lookup_stalls_fbf4fd0ff_probes4096_run1.json) and [`_run2`](../results/counters_point_lookup_stalls_fbf4fd0ff_probes4096_run2.json); per-probe figures are the artifacts' per-cell counts ÷ 2,048,000 probes)*. The rest of the difference is not attributed, and which of the trie's accesses miss L2 is not isolated by this counter. That this harness's cycle gap and the `compare` suite's time ratio share one cause is a hypothesis (different harnesses). `ExpanseMap` is marginally faster than `HashMap` on hits and 1.6× slower on misses (table below).

**Set lookup, miss** (half of each set probe stream misses; misses are drawn from the population's generator and rejected on membership):

| dist | `ExpanseSet` 10k | `BTreeSet` 10k | `HashSet` (SipHash) 10k | `ExpanseSet` 1M | `BTreeSet` 1M | `HashSet` (SipHash) 1M |
|---|---:|---:|---:|---:|---:|---:|
| sequential | [3.90, 3.97] | [18.84, 18.90] | [8.88, 8.96] † | [5.18, 5.20] | [31.32, 31.59] † | [9.57, 9.61] † |
| random | [6.29, 6.34] | [46.93, 47.25] | [8.91, 8.98] † | [37.31, 37.57] | [106.8, 107.7] † | [9.49, 9.58] † |
| clustered | [3.55, 3.62] | [12.49, 12.55] | [8.84, 8.89] † | [3.66, 3.73] | [16.67, 16.73] | [9.44, 9.51] † |
| sparse | [4.15, 4.23] † | [18.84, 18.89] | [8.80, 8.88] † | [4.06, 4.08] | [31.29, 31.59] † | [9.47, 9.58] † |

**Cold-DRAM point lookup, random keys, 4,000,000 keys (`map_get_cold_dram`):**

| probe | `ExpanseMap` | `BTreeMap` | `HashMap` (SipHash) | Expanse ÷ `BTreeMap` | Expanse ÷ `HashMap` (SipHash) |
|---|---:|---:|---:|---:|---:|
| hit | [50.68, 50.93] | [234.3, 236.2] † | [51.50, 51.87] † | [0.215, 0.217] | [0.980, 0.985] |
| miss | [23.67, 23.82] | [246.3, 247.7] | [14.93, 15.10] | [0.096, 0.097] | [1.570, 1.593] |

**Cold-build insert, 100,000 keys (`set_insert_build`;** `iter_batched`, so `Drop` lands outside the timed region):

| dist | `ExpanseSet` (µs) | `BTreeSet` (µs) | `HashSet` (SipHash, µs) | Expanse ÷ `BTreeSet` | Expanse ÷ `HashSet` (SipHash) |
|---|---:|---:|---:|---:|---:|
| sequential | [462.5, 462.8] | [4265.8, 4285.2] † | [1800.4, 1804.7] † | [0.108, 0.108] | [0.256, 0.257] |
| random | [3588.9, 3607.6] † | [6858.7, 6873.8] | [1800.4, 1805.5] † | [0.523, 0.525] | [1.988, 2.003] |
| clustered | [887.6, 890.5] † | [4230.5, 4243.6] † | [1801.1, 1807.2] † | [0.209, 0.210] | [0.493, 0.493] |
| sparse | [2460.7, 2493.9] † | [4203.1, 4213.2] | [1801.0, 1805.5] † | [0.584, 0.592] | [1.363, 1.385] |

Expanse builds faster than `BTreeSet` on every distribution and faster than `HashSet` on sequential and clustered keys. It is 1.4× (sparse) and 2.0× (random) slower than `HashSet` at `82eb56af`. The correction below restates the random and sparse ratios against `HashSet` on the current engine.

**Correction: the random and sparse ratios against `HashSet` are superseded ([#1686](https://github.com/orieg/expanse/issues/1686)).** The table above measures `82eb56af`. Two changes on the set insert walk have landed since then: #1710 (`d191688d2`) and #1865 (`efc59aed2`). That makes the `ExpanseSet` columns of the table stale (AGENTS.md §8.7).

**Design.** The measurement below is a paired run of #1865:
- Builds: base `52d013c17`, main just before #1865, and head `efc59aed2`.
- Rounds: two runs, each of 6 rounds, with base and head alternated within each round. Each round runs one criterion process per build, filtered to the `expanse` and `hash` arms of `set_insert_build/{random,sparse}/100000`.
- Statistics: two-sample BCa 95% intervals of the ratio of means, over each run's per-iteration samples pooled across its rounds.

Results are run 1 | run 2 (workload: `core_compare`) *(measured: 12th Gen Intel Core i9-12900F, 24 threads, 30 MiB L3, Linux 6.8.0, pinned to CPUs 0-15, `powersave` governor as found, rustc 1.98.1; ad-hoc session driver under the host bench lock, 16:19–16:36 UTC on 2026-12-03; artifacts [`results/baseline_compare_set_build_1686.json`](../results/baseline_compare_set_build_1686.json) and [`results/baseline_compare_set_build_1686_run2.json`](../results/baseline_compare_set_build_1686_run2.json))*:

| dist | base ÷ `HashSet` | head ÷ `HashSet` | `ExpanseSet` head ÷ base | `HashSet` head ÷ base (control) |
|---|---:|---:|---:|---:|
| random | 1.838 [1.835, 1.841] \| 1.840 [1.838, 1.842] | 1.832 [1.829, 1.834] \| 1.833 [1.830, 1.835] | 0.994 [0.992, 0.995] \| 0.996 [0.994, 0.997] | 0.997 [0.995, 0.999] \| 1.000 [0.999, 1.001] |
| sparse | 1.147 [1.145, 1.149] \| 1.148 [1.147, 1.150] | 1.101 [1.098, 1.105] \| 1.099 [1.096, 1.103] | 0.957 [0.954, 0.960] \| 0.957 [0.954, 0.960] | 0.997 [0.995, 0.999] \| 1.000 [0.998, 1.001] |

**Hygiene.** Every interval is `bca`, rounded outward to three decimals. Each run's 48 arm windows carry a worst foreign load of 0.01 core-equivalents, and load1 at harvest was at most 2.16. No bench workflow run was queued or in progress, and no login was made to the host during the runs. The `HashSet` code is identical in both builds. Its head ÷ base interval excludes 1 in run 1 (0.997), which bounds how much the host drifted within that run.

- **Sparse moves in both runs.** #1865 lowers the `ExpanseSet` build time by 4.3% (0.957 in each run), far outside the control's drift. Against `HashSet` the ratio falls from 1.147–1.148 to 1.099–1.101.
- **Random moves less.** The `ExpanseSet` build time falls by 0.4–0.6%. In run 1 the control moved 0.3% too. The ratio against `HashSet` falls from 1.838–1.840 to 1.832–1.833, and the base and head intervals are disjoint in both runs.
- **The current figures** are the head column's union: random [1.829, 1.835] and sparse [1.096, 1.105]. They supersede the table's [1.988, 2.003] and [1.363, 1.385], and #1686's [1.932, 1.939] and [1.263, 1.269], which were measured after #1710 at `05d5f2d0a`.
- **No change is claimed against those older figures** (rule 18). They came from different sessions, ran CI's `performance` governor on the pinned CPUs, and measured fewer engine changes. The base column here already reads below them, and that shift is not attributed. Only the base ÷ head pairing above is a paired claim.
- **#1686's done-when condition is not met.** Both cells are still slower than `HashSet`: 1.83× on random keys and 1.10× on sparse keys. #1865 is recorded as an attempt with these numbers.

**Full ordered iteration (`map_iter`, `ExpanseMap::iter()` vs `BTreeMap::iter()`):**

| dist | `ExpanseMap` 10k (µs) | `BTreeMap` 10k (µs) | Expanse ÷ `BTreeMap` 10k | `ExpanseMap` 1M (ms) | `BTreeMap` 1M (ms) | Expanse ÷ `BTreeMap` 1M |
|---|---:|---:|---:|---:|---:|---:|
| sequential | [11.77, 11.86] † | [9.71, 10.78] † | [1.092, 1.221] | [1.88, 1.89] | [2.54, 2.56] † | [0.737, 0.742] |
| random | [66.99, 67.38] † | [10.43, 10.46] | [6.407, 6.456] | [4.08, 4.11] † | [7.27, 7.34] † | [0.558, 0.562] |
| clustered | [11.95, 11.96] | [10.01, 10.07] † | [1.187, 1.194] | [2.10, 2.12] | [2.79, 2.81] | [0.751, 0.758] |
| sparse | [33.08, 33.14] † | [10.19, 11.00] † | [3.009, 3.251] | [3.33, 3.35] † | [3.08, 3.11] | [1.074, 1.088] |

At 1M keys Expanse iterates faster than `BTreeMap` on sequential, clustered and random keys and is slower on sparse keys (ratio [1.074, 1.088]). At 10k keys it is slower on every distribution, by 1.09–1.22× on sequential and clustered keys, 3.0–3.3× on sparse keys and 6.4–6.5× on random keys. The `sparse` distribution is `keys(i) = i << 40`, so all variation sits in bytes 5–7. [#270](https://github.com/orieg/expanse/issues/270) gave the stack iterator a fast path for those immediates.

**Superseded.** This section previously published criterion medians at commits `695b98d`, `4a12f046`, `46529f19`, `1feefadf` and `9244de91` with no committed artifact (among them `ExpanseMap` sequential 11.9 ns vs `BTreeMap` 108.9 ns at 1M, "2.9× to ~14.5×" over `BTreeMap`, and sparse iteration "~2.4× slower"). The tables above replace them. With no artifact behind the old figures, no cross-run change against them is claimed: the cells were re-measured, not shown to have moved.

**Runs not committed.** Five other `compare` runs at `82eb56af` were dispatched to the same host. [42586241801](https://github.com/orieg/expanse/actions/runs/42586241801) and [42604330098](https://github.com/orieg/expanse/actions/runs/42604330098) were discarded by the host guard for foreign load (the second during a Tailscale auto-update) (AGENTS.md §8.17). [42583846403](https://github.com/orieg/expanse/actions/runs/42583846403) and [42653560246](https://github.com/orieg/expanse/actions/runs/42653560246) passed the guard, but their baselines carried no per-case load window (the manifest entry named no `windows` mode then), so `scripts/check_bench_provenance.py` rejects them and they are not used here. [42686737861](https://github.com/orieg/expanse/actions/runs/42686737861) was cancelled while queued and measured nothing.

#### Pre-registration: the buffered-batch iterator ([#1871](https://github.com/orieg/expanse/issues/1871))

A frozen record (§8.8 commit 2), never reconciled in place with what the runs measure. The change under test is `ExpanseMap::iter_batched()` (`crates/expanse/src/iter_batch.rs`): a 16-entry inline buffer read by an `#[inline(always)]` `next()`, filled by an `#[inline(never)]` refill that drives the forward run walker in `crates/expanse/src/iter_runs.rs`. `iter()` is unchanged. The wall-clock instrument is the `expanse_batched` arm of `compare`'s `map_iter` groups, which walks the same map as the `expanse` and `btree` arms with the same sink.

**Observed before this commit, and therefore not evidence for it.** Callgrind `instruction-counts` at four heads of the pull request, the last at `412202de1` (run [48907618020](https://github.com/orieg/expanse/actions/runs/48907618020)): 0 regressions over 327 compared arms; `map_iterate_batched` retires 31.9 instructions per key on 50k sequential keys against `map_iterate`'s 28.8, 32.3 against 29.1 on 50k clustered keys, 35.3 against 106.3 on 10k sparse keys, 70.5 against 121.6 on 10k random keys and 35.1 against 106.4 on 50k sparse keys. No wall-clock run of `iter_batched` exists. Only runs that start after this commit count: one full CI run at the pull request's head, and two `compare` runs at that head on the reference host. A run the host guard discards for foreign load (§8.17) is re-run and the discard disclosed; it is not counted.

**Definitions.**
- *Ratio interval*: `expanse_batched` ÷ `btree` in one `map_iter` group, the union of the two runs' two-sample BCa 95% intervals of the ratio of means (the construction of the `map_iter` table above, workload: `core_compare`).
- *Instruction change*: an arm's PR-versus-main change in the x86-64 deterministic Callgrind job.

**Targets, all of which must hold.**

| cell | bound on the ratio interval's upper end | why |
|---|---|---|
| `map_iter/sequential/10000` | < 1 | #1697's walker reached [0.951, 0.961] here (PR [#1697](https://github.com/orieg/expanse/pull/1697), runs 43112682751 and 43115373633, `95860a165`) |
| `map_iter/clustered/10000` | < 1 | #1697: [0.940, 0.951] |
| `map_iter/sparse/10000` | < 1 | #1697: [0.859, 0.864] |
| `map_iter/sparse/1000000` | < 1 | #1697: [0.307, 0.308] |
| `map_iter/random/10000` | ≤ 3.20 | half the published `iter()` cell's lower end (6.407 / 2), set from the published cell and not from a floor |

**Guards, all of which must hold.**
- `map_iter/{sequential,clustered,random}/1000000`: ratio interval upper end < 1, where `iter()` already wins (published [0.737, 0.742], [0.751, 0.758], [0.558, 0.562]).
- Instruction change at most +0.1% on `boolean_or/expanse_composed_or/*`, `boolean/expanse_composed_and/*`, `boolean_andnot/expanse_composed_andnot/*`, `map_iterate/*`, `set_iterate/*`, `set_range/sequential` and `set_range/clustered`; every other arm inside the automated gate with no `allow-regression:` line.

**Predictions (derived, unmeasured; they decide nothing).** Two scalings, each a published or measured ratio interval multiplied by a ratio of instructions per key. Both assume time per instruction is the same in the two walks, which is not measured.
- *From the published `iter()` cells* (× `map_iterate_batched` ÷ `map_iterate` above; the sequential and clustered counts are 50k fixtures applied to 10k cells): sequential 10k [1.21, 1.35], clustered 10k [1.32, 1.33], sparse 10k [1.00, 1.08], random 10k [3.72, 3.74], sparse 1M [0.354, 0.359]; guards sequential 1M [0.82, 0.82], clustered 1M [0.83, 0.84], random 1M [0.41, 0.41].
- *From #1697's measured cells* (× `map_iterate_batched` ÷ #1697's 10k replica counts, 21.3, 21.5, 25.0 and 48.1 per key; two instruments mixed): sequential 10k [1.43, 1.44], clustered 10k [1.41, 1.43], sparse 10k [1.21, 1.22], random 10k [2.11, 2.15].

Both scalings put the sequential, clustered and sparse 10k targets above 1, so the expected verdict is FAIL. The extra instructions per key against #1697's direct walker are the buffer's store in the refill and the consumer's compare, load and increment (attribution in the pull request body, a replica, not CI).

**Structural floor for 10k random keys (reported, not gated).** Estimated from node counts, not assumed: the Expanse side counts the nodes one full walk visits on the `compare` population, from `ExpanseMap::stats().node_counts`; the `BTreeMap` side is bounded by std's node capacity of 11 keys and minimum of 5 in a non-root node, so between `10000 / 11` and `10000 / 5` leaves. The result is a ratio of nodes visited per key, published as a derived figure beside the measured cell. It is not converted to time.

**Reported, not gated.** `expanse_batched` ÷ `expanse` in every `map_iter` group, the paired effect of the iterator within one run; every other `compare` cell.

**Verdict.** PASS only if every target and every guard holds. Otherwise FAIL, recorded on #1871 with each cell that broke its bound; no bound is moved (§8.19). Adopting `iter_batched` in `iter()` or in the composed operations is a separate change.

**Outcome: PASS** ([#1923](https://github.com/orieg/expanse/pull/1923), third attempt at `474bebdf3`, merged as `26554c53e`). The pre-registration text above is frozen as committed at `5f51c36b9` (§8.7). Two earlier attempts failed against the unchanged bounds before `474bebdf3` met every target and guard:
- **Attempt 1 (`5f51c36b9`, 16-entry `(key, value)` pair buffer): FAIL.** Runs [49133250226](https://github.com/orieg/expanse/actions/runs/49133250226) and [49171630347](https://github.com/orieg/expanse/actions/runs/49171630347) broke the bounds on `map_iter/sequential/10000` ([1.026, 1.061]), `map_iter/clustered/10000` ([0.998, 1.024]) and `map_iter/sparse/10000` ([1.148, 1.162]) (workload: `core_compare`).
- **Attempt 2 (`14b8d6264`, 64-entry `DEFAULT_BATCH` and split key/value arrays on `MapIterBatched`): FAIL.** Runs [49243048467](https://github.com/orieg/expanse/actions/runs/49243048467) and [49252940934](https://github.com/orieg/expanse/actions/runs/49252940934) met seven of the eight `map_iter` bounds and failed `map_iter/sequential/10000` at [1.112, 1.134] (worst foreign load 0.03 and 0.02 core-equivalents; workload: `core_compare`).
- **Attempt 3 (`474bebdf3`, adding out-of-line `drain_bitmap_map` with fixed-length-32 full-subexpanse drains, single-bound `BranchU` immediate-run loops, and unchecked buffer writes): PASS.** Runs [49478288705](https://github.com/orieg/expanse/actions/runs/49478288705) and [49486956522](https://github.com/orieg/expanse/actions/runs/49486956522) (measured: 12th Gen Intel Core i9-12900F, Linux 6.8.0, `performance` governor, pinned to CPUs 0-15, `474bebdf3`, 10 samples per arm, worst foreign load in any `map_iter` arm window 0.02 core-equivalents in both runs; two-sample BCa 95% intervals recomputed from each run's `baseline-compare.json` with `scripts/bca_bootstrap.py`; workload: `core_compare`):

| cell | bound | run 1 `expanse_batched` ÷ `btree` | run 2 `expanse_batched` ÷ `btree` | union | holds |
|---|---|---|---|---|---|
| `map_iter/sequential/10000` | upper < 1 | 0.688 [0.686, 0.688] | 0.682 [0.682, 0.683] | [0.682, 0.688] | yes |
| `map_iter/clustered/10000` | upper < 1 | 0.726 [0.724, 0.727] | 0.734 [0.733, 0.734] | [0.724, 0.734] | yes |
| `map_iter/sparse/10000` | upper < 1 | 0.902 [0.899, 0.905] | 0.903 [0.902, 0.904] | [0.899, 0.905] | yes |
| `map_iter/sparse/1000000` | upper < 1 | 0.326 [0.325, 0.327] | 0.323 [0.321, 0.324] | [0.321, 0.327] | yes |
| `map_iter/random/10000` | upper ≤ 3.20 | 2.146 [2.141, 2.151] | 2.151 [2.145, 2.155] | [2.141, 2.155] | yes |
| `map_iter/sequential/1000000` (guard) | upper < 1 | 0.571 [0.567, 0.574] | 0.573 [0.570, 0.576] | [0.567, 0.576] | yes |
| `map_iter/clustered/1000000` (guard) | upper < 1 | 0.394 [0.392, 0.398] | 0.397 [0.395, 0.399] | [0.392, 0.399] | yes |
| `map_iter/random/1000000` (guard) | upper < 1 | 0.509 [0.507, 0.510] | 0.514 [0.513, 0.516] | [0.507, 0.516] | yes |

- **Paired within-run ratio (`expanse_batched` ÷ `expanse`, reported):** below 1 in all eight `map_iter` cells of both runs; closest to 1 is `map_iter/random/1000000` at union [0.906, 0.922], and `map_iter/sequential/10000` is [0.576, 0.580] (workload: `core_compare`).
- **Instruction counts (`instruction-counts` guard and new arms):** CI run [49332152296](https://github.com/orieg/expanse/actions/runs/49332152296) (job `151873075671`, x86-64 Callgrind at `474bebdf3`; workload: `core_instructions`) reported 0 regressions across all 325 arms with a `main` baseline (including `map_iterate/*`, `set_iterate/*`, `set_count_range/*`, `set_range/*`, and the `domain_search_instructions` composed Boolean arms). Per-key instructions retired (`iter()` control vs `iter_batched()`, workload: `core_instructions`): `map_iterate` 50k random 106.2 vs 70.7, sequential 28.8 vs 18.4, clustered 29.1 vs 22.7, sparse 106.4 vs 25.6, 10k random 121.6 vs 63.7, 10k sparse 106.3 vs 25.8; `set_iterate` 50k random 130.2 vs 112.0, sequential 11.4 vs 10.7, sparse 95.4 vs 21.2, 10k random 129.5 vs 73.8, 10k sparse 95.3 vs 21.4; `set_or_count` vs `set_or_count_batched` (33,333 union keys) random 215.1 vs 134.4, sequential 78.2 vs 47.9, clustered 79.2 vs 49.2, sparse 209.3 vs 67.2.
- **Scope:** the PASS holds for `DEFAULT_BATCH = 64` at `474bebdf3` on `core_compare` on the reference host, not for the frozen 16-entry specification; any later change to the refill path re-opens the gate.

#### Pre-registration: adopting the buffered-batch iterator in composed Boolean operations ([#1871](https://github.com/orieg/expanse/issues/1871))

A frozen record (§8.8 commit 2), never reconciled in place with what the runs measure. With `ExpanseSet::iter_batched()` (`DEFAULT_BATCH = 64`) having passed its iteration gate in [#1923](https://github.com/orieg/expanse/pull/1923), this record gates switching the composed Boolean posting-list operations in `crates/expanse/benches/search_common/mod.rs` (`expanse_or_count`, `expanse_and_merge` behind `expanse_and_count`, `expanse_andnot_count`, and the pre-#348 ordered-merge builders `expanse_{and,or,andnot}_build_v1`) from `ExpanseSet::iter()` to `ExpanseSet::iter_batched()`. `ExpanseSet::iter()` itself and the native structural trie-algebra kernels (`intersection_len`, `union_len`, `difference_len`, `intersection`, `union`, `difference`, `symmetric_difference`) are unchanged.

**Math-first derivation (§8.8 commit 1: `scripts/iter_batched_composed_bounds.py`).** From the deterministic x86-64 Callgrind counts on `main` at `4095cd9bc` ([run 52034053717](https://github.com/orieg/expanse/actions/runs/52034053717), job `160898821893`; workloads `core_instructions` and `domain_search_instructions`):
1. *Leaf-density regime in `search_instructions`:* `POP = 50,000` draws from `universe = 100,000` yield an expected deduplicated cardinality of `100,000 × (1 − (1 − 1/100,000)^50,000) ≈ 39,347.1` keys (`~39.3%` leaf density) on `sparse`, so all four `search_instructions` distributions (`dense`, `clustered`, `sparse`, `zipfian`) operate primarily on bitmap leaves rather than wide 64-bit sparse-immediate leaves.
2. *`Peekable` union merge (`expanse_composed_or/*`):* shrinking `next()` to an inline buffer check removes two inlined `RawIter::next` state machines from the `Peekable` merge loop. Scaling the `main` `expanse_composed_or` baselines (`4,940,544` dense, `4,610,015` clustered, `4,867,452` sparse, `2,086,821` zipfian) by the measured `set_or_count_batched ÷ set_or_count` bitmap-leaf ratios (`0.5890` sequential, `0.5976` clustered) projects `−40.2%` to `−41.1%` instructions across all four distributions (workload: `domain_search_instructions`).
3. *Non-`Peekable` intersection merge (`expanse_composed_and/*`) and membership difference (`expanse_composed_andnot/*`):* additive step-cost subtraction using the conservative bitmap-leaf `set_iterate` saving (`11.3813 → 9.7686` instructions per key, `−1.6127` per step) projects `−3.5%` to `−9.3%` on `expanse_composed_and/*` and `−0.9%` to `−1.3%` on `expanse_composed_andnot/*` (where invariant `b.contains(x)` point lookups dominate total instructions) (workload: `domain_search_instructions`).

**Instrument.** The `instruction-counts` x86-64 deterministic Callgrind job (plus `callgrind-smoke`, `test-aarch64`, and `wasm-fuel`) comparing the pull request head against its `main` merge base.

**Targets and guards, all of which must hold.**
- **T1 (`Peekable` composed union):** in `search_instructions`, all four `boolean_or/expanse_composed_or/{dense,clustered,sparse,zipfian}` arms change by **at most `−25.0%`** (a reduction of at least `25.0%`) against `main` (workload: `domain_search_instructions`).
- **T2 (composed intersection and difference):** all four `boolean/expanse_composed_and/{dense,clustered,sparse,zipfian}` arms and all four `boolean_andnot/expanse_composed_andnot/{dense,clustered,sparse,zipfian}` arms retire **strictly fewer instructions (`< 0.0%`)** than `main` (workload: `domain_search_instructions`).
- **G1 (untargeted arms):** every other Callgrind arm across `instructions`, `search_instructions` (`expanse_native_{and,or,andnot}/*`, `expanse_materialize/*`, `expanse_wand/*`, `roaring_*`), `vs_stock`, `smoke_instructions` (x86-64 and AArch64), and every `wasm-fuel` arm stays within **`+0.1%`** of `main`, with no `allow-regression:` override.

**Wall-clock scope.** Changing `search_common` modifies the `composed` helper functions timed by `search_boolean` (`docs/benchmarks/search_inverted_index/README.md`, Pillar 1). Per §8.7 and §8.10, that suite's README records an explicit disclosure that its published `composed` wall-clock column at `9c0026c8` measured `ExpanseSet::iter()` prior to `iter_batched()` adoption and that re-measuring the wall-clock `composed` column is deferred pending a reference-host `search_boolean` run (#1871).

**Verdict.** `PASS` iff T1, T2, and G1 all hold on the pull request's CI run. Otherwise `FAIL`: the `search_common` change is reverted and the failing arm counts are recorded on #1871 with no bound moved (§8.19).

**Outcome: FAIL** ([#1958](https://github.com/orieg/expanse/pull/1958), measured at `33b2aad59` against merge base `a79882785` in CI [run 52707694490](https://github.com/orieg/expanse/actions/runs/52707694490), job `163126546591`, x86-64 Callgrind; workload: `domain_search_instructions`). T1 and G1 held, T2 failed on all eight cells, and `crates/expanse/benches/search_common/mod.rs` (together with `docs/benchmarks/search_inverted_index/README.md`) is reverted to `ExpanseSet::iter()` with no bound moved (§8.19):

| gate | arm (`domain_search_instructions`) | `main` (`a79882785`) Ir | `33b2aad59` Ir | Δ Ir (%) | `main` → `33b2aad59` Total R+W (%) | bound | holds |
|---|---|---:|---:|---:|---:|---|---|
| T1 | `boolean_or/expanse_composed_or/dense` | 4,940,544 | 2,653,473 | −46.29% | 7,575,736 → 3,755,439 (−50.43%) | ≤ −25.0% | yes |
| T1 | `boolean_or/expanse_composed_or/clustered` | 4,610,015 | 2,788,053 | −39.52% | 6,823,665 → 3,760,505 (−44.89%) | ≤ −25.0% | yes |
| T1 | `boolean_or/expanse_composed_or/sparse` | 4,867,452 | 3,090,765 | −36.50% | 7,095,475 → 4,084,017 (−42.44%) | ≤ −25.0% | yes |
| T1 | `boolean_or/expanse_composed_or/zipfian` | 2,086,821 | 1,488,571 | −28.67% | 3,042,450 → 1,984,740 (−34.77%) | ≤ −25.0% | yes |
| T2 | `boolean/expanse_composed_and/dense` | 1,303,809 | 1,382,112 | +6.01% | 1,836,432 → 1,758,500 (−4.24%) | < 0.0% | **no** |
| T2 | `boolean/expanse_composed_and/clustered` | 1,911,460 | 2,192,073 | +14.68% | 2,513,062 → 2,630,000 (+4.65%) | < 0.0% | **no** |
| T2 | `boolean/expanse_composed_and/sparse` | 2,173,081 | 2,501,810 | +15.13% | 2,808,042 → 2,966,573 (+5.65%) | < 0.0% | **no** |
| T2 | `boolean/expanse_composed_and/zipfian` | 1,024,862 | 1,256,949 | +22.65% | 1,348,152 → 1,544,139 (+14.54%) | < 0.0% | **no** |
| T2 | `boolean_andnot/expanse_composed_andnot/dense` | 6,121,567 | 6,165,105 | +0.71% | 7,927,808 → 7,891,820 (−0.45%) | < 0.0% | **no** |
| T2 | `boolean_andnot/expanse_composed_andnot/clustered` | 5,473,949 | 5,494,747 | +0.38% | 7,034,966 → 6,977,983 (−0.81%) | < 0.0% | **no** |
| T2 | `boolean_andnot/expanse_composed_andnot/sparse` | 5,714,482 | 5,745,826 | +0.55% | 7,253,218 → 7,202,950 (−0.69%) | < 0.0% | **no** |
| T2 | `boolean_andnot/expanse_composed_andnot/zipfian` | 2,594,251 | 2,658,972 | +2.49% | 3,264,315 → 3,309,756 (+1.39%) | < 0.0% | **no** |

- **G1:** 0.00% delta across `instructions`, untargeted `search_instructions` arms (`expanse_native_*`, `expanse_materialize/*`, `expanse_wand/*`, `roaring_*`), `vs_stock`, `callgrind-smoke`, and `wasm-fuel` ([run 52707694490](https://github.com/orieg/expanse/actions/runs/52707694490)).
- **Model gap and attribution (§6, §8.9):** `scripts/iter_batched_composed_bounds.py` plugged in an outdated `set_iterate/sequential` per-step delta (`−1.6127` vs `−0.6792` Ir/key on `main`, `569,139 → 535,180`, workload: `core_instructions`) and lacked a `LeafBitmap1` (`BitmapSet`) baseline because `set_iterate` in `benches/instructions.rs` omits `clustered`. Cause unknown for the T2 instruction increase pending a base-vs-head `callgrind_annotate` attribution and follow-up under [#1871](https://github.com/orieg/expanse/issues/1871).

#### Pre-registration: `SetIterBatched` `MaybeUninit`, zero-SWAR `BitmapSet` drain, buffered cursor API, and composed-union adoption ([#1871](https://github.com/orieg/expanse/issues/1871))

A frozen record (§8.8 commit 2), never reconciled in place with what the runs measure. **This design is informed by `#1958`'s measured Callgrind run above** (`33b2aad59`, CI [run 52707694490](https://github.com/orieg/expanse/actions/runs/52707694490), job `163126546591`) and sequences after [#1960](https://github.com/orieg/expanse/pull/1960) so `search_instructions` is enforced by `perf_report.py --fail-on-regression` and `set_iterate{,_batched}/{clustered,dense_leaf}` (`LeafBitmap1`) exist in the `main` merge-base pass before full CI runs.

**Orthogonal mechanisms and ablation switches (`scripts/iter_batched_bitmap_union_bounds.py`).**
1. *Uninitialised buffer storage (`[MaybeUninit<…>; N]` in `crates/expanse/src/iter_batch.rs`, inverse feature `ablation-zeroinit-iter-batch`):* eliminates `512 B` (`8` cache lines) of eager zero-stores in `SetIterBatched::<64>::new` and `1,024 B` (`16` cache lines) in `MapIterBatched::<64>::new`.
2. *Zero-SWAR out-of-line `drain_bitmap_set` (`crates/expanse/src/iter_runs.rs`, inverse feature `ablation-naive-bitmap-set`):* avoids `u64::count_ones()` (which lowers to a SWAR sequence on baseline `x86-64-v1` without `+popcnt`), draining full 64-key words (`w == u64::MAX && avail >= 64`) in a fixed `0..64` loop (`0` per-bit data-dependent guards vs `128`) and guaranteed-fit partial words (`avail >= 64 || 64 − w.leading_zeros() <= avail`, `BSR` on `x86-64-v1`) in a single-guard `while w != 0` loop (`50%` fewer per-bit guards), falling back to `while w != 0 && n < cap` only on boundary words where `avail < 64` and `64 − leading_zeros(w) > avail`.
3. *Public buffered cursor accessors on `SetIterBatched` and composed-union-only adoption (`crates/expanse/benches/search_common/mod.rs`):* exposes `as_slice`, `fill_buf`, `consume`, and `peek` on `SetIterBatched`, and switches **only** `expanse_or_count` to `ExpanseSet::iter_batched()` (driving `peek` + batch-level `fill_buf`/`consume` tail counting without `core::iter::Peekable`), leaving `expanse_or_build_v1`, `expanse_and_merge`, and `expanse_andnot_count` on `ExpanseSet::iter()` so `"v1 pre-#348"` and non-union arms stay unchanged, with a §8.10 wall-clock deferral note for `composed` `OR` cardinality in `docs/benchmarks/search_inverted_index/README.md`.

**Targets and guards, all of which must hold (`PASS` iff U1–U3, evaluated after rebasing onto `#1960`).**
- **U1 (composed union strictly beats `#1958`'s `33b2aad59` `Peekable<SetIterBatched>` counts):** in `search_instructions`, `boolean_or/expanse_composed_or/*` retires **strictly fewer instructions than `33b2aad59`** on every distribution (`dense < 2,653,473`, i.e. `< −46.29%` vs `main`; `clustered < 2,788,053`, `< −39.52%`; `sparse < 3,090,765`, `< −36.50%`; `zipfian < 1,488,571`, `< −28.67%`; workload: `domain_search_instructions`) — so U1 cannot pass on `#1958`'s unmodified iterator.
- **U2 (`LeafBitmap1` and batched-union standalone reductions):** in `benches/instructions.rs`, `set_iterate_batched/clustered`, `set_iterate_batched/dense_leaf` (from `#1960`), and `set_or_count_batched/clustered` each retire **strictly fewer instructions than `main` (`< 0.0%`)**, and every other `set_iterate_batched/*`, `map_iterate_batched/*`, and `set_or_count_batched/*` arm stays within **`+0.1%`** of `main` (workload: `core_instructions`).
- **U3 (untargeted arms):** every other Callgrind arm across `instructions`, `search_instructions` (including `expanse_composed_and/*`, `expanse_composed_andnot/*`, `expanse_native_*`, `expanse_materialize/*`, `expanse_wand/*`, `roaring_*`), `vs_stock`, `smoke_instructions` (x86-64 and AArch64), and every `wasm-fuel` arm stays within **`+0.1%`** of `main`, with no `allow-regression:` override.

**Verdict.** `PASS` iff U1, U2, and U3 all hold on the pull request's full CI run after rebasing onto `#1960`. Note §8.7: modifying `iter_batch.rs` and `iter_runs.rs` touches paths measured by `#1923`'s `map_iter` wall-clock gate (`core_compare`); any wall-clock claim on `map_iter` or `search_boolean` requires fresh reference-host re-measurement before promotion. If any of U1–U3 fails, the failing mechanism is reverted (or diagnosed via its orthogonal `ablation-*` switch) and recorded under #1871 with no bound moved (§8.19).

**Attempt-1 empirical outcome and disassembly attribution ([#1961](https://github.com/orieg/expanse/pull/1961), measured: `ubuntu-latest` Callgrind, commit `142dfb6f5` vs `d0a1dc3f1`, CI [run 52828041566](https://github.com/orieg/expanse/actions/runs/52828041566), job `163536301569`).**
- **U1 (`PASS`, 4/4 cells):** `boolean_or/expanse_composed_or/dense` `4,940,544 → 1,522,297` (`−69.19%`, `< 2,653,473`), `clustered` `4,610,015 → 1,913,010` (`−58.50%`, `< 2,788,053`), `sparse` `4,867,452 → 2,429,632` (`−50.08%`, `< 3,090,765`), `zipfian` `2,086,821 → 1,237,792` (`−40.69%`, `< 1,488,571`; workload: `domain_search_instructions`).
- **U3 (`PASS`):** `0.00%` delta across `expanse_composed_and/*`, `expanse_composed_andnot/*`, `expanse_native_*`, `roaring_*`, `vs_stock`, `callgrind-smoke` (`x86_64` and `aarch64`), and `wasm-fuel` ([run 52828041566](https://github.com/orieg/expanse/actions/runs/52828041566)).
- **U2 (`FAIL` on Attempt 1; bounds unchanged per §8.19):** `set_iterate_batched/clustered` (`1,043,776 → 917,607`, `−12.09%`), `set_or_count_batched/clustered` (`1,678,287 → 1,654,949`, `−1.39%`), `set_or_count_batched/sequential` (`1,636,877 → 1,577,821`, `−3.61%`), `map_iterate_batched/sequential` (`922,433 → 909,436`, `−1.41%`), `map_iterate_batched/clustered` (`1,137,193 → 1,124,140`, `−1.15%`), and `set_iterate_batched/random` (`5,558,818 → 5,549,028`, `−0.18%`) improved, whereas non-full-bitmap arms exceeded `+0.1%`: `map_iterate_batched/sparse` (`1,279,245 → 1,319,369`, `+3.14%`), `map_iterate_batched/sparse_10k` (`257,980 → 265,919`, `+3.08%`), `set_iterate_batched/dense_leaf` (`1,737,868 → 1,789,485`, `+2.97%`), `map_iterate_batched/random` (`3,536,987 → 3,579,052`, `+1.19%`), `set_iterate_batched/sequential` (`535,180 → 540,522`, `+1.00%`), `set_iterate_batched/sparse` (`1,108,985 → 1,114,409`, `+0.49%`), `map_iterate_batched/random_10k` (`636,620 → 639,679`, `+0.48%`), `set_iterate_batched/sparse_10k` (`223,856 → 224,916`, `+0.47%`), `set_iterate_batched/random_10k` (`740,337 → 743,744`, `+0.46%`), and `set_or_count_batched/sparse` (`2,279,859 → 2,287,204`, `+0.32%`; workload: `core_instructions`).
- **Disassembly attribution (`cargo rustc -p expanse-trie --test test_iter_batched --target x86_64-apple-darwin --release -- --emit=asm -C target-cpu=x86-64`, `rustc 1.94.0`):**
  1. `RunIter<MAP>` (`crates/expanse/src/iter_runs.rs`) lacked `if MAP` on `LeafCursor::BitmapMapAsc` and `if !MAP` on `LeafCursor::BitmapSet`, causing `RunIter<true>` (`MapIterBatched::<64>::refill_next`) to compile an unreachable `drain_bitmap_set` call and spill `self.raw` pointers across non-bitmap arms (`+0.79..+0.84` Ir/key on `map_iterate_batched/{sparse,sparse_10k,random}`). Guarding both arms by `MAP` eliminates the unreachable instantiations (`6,664 → 6,279` static instructions in `MapIterBatched::<64>::refill_next`).
  2. `SetIterBatched::refill_next` called `#[inline(never)] fn refill_buf`, adding `~7` frame instructions per 64-key batch (`782 × 7 ≈ +5,474` Ir, matching `+5,342` Ir on `set_iterate_batched/sequential` and `+5,424` Ir on `set_iterate_batched/sparse`). Marking `refill_buf` `#[inline(always)]` into the three cold `#[inline(never)]` entry points removes the nested call.
  3. Making `drain_bitmap_set` `#[inline(always)]` (now instantiated strictly for `RunIter<false>`), keeping `wi` in a local register, and tightening the zero-SWAR single-guard check to `(64 - (w.leading_zeros() + w.trailing_zeros()) as usize) <= avail` keeps the batch index `n` in `%r11` across `RunIter<false>::fill` and routes odd 31-bit `0xFFFF_FFFE` words (`avail = 31`, `lz = 32`, `tz = 1`) through the single-guard loop while preserving SSE2 vectorization on full `u64::MAX` words; Attempt 2 re-evaluates the unchanged U1–U3 gates.

**Attempt-2 empirical outcome and superseded-cause attribution ([#1961](https://github.com/orieg/expanse/pull/1961), measured: `ubuntu-26.04` Callgrind, `rustc 1.101.0`, commit `cbbb9e211` vs `d0a1dc3f1`, CI [run 52849749646](https://github.com/orieg/expanse/actions/runs/52849749646), job `163608051423`).**
- **U1 (`PASS`, 4/4 cells):** `boolean_or/expanse_composed_or/dense` `4,940,544 → 1,583,660` (`−67.95%`, `< 2,653,473`), `clustered` `4,610,015 → 1,852,216` (`−59.82%`, `< 2,788,053`), `sparse` `4,867,452 → 2,440,933` (`−49.85%`, `< 3,090,765`), `zipfian` `2,086,821 → 1,243,862` (`−40.39%`, `< 1,488,571`; workload: `domain_search_instructions`).
- **U3 (`PASS`):** `0.00%` delta across all untargeted arms, `callgrind-smoke` (`x86_64` and `aarch64`), and `wasm-fuel` ([run 52849749646](https://github.com/orieg/expanse/actions/runs/52849749646)).
- **U2 (`FAIL` on Attempt 2; 10/17 improved, 7/17 exceeded `+0.1%`, bounds unchanged per §8.19):** `set_iterate_batched/clustered` (`1,043,776 → 915,969`, `−12.24%`), `set_or_count_batched/sequential` (`1,636,877 → 1,577,987`, `−3.60%`), `set_or_count_batched/sparse` (`2,279,859 → 2,204,331`, `−3.31%`), `set_iterate_batched/sparse` (`1,108,985 → 1,074,498`, `−3.11%`), `set_iterate_batched/sparse_10k` (`223,856 → 217,013`, `−3.06%`), `set_iterate_batched/random_10k` (`740,337 → 728,577`, `−1.59%`), `map_iterate_batched/sequential` (`922,433 → 909,235`, `−1.43%`), `map_iterate_batched/clustered` (`1,137,193 → 1,124,035`, `−1.16%`), `set_or_count_batched/clustered` (`1,678,287 → 1,664,786`, `−0.80%`), and `set_or_count_batched/random` (`4,479,571 → 4,462,309`, `−0.39%`) improved, whereas 7 arms regressed: `map_iterate_batched/sparse` (`1,279,245 → 1,366,816`, `+6.85%`), `map_iterate_batched/sparse_10k` (`257,980 → 275,413`, `+6.76%`), `set_iterate_batched/sequential` (`535,180 → 567,265`, `+6.00%`), `map_iterate_batched/random` (`3,536,987 → 3,600,154`, `+1.79%`), `map_iterate_batched/random_10k` (`636,620 → 643,305`, `+1.05%`), `set_iterate_batched/random` (`5,558,818 → 5,602,390`, `+0.78%`), and `set_iterate_batched/dense_leaf` (`1,737,868 → 1,746,684`, `+0.51%`; workload: `core_instructions`).
- **Per-IP Callgrind + `objdump -d` attribution (`cargo bench --bench instructions -p expanse-trie --no-run --locked --target x86_64-unknown-linux-gnu`, `rustc 1.100.0`, `valgrind --tool=callgrind --dump-instr=yes`; supersedes Attempt-1 causes 1 and 3 per §8.22.5):**
  1. *Attempt-1 cause 3 superseded:* marking `drain_bitmap_set` `#[inline(always)]` caused LLVM LICM to hoist 14 `movdqa LCPI(%rip), %xmm` SSE2 vector-constant loads from the `0..64` full-word copy loop into the prologue of `SetIterBatched::<64>::refill_next` (executed on every 64-key refill, adding `+34,952` Ir on `set_iterate_batched/sequential`). Keeping only `#[inline(never)] fn drain_bitmap_set_word64` out of line isolates those `%xmm` loads while partial words drain inline in `RunIter::fill`.
  2. *Attempt-1 cause 1 superseded:* removing `LeafCursor::BitmapSet`'s nested `while *word_idx < 4 { while w != 0 { put(…) } }` loop from `RunIter<true>::fill` reduced the static loop-depth spill weight of `&self.vals` and cursor-offset `0x144(%rsi)` in LLVM `RAGreedy`, spilling `&self.vals` (`lea 0x250(%r15); lea 0x450(%r15)` × `49,530` keys on `map_iterate_batched/sparse`) and `0x144(%r15)` (`31,733` `lea`s on `map_iterate_batched/random`). Leaving `RunIter::next()` and `RunIter<true>::fill` identical to `main` restores `%r13`/`%r12`/`%rbp` callee-saved allocation (`−80` Ir vs `main` across all 6 `map_iterate_batched/*` arms).
  3. *`x86-64-v1` `BSR`/`BSF` span-check overhead and dead `self.cur = 0` store:* `RunIter::fill` enters a new `LeafBitmap1` after `RunIter::next()` yields bit 0 (`n = 1, avail = 63`), and strided bitmaps (`0x5555_5555_5555_5555` in `set_or_count_batched/clustered`) paid `~15` `BSR`/`BSF` instructions on `avail = 32` words only to fall back because `64 − (1 + 0) = 63 > 32`. Replacing the `BSR`/`BSF` span check with the pure-ALU predicate `alu_guaranteed_fit_u64` (`scripts/iter_batched_bitmap_union_bounds.py`) and returning `n` from `SetIterBatched::refill_buf` without a dead `self.cur = 0` store removes both overheads; Attempt 3 re-evaluates the unchanged U1–U3 gates.

**Attempt-3 empirical outcome and `rustc 1.101.0` disassembly attribution ([#1961](https://github.com/orieg/expanse/pull/1961), measured: `ubuntu-26.04` Callgrind, `rustc 1.101.0`, commit `ce48b4593` vs `d0a1dc3f1`, CI [run 52865721272](https://github.com/orieg/expanse/actions/runs/52865721272), job `163685435686`).**
- **U1 (`PASS`, 4/4 cells):** `boolean_or/expanse_composed_or/dense` `4,940,544 → 1,518,667` (`−69.26%`, `< 2,653,473`), `clustered` `4,610,015 → 1,827,513` (`−60.36%`, `< 2,788,053`), `sparse` `4,867,452 → 2,455,733` (`−49.55%`, `< 3,090,765`), `zipfian` `2,086,821 → 1,251,153` (`−40.05%`, `< 1,488,571`; workload: `domain_search_instructions`).
- **U3 (`PASS`):** `0.00%` delta across all untargeted `instructions`, `rmw_instructions` (`12/12`), `search_instructions` (`31/31`), `vs_stock`, `callgrind-smoke`, and `wasm-fuel` arms ([run 52865721272](https://github.com/orieg/expanse/actions/runs/52865721272)).
- **U2 (`FAIL` on Attempt 3 despite passing CI's automated `< 0.5%` / `< 5.0%` guard; 12/17 met `U2`, 5/17 missed `U2`'s stricter pre-registered `< 0.0%` / `≤ +0.1%` bar, bounds unchanged per §8.19):** all 6 `map_iterate_batched/*` arms (`−80` Ir each: `random` `3,536,987 → 3,536,907`, `sequential` `922,433 → 922,353`, `clustered` `1,137,193 → 1,137,113`, `sparse` `1,279,245 → 1,279,165`, `random_10k` `636,620 → 636,540`, `sparse_10k` `257,980 → 257,900`), `set_iterate_batched/clustered` (`1,043,776 → 913,104`, `−12.52%`), `set_or_count_batched/sequential` (`1,636,877 → 1,524,271`, `−6.88%`), `set_or_count_batched/clustered` (`1,678,287 → 1,597,958`, `−4.79%`), `set_iterate_batched/sequential` (`535,180 → 534,464`, `−0.13%`), `set_iterate_batched/sparse` (`1,108,985 → 1,109,326`, `+0.03%`), and `set_iterate_batched/sparse_10k` (`223,856 → 223,860`, `+0.002%`) met `U2`, whereas 5 set arms missed `U2`: `set_iterate_batched/dense_leaf` (`1,737,868 → 1,787,138`, `+2.84%`), `set_iterate_batched/random_10k` (`740,337 → 743,952`, `+0.49%`), `set_or_count_batched/random` (`4,479,571 → 4,486,657`, `+0.16%`), `set_iterate_batched/random` (`5,558,818 → 5,565,509`, `+0.12%`), and `set_or_count_batched/sparse` (`2,279,859 → 2,282,255`, `+0.11%`; workload: `core_instructions`).
- **Per-IP Callgrind + `objdump -d` attribution on exact `rustc 1.101.0` (`cargo bench --bench instructions -p expanse-trie --no-run --locked --target x86_64-unknown-linux-gnu`, `rustc 1.101.0`):**
  1. *`LeafCursor::Linear` and `LeafCursor::ImmedRunB` `&mut put` alias reload:* because `&mut put` is passed to out-of-line `drain_bitmap_set_word64`, LLVM `rustc 1.101.0` could not prove `put(n + j, …)` does not alias `&mut self.leaf` fields (`keys_ptr`, `kb`, `prefix`, `inner_keys`, `inner_base`), emitting `lea 0x158(%r14), %r12` (`+48,423` Ir out of `+49,270` Ir on `dense_leaf`), reloading `*keys_ptr`, `*kb`, and `*prefix` from memory on every key, and re-dispatching the 7-way `*kb` jump table per key. Hoisting read-only cursor scalars into local values before `for j in 0..take` restores loop-unswitched vectorization (`dense_leaf` `1,737,855 → 1,707,221`, `−1.76%`; `sparse` `−3.97%`; `random_10k` `−1.98%`).
  2. *Unreachable `LeafCursor::BitmapMapAsc` in `RunIter<false>::fill`:* without `if MAP` on `BitmapMapAsc`, `SetIterBatched::<64>::refill_next` compiled an unreachable `call drain_bitmap_map(&0x148, &mut 0x150, &mut 0x158, &mut 0x144, …)` inside `while n < cap`, causing LLVM LICM to pin three callee-saved registers (`%rbp`, `%r12`, `%r15`) to cursor field addresses and spill `n` (`%r11` → `0x68(%rsp)`, `47,406` spill/reload instructions on `set_iterate_batched/random`). Guarding `BitmapMapAsc` with `if MAP` leaves `RunIter<true>::fill` unchanged (`−80` Ir across all 6 `map_iterate_batched/*` arms) while freeing those callee-saved registers in `RunIter<false>::fill` (`set_iterate_batched/random` `5,558,805 → 5,537,570`, `−0.38%`; `set_or_count_batched/random` `−1.01%`; `set_or_count_batched/sparse` `−3.44%`).
  3. *Out-of-line 64-key `FullExpanse` drain (`#[inline(never)] fn drain_full_expanse_word64`):* draining contiguous 64-key `FullExpanse` slices (`(*hi).wrapping_sub(k) >= 64 && cap - n >= 64`) out of line under `if !MAP` vectorizes full sequential batches without hoisting `%xmm` constants into `refill_next`'s prologue (`set_iterate_batched/sequential` `535,167 → 522,340`, `−2.40%`), yielding strictly negative deltas across all 17 `U2` arms locally under `rustc 1.101.0`; Attempt 4 re-evaluates the unchanged U1–U3 gates on CI.

#### Pre-registration: 32-bit level-1 `FullExpanse` and tightest-ancestor `RawIter32::seek_forward` ([#1962](https://github.com/orieg/expanse/issues/1962))

A frozen record (§8.8 commit 2), never reconciled in place with what the runs measure. This record gates two orthogonal 32-bit engine mechanisms in `crates/expanse/src/{types32,trie32,cursor32}.rs`, each isolated by its own diagnostic inverse feature (§2.7, §8.20):

1. *Level-1 256-key set full-subexpanse edge (`T_FULL = 15` / `Tag32::FullExpanse = 0x0A`, inverse feature `ablation-no-full-expanse32`, `scripts/full_expanse32_bounds.py`):* collapses any full 256-key aligned level-1 `LeafBitmap1_32` (`size_of::<LeafBitmap1_32>() == 64`) in `ExpanseSet32` and `SyncExpanseSet32` to an in-edge `0 B` `T_FULL` descriptor (`w0 = 0`), demoting back to a `255`-key `LeafBitmap1_32` on single-key removal (covered by `MUTATION_HEADROOM = 128` on `Writer32::try_remove` and validated through `seal(still_valid, true)` on `Reader32::try_contains`, §2.3). Eliminates `39 × 64 = 2,496 B` (`3,152 → 656 B`, `−79.19%`) on `bytes_per_key_32` `Clustered sensor timestamps` (`N = 10,000`) and `19,531 × 64 = 1,249,984 B` (`1,409,600 → 159,616 B`, `−88.68%`, `0.493×` of 64-bit `ExpanseSet`'s `323,968 B`) on `search_inverted_index` M5 `prefix` 50% at `10^7` rows.
2. *Tightest-ancestor `RawIter32::seek_forward` (`SetCursor32::advance_to`, `MapCursor32::advance_to`, inverse feature `ablation-root-seek-cursor32`, `scripts/full_expanse32_bounds.py`):* repositions the held `RawIter32` descent stack in place from the current leaf (`0` branch lookups when `target` shares `[31:8]`) or the deepest covering `Frame32` (`1..=3` branch lookups) instead of clearing `self.walk = None` and re-descending from the root on every forward skip. Paired Callgrind arms `set32_cursor_advance{,_stateless}` and `map32_cursor_advance{,_stateless}` (stride-4 ascending skips over `keys32`, added in this commit ahead of the engine change) measure the stateful cursor directly against its stateless `next_at_or_after` twin.

**Targets and one-sided guards, all of which must hold (`PASS` iff F32-1 through F32-4).**
- **F32-1 (exact deterministic 32-bit memory density):** in `bytes_per_key_32` (`memory-budget` CI job and `test_visualizer_sync`), `Clustered sensor timestamps` (`N = 10,000`) measures **exact `656 B` (`0.0656 B/key`)** (`3,152 → 656 B`), every other `bytes_per_key_32` arm changes by **`0 B` (`<= +0.0%`)** (workload: `example_bytes_per_key_32`), and `ExpanseSet32` over `0..5,000,000` (`search_inverted_index` M5 `prefix` 50% at `10^7` rows, pinned by unit test) measures **exact `159,616 B`** (`< 323,968 B` 64-bit `ExpanseSet`).
- **F32-2 (dense 32-bit set instruction reductions):** in `benches/instructions.rs`, `set32_from_sorted_iter`, `set32_insert_sorted`, `set32_iterate/sequential`, and `set32_range/sequential` each retire **strictly fewer instructions than `main` (`< 0.0%`)**, and `set32_insert/sequential` and `set32_remove/sequential` stay within **`<= +0.5%`** of `main` (workload: `core_instructions`).
- **F32-3 (paired 32-bit cursor skip-scan ratio vs stateless twin):** in `benches/instructions.rs`, `set32_cursor_advance/{sequential,clustered}` and `map32_cursor_advance/{sequential,clustered}` each retire **`<= 0.65 ×`** the instructions of their paired `*_cursor_advance_stateless` arm in the same Callgrind run (`>= 35.0%` reduction), and `set32_cursor_advance/random` and `map32_cursor_advance/random` each retire **`< 1.00 ×`** their paired stateless arm (workload: `core_instructions`).
- **F32-4 (one-sided untargeted upper bound):** every 64-bit arm and every other 32-bit arm across `instructions`, `search_instructions`, `vs_stock`, `smoke_instructions` (x86-64 and AArch64), and every `wasm-fuel` arm stays within **`<= +0.1%`** of `main` (one-sided upper bound; any downward shift `<= −0.5%` on an untargeted arm is attributed via `callgrind_annotate`, never treated as a failure), with no `allow-regression:` override.

**Verdict.** `PASS` iff F32-1, F32-2, F32-3, and F32-4 all hold on the pull request's full CI run. Note §8.7: `docs/benchmarks/search_inverted_index/README.md` M5 records a disclosure that its `expanse_set32` table figures were measured at `bc0d3125` prior to `Tag32::FullExpanse` (#1962). If any of F32-1 through F32-4 fails, the failing mechanism is isolated via its `ablation-*` switch or reverted and recorded under #1962 with no bound moved (§8.19).

#### Pre-registration: the map insert walk reads the cached `BranchB` child count ([#1679](https://github.com/orieg/expanse/issues/1679))

A frozen record (§8.8 commit 2), written before the change was built. The change under test: `map_insert_with_path_flat` (`crates/expanse/src/mutate_map.rs`) decides the `BranchB` to `BranchU` upgrade with `mutate::branch_b_child_count`, the sum of the cached `pop_counts` that the set walk has used since #1865, instead of `bitmap.count()`. Nothing else changes; the OCC walk keeps the atomic bitmap count, for the reason #1865 records.

The projections come from `scripts/insert_popcnt_bounds.py` (change A): an exact census of the counts each arm runs at `a3735c33a`, times the 32 instructions between the two sequences in the default x86-64 build. Instrument: CI's `instruction-counts` table on the pull request's head against its merge base (workload: `core_instructions`).

| gate | arms | bound |
|---|---|---|
| P1 | `map_insert/random` (projected −4.29%), `map_clear_refill/random` (−3.97%), `blobmap_insert/random` (−3.41%), `blobmap_insert_inline/random` (−3.69%), `short_bytesmap_insert/zmap` (−3.08%), `map_refill/random` (−2.37%) | each realises at least 80% of its projected percentage |
| P2 | every other arm of the x86-64, AArch64, smoke and `vs_stock` Callgrind jobs, and every `wasm-fuel` arm against main | ≤ +0.1%, with no `allow-regression:` override |

**Expected losses:** none by the arithmetic. The residual is register allocation in the walk, which #1900 measured at +420,083 instructions on `map_insert/dense_leaf` for a larger edit; the arms with the least room are the map-walk arms that count nothing, such as `map_small_tree/hashjudy` and `map_churn/random`.

**Verdict.** `PASS` iff P1 and P2 both hold. If either fails, the change is reverted and recorded here with no bound moved (§8.19). No wall-clock claim is made.

**Result: `PASS`** at `9fdb4b0fc` against merge base `61fa5cb8e` (measured: GitHub Actions `ubuntu` Callgrind and wasmtime fuel, [run 52992479223](https://github.com/orieg/expanse/actions/runs/52992479223); workload: `core_instructions`). No bound was moved and no `allow-regression:` line was used.

| P1 arm | projected | measured | share realised |
|---|---:|---:|---:|
| `map_insert/random` | −4.29% | −4.38% | 1.02 |
| `map_clear_refill/random` | −3.97% | −4.10% | 1.03 |
| `blobmap_insert/random` | −3.41% | −3.47% | 1.02 |
| `blobmap_insert_inline/random` | −3.69% | −3.76% | 1.02 |
| `short_bytesmap_insert/zmap` | −3.08% | −2.84% | 0.92 |
| `map_refill/random` | −2.37% | −2.43% | 1.03 |

P2: no arm rose in the 424 x86-64 Callgrind arms (362 `instructions`, 50 `search_instructions`, 12 `rmw_instructions`) or the 34 x86-64 smoke arms; the largest rise in the 34 AArch64 smoke arms is +0.005% (`strmap_insert/routes`). No `vs_stock` arm rose: that job has no base pass, so its 195 counts were compared with those of [run 52914840114](https://github.com/orieg/expanse/actions/runs/52914840114), whose source tree is identical to the merge base. The largest `wasm-fuel` difference over 66 rows is +0.090% (`set_remove/sequential`), against the committed baseline and present before this change. These are instruction counts; the wall-clock effect is unmeasured.

#### Pre-registration: per-tree `512 B` shared root-leaf nursery `SlabPage` ([#1742](https://github.com/orieg/expanse/issues/1742))

A frozen record (§8.8 commit 2), never reconciled in place with what the runs measure; full specification and derived bounds (`scripts/root_leaf_nursery_bounds.py`) live in [`docs/benchmarks/stressng_comparison/METHODOLOGY.md` §16](benchmarks/stressng_comparison/METHODOLOGY.md#16-pre-registration-per-tree-512-b-shared-multi-class-root-leaf-nursery-slabpage-1742). Plain-tree (`OCC = false`) root-leaf allocations (`alloc_root_leaf*`, inverse diagnostic feature `ablation-no-slab-nursery`) bump-carve from one per-tree `512 B` shared multi-class nursery `SlabPage` (`size_of::<ExpanseMap>() == 712 B`, `alloc_raw_body!` untouched, `0` TLS reads) and retire the nursery page at `pop = 31 -> 32` (`promote_leaf`). `PASS` iff all four bars hold on the PR's full CI run with zero `allow-regression:` overrides: **N1** exact small-array bytes `(1, 1_224, 2)`, `(10, 1_224, 2)`, `(20, 1_608, 3)`, `(31, 1_736, 3)` (`live() == (0, 0)` after teardown), `bytes_per_key` `(1, 16, 512)` and `(20, 384, 896)`, and `nursery_bytes == 0` after promotion to `>= 32` keys; **N2** drain/release, `mem_held`, `no_heap_churn`, Tier-1 Miri, and §2.3 fail-first discrimination; **N3** `map_small_tree/hashjudy <= 0.35 ×` `main`, `judyl_small_array_expanse{,_dl}` `k1, k10, k20, k31 < 0.0%` vs `main`, and `{map,set}_oscillate/random <= 0.0%` vs `main`; **N4** one-sided `<= +0.10%` on every other Callgrind (`instructions`, `vs_stock`, `search_instructions`, `rmw_instructions`, x86-64 and AArch64 `smoke_instructions`) and `wasm-fuel` (`wasm32`, `wasm64`) arm.

#### Pre-registration: lookup-only branchless leaf band ([#1685](https://github.com/orieg/expanse/issues/1685))

A frozen record (§8.8 commit 2), never reconciled in place with what the fresh runs measure. The change under test is the lookup-only branchless lower bound for linear leaves of 5 to 24 keys (`lower_bound_lookup` in `crates/expanse/src/leaf.rs`). It trades instructions and some cache-resident latency for 1M random lookup latency.

**These bounds were set after the observing runs**, so the observing runs are not evidence for them. Observing runs, all at `05d5f2d0a` before the rebase onto `c3e1ed3a3`: CI run [42961177933](https://github.com/orieg/expanse/actions/runs/42961177933); `compare` runs [42959767429](https://github.com/orieg/expanse/actions/runs/42959767429) and [42961896616](https://github.com/orieg/expanse/actions/runs/42961896616); counter artifacts `results/counters_point_lookup_fbf4fd0ff_probes4096_run{1,2}.json` against `results/counters_point_lookup_d191688d2_probes4096_run{1,2}.json`. Only runs that start after the commit adding this section count. Those are one CI run at the pull request's head, two `compare` runs at that head, and one counter pair (the merge base and the head, each built from its own commit, interleaved, two replicates). A run the host guard discards for foreign load (§8.17) is re-run and the discard disclosed; it is not counted.

**Definitions.**
- *Ratio interval*: Expanse ÷ competitor, the union of the two runs' two-sample BCa 95% intervals of the ratio of means (the construction of the tables above, workload: `core_compare`).
- *Shift interval*: Expanse at the head ÷ Expanse in the published pair at `82eb56af` (`results/baseline_compare.json`, `results/baseline_compare_run2.json`). Fresh run *i* is paired with published run *i*, and the result is the union of the two two-sample BCa 95% ratio-of-means intervals. `crates/expanse/src` changed between `82eb56af` and the merge base (#1710), so a shift includes that drift as well as this change.
- *Counter ratio*: cycles per probe at the head ÷ cycles per probe at the merge base. It uses the point estimates of the same replicate of `scripts/perf_counters.py` (`EXPANSE_PERF_PROBES=4096`, `--pops 10000,1000000 --passes 500 --runs 10`), and the bound applies to the larger of the two replicates.
- *Instruction change*: an arm's PR-versus-main change in the CI job named, and for wasm fuel, the head's fuel versus the fuel of main's run at the merge base.

**Target, all of which must hold.** For `map_get/random/1000000/hit` against `HashMap` and `BTreeMap`, and for `set_lookup/random/1000000/hit` and `set_lookup/random/1000000/miss` against `HashSet` and `BTreeSet`, the fresh ratio interval's upper end is at most 0.75 × the published ratio interval's lower end (observed: 0.57–0.62 across the six pairs). Counter ratios at 1M are at most 0.75 for `map_get` and `set_contains` (observed 0.60–0.62).

**Expected losses and their bounds.**

| instrument | arm or cell | bound | observed at `05d5f2d0a` |
|---|---|---|---|
| x86-64 deterministic Callgrind | `map_get/linear_leaf` | ≤ +2.0% | +1.57% |
| x86-64 deterministic Callgrind | `map_get/dense_leaf` | ≤ +2.0% | +1.33% |
| x86-64 deterministic Callgrind | `strmap_get_short/short` | ≤ +2.0% | +1.69% |
| x86-64 deterministic Callgrind | every other arm | ≤ +0.1% | ≤ +0.08% |
| AArch64 Callgrind | `strmap_get`, `strmap_churn`, `judysl_get`, `strmap_insert`, `judysl_insert` (`routes`) | ≤ +0.5% each | +0.12% to +0.36% |
| AArch64 Callgrind, x86-64 smoke Callgrind | every other arm | ≤ +0.1% | ≤ +0.1% |
| wasm32, wasm64 fuel | every arm, against main's run at the merge base | ≤ +0.1% | ≤ +0.05% |
| `compare` | `map_get/random/10000/hit`, `set_lookup/random/10000/{hit,miss}` | shift upper end ≤ 1.10 | 1.004–1.064 |
| `compare` | `set_lookup/random/10000/miss` against `HashSet` | ratio upper end < 1 | 0.759 |
| `compare` | `set_lookup` on `sequential`, `sparse` and `clustered` keys, 10k and 1M, hit and miss (12 cells) | shift upper end ≤ 1.20 | 0.999–1.156 |
| `compare` | those 12 cells against `HashSet` and `BTreeSet` | ratio upper end < 1 | ≤ 0.633 |
| `compare` | every other `map_get` and `map_get_cold_dram` cell | shift upper end ≤ 1.10 | ≤ 1.050 |
| counters | `map_get`, pop 10000 | counter ratio ≤ 1.10 | 1.065, 1.074 |
| counters | `set_contains`, pop 10000 | counter ratio ≤ 1.08 | 1.042, 1.046 |

The `compare` cells this change does not reach (`set_insert_build`, `map_iter`) are reported, not gated: the instruction bounds above already cover their code.

**Verdict.** PASS only if every target holds and every loss is inside its bound. Otherwise the result is FAIL: it is reported with the cell that broke its bound, and no bound is moved (§8.19).

**Outcome: PASS.** It was recorded after the pre-registration above was committed at `b6640076b`, from runs that all started after that commit.
- **Instruction counts.** CI run [43073155997](https://github.com/orieg/expanse/actions/runs/43073155997) at `b6640076b`:
  - x86-64 deterministic: `strmap_get_short/short` +1.69%, `map_get/linear_leaf` +1.57%, `map_get/dense_leaf` +1.33%; every other arm at most +0.05%.
  - AArch64: the five named string arms +0.12% to +0.36%; every other arm at most +0.01%.
  - x86-64 smoke: no arm above 0.
  - wasm fuel: at most +0.01% against main's run [42958706418](https://github.com/orieg/expanse/actions/runs/42958706418) at `c3e1ed3a3`.
- **`compare`.** Runs [43076795686](https://github.com/orieg/expanse/actions/runs/43076795686) and [43079932428](https://github.com/orieg/expanse/actions/runs/43079932428) (measured: 12th Gen Intel Core i9-12900F, Linux 6.8, pinned to CPUs 0-15, `b6640076b`; workload: `core_compare`):
  - `map_get/random/1000000/hit` against `HashMap` is [1.986, 2.029], published [3.315, 3.375]. Across the six target pairs, the fresh upper end is 0.57–0.61 of the published lower end.
  - The largest 10k random shift is 1.050 (`set_lookup` miss). That cell's interval against `HashSet` is [0.740, 0.746].
  - The largest of the 12 set-lookup shifts is 1.142 (sequential, 1M, miss). Every one of the 12 cells stays below 1 against both `HashSet` and `BTreeSet`.
  - The largest other `map_get` shift is 1.036.
- **Counters.** `results/counters_point_lookup_c3e1ed3a3_probes4096_run{1,2}.json` and `results/counters_point_lookup_b6640076b_probes4096_run{1,2}.json`: `map_get` at 10k is 1.068 and `set_contains` at 10k is 1.049, in both replicates; at 1M both are 0.595–0.621.
- **Disclosure, `compare` run 1.** From 18:20 to 18:27 UTC, another session's ssh connection to the reference host hung and stayed open. That session started no work after 17:43. In run 1's load record, foreign load is at most 0.05 core-equivalents in each of the 106 arm windows and 0.02 from start to end, and the host guard reported quiet. Under §8.17 the run is kept.

#### Pre-registration: the lookup walks' keys offset from a table ([#1680](https://github.com/orieg/expanse/issues/1680))

A frozen record (§8.8 commit 2), never reconciled in place with what the runs measure. The change under test is `map_keys_offset_lookup` in `crates/expanse/src/leaf.rs`: the lookup walks (`walk_map_impl`, `step_map`, `locate_slot_impl`) read a linear map leaf's keys offset from a 64-entry table indexed by `pop & 63`, where `cap_class`'s compare chain stood. Nothing else moves; the mutation paths, the 32-bit engine and the OCC reader keep `map_keys_offset`.

**Observed before this commit, and therefore not evidence for it.** A Callgrind replica of `instructions.rs` (rustc 1.99.1, Ubuntu 24.04, base `bf4cc6dd9`, head `036b9f19b`): every arm at most +0.038%; the `sm` and leaf get arms −1.61% to −2.66%. Only runs that start after this commit count: one full CI run at the pull request's head, two increment runs on the reference host, two `compare` runs at the head and two at the merge base, and the same increment runs on the second host when its bench lock is free (pending otherwise, and the verdict says so).

**Definitions.**
- *G/M, G/S, M/S*: the stress-ng arms of `docs/benchmarks/stressng_comparison/scripts/diag_increment.py` — G the head's library, M the merge base's, S stock — as two-sample BCa 95% intervals of the ratio of means of stress-ng's own per-phase rates over each run's 12 rounds, every cell of that suite's METHODOLOGY.md §5 (`diag_increment_analyze.py`). Verdicts are that METHODOLOGY.md's §8 rule over both runs.
- *Shift* and *side*: `scripts/compare_shift.py` over the `compare` runs, on every Expanse cell of `map_get`, `map_get_cold_dram`, `set_lookup` and `map_iter`.
- *Instruction change*: an arm's change against main in the CI job named; for wasm fuel, against main's run at the merge base.

**Target, all of which must hold.**
- `sng_sm_judy_default` gets at W = 1 and W = 8: G/M lower end above 1.0 in both runs. Expected (projected): 1.01–1.06.
- x86-64 deterministic Callgrind: `map_get/sm_10k`, `map_get/sm_1m`, `map_get_slot_ptr/sm_10k` and `map_get_slot_ptr/sm_1m` below main.

**Bounds, every one of which must hold** (the owner's no-regression terms, #1680):

| instrument | arm or cell | bound |
|---|---|---|
| x86-64 deterministic, x86-64 smoke, AArch64 Callgrind | every arm | ≤ +0.1%, and no `allow-regression:` line |
| wasm32, wasm64 fuel | every arm, against main's run at the merge base | ≤ +0.1% |
| stress-ng, reference host | every primary cell-metric (L1) | not SLOWER against stock (G/S) where M/S is FASTER or EQUIVALENT |
| stress-ng, reference host | every primary cell-metric (L2) | G/M upper end not below 0.98 in both runs |
| `compare` | every lookup and iteration cell (C1) | not SLOWER against a competitor at the head where FASTER or EQUIVALENT at the base |
| `compare` | every lookup and iteration cell (C2) | shift lower end not above 1.02 in both pairings |
| CI | full workspace tests (`PROPTEST_CASES=500`), Tier-1 Miri, the differential oracle against stock | pass |
| `git diff` | `crates/expanse-capi`, `include/` | empty |

The concurrency `sync_*` paths are outside the change (the OCC reader keeps `map_keys_offset`); their Callgrind arms are bounded above, and the `concurrency` wall-clock suite is reported, not gated.

**Verdict.** PASS only if every target holds and every bound holds. Otherwise FAIL: the change is reverted and recorded with the cell that broke its bound, and no bound is moved (§8.19).

**Outcome: FAIL**, recorded after the runs; the change (#1726) was closed unmerged. The target held: `sng_sm_judy_default` gets G/M 1.038–1.039, every lower end above 1.0. Two bounds broke:
- **AArch64 Callgrind:** `map_get random` +1.034% in CI run [43312193022](https://github.com/orieg/expanse/actions/runs/43312193022).
- **stress-ng L1 and L2:** `sng_judy_1k` finds G/M 0.968–0.975 at every W in both runs, upper ends 0.974–0.986, and G/S SLOWER where M/S was EQUIVALENT or FASTER.

The record, with the x86-64-v3 diagnostic and the mispredict counts, is `docs/benchmarks/stressng_comparison/README.md`, "Negative: the lookup walks' keys offset from a table" (measured: reference host Intel Core i9-12900F, `b05bc0295` against `9b4df014a`; artifacts `docs/benchmarks/stressng_comparison/results/diagnostic_increment_keyoff_ref_run{1,2}.json`).

#### Pre-registration: a `BranchB`'s level on its first cache line ([#1679](https://github.com/orieg/expanse/issues/1679), [#1680](https://github.com/orieg/expanse/issues/1680))

*Outcome, recorded apart from the frozen text: FAIL under this record and FAIL under the second one below; the change was not merged ([orieg/expanse#1740](https://github.com/orieg/expanse/pull/1740), closed), and `BranchB` on main keeps its field order. Results: `docs/benchmarks/stressng_comparison/README.md`, "Rejected increment: a `BranchB`'s level on its first cache line".*

A frozen record (§8.8 commit 2), never reconciled in place with what the runs measure. The change under test is the field order of `BranchB` in `crates/expanse/src/node.rs`: `bitmap`, `version`, `level`, padding, `subarrays`, `pop_counts`, where `subarrays` and `pop_counts` stood before `version` and `level`. The node stays 128 bytes at 64-byte alignment. No algorithm, instruction sequence, API or protocol changes: `BranchB.version` stays the node's OCC version carrier at a new offset, and the 32-bit engine (`BranchB32`) is not touched.

**Observed before this commit, and therefore not evidence for it.** `crates/expanse/benches/instructions.rs` at main `aacc1add4` under Callgrind's cache simulator with the reference host's P-core geometry (`--D1=49152,12,64 --LL=1310720,10,64 --I1=32768,8,64`; Callgrind 3.22.0, rustc 1.99.1, Ubuntu 24.04 container, `CARGO_PROFILE_BENCH_DEBUG=1`; the model has no prefetcher). On `map_ins_slot/gen_4m`, 4,194,304 inserts read-miss L1D 22,942,584 times, 5.470 per insert. Three loads hold 80.6% of those misses (`callgrind_annotate --auto=yes --inclusive=no`):

| load | simulated L1D read misses | per insert |
|---|---|---|
| a `BranchB`'s `level` (`branch_form_level`, `mutate.rs`), the node's second line | 6,311,029 | 1.505 |
| the bitmap word of the digit (`Bitmap256`, `bits.rs`), the node's first line | 6,311,286 | 1.505 |
| the tag of the child edge followed next (`Edge::tag_byte`, `node.rs`) | 5,863,342 | 1.398 |

The lookup walks read `BranchB.level` as well (`get.rs`). The candidate's layout has not been built or measured.

**Derived before the runs** (`node::tests::branch_b_lines_read_by_field_order`, commit `5685bd9d7`). A descent step reads the digit's bitmap word, `level` and the subexpanse's subarray pointer. With `level` at offset 116 it reads both of the node's lines for every digit. With `level` at 36 and `subarrays` at 40 it reads one line for digits below 96 and two for the rest. So the change removes at most the 1.505 `level` misses per insert, less the steps whose subarray pointer now sits on the second line (digits 96–127). Projected, not measured: about 1.2 fewer per insert.

**Definitions.**
- *D1mr*: Callgrind's simulated L1D read misses of an `instructions.rs` arm under the geometry above, head against merge base, built and run in one container.
- *G/M, G/S, M/S*: the stress-ng arms of `docs/benchmarks/stressng_comparison/scripts/diag_increment.py` — G the head's library, M the merge base's, S stock — as two-sample BCa 95% intervals of the ratio of means over each run's 12 rounds, every cell of that suite's METHODOLOGY.md §5. Verdicts are that METHODOLOGY.md's §8 rule over both runs.
- *Shift* and *side*: `scripts/compare_shift.py` over the `compare` runs, on every Expanse cell of `map_get`, `map_get_cold_dram`, `set_lookup` and `map_iter`.
- *Instruction change*: an arm's change against main in the CI job named; for wasm fuel, against main's run at the merge base.

**Target, all of which must hold.**
- T1, deterministic: `map_ins_slot/gen_4m` D1mr at most 4.470 per insert (a fall of at least 1.0), and `map_remove_revgen/gen_4m` D1mr below the merge base's.
- T2, stress-ng on the reference host: `sng_judy_4m` insert rate and delete rate G/M lower end above 1.0 in both runs at every W.
- T3, the second host (AMD Ryzen 9 9955HX): the same as T2. If that host's bench lock is not free, T3 is pending and the verdict says so.

**Bounds, every one of which must hold.** No exemption is sought: no arm is named for a cost.

| instrument | arm or cell | bound |
|---|---|---|
| x86-64 deterministic, x86-64 smoke, AArch64 Callgrind | every arm | ≤ +0.1%, and no `allow-regression:` line |
| wasm32, wasm64 fuel | every arm, against main's run at the merge base | ≤ +0.1% |
| Callgrind cache simulator | every `map_get*`, `set_contains*`, `map_ins*`, `map_remove*` and `sync_*` arm of `instructions.rs` | D1mr + D1mw at most the merge base's + 0.5% |
| stress-ng, both hosts | every primary cell-metric (L1) | not SLOWER against stock (G/S) where M/S is FASTER or EQUIVALENT |
| stress-ng, both hosts | every primary cell-metric (L2) | G/M upper end not below 0.98 in both runs |
| `compare` | every lookup and iteration cell (C1) | not SLOWER against a competitor at the head where FASTER or EQUIVALENT at the base |
| `compare` | every lookup and iteration cell (C2) | shift lower end not above 1.02 in both pairings |
| `memory-budget` | every row | unchanged |
| CI | full workspace tests (`PROPTEST_CASES=500`), Tier-1 Miri, the differential oracle against stock | pass |
| `git diff` | `crates/expanse-capi`, `include/` | empty |

The `concurrency` wall-clock suite is reported, not gated; the `sync_*` Callgrind arms are bounded above.

**The comparison with stock, reported under its own label.** The change is judged against its merge base, not against stock. Separately, on the same runs: *BEAT* at 4 Mi if `sng_judy_4m` `bogo-ops-per-second-real-time` G/S has its lower end above 1.0 in both runs at every W on both hosts; *INTERMEDIATE* if that holds on one host or at some W only; *NOT MET* otherwise. Not predicted: on main M/S reads 0.963–0.993.

**Verdict.** PASS only if every target holds and every bound holds. Otherwise FAIL: the change is reverted and recorded with the cell that broke its bound, and no bound is moved (§8.19). A PASS with T3 pending is recorded as PASS on the reference host only.

#### Second pre-registration: a `BranchB`'s level on its first cache line, the stock-side bound restated ([#1679](https://github.com/orieg/expanse/issues/1679), [#1680](https://github.com/orieg/expanse/issues/1680))

A frozen record (§8.8 commit 2), written after the first pre-registration above returned FAIL. That verdict stands and is not revised here. This is a new gate on the same change, formed after seeing the first runs, so **no result under it is labelled above INTERMEDIATE** (§8.19), and it is decided on fresh runs only.

**Observed before this commit, and therefore not evidence for it.** The reference-host runs of the first pre-registration (`docs/benchmarks/stressng_comparison/results/diagnostic_increment_branchb_line0_ref_run{1,2}.json`): T2 met, L2 held, and L1 broke at `sng_sm_judy_big` W = 8 `judy-gets-per-sec`, where G/S read 0.998 [0.997, 0.999] in both runs, M/S 0.999 [0.998, 0.999] and 1.000 [0.998, 1.008], and G/M 1.000 [0.999, 1.000] and 0.998 [0.990, 1.000]. Under the bound restated below that cell would hold, since the G/M upper ends are 1.0004 and 1.0001. The restated bound was written with those numbers in view.

**Why L1 is restated.** L1 compares two verdict categories, G/S and M/S, each decided by which side of 1.0 an interval's ends fall. Where both arms sit within a fraction of a percent of stock, the two categories can differ with no measured difference between the arms: M/S read EQUIVALENT only because one run's interval was wide enough to cross 1.0. L1 as written therefore reports a category change, not a slowdown of the head against its base.

**The change under test** is the one above, unchanged. The engine source at this commit equals `21a17c650`'s (`git diff 21a17c650 -- crates include` is empty), and main's engine source equals the merge base `f22da01db`'s, so the runs reuse the two libraries the first runs measured (sha256 `b9437992…` and `9b42a88b…`), checked by hash in each run's provenance.

**Target.** T2 and T3 as above, unchanged.

**Bounds.** Every bound of the first pre-registration, unchanged, except L1, which is replaced by:

| instrument | arm or cell | bound |
|---|---|---|
| stress-ng, both hosts | every primary cell-metric (L1b) | not all three of: M/S FASTER or EQUIVALENT; G/S SLOWER; G/M SLOWER (upper end below 1.0 in both runs) |

L2, C1, C2, the deterministic bounds, `memory-budget`, CI and the empty `crates/expanse-capi` and `include/` diff are as registered. The deterministic bounds were read at `21a17c650` and are exact for an unchanged engine source; they are re-read on this branch's head in CI.

**Runs, fixed here.** Two fresh runs per host of `run.sh <run> <host> increment`, 12 rounds, run numbers 3 and 4, analysed by `scripts/diag_increment_analyze.py --l1-separated` with the eight T2 targets. Verdict categories and the void rule are that suite's METHODOLOGY.md §7 and §8. A void run is discarded, disclosed and repeated; no valid run is repeated or dropped. The `compare` pairings and the second host follow only if the reference host holds.

**The comparison with stock** keeps its own label and rule (BEAT, INTERMEDIATE, NOT MET), evaluated on the fresh runs.

**Verdict.** INTERMEDIATE if every target and every bound holds (on the reference host only, if T3 is pending). Otherwise FAIL, recorded with the cell that broke it. The gate is not restated again for this change. An INTERMEDIATE is not a PASS: whether the change lands on it is the owner's decision.

#### Pre-registration: a `BranchB` without `pop_counts`, level on line 0 ([#1679](https://github.com/orieg/expanse/issues/1679))

A frozen record (§8.8 commit 2), written before the candidate below was built or measured, and never reconciled in place with what the screens or runs measure. Results go to a result section after it.

**The change under test.** `BranchB` in `crates/expanse/src/node.rs` loses `pop_counts`, and its fields are ordered `bitmap` (0..32), `version` (32), `level` (36), padding to 40, `subarrays` (40..104), padding to 128. The node stays 128 bytes at 64-byte alignment. A subexpanse's child count becomes the population count of its 32-bit bitmap word, which sits on line 0; subarray pointers 0..2 sit on line 0 and 3..7 on line 1. Shared and optimistic paths count through `shared_bitmap` (64-bit atomic loads), never through the plain `u32` subword. 64-bit engine only: `BranchB32` (`node32.rs`, `trie32.rs`) is not touched. This differs from the rejected #1740 order (the two records above) in one respect: #1740 kept `pop_counts` on line 1, so a visit that changed a child still read line 1.

**Observed before this commit, and therefore not evidence for it.**
- Callgrind's cache simulator with the reference host's P-core geometry (`--D1=49152,12,64 --LL=1310720,10,64 --I1=32768,8,64`) on main `20609fded`, C-ABI probe `phase_probe del_4m`: 6.73 simulated D1mr per delete against stock's 3.03, of which the `BranchB` bitmap word and `level` take 1.50 each (`docs/benchmarks/stressng_comparison/README.md`, "Diagnostic: which loads miss on the 4 Mi deletes"; per-load rows not committed).
- The PEBS sample in the same section: the `level` load at `+0x74` misses L1D 0.628 times per delete on passes 1–3 (median of 12 processes), no `pop_counts` load is sampled as a miss, and the subarray-pointer load of subexpanses ≥ 4 misses 0.273 per delete.
- #1740's simulated falls: 0.9639 per delete and 1.0688 per insert on the `instructions.rs` gen_4m arms.

**Derived before the build** (`scripts/branchb_line_bounds.py`, commit `a10b1ee14`; unit tests pin every figure here). One byte-3 subtree of the `gen_index` key set is simulated through the ladder constants, counting the visits that touch a `BranchB`'s line 1:

| per operation | inserts (`judy_4m`) | deletes (`del_4m`) |
|---|---|---|
| line-1 touches, main | 24831/16384 = 1.5156 | 193/128 = 1.5078 |
| line-1 touches, this candidate | 3/8 = 0.3750 | 1/4 = 0.2500 |
| direct fall, this candidate | 18687/16384 = **1.1406** | 161/128 = **1.2578** |
| direct fall, #1740's order (reference) | 0.8911 | 0.9027 |
| rebuild events (the model's band) | 0.0080 | 0.0079 |

#1740's measured simulated falls exceed its direct falls by 1.199× (inserts) and 1.068× (deletes): fewer lines touched also evicts fewer others. The direct fall is a count of lines, not a prediction of misses.

**Instruction cost, projected before the build** (x86-64 baseline build, which has no `popcnt` and lowers `count_ones` to a software sequence of about 12 instructions; x86-64-v3 has the instruction). Per visit that changes a `BranchB` child; pass-through visits and every lookup walk are unchanged, since no lookup reads `pop_counts`:
- map insert adding a digit (`mutate_map.rs`): a `pop_counts` load plus the rank count becomes one fused count of rank and subexpanse population, about +3 instructions;
- set insert adding a digit (`mutate.rs`, the flat walk): `branch_b_child_count` (two loads, an add and a multiply, #1865) becomes a count of the whole bitmap, about +45 instructions. #1865 measured the reverse change at −6.34% on `set_insert.random` and −6.83% on `set_insert.sparse`, so those two arms are projected to regress by about that much, which is above the CI gate's thresholds (§6);
- removal that empties a child: a `pop_counts` load becomes one subexpanse count, about +11 instructions.
These are projections; S4 is read on CI's numbers with call counts. **Projected verdict on S4: at risk on the set insert arms.**

**Screens, deterministic, run first and in this order.** A screen that fails stops the sequence; its number is recorded here in the result section and in the pull request, and no hardware run follows.
- **S0, correctness.** `scripts/gate.sh` green; Tier-1 Miri green in CI; the validator's `BranchB` check, with its `pop_counts` clause gone, still fails on a corrupted subarray size (a negative control in `validate.rs`'s tests).
- **S1, deletes.** On `phase_probe del_4m` through the C ABI, under the geometry above (toggle `JudyLDel`), simulated D1mr per delete falls by at least 0.9 × 1.2578 = **1.132** against the merge base, and per-load attribution (`callgrind_annotate --auto=yes`) puts the fall on the `BranchB` header loads (`level`, the subexpanse count).
- **S2, inserts.** The same on `phase_probe judy_4m` (toggle `JudyLIns`): a fall of at least 0.9 × 1.1406 = **1.027** per insert, on the same loads.
- **S3, cache bound.** No `instructions.rs` arm's simulated L1D misses, read plus write, rise by more than 0.5% against the merge base (`scripts/cachesim_arms.py`, both builds in one container). This covers every arm, a superset of #1740's bounded families.
- **S4, instructions.** CI's `instruction-counts` job green with **no** `allow-regression:` line, and every arm above +0.1% on the baseline or the x86-64-v3 suite disclosed with its call counts (§6). The same for `wasm-fuel` against main at the merge base. **Why this differs from #1740's "every arm ≤ +0.1%":** #1740 moved fields and retired identical instructions on all 305 arms; this change replaces a stored count with a computed one by construction, so the bound is the §6 review rule (disclosure with call counts) under the CI gate, not identity. A failing S4 is not overridden.

**Hardware gates, stated now, run only on the owner's approval after S0–S4 hold.** Arms, definitions (G/M, G/S, M/S, BCa, verdict rule, void rule, 12 rounds) are #1740's first record's, unchanged.
- **T1.** `sng_judy_4m` delete rate (`judy-delete-operations-per-sec`) G/S lower end at least 1.0 at W = 1 and W = 2 in both of two reference-host runs.
- **T2.** `sng_judy_4m` delete rate G/M lower end above 1.0 at every W in both runs, on the reference host and on the second host (AMD Ryzen 9 9955HX). If the second host's bench lock is not free, T2 is pending there and the verdict says so.

**Bounds, every one of which must hold.** Restated verbatim from #1740's first record where they apply:

| instrument | arm or cell | bound |
|---|---|---|
| stress-ng, both hosts | every primary cell-metric (L1) | not SLOWER against stock (G/S) where M/S is FASTER or EQUIVALENT |
| stress-ng, both hosts | every primary cell-metric (L2) | G/M upper end not below 0.98 in both runs |
| `compare` | every lookup and iteration cell (C1) | not SLOWER against a competitor at the head where FASTER or EQUIVALENT at the base |
| `compare` | every lookup and iteration cell (C2) | shift lower end not above 1.02 in both pairings |
| `memory-budget` | every row | unchanged |
| CI | full workspace tests (`PROPTEST_CASES=500`), Tier-1 Miri, the differential oracle against stock | pass |
| `git diff` | `crates/expanse-capi`, `include/` | empty |

L1 is the first record's, not the second record's L1b: this record is no looser than #1740's first. Two bounds are added, and none is dropped:
- **Inserts.** `sng_judy_4m` insert rate G/M upper end not below 1.0 in both runs at any W, on either host. #1740's T2 required an insert *gain*; this candidate targets deletes, so the insert phase becomes a no-loss bound, which is stricter than L2 for that metric.
- **`sng_sm_judy_big` W = 8 `judy-gets-per-sec`**, the cell that broke #1740's L1: G/M point estimate at least 0.998 in both runs and upper end at least 1.000 in at least one run, on each host. L1 applies to it as well.
- The deterministic rows of #1740's table (x86-64, smoke, AArch64 Callgrind and wasm fuel at ≤ +0.1%; the cache-simulator bound on five arm families) are replaced by S3 and S4 above, for the reason stated under S4.

**Control cells**, reported beside the verdict, with a prediction each:
- `compare` `map_get/random/1000000/hit` and `set_lookup/random/1000000/hit`: lookups read `level` on line 0 at the head, as under #1740, whose C2 pairings did not slow them; predicted shift ≤ 1.0, not gated beyond C1/C2.
- `compare` `map_iter/random/10000`, a scan cell #1740 read slower in both pairings (1.003, 1.002): predicted within C2, no direction predicted.
- `dns_names` `dns_get` `expanse_ordered` at its largest population: the DNS trie has no `BranchB` (`dns.rs`), so a **predicted null**: shift interval containing 1.0.
- `concurrency` `writer_scaling` map writer cell at W = 2: shared trees count through atomic bitmap loads where they loaded a 16-bit count; reported, no direction predicted.

**Phase counters, pre-registered** (`scripts/diag_phase_counters.py`, `SNG_PHASE_SET=branchb_inc`, `run.sh <run> <host> phase_branchb_inc`; written with this commit, not run). Arms G, M (`SNG_INC_HEAD`, `SNG_INC_BASE`) and S. Shapes `del_4m` and `judy_4m`, each four repetitions in one process, and `del_1k` (10,000 repetitions) as the placement control. Groups `mem` and `stall` under `perf stat`, and `pf` self-counted per repetition (`SNG_SELFCOUNT=1`, `SNG_LAYOUT=3`, as in the repeated-phase diagnostic). 12 rounds, two runs, reference host, under the bench lock and the comparison's pin.
- *Per-process state.* A 4 Mi repetition is in the high-miss state if its `l1d.hwpf_miss` reads 0 (the association the repeated-phase diagnostic recorded), and low otherwise. Readings use repetitions 1–3 in the low state only; the count of high-state repetitions per arm is reported.
- *Reading.* G/M of `mem_load_retired.l1_miss` per delete, BCa 95% over process means: the candidate is read as removing hardware misses if the upper end is below 1.0 in both runs. The fall in misses per delete is compared with the PEBS ceiling below. `del_1k` G/M is reported; a `del_1k` interval excluding 1.0 in both runs is read as a placement effect and noted against the 4 Mi readings.

**Expected (projected, not measured).** Scaling #1740's measured G/M point estimates by the ratio of direct falls (1.2578 / 0.9027 = 1.393 on deletes, 1.1406 / 0.8911 = 1.280 on inserts), on the hypothesis that the rate gain is proportional to the line-1 touches removed: delete rate +4.6% to +6.0% on the reference host and +2.2% to +3.6% on the second host; insert rate +2.6% to +4.1% on the reference host and −0.3% to +1.0% on the second. The second host did not show #1740's insert gain, which this scaling cannot represent. Hardware ceiling from the PEBS sample: of 0.628 `level`-load misses per delete, the visits that stop touching line 1 carry 0.524 if the misses spread evenly over the visits (an unmeasured assumption); T1 asks the candidate to close most of the delete gap to stock, and nothing above predicts that it will.

**Verdict.** PASS only if S0–S4, T1, T2 and every bound hold. Otherwise FAIL, recorded with the screen, target or cell that broke it; the change is not merged and no bound is moved (§8.19).

#### Result: a `BranchB` without `pop_counts`, the deterministic screens ([#1679](https://github.com/orieg/expanse/issues/1679))

*Recorded apart from the frozen record above, which is not edited. Verdict under that record: **FAIL at S3**, so the sequence stopped there: S4 was not read on CI and no hardware run follows (§8.19). The candidate is not merged.*

(measured: Callgrind 3.22.0 cache simulator, `--D1=49152,12,64 --LL=1310720,10,64 --I1=32768,8,64`, rustc 1.99.1, Ubuntu 24.04 container on an x86-64 host; base `2c654f4e4`, head `56884b927`, each built in its own tree and target directory; artifacts `docs/benchmarks/stressng_comparison/results/branchb_no_popcounts/cachesim_probe.json` and `cachesim_arms.json`) (workloads: phase_del_4m, phase_judy_4m, core_instructions)

- **S0: met locally, Miri not read.** `scripts/gate.sh` green at `56884b927` (98 test binaries, 2,439 tests passed; `expanse-php` and `expanse-py` excluded as the gate excludes them). The validator's negative control (`validate::tests::branch_b_subarray_sized_by_the_bitmap`) fails a ninth bit set over a spare slot. Tier-1 Miri runs only on a full CI run, which a failed screen does not start.
- **S1: met.** `phase_probe del_4m`: 6.7325 → 5.3488 simulated D1mr per delete, a fall of **1.3837** against the 1.132 floor. Per load: the `level` load 1.5024 → 1.4460 (it is now the first touch of line 0), the bitmap-word load 1.5006 → 0.0000 (same line, already present), and the subarray-pointer add for subexpanses 3–7 0 → 0.2499, the 1/4 per delete the bound derives for line-1 touches that remain.
- **S2: met.** `phase_probe judy_4m`: 5.3161 → 3.9530 per insert, a fall of **1.3631** against the 1.027 floor. Per load: `level` 1.4968 → 1.4018, bitmap word 1.4967 → 0.0000, subarray-pointer loads on line 1 0 → 0.3621 (0.2803 + 0.0819), against the derived 0.375.
- **S3: FAIL.** 23 of 319 `instructions.rs` arms have simulated L1D misses (read + write) more than 0.5% above the base. 22 are 32-bit arms (`map32_*`, `set32_*`, `sync32_*`), whose engine this change does not touch: all 53 32-bit arms retire identical instructions at base and head, the counts are small (4 → 5 on `set32_iterate.sequential`, 193 → 212 on `map32_remove.clustered`), and the extra misses sit in `trie32.rs`, glibc `malloc` and the bench harness. The 23rd is `sync_set_next_after_scan.sequential`, 126 → 127 (+0.79%), its extra miss in `sync_nav.rs`. The cause of these moves is not measured; the bound is applied as registered and is not moved.
- **Beside the screens, not read as a verdict.** On the same replica, the x86-64 baseline build changes the instructions of 113 of 319 arms: 77 rise above +0.1%, the largest `set_subtree_split.e1024` +9.89%, `set_insert.random` +5.89% and `set_insert.sparse` +5.26% (projected above at about #1865's 6.3% and 6.8%), and 14 fall below −0.1%. On the probe, the C ABI's inserts retire 13.7 more instructions each (+2.15%) and its deletes 7.4 more (+1.06%). CI's `instruction-counts` job, which S4 reads, did not run; by its >5% single-arm rule these replica counts would fail it. Lookups are unchanged in instructions and lose misses: `map_get.random` 123,139 → 118,412 D1mr, `set_contains.random` 98,471 → 94,819.
- **Disassembly.** No `%fs:` access in any map or set insert or remove walk of either library; every walk loads `level` as one byte (`movzbl 0x24(…)`), so no load merges `version` and `level`.

**Where this leaves the candidate.** The line saving is real in the model and larger than the bound required on both 4 Mi phases. It fails a cache bound on arms of an engine it does not change, and the replica's instruction counts show the cost the pre-registration projected on set inserts. Recorded as a negative and not re-registered: the candidate is closed unmerged with [PR 1890](https://github.com/orieg/expanse/pull/1890). Its code, and the commits this section and the record above cite (`a10b1ee14`, `56884b927`), stay on the branch `perf/1679-branchb-line0` at `8800b59e`; only the bounds script, the pre-registration and these artifacts are on `main`. A further attempt on this layout would be a new record with its own label ceiling (§8.19), and would first need a subexpanse count that costs set inserts less than a software population count on the baseline build.

**Trie-adversarial key classes (workload: `core_compare`)** *(measured: 12th Gen Intel Core i9-12900F, 24 threads, 30 MiB L3, Linux 6.8.0, `performance` governor, pinned to CPUs 0-15; commit `4659016f`; runs [43126394060](https://github.com/orieg/expanse/actions/runs/43126394060) and [43133695465](https://github.com/orieg/expanse/actions/runs/43133695465), host guard quiet; artifacts [`results/baseline_compare_adversarial.json`](../results/baseline_compare_adversarial.json) and [`results/baseline_compare_adversarial_run2.json`](../results/baseline_compare_adversarial_run2.json))*. The `set_lookup` and `map_get` groups also run the five classes of [Barrett's Judy versus hash-table comparison](https://www.nothings.org/computer/judy/) (`workload_common::KeyGen`): `rand22`, 22 random bits in the low bytes (a dense random $2^{22}$ sub-range; 890,427 distinct keys of 1M draws, 9,986 of 10k); `rand22_bswap`, the same keys byte-reversed into the top bytes; `ascii_upper` and `ascii_alnum`, one character per byte; and `stride64`, `i * 64`. `map_get` gained a `miss` arm on every distribution, listed below for the four TESTING.md classes too. Misses come from the population's own generator resumed at N and rejected on membership (AGENTS.md §8.6). Cells and ratios are built as in the tables above: unions of the two runs' BCa intervals, † where a cell's two run intervals do not overlap; every ratio interval is a plain BCa interval (`bca`) in both runs. Worst foreign load in any arm's window: 0.02 core-equivalents in run 1 and 0.03 in run 2. Only the new arms are published from this pair; the other arms it re-measured are in the artifacts, and the tables above stay on the 82eb56af pair. `HashSet`/`HashMap` here are `std::collections`'s, with SipHash-1-3.

**`ExpanseSet`, 10,000 keys** (ns per lookup; ratios are Expanse's time over the competitor's):

| dist | case | Expanse | BTree | Hash (SipHash) | Expanse ÷ BTree | Expanse ÷ Hash (SipHash) |
|---|---|---:|---:|---:|---:|---:|
| rand22 | hit | [18.02, 18.21] † | [44.59, 45.18] † | [9.00, 9.17] | [0.401, 0.405] | [1.968, 2.016] |
| rand22 | miss | [12.63, 12.75] | [43.81, 44.22] | [9.14, 9.28] | [0.286, 0.290] | [1.368, 1.389] |
| rand22_bswap | hit | [9.74, 9.95] † | [44.81, 45.39] | [8.96, 9.08] | [0.216, 0.220] | [1.074, 1.109] |
| rand22_bswap | miss | [7.84, 7.91] † | [43.24, 43.50] | [9.13, 9.26] | [0.181, 0.183] | [0.848, 0.865] |
| ascii_upper | hit | [18.83, 19.03] † | [44.91, 45.20] | [9.01, 9.11] | [0.417, 0.423] | [2.070, 2.108] |
| ascii_upper | miss | [18.37, 18.52] † | [43.41, 43.99] | [9.07, 9.23] | [0.418, 0.426] | [2.001, 2.030] |
| ascii_alnum | hit | [17.86, 18.02] † | [45.28, 45.65] | [8.98, 9.11] | [0.392, 0.397] | [1.970, 1.997] |
| ascii_alnum | miss | [16.28, 16.49] † | [44.16, 44.49] | [9.10, 9.26] | [0.366, 0.373] | [1.760, 1.808] |
| stride64 | hit | [15.19, 15.35] | [44.64, 45.23] † | [8.97, 9.13] | [0.338, 0.342] | [1.674, 1.700] |
| stride64 | miss | [4.32, 4.46] † | [18.83, 18.88] | [9.16, 9.33] | [0.229, 0.237] | [0.464, 0.486] |

**`ExpanseSet`, 1,000,000 keys** (ns per lookup; ratios are Expanse's time over the competitor's):

| dist | case | Expanse | BTree | Hash (SipHash) | Expanse ÷ BTree | Expanse ÷ Hash (SipHash) |
|---|---|---:|---:|---:|---:|---:|
| rand22 | hit | [6.74, 6.77] | [97.90, 99.30] † | [11.70, 11.91] † | [0.068, 0.069] | [0.567, 0.577] |
| rand22 | miss | [6.73, 6.76] | [100.7, 101.3] | [13.16, 13.49] † | [0.067, 0.067] | [0.500, 0.513] |
| rand22_bswap | hit | [20.08, 20.22] | [100.3, 101.2] | [11.76, 11.91] | [0.199, 0.201] | [1.689, 1.715] |
| rand22_bswap | miss | [19.86, 20.11] † | [101.8, 102.9] † | [13.49, 13.62] | [0.195, 0.196] | [1.464, 1.485] |
| ascii_upper | hit | [44.79, 44.97] | [103.4, 104.2] | [11.79, 11.94] | [0.430, 0.434] | [3.758, 3.806] |
| ascii_upper | miss | [41.28, 42.12] † | [105.7, 106.5] | [9.69, 9.85] | [0.388, 0.398] | [4.222, 4.311] |
| ascii_alnum | hit | [37.97, 38.19] | [103.4, 104.0] | [11.98, 12.25] † | [0.365, 0.368] | [3.103, 3.178] |
| ascii_alnum | miss | [36.36, 37.17] † | [104.9, 105.6] | [9.70, 9.82] | [0.345, 0.354] | [3.708, 3.821] |
| stride64 | hit | [20.25, 20.34] | [99.53, 100.1] | [11.80, 12.11] † | [0.203, 0.204] | [1.674, 1.721] |
| stride64 | miss | [6.16, 6.19] | [31.26, 31.34] | [9.70, 9.90] † | [0.197, 0.198] | [0.623, 0.637] |

**`ExpanseMap`, 10,000 keys** (ns per lookup; ratios are Expanse's time over the competitor's):

| dist | case | Expanse | BTree | Hash (SipHash) | Expanse ÷ BTree | Expanse ÷ Hash (SipHash) |
|---|---|---:|---:|---:|---:|---:|
| rand22 | hit | [18.96, 19.11] | [46.65, 46.90] | [9.05, 9.22] | [0.406, 0.408] | [2.066, 2.101] |
| rand22 | miss | [13.03, 13.15] | [45.65, 45.89] | [9.06, 9.38] † | [0.285, 0.287] | [1.396, 1.442] |
| rand22_bswap | hit | [10.85, 10.92] | [46.64, 46.82] | [9.04, 9.26] | [0.232, 0.234] | [1.174, 1.205] |
| rand22_bswap | miss | [8.51, 8.57] | [45.32, 45.57] | [9.20, 9.31] | [0.187, 0.189] | [0.917, 0.930] |
| ascii_upper | hit | [20.96, 21.25] † | [47.05, 47.35] | [9.08, 9.28] | [0.443, 0.451] | [2.263, 2.337] |
| ascii_upper | miss | [19.64, 19.84] † | [45.76, 45.98] | [9.15, 9.32] | [0.428, 0.433] | [2.109, 2.163] |
| ascii_alnum | hit | [19.92, 20.34] † | [46.86, 47.06] | [9.12, 9.27] | [0.424, 0.434] | [2.153, 2.226] |
| ascii_alnum | miss | [19.81, 20.04] † | [45.68, 45.94] | [9.13, 9.37] † | [0.433, 0.437] | [2.132, 2.179] |
| stride64 | hit | [16.85, 17.64] † | [46.60, 46.80] | [9.08, 9.19] | [0.361, 0.378] | [1.837, 1.936] |
| stride64 | miss | [6.37, 6.39] | [18.84, 18.89] | [9.17, 9.31] | [0.337, 0.339] | [0.684, 0.695] |
| sequential | miss | [6.39, 6.41] | [18.84, 18.92] | [9.10, 9.33] | [0.338, 0.340] | [0.686, 0.703] |
| random | miss | [7.55, 7.61] | [45.11, 45.29] | [9.17, 9.31] | [0.167, 0.168] | [0.812, 0.828] |
| clustered | miss | [5.77, 5.79] | [12.54, 12.59] | [9.16, 9.30] | [0.459, 0.461] | [0.621, 0.630] |
| sparse | miss | [6.42, 6.44] | [18.83, 18.90] | [9.11, 9.31] | [0.340, 0.341] | [0.691, 0.705] |

**`ExpanseMap`, 1,000,000 keys** (ns per lookup; ratios are Expanse's time over the competitor's):

| dist | case | Expanse | BTree | Hash (SipHash) | Expanse ÷ BTree | Expanse ÷ Hash (SipHash) |
|---|---|---:|---:|---:|---:|---:|
| rand22 | hit | [13.91, 14.32] † | [107.1, 107.6] | [12.26, 12.48] † | [0.130, 0.133] | [1.115, 1.165] |
| rand22 | miss | [7.80, 7.85] | [109.1, 109.9] | [15.08, 15.22] | [0.071, 0.072] | [0.513, 0.519] |
| rand22_bswap | hit | [22.93, 23.26] † | [107.9, 108.6] | [12.40, 12.51] | [0.212, 0.215] | [1.836, 1.872] |
| rand22_bswap | miss | [21.70, 21.95] † | [110.2, 110.9] | [14.83, 15.03] † | [0.196, 0.199] | [1.456, 1.467] |
| ascii_upper | hit | [54.83, 55.15] | [110.4, 111.1] | [12.34, 12.60] † | [0.495, 0.499] | [4.368, 4.459] |
| ascii_upper | miss | [50.55, 50.82] | [112.4, 113.4] | [9.86, 9.96] | [0.447, 0.451] | [5.085, 5.137] |
| ascii_alnum | hit | [41.99, 42.37] † | [110.3, 111.0] | [12.19, 12.55] † | [0.379, 0.383] | [3.350, 3.467] |
| ascii_alnum | miss | [41.51, 41.99] † | [111.9, 112.6] | [9.78, 9.99] † | [0.370, 0.375] | [4.163, 4.284] |
| stride64 | hit | [24.88, 25.07] | [109.1, 110.0] | [12.20, 12.62] † | [0.227, 0.229] | [1.980, 2.045] |
| stride64 | miss | [7.72, 7.74] | [32.71, 33.22] | [9.80, 9.94] | [0.233, 0.236] | [0.777, 0.789] |
| sequential | miss | [7.13, 7.16] | [31.86, 32.99] † | [9.84, 9.98] | [0.216, 0.224] | [0.715, 0.725] |
| random | miss | [23.11, 23.33] | [111.7, 113.2] | [9.80, 9.91] | [0.206, 0.208] | [2.335, 2.374] |
| clustered | miss | [6.31, 6.45] † | [16.77, 16.83] | [9.79, 9.99] † | [0.375, 0.384] | [0.632, 0.658] |
| sparse | miss | [6.35, 6.37] | [31.83, 32.64] † | [9.85, 10.10] † | [0.195, 0.200] | [0.630, 0.645] |

- **Every head-to-head direction held in both runs** (both runs' ratio intervals on the same side of 1, every pair). Against `BTreeSet`/`BTreeMap` Expanse is faster in every new cell.
- **Against SipHash `HashMap`, the ASCII-per-byte keys are the worst shape:** at 1M keys a `map_get` hit takes [4.368, 4.459]× (`ascii_upper`) and [3.350, 3.467]× (`ascii_alnum`) the time, and a miss [5.085, 5.137]× and [4.163, 4.284]×. Byte-reversing the dense 22-bit keys costs [1.836, 1.872]× on hits against the un-swapped control's [1.115, 1.165]×.
- **The dense 22-bit range is a win for the set**: `ExpanseSet` on `rand22` at 1M is [0.567, 0.577]× `HashSet`'s time on hits and [0.500, 0.513]× on misses, and `map_get` misses on `rand22` are [0.513, 0.519]×. Every `map_get` miss on the sequential, clustered, sparse and stride-64 classes is faster than `HashMap`'s at both sizes; the uniform-random miss at 1M is [2.335, 2.374]× slower.
- These probe sets are 4,096 keys drawn uniformly from the population (§ "Point lookup" above), so the probe array is cache-resident and consecutive probes are not in key order. The hashbrown comparison suite measures the same classes against foldhash `hashbrown` at 500k with 500k-key probe streams, in both probe orders (`docs/benchmarks/hashbrown_comparison/README.md` Pillar 4).

**`benches/comparative.rs`** *(measured: reference host — Intel i9-12900F, 24 threads, 30 MiB L3, Ubuntu 22.04 / kernel 6.8, commit 695b98d; criterion medians)*:

**`ExpanseSet` vs `RoaringBitmap` (`comparative.rs`, 100k)**:

| op | sparse | clustered | dense |
|---|---|---|---|
| `contains` (ns) | 8.5 vs 19.0 → **2.2× faster** | 7.3 vs 17.9 → **2.4× faster** | 6.8 vs 3.5 → 1.9× slower |
| `rank` (ns) | 336 vs 108 → 3.1× slower | 198 vs 51 → 3.9× slower | 218 vs 196 → ~parity |
| `select` (ns) | 343 vs 235 → 1.5× slower | 217 vs 66 → 3.3× slower | 208 vs 376 → 1.8× faster |

Expanse wins membership on sparse/clustered; Roaring's specialized rank index wins `rank`/`select`.

### Standing measurement caveats

Four findings that govern how every table in this document is read. The first
three were measured on the Callgrind suites and the runs themselves are in git
history; the fourth on deterministic byte accounting.

- **The gap is population-dependent.** The same random-key lookup measured 1.49×
  at 30k keys and 1.09× at 1.5M, with the estimated-cycles ratio *below* the
  instruction ratio only on the large arm. No single ratio is "the gap" without
  its population, and small-population arms are not representative of the curve.
- **The shared-object cost is not uniform.** It is confined to the lookup arms
  (1.05–1.07×); on insert arms the `.so` is marginally *cheaper* than the LTO'd
  rlib (0.96–0.98×), because cross-crate inlining costs more instructions than
  it saves on a long operation.
- **`#[inline]` is advisory within a crate; `#[inline(always)]` is not.** With
  `codegen-units = 1` LLVM already sees the body, so plain `#[inline]` on the
  tag-decode helpers left all 14 arms byte-identical. `#[inline(always)]` on
  `EdgeType/ImmedType/EdgeTag::from_u8` is what moved them.
- **`bytes/key` on random keys is density-dependent, and not monotonically.** The
  same `ExpanseSet` measures 7.08–21.02 B/key under expanse occupancy alone,
  with a cascade at λ ≈ `LEAF_CAP` and a second one at λ ≈ 256 × `LEAF_CAP`;
  keyspace width and population are the same parameter (halving the keyspace
  is doubling N). No `random` memory cell is comparable to another without
  its λ, and the committed 1M cell sits in the first trough
  ([`ARCHITECTURE.md` §3.5](ARCHITECTURE.md#35-per-key-memory-is-a-sawtooth-in-expanse-occupancy-and-leaf_cap-sets-the-tooth);
  workload: `example_keyspace_density`).
- **Allocator-held bytes depend on insertion order; `mem_used()` does not.** The
  same 1M @64 `ExpanseSet` holds 12.62 B/key from the C allocator when built
  in generator order and 8.14 when built from sorted keys, at 7.92 B/key
  `mem_used()` either way (measured at `86daaddf`, before #826 changed the
  capacity-class ladder; workload: `hot_instrument_bridge`). A census-instrument
  figure without its insertion order is under-specified.

### What the bench matrix structurally covers (measured: terminal-form census over the tree each benchmark builds, 50k keys, map flavor; commit with this section; machine-independent)

A benchmark named after a distribution does not say which node *forms* it
exercises. The coverage is narrower than the names suggest:

| distribution | terminal forms |
|---|---|
| `sequential` | 196 × `LeafB1` at level 1 — no linear leaves, no immediates |
| `clustered` | 196 × `LeafB1` at levels 6-7, behind narrow pointers |
| `random` | 23,290 immediates (6-byte) + 11,675 × `Leaf6` at level 6 |

Two consequences, both load-bearing:

- **No benchmark exercises a linear leaf on a dense distribution.** Linear-leaf
  search is reachable only through `random`, and only at width 6. Any claim
  about leaf-width monomorphization or leaf search is currently measured on one
  arm at one width — the `dense_leaf` arm is a known coverage hole, not a
  precaution.
- **Immediates are ~2/3 of random-key terminals** (23,290 of 34,965),
  confirming the assumption behind prioritizing `immed_find`.

The census also attributed a +1.50% regression that per-benchmark totals could
not: the two arms that regressed reach *none* of the code paths the change
touched. Re-run it whenever a distribution or population changes; promoting it
out of a throwaway probe is tracked in issue #1.

A wall-clock table of `bench_vs_libjudy` ratios taken on a 2-core GitHub `ubuntu-latest` runner stood here. It is withdrawn: it named no commit, carried no intervals and had no committed artifact, and it labelled wall-clock ratios as an instruction baseline. The wall-clock reference is the quiet-host table below; the instruction reference is the `capi_vs_stock` Callgrind suite (`crates/expanse-capi/benches/vs_stock.rs`, artifact [`results/baseline_vs_stock.json`](../results/baseline_vs_stock.json)).

### libexpanse vs stock libjudy, JudyL surface — dedicated quiet host *(measured: Intel Core i9-12900F reference host, 24 threads, 30 MiB L3, Linux 6.8.0, `powersave` governor, `c3ec4534`; harness `crates/expanse-capi/examples/bench_vs_libjudy.rs`, 15 paired rounds per run with arms interleaved per round, one load window per cell; stock Ubuntu 24.04 `libjudydebian1` 1.0.5-5.1build1 `dlopen`'d; workload: `capi_bench_vs_libjudy`)*

Wall-clock ns per operation, 1,000,000-key populations, `expanse_dl` (the like-for-like `dlopen`'d arm) over stock, run 1; `< 1.00` = libexpanse faster / smaller:

| dist | insert ours / stock (ratio [BCa 95% CI]) | get ours / stock (ratio [BCa 95% CI]) | B/key ours / stock (ratio) |
|---|---|---|---|
| **sequential 1M** | **8.6 / 19.6 ns (0.440× [0.437, 0.443])** | **11.9 / 12.1 ns (0.985× [0.981, 0.989])** | 8.56 / 8.32 (1.03×) |
| **random 1M** | **55.4 / 68.6 ns (0.807× [0.802, 0.809])** | **32.5 / 37.7 ns (0.863× [0.859, 0.866])** | **17.58 / 17.67 (0.99×)** |
| **clustered 1M** | **17.4 / 19.4 ns (0.895× [0.892, 0.899])** | 12.4 / 12.3 ns (1.013× [1.012, 1.016]) | **8.61 / 9.32 (0.92×)** |

Every ratio and interval is the `expanse_dl_over_stock` series of [`results/baseline_vs_libjudy.json`](../results/baseline_vs_libjudy.json); run 2 ([`results/baseline_vs_libjudy_run2.json`](../results/baseline_vs_libjudy_run2.json)) reproduces each 1M ratio within 0.010 except clustered insert, 0.830× [0.828, 0.832], with the intervals in [Measured: libexpanse vs stock libjudy](#measured-libexpanse-vs-stock-libjudy). B/key is the artifacts' `memory` list — exact `JudyLMemUsed` accounting, the same count in every round of both runs, so it carries no interval. The ns columns are per-arm means over the 15 rounds, from [`run1-P.txt`](../results/vs_libjudy_remeasure/run1-P.txt) (the JSON artifacts hold ratios and byte counts, not nanoseconds); their quotient need not equal the paired ratio, which is the figure to cite.

Honest reading: at 1M, libexpanse wins insert on all three distributions, random lookup and, by under 3%, sequential lookup, in both runs; clustered lookup is a loss of 1.3% to 1.4%. At 100k, sequential and random `get` are losses in both runs and clustered `get` is a win inside the noise. Counters for the earlier engine are in [Measured: libexpanse vs stock libjudy](#measured-libexpanse-vs-stock-libjudy); none cover this commit. The superseded figures at `cbbc762a`, which divided by a local build of stock and read as wins on every 1M cell, and the swap that separates library from engine, are in [Measured: libexpanse vs stock libjudy](#measured-libexpanse-vs-stock-libjudy). On the `x86-64-v1` CI runner above, without the SIMD leaf/branch kernels, the same operations were slower than stock; that comparison has not been re-run since, so it is not evidence about this engine. The 100k-population rows are in [Measured: libexpanse vs stock libjudy](#measured-libexpanse-vs-stock-libjudy).

**Correction (#1662).** This table previously carried commit `4c4e852a` (run 33151981386): sequential 1M insert 0.545× and get 0.872×, random 1M insert 0.804× and get **1.031× [1.024, 1.038], a loss**, clustered 1M insert 0.933× and get 0.904×, and B/key 16.70 / 17.67 on random 1M. Those figures were superseded at `cbbc762a`: the engine changed on the measured paths between the two commits, which invalidates a published number until it is re-measured (AGENTS.md §8.7). The random 1M lookup loss does not reproduce at `cbbc762a`. The B/key cells had no committed source; they now resolve to the artifact. Before that, the sequential and random rows carried figures from commit `43b46f38` (5-round medians, no intervals) that the repaired harness did not reproduce — sequential lookup was published at 0.68× against 0.872× [0.869, 0.877] at `4c4e852a`. Those are superseded and registered in `.github/superseded-figures.json`.

## Microarchitecture Scaling: x86-64-v1 vs v2 vs v3 vs v4

Per-tier **instruction** data lives in
[`docs/visualizer_data.json`](visualizer_data.json): deterministic Callgrind
counts for the portable baseline (`x86-64-v1`) and `x86-64-v3` for every
instruction-benchmark routine (v1→v3 deltas span −1.9% to −42.6%, the largest
on `map_remove/random`). No AVX-512 kernel is implemented and no CI job
compiles `x86-64-v4`.

**Wall-clock sweep**
*(measured: reference host — Intel i9-12900F, 24 threads, 30 MiB L3, Ubuntu 22.04 /
kernel 6.8, run
[33030463060](https://github.com/orieg/expanse/actions/runs/33030463060), ref
`main` @ `5fb03aa3`; `scripts/bench_report.py --extended --arch-sweep`,
**wall-clock**, N = 10,000, 3 interleaved rounds, median, load average 0.02)*:

| Distribution | Target CPU | Lookup (ns) | Lookup (Mops) | Insert (Mops) | vs `baseline` lookup |
|---|---|---:|---:|---:|---:|
| `clustered` | `baseline` | 5.39 | 185.4 | 44.0 | — |
| `clustered` | `x86-64-v2` | 4.89 | 204.4 | 53.3 | **1.10×** |
| `clustered` | `x86-64-v3` | 5.00 | 200.1 | 51.4 | **1.08×** |
| `clustered` | `native` | 4.74 | 210.9 | 53.8 | **1.14×** |
| `random` | `baseline` | 9.96 | 100.4 | 13.3 | — |
| `random` | `x86-64-v2` | 11.43 | 87.5 | 13.7 | 0.87× |
| `random` | `x86-64-v3` | 10.45 | 95.7 | 12.8 | 0.95× |
| `random` | `native` | 11.35 | 88.1 | 10.2 | 0.88× |
| `sequential` | `baseline` | 5.34 | 187.3 | 57.9 | — |
| `sequential` | `x86-64-v2` | 15.74 | 63.5 | 15.8 | 0.34× ⚠️ |
| `sequential` | `x86-64-v3` | 9.42 | 106.1 | 28.1 | 0.57× ⚠️ |
| `sequential` | `native` | 7.72 | 129.5 | 37.5 | 0.69× ⚠️ |

**What this establishes, and what it does not.** The sweep measures
**wall-clock, not instruction counts**; a per-tier instruction claim needs a
Callgrind-under-`target-cpu` harness, which does not exist yet. What it settles
is that **higher ISA tiers do not uniformly help.** Clustered lookups gain
modestly (1.08×–1.14×), random is flat to slightly worse (0.87×–0.95×), and
sequential regresses.

⚠️ **The sequential rows are published as measurement, not as a finding.** A 3×
slowdown from enabling POPCNT (`x86-64-v2`) has no plausible mechanism; at
N = 10,000 the sequential structure is L2-resident with ~5 ns lookups, the
regime where code layout, branch alignment and inlining decisions dominate and
rule 0 says to distrust a wall-clock reading. Read that column as evidence that
this harness is layout-sensitive at small N — a real per-tier claim needs the
deterministic instrument.

---

## Visualizer Benchmark Dataset & CI Synchronization

All 22 deterministic Callgrind instruction benchmarks (`benches/instructions.rs`), memory budget distributions (`examples/bytes_per_key.rs`), and ladder compression thresholds are published in machine-readable format to [`docs/visualizer_data.json`](visualizer_data.json) and rendered in [`docs/architecture_visualizer.html`](architecture_visualizer.html).

### Data Synchronization Protocol
1. **Source of Truth**: The Rust benchmark suite in `crates/expanse/benches/instructions.rs` is canonical.
2. **Deterministic Linux CI**: The `instruction-counts` CI job executes Valgrind/Callgrind on clean `ubuntu-latest` instances with zero wall-clock noise.
3. **Machine-Readable Export**: Benchmark instruction counts, memory overheads, and `x86-64-v3` deltas are mirrored in `docs/visualizer_data.json`.
4. **CI Drift Gate**: `cargo test --test test_visualizer_sync` validates on every pull request that all 22 benchmark routines exist and match between code, JSON, and the HTML visualizer.

---

## Standardized YCSB Workload Suite (`crates/expanse/benches/ycsb.rs`)

The Yahoo! Cloud Serving Benchmark (YCSB) standardizes real-world database engine access patterns across analytical caches, session stores, time-series appends, and read-modify-write transactional workloads.

### 1. Workload Specifications & Key Parameters
- **Population Size**: $`N \in \{100\text{k}, 1\text{M}, 10\text{M}\}`$ 64-bit keys, recorded in every row and bench id (`benches/ycsb.rs` and `benches/ycsb_dense.rs`).
- **Key Shape**: uniform-random `u64` keys (`benches/ycsb.rs`, workload `workload_ycsb`) and dense clustered keys — runs of 256 consecutive keys at random bases (`benches/ycsb_dense.rs`, workload `workload_ycsb_dense`). Both share identical generators, runners and report code via `benches/ycsb_common/mod.rs`.
- **Insertion Order**: both. Every cell is built once sorted ascending and once Fisher–Yates shuffled, the order recorded in every bench id and result row; the operation stream is identical across the two.
- **Request Distribution**: Zipfian distribution with skew parameter $\theta = 0.99$ (Gray et al. model), yielding highly skewed access to hot keys.
- **Payload Size**: 128-byte structured byte records with 32-bit hot metadata (modeling modern database MemTables and row storage).

| Workload | Access Pattern & Ratio | Database Subsystem Analogue | Target Operational Profile |
|---|---|---|---|
| **Workload A** | 50% Read, 50% Update | Session Store / Heavy Write Churn | Stresses leaf update in-place shifts and arena slab churn. |
| **Workload B** | 95% Read, 5% Update | Analytical Read Cache with Background Updates | Tests L1/L2 cache residency under optimistic OCC readers. |
| **Workload C** | 100% Read | User Profile / Catalog Point Lookups | Evaluates pure $O(\text{depth})$ trie traversal latency. |
| **Workload D** | 95% Read Latest, 5% Insert | Event Log / User Status Timeline Append | Evaluates append skew at top of key range + monotonic branch extension. |
| **Workload E** | 95% Short Range Scan (10..100), 5% Insert | Threaded Conversations / Secondary Index Scans | Exercises `scan_filtered` predicate pushdown without cold payload dereference. |
| **Workload F** | 50% Read, 50% Read-Modify-Write | User Balance / Counter Mutation | Tests atomic lookup-modify-upsert cycles. |

---

### 2. Measured Comparative Results (`N = 100,000`, `θ = 0.99`, 128B Blobs)

*(Measured: reference host — Intel i9-12900F, 24 threads, 30 MiB L3, Ubuntu 22.04 / kernel 6.8, commit `21a382f3`, runs [35419627251](https://github.com/orieg/expanse/actions/runs/35419627251) and [35419631571](https://github.com/orieg/expanse/actions/runs/35419631571), pinned CPUs `0,2,4,6,8,10,12,14`, load average ≤ 1.0; `benches/ycsb.rs` and `benches/ycsb_dense.rs`, seed `0x1234_5678_9ABC`, 8 paired rounds with BCa 95% bootstrap intervals and paired per-round ratios; artifact `results/baseline_ycsb.json`)*

> **Harness methodology note (remediated in #1005).**
> Previous publications of this suite carried three defects that are now resolved:
> 1. `ExpanseBlobMap` writes were rejected with `MetaOverflow` on 255 of every 256 writes due to unmasked 64-bit metadata against a 24-bit arena field; writes are now masked and checked.
> 2. Teardown was inside the criterion timed region; setup and teardown are now strictly outside the timer.
> 3. Workload D reads were not read-latest; reads now target recently inserted keys under Zipfian recency.
> 4. Latency was measured with per-op `Instant` brackets (~26 ns overhead); latencies are now measured as 64-op window means with residual overhead <0.37 ns/op.
> 5. Both insertion orders (`shuffled` and `sorted`) and key geometries (`uniform_random` and `dense_clustered`) are evaluated across populations $`N \in \{100\text{k}, 1\text{M}, 10\text{M}\}`$.
> The earlier criterion medians from runs 33037221608 / 33219093994 and the per-op latency tail from commit `43b46f38` are superseded and retracted.

Throughput (Mops/s) per workload × engine at $N = 100,000$ (uniform-random keys):

**Fisher–Yates Shuffled Build Order:**

| Workload | `ExpanseMap (u64)` | `ExpanseBlobMap (128B)` | `BTreeMap (128B)` | `SkipMap (128B)` (RocksDB) |
|---|---:|---:|---:|---:|
| **A** (50R / 50U) | **38.73** [38.59, 38.81] | **17.94** [17.58, 18.49] | 14.04 [13.99, 14.08] | 3.09 [3.05, 3.11] |
| **B** (95R / 5U) | **47.41** [47.22, 47.50] | **30.27** [30.04, 30.54] | 15.63 [15.55, 15.69] | 5.15 [5.11, 5.17] |
| **C** (100% Read) | **48.94** [48.59, 49.15] | **31.84** [31.15, 32.26] | 15.86 [15.76, 15.94] | 5.68 [5.63, 5.72] |
| **D** (95R-Latest / 5I) | **65.83** [65.39, 66.09] | **34.79** [34.65, 34.98] | 17.79 [17.71, 17.90] | 7.29 [7.24, 7.31] |
| **E** (95% Scan / 5I) | 0.87 [0.87, 0.87] | 0.70 [0.70, 0.70] | **1.58** [1.57, 1.58] | 0.33 [0.33, 0.33] |
| **F** (50R / 50 RMW) | **33.45** [33.32, 33.51] | **15.48** [15.41, 15.54] | 15.05 [15.00, 15.09] | 2.75 [2.72, 2.76] |

**Sorted Ascending Build Order:**

| Workload | `ExpanseMap (u64)` | `ExpanseBlobMap (128B)` | `BTreeMap (128B)` | `SkipMap (128B)` (RocksDB) |
|---|---:|---:|---:|---:|
| **A** (50R / 50U) | **37.77** [35.67, 38.45] | **17.05** [16.77, 17.23] | 13.27 [12.94, 13.61] | 3.28 [3.24, 3.30] |
| **B** (95R / 5U) | **47.45** [47.26, 47.63] | **29.22** [28.90, 29.46] | 14.62 [14.29, 15.11] | 5.69 [5.56, 5.77] |
| **C** (100% Read) | **48.67** [48.04, 49.03] | **31.43** [30.54, 31.98] | 14.90 [14.57, 15.43] | 6.42 [6.27, 6.51] |
| **D** (95R-Latest / 5I) | **66.07** [65.68, 66.41] | **35.39** [34.91, 35.74] | 15.58 [15.20, 16.16] | 7.83 [7.62, 7.95] |
| **E** (95% Scan / 5I) | 0.94 [0.93, 0.94] | 0.78 [0.77, 0.78] | **1.87** [1.86, 1.87] | 0.40 [0.40, 0.40] |
| **F** (50R / 50 RMW) | **33.36** [33.19, 33.45] | **15.42** [15.27, 15.56] | 13.79 [13.51, 14.22] | 2.89 [2.86, 2.91] |

> **Workload E range scan behavior: sparse keys vs dense clustered inversion.**
> On uniform-random sparse keys (`workload_ycsb`), `BTreeMap` leads `ExpanseBlobMap` **2.26×** on shuffled (1.58 / 0.70 Mops/s; paired ratio 0.442 [0.441, 0.443]) and **2.40×** on sorted (1.87 / 0.78 Mops/s; paired ratio 0.416 [0.415, 0.417]). The cause is structural: uniform-random 64-bit keys yield ~1.43 records per leaf, requiring ~27.6 leaf transitions per 55-record scan where a B-tree walks contiguous leaf arrays.
>
> On dense clustered keys (`benches/ycsb_dense.rs`, workload: `workload_ycsb_dense`), dense clustering amortizes leaf transitions (~322 records per leaf, 0.003 transitions/record), **inverting the result in Expanse's favor**:
> - At $N=1\text{M}$ sorted: `ExpanseBlobMap` leads `BTreeMap` **1.027×** [1.026, 1.029] (2.197 vs 2.138 Mops/s; workload: `workload_ycsb_dense`).
> - At $N=10\text{M}$ sorted: `ExpanseBlobMap` leads `BTreeMap` **1.157×** [1.155, 1.158] (1.723 vs 1.490 Mops/s; workload: `workload_ycsb_dense`).
> - `ExpanseMap (u64)` leads `BTreeMap` across all dense populations (workload: `workload_ycsb_dense`): 4.88–4.90 Mops/s at 100k (1.22×–1.50×), 4.42–4.46 Mops/s at 1M (2.09×–2.89×), and 3.03–3.83 Mops/s at 10M (2.57×–2.98×).

#### Per-operation latency percentiles *(measured: reference host — Intel i9-12900F, commit `21a382f3`; `benches/ycsb.rs`, 200,000 recorded ops/workload across 8 rounds, 64-op window means)*

> **Latency methodology & refutation of historical 38 µs tail.**
> The table below reports percentiles of per-window mean ns/op (64 ops per `Instant` pair; calibrated bracket ~23.5 ns, residual overhead <0.37 ns/op).
> The historical p95–p99.9 figures of ~38–41 µs (e.g. 37,755 ns and 38,224 ns from commit `43b46f38`) **did not reproduce under the corrected harness**:
> under window-mean sampling and valid writes, `ExpanseBlobMap` p95 is **64.5 ns** on Workload A and **72.4 ns** on Workload F, with slow windows (>8× median) counting only ~7–8 out of 3,125 windows per round. The earlier unmeasured hypothesis that arena slab allocation caused 38 µs stalls is formally retracted.

| Workload | Engine | p50 | p95 | p99 | p99.9 | Slow Windows (>8× p50) | Mem (MB) |
|---|---|---:|---:|---:|---:|---:|---:|
| **A** (50R / 50U) | `ExpanseMap (u64)` | 25.9 ns | 28.2 ns | 29.3 ns | 51.3 ns | 0 / 3125 | 2.35 |
| | `ExpanseBlobMap (128B)` | 49.5 ns | 64.5 ns | 74.9 ns | 541.5 ns | 7.2 / 3125 | 30.35 |
| | `BTreeMap (128B)` | 70.7 ns | 77.3 ns | 81.4 ns | 107.1 ns | 0 / 3125 | 18.31 |
| | `SkipMap (128B)` | 323.3 ns | 369.8 ns | 389.7 ns | 428.8 ns | 0 / 3125 | 19.84 |
| **B** (95R / 5U) | `ExpanseMap (u64)` | 21.2 ns | 23.2 ns | 24.2 ns | 45.3 ns | 0 / 3125 | 2.35 |
| | `ExpanseBlobMap (128B)` | 28.3 ns | 40.5 ns | 48.5 ns | 68.2 ns | 1.5 / 3125 | 18.35 |
| | `BTreeMap (128B)` | 63.8 ns | 70.0 ns | 74.6 ns | 117.7 ns | 0 / 3125 | 18.31 |
| | `SkipMap (128B)` | 193.7 ns | 224.0 ns | 238.9 ns | 258.2 ns | 0 / 3125 | 19.84 |
| **C** (100% Read) | `ExpanseMap (u64)` | 20.5 ns | 22.5 ns | 23.5 ns | 83.2 ns | 0.6 / 3125 | 2.35 |
| | `ExpanseBlobMap (128B)` | 26.9 ns | 30.9 ns | 34.0 ns | 79.2 ns | 0.5 / 3125 | 16.35 |
| | `BTreeMap (128B)` | 62.7 ns | 69.4 ns | 74.1 ns | 108.6 ns | 0 / 3125 | 18.31 |
| | `SkipMap (128B)` | 176.0 ns | 198.9 ns | 213.4 ns | 252.5 ns | 0 / 3125 | 19.84 |
| **D** (95R-Latest / 5I) | `ExpanseMap (u64)` | 14.4 ns | 22.6 ns | 27.2 ns | 40.2 ns | 0.1 / 3125 | 2.44 |
| | `ExpanseBlobMap (128B)` | 22.6 ns | 35.7 ns | 45.5 ns | 68.2 ns | 1.5 / 3125 | 18.44 |
| | `BTreeMap (128B)` | 55.6 ns | 62.7 ns | 68.2 ns | 88.0 ns | 0 / 3125 | 20.13 |
| | `SkipMap (128B)` | 147.8 ns | 172.5 ns | 192.7 ns | 402.0 ns | 2.0 / 3125 | 21.80 |
| **E** (95% Scan / 5I) | `ExpanseMap (u64)` | 1,153.3 ns | 1,306.9 ns | 1,371.4 ns | 1,439.1 ns | 0 / 3125 | 2.44 |
| | `ExpanseBlobMap (128B)` | 1,428.3 ns | 1,614.7 ns | 1,697.5 ns | 1,810.6 ns | 0 / 3125 | 18.44 |
| | `BTreeMap (128B)` | 634.8 ns | 719.6 ns | 763.9 ns | 892.0 ns | 0 / 3125 | 20.13 |
| | `SkipMap (128B)` | 3,034.6 ns | 3,372.5 ns | 3,526.2 ns | 3,784.4 ns | 0 / 3125 | 21.80 |
| **F** (50R / 50 RMW) | `ExpanseMap (u64)` | 30.0 ns | 32.8 ns | 34.2 ns | 59.0 ns | 0 / 3125 | 2.35 |
| | `ExpanseBlobMap (128B)` | 56.6 ns | 72.4 ns | 82.2 ns | 549.1 ns | 7.6 / 3125 | 30.35 |
| | `BTreeMap (128B)` | 66.5 ns | 72.7 ns | 77.5 ns | 105.8 ns | 0 / 3125 | 18.31 |
| | `SkipMap (128B)` | 365.0 ns | 417.9 ns | 441.9 ns | 495.3 ns | 0 / 3125 | 19.84 |

---

### 3. Concurrent scaling under write churn: `SyncExpanseMap`

Measured in the concurrent-read-scaling section above (runs [34881026495](https://github.com/orieg/expanse/actions/runs/34881026495) and [34882381735](https://github.com/orieg/expanse/actions/runs/34882381735), commit `76432c5c`). The bare-metal sweep runs workloads 100 and 50, so 95/5 is not a published cell; the harness accepts it for local runs.

Under a 50/50 mix `SyncExpanseMap` goes 28.0 → 40.9 → 62.5 M read + write ops/s across 1→4→16 threads in run 1, C(16) = 2.23 [1.92, 2.43], and 2.23 [1.96, 2.40] in run 2 (`results/baseline_concurrent_mixed.json`; workload: `core_concurrency`). `SyncExpanseMap` admits concurrent writers through optimistic lock coupling (`docs/ARCHITECTURE.md` §4.2), and its u64 keys have no third-party arm in this harness. The single-writer blob, string and bytes arms lose throughput as threads are added, while the concurrent-write structures of their own key types scale: `DashMap` to 7.77–7.80 against the string and bytes arms' 0.65; the blob arms' 50/50 cells are withdrawn (#1280), and the repaired workload's are in `docs/benchmarks/concurrency/README.md` §12. What limits the multi-writer arm is unmeasured.

**Architectural Takeaways (measured, reference host, 21a382f3):** the figures quoted are run 1's; run 2 (`results/baseline_ycsb_run2.json`) lands every one of the 288 paired ratios on the same side of 1.0.
1. **`ExpanseBlobMap` vs RocksDB `SkipMap`**: 4.77×–5.88× the throughput across Workloads A, B, C, D, F on shuffled keys (A: 5.808 [5.693, 5.958], B: 5.883 [5.830, 5.938], C: 5.604 [5.481, 5.703], D: 4.774 [4.755, 4.797], F: 5.634 [5.604, 5.694]) and 4.53×–5.33× on sorted keys (A: 5.203 [5.095, 5.308], B: 5.142 [5.066, 5.266], C: 4.899 [4.775, 5.049], D: 4.526 [4.414, 4.695], F: 5.331 [5.242, 5.413]; workload: `workload_ycsb`, BCa 95% intervals over paired rounds). The earlier "7.6×–11.0×" and "8.14×–11.14×" ranges are retracted.
2. **`ExpanseBlobMap` vs `BTreeMap` on Workload D**: 1.955× [1.937, 1.971] on shuffled keys (34.79 vs 17.79 Mops/s) and 2.275× [2.207, 2.331] on sorted keys (35.39 vs 15.58 Mops/s; workload: `workload_ycsb`, BCa 95% intervals over paired rounds). The earlier uncalibrated ~5.7× and 5.02× criterion medians on non-read-latest D with rejected writes are retracted.
3. **Pure Word Trie (`ExpanseMap`)**: 47.41 [47.22, 47.50] and 48.94 [48.59, 49.15] Mops/s on the read-heavy workloads B and C (shuffled), scaling to 65.83 [65.39, 66.09] Mops/s on D, with ~24.6 B/key memory footprint.
4. **Range-heavy workloads (E)**: On uniform-random sparse keys, `BTreeMap` leads `ExpanseBlobMap` 2.26× (shuffled ratio 0.442 [0.441, 0.443]); the cause is unmeasured. On dense clustered keys (`workload_ycsb_dense`), dense clustering reverses the result: at 1M sorted `ExpanseBlobMap` leads `BTreeMap` 1.027× [1.026, 1.029] (2.197 vs 2.138 Mops/s) and at 10M sorted 1.157× [1.155, 1.158] (1.723 vs 1.490 Mops/s), while `ExpanseMap (u64)` leads across all dense populations (1.22×–2.98×).
