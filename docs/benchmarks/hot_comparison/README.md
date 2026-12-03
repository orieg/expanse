# Expanse vs. HOT (Height Optimized Trie): Empirical Benchmark Suite

Head-to-head evaluation of `ExpanseSet` and `ExpanseMap` — and, for string keys,
`ExpanseStrMap` and `ExpanseBytesMap` (§6) — against **HOT**
([Binna, Zangerle, Pichl, Specht & Leis, SIGMOD 2018](https://dl.acm.org/doi/10.1145/3506692)),
reached through a C++ FFI shim over the reference implementation.

> **Tracking & provenance.** Delivers the HOT arm of
> [#660](https://github.com/orieg/expanse/issues/660); the string-key arms
> (§6) deliver [#693](https://github.com/orieg/expanse/issues/693) and carry
> their own provenance block.
> *(measured: reference host — Intel Core i9-12900F, 8P+8E/24 threads, 30 MiB L3,
> Ubuntu 22.04; HOT [`speedskater/hot`](https://github.com/speedskater/hot) `96bf6fb`,
> ISC; harness commit `ae9e716e` for the integer arms (§1–§4), measured in two runs on the same host with the committed artifacts as run 1 and `results/baseline_latency_run2.json`, `baseline_memory_curve_run2.json` and `baseline_sensitivity_run2.json` as run 2 — load average 0.01 / 0.29 / 0.35 / 0.69 at the start, after the sensitivity set, after the memory sweep and at the end of run 1, 1.02 / 1.02 / 1.02 / 1.00 for run 2, and at most 0.05 core-equivalents of busy CPU outside the benchmark between any two snapshots of either run; **the string arms (§6, and §4.1's string insertion-order rows) were re-measured twice at `5e62cfbb`** with `run.sh strings --sensitivity`, after [#1760](https://github.com/orieg/expanse/issues/1760) put each `ExpanseBytesMap` collision bucket in one allocation — load average 0.80 / 0.80 / 0.90 / 0.94 / 1.02 at the start, after the gate, after the insertion-order set, after the memory sweep and at the end of run 1, 0.66 / 0.69 / 0.91 / 0.94 / 1.00 for run 2, and at most 0.04 core-equivalents of busy CPU outside the benchmark between any two snapshots of either run (§6 carries the runs and the superseded `b868fb2e` and `c1b604ad` figures); the string tables are run 1, with run 2 quoted beside them; `docs/benchmarks/hot_comparison/run.sh`; benchmark
> shell pinned to CPUs 0-15; both arms built for one ISA target —
> `-C target-cpu=haswell` and `-march=haswell -O3 -std=c++17 -DNDEBUG`; 15 rounds per cell, the arm timed first
> alternating per round (§12.1), median reported, BCa 95% bootstrap ratio intervals
> over 2,000 resamples in `results/`)*.
>
> Pre-registration, locked constraints and every amendment: [`METHODOLOGY.md`](METHODOLOGY.md).
> This is internal work; no external peer review has been performed on any claim here.

---

## 1. The headline: there is no single memory answer

Per-key cost for an expanse-partitioned trie is governed by **expanse occupancy**
`λ = N / (populated 2-byte-prefix expanses)`, not by population, and it is a
sawtooth rather than a curve (`METHODOLOGY.md` §9.4). So this suite publishes
memory as a **curve across λ** and refuses to publish a single cell (§9.6).

The reason is visible in the result. **Arm A's winner changes twice**: HOT below λ ≈ 8, Expanse from λ ≈ 8 through 23, and HOT again from λ ≈ 30. Arm B's never changes.

![Memory across expanse occupancy](results/chart_memory_curve.svg)

HOT's two lines are flat; Expanse's dip into the shaded band and climb out of it
past the cascade is the whole finding. The shaded region is derived by comparing
the two arms cell by cell, not drawn by eye.

| λ | N | HOT B/key | `ExpanseSet` B/key | winner |
|---:|---:|---:|---:|---|
| 1 | 32,768 | 12.06 | 17.05 | HOT 1.41× |
| 2 | 65,536 | 11.90 | 14.84 | HOT 1.25× |
| 4 | 131,072 | 11.82 | 12.45 | HOT 1.05× |
| 8 | 262,144 | 11.77 | **9.97** | Expanse 1.18× |
| 15 | 491,520 | 11.71 | **8.50** | Expanse 1.38× |
| 23 | 753,664 | 11.69 | **8.52** | Expanse 1.37× |
| 30 | 983,040 | 11.70 | 13.58 | HOT 1.16× |
| 38 | 1,245,184 | 11.77 | 20.69 | HOT 1.76× |
| 46 | 1,507,328 | 11.68 | 21.91 | HOT 1.88× |
| 61 | 1,998,848 | 11.70 | 20.28 | HOT 1.73× |

*(measured: reference host, `ae9e716e`; deterministic allocator census, identical in both runs;
[`results/baseline_memory_curve.json`](results/baseline_memory_curve.json); workload: `hot_memory_curve`)*

> **Correction: the Expanse column is re-measured.** Against the superseded `0f4fd40c` census it
> moved at λ ≈ 1, 15, 23 and 30 — 16.17 → 17.05, 8.27 → 8.50 (the table printed that cell as
> 8.26), 8.11 → 8.52 and 13.37 → 13.58 B/key — and by less than 0.05 B/key at every other λ.
> HOT's column is unchanged to the digit, and no cell changed winner. Which engine change between
> the two commits moved the Expanse side is not isolated here; the cause is unmeasured.

**Expanse wins only in the band λ ∈ [8, 23].** Outside it, HOT wins — below,
because Expanse has not yet amortized its branch structure; above, because the
`LEAF_CAP = 32` overflow cascade has fired and each key costs its own 16-byte
edge (§9.4).

A single cell would have been true and misleading in either direction: at λ=15
this suite could have published *"Expanse uses 1.38× less memory than HOT"*, and
at λ=46 *"HOT uses 1.88× less memory than Expanse"*. Both are measurements of
the same two systems on the same instrument.

**HOT is flat.** 11.68–12.06 B/key across the entire swept range — a 3% spread
against Expanse's 2.6×. Holding fanout roughly constant by varying discriminative
bits per node is exactly the property its authors claim for it, and on this
instrument it delivers.

### The Expanse curve beyond this table — engine instrument, not the census

The table above is the suite's allocator instrument. The engine's own
deterministic accounting (`mem_used()`, host-independent, no wall clock) covers
a wider λ range and is what locates the teeth; the two instruments are not the
same quantity and are never mixed in one table (§9.3, §9.10.6). Set and map
flavors, uniform random keys, same PRNG and seed *(measured: deterministic
byte accounting; workload: `example_keyspace_density`;
`docs/assets/data/bench_assets.json` → `density_sweep`, commit 66a355f9; the full
tables and node census in `METHODOLOGY.md` §9.10 were taken at 86daaddf, before
the capacity-class ladder of #826)*:

| λ | cell | `ExpanseSet` B/key | `ExpanseMap<u64,u64>` B/key | where on the curve |
|---:|---|---:|---:|---|
| 15.26 | 1M @64 | 8.21 | 17.58 | the `memory-budget` cell |
| 19.84 | 1.3M @64 | **7.96** | 17.26 | first trough |
| 27.47 | 1.8M @64 | 10.72 | 18.23 | first knee |
| 30.52 | 2M @64 | 13.74 | 19.78 | 35.05% of expanses cascaded (census) |
| 48.83 | 800k @62 | 21.02 | 23.90 | first peak |
| 1,953 | 2M @58 | 8.81 | 18.52 | every level-6 expanse a `BranchU` |
| 4,688 | 1.2M @56 | **7.08** | 16.47 | second trough |
| 7,812 | 2M @56 | 13.11 | 19.15 | second tooth, 34.9% of sub-expanses cascaded |
| 10,547 | 2.7M @56 | 20.99 | 23.78 | second peak |

The curve repeats one byte level down at λ ≈ 256 × `LEAF_CAP`, so the memory
verdict of §1 — Expanse wins in a band and loses outside it — is a verdict
per tooth, not a verdict on "high λ". The census, seed sensitivity, the
`LEAF_CAP = 48` control with its read-path measurement, and the reconciliation
of this suite's λ = 15 cell as measured at `0f4fd40c` with the 12.62 B/key of §9.3 are in
`METHODOLOGY.md` §9.10.

### Arm B — the value model decides it

| λ | N | HOT B/key | `ExpanseMap` B/key | Expanse advantage |
|---:|---:|---:|---:|---:|
| 1 | 65,536 | 35.88 | 24.86 | 1.44× |
| 8 | 524,288 | 35.74 | 19.02 | 1.88× |
| 23 | 1,507,328 | 35.68 | 17.57 | **2.03×** |
| 46 | 3,014,656 | 35.67 | 24.72 | 1.44× |
| 61 | 3,997,696 | 35.69 | 23.83 | 1.50× |

> **Correction: re-measured at `ae9e716e`.** The superseded `0f4fd40c` map column read 23.87 at
> λ ≈ 1 and 16.26 at λ ≈ 23, where it now reads 24.86 and 17.57 B/key; the largest advantage is
> 2.03× at λ ≈ 23, not the 2.19× first published. At λ ≈ 15 and 30, off this table, the column
> moved 16.72 → 17.84 and 19.39 → 19.98. HOT's column is unchanged; the cause of the Expanse move
> is unmeasured *(measured: reference host, `ae9e716e`; workload: `hot_memory_curve`)*.

Expanse wins at every occupancy, and this cell is labelled
**`PASS_categorical_by_design`** rather than a win: HOT reaches its value through
a heap-allocated `std::pair` per entry, ~24 B/key of allocator-visible overhead
before any index structure, while Expanse packs the value into a `ValueSlot`.
That is a property of the value model, not evidence of an architectural
advantage, and §5.2 pre-registered it as such.

---

## 2. Latency at N = 1,000,000

Ratios are HOT ÷ Expanse, so **above 1.000 means Expanse is faster**. Every cell
is gated on the BCa 95% interval, never the point estimate (§8.4); a cell whose
interval spans parity is `BOUNDARY_RESULT` and claims no winner.

![Latency at N=1M](results/chart_latency_1m.svg)

Two cells at this population go to HOT, and both sit near the parity line:
`lookup_hit · map · random` at 0.946 [0.934, 0.960] and `lookup_miss · set · random`
at 0.983 [0.976, 0.991]. At 10⁵ the map hit cell is the third non-scan HOT win,
0.928 [0.874, 0.954]. The second run puts the three at 0.954 [0.941, 0.968],
0.980 [0.971, 0.988] and 0.928 [0.890, 0.945], so each is a HOT win in both
*(measured: reference host, `ae9e716e` twice; `results/baseline_latency.json` is
run 1; workload: `hot_latency`)*.

### Point lookup, 100% hit

| Distribution | Arm | HOT ns | Expanse ns | Ratio | Verdict |
|---|---|---:|---:|---:|---|
| sequential | set | 19.22 | **4.18** | 4.675 | Expanse |
| clustered | set | 24.81 | **7.74** | 3.221 | Expanse |
| sparse | set | 22.50 | **10.18** | 2.410 | Expanse |
| random | set | 36.55 | **35.28** | 1.038 | Expanse |
| sequential | map | 43.57 | **14.12** | 3.380 | Expanse |
| clustered | map | 49.85 | **23.27** | 2.154 | Expanse |
| sparse | map | 44.36 | **10.26** | 4.801 | Expanse |
| **random** | **map** | **60.12** | 64.13 | **0.946** | **HOT** |

> **Correction: `lookup_hit · map · random` at 10⁶ is a HOT win, not a `BOUNDARY_RESULT`.**
> It was published at 0.986 [0.970, 1.003] from the `ae0c610d` artifact, and two earlier runs
> of the alternating harness put it at 0.993 [0.977, 1.009] and 0.992 [0.977, 1.007]; those
> figures are superseded. Both runs at `ae9e716e` exclude parity on HOT's side, 0.946
> [0.934, 0.960] and 0.954 [0.941, 0.968]. Between the superseded artifact and the two runs
> Expanse's median moved 61.34 → 64.13 and 63.85 ns and HOT's 59.87 → 60.12 and 60.27 ns;
> which engine change moved the Expanse side is not isolated, and the cause is unmeasured
> *(workload: `hot_latency`)*.

### Point lookup, 50% hit / 50% rejection-sampled miss

> **Re-measured with the corrected probe builder ([#760](https://github.com/orieg/expanse/issues/760)).**
> The superseded cells drew the hit half of the stream from
> `population[..hits_wanted]`; the sort above confines that to one end of the
> keyspace while the misses span all of it. The builder now strides hits across
> the whole population; this section was re-measured at `ae0c610d`, and again with §1–§4 at `ae9e716e`.
>
> **The earlier disclosure said the ratios would stand because the defect was
> symmetric across both arms. That was wrong, and the re-run is what showed it.**
> Both arms did see the identical probe stream, but the two structures do not
> respond alike to *where* in the keyspace the hits land, so the ratio moved:
> seven `lookup_miss` cells shifted with intervals separated from the superseded
> figures, confirmed by two independent sweeps in the same direction — `set ·
> sparse · 10⁶` from 2.803 to 2.438/2.453 and `map · sparse · 10⁵` from 4.995 to
> 4.378/4.407 among them. Symmetric *in presence* is not symmetric *in
> magnitude*, the caveat §8.10 already carries for teardown cost.
>
> Cross-run spread exceeds any single run's interval
> ([#783](https://github.com/orieg/expanse/issues/783)): two sweeps of identical
> code separate on roughly a sixth of cells. The seven above are the ones **both**
> sweeps moved, in the same direction; a cell only one sweep moved is not claimed.

| Distribution | Arm | HOT ns | Expanse ns | Ratio | Verdict |
|---|---|---:|---:|---:|---|
| sequential | set | 19.28 | **8.13** | 2.380 | Expanse |
| clustered | set | 24.79 | **11.24** | 2.212 | Expanse |
| sparse | set | 22.46 | **9.59** | 2.525 | Expanse |
| **random** | **set** | **36.49** | 37.09 | **0.983** | **HOT** |
| sequential | map | 55.74 | **13.17** | 4.710 | Expanse |
| clustered | map | 62.70 | **18.55** | 3.430 | Expanse |
| sparse | map | 56.11 | **10.04** | 6.231 | Expanse |
| random | map | 76.76 | **64.79** | 1.200 | Expanse |

**The pre-registered uniform-random loss is confirmed on one path of each arm —
Arm A's miss path and Arm B's hit path — and refuted on the other.** §5.1 registered HOT winning uniform-random point
lookup at medium-high confidence, reasoning that random keys discriminate late
and force a deep descent at a fixed 8-bit span while HOT's variable bit selection
bounds height. On the set arm the miss path is a HOT win (0.983 [0.976, 0.991])
and the hit path an Expanse win (1.038 [1.028, 1.048]). On the map arm the hit
path is a HOT win (0.946 [0.934, 0.960]) and the miss path goes to Expanse
(1.200 [1.184, 1.218]). The second run agrees on all four directions — 0.980,
1.032, 0.954 and 1.201. Why the map arm's HOT win sits on the hit path and not
the miss path is unmeasured; no counter in this suite attributes it.

These four cells are the ones §12.1's arm alternation moved most. At `5232af74`,
with HOT timed first in every round and Expanse inheriting its warmed cache, the
map hit cell read 1.399 and the set hit cell 0.998. Alternating the arm timed
first reversed the map hit cell's direction, which is the largest single
consequence of the harness change *(measured: reference host, `5232af74` →
`134a0471` → `0f4fd40c`)*. The `BOUNDARY_RESULT` it then carried is superseded by
the correction under the 100% hit table.

### Insertion into a cold structure

| Distribution | Arm | HOT ns | Expanse ns | Ratio |
|---|---|---:|---:|---:|
| sequential | set | 58.74 | **4.83** | 12.146 |
| clustered | set | 62.53 | **12.01** | 5.208 |
| sparse | set | 57.85 | **27.93** | 2.070 |
| random | set | 78.24 | **29.50** | 2.647 |
| sequential | map | 73.20 | **11.98** | 6.103 |
| clustered | map | 77.21 | **20.53** | 3.759 |
| sparse | map | 72.36 | **29.65** | 2.438 |
| random | map | 94.53 | **26.89** | 3.515 |

Expanse wins all 24 insertion cells across the three populations in both runs —
1.735 [1.706, 1.758] to 12.146 [12.084, 12.185] in run 1, 1.639 [1.310, 2.034] to
12.205 [12.181, 12.271] in run 2 (`results/baseline_latency.json` is run 1 and `results/baseline_latency_run2.json` run 2). §5.2 registered this as a *weak*
prediction; it landed stronger than registered. Every one of these is a
**sorted-order** cell — the shared generator hands both arms a sorted population
— and §4.1 publishes what the same cells do on a shuffled permutation.

---

### Per-pillar charts

Badges are driven by the cell's **verdict**, not by which bar is shorter: a cell
whose BCa interval spans parity carries a neutral `BOUNDARY` badge and claims no
winner (§8.4).

**Point lookup, 100% hit**

![Point lookup 100% hit](results/chart_lookup_hit.svg)

**Point lookup, 50% hit / 50% miss**

![Point lookup 50/50](results/chart_lookup_miss.svg)

**Insertion into a cold structure**

![Insertion](results/chart_insert.svg)

**Live heap memory, selected occupancies**

![Memory](results/chart_memory.svg)

Read that one against the curve above, not on its own — it samples five
occupancies either side of the cascade, and which side a cell lands on decides
its winner.

---

## 3. Ordered scan is a systematic loss, wider than predicted

**28 of this suite's 31 HOT wins are scan cells.** §5.1 registered HOT winning
short range scans at k=10 and k=100, carried forward from the loss
`art_comparison/` found unpredicted. The measurement is broader than that on two
axes, and both are recorded as **`UNPREDICTED LOSS`**:

- **k=1000 loses too**, which was not registered — `set`/`random`/100k is
  0.520 [0.517, 0.524] and 0.508 [0.506, 0.510] in the two runs, and
  `map`/`random`/100k is 0.392 [0.389, 0.396] and 0.395 [0.391, 0.397]. The set
  cell's two intervals do not overlap, so its level is a range across runs, not
  a figure (`docs/BENCHMARKING.md` rule 18).
- **`sparse` loses as well as `random`**, also not registered.

| Arm | Dist | N | k=10 | k=100 | k=1000 |
|---|---|---:|---:|---:|---:|
| set | random | 10,000 | 0.518 | 0.424 | 0.419 |
| set | random | 100,000 | 0.741 | 0.556 | 0.520 |
| set | random | 1,000,000 | 0.851 | 0.745 | 0.722 |
| map | random | 10,000 | 0.616 | 0.507 | 0.472 |
| map | random | 100,000 | 0.699 | 0.441 | 0.392 |
| map | random | 1,000,000 | **1.702** | **1.631** | **1.525** |

The `map`/`random`/1M row is the exception and it reverses cleanly: Expanse wins
every scan width there in both runs, 1.702 / 1.631 / 1.525 and 1.712 / 1.632 /
1.518 (`results/baseline_latency.json` is run 1 and `results/baseline_latency_run2.json` run 2). At `5232af74`, with HOT timed
first in every round, the row read 1.414 / 1.402 / 1.517, with no interval
published beside it. Scan outcome therefore depends on population as well as
on `k`, which is a second reason this suite does not publish single-population
cells.

![Ordered range scan](results/chart_scan.svg)

Scan on `sequential` and `clustered` is an Expanse win throughout and does not
appear in the loss list.

> **Correction: `map`/`sparse`/1M at k = 1000 is an Expanse win, not a `BOUNDARY_RESULT`.**
> It was published from the `ae0c610d` artifact at 1.003 [0.984, 1.027], which is superseded;
> both runs at `ae9e716e` exclude parity, 1.026 [1.009, 1.054] and 1.030 [1.012, 1.059]. The
> other 13 `sparse` scan cells that go to HOT are HOT wins in both runs, so the `sparse` bullet
> above stands. The cause of the move is unmeasured *(workload: `hot_latency`)*.

---

## 4. Scorecard

144 latency cells, 20 memory cells.

| | Count |
|---|---:|
| Expanse wins (CI excludes parity) | 112 |
| HOT wins (CI excludes parity) | 31 |
| `BOUNDARY_RESULT` (interval spans parity) | 1 |

Both runs at `ae9e716e` give this scorecard, and no cell changes class between
them; 17 of the 144 cells have run-1 and run-2 intervals that do not overlap,
none of them with a winner change. **Correction:** the superseded `ae0c610d`
scorecard was 111 / 30 / 3. The two cells that changed class are the corrections
in §2 and §3, and both runs confirm each *(measured: reference host, `ae9e716e`
twice; workload: `hot_latency`)*.

Against the pre-registration:

| Registered | Outcome |
|---|---|
| HOT wins uniform-random point lookup (§5.1, medium-high) | **CONFIRMED** on Arm A's miss path (0.983) and on Arm B's hit path at 10⁶ (0.946) and 10⁵ (0.928); **REFUTED** on Arm A's hit path (1.038) and on Arm B's miss path at 10⁶ (1.200) |
| HOT wins short range scans k=10, k=100 (§5.1, medium-high) | **CONFIRMED**, and wider — see §3 |
| HOT wins sparse-stride memory (§5.1, downgraded to low in §9.5) | **CONFIRMED** as part of the λ story: HOT wins above the cascade |
| Expanse wins Arm B memory (§5.2, high) | **CONFIRMED**, labelled `PASS_categorical_by_design` |
| Expanse wins insertion (§5.2, weak) | **CONFIRMED**, stronger than registered |
| Expanse wins sequential and sparse point lookup (§5.2, medium) | **CONFIRMED** |
| Scan losing at k=1000 and on `sparse` | **UNPREDICTED LOSS** |
| Arm A memory winner changing twice across λ | **not pre-registered** |

### 4.1 The insert verdicts above are sorted-order verdicts (§12.2)

The shared generator sorts the population before handing it to either arm, and
every cell in §2, §3 and §6 is built in that order. That is not a neutral
choice, and it moves Expanse as well as HOT. The pair below runs the same
population in both orders at N = 10⁶ and is published with **no verdict against
the §5 or §10.7 pre-registrations** — those rows were locked on sorted order,
and reconciling them against a different workload in place is what §8.7 forbids.

**Integer arms, `random`, N = 1,000,000**

| Arm | Order | HOT alloc B/key | Expanse alloc B/key | Expanse `mem_used` B/key | `lookup_hit` HOT ÷ Expanse | `insert` HOT ÷ Expanse |
|---|---|---:|---:|---:|---:|---:|
| set | `sorted` | 11.70 | 14.13 | **13.74** | 1.033 [1.022, 1.043] | 2.645 [2.640, 2.650] |
| set | `shuffled` | 12.06 | 20.62 | **13.74** | 1.036 [1.025, 1.048] | 1.982 [1.976, 1.988] |
| map | `sorted` | 35.71 | 17.84 | **17.58** | 0.948 [0.935, 0.963] | 3.536 [3.528, 3.545] |
| map | `shuffled` | 36.22 | 24.75 | **17.58** | 1.012 [0.999, 1.028] | 2.770 [2.748, 2.792] |

*(measured: reference host — Intel i9-12900F, CPUs 0-15; commit `ae9e716e`, two runs;
`run.sh`; 15 rounds per cell, BCa 95%;
[`results/baseline_sensitivity.json`](results/baseline_sensitivity.json) is run 1 and [`results/baseline_sensitivity_run2.json`](results/baseline_sensitivity_run2.json) run 2;
workload: `hot_set_63bit` and `hot_map_64bit`)*. Run 2 reproduces the memory
columns exactly and agrees on the direction of seven of the eight latency cells.
The eighth, `map` · `shuffled` · `lookup_hit`, spans parity in run 1 at
1.012 [0.999, 1.028] and excludes it in run 2 at 1.016 [1.002, 1.030]: **its
winner is not established** (`docs/BENCHMARKING.md` rule 18), and it claims none.

> **Correction:** these rows replace the superseded `0f4fd40c` integer rows, which read
> 13.95 / 20.33 / 13.60 B/key on the set and 16.67 / 23.62 / 16.70 on the map. The
> `map` · `sorted` · `lookup_hit` cell was published there as a `BOUNDARY_RESULT` at
> 0.990 [0.977, 1.005]; both runs at `ae9e716e` put it on HOT's side, 0.948 [0.935, 0.963]
> and 0.954 [0.941, 0.968], the same direction as §2's sorted-order cell. The cause of the
> move is unmeasured.

**String arms, `short`, N = 1,000,000**

| Arm | Order | HOT alloc B/key | Expanse alloc B/key | Expanse `mem_used` B/key | `lookup_hit` HOT ÷ Expanse | `insert` HOT ÷ Expanse |
|---|---|---:|---:|---:|---:|---:|
| C · str | `sorted` | 12.23 | 54.64 | **53.47** | 1.235 [1.226, 1.242] | 1.536 [1.516, 1.557] |
| C · str | `shuffled` | 12.72 | 57.39 | **53.47** | 1.240 [1.234, 1.246] | 1.391 [1.378, 1.401] |
| D · map | `sorted` | 36.29 | 54.64 | **53.47** | 1.869 [1.861, 1.876] | 1.731 [1.712, 1.751] |
| D · map | `shuffled` | 36.83 | 57.35 | **53.47** | 1.894 [1.886, 1.901] | 1.886 [1.875, 1.898] |

*(measured: reference host — Intel i9-12900F, 8P+8E / 24 threads, P-core pin `0-15`;
commit `5e62cfbb`, two runs dispatched as `hot_string_latency`
([47065512248](https://github.com/orieg/expanse/actions/runs/47065512248) and
[47074859489](https://github.com/orieg/expanse/actions/runs/47074859489)); `run.sh strings --sensitivity`; 15 rounds per cell, BCa 95%;
busy CPU outside the benchmark at most 0.04 core-equivalents across the
gate and insertion-order phase of run 1, and at most 0.02 in run 2;
[`results/baseline_string_sensitivity.json`](results/baseline_string_sensitivity.json)
is run 1 and [`results/baseline_string_sensitivity_run2.json`](results/baseline_string_sensitivity_run2.json) run 2; workloads: `hot_str_ptr`, `hot_str_map`)*.
The census columns are identical in run 2 and in the two `c1b604ad` runs, and
run 2's ratios, row by row, are 1.228 [1.222, 1.236] / 1.531 [1.507, 1.552],
1.244 [1.238, 1.251] / 1.398 [1.389, 1.408], 1.871 [1.858, 1.880] /
1.687 [1.670, 1.708] and 1.871 [1.858, 1.880] / 1.899 [1.885, 1.910], every
winner the same. (The two Arm D `lookup_hit` cells of run 2 agree to the third
decimal by coincidence: 1.8705 and 1.8711 before rounding.)

> **Correction: the `c1b604ad` latency columns are superseded.** They read,
> row by row, 1.217 [1.212, 1.222] / 1.418 [1.402, 1.435],
> 1.235 [1.231, 1.239] / 1.328 [1.319, 1.334], 1.846 [1.840, 1.852] /
> 1.579 [1.554, 1.598] and 1.839 [1.832, 1.845] / 1.812 [1.801, 1.822]
> (`lookup_hit` / `insert`, run 1). Every winner is the same. The `c1b604ad` and
> `5e62cfbb` cells are separate measurements of different engines, and a move
> between them is not attributed to any one change (`docs/BENCHMARKING.md`
> rule 18).

> **Correction: the census rows were re-measured after design B; the `b868fb2e`
> rows are superseded.** Design B ([#1586](https://github.com/orieg/expanse/issues/1586))
> moved the Expanse census. Allocator: 48.19 → 54.64 sorted, 50.95 → 57.39 shuffled
> (50.93 → 57.35 on Arm D). `mem_used`: 43.25 → 53.47 B/key. HOT's columns are
> unchanged. The `b868fb2e` ratios, row by row, were 1.228 / 1.331, 1.242 / 1.258,
> 1.856 / 1.494 and 1.878 / 1.720 (`lookup_hit` / `insert`). Every winner is the
> same. The earlier `64f8a3af` rows (47.83 / 50.61 /
> 50.60 B/key allocator, 42.77 `mem_used`) and the `0f4fd40c` rows withheld under
> [#772](https://github.com/orieg/expanse/issues/772) (69.16 / 71.99 index,
> 50.77 `mem_used`) stay registered in `.github/superseded-figures.json`.

**`mem_used` is identical in both orders and the allocator figure is not**:
53.47 either way, against 54.64 sorted and 57.39 shuffled (57.35 on Arm D). That
is the same split the integer rows show, and the reason the two instruments are
published side by side rather than one standing for the other: a digital trie's
node census is fixed by the key set, and only its allocator footprint depends on
arrival order.
- **`mem_used` is identical in both orders on every arm** — 17.58 B/key
  for the integer map and 53.47 for the string arms — while the allocator
  census moves on both arms. A digital trie's shape is fixed by the key set, not by the sequence
  the keys arrived in; the allocator's is not. That is the invariant
  `crates/expanse/tests/test_mem_used_order_invariant.rs` pins, and it is what
  makes the two columns readable side by side: the difference between them is
  attributable to the allocator, not to the trie.
- **Expanse's own insert cost more than doubles on a shuffled population** —
  26.83 → 65.88 ns on the integer map in run 1 and 26.95 → 65.40 in run 2 — and
  its allocator footprint moves 17.84 → 24.75 B/key in both. The
  `masstree_comparison` sensitivity set measured `ExpanseMap` at 16.67 → 23.63
  B/key on the same shape and population *(measured: reference host, `2ce92b7f`)*,
  and this suite read 16.67 → 23.62 at `0f4fd40c`. The two suites no longer
  measure one engine commit, so the figures are not comparable as a replication,
  and which engine change moved this suite's Expanse column is unmeasured.
- **HOT moves too**, so the insert ratio narrows rather than reverses:
  3.536 [3.528, 3.545] → 2.770 [2.748, 2.792] on the integer map (3.505 → 2.801
  in run 2). Expanse still wins every insert cell in
  both orders here, unlike the Masstree arm, whose insert ratio flips from 0.760
  to 1.883 across the same pair.
- **`lookup_hit` moves far less than `insert`** — 1.033 → 1.036 on
  the set, 0.948 → 1.012 on the map, whose shuffled cell's winner is not
  established (above). The order affects the build, not the probe stream, which
  is shuffled in both cases.
- The mechanism is **unmeasured**. Nothing here attributes the shuffled-order
  cost to page faults, allocator span reuse or node-shape churn; #725's counter
  plan and #737's wrapper are what would.

---

## 5. What this suite does not claim

Stated before the numbers existed (`METHODOLOGY.md` §7), as amended by §10.9
for the string arms and §11.6 for the concurrent arm:

1. **§1–§4 and §6 are single-threaded.** No concurrency claim follows from
   them. The concurrent arm is §7, measured against HOT's ROWEX variant, and it
   carries its own, narrower ceiling (`METHODOLOGY.md` §11.6).
2. **Integer keys in §1–§4.** Arm A is restricted to a 63-bit domain because
   HOT's inline value payload is 63 bits wide (§9.4), and is labelled
   `hot_set_63bit` throughout. String keys are §6, under their own ceiling
   (`METHODOLOGY.md` §10.9): claims attach to HOT's C-string configuration only,
   never to keys longer than 254 bytes, and an `ExpanseBytesMap` cell is a
   hash-indexed structure against a trie, not a trie comparison.
3. **x86-64 with AVX2 and BMI2 only.** HOT does not build on aarch64.
4. **One HOT implementation at one commit** — `speedskater/hot` `96bf6fb` built as
   documented, not "HOT" as a design, and not the SIGMOD paper's figures, which
   were measured on different hardware with a different harness.
5. **No cross-suite ratio.** A HOT-vs-Expanse ratio here is never set beside an
   ART-vs-Expanse ratio from `art_comparison/` (§8.12).
6. **The memory instrument is bytes held from the C allocator**, not the engine's
   `mem_used()`, because it is the only definition both arms satisfy. The two are
   not the same quantity and the gap is not a constant factor (§9.3) — and on
   the Expanse side it depends on **insertion order**: `hot_memory_curve` sorts
   and deduplicates its keys before inserting, so its Expanse cells carry a
   1.03× gap where a generator-order build of the same keys carries 1.59×
   (§9.10, workload: `hot_instrument_bridge`). Every allocator-instrument cell
   in this suite is a sorted-order cell; the repo's `bytes/key` table is
   generator-order and `mem_used()`, and neither is a re-measurement of the other.

---

## 6. String keys (#693): `ExpanseStrMap` and `ExpanseBytesMap` against HOT's C-string configuration

> **Re-measured twice at `5e62cfbb`, after [#1760](https://github.com/orieg/expanse/issues/1760) put each `ExpanseBytesMap` collision bucket in one allocation.**
> Every figure in this section, latency, insertion, scan and memory on all three
> arms, comes from two runs of `run.sh strings --sensitivity` at `5e62cfbb`. They
> supersede the `b868fb2e` latency runs and the `c1b604ad` memory runs. The
> `ExpanseStrMap` and HOT memory columns are identical to the digit in all four
> runs; the Arm E (`ExpanseBytesMap`) census moved, and §6.1 gives each superseded
> Arm E figure next to its replacement. Every latency cell was re-measured.
> Between `b868fb2e` and `5e62cfbb` the engine changed under both maps — design B
> ([#1586](https://github.com/orieg/expanse/issues/1586)) under `ExpanseStrMap`,
> the one-allocation bucket and a key hash that no longer mixes in the slice
> length ([#1727](https://github.com/orieg/expanse/issues/1727)) under `ExpanseBytesMap`,
> among others — so no latency move in this section is attributed to one change;
> each cause is unmeasured. The two runs agree on the winner of every N = 1M cell
> and every scan cell; two Arm E `prefixed` lookup cells at N = 10,000 do not, and
> §6.6 names them. The harness validates every key once, at construction
> ([#941](https://github.com/orieg/expanse/issues/941)), and the probe builder
> carries the [#760](https://github.com/orieg/expanse/issues/760) hit-sampling fix.
> The superseded `b868fb2e` and `c1b604ad` figures are registered in
> `.github/superseded-figures.json`.

> *(measured: reference host — Intel Core i9-12900F, 8P+8E/24 threads, 30 MiB L3,
> Ubuntu 22.04 / kernel 6.8; HOT `96bf6fb`; harness commit `5e62cfbb`, two runs,
> [47065512248](https://github.com/orieg/expanse/actions/runs/47065512248) and
> [47074859489](https://github.com/orieg/expanse/actions/runs/47074859489);
> `docs/benchmarks/hot_comparison/run.sh strings --sensitivity`; benchmark shell
> pinned to CPUs 0-15; both arms `-C target-cpu=haswell` / `-march=haswell -O3
> -std=c++17 -DNDEBUG`; host-guard verdict `quiet` before each run, with at most
> 0.03 (run 1) and 0.044 (run 2) core-equivalents of foreign busy CPU over the
> activity samples; load average 0.80 / 0.80 / 0.90 / 0.94 / 1.02 at start, after
> the gate, after the insertion-order set, after the memory sweep and at the end
> of run 1, and 0.66 / 0.69 / 0.91 / 0.94 / 1.00 in run 2; busy CPU 1.00–1.04
> core-equivalents between snapshots, of which at most 0.04 outside the benchmark;
> 15 rounds per cell, the arm timed first alternating per round (§12.1), median
> reported, BCa 95% bootstrap ratio intervals over 2,000 resamples; memory cells
> are deterministic byte counts with no rounds; `results/baseline_string_latency.json`,
> `baseline_string_memory.json` and `baseline_string_sensitivity.json` are run 1
> and the `_run2.json` files beside them run 2; the gate transcript in
> `results/string_validate.log` is reproduced line for line by both runs)*.
> Pre-registration:
> [`METHODOLOGY.md` §10](METHODOLOGY.md#10-string-key-arms-693-pre-registration).
> Tables in this section are curated from `scripts/string_tables.py` over those
> files; where run 2 is quoted, it follows run 1. Internal work; no external peer
> review.

Three pairings (§10.2): **Arm C** `hot_str_ptr` — HOT's shipped string
configuration, `HOTSingleThreaded<const char*, IdentityKeyExtractor>`, against
`ExpanseStrMap` storing the same key pointer as its value; **Arm D**
`hot_str_map` — HOT through a heap `std::pair<const char*, uint64_t>` against
`ExpanseStrMap` string → `u64`; **Arm E** `hot_bytes_ptr` — the same HOT
configuration against the **unordered, hash-indexed** `ExpanseBytesMap`, which is
not a trie comparison and has no scan pillar. Five key shapes (§10.5): `short`
(8–16 random alphanumerics), `counter` (`k` + 11 digits), `prefixed` (96 shared
bytes + 24 random), `skewed` (Pareto lengths, 4–192), `beyond` (256 shared bytes
+ 16 random, 272 bytes). The strings are the harness's, one heap allocation
each; the census counts them on neither side (§10.3).

### 6.1 The losses first

**Ordered scan is still a loss in every cell, and it is still the largest loss
in this suite.** All 72 scan cells with a HOT column go to HOT, in both runs;
HOT ÷ Expanse runs from 0.872 [0.857, 0.886] (`prefixed`, Arm D, k = 10,
N = 100k) down to 0.130 [0.130, 0.130] (`skewed`, Arm C, k = 1000, N = 100k),
and run 2 reads 0.868 [0.854, 0.885] and 0.130 [0.129, 0.131] on the same two
cells *(workloads: `hot_str_ptr`, `hot_str_map`)*. That is the pre-registered
high-confidence loss (§10.7), **`CONFIRMED`** on all 72.

> **Correction: the `b868fb2e` scan figures are superseded, and every scan cell
> moved in Expanse's favour again.** The range above previously read
> 0.646 [0.643, 0.650] down to 0.050 [0.049, 0.050]. Between `b868fb2e` and
> `5e62cfbb` Expanse's per-element scan time fell by 1.09× to 3.12× (median
> 1.89×) across the 90 scan cells, `beyond` included, while HOT's moved by
> −4% to +9%. No cell changed winner. Which of the engine changes between the
> two commits moved the pillar is unmeasured.

> **Re-measured after [#722](https://github.com/orieg/expanse/issues/722), and
> the comparison it replaces was not symmetric.** This pillar drove
> `ExpanseStrMap`'s `next_at_or_after` / `next_after` — a fresh root descent
> per element returning a heap-allocated key the arm then discarded — against
> HOT's `lower_bound` plus an **incremental iterator**. A cursor was being
> measured against repeated seeks (§8.3), which is why the loss was read as a
> statement about the surface rather than about the trie. `ExpanseStrMap` now
> has a cursor and both arms are incremental.
>
> **Every one of the 90 scan cells improved, by 1.38× to 11.21× (median
> 2.22×)** — Arm C `beyond` at k = 1000, N = 100k went 314.32 → 28.03 ns.
> Measured as a paired pair of runs differing only in the surface:
> `origin/main` at `82f400b0` against the cursor at `7fe02c0b`, same builder,
> same start distribution, same quiet host. The 135 non-scan cells drifted a
> median 0.7% between those runs (p90 3.2%; a few small-N cells reach 19%),
> which is the floor the comparison resolves; the smallest scan improvement is
> 38%.
>
> **The surface was a cause, not the cause.** HOT still wins 72 of 72. Halving
> Expanse's time did not flip a single cell, which bounds how much of this
> pillar the navigation surface ever explained and leaves the remainder a
> question about the descent rather than the API. The superseded extremes
> (0.375 best, 0.017 worst) are registered in
> `.github/superseded-figures.json`.

| Arm | Shape | N | k=10 | k=100 | k=1000 |
|---|---|---:|---:|---:|---:|
| C · ptr | `counter` | 1,000,000 | 0.591 [0.584, 0.598] | 0.237 [0.231, 0.243] | 0.152 [0.150, 0.154] |
| C · ptr | `prefixed` | 1,000,000 | 0.660 [0.651, 0.667] | 0.440 [0.429, 0.453] | 0.330 [0.322, 0.339] |
| C · ptr | `short` | 1,000,000 | 0.506 [0.499, 0.513] | 0.306 [0.296, 0.317] | 0.236 [0.229, 0.242] |
| C · ptr | `skewed` | 998,150 | 0.449 [0.443, 0.455] | 0.195 [0.188, 0.202] | 0.146 [0.142, 0.150] |
| D · map | `counter` | 1,000,000 | 0.750 [0.744, 0.759] | 0.295 [0.290, 0.299] | 0.171 [0.169, 0.174] |
| D · map | `prefixed` | 1,000,000 | 0.820 [0.810, 0.829] | 0.600 [0.590, 0.612] | 0.412 [0.405, 0.420] |
| D · map | `short` | 1,000,000 | 0.649 [0.643, 0.656] | 0.414 [0.406, 0.422] | 0.289 [0.284, 0.294] |
| D · map | `skewed` | 998,150 | 0.565 [0.560, 0.570] | 0.276 [0.271, 0.280] | 0.191 [0.187, 0.195] |
| C, D | `beyond` | any | Expanse 10–72 ns/element in both runs; HOT column withheld (§10.4) | | |

Run 1; run 2 is within 0.014 of every N = 1M cell above. The 10k and 100k rows
are in `results/baseline_string_latency.json`: at k = 10 they run 0.335–0.872
(0.334–0.868 in run 2), and at k = 100 and k = 1000 none is above 0.43 in either
run. **Correction:** at `b868fb2e` this sentence read 0.245–0.551 at k = 10 and
no row above 0.18 at k = 100 and k = 1000, now superseded; before that it read
that none of the 10k and 100k rows was above 0.22, which held only at k = 100
and k = 1000.

**Memory ownership on `short` and `skewed` goes to HOT.** §10.7 registered, at
low-medium confidence, that Expanse would win the `ownership` column on `short`
and `counter`. On `counter` it does. On `short` it does not, 36.23 against
54.64, and on `skewed` HOT holds 41.98 against Expanse's 42.91
*(workload: `hot_str_ptr`)*:

| Shape (Arm C, N = 1M) | external (exact) | HOT index | Expanse index | **HOT ownership** | **Expanse ownership** | Expanse `mem_used` |
|---|---:|---:|---:|---:|---:|---:|
| `short` | 24.00 (13.00) | 12.23 | 54.64 | **36.23** | 54.64 | 53.47 |
| `skewed` | 29.76 (15.27) | 12.22 | 42.91 | **41.98** | 42.91 | 41.89 |
| `counter` | 24.00 (13.00) | 11.42 | 20.55 | 35.42 | **20.55** | 19.56 |
| `prefixed` | 136.00 (121.00) | 12.23 | 56.46 | 148.23 | **56.46** | 55.25 |
| `beyond` | 280.00 (273.00) | withheld | 56.49 | withheld | 56.49 | 55.25 |

*(Deterministic allocator census; the `ExpanseStrMap` and HOT columns are identical in all four runs, the two at `c1b604ad` and the two at `5e62cfbb`.)*

> **Correction: design B moved the Expanse columns; the figures before it are
> superseded.** Against the `b868fb2e` census, the allocator column moved
> 48.19 → 54.64 B/key on `short`, 48.19 → 56.49 on `beyond`, 41.71 → 42.91 on
> `skewed`, 64.01 → 56.46 on `prefixed` and 20.54 → 20.55 on `counter`.
> `mem_used` moved 43.25 → 53.47 on `short`, 38.18 → 41.89 on `skewed`,
> 47.25 → 55.25 on `beyond`, and held at 55.25 on `prefixed` and 19.56 on
> `counter`. Each pair gives the superseded figure first. `skewed` ownership
> changed winner, from Expanse (41.71 against 41.98) to HOT. HOT's columns are
> unchanged to the digit.

`ExpanseStrMap` holds a 12-byte key in about 55 bytes. The gate counts
**11,995** allocations for 100,000 `short` keys against HOT's 4,566
(`results/string_validate.log`; the `b868fb2e` transcript read 111,244, about
one per key). Shells and suffix leaves are now carved from slab pages, so the
count is pages and system-served blocks, not nodes. The engine's own `mem_used`
(53.47 B/key) sits 1.17 B/key under the allocator column, where it sat 4.9 under
before design B. That is consistent with `mem_used` now counting each block at
its accounted size rather than its requested size; the attribution is not
measured, and neither is how the remaining 1.17 B/key splits between slab-page
slack and allocator headers. The §10.7 prediction is still **`REFUTED`** on `short`. It remains
a finding about `ExpanseStrMap`'s leaf representation rather than about HOT.

> **This paragraph is the corrected form; the original figures are superseded,
> not overwritten (§8.7).** When first published it read *a 13-byte key in
> about 69 bytes* and *204,791 allocations*, measured against a leaf that spent
> **two** allocations on every key not resolved inside a terminal 8-byte chunk
> — a `StrSuffix` shell plus a separate byte buffer, each rounded by the
> allocator. [#723](https://github.com/orieg/expanse/issues/723) made the leaf
> a single allocation carrying its bytes inline, and this suite's string arms
> were re-measured on the reference host at the commit that did it. Two
> corrections travel with the number: the shape's mean key length is **12.0**,
> not 13 — the generator is `8 + rng % 9`, and both suites' artifacts report
> 12.0 — and `mem_used`'s shortfall against the allocator column was 5.1 B/key
> after that change (4.9 at `b868fb2e`), where the two-allocation leaf made it
> 18. The superseded figures are registered in `.github/superseded-figures.json`.

**The `index` column goes to HOT on every shape, categorically.** HOT holds
11.4–12.2 B/key of index on every representable shape at N = 1M because it
stores an 8-byte pointer plus node bits and nothing else; Expanse holds the key
bytes. Registered in §10.3 as **`PASS_categorical_by_design` in HOT's favour**
and labelled so: the contest is the `ownership` column above, where HOT's
external string table is added back.

**`prefixed` point lookup on Arm C is HOT's at N = 1M and N = 10,000, as
registered, and not at N = 100,000.** At N = 1M, 100% hit 0.788 [0.787, 0.790]
and 50/50 0.925 [0.921, 0.928]; run 2 0.791 [0.790, 0.794] and
0.935 [0.932, 0.939] *(workload: `hot_str_ptr`)*. This is the regime HOT is
designed for — 96 shared bytes that its discriminative-bit selection skips and
`ExpanseStrMap` descends one chunk at a time — and it is the one place in the
string suite where the pre-registered loss on HOT's home ground landed as
predicted. At N = 100,000 both cells go to Expanse in both runs: 100% hit
1.091 [1.051, 1.135] and 1.063 [1.025, 1.106], 50/50 1.060 [1.022, 1.101] and
1.060 [1.022, 1.105] — **`REFUTED`** at that population. **Correction:** at
`b868fb2e` the 50/50 cell spanned parity in both runs, 1.026 [0.989, 1.067] and
1.032 [0.995, 1.074], and the N = 1M figures read 0.797 [0.790, 0.800] and
0.930 [0.928, 0.933], now superseded; the `7fe02c0b` artifact had the 100%-hit
cell at parity as well, 1.018 [0.982, 1.058]. The causes of the moves are
unmeasured.

**`ExpanseBytesMap` (Arm E) still loses insertion at N = 10,000 and 1M, and its
index is still the heaviest thing measured here; it now wins three of the four
100%-hit lookups at N = 1M.** Insert at N = 1M: 0.710 [0.707, 0.713] on
`counter`, 0.844 [0.837, 0.850] on `short`, 0.864 [0.858, 0.870] on `skewed`,
0.928 [0.925, 0.929] on `prefixed` (run 2 0.711 [0.708, 0.714],
0.839 [0.832, 0.847], 0.863 [0.858, 0.869], 0.926 [0.924, 0.928]), and HOT wins
all four at N = 10,000 as well, 0.674–0.947 in run 1. At N = 100,000 the shapes
split: Expanse on `short` 1.115 [1.095, 1.126] and `skewed`
1.147 [1.145, 1.149] (run 2 1.101 [1.095, 1.108] and 1.077 [1.074, 1.079]), HOT
on `counter` 0.820 [0.816, 0.823] (run 2 0.814 [0.813, 0.816]), and `prefixed`
spans parity in both runs, 1.012 [0.998, 1.028] and 1.012 [0.991, 1.037].
100% hit at N = 1M: Expanse on `counter` 1.110 [1.105, 1.116], `skewed`
1.092 [1.087, 1.097] and `short` 1.066 [1.062, 1.070]; HOT on `prefixed`
0.840 [0.838, 0.843] (run 2 1.099 [1.094, 1.104], 1.091 [1.086, 1.097],
1.067 [1.061, 1.072] and 0.842 [0.838, 0.845], the same winners). Arm E wins
every 50/50 cell at N = 1M, 1.066–1.341 across the two runs
*(workload: `hot_bytes_ptr`)*.

**Three Arm E lookup cells lost ground, all at N = 1M on long keys.** Expanse's
median 100%-hit lookup on `prefixed` went from 237.2 ns to 263.9 ns (264.2 in
run 2), its 50/50 lookup on `prefixed` from 193.9 to 208.2 ns (209.0), and its
100%-hit lookup on `beyond` from 329.9 to 341.2 ns (339.6), while HOT's
`prefixed` medians moved by under 0.6%; the two `prefixed` ratios fell from
0.933 to 0.840 and from 1.146 to 1.066. Every other Arm E cell's Expanse median
fell in both runs, except the `prefixed` 50/50 cell at N = 10,000, which moved
in opposite directions (54.2 and 66.5 ns against 61.1 and 59.1). Insert gained
most: at N = 1M it went from 155.0 to 112.5 ns on `counter` and from 224.9 to
171.8 ns on `short` (run 1 medians, superseded figure first). The cause of
either direction is unmeasured.

**Its index is a hash-trie entry and one bucket allocation per key.** Since
[#1760](https://github.com/orieg/expanse/issues/1760) a collision bucket is a
single block: a 16-byte header (the entry count and the entry array's address),
one 24-byte entry per key (key pointer, key length, value word), then the key
bytes (`crates/expanse/src/bytesmap.rs`, `Bucket` and `Entry`). With 10⁶ keys
and a 64-bit hash a bucket almost surely holds one key (expected colliding
pairs n²/2⁶⁵ ≈ 3 × 10⁻⁸), and the census counts about 1,097,400 allocations for
10⁶ keys where it counted about 3,097,400: two fewer per key, the three
allocations of the earlier layout (a boxed bucket, its entry vector and a boxed
copy of the key) become one. At N = 1M the index costs 80.9–88.2 B/key on
12–15-byte keys and 192.8 B/key on `prefixed` across the two runs, and
`mem_used` 69.6–71.9 and 177.6. None of this was pre-registered (§10.7 declined
to predict Arm E); it is reported as `not pre-registered`, and it is still the
largest per-entry footprint in either HOT suite.

> **Correction: the Arm E census before #1760 is superseded.** At `c1b604ad` the
> N = 1M index read 97.7–103.2 B/key on 12–15-byte keys and 193.7–193.8 on
> `prefixed`, and `mem_used` 77.6–79.9 and 185.6; the move is 97.76 → 80.91 on
> `short`, 97.74 → 80.96 on `counter`, 103.19 → 88.19 on `skewed` and
> 193.80 → 192.81 on `prefixed` (run 1, superseded figure first). How each move
> splits across allocator size classes, and why `prefixed` moved by 1.0 B/key
> where the short shapes moved by 15–17, is unmeasured.
>
> **Correction: the `b868fb2e` Arm E latency figures are superseded.** At N = 1M
> they read: insert 0.515 [0.514, 0.517] (`counter`), 0.639 [0.633, 0.660]
> (`short`), 0.656 [0.652, 0.662] (`skewed`) and 0.742 [0.741, 0.743]
> (`prefixed`); superseded 100% hit 0.933 [0.928, 0.948] (`prefixed`),
> 0.937 [0.933, 0.940] (`short`), 0.989 [0.986, 0.993] (`skewed`) and
> 1.020 [1.017, 1.024] (`counter`); superseded 50/50 1.117–1.215. Two 100%-hit cells
> at N = 1M (`short`, `skewed`) and two insert cells at N = 100,000 (`short`,
> `skewed`) changed winner from HOT to Expanse in both runs, and the `prefixed`
> insert at N = 100,000 moved from HOT to `BOUNDARY_RESULT`.

**Arm E's census is the one memory figure in this section that differs between
runs.** All 60 of its index cells differ between the two `5e62cfbb` runs, by at
most 3.23% in any cell (`counter`, N = 1,000) and by at most 0.08 B/key at
N = 1M (`beyond` 336.74 against 336.83). Every `ExpanseStrMap` and HOT cell is
identical in both. Its figures are therefore given as the range the two runs
span; the cause of the difference is unmeasured (§13.5 of `METHODOLOGY.md`
records that the census is seeded per instance). The `c1b604ad` runs differed
by at most 2.08%, the `b868fb2e` runs by at most 2.90%. Against the `7fe02c0b`
artifact the `c1b604ad` index had moved 96.61 → 97.74 B/key on `short`, and the
superseded range from that artifact, 96.6–102.1 and 192.7 B/key, is registered
in `.github/superseded-figures.json`.

**`UNPREDICTED LOSS`: `counter` 100%-hit lookup on Arm C below a million keys.**
§10.7 registered `counter` lookup as a high-confidence Expanse win. It is one at
N = 1M (1.120 [1.115, 1.127]; run 2 1.134 [1.128, 1.141]) and a HOT win at
N = 10,000 (0.850 [0.844, 0.856]; run 2 0.862 [0.853, 0.873]) and N = 100,000
(0.933 [0.912, 0.953]; run 2 0.932 [0.907, 0.951]). The prediction was stated
without a population and was wrong below a million keys. On Arm D the same cell
is an Expanse win at every population in both runs, at N = 10,000
1.042 [1.027, 1.065] and 1.024 [1.013, 1.040]. **Correction:** at `b868fb2e`
the Arm C cells read 1.067 [1.063, 1.071], 0.855 [0.845, 0.866] and
0.864 [0.836, 0.875], and the Arm D cell at N = 10,000 spanned parity,
1.003 [0.989, 1.019] (run 2 1.055 [0.963, 1.186]), all superseded; the
`7fe02c0b` artifact had that Arm D cell as an Expanse win,
1.057 [1.045, 1.094]. The causes of the moves are unmeasured.

### 6.2 Where the pre-registration was refuted in Expanse's favour

These are reported with the same prominence as the losses (§6 taxonomy). At
N = 1M, HOT ÷ Expanse:

| Cell | Registered (§10.7) | Run 1 | Run 2 | Label |
|---|---|---:|---:|---|
| `skewed` 100% hit, Arm C | HOT wins (low) | 1.227 [1.219, 1.233] | 1.224 [1.217, 1.231] | **`REFUTED`** |
| `skewed` 100% hit, Arm D | HOT wins (low) | 1.813 [1.803, 1.822] | 1.810 [1.801, 1.818] | **`REFUTED`** |
| `skewed` 50/50, Arm C | HOT wins (low) | 1.370 [1.364, 1.377] | 1.367 [1.358, 1.374] | **`REFUTED`** |
| `skewed` 50/50, Arm D | HOT wins (low) | 1.989 [1.981, 1.998] | 1.990 [1.973, 2.002] | **`REFUTED`** |
| `prefixed` 100% hit, Arm D | HOT wins (medium-high) | 1.116 [1.111, 1.120] | 1.123 [1.119, 1.126] | **`REFUTED`** |
| `prefixed` 50/50, Arm D | HOT wins (medium-high) | 1.307 [1.303, 1.312] | 1.302 [1.297, 1.307] | **`REFUTED`** |
| `prefixed` insert, Arm C | HOT wins (medium) | 1.451 [1.447, 1.454] | 1.445 [1.441, 1.448] | **`REFUTED`** |
| `prefixed` insert, Arm D | HOT wins (medium) | 1.547 [1.543, 1.550] | 1.540 [1.534, 1.544] | **`REFUTED`** |

*(workloads: `hot_str_ptr`, `hot_str_map`)*

The `skewed` row is the one §10.7 flagged as "registered because the issue
expects it; the mechanism reading does not support it". The mechanism reading
was right and the registration was wrong, in every population and on both
`ExpanseStrMap` arms. `prefixed` insertion is refuted at every population on
both arms. On `prefixed` point lookup, the loss that holds on Arm C at N = 1M
reverses on Arm D at N = 100,000 and 1M; at N = 10,000 Arm D's 50/50 cell is
Expanse's in both runs and its 100%-hit cell spans parity in both, 1.013
[0.977, 1.076] and 0.993 [0.965, 1.071]. That HOT's per-entry heap pair is what
reverses it is a hypothesis, not a measurement. Every winner in the table is the
same as at `b868fb2e`, whose figures it supersedes (registered in
`.github/superseded-figures.json`). **Correction:** this paragraph previously
likened the reversal to the integer arms' uniform-random loss reversing on the
map arm (§2); since §2 was re-measured at `ae9e716e` the integer map's
uniform-random hit cell is a HOT win, so the likeness is withdrawn.

### 6.3 Confirmed wins, and the rest

`counter` at N = 1M is Expanse's on both `ExpanseStrMap` arms: 100% hit
1.120 [1.115, 1.127] (C) and 1.656 [1.642, 1.667] (D); insert
1.610 [1.603, 1.615] (C) and 1.898 [1.883, 1.909] (D) — **`CONFIRMED`**, with
the small-N caveats of §6.1 (run 2 1.134 [1.128, 1.141], 1.656 [1.645, 1.666],
1.608 [1.602, 1.613] and 1.887 [1.873, 1.897]). `short` 100% hit on Arm C is
1.251 [1.246, 1.257] (run 2 1.239 [1.233, 1.246]), **`CONFIRMED`**, and an
Expanse win at N = 10,000 and 100,000 in both runs too. Arm D's memory is
`PASS_categorical_by_design` for Expanse on every representable shape from
N = 20,000 (at N = 1M, HOT ownership 59.4–172.2 B/key against Expanse
20.5–56.5), as §10.7 registered. HOT's ownership is the smaller at N = 1,000
on `short`, `counter` and `skewed`, at N = 2,000 on `short` and `skewed`, and
at N = 5,000 and 10,000 on `short` *(workload: `hot_str_map`; memory census at
`5e62cfbb`, identical to `c1b604ad`)*. **Correction:** before design B the census put the threshold at
N = 5,000 and the 1M Expanse range at 20.5–64.0; both are superseded. The cells §10.7 declined
to predict — 50/50 lookups on `short` and `skewed`, insertion on `short` and
`skewed`, and all of Arm E — are `not pre-registered`; at N = 1M the
`ExpanseStrMap` ones are Expanse's (1.37–2.10 across both runs; 1.33–2.15 at
`b868fb2e`, superseded), the Arm E ones split as described above.

![String keys, latency at N = 1M](results/chart_string_latency.svg)

### 6.4 Memory across the population sweep

![String keys, Arm C ownership across N](results/chart_string_memory_sweep.svg)

| N | `counter` HOT / Expanse | `short` HOT / Expanse | `skewed` HOT / Expanse | `prefixed` HOT / Expanse | `beyond` — / Expanse |
|---:|---:|---:|---:|---:|---:|
| 1,000 | 44.7 / 98.9 | 44.8 / 99.5 | 51.2 / 169.6 | 157.5 / 127.7 | — / 164.5 |
| 10,000 | 36.6 / 28.3 | 37.0 / 61.7 | 42.7 / 53.9 | 149.1 / 65.8 | — / 69.0 |
| 100,000 | 35.5 / 21.2 | 36.1 / 49.9 | 41.9 / 38.4 | 148.1 / 51.7 | — / 52.1 |
| 125,000 | 35.5 / 21.1 | 36.4 / 53.3 | 42.2 / 41.8 | 148.4 / 55.4 | — / 55.5 |
| 150,000 | 35.5 / 21.0 | 36.7 / 56.4 | 42.5 / 44.9 | 148.7 / 58.3 | — / 58.4 |
| 200,000 | 35.5 / 20.8 | 36.5 / 57.5 | 42.3 / 45.7 | 148.5 / 59.3 | — / 59.5 |
| 1,000,000 | 35.4 / 20.5 | 36.2 / 54.6 | 42.0 / 42.9 | 148.2 / 56.5 | — / 56.5 |

Arm C ownership, B/key, at `5e62cfbb`, identical in both runs and to the two `c1b604ad` runs *(workload: `hot_str_ptr`)*;
the 2k, 5k, 20k, 50k and 500k rows are in `results/baseline_string_memory.json`.
**HOT is flat again**: 35.4–37.0 B/key on `short` and `counter` and 41.8–42.7
on `skewed` from 10k to 1M, the string analogue of the integer arms'
11.68–12.06. Expanse's line drops under it on `counter` from N = 5,000 and on
`skewed` at 50k–125k. **Correction:** before design B the Expanse line also
dipped under HOT on `skewed` at N = 1M (41.7 against 42.0), and every Expanse
figure in this table differed; the `b868fb2e` rows are superseded. Design B
raised the small-N rows most: at N = 1,000, `skewed` went from 80.3 to 169.6 and
`beyond` from 87.0 to 164.5, and `prefixed` is the one shape whose Expanse line
fell at N = 100,000 and above (59.3 → 51.7 at 100k, 64.0 → 56.5 at 1M). Which
part of design B moves each shape is not isolated here.

**The registered chunk-occupancy hypothesis is consistent with the sweep and
not confirmed by it.** §10.5 predicted a `LEAF_CAP` cascade in the
discriminating chunk map near N ≈ 1.23 × 10⁵ for the random-alphanumeric
shapes and none for `counter`. Between 100k and 150k the Expanse line rises
on exactly those shapes, and `counter` does not move:

- `short` 49.9 → 53.3 → 56.4
- `prefixed` 51.7 → 55.4 → 58.3
- `skewed` 38.4 → 41.8 → 44.9
- `beyond` 52.1 → 55.5 → 58.4
- `counter` 21.2 → 21.1 → 21.0

The step is +12% to +17%, not the 2.6× swing of the integer arm (§1), and it is
the same shape of step the census showed before design B. That stored key bytes
dilute it is a reading, not a measurement. The single-variable test that would
confirm the mechanism, changing the alphabet width and watching the step move,
was not run. So the rows stay on a population axis, and the re-expression
against `λ_chunk` that §10.5 conditionally promised is **not** made. Hypothesis,
partially supported.

### 6.5 The 255-byte window: a capability finding about HOT

HOT discriminates C-string keys on their first 255 bytes (`MAX_STRING_KEY_LENGTH`,
measured at the boundary: 254- and 255-byte keys differing in their last byte
are two entries, 256- and 300-byte keys are one; §10.10). On `beyond`, whose
272-byte keys share a 256-byte prefix, HOT's `insert` reported 1 of 1,000 keys
new, the trie walked 1, and `lookup` found 1 — no false positive, because HOT
confirms every leaf with a full `strcmp`, but **silent population loss under a
build that reports success**, the same class as the integer arms' §3.1. Every
`beyond` cell therefore publishes the Expanse figure alone with the HOT column
withheld (45 latency cells, 36 memory cells), never a HOT number over a smaller
population. The Expanse side is unrestricted: `ExpanseStrMap` holds all 10⁶
272-byte keys at 56.49 B/key, identically in both runs, and `ExpanseBytesMap`
at 336.74–336.83 B/key *(workload: `hot_string_memory`, memory census at
`5e62cfbb`)*; their 100%-hit lookups at N = 1M take 342.48 ns (Arm C) and
341.25 ns respectively, and 342.61 ns and 339.59 ns in run 2
*(workload: `hot_string_latency`)*. **Correction:** at `c1b604ad` the
`ExpanseBytesMap` figure read 353.42–353.45 B/key (before design B the two
maps read 48.19 and 353.36–353.42), and at `b868fb2e` the lookups read 334.77 ns and 329.95 ns
(333.87 and 329.59 in run 2); all are superseded. The figures printed before
those (47.83 and 352.26 B/key; 346.16 and 326.92 ns) are superseded as well.

### 6.6 Scorecard

225 latency cells, 180 memory cells. Latency cells with a HOT column: 180.

| | Count, each run |
|---|---:|
| HOT wins (CI excludes parity) | 90 — of which 72 are scan cells |
| Expanse wins (CI excludes parity) | 88 in run 1, 87 in run 2 — none is a scan cell |
| `BOUNDARY_RESULT` | 2 in run 1, 3 in run 2 |
| HOT column withheld (`beyond`, §10.4) | 45 |

Two `BOUNDARY_RESULT` cells are the same in both runs — Arm D `prefixed` 100%
hit at N = 10,000 and Arm E `prefixed` insert at N = 100,000. The runs disagree
on two cells, both Arm E `prefixed` lookups at N = 10,000: the 100%-hit cell is
a HOT win in run 1, 0.933 [0.853, 0.993], and spans parity in run 2,
0.962 [0.857, 1.021]; the 50/50 cell is an Expanse win in run 1,
1.158 [1.119, 1.223], and a HOT win in run 2, 0.910 [0.838, 0.960]. **The second
disagrees in direction, so its winner is not established**
(`docs/BENCHMARKING.md` rule 18), and this section claims none for either cell.

> **Correction: the `b868fb2e` scorecard is superseded.** It read 96 HOT wins,
> 77 Expanse wins and 7 `BOUNDARY_RESULT` in each run. Against it, eleven cells
> changed class in both new runs, none of them a scan cell and none an
> `ExpanseStrMap` cell at N = 1M. From HOT to Expanse: Arm E 100% hit on `short`
> and `skewed` at N = 1M and at N = 10,000 (where `b868fb2e` had each as a HOT
> win in one run and `BOUNDARY_RESULT` in the other), and Arm E insert on
> `short` and `skewed` at N = 100,000. From HOT to `BOUNDARY_RESULT`: Arm E
> `prefixed` insert at N = 100,000. From `BOUNDARY_RESULT` to Expanse: Arm C
> `prefixed` 50/50 at N = 100,000, Arm D `counter` 100% hit and `prefixed` 50/50
> at N = 10,000, and Arm E `prefixed` 50/50 at N = 100,000. The causes are
> unmeasured. The `7fe02c0b` artifact held 98 / 77 / 5, against which
> `b868fb2e` had moved three 100%-hit cells at N = 10,000 and 100,000, and an
> earlier form of this table read 98 HOT wins, which with 77 and 7 summed to
> 182 of 180 cells.

Against §10.7:

| Registered | Outcome |
|---|---|
| HOT wins ordered scan, every k, every shape (high) | **CONFIRMED**, 72 of 72 in both runs — still, after [#722](https://github.com/orieg/expanse/issues/722) moved every cell 1.38×–11.21× in Expanse's favour |
| HOT wins `prefixed` point lookup (medium-high) | **CONFIRMED** on Arm C at N = 10k and 1M; **REFUTED** on Arm C at 100k, both cells; **REFUTED** on Arm D at 100k and 1M and on its 50/50 cell at 10k; `BOUNDARY_RESULT` on Arm D's 100%-hit cell at 10k |
| HOT wins `prefixed` insert (medium) | **REFUTED** on both arms, at every population |
| HOT wins the `index` memory column on long and skewed keys (high, categorical) | **CONFIRMED**, `PASS_categorical_by_design` in HOT's favour, on every shape |
| HOT wins `skewed` point lookup (low) | **REFUTED** on both arms, at every population |
| Expanse wins `counter` lookup and insert (high) | **CONFIRMED** at N = 1M, and on Arm D at every population; **UNPREDICTED LOSS** on Arm C's 100%-hit lookup at 10k and 100k |
| Expanse wins `short` 100%-hit lookup, Arm C (medium) | **CONFIRMED**, at every population |
| Expanse wins `ownership` memory on `counter` and `short` (low-medium) | **CONFIRMED** on `counter`; **REFUTED** on `short` |
| Expanse wins Arm D memory (high, categorical) | **CONFIRMED**, `PASS_categorical_by_design`, from N = 5,000 |
| `λ_chunk` cascade near N ≈ 1.23 × 10⁵ (hypothesis) | consistent, not confirmed — §6.4 |

## 7. The concurrent arm: HOT-ROWEX against the multi-writer engine

Delivers [#692](https://github.com/orieg/expanse/issues/692): HOT's **ROWEX**
variant (concurrent insert and lookup, no deletion) against `SyncExpanseSet`
and `SyncExpanseMap`. Pre-registration, locked constraint decisions and the
expected-losses matrix are `METHODOLOGY.md` §11; nothing there was edited after
measurement.

> *(measured: reference host — Intel Core i9-12900F, 8P+8E/24 threads, 30 MiB
> L3, Ubuntu 22.04, kernel 6.8; HOT `96bf6fb` with its pinned TBB 2018
> `4c73c3b`, built from the nested submodule, no system TBB; harness commit
> `929574b5`, two runs; `docs/benchmarks/hot_comparison/run.sh
> --only-concurrent`; benchmark shell pinned to CPUs 0–15 and every row records
> `Cpus_allowed_list 0-15`; writers + readers ≤ 16; both arms `-C
> target-cpu=haswell` / `-march=haswell`, both on glibc 2.35 `malloc`; load
> average 1.31 and 1.47 at the two runs' starts and at most 4.50 and 5.76
> during them — the sweep's own threads — with a load snapshot per cell putting
> foreign busy CPU at no more than 0.02 core-equivalents in any cell of either
> run; 15 rounds per throughput cell and 5 per health cell, arms interleaved
> per round, medians reported, BCa 95% bootstrap ratio intervals over 2,000
> resamples and every round in `rounds_raw`; the levels in §7.1, §7.2 and §7.4
> are **run 1**, §7.3 carries both runs, §7.6 sets every ratio cell of the two
> side by side, §7.7 sets them against the pair previously published, §7.8 is
> the same sweep under the per-core pin and §7.9 splits cells by which arm a
> round timed first; `results/baseline_concurrent.json`,
> `results/baseline_concurrent_run2.json`; workloads `hot_rowex_set_63bit`,
> `hot_rowex_map_64bit`)*.
>
> Both arms are measured **below any external lock**, through their native
> concurrent APIs (§8.16; `METHODOLOGY.md` §11.3 decision 4). `SyncExpanseSet`
> and `SyncExpanseMap` admit concurrent writers through optimistic lock
> coupling over per-node version words (`docs/ARCHITECTURE.md` §4.2), and the
> protocol is blocking by design (`AGENTS.md` §2.2). Ratios are **Expanse ÷
> ROWEX throughput**, so, as everywhere in this suite, **above 1.000 means
> Expanse is faster.**
>
> **Correction (AGENTS.md §8.7).** This section previously published two runs
> at `6f8d6ba5`, in which ROWEX won every writer cell from four writers, by up
> to 2.23×. That commit precedes #997 (the deferred-gated allocator shards and
> the padded writer state promoted to the default) and #1010 (the allocator's
> deferred path), among the 55 commits between the two, so every cell on a
> write path was stale. At `929574b5` Expanse wins every writer cell through
> eight writers on both arms in both runs, and §7.7 sets each cell against the
> earlier pair: all 14 writer cells at W ≥ 2 moved up, no reader cell and no
> single-writer cell did. The two pairs are separate runs at two commits, not
> an interleaved A/B (`docs/BENCHMARKING.md` rule 18), so this section
> attributes the movement to no one change; the interventional measurement of
> the allocator shards is `docs/benchmarks/concurrency/README.md` §11.10. The
> `6f8d6ba5` figures are superseded and the pair is kept at
> `results/at_6f8d6ba5/`; the single-writer engine's pair at `a1982ff2` stays at
> `results/step0/`, the data `docs/benchmarks/concurrency/README.md` §3–§5 and
> §8 read.
>
> **Re-measured at `c746f9a5`, after [#1014](https://github.com/orieg/expanse/pull/1014)
> and [#1015](https://github.com/orieg/expanse/pull/1015), which change `occ.rs`
> and `sync.rs` (a zero-sized marker field and `Send` / not-`Sync` assertions on
> the reader handles these cells use; a conditional-publish mode in the OLC
> bodies).** The same sweep ran again at that head, two runs under each pin,
> and no cell separates from its `929574b5` pair under
> `docs/BENCHMARKING.md` rule 18: for every reader and writer ratio, the
> `c746f9a5` interval overlaps the `929574b5` interval in at least one of the
> two runs, and no cell separates in both runs in the same direction. The
> tables keep the `929574b5` pair; the confirming pair is at
> `results/at_c746f9a5/` (`baseline_concurrent{,_run2,_percore,_percore_run2}.json`;
> measured: reference host, `c746f9a5`).

### 7.1 Writer throughput as writer count scales — Expanse wins through eight writers

W writers each insert their slice of 2²⁰ fresh keys into a 2²⁰ prefill; fixed
work, so both arms grow by exactly the same population every round.

![Writer throughput vs writer count](results/chart_concurrent_writers.svg)

| W | set: ROWEX M/s | set: Expanse M/s | ratio [BCa 95%] | verdict | map: ROWEX M/s | map: Expanse M/s | ratio [BCa 95%] | verdict |
|--:|---:|---:|---|---|---:|---:|---|---|
| 1 | 5.28 | **7.40** | 1.392 [1.363, 1.407] | Expanse | 2.95 | **3.82** | 1.326 [1.274, 1.393] | Expanse |
| 2 | 8.86 | **11.80** | 1.315 [1.280, 1.339] | Expanse | 5.03 | **6.07** | 1.216 [1.167, 1.270] | Expanse |
| 4 | 15.04 | **20.14** | 1.325 [1.270, 1.356] | Expanse | 8.87 | **9.82** | 1.114 [1.062, 1.176] | Expanse |
| 8 | 25.10 | **35.23** | 1.424 [1.368, 1.485] | Expanse | 14.70 | **15.94** | 1.119 [1.056, 1.209] | Expanse |
| 16 | 33.61 | **49.07** | 1.425 [1.336, 1.505] | Expanse · *not pre-registered (SMT)* | 18.05 | 18.29 | 0.989 [0.911, 1.061] | `BOUNDARY_RESULT` · *not pre-registered (SMT)* |

- **Expanse wins with one writer** — 1.392 [1.363, 1.407] (set) and 1.326
  [1.274, 1.393] (map) in run 1, 1.385 [1.360, 1.400] and 1.324 [1.271, 1.391]
  in run 2 — **`CONFIRMED`** (§11.5.2, medium-high).
- **Expanse wins at two writers on both arms, in both runs** — set 1.315
  [1.280, 1.339] and 1.328 [1.295, 1.347], map 1.216 [1.167, 1.270] and 1.220
  [1.175, 1.270] — **`REFUTED`** in Expanse's favour, since §11.5.1 registered
  ROWEX or `BOUNDARY_RESULT`.
- **There is no crossover by sixteen writers.** ROWEX wins no writer cell on
  either arm in either run, so the registered W\* ∈ [2, 4] is **`REFUTED`**
  (§11.5.1, medium): that row counts "none by W = 16" as a refutation.
- **At W = 4 and 8 Expanse wins every cell, by 1.11×–1.45×** in both runs, so
  the registered ROWEX win (§11.5.1, high) is **`REFUTED`** in Expanse's favour
  on all four cells. At W = 16, which was not pre-registered, the set arm is
  Expanse's in both runs, 1.425 [1.336, 1.505] and 1.423 [1.327, 1.541], and
  the map arm claims no winner in either, 0.989 [0.911, 1.061] and 0.996
  [0.908, 1.096]. Expanse's aggregate writer throughput rises with writer count
  to sixteen on both arms in both runs — set 7.40 → 11.80 → 20.14 → 35.23 →
  49.07 M inserts/s, map 3.82 → 6.07 → 9.82 → 15.94 → 18.29 in run 1 — reaching
  5.84–6.64× (set) and 4.79–4.83× (map) its one-writer rate at sixteen across
  the two runs. ROWEX scales 4.72–4.75× (set) and 4.98–5.08× (map) at W = 8 and
  6.10–6.36× / 6.12–6.57× at W = 16, where the sixteen threads occupy both SMT
  siblings of every P-core.

What sets either arm's writer scaling, and what separates the two, is
**unmeasured** here: this arm carries no hardware counters (§8.9), and no
mechanism is claimed.

### 7.2 Readers alongside writers

Eight readers probe a 50/50 stream against the prefill while W writers insert;
W = 0 is the reader-only reference. **The reader window is the writers' fixed
work**, so the two arms' windows differ in length by the writer ratio and the
population grows at different rates inside them — a reader column is not a
fixed-duration measurement on both arms, and W = 0 is the only row where the
two windows are the same length.

![Reader throughput alongside writers](results/chart_concurrent_readers.svg)

| W | set: ROWEX M/s | set: Expanse M/s | ratio [BCa 95%] | verdict | map: ROWEX M/s | map: Expanse M/s | ratio [BCa 95%] | verdict |
|--:|---:|---:|---|---|---:|---:|---|---|
| 0 | 127.04 | **148.90** | 1.173 [1.144, 1.222] | Expanse | 70.73 | **105.46** | 1.525 [1.480, 1.590] | Expanse |
| 1 | 109.40 | **138.78** | 1.262 [1.240, 1.270] | Expanse | 55.14 | **98.29** | 1.818 [1.770, 1.863] | Expanse |
| 2 | 103.10 | **130.65** | 1.270 [1.265, 1.284] | Expanse | 52.28 | **94.07** | 1.806 [1.765, 1.847] | Expanse |
| 4 | 91.86 | **114.73** | 1.242 [1.224, 1.255] | Expanse | 44.63 | **83.07** | 1.871 [1.819, 1.938] | Expanse |
| 8 | 69.62 | **85.45** | 1.200 [1.158, 1.236] | Expanse | 30.04 | **63.26** | 2.094 [2.008, 2.173] | Expanse |

- **Reader-only (W = 0):** Expanse wins on both arms. The map row is
  **`CONFIRMED`** (§11.5.2, medium), 1.525 [1.480, 1.590] and 1.523 [1.476,
  1.592]. The set row was registered as `BOUNDARY_RESULT` and landed as an
  Expanse win in both runs, 1.173 [1.144, 1.222] and 1.173 [1.169, 1.177] —
  recorded as a registered no-winner that resolved in Expanse's favour, not as
  a confirmed prediction.
- **Readers under writer load: Expanse wins every cell in both runs** —
  1.200–1.270 on the set arm and 1.804–2.094 on the map arm across W = 1, 2, 4
  and 8 — so the registered ROWEX win (§11.5.1, medium-high) is **`REFUTED`**
  in Expanse's favour on all eight cells. With one writer, Expanse's eight
  readers keep 0.93× (set) and 0.93–0.94× (map) of their reader-only rate and
  ROWEX's keep 0.86× and 0.78×; with eight writers, 0.57–0.58× and 0.59–0.60×
  against 0.55× and 0.42–0.43× (the two runs' range). Every reader cell's two
  intervals overlap (§7.6). What sets these reader levels is **unmeasured**: no
  hardware counter was taken on either arm (§8.9).
- **Writers with readers present** *(not registered as a separate row;
  reported)*: with eight readers probing, the Expanse single writer runs at
  4.03 M inserts/s (set) and 2.85 (map), against 7.40 and 3.82 without readers;
  ROWEX's at 3.44 and 2.13, against 5.28 and 2.95 (run 1). Expanse wins every
  writer cell with readers present, on both arms in both runs: 1.152–1.360
  (set) and 1.086–1.380 (map) across W = 1, 2, 4 and 8.

### 7.3 Protocol health — event ratios from the diagnostic build

The 64-bit protocol has no `Busy` outcome; its counterpart to the 32-bit Busy
rate is the **restart share** (walk attempts that observed a moved version and
restarted) and the **fallback share** (reads that exhausted 64 restarts and took
the writer mutex), read from the engine's `occ_stats` counters on a **separate
`occ-stats` build** of the same cells, Expanse side only (§11.3, decision 5).
Nothing in this table is a timing. 5 rounds per cell; median with range.

> The table below is the output of `scripts/integer_tables.py` over `results/baseline_concurrent.json` (run 1) and `results/baseline_concurrent_run2.json` (run 2), both runs side by side per `docs/BENCHMARKING.md` rule 18; nothing in it is typed by hand, and a column the artifacts do not carry reads `not recorded`.

| Arm | W | R | run | restart share, median [min, max] | fallback share | `sample_spins` ÷ `read_ops` (ratio of medians) | `locked_reads` ÷ `read_ops` | unconditional lock share | handoffs ÷ write | branch replacements ÷ write | deep-cascade share | root-rewrite share | spin time ÷ reader wall | §11.5.3 |
|---|--:|--:|--:|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|
| set | 1 | 8 | 1 | 0.02% [0.02%, 0.02%] | 0.0000% | 0.00 | 0.00% | 0.00% | 0.000 | 0.034 | 1.71% | 0.00% | 0.00% | rise with W: `CONFIRMED`; fallback 0.0000% median, below 1% — `CONFIRMED` (fallbacks recorded, at most 27 in a round) |
| set | 1 | 8 | 2 | 0.02% [0.02%, 0.02%] | 0.0000% | 0.00 | 0.00% | 0.00% | 0.000 | 0.034 | 1.71% | 0.00% | 0.00% | rise with W: `CONFIRMED`; fallback 0 — `PASS_categorical_by_design` (needs 64 consecutive failed walks) |
| set | 2 | 8 | 1 | 0.03% [0.03%, 0.03%] | 0.0000% | 0.00 | 0.00% | 0.00% | 0.000 | 0.035 | 1.71% | 0.00% | 0.00% | rise with W: `CONFIRMED`; fallback 0.0000% median, below 1% — `CONFIRMED` (fallbacks recorded, at most 3 in a round) |
| set | 2 | 8 | 2 | 0.03% [0.03%, 0.03%] | 0.0000% | 0.00 | 0.00% | 0.00% | 0.000 | 0.035 | 1.71% | 0.00% | 0.00% | rise with W: `CONFIRMED`; fallback 0 — `PASS_categorical_by_design` (needs 64 consecutive failed walks) |
| set | 4 | 8 | 1 | 0.05% [0.05%, 0.05%] | 0.0000% | 0.00 | 0.00% | 0.00% | 0.000 | 0.036 | 1.71% | 0.00% | 0.00% | rise with W: `CONFIRMED`; fallback 0 — `PASS_categorical_by_design` (needs 64 consecutive failed walks) |
| set | 4 | 8 | 2 | 0.05% [0.05%, 0.05%] | 0.0000% | 0.00 | 0.00% | 0.00% | 0.000 | 0.036 | 1.71% | 0.00% | 0.00% | rise with W: `CONFIRMED`; fallback 0.0000% median, below 1% — `CONFIRMED` (fallbacks recorded, at most 4 in a round) |
| set | 8 | 8 | 1 | 0.09% [0.09%, 0.09%] | 0.0000% | 0.00 | 0.00% | 0.00% | 0.000 | 0.038 | 1.71% | 0.00% | 0.00% | rise with W: `CONFIRMED`; fallback 0.0000% median, below 1% — `CONFIRMED` (fallbacks recorded, at most 1 in a round) |
| set | 8 | 8 | 2 | 0.09% [0.08%, 0.09%] | 0.0000% | 0.00 | 0.00% | 0.00% | 0.000 | 0.038 | 1.71% | 0.00% | 0.00% | rise with W: `CONFIRMED`; fallback 0.0000% median, below 1% — `CONFIRMED` (fallbacks recorded, at most 2 in a round) |
| map | 1 | 8 | 1 | 0.17% [0.17%, 0.17%] | 0.0000% | 0.00 | 0.00% | 0.00% | 0.000 | 0.057 | 2.84% | 0.00% | 0.00% | rise with W: `CONFIRMED`; fallback 0.0000% median, below 1% — `CONFIRMED` (fallbacks recorded, at most 5 in a round) |
| map | 1 | 8 | 2 | 0.18% [0.18%, 0.18%] | 0.0000% | 0.00 | 0.00% | 0.00% | 0.000 | 0.057 | 2.84% | 0.00% | 0.00% | rise with W: `CONFIRMED`; fallback 0.0000% median, below 1% — `CONFIRMED` (fallbacks recorded, at most 40 in a round) |
| map | 2 | 8 | 1 | 0.29% [0.29%, 0.30%] | 0.0000% | 0.00 | 0.00% | 0.00% | 0.000 | 0.058 | 2.84% | 0.00% | 0.00% | rise with W: `CONFIRMED`; fallback 0.0000% median, below 1% — `CONFIRMED` (fallbacks recorded, at most 2 in a round) |
| map | 2 | 8 | 2 | 0.29% [0.28%, 0.30%] | 0.0000% | 0.00 | 0.00% | 0.00% | 0.000 | 0.058 | 2.84% | 0.00% | 0.00% | rise with W: `CONFIRMED`; fallback 0.0000% median, below 1% — `CONFIRMED` (fallbacks recorded, at most 17 in a round) |
| map | 4 | 8 | 1 | 0.46% [0.44%, 0.47%] | 0.0000% | 0.00 | 0.00% | 0.00% | 0.000 | 0.061 | 2.84% | 0.00% | 0.00% | rise with W: `CONFIRMED`; fallback 0.0000% median, below 1% — `CONFIRMED` (fallbacks recorded, at most 4 in a round) |
| map | 4 | 8 | 2 | 0.46% [0.44%, 0.51%] | 0.0000% | 0.00 | 0.00% | 0.00% | 0.000 | 0.061 | 2.84% | 0.00% | 0.00% | rise with W: `CONFIRMED`; fallback 0.0000% median, below 1% — `CONFIRMED` (fallbacks recorded, at most 5 in a round) |
| map | 8 | 8 | 1 | 0.81% [0.71%, 0.89%] | 0.0001% | 0.00 | 0.00% | 0.00% | 0.000 | 0.067 | 2.84% | 0.00% | 0.00% | rise with W: `CONFIRMED`; fallback 0.0001% median, below 1% — `CONFIRMED` (fallbacks recorded, at most 6 in a round) |
| map | 8 | 8 | 2 | 0.80% [0.75%, 0.90%] | 0.0000% | 0.00 | 0.00% | 0.00% | 0.000 | 0.067 | 2.84% | 0.00% | 0.00% | rise with W: `CONFIRMED`; fallback 0.0000% median, below 1% — `CONFIRMED` (fallbacks recorded, at most 9 in a round) |

- **The restart share rises with W on both arms, in both runs** —
  **`CONFIRMED`** (§11.5.3), and the two runs agree on the ordering, so the rise
  is settled on this pair rather than direction-only. It sits at
  0.02%–0.09% of walks on the set arm and 0.17%–0.81% on the map arm.
- **Readers did take the writer mutex, and the starvation falsifier did not
  fire.** A fallback was recorded in all but 3 of the 16 cells: at most 27 in a
  round on the set arm (W = 1, run 1), and at most 40 on the map arm (W = 1,
  run 2). The median fallback share is at most 0.0001% in every cell, far below
  the 1% line of §11.5.3, so the second half is a measured **`CONFIRMED`**
  wherever a fallback occurred. In the 3 cells where no round recorded one —
  the set arm at W = 1 and W = 2 in run 2 and at W = 4 in run 1 — the zero is
  **`PASS_categorical_by_design`**: a fallback needs **64 consecutive failed
  optimistic walks**, so the falsifier could not have fired there, and a
  falsifier that cannot fire is not a measurement (AGENTS.md §8).
  METHODOLOGY §11.8 registers one that can.
- `sample_spins` reads zero at the median of every cell (one round is
  non-zero, on the map arm at W = 1 in run 2, with 5 spins), spin time ÷ reader
  wall reads 0.00%, and the unconditional lock share reads 0.00%. These are event counts from the
  counting build; nothing in this table attributes a §7.2 reader level to
  them.

### 7.4 Memory — build-only, single writer, curve across λ

Bytes held from the C allocator after a single-writer build (§11.3, decision 1),
ROWEX against the `Sync*` wrapper, swept across the §9.6 occupancy targets.
Deterministic byte counts, no interval, byte-identical in both runs. Every ROWEX
cell counted at least 2N allocations on the map arm and N on the set arm (see
`hot_allocs` in the artifact). **Disclosed blind spot:** `libtbb.so`'s own
per-thread state is allocated through the dynamic linker and is invisible to the
link-time interposition; it is paid once per registering thread and is
independent of N.

| λ | set: ROWEX B/key | set: `SyncExpanseSet` B/key | winner | map: ROWEX B/key | map: `SyncExpanseMap` B/key | winner |
|--:|---:|---:|---|---:|---:|---|
| 1 | **12.91** | 16.20 | ROWEX 1.25× | 36.71 | **25.69** | Expanse 1.43× |
| 2 | **12.40** | 13.77 | ROWEX 1.11× | 36.31 | **24.94** | Expanse 1.46× |
| 4 | **12.00** | 12.37 | ROWEX 1.03× | 36.21 | **23.07** | Expanse 1.57× |
| 8 | 11.88 | **10.01** | Expanse 1.19× | 36.16 | **19.46** | Expanse 1.86× |
| 15 | 11.76 | **8.75** | Expanse 1.34× | 36.07 | **17.96** | Expanse 2.01× |
| 23 | 11.73 | **8.82** | Expanse 1.33× | 36.09 | **17.67** | Expanse 2.04× |
| 30 | **11.73** | 14.33 | ROWEX 1.22× | 36.05 | **20.94** | Expanse 1.72× |
| 38 | **11.80** | 21.98 | ROWEX 1.86× | 36.15 | **25.96** | Expanse 1.39× |
| 46 | **11.71** | 23.08 | ROWEX 1.97× | 36.09 | **26.79** | Expanse 1.35× |
| 61 | **11.72** | 21.07 | ROWEX 1.80× | 36.05 | **25.60** | Expanse 1.41× |

- **Set arm:** the §1 story repeats with the concurrent types — ROWEX is flat
  (11.71–12.91 B/key), Expanse wins only in the band λ ∈ [8, 23]
  (1.19×–1.34×) and loses on both sides of it (1.03×–1.25× below,
  1.22×–1.97× above). Both §11.5 memory rows for the set arm are
  **`CONFIRMED`**.
- **Map arm:** Expanse wins at every occupancy, 1.35×–2.04× —
  **`CONFIRMED`** and labelled **`PASS_categorical_by_design`**: ROWEX carries
  the same heap `std::pair` per entry as the single-threaded map arm.
- The `SyncExpanseSet` cells differ from §1's `ExpanseSet` cells at the same
  λ in both directions (16.20 against 17.05 at λ = 1; 21.07 against 20.28 at
  λ = 61) *(workloads differ: `hot_rowex_set_63bit` vs `hot_memory_curve`,
  harness commits `929574b5` and `ae9e716e`)*. The two are different types
  under the same instrument and the cause of the gap is unmeasured; they are
  not set side by side as one quantity.
- **Correction (AGENTS.md §8.7).** Against the census previously published at
  `6f8d6ba5` every `Sync*` cell holds exactly one more allocation and every
  ROWEX cell is unchanged; the `SyncExpanseSet` column previously ran
  15.82 → 21.06 B/key from λ = 1 to λ = 61 and the `SyncExpanseMap` column
  25.51 → 25.60. Which change between the two commits added the allocation is
  not isolated here.

### 7.5 Scorecard against the pre-registration

20 throughput cells (10 writer, 10 reader, plus 8 writer-under-reader
sub-cells), 8 health cells per run, 20 memory cells; two runs of every
wall-clock cell.

| Registered (`METHODOLOGY.md` §11.5) | Outcome |
|---|---|
| ROWEX wins writer throughput at W ≥ 4 (high) | **REFUTED** in Expanse's favour at W = 4 and 8, 1.11×–1.45× on all four cells in both runs. The `6f8d6ba5` pair previously had this row **CONFIRMED** for ROWEX; §7.7 carries the correction |
| ROWEX wins or `BOUNDARY_RESULT` at W = 2 (medium) | **REFUTED** in Expanse's favour on both arms in both runs, 1.315–1.328 (set) and 1.216–1.220 (map); the set arm was previously direction-only inside the registered row |
| Crossover writer count W\* ∈ [2, 4] (medium) | **REFUTED**: ROWEX wins no writer cell by W = 16 on either arm in either run, which the row counts as a refutation; previously **CONFIRMED** |
| ROWEX wins reader throughput under W ≥ 1 (medium-high) | **REFUTED** in Expanse's favour on all 8 cells in both runs, 1.200–2.094 |
| Expanse wins writer throughput at W = 1 (medium-high) | **CONFIRMED**, 1.385–1.392 (set) / 1.324–1.326 (map) |
| Expanse wins reader-only, map arm (medium) | **CONFIRMED**, 1.523–1.525 |
| Reader-only, set arm: `BOUNDARY_RESULT` (low-medium) | registered no-winner; **measured Expanse win** 1.173 [1.144, 1.222] and 1.173 [1.169, 1.177] |
| Memory, map arm, all λ (high) | **CONFIRMED**, `PASS_categorical_by_design` |
| Memory, set arm: Expanse wins λ ∈ [8, 23], ROWEX outside (medium) | **CONFIRMED** on both sides |
| Health: fallback share < 1% at all W (falsifier) | did not fire: **`CONFIRMED`** in the 13 cells where a fallback was recorded, **`PASS_categorical_by_design`** in the 3 where none was (§7.3) |
| Health: restart share rises monotonically with W | **CONFIRMED** on both arms in both runs (§7.3) |
| W = 16 cells | `not pre-registered`; reported: 1.425 [1.336, 1.505] and 1.423 [1.327, 1.541] (set, Expanse), 0.989 [0.911, 1.061] and 0.996 [0.908, 1.096] (map, `BOUNDARY_RESULT`) |
| Writers with readers present | `not pre-registered`; reported: Expanse wins every cell on both arms in both runs, 1.152–1.360 (set) and 1.086–1.380 (map) |

No `UNPREDICTED LOSS`: Expanse lost no wall-clock cell in either run, and the
set-arm memory cells it lost were registered as losses. Three of the four
registered loss rows are **`REFUTED`**; the pre-registration is not edited to
match (AGENTS.md §8.7).

What this arm does not claim is fixed in `METHODOLOGY.md` §11.6: x86-64 at these
two commits under glibc `malloc` only (no tcmalloc claim); insert and point
lookup on uniform random integer keys only — no deletion, contended-key, scan or
string claim; at most 16 threads on 8 physical performance cores with SMT; and no
peer review.

### 7.6 Between-run spread: two runs at one commit (#735)

The arm was run twice on the reference host **at one commit**, `929574b5`, both
under the P-core pin with a load snapshot per cell. The binaries are identical,
so the table below is run-to-run spread on this host and nothing else
*(workloads: `hot_rowex_set_63bit`, `hot_rowex_map_64bit`)*.

| Arm | cell | W | R | run 1 | run 2 | intervals overlap | verdict |
|---|---|--:|--:|---|---|---|---|
| set | C1 writer | 1 | 0 | 1.392 [1.363, 1.407] | 1.385 [1.360, 1.400] | yes | Expanse |
| set | C1 writer | 2 | 0 | 1.315 [1.280, 1.339] | 1.328 [1.295, 1.347] | yes | Expanse |
| set | C1 writer | 4 | 0 | 1.325 [1.270, 1.356] | 1.312 [1.274, 1.338] | yes | Expanse |
| set | C1 writer | 8 | 0 | 1.424 [1.368, 1.485] | 1.447 [1.389, 1.506] | yes | Expanse |
| set | C1 writer | 16 | 0 | 1.425 [1.336, 1.505] | 1.423 [1.327, 1.541] | yes | Expanse |
| set | C2 reader | 0 | 8 | 1.173 [1.144, 1.222] | 1.173 [1.169, 1.177] | yes | Expanse |
| set | C2 reader | 1 | 8 | 1.262 [1.240, 1.270] | 1.264 [1.239, 1.278] | yes | Expanse |
| set | C2 writer | 1 | 8 | 1.181 [1.163, 1.200] | 1.180 [1.163, 1.193] | yes | Expanse |
| set | C2 reader | 2 | 8 | 1.270 [1.265, 1.284] | 1.266 [1.241, 1.288] | yes | Expanse |
| set | C2 writer | 2 | 8 | 1.190 [1.160, 1.214] | 1.191 [1.133, 1.304] | yes | Expanse |
| set | C2 reader | 4 | 8 | 1.242 [1.224, 1.255] | 1.244 [1.220, 1.260] | yes | Expanse |
| set | C2 writer | 4 | 8 | 1.167 [1.143, 1.193] | 1.152 [1.130, 1.174] | yes | Expanse |
| set | C2 reader | 8 | 8 | 1.200 [1.158, 1.236] | 1.213 [1.175, 1.239] | yes | Expanse |
| set | C2 writer | 8 | 8 | 1.360 [1.300, 1.445] | 1.294 [1.247, 1.351] | yes | Expanse |
| map | C1 writer | 1 | 0 | 1.326 [1.274, 1.393] | 1.324 [1.271, 1.391] | yes | Expanse |
| map | C1 writer | 2 | 0 | 1.216 [1.167, 1.270] | 1.220 [1.175, 1.270] | yes | Expanse |
| map | C1 writer | 4 | 0 | 1.114 [1.062, 1.176] | 1.138 [1.089, 1.195] | yes | Expanse |
| map | C1 writer | 8 | 0 | 1.119 [1.056, 1.209] | 1.131 [1.060, 1.232] | yes | Expanse |
| map | C1 writer | 16 | 0 | 0.989 [0.911, 1.061] | 0.996 [0.908, 1.096] | yes | `BOUNDARY_RESULT` |
| map | C2 reader | 0 | 8 | 1.525 [1.480, 1.590] | 1.523 [1.476, 1.592] | yes | Expanse |
| map | C2 reader | 1 | 8 | 1.818 [1.770, 1.863] | 1.804 [1.759, 1.844] | yes | Expanse |
| map | C2 writer | 1 | 8 | 1.380 [1.286, 1.528] | 1.310 [1.262, 1.408] | yes | Expanse |
| map | C2 reader | 2 | 8 | 1.806 [1.765, 1.847] | 1.806 [1.766, 1.849] | yes | Expanse |
| map | C2 writer | 2 | 8 | 1.188 [1.155, 1.222] | 1.209 [1.172, 1.246] | yes | Expanse |
| map | C2 reader | 4 | 8 | 1.871 [1.819, 1.938] | 1.860 [1.797, 1.927] | yes | Expanse |
| map | C2 writer | 4 | 8 | 1.154 [1.113, 1.198] | 1.132 [1.084, 1.184] | yes | Expanse |
| map | C2 reader | 8 | 8 | 2.094 [2.008, 2.173] | 2.076 [1.993, 2.166] | yes | Expanse |
| map | C2 writer | 8 | 8 | 1.095 [1.037, 1.155] | 1.086 [1.032, 1.146] | yes | Expanse |

**None of the 28 ratio cells moved past its own interval, and the two runs
agree on every verdict.** The concurrent memory cells are byte-identical
between the runs, which is the control: a deterministic census taken by the
same code on the same host reproduces exactly, so the wall-clock spread is not
the instrument reading differently.

Per `docs/BENCHMARKING.md` rule 18 the claim ceiling on a concurrent cell is
the union of its two runs' intervals, and a citation of a cell outside this
suite states a direction and a range. The `masstree_comparison` arm's pair at
the same commit is in its README §7.

### 7.7 Against the pair previously published at `6f8d6ba5` (AGENTS.md §8.7)

| Arm | cell | W | R | previously published at `6f8d6ba5` (run 1; run 2) | `929574b5` run 1 | `929574b5` run 2 | Expanse M/s, previously → now | ROWEX M/s, previously → now | both new intervals clear of both earlier ones | verdict, previously → now |
|---|---|--:|--:|---|---|---|---|---|---|---|
| set | C1 writer | 1 | 0 | previously 1.382 [1.367, 1.398]; 1.386 [1.366, 1.402] | 1.392 [1.363, 1.407] | 1.385 [1.360, 1.400] | previously 7.36–7.38 → 7.40–7.41 | previously 5.31–5.33 → 5.28–5.33 | no | previously Expanse → Expanse |
| set | C1 writer | 2 | 0 | previously 0.981 [0.972, 0.995]; 0.984 [0.974, 1.011] | 1.315 [1.280, 1.339] | 1.328 [1.295, 1.347] | previously 8.58–8.64 → 11.80–11.83 | previously 8.75–8.81 → 8.83–8.86 | **up** | previously runs disagree (ROWEX / `BOUNDARY_RESULT`) → Expanse |
| set | C1 writer | 4 | 0 | previously 0.660 [0.651, 0.672]; 0.667 [0.660, 0.677] | 1.325 [1.270, 1.356] | 1.312 [1.274, 1.338] | previously 9.94–9.97 → 20.14–20.21 | previously 15.14–15.29 → 15.04–15.09 | **up** | previously ROWEX → Expanse |
| set | C1 writer | 8 | 0 | previously 0.546 [0.531, 0.560]; 0.560 [0.545, 0.579] | 1.424 [1.368, 1.485] | 1.447 [1.389, 1.506] | previously 13.47–13.50 → 35.14–35.23 | previously 24.78–24.97 → 25.10–25.16 | **up** | previously ROWEX → Expanse |
| set | C1 writer | 16 | 0 | previously 0.456 [0.444, 0.483]; 0.448 [0.439, 0.458] | 1.425 [1.336, 1.505] | 1.423 [1.327, 1.541] | previously 14.81–14.84 → 43.30–49.07 | previously 33.24–33.50 → 32.55–33.61 | **up** | previously ROWEX → Expanse |
| set | C2 reader | 0 | 8 | previously 1.194 [1.174, 1.249]; 1.172 [1.131, 1.199] | 1.173 [1.144, 1.222] | 1.173 [1.169, 1.177] | previously 148.97–149.48 → 148.90–149.16 | previously 126.79–127.05 → 127.04–127.30 | no | previously Expanse → Expanse |
| set | C2 reader | 1 | 8 | previously 1.231 [1.209, 1.243]; 1.243 [1.219, 1.254] | 1.262 [1.240, 1.270] | 1.264 [1.239, 1.278] | previously 136.08–136.67 → 138.78–139.06 | previously 109.53–109.69 → 108.90–109.40 | no | previously Expanse → Expanse |
| set | C2 writer | 1 | 8 | previously 1.187 [1.148, 1.324]; 1.145 [1.085, 1.243] | 1.181 [1.163, 1.200] | 1.180 [1.163, 1.193] | previously 3.94 → 4.02–4.03 | previously 3.42–3.43 → 3.40–3.44 | no | previously Expanse → Expanse |
| set | C2 reader | 2 | 8 | previously 1.214 [1.205, 1.231]; 1.227 [1.216, 1.241] | 1.270 [1.265, 1.284] | 1.266 [1.241, 1.288] | previously 124.14–124.87 → 129.97–130.65 | previously 102.74–103.16 → 102.84–103.10 | no | previously Expanse → Expanse |
| set | C2 writer | 2 | 8 | previously 0.934 [0.912, 0.960]; 0.926 [0.906, 0.944] | 1.190 [1.160, 1.214] | 1.191 [1.133, 1.304] | previously 5.89–5.96 → 7.53–7.63 | previously 6.21–6.40 → 6.20–6.24 | **up** | previously ROWEX → Expanse |
| set | C2 reader | 4 | 8 | previously 1.205 [1.185, 1.228]; 1.189 [1.168, 1.210] | 1.242 [1.224, 1.255] | 1.244 [1.220, 1.260] | previously 108.56–108.70 → 114.61–114.73 | previously 91.85–92.15 → 91.69–91.86 | no | previously Expanse → Expanse |
| set | C2 writer | 4 | 8 | previously 0.723 [0.710, 0.734]; 0.719 [0.702, 0.737] | 1.167 [1.143, 1.193] | 1.152 [1.130, 1.174] | previously 8.32–8.38 → 13.59–13.65 | previously 11.39–11.53 → 11.67–11.78 | **up** | previously ROWEX → Expanse |
| set | C2 reader | 8 | 8 | previously 1.143 [1.104, 1.172]; 1.153 [1.132, 1.173] | 1.200 [1.158, 1.236] | 1.213 [1.175, 1.239] | previously 80.58–81.56 → 85.45–85.79 | previously 70.16–70.57 → 69.62–70.12 | no | previously Expanse → Expanse |
| set | C2 writer | 8 | 8 | previously 0.589 [0.577, 0.613]; 0.586 [0.577, 0.596] | 1.360 [1.300, 1.445] | 1.294 [1.247, 1.351] | previously 11.61–11.63 → 25.12–25.28 | previously 19.80–19.83 → 19.28–19.41 | **up** | previously ROWEX → Expanse |
| map | C1 writer | 1 | 0 | previously 1.347 [1.296, 1.413]; 1.337 [1.283, 1.405] | 1.326 [1.274, 1.393] | 1.324 [1.271, 1.391] | previously 3.87–3.88 → 3.81–3.82 | previously 2.95 → 2.94–2.95 | no | previously Expanse → Expanse |
| map | C1 writer | 2 | 0 | previously 1.111 [1.067, 1.148]; 1.102 [1.056, 1.147] | 1.216 [1.167, 1.270] | 1.220 [1.175, 1.270] | previously 5.65–5.69 → 6.07–6.18 | previously 5.03–5.04 → 5.03–5.04 | **up** | previously Expanse → Expanse |
| map | C1 writer | 4 | 0 | previously 0.898 [0.874, 0.924]; 0.915 [0.892, 0.942] | 1.114 [1.062, 1.176] | 1.138 [1.089, 1.195] | previously 7.74–7.99 → 9.72–9.82 | previously 8.75–8.78 → 8.64–8.87 | **up** | previously ROWEX → Expanse |
| map | C1 writer | 8 | 0 | previously 0.715 [0.693, 0.733]; 0.726 [0.699, 0.747] | 1.119 [1.056, 1.209] | 1.131 [1.060, 1.232] | previously 10.71–10.94 → 15.94–16.00 | previously 14.54–15.04 → 14.70–14.94 | **up** | previously ROWEX → Expanse |
| map | C1 writer | 16 | 0 | previously 0.480 [0.468, 0.489]; 0.468 [0.455, 0.478] | 0.989 [0.911, 1.061] | 0.996 [0.908, 1.096] | previously 10.18–10.27 → 18.29–18.43 | previously 21.11–21.63 → 18.05–19.31 | **up** | previously ROWEX → `BOUNDARY_RESULT` |
| map | C2 reader | 0 | 8 | previously 1.522 [1.480, 1.580]; 1.486 [1.389, 1.543] | 1.525 [1.480, 1.590] | 1.523 [1.476, 1.592] | previously 104.69–104.84 → 105.46–105.79 | previously 70.34–70.40 → 70.73–70.88 | no | previously Expanse → Expanse |
| map | C2 reader | 1 | 8 | previously 1.769 [1.718, 1.824]; 1.781 [1.734, 1.830] | 1.818 [1.770, 1.863] | 1.804 [1.759, 1.844] | previously 97.32–97.88 → 98.29–99.29 | previously 55.14–55.38 → 55.14–55.48 | no | previously Expanse → Expanse |
| map | C2 writer | 1 | 8 | previously 1.460 [1.312, 1.625]; 1.243 [1.151, 1.403] | 1.380 [1.286, 1.528] | 1.310 [1.262, 1.408] | previously 2.73–2.84 → 2.79–2.85 | previously 2.22–2.24 → 2.13–2.17 | no | previously Expanse → Expanse |
| map | C2 reader | 2 | 8 | previously 1.817 [1.770, 1.887]; 1.816 [1.783, 1.850] | 1.806 [1.765, 1.847] | 1.806 [1.766, 1.849] | previously 92.96–93.18 → 93.74–94.07 | previously 51.47–51.75 → 52.28–52.54 | no | previously Expanse → Expanse |
| map | C2 writer | 2 | 8 | previously 1.095 [1.046, 1.154]; 1.081 [1.047, 1.116] | 1.188 [1.155, 1.222] | 1.209 [1.172, 1.246] | previously 4.12–4.13 → 4.57–4.59 | previously 3.78–3.83 → 3.79–3.83 | **up** | previously Expanse → Expanse |
| map | C2 reader | 4 | 8 | previously 1.865 [1.825, 1.906]; 1.841 [1.739, 1.899] | 1.871 [1.819, 1.938] | 1.860 [1.797, 1.927] | previously 81.11–82.21 → 83.03–83.07 | previously 44.30–44.39 → 44.63–44.71 | no | previously Expanse → Expanse |
| map | C2 writer | 4 | 8 | previously 0.923 [0.888, 0.956]; 0.901 [0.864, 0.935] | 1.154 [1.113, 1.198] | 1.132 [1.084, 1.184] | previously 6.23–6.33 → 7.78–7.83 | previously 6.71–6.88 → 6.71–6.89 | **up** | previously ROWEX → Expanse |
| map | C2 reader | 8 | 8 | previously 2.090 [2.022, 2.160]; 2.087 [2.014, 2.158] | 2.094 [2.008, 2.173] | 2.076 [1.993, 2.166] | previously 62.97–63.08 → 62.45–63.26 | previously 29.84–30.37 → 30.04–30.45 | no | previously Expanse → Expanse |
| map | C2 writer | 8 | 8 | previously 0.716 [0.690, 0.741]; 0.756 [0.727, 0.780] | 1.095 [1.037, 1.155] | 1.086 [1.032, 1.146] | previously 8.46–8.79 → 12.62–12.70 | previously 11.54–11.60 → 11.53–11.95 | **up** | previously ROWEX → Expanse |

**All 14 writer cells at W ≥ 2 moved up in both new runs, each new interval
clear of both earlier ones; none of the 10 reader cells and none of the 4
single-writer cells did.**

The earlier pair's 14 writer verdicts at W ≥ 2 were ROWEX's in 11 cells,
Expanse's in two (the map arm at W = 2, alone and under readers) and
direction-only in one; all 14 are Expanse's now except the map arm at sixteen
writers, which claims no winner. Every reader point estimate under writer load
is at or above both earlier ones on the set arm, but no reader cell has both
new intervals clear of both earlier ones, so no reader level is claimed to have
moved (`docs/BENCHMARKING.md` rule 18). The ratios, not the per-arm levels, are
what this table tests; the levels carry no interval. What moved the writer
cells is **not isolated** by this suite (see the correction at the top of this
section).

### 7.8 The per-core pin `0,2,4,6,8,10,12,14` (8 CPUs, one per physical P-core), both runs

| Arm | cell | W | R | threads | ROWEX M/s, run 1; run 2 | Expanse M/s, run 1; run 2 | run 1 | run 2 | intervals overlap | verdict | placement |
|---|---|--:|--:|--:|---|---|---|---|---|---|---|
| set | C1 writer | 1 | 0 | 1 | 5.34; 5.34 | 7.41; 7.40 | 1.380 [1.355, 1.395] | 1.380 [1.354, 1.394] | yes | Expanse | one CPU per thread |
| set | C1 writer | 2 | 0 | 2 | 8.78; 8.85 | 11.52; 11.80 | 1.293 [1.238, 1.328] | 1.329 [1.312, 1.351] | yes | Expanse | one CPU per thread |
| set | C1 writer | 4 | 0 | 4 | 15.14; 15.05 | 19.85; 20.14 | 1.301 [1.267, 1.325] | 1.307 [1.263, 1.335] | yes | Expanse | one CPU per thread |
| set | C1 writer | 8 | 0 | 8 | 25.07; 25.46 | 34.65; 37.89 | 1.423 [1.381, 1.483] | 1.449 [1.373, 1.488] | yes | Expanse | one CPU per thread |
| set | C1 writer | 16 | 0 | 16 | 6.46; 6.46 | 5.82; 6.27 | 0.963 [0.811, 1.170] | 1.250 [0.949, 2.112] | yes | `BOUNDARY_RESULT` | **oversubscribed** — 16 threads on 8 CPUs; not comparable across pins |
| set | C2 reader | 0 | 8 | 8 | 126.59; 126.16 | 148.79; 149.06 | 1.171 [1.056, 1.287] | 1.211 [1.101, 1.333] | yes | Expanse | one CPU per thread |
| set | C2 reader | 1 | 8 | 9 | 94.22; 94.58 | 125.97; 125.77 | 1.323 [1.290, 1.342] | 1.333 [1.320, 1.357] | yes | Expanse | **oversubscribed** — 9 threads on 8 CPUs; not comparable across pins |
| set | C2 writer | 1 | 8 | 9 | 3.38; 3.40 | 6.02; 6.02 | 1.769 [1.664, 1.821] | 1.776 [1.752, 1.799] | yes | Expanse | **oversubscribed** — 9 threads on 8 CPUs; not comparable across pins |
| set | C2 reader | 2 | 8 | 10 | 88.10; 92.20 | 114.32; 116.92 | 1.260 [1.205, 1.319] | 1.289 [1.252, 1.348] | yes | Expanse | **oversubscribed** — 10 threads on 8 CPUs; not comparable across pins |
| set | C2 writer | 2 | 8 | 10 | 3.20; 2.79 | 7.30; 5.89 | 2.549 [2.139, 3.041] | 2.104 [1.810, 2.369] | yes | Expanse | **oversubscribed** — 10 threads on 8 CPUs; not comparable across pins |
| set | C2 reader | 4 | 8 | 12 | 80.87; 80.58 | 93.14; 89.95 | 1.161 [1.118, 1.192] | 1.123 [1.088, 1.166] | yes | Expanse | **oversubscribed** — 12 threads on 8 CPUs; not comparable across pins |
| set | C2 writer | 4 | 8 | 12 | 3.05; 3.06 | 7.35; 8.33 | 2.462 [2.222, 2.751] | 2.943 [2.487, 3.487] | yes | Expanse | **oversubscribed** — 12 threads on 8 CPUs; not comparable across pins |
| set | C2 reader | 8 | 8 | 16 | 65.22; 65.32 | 66.34; 62.80 | 0.998 [0.938, 1.060] | 0.963 [0.901, 1.019] | yes | `BOUNDARY_RESULT` | **oversubscribed** — 16 threads on 8 CPUs; not comparable across pins |
| set | C2 writer | 8 | 8 | 16 | 3.19; 3.24 | 6.89; 6.13 | 2.386 [2.056, 2.926] | 2.132 [1.833, 2.471] | yes | Expanse | **oversubscribed** — 16 threads on 8 CPUs; not comparable across pins |
| map | C1 writer | 1 | 0 | 1 | 2.95; 2.95 | 3.82; 3.82 | 1.325 [1.273, 1.391] | 1.325 [1.273, 1.389] | yes | Expanse | one CPU per thread |
| map | C1 writer | 2 | 0 | 2 | 5.03; 5.02 | 6.36; 6.20 | 1.232 [1.174, 1.284] | 1.232 [1.184, 1.281] | yes | Expanse | one CPU per thread |
| map | C1 writer | 4 | 0 | 4 | 8.82; 8.80 | 10.07; 10.29 | 1.150 [1.099, 1.206] | 1.166 [1.119, 1.219] | yes | Expanse | one CPU per thread |
| map | C1 writer | 8 | 0 | 8 | 14.97; 15.10 | 16.37; 17.46 | 1.121 [1.059, 1.212] | 1.137 [1.071, 1.216] | yes | Expanse | one CPU per thread |
| map | C1 writer | 16 | 0 | 16 | 5.65; 5.84 | 2.29; 2.52 | 0.457 [0.395, 0.554] | 0.474 [0.410, 0.566] | yes | ROWEX | **oversubscribed** — 16 threads on 8 CPUs; not comparable across pins |
| map | C2 reader | 0 | 8 | 8 | 71.10; 68.23 | 104.27; 103.64 | 1.514 [1.406, 1.617] | 1.553 [1.452, 1.654] | yes | Expanse | one CPU per thread |
| map | C2 reader | 1 | 8 | 9 | 50.43; 51.51 | 93.84; 88.53 | 1.821 [1.766, 1.864] | 1.744 [1.684, 1.797] | yes | Expanse | **oversubscribed** — 9 threads on 8 CPUs; not comparable across pins |
| map | C2 writer | 1 | 8 | 9 | 1.91; 1.92 | 4.25; 3.88 | 2.166 [1.972, 2.455] | 2.404 [2.110, 2.859] | yes | Expanse | **oversubscribed** — 9 threads on 8 CPUs; not comparable across pins |
| map | C2 reader | 2 | 8 | 10 | 49.40; 48.67 | 79.70; 82.15 | 1.605 [1.558, 1.663] | 1.679 [1.637, 1.719] | yes | Expanse | **oversubscribed** — 10 threads on 8 CPUs; not comparable across pins |
| map | C2 writer | 2 | 8 | 10 | 1.47; 1.52 | 4.53; 3.45 | 3.040 [2.631, 3.533] | 2.405 [2.233, 2.614] | **no** | Expanse | **oversubscribed** — 10 threads on 8 CPUs; not comparable across pins |
| map | C2 reader | 4 | 8 | 12 | 43.63; 43.68 | 67.29; 68.31 | 1.520 [1.473, 1.565] | 1.556 [1.509, 1.607] | yes | Expanse | **oversubscribed** — 12 threads on 8 CPUs; not comparable across pins |
| map | C2 writer | 4 | 8 | 12 | 2.07; 2.02 | 3.88; 3.73 | 1.911 [1.727, 2.105] | 1.781 [1.634, 1.947] | yes | Expanse | **oversubscribed** — 12 threads on 8 CPUs; not comparable across pins |
| map | C2 reader | 8 | 8 | 16 | 36.59; 36.64 | 50.50; 52.36 | 1.435 [1.368, 1.520] | 1.431 [1.373, 1.501] | yes | Expanse | **oversubscribed** — 16 threads on 8 CPUs; not comparable across pins |
| map | C2 writer | 8 | 8 | 16 | 2.46; 2.43 | 2.98; 2.91 | 1.123 [1.023, 1.220] | 1.162 [1.056, 1.265] | yes | Expanse | **oversubscribed** — 16 threads on 8 CPUs; not comparable across pins |

**The per-core pin oversubscribes every cell with more than eight threads.**
It has eight CPUs, so C1 at sixteen writers and every C2 cell with a writer —
its eight readers already fill the pin — run more threads than CPUs: 18 of the
28 rows. Those rows have more runnable threads than CPUs — the map arm at sixteen
writers inserts at 2.29–2.52 M/s here *(workload:
`hot_rowex_map_64bit`; different experiment from the `0-15` row of the same
name)*, and they are printed so the artifact is whole, not so they can be set
beside §7.1 and §7.2. The ten rows with one CPU per thread — C1 at W ≤ 8 and
the two reader-only cells — carry the same verdict as under `0-15`, Expanse's
in every one in both runs. No level is compared across the two pins (AGENTS.md
§8.20.5 step 0).

### 7.9 Round-order split: a side's median over the rounds it was timed first, and second

| commit | pin | Arm | cell | W | R | threads ÷ CPUs | side | run | median M/s | timed first | timed second | gap ÷ median | cell interval ÷ ratio | min–max | beyond the interval |
|---|---|---|---|--:|--:|---|---|--:|---:|---:|---:|---:|---:|---|---|
| `6f8d6ba5` | `0-15` | set | C1 writer | 8 | 0 | 8 ÷ 16 | ROWEX | 1 | 24.97 | 25.35 | 24.20 | 4.6% | 5.3% | 21.83–25.86 | no |
| `6f8d6ba5` | `0-15` | set | C1 writer | 8 | 0 | 8 ÷ 16 | ROWEX | 2 | 24.78 | 25.09 | 22.67 | 9.8% | 6.0% | 21.70–25.42 | **yes** |
| `6f8d6ba5` | `0-15` | set | C2 writer | 2 | 8 | 10 ÷ 16 | ROWEX | 1 | 6.40 | 6.17 | 6.44 | 4.2% | 5.2% | 5.84–6.59 | no |
| `6f8d6ba5` | `0-15` | set | C2 writer | 2 | 8 | 10 ÷ 16 | ROWEX | 2 | 6.21 | 6.18 | 6.44 | 4.2% | 4.0% | 5.99–6.64 | **yes** |
| `6f8d6ba5` | `0-15` | map | C1 writer | 1 | 0 | 1 ÷ 16 | Expanse | 1 | 3.88 | 3.91 | 3.79 | 3.2% | 8.7% | 3.58–4.65 | no |
| `6f8d6ba5` | `0-15` | map | C1 writer | 1 | 0 | 1 ÷ 16 | Expanse | 2 | 3.87 | 3.90 | 3.78 | 3.1% | 9.1% | 3.56–4.66 | no |
| `6f8d6ba5` | `0-15` | map | C1 writer | 1 | 0 | 1 ÷ 16 | ROWEX | 1 | 2.95 | 2.95 | 2.91 | 1.3% | 8.7% | 2.88–3.22 | no |
| `6f8d6ba5` | `0-15` | map | C1 writer | 1 | 0 | 1 ÷ 16 | ROWEX | 2 | 2.95 | 2.95 | 2.92 | 1.2% | 9.1% | 2.90–3.22 | no |
| `6f8d6ba5` | `0-15` | map | C1 writer | 2 | 0 | 2 ÷ 16 | Expanse | 1 | 5.65 | 5.88 | 5.47 | 7.3% | 7.3% | 4.89–6.34 | **yes** |
| `6f8d6ba5` | `0-15` | map | C1 writer | 2 | 0 | 2 ÷ 16 | Expanse | 2 | 5.69 | 5.82 | 5.17 | 11.5% | 8.2% | 4.99–6.41 | **yes** |
| `929574b5` | `0-15` | set | C1 writer | 8 | 0 | 8 ÷ 16 | ROWEX | 1 | 25.10 | 25.65 | 24.30 | 5.4% | 8.2% | 22.43–25.78 | no |
| `929574b5` | `0-15` | set | C1 writer | 8 | 0 | 8 ÷ 16 | ROWEX | 2 | 25.16 | 25.61 | 23.56 | 8.1% | 8.0% | 21.90–25.79 | **yes** |
| `929574b5` | `0-15` | set | C1 writer | 16 | 0 | 16 ÷ 16 | Expanse | 1 | 49.07 | 51.77 | 44.49 | 14.8% | 11.9% | 36.76–52.56 | **yes** |
| `929574b5` | `0-15` | set | C1 writer | 16 | 0 | 16 ÷ 16 | Expanse | 2 | 43.30 | 43.30 | 44.77 | 3.4% | 15.0% | 36.57–53.22 | no |
| `929574b5` | `0-15` | map | C1 writer | 1 | 0 | 1 ÷ 16 | Expanse | 1 | 3.82 | 4.11 | 3.72 | 10.1% | 9.0% | 3.57–4.64 | **yes** |
| `929574b5` | `0-15` | map | C1 writer | 1 | 0 | 1 ÷ 16 | Expanse | 2 | 3.81 | 3.96 | 3.72 | 6.5% | 9.0% | 3.57–4.63 | no |
| `929574b5` | `0-15` | map | C1 writer | 1 | 0 | 1 ÷ 16 | ROWEX | 1 | 2.95 | 2.96 | 2.90 | 1.7% | 9.0% | 2.78–3.23 | no |
| `929574b5` | `0-15` | map | C1 writer | 1 | 0 | 1 ÷ 16 | ROWEX | 2 | 2.94 | 2.95 | 2.90 | 1.7% | 9.0% | 2.85–3.22 | no |
| `929574b5` | `0-15` | map | C1 writer | 2 | 0 | 2 ÷ 16 | Expanse | 1 | 6.07 | 6.33 | 5.89 | 7.3% | 8.4% | 5.48–7.15 | no |
| `929574b5` | `0-15` | map | C1 writer | 2 | 0 | 2 ÷ 16 | Expanse | 2 | 6.18 | 6.33 | 5.82 | 8.2% | 7.8% | 5.61–7.16 | **yes** |
| `929574b5` | `0-15` | map | C1 writer | 16 | 0 | 16 ÷ 16 | ROWEX | 1 | 18.05 | 19.87 | 16.83 | 16.9% | 15.1% | 15.77–24.21 | **yes** |
| `929574b5` | `0-15` | map | C1 writer | 16 | 0 | 16 ÷ 16 | ROWEX | 2 | 19.31 | 20.84 | 15.87 | 25.8% | 18.9% | 14.91–24.51 | **yes** |
| `929574b5` | `0-15` | map | C2 reader | 1 | 8 | 9 ÷ 16 | Expanse | 1 | 98.29 | 105.50 | 98.18 | 7.5% | 5.1% | 94.38–106.25 | **yes** |
| `929574b5` | `0-15` | map | C2 reader | 1 | 8 | 9 ÷ 16 | Expanse | 2 | 99.29 | 98.71 | 103.42 | 4.7% | 4.7% | 94.87–106.90 | **yes** |
| `929574b5` | `0-15` | map | C2 writer | 2 | 8 | 10 ÷ 16 | ROWEX | 1 | 3.83 | 3.89 | 3.68 | 5.5% | 5.6% | 3.55–4.06 | no |
| `929574b5` | `0-15` | map | C2 writer | 2 | 8 | 10 ÷ 16 | ROWEX | 2 | 3.79 | 3.92 | 3.65 | 7.2% | 6.1% | 3.48–4.02 | **yes** |
| `929574b5` | `0,2,4,6,8,10,12,14` | set | C2 writer | 2 | 8 | 10 ÷ 8 | Expanse | 1 | 7.30 | 6.72 | 9.72 | 41.1% | 35.4% | 4.39–12.33 | **yes** |
| `929574b5` | `0,2,4,6,8,10,12,14` | set | C2 writer | 2 | 8 | 10 ÷ 8 | Expanse | 2 | 5.89 | 6.26 | 5.68 | 9.8% | 26.6% | 4.95–8.34 | no |
| `929574b5` | `0,2,4,6,8,10,12,14` | set | C2 writer | 8 | 8 | 16 ÷ 8 | Expanse | 1 | 6.89 | 7.96 | 6.14 | 26.6% | 36.5% | 4.46–14.91 | no |
| `929574b5` | `0,2,4,6,8,10,12,14` | set | C2 writer | 8 | 8 | 16 ÷ 8 | Expanse | 2 | 6.13 | 7.41 | 5.58 | 30.0% | 29.9% | 4.54–10.55 | **yes** |
| `929574b5` | `0,2,4,6,8,10,12,14` | map | C1 writer | 1 | 0 | 1 ÷ 8 | Expanse | 1 | 3.82 | 4.12 | 3.73 | 10.3% | 8.9% | 3.57–4.65 | **yes** |
| `929574b5` | `0,2,4,6,8,10,12,14` | map | C1 writer | 1 | 0 | 1 ÷ 8 | Expanse | 2 | 3.82 | 4.12 | 3.73 | 10.2% | 8.7% | 3.58–4.64 | **yes** |
| `929574b5` | `0,2,4,6,8,10,12,14` | map | C1 writer | 1 | 0 | 1 ÷ 8 | ROWEX | 1 | 2.95 | 2.95 | 2.90 | 1.6% | 8.9% | 2.88–3.23 | no |
| `929574b5` | `0,2,4,6,8,10,12,14` | map | C1 writer | 1 | 0 | 1 ÷ 8 | ROWEX | 2 | 2.95 | 2.95 | 2.91 | 1.6% | 8.7% | 2.88–3.21 | no |
| `929574b5` | `0,2,4,6,8,10,12,14` | map | C2 reader | 1 | 8 | 9 ÷ 8 | Expanse | 1 | 93.84 | 93.84 | 91.96 | 2.0% | 5.4% | 82.81–95.08 | no |
| `929574b5` | `0,2,4,6,8,10,12,14` | map | C2 reader | 1 | 8 | 9 ÷ 8 | Expanse | 2 | 88.53 | 93.87 | 87.23 | 7.5% | 6.4% | 83.49–95.00 | **yes** |

**A harness limitation.** Both arms run in every round and the harness
alternates which is timed first by round parity: ROWEX on even rounds, Expanse
on odd (`hot_concurrent.rs`, `rowex_first = round % 2 == 0`). A published
median pools the two positions. The table splits each side of each cell by
position and lists every side whose two position medians differ by more than
the cell's own BCa interval is wide, both relative to their centre
(`scripts/round_order.py`), in at least one run of a pair; the map arm's single
writer is listed unconditionally.

- **Two sides are beyond the interval in both runs of a pair, in the same
  direction, at `929574b5`:** ROWEX's sixteen-writer map cell under `0-15`
  (19.87–20.84 M inserts/s timed first, 15.87–16.83 second), and Expanse's
  single-writer map cell under the per-core pin (4.12 first, 3.73 second, in
  both runs; under `0-15` it is 4.11 and 3.72 in run 1 and 3.96 and 3.72 in
  run 2, beyond the interval in run 1 only). At `6f8d6ba5` one side was:
  Expanse's two-writer map cell. One more side at `929574b5` is beyond the
  interval in both `0-15` runs with the direction reversed between them, the
  map arm's readers under one writer.
- **What the split qualifies is a level.** A ratio interval is taken over
  rounds of both positions, so it already spans the split; a quoted level does
  not — the single-writer map level of 3.82 M inserts/s is the median of a
  cell whose two positions sit about 10% apart.
- **The cause is unmeasured** and none is named: no counter was taken by
  round, and state carried from one arm's round into the next is a hypothesis
  this design cannot test (§8.9). Position and round parity are one variable
  in these artifacts.
- **Follow-up, not done here:** the harness emits which arm went first
  (`"first"` in each throughput row) and `scripts/run_all.py` drops it when it
  builds `rounds_raw`; keeping it, and printing per-position medians beside
  every pooled median, would make the split part of the artifact rather than a
  reconstruction from round numbers. The harness and runner are unchanged in
  this re-measurement, so its cells stay comparable with the pair they replace.

---

## 8. Reproducing

Requires an x86-64 host with AVX2 and BMI2.

```bash
git submodule update --init --depth 1 third_party/hot
docs/benchmarks/hot_comparison/run.sh                    # integer arms, full sweep -> results/
docs/benchmarks/hot_comparison/run.sh --quick            # reduced, -> gitignored results/quick/
docs/benchmarks/hot_comparison/run.sh strings            # string arms (#693) -> results/baseline_string_*.json
docs/benchmarks/hot_comparison/run.sh strings --quick    # reduced, -> gitignored results/quick/
python3 docs/benchmarks/hot_comparison/scripts/generate_charts.py   # every chart, from results/
python3 docs/benchmarks/hot_comparison/scripts/string_tables.py     # the §6 tables, from results/
docs/benchmarks/hot_comparison/run.sh            # full sweep -> results/
docs/benchmarks/hot_comparison/run.sh --quick    # reduced, -> gitignored results/quick/

# The concurrent arm (#692, METHODOLOGY.md §11) additionally needs HOT's
# nested TBB submodule; libtbb is built from it into the cargo build dir.
git -C third_party/hot submodule update --init --depth 1 third-party/tbb
docs/benchmarks/hot_comparison/run.sh --only-concurrent          # -> results/baseline_concurrent.json
docs/benchmarks/hot_comparison/run.sh --only-concurrent --quick  # -> results/quick/
python3 docs/benchmarks/hot_comparison/scripts/concurrent_tables.py  # §7.1, §7.2, §7.6 rows and figures, from results/
python3 docs/benchmarks/hot_comparison/scripts/integer_tables.py     # §2–§4 tables and §7.3, from results/
```

The runner takes the host-wide benchmark lock, pins to performance cores, drives
every cell in its own process — HOT's node pool is a process-global `static` and
a warm pool undercounts by up to 3.3× (§9.2) — and snapshots load average at
start, between pillars and at the end. The string runner additionally executes
`hot_string_validate` first and records nothing if it fails (§10.8).
