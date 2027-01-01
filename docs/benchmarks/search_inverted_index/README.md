# Search / Inverted-Index Benchmark: ExpanseSet vs Roaring

Reproducible suite comparing **`ExpanseSet`** (Judy1 — an expanse-partitioned
digital trie with SIMD/SWAR bitmap leaves) against **Roaring bitmaps**
(`roaring` 0.10, `RoaringTreemap`, 64-bit) on the operations that dominate a
search-engine inverted index: Boolean posting-list algebra, WAND dynamic
skip-scan, and memory footprint.

> **Read [`METHODOLOGY.md`](METHODOLOGY.md) first — especially Step 0.** The
> Boolean pillar now reports **two Expanse arms** side by side:
>
> - **composed** — the original path this suite measured (#337): AND/OR/AND-NOT
>   built from the set's navigation primitives (merge, leapfrog, `contains`),
>   per element. This is what `ExpanseSet` forced on a posting-list backend
>   *before* it had a set-algebra kernel, and it loses every cell to Roaring by
>   4×–1413×.
> - **native** — the structural set-algebra kernel added in **#339**
>   (`ExpanseSet::intersection_len` / `union_len` / `difference_len`): descend
>   both tries in lockstep, skip whole absent subtrees, count full expanses from
>   `pop0` in O(1), and `AND` bitmap leaves word-parallel with `popcnt`.
>
> The native kernel closes the composed gap from up to **1413×** to **≤ 3.84×**
> on every symmetric cell, **beats** Roaring on the small-N and all zipfian
> large-N symmetric cells and on the dense/zipfian skewed-size AND, and still
> loses the **sparse skewed** cells (17×–24×), where Roaring's flat tiny-array
> container beats pointer-chasing a sparse trie. Every cell — wins and losses —
> is published below.
>
> **#348 adds a third, materializing arm.** The cardinality cells above build
> no result set. #348 adds direct-emission materialization: `ExpanseSet::intersection`
> etc. emit the result tree from the lockstep walk — bitmap leaves combined
> word-parallel, full expanses resolved structurally, branches assembled
> bottom-up — instead of re-inserting each key. The Boolean harness now measures
> materialization in three arms — **v2** (direct emission), **v1** (the pre-#348
> ordered-merge + per-key `insert`), and **roaring** (`&`/`|`/`-` returning a
> bitmap) — alongside the unchanged cardinality cells. **v2 is 7×–225× faster
> than v1 at N=10⁷** (floor 3.2× across the full 10⁴–10⁷ sweep, zipfian AND at
> 10⁴); it loses to roaring on the dense/clustered/sparse symmetric cells
> (1.4×–11.7×) for the same reason the cardinality pillar does — a 256-key bitmap
> leaf vs roaring's 65,536-key container — and the pre-registered targets (§2)
> are **not** met; every cell is published in §Pillar 1. The cardinality cells
> are unchanged from #339 (this pillar's kernel did not change). A prefetch +
> SIMD `BranchU` step was tried and **dropped** — a controlled +61 % dense
> regression; see §2 and `ALGORITHMS.md` §3.4. The materialization figures
> were measured under a harness that kept every result set allocated; see the
> harness disclosure under the materialization table.

---

## 1. Architectural feature matrix

| Capability / property | `roaring::RoaringTreemap` | `expanse::ExpanseSet` |
| :--- | :--- | :--- |
| **Underlying structure** | 32-bit-keyed map of 2^16 containers (array / bitmap) | Expanse-partitioned digital trie, SIMD/SWAR bitmap leaves |
| **Native Boolean algebra** | ✅ `intersection_len` / `union_len` / `difference_len`, `&` `\|` `-` `^` | ✅ **native structural kernel** (#339) — `intersection_len` / `union_len` / `difference_len`, `&` `\|` `-` `^` (was composed from navigation primitives) |
| **Skip-scan / advance-to-target** | ✅ `iter().advance_to(n)` (stateful cursor) | ✅ `next_at_or_after(n)` (stateless O(depth) re-descent) **and `cursor().advance_to(n)` (stateful path-reuse cursor, #340)** |
| **Ordered iteration / range** | ✅ | ✅ `iter` / `range` |
| **Rank / select** | ✅ `rank` / `select` | ✅ `count_below` / `by_count` |
| **Run containers (dense RLE)** | ❌ not in `roaring-rs` 0.10 (CRoaring only; measured in Pillar 4 through `croaring`) | n/a — a whole 256-key block is one 16-byte `FullExpanse` edge, no node |
| **64-bit docIDs** | via `RoaringTreemap` (map of 32-bit bitmaps) | native |
| **Serialization** | ✅ portable format | ❌ none today (`mem_used` accounting only) |

---

## 2. Key findings

*(measured: reference host — Intel i9-12900F, 24 threads, 30 MiB L3, Ubuntu 22.04 / kernel 6.8. **Pillar 1 (Boolean)** re-measured at commit `9c0026c8` (#348) with the materialization arm, window 2026-08-26T14:03:19Z → 14:07:21Z, host idle (load 0.04 before → 0.98 after — a single thread; no concurrent bench process; host-wide lock held via `run.sh`; workload: `search_boolean`). Sanity gate: native cardinality at this commit reproduces #347 (`c129836d`) within the run-to-run band — dense 10⁷ AND 59.9 µs vs 56.5 µs (+6%), clustered 577 µs vs 572 µs (+1%), sparse 590 µs vs 502 µs (+17%), zipfian 2.23 ms (+0%) — #348 did not change this pillar's kernel. The sparse +17% was **run-to-run variance, not a regression**, and layout was ruled out by an interleaved same-window A/B (owner `348-ab`, 2026-08-26T14:35Z–14:51Z, A = `origin/main`, B = the algebra_build split): B reproduces A's native cardinality within ±1% on every cell — dense **1.001×**, sparse **1.010×**, clustered **0.996×**, zipfian **0.991×** (per-arm median of 3 interleaved rounds, both arms measuring sparse at ~525 µs, not 590 µs; the 6-hour gap between the sanity-gate run and #347 is the `docs/BENCHMARKING.md` rule-1 cross-run hazard). A prefetch + SIMD `BranchU` step measured at an earlier commit (`4d720b0c`) was a controlled +61% dense-cardinality regression and was dropped (§2.1, `ALGORITHMS.md` §3.4). **Pillar 2 (WAND)** was re-measured at commit `5bd7bdda` with the stateful `advance_to` cursor arm (#340) in the window 2026-08-26T09:28:47Z → 09:31:30Z, host idle (load 0.01 before → 1.01 after — a single thread; max load 1.03 across the run, no concurrent bench process; host-wide lock held). **Pillar 3 (memory)** is unchanged from the #337 baseline (commit `29f86ddc`, measured on the same host in the 08:05Z–08:07Z window, also idle) — the cursor does not touch footprint. Full non-quick suite via `run.sh`. The Boolean harness is `median_ns_per_op` (custom: 5 batches each grown to ≥ 60 ms), not criterion, identical to #337's config — the composed / native / roaring cells are same-methodology comparable. Deterministic instruction counts (`search_instructions`, iai-callgrind) require valgrind and run in the `instruction-counts` CI job, not on this host.)*

<!-- RESULTS:START -->

**Summary of who wins each pillar (measured, not projected):**

| Pillar | Winner | Margin | Notes |
|---|---|---|---|
| **1. Boolean AND / OR / AND-NOT** | **Mixed** (native kernel #339, materialization #348) | cardinality: **native ≤ 3.84× slower, wins 15/48**; materialization: **v2 7×–225× faster than v1 insert at N=10⁷; 1.4×–11.7× vs roaring** | #348 makes materialization structural — direct emission is **7×–225× faster than the pre-#348 per-key insert path at N=10⁷** (3.2× floor across the full sweep). Cardinality is unchanged from #339 (native within 3.84× of roaring, faster at small N and all zipfian large-N; skewed AND faster on dense/zipfian, loses sparse). Neither cardinality nor materialization reaches roaring on dense/clustered/sparse symmetric cells, and the **#348 vs-roaring targets are not met** — gap = the deferred L2 65,536-key bitmap leaf. A prefetch + SIMD `BranchU` step was **dropped** (+61% dense regression). |
| **2. WAND skip-scan** | **Mixed** (stateful cursor, #340) | stateless 2×–4× slower; **cursor 0.53×–1.64× vs Roaring** | The stateless `next_at_or_after` re-descends per call and loses every cell (the refuted Step-0 hypothesis). The #340 cursor reuses its descent path: it **beats or ties Roaring on all 6 dense cells and on clustered shallow/medium (down to 0.53× — 1.9× faster)**, is within 1.2× in 14/18 cells, and meets the near-skip target (dense 10^6 shallow **6.60 ns ≤ 8 ns**, faster than Roaring). Only the sparse deep-skip cells trail (1.40×–1.64×); sparse/10^6/deep at 1.64× is the sole cell past the 1.5× goal. |
| **3. Memory (bits/docID)** | **Mixed** | see below | Roaring wins most cells; **Expanse wins `shard` @ 10^5 (1.4× more compact)** and **ties dense/shard @ 10^6** (within ~4%). Small-N and sparse are Expanse losses. |

### Pillar 1 — Boolean posting-list algebra

![Boolean AND latency](results/bench_boolean_and.svg)

Cardinality is reported in two Expanse arms per cell: **composed** (the pre-#339
path — AND as adaptive iterator-merge/leapfrog, OR as iterator merge, AND-NOT as
a `contains` probe, all per-element) and **native** (the #339 structural kernel —
`intersection_len` and its `union_len`/`difference_len` derivations, descending
both tries in lockstep, skipping absent subtrees, counting full expanses from
`pop0` in O(1), and `AND`-ing bitmap leaves word-parallel with `popcnt`). The
native kernel turns a uniform 4×–1413× loss into a contest: **≤ 3.84× slower on
every symmetric cell, faster than Roaring on 15 of 48**, and faster on the
dense/zipfian skewed-size AND. It still loses the sparse cells, where Roaring's
flat containers beat a sparse trie's pointer-chasing. #348 adds a **materialization**
arm — the result *set* built, not just counted — measured in three ways (v2
direct emission, v1 insert, roaring bitmap) below.

**AND cardinality (symmetric, |A| = |B|)** — `composed` / `native` / `roaring`,
native-vs-Roaring ratio, and composed-vs-Roaring in the last column
*(measured: #348 run, commit `9c0026c8`; native cardinality reproduces #339
within the run-to-run band — see §2 sanity gate)*:

| Distribution | Size | Composed | Native | Roaring | Native vs Roaring | Composed vs Roaring |
|---|--:|--:|--:|--:|---|--:|
| dense | 10,000 | 9.39 µs | 0.25 µs | 0.52 µs | **2.07× faster** | 18× |
| dense | 100,000 | 90.40 µs | 1.09 µs | 1.02 µs | 1.07× slower | 89× |
| dense | 1,000,000 | 905.69 µs | 6.45 µs | 4.58 µs | 1.41× slower | 198× |
| dense | 10,000,000 | 9.07 ms | 59.94 µs | 38.82 µs | 1.54× slower | 234× |
| clustered | 10,000 | 17.57 µs | 0.39 µs | 0.52 µs | **1.32× faster** | 34× |
| clustered | 100,000 | 175.93 µs | 3.00 µs | 2.76 µs | 1.09× slower | 64× |
| clustered | 1,000,000 | 1.80 ms | 44.66 µs | 15.59 µs | 2.86× slower | 115× |
| clustered | 10,000,000 | 18.07 ms | 577.10 µs | 154.41 µs | 3.74× slower | 117× |
| sparse | 10,000 | 65.60 µs | 0.75 µs | 0.52 µs | 1.46× slower | 127× |
| sparse | 100,000 | 791.36 µs | 6.02 µs | 3.03 µs | 1.99× slower | 261× |
| sparse | 1,000,000 | 8.06 ms | 59.29 µs | 15.59 µs | 3.80× slower | 517× |
| sparse | 10,000,000 | 80.26 ms | 590.23 µs | 153.66 µs | 3.84× slower | 522× |
| zipfian | 10,000 | 13.86 µs | 1.74 µs | 3.86 µs | **2.22× faster** | 4× |
| zipfian | 100,000 | 288.32 µs | 15.78 µs | 5.60 µs | 2.82× slower | 51× |
| zipfian | 1,000,000 | 2.76 ms | 212.85 µs | 271.52 µs | **1.28× faster** | 10× |
| zipfian | 10,000,000 | 25.27 ms | 2.23 ms | 3.09 ms | **1.39× faster** | 8× |

**OR** and **AND-NOT** cardinality track AND (both derive from the same
`intersection_len` walk plus O(1) populations); native worst symmetric cell is
**3.84× slower** (sparse 10⁷), and native beats Roaring on **15 of 48** symmetric
cells (small-N across distributions and all large-N zipfian). Composed is the
largest loss (to **1413×**, AND-NOT dense 10⁷). All 54 cells are in
[`results/baseline_boolean.json`](results/baseline_boolean.json). *(Note per
AGENTS.md §8.7 / §8.10: `results/baseline_boolean.json` was measured at
`9c0026c8` before `expanse_or_count` adopted `ExpanseSet::iter_batched()` under
[#1871](https://github.com/orieg/expanse/issues/1871); wall-clock re-measurement
of the `composed` `OR` cardinality cells is deferred pending a reference-host
`search_boolean` run.)*

**Materialization (#348) — the result set built, at N=10⁷** — `v2` direct
emission / `v1` pre-#348 ordered-merge + `insert` / `roaring` bitmap:

![Boolean AND materialization latency](results/bench_boolean_and_materialize.svg)

| Distribution | Op | v2 direct | v1 insert | roaring | v1 / v2 | v2 vs roaring | v2 vs its card cell |
|---|---|--:|--:|--:|--:|---|--:|
| dense | and | 207.28 µs | 29.92 ms | 79.79 µs | **144×** | 2.60× slower | 3.5× |
| dense | or | 356.12 µs | 76.77 ms | 101.36 µs | **216×** | 3.51× slower | 6.0× |
| dense | andnot | 140.19 µs | 31.61 ms | 96.81 µs | **225×** | 1.45× slower | 2.4× |
| clustered | and | 1.83 ms | 36.77 ms | 257.91 µs | **20×** | 7.11× slower | 3.2× |
| clustered | or | 2.63 ms | 81.04 ms | 265.65 µs | **31×** | 9.90× slower | 4.5× |
| clustered | andnot | 2.12 ms | 46.60 ms | 262.73 µs | **22×** | 8.06× slower | 3.7× |
| sparse | and | 2.99 ms | 136.92 ms | 255.08 µs | **46×** | 11.72× slower | 5.1× |
| sparse | or | 2.94 ms | 141.36 ms | 253.33 µs | **48×** | 11.62× slower | 5.0× |
| sparse | andnot | 2.94 ms | 133.43 ms | 255.47 µs | **45×** | 11.53× slower | 5.0× |
| zipfian | and | 4.93 ms | 36.22 ms | 3.47 ms | **7×** | 1.42× slower | 2.2× |
| zipfian | or | 7.40 ms | 71.75 ms | 4.49 ms | **10×** | 1.65× slower | 3.3× |
| zipfian | andnot | 8.26 ms | 57.14 ms | 3.18 ms | **7×** | 2.60× slower | 3.7× |

Direct emission is **7×–225× faster than the pre-#348 per-key `insert` path** it
replaces at N=10⁷ (the table above); across the full 10⁴–10⁷ sweep the floor is
3.2× (zipfian AND at 10⁴) — that is the #348 deliverable. Against Roaring it is closest on
dense-AND-NOT (1.45×) and all zipfian (1.4×–2.6×), and loses the dense/clustered/
sparse cells (2.6×–11.7×) for the same reason the cardinality pillar does: an
Expanse bitmap leaf covers 256 keys where a Roaring container covers 65,536, so
each op pays orders of magnitude more edge decodes. **The pre-registered targets
(§2) are not met** — dense 2.6× (target ≤ 1.2×), clustered 7.1× (≤ 1.5×), worst
symmetric 11.7× (≤ 2×), v2/cardinality 2.2×–6.0× (≤ 2×). Closing them needs the
deferred level-2 65,536-key bitmap leaf, out of #348 scope (a new node form with
its own density-crossover design note).

> **⚠️ Harness methodology disclosure (materialization arms).** The
> materialization figures in this section, and the ones quoted from it above,
> were measured with a harness that `mem::forget`-ed each result set inside the
> timed loop. Every repetition therefore built its result in memory the process
> had never used, and every result of every arm stayed allocated until the
> process exited. On the reference host, whose kernel refuses allocations past a
> fixed commit limit rather than invoking the OOM killer, that retention aborted
> the suite during its symmetric cells with `memory allocation of N bytes
> failed`. The harness now times these arms with `median_ns_per_build`, which
> keeps one timed repetition's results in a vector reserved before the window and
> drops them after it, so teardown stays outside the window and later
> repetitions reuse freed memory. The change applies to every materializing arm
> (v2, v1, roaring, and the k-way arms), but how much of each arm's time was
> first-touch allocation differs between arms, so the materialization figures
> and ratios are retained here as measured under the old harness and are
> withheld pending re-run under the new one (#332). The cardinality and
> skewed-size cells build no result set and were timed by the unchanged
> `median_ns_per_op`.

**Skewed-size AND (|B| = |A|/1000)** — a tiny B intersected into a huge A; the
native kernel drives the recursion from B's few present children, so absent
A-subtrees are never walked. Faster than Roaring on dense/zipfian, loses only
`sparse` (scattered probes each cost a cache-missing descent):

| Distribution | \|A\| | \|B\| | Composed | Native | Roaring | Native vs Roaring |
|---|--:|--:|--:|--:|--:|---|
| dense | 1,000,000 | 1,000 | 29.72 µs | 0.07 µs | 0.29 µs | **3.97× faster** |
| zipfian | 266,218 | 733 | 41.87 µs | 4.22 µs | 21.66 µs | **5.14× faster** |
| sparse | 786,944 | 999 | 57.47 µs | 9.59 µs | 0.41 µs | 23.57× slower |
| dense | 10,000,000 | 10,000 | 261.66 µs | 0.23 µs | 0.74 µs | **3.23× faster** |
| zipfian | 2,415,102 | 6,491 | 352.45 µs | 38.65 µs | 221.58 µs | **5.73× faster** |
| sparse | 7,867,812 | 9,997 | 600.63 µs | 121.29 µs | 7.27 µs | 16.68× slower |

> **Verdict:** #348's win is materialization — direct emission is **7×–225×
> faster than the pre-#348 insert path at N=10⁷** (3.2× floor across the full
> sweep), making the materializing ops structural
> as #339 intended. `ExpanseSet` stays a viable posting-list Boolean backend
> (cardinality within 3.84× of Roaring on every symmetric cell, faster on 15/48
> and on the dense/zipfian skewed AND), but neither cardinality nor
> materialization reaches Roaring on the dense/clustered/sparse symmetric cells,
> and the #348 vs-Roaring targets are not met: the gap is the 256-key bitmap leaf
> vs Roaring's 65,536-key container, closable only by the deferred level-2 bitmap
> leaf. A prefetch + SIMD `BranchU` step was tried and **dropped** (controlled
> +61% dense-cardinality regression — see §2 and `ALGORITHMS.md` §3.4). A
> `croaring` run-container arm and the L2 bitmap leaf are future work.

### Pillar 2 — WAND dynamic skip-scan

![WAND skip-scan ns per skip](results/bench_wand_skipscan.svg)

Three arms now: the **stateless** `next_at_or_after` (re-descends from the root
every call), the **#340 cursor** `cursor().advance_to` (keeps its descent path,
re-descending only from the deepest ancestor whose expanse still covers the next
target — leaf-local for near skips), and Roaring's **`advance_to`** cursor. The
stateless and cursor arms answer the same "smallest docID `≥ target`" query per
target and their sinks are bit-identical (hard-asserted every run), so between
those two the difference is purely *how* the query is served. The roaring
cursor *consumes* the key it yields — a startup verification pass (#374)
hard-asserts every well-defined step of it against a consuming reference model;
see the §3 disclosure for the two shallow cells where that consuming semantics
diverges.

The Step-0 hypothesis — that a fixed-depth re-descent would beat the warm cursor
on deep skips — was **refuted for the stateless arm** (it loses every cell 2×–4×,
its cost notably *flat* at ~14 ns dense regardless of stride). #340 resolves it:
the stateful cursor **beats or ties Roaring across all six dense cells and on
clustered shallow/medium** (down to 3.27 ns on clustered shallow — **1.9× faster
than Roaring** and **6.7× faster than the stateless re-descent**), meets the
near-skip target (dense 10^6 shallow **6.60 ns ≤ 8 ns**), and stays within 1.2×
of Roaring in 14 of 18 cells. Where it still trails is the **sparse deep-skip**
regime — few long-range skips over uniform-random 64-bit docIDs, where
consecutive far targets rarely share an ancestor so the cursor pays near-full
re-descents while Roaring's outer map skips containers directly (sparse/10^6/deep
1.64×, the sole cell past the 1.5× goal; sparse/10^7/deep 1.40×). Published in
full below; every cell, including the losses.

ns per advance — **stateless / cursor #340 / Roaring** (lower is better); the
last column is cursor ÷ Roaring (< 1 = cursor faster):

| List dist | Size | Regime | skips | Stateless | Cursor #340 | Roaring | Cursor vs Roaring |
|---|--:|---|--:|--:|--:|--:|---|
| dense | 1,000,000 | shallow | 666,641 | 14.31 ns | **6.60 ns** | 7.01 ns | **0.94× (faster)** |
| dense | 1,000,000 | medium | 15,464 | 14.48 ns | **5.87 ns** | 8.44 ns | **0.70× (faster)** |
| dense | 1,000,000 | deep | 1,967 | 14.57 ns | 7.50 ns | 7.25 ns | 1.03× |
| dense | 10,000,000 | shallow | 6,666,150 | 14.23 ns | **6.67 ns** | 6.79 ns | **0.98× (faster)** |
| dense | 10,000,000 | medium | 155,499 | 14.20 ns | **6.07 ns** | 8.46 ns | **0.72× (faster)** |
| dense | 10,000,000 | deep | 2,047 | 14.52 ns | **8.05 ns** | 9.16 ns | **0.88× (faster)** |
| clustered | 1,000,000 | shallow | 1,333,713 | 21.94 ns | **3.27 ns** | 6.15 ns | **0.53× (1.9× faster)** |
| clustered | 1,000,000 | medium | 31,061 | 26.83 ns | **8.90 ns** | 10.24 ns | **0.87× (faster)** |
| clustered | 1,000,000 | deep | 1,969 | 32.33 ns | 15.13 ns | 12.60 ns | 1.20× |
| clustered | 10,000,000 | shallow | 13,332,173 | 20.85 ns | **3.30 ns** | 5.95 ns | **0.55× (1.8× faster)** |
| clustered | 10,000,000 | medium | 310,615 | 25.96 ns | **9.08 ns** | 10.46 ns | **0.87× (faster)** |
| clustered | 10,000,000 | deep | 2,005 | 33.99 ns | 17.60 ns | 16.04 ns | 1.10× |
| sparse | 1,000,000 | shallow | 1,333,794 | 15.24 ns | 6.83 ns | 6.29 ns | 1.09× |
| sparse | 1,000,000 | medium | 31,065 | 15.54 ns | 9.65 ns | 8.64 ns | 1.12× |
| sparse | 1,000,000 | deep | 1,969 | 16.59 ns | 12.45 ns | 7.59 ns | 1.64× |
| sparse | 10,000,000 | shallow | 13,332,249 | 17.47 ns | 6.84 ns | 6.08 ns | 1.13× |
| sparse | 10,000,000 | medium | 310,616 | 17.72 ns | 9.82 ns | 8.79 ns | 1.12× |
| sparse | 10,000,000 | deep | 2,005 | 18.28 ns | 13.98 ns | 10.01 ns | 1.40× |

Across the board the cursor is **1.3×–6.7× faster than the stateless
re-descent** it replaces. Deterministic retired-instruction counts for the same
skip-scan (`search_instructions`, iai-callgrind) are the noise-free cross-check;
they require valgrind and run in the `instruction-counts` CI job.

### Pillar 3 — Memory footprint (live-heap bits per docID)

![Memory bits per docID](results/bench_memory_bits.svg)

The one pillar with Expanse wins. Roaring is more compact at small populations
(the trie pays fixed branch overhead that Roaring's flat containers do not), but
**the gap closes sharply with N**: at 10^6 dense the two are within 4% (1.10 vs
1.06 bits/docID = 0.137 vs 0.132 B/docID; workload: `search_memory` — Expanse's figure lands inside the
0.07–0.36 B/docID range the issue cites), and Expanse is **more compact than
Roaring on `shard` at 10^5** because shared high-bit tenant prefixes collapse in
the trie while Roaring allocates a container per populated 2^16 block. The
engine's own `mem_used()` accounting (excluding allocator overhead) is roughly
half the tracked heap — e.g. 0.52 bits/docID on dense 10^6.

| Distribution | Size | Expanse (heap) | Roaring (heap) | Roaring (serialized) | Expanse vs Roaring heap |
|---|--:|--:|--:|--:|---|
| dense | 10,000 | 52.84 | 6.91 | 6.58 | 8× slower |
| dense | 100,000 | 6.39 | 1.35 | 1.31 | 5× slower |
| dense | 1,000,000 | 1.10 | 1.06 | 1.05 | ~tie (1.04×) |
| clustered | 1,000,000 | 4.06 | 2.59 | 2.58 | 2× slower |
| sparse | 1,000,000 | 7.21 | 2.60 | 2.58 | 3× slower |
| shard | 10,000 | 69.02 | 28.70 | 16.26 | 2× slower |
| shard | 100,000 | 7.48 | 10.73 | 10.51 | **1.4× more compact** |
| shard | 1,000,000 | 1.22 | 1.07 | 1.05 | ~tie (1.15×) |

Full per-size data (including 10^4/10^5 rows for every distribution) is in
[`results/baseline_memory.json`](results/baseline_memory.json).

### Pillar 4 — Deletion vectors, with CRoaring run containers (METHODOLOGY §7)

A deletion vector is the set of deleted row positions of one data file
(Iceberg V3 `deletion-vector-v1`, Paimon). §7 pre-registered three position
shapes — `sparse`, `clustered` runs of length L, and a `prefix` — in data
files of 10⁶ and 10⁷ rows, and eight arms: `ExpanseSet`, `ExpanseSet32`,
`roaring-rs` (32- and 64-bit), and CRoaring 5.5.5 (`Bitmap`, `Bitmap64`) as
built and after `run_optimize()`. Which parameter is sourced and which is
assumed is §7.2. The memory census has run once on a laptop and twice on the
reference host, and the timed cells (build, probe, iteration) twice on the
reference host; METHODOLOGY §7.11 records every verdict.

**Requested bytes per deleted position, sorted build** *(measured: laptop —
Apple M1, 8 cores, 16 GiB, macOS; commit `30fa04ad`;
[`results/census_dv_memory_m1.json`](results/census_dv_memory_m1.json);
and reference host — 12th Gen Intel Core i9-12900F, 24 threads, 30 MiB L3,
Linux 6.8.0-138-generic; commit `bc0d3125`;
[`results/baseline_dv_memory.json`](results/baseline_dv_memory.json),
https://github.com/orieg/expanse/actions/runs/48152422749, and
[`results/baseline_dv_memory_run2.json`](results/baseline_dv_memory_run2.json),
https://github.com/orieg/expanse/actions/runs/48175075204;
workload: `search_dv_memory`)*. Exact counts: every byte an arm's
allocations requested, CRoaring's through its memory hook. Lower is better.
**The three censuses are identical**: every one of the 400 rows (20 cells ×
10 arms × 2 orders) carries the same requested bytes, allocation count,
`mem_used()` and portable size on both hosts and in both reference-host runs,
and every K and M verdict below is the same in all three. No file under
`crates/` differs between the two commits.

| Rows | Shape | f | L | k | `expanse_set` | `expanse_set_shrunk` | `expanse_set32` | `roaring_rs_treemap` | `roaring_rs` | `croaring64` | `croaring64_run` | `croaring32` | `croaring32_run` |
|--:|---|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|--:|
| 1,000,000 | sparse | 0.1% | — | 1,000 | 74.50 | 41.73 | 13.41 | 3.84 | 3.52 | 3.78 | 3.78 | 3.08 | 3.08 |
| 1,000,000 | sparse | 1% | — | 10,000 | 12.51 | 7.60 | 3.41 | 3.21 | 3.17 | 2.36 | 2.36 | 2.29 | 2.29 |
| 1,000,000 | sparse | 10% | — | 100,000 | 3.05 | 2.68 | 2.43 | 1.28 | 1.27 | 1.28 | 1.28 | 1.28 | 1.28 |
| 1,000,000 | clustered | 1% | 32 | 10,000 | 7.81 | 4.94 | 3.00 | 3.00 | 2.97 | 2.67 | 0.2532 | 2.60 | 0.1838 |
| 1,000,000 | clustered | 1% | 1024 | 10,000 | 6.14 | 1.64 | 0.6044 | 2.31 | 2.28 | 2.28 | 0.0976 | 2.21 | 0.0306 |
| 1,000,000 | clustered | 10% | 32 | 100,000 | 2.41 | 2.04 | 2.21 | 1.28 | 1.27 | 1.28 | 0.1308 | 1.27 | 0.1239 |
| 1,000,000 | clustered | 10% | 1024 | 100,000 | 0.7424 | 0.4557 | 0.5116 | 1.22 | 1.21 | 1.21 | 0.0166 | 1.20 | 0.0097 |
| 1,000,000 | prefix | 1% | — | 10,000 | 5.79 | 1.69 | 0.4704 | 0.8640 | 0.8320 | 0.8482 | 0.0294 | 0.8230 | 0.0042 |
| 1,000,000 | prefix | 10% | — | 100,000 | 0.6765 | 0.1850 | 0.4082 | 0.1683 | 0.1651 | 0.1679 | 0.0041 | 0.1644 | 0.0006 |
| 1,000,000 | prefix | 50% | — | 500,000 | 0.1862 | 0.0961 | 0.3813 | 0.1322 | 0.1316 | 0.1330 | 0.0020 | 0.1316 | 0.0006 |
| 10,000,000 | sparse | 0.1% | — | 10,000 | 24.87 | 21.59 | 13.09 | 3.96 | 3.93 | 4.02 | 4.02 | 3.06 | 3.06 |
| 10,000,000 | sparse | 1% | — | 100,000 | 6.99 | 6.46 | 3.33 | 3.21 | 3.21 | 2.38 | 2.38 | 2.29 | 2.29 |
| 10,000,000 | sparse | 10% | — | 1,000,000 | 2.57 | 2.53 | 3.02 | 1.26 | 1.26 | 1.27 | 1.27 | 1.26 | 1.26 |
| 10,000,000 | clustered | 1% | 32 | 100,000 | 3.18 | 2.89 | 2.73 | 2.93 | 2.93 | 2.65 | 0.2731 | 2.56 | 0.1765 |
| 10,000,000 | clustered | 1% | 1024 | 100,000 | 0.8320 | 0.5453 | 0.6764 | 2.13 | 2.13 | 2.22 | 0.1078 | 2.14 | 0.0291 |
| 10,000,000 | clustered | 10% | 32 | 1,000,000 | 1.93 | 1.90 | 2.01 | 1.26 | 1.26 | 1.27 | 0.1333 | 1.26 | 0.1237 |
| 10,000,000 | clustered | 10% | 1024 | 1,000,000 | 0.2825 | 0.2497 | 0.5823 | 1.23 | 1.23 | 1.22 | 0.0186 | 1.21 | 0.0090 |
| 10,000,000 | prefix | 1% | — | 100,000 | 0.6765 | 0.1850 | 0.4082 | 0.1683 | 0.1651 | 0.1679 | 0.0041 | 0.1644 | 0.0006 |
| 10,000,000 | prefix | 10% | — | 1,000,000 | 0.1251 | 0.0760 | 0.3808 | 0.1319 | 0.1316 | 0.1324 | 0.0013 | 0.1317 | 0.0006 |
| 10,000,000 | prefix | 50% | — | 5,000,000 | 0.0768 | 0.0670 | 0.4393 | 0.1270 | 0.1270 | 0.1283 | 0.0022 | 0.1267 | 0.0006 |

The `shuffled` build of every arm, the allocation counts, `mem_used()` and the
portable sizes are in the artifact. The 10⁶-row `prefix` 10% cell and the
10⁷-row `prefix` 1% cell hold the same 100,000 positions, and every arm reads
the same on both.

**Against the pre-registration (§7.5–§7.6), per cell and order** (same
artifacts; each statement holds in all three censuses):

- **K1–K3 hold on all 20 cells.** The Rust generator reproduces
  `scripts/dv_bounds.py` on every cell, and CRoaring's portable size equals
  the module's prediction exactly for all four CRoaring arms in both orders —
  so `croaring64`'s size is the body Velox's writer emits for the same
  positions. K4's floor (16 B per whole 256-block) holds everywhere; on
  `prefix` 50% at 10⁷ rows `mem_used()` is 323,968 B against a floor of
  312,496 B.
- **K4's order clause is refuted on 7 of 20 cells** (amendment A1, §7.10):
  `ExpanseSet::mem_used()` differs between the sorted and shuffled builds of
  the dense sets, by 64 B on the 10⁶-row `prefix` 1% cell and by up to
  4,928 B on `prefix` 50% at 10⁷ rows. A 257-position prefix reproduces it
  outside the harness. Both reference-host censuses refute it on the same 7
  cells by the same byte counts, so it reproduces on a second host. Cause
  not investigated; tracked in #1918.
  *Correction after these censuses:* the cause is a full bitmap leaf that an
  ascending insert filled while it still skipped levels and then split down
  to level 1 without converting it to `FullExpanse`. The engine now converts
  it at the split, so the sorted build is the one that moves: every
  `expanse_set` and `expanse_set_shrunk` figure in the table above, and the
  `prefix` 50% floor margin, predate the change and are pending re-run (#1918, #332).
  The figures are left as measured.
- **M1 confirmed** (24 of 24): `run_optimize()` changes nothing on a sparse
  cell, as `dv_bounds` derived.
- **M2 confirmed** (16 of 16): on every `prefix` cell and both 10⁷-row
  L = 1024 cells `expanse_set` requests more than `croaring32_run` — between
  28.6× (`clustered` 1%, L = 1024, 10⁷ rows) and 1,377.5× (`prefix` 1%, 10⁶
  rows) more on the sorted build.
- **M3 confirmed on 2 of 8, refuted on 6.** `expanse_set` requests fewer bytes
  than `croaring32` (the no-run form Velox writes) only on the sorted builds of
  `prefix` 10% and 50% at 10⁷ rows (125,120 against 131,658 B; 384,000 against
  633,402 B). It requests more on both 10⁶-row M3 cells and on every
  shuffled build. `expanse_set_shrunk`, a row the prediction did not name, is
  below `croaring32` on six of the eight (not on the 10⁶-row `prefix` 10% cell,
  18,496 and 22,592 B against 16,438 B).
- **M4 confirmed** (12 of 12): every `sparse` cell is a loss to `croaring32`,
  from 2.0× (`sparse` 10%, 10⁷ rows) to 24× (`sparse` 0.1%, 10⁶ rows).
- **M5 refuted on 7 of 40.** `expanse_set32` requests more than `expanse_set`
  on the sorted builds of `prefix` 50% at 10⁶ rows and, at 10⁷ rows, of
  `sparse` 10%, `clustered` 10% (L = 32 and L = 1024, the latter also
  shuffled), `prefix` 10% and `prefix` 50% — by 1.02× to 5.72×, the largest on
  `prefix` 50% at 10⁷ rows, where its `mem_used()` is 1,409,600 B against
  `expanse_set`'s 323,968 B. Why the 32-bit trie does not approach the 64-bit
  trie's full-block floor on dense sets is not investigated here.
  *Correction after these censuses:* `trie32` previously lacked a level-1
  full-subexpanse tag, holding a 64-byte `LeafBitmap1_32` per 256-key block
  (`19,531 × 64 = 1,249,984 B` on `prefix` 50% at 10⁷ rows). `T_FULL` /
  `Tag32::FullExpanse` (#1962) now collapses full 256-key level-1 set blocks to
  zero-allocation in-edge descriptors (`mem_used()` drops from 1,409,600 B to
  159,616 B on `prefix` 50% at 10⁷ rows): every dense `expanse_set32` figure in
  the table above predates the change and is pending re-run (#1962). The
  figures are left as measured.
- **M6 confirmed** (56 of 56).

Not pre-registered, so reported as an observation only: on three of the four
`clustered` L = 1024 cells (all but 1% at 10⁶ rows) `expanse_set`'s sorted
build requests less than every no-run Roaring arm (0.28–0.83 B/position
against at least 1.20–2.13 B/position), while `croaring32_run` stays 28.6× to
76.9× below it on the same cells.

**Timed cells** *(measured: reference host — 12th Gen Intel Core i9-12900F, 24 threads, 30 MiB L3, Linux 6.8.0-138-generic, pinned to CPUs 0–15; commit `bc0d3125`; run 1 [`results/baseline_dv_latency.json`](results/baseline_dv_latency.json), https://github.com/orieg/expanse/actions/runs/48152422749; run 2 [`results/baseline_dv_latency_run2.json`](results/baseline_dv_latency_run2.json), https://github.com/orieg/expanse/actions/runs/48175075204; workload: `search_dv_latency`)*. 12 round processes per run; each ratio is the
geometric mean of the per-round ratios with its BCa 95% interval (§7.4), and
is labelled `faster`, `slower` or `BOUNDARY_RESULT` from its interval alone
(§7.8). A cell is claimed only where both runs give it the same label. The two
runs did not overlap in time, and the host activity log of each recorded at
most 0.07 (run 1) and 0.04 (run 2) core-equivalents of foreign load.

Pre-registered predictions (§7.7), across both runs:

- **T1 confirmed, 6 of 6.** On every `prefix` cell `croaring32_run` iterates
  faster per position than `expanse_set`: the ratio `croaring32_run` /
  `expanse_set` is 0.114–0.126 in both runs, every interval inside
  [0.113, 0.130].
- **T2 confirmed, 2 of 2.** `croaring32` built in shuffled order over sorted
  order on `sparse` 10%: 9.18 [9.11, 9.24] and 9.21 [9.14, 9.27] at 10⁶ rows,
  12.89 [12.83, 12.94] and 12.91 [12.87, 12.96] at 10⁷ rows (run 1, run 2).
- **T3 confirmed on 28 of 40 cells, INCONCLUSIVE on 12, refuted on none.**
  On the 28, `croaring32_run`'s build (inserts plus `run_optimize()`) is
  slower than `croaring32`'s by 1.003–1.194 (points, both runs; the largest,
  `clustered` 1% L = 32 at 10⁶ rows sorted, 1.186 [1.179, 1.192] and
  1.194 [1.187, 1.200]). The 12 stay boundaries: 4 are `BOUNDARY_RESULT` in
  both runs, 3 in run 1 only and 5 in run 2 only, every point in
  [0.989, 1.012]. METHODOLOGY §7.11 lists them.

**`expanse_set` over `croaring32` (the no-run form Velox writes)**, ns per
operation as a ratio; below 1 means `expanse_set` is faster. Run 1's point
and BCa 95% interval; **bold** where both runs label the cell `faster`;
† where the two runs give different labels. Run 2's figures are in its
artifact.

| Rows | Shape | f | L | build, sorted | build, shuffled | probe | iterate |
|--:|---|--:|--:|--:|--:|--:|--:|
| 1,000,000 | sparse | 0.1% | — | 6.32 [6.07, 6.60] | 3.10 [2.95, 3.20] | 1.05 [1.00, 1.09] † | 32.33 [32.04, 32.56] |
| 1,000,000 | sparse | 1% | — | 5.49 [5.43, 5.56] | **0.81 [0.81, 0.82]** | **0.86 [0.86, 0.87]** | 52.78 [52.38, 53.14] |
| 1,000,000 | sparse | 10% | — | 3.62 [3.59, 3.64] | **0.86 [0.86, 0.87]** | 2.15 [2.14, 2.16] | 1.27 [1.27, 1.27] |
| 1,000,000 | clustered | 1% | 32 | 3.82 [3.79, 3.86] | **0.98 [0.97, 0.98]** | **0.59 [0.58, 0.59]** | 13.74 [13.63, 13.89] |
| 1,000,000 | clustered | 1% | 1024 | 1.52 [1.49, 1.54] | **0.48 [0.48, 0.48]** | **0.92 [0.91, 0.92]** | 9.44 [9.23, 9.58] |
| 1,000,000 | clustered | 10% | 32 | 2.53 [2.52, 2.55] | **0.84 [0.83, 0.84]** | 1.35 [1.34, 1.36] | 1.73 [1.71, 1.74] |
| 1,000,000 | clustered | 10% | 1024 | 1.09 [1.09, 1.10] | **0.48 [0.48, 0.48]** | 1.39 [1.39, 1.40] | 1.46 [1.40, 1.49] |
| 1,000,000 | prefix | 1% | — | 1.16 [1.15, 1.18] | **0.60 [0.59, 0.61]** | 4.46 [4.40, 4.51] | 1.29 [1.24, 1.33] |
| 1,000,000 | prefix | 10% | — | 1.06 [1.06, 1.07] | 1.61 [1.59, 1.62] | 1.68 [1.67, 1.69] | 1.53 [1.50, 1.56] |
| 1,000,000 | prefix | 50% | — | 1.11 [1.11, 1.12] | 1.11 [1.10, 1.12] | 1.41 [1.41, 1.42] | 1.61 [1.58, 1.63] |
| 10,000,000 | sparse | 0.1% | — | 4.64 [4.60, 4.68] | 1.07 [1.06, 1.08] | **0.57 [0.57, 0.58]** | 38.24 [37.73, 38.61] |
| 10,000,000 | sparse | 1% | — | 5.33 [5.25, 5.38] | **0.65 [0.64, 0.65]** | **0.63 [0.63, 0.64]** | 52.67 [52.09, 53.01] |
| 10,000,000 | sparse | 10% | — | 3.78 [3.77, 3.80] | **0.69 [0.69, 0.69]** | 1.23 [1.23, 1.23] | 1.28 [1.28, 1.29] |
| 10,000,000 | clustered | 1% | 32 | 3.84 [3.81, 3.86] | **0.79 [0.78, 0.79]** | **0.40 [0.40, 0.41]** | 16.03 [15.78, 16.20] |
| 10,000,000 | clustered | 1% | 1024 | 1.34 [1.34, 1.35] | **0.42 [0.41, 0.42]** | **0.54 [0.54, 0.55]** | 9.72 [9.56, 9.81] |
| 10,000,000 | clustered | 10% | 32 | 2.65 [2.64, 2.66] | **0.67 [0.67, 0.68]** | **0.79 [0.79, 0.79]** | 1.72 [1.71, 1.74] |
| 10,000,000 | clustered | 10% | 1024 | 1.10 [1.10, 1.11] | **0.38 [0.38, 0.39]** | **0.74 [0.73, 0.74]** | 1.46 [1.43, 1.48] |
| 10,000,000 | prefix | 1% | — | 1.07 [1.07, 1.08] | 1.61 [1.60, 1.63] | 1.68 [1.67, 1.69] | 1.54 [1.51, 1.57] |
| 10,000,000 | prefix | 10% | — | 1.12 [1.11, 1.12] | 1.14 [1.13, 1.16] | 1.23 [1.22, 1.24] | 1.60 [1.57, 1.63] |
| 10,000,000 | prefix | 50% | — | 1.13 [1.13, 1.14] | **0.98 [0.98, 0.99]** | **0.73 [0.73, 0.74]** | 1.66 [1.63, 1.70] |

† Run 2: 1.00 [0.96, 1.05], `BOUNDARY_RESULT`. The only cell of either table
whose two runs disagree, and not in direction.

**`expanse_set` over `croaring32_run` (after `run_optimize()`)**, same
conventions and artifacts.

| Rows | Shape | f | L | build, sorted | build, shuffled | probe | iterate |
|--:|---|--:|--:|--:|--:|--:|--:|
| 1,000,000 | sparse | 0.1% | — | 6.26 [6.04, 6.56] | 3.10 [2.96, 3.21] | 1.13 [1.09, 1.16] | 32.49 [32.05, 32.70] |
| 1,000,000 | sparse | 1% | — | 5.46 [5.40, 5.53] | **0.81 [0.81, 0.82]** | **0.86 [0.85, 0.86]** | 52.62 [52.26, 52.98] |
| 1,000,000 | sparse | 10% | — | 3.48 [3.47, 3.49] | **0.86 [0.86, 0.86]** | 2.15 [2.14, 2.16] | 1.27 [1.27, 1.28] |
| 1,000,000 | clustered | 1% | 32 | 3.22 [3.20, 3.25] | **0.96 [0.96, 0.97]** | **0.46 [0.46, 0.46]** | 8.69 [8.56, 8.80] |
| 1,000,000 | clustered | 1% | 1024 | 1.38 [1.36, 1.40] | **0.48 [0.48, 0.48]** | 1.28 [1.27, 1.28] | 7.94 [7.81, 8.04] |
| 1,000,000 | clustered | 10% | 32 | 2.37 [2.37, 2.38] | **0.83 [0.82, 0.83]** | **0.27 [0.27, 0.27]** | 7.35 [7.25, 7.42] |
| 1,000,000 | clustered | 10% | 1024 | 1.03 [1.02, 1.03] | **0.48 [0.48, 0.48]** | **0.64 [0.64, 0.64]** | 8.47 [8.22, 8.63] |
| 1,000,000 | prefix | 1% | — | 1.12 [1.11, 1.13] | **0.60 [0.59, 0.61]** | 2.61 [2.48, 2.71] | 7.96 [7.72, 8.15] |
| 1,000,000 | prefix | 10% | — | 1.05 [1.05, 1.06] | 1.60 [1.58, 1.62] | 1.49 [1.49, 1.50] | 8.46 [8.29, 8.64] |
| 1,000,000 | prefix | 50% | — | 1.11 [1.10, 1.11] | 1.10 [1.09, 1.11] | 1.29 [1.28, 1.29] | 8.60 [8.47, 8.74] |
| 10,000,000 | sparse | 0.1% | — | 4.53 [4.49, 4.58] | 1.06 [1.05, 1.06] | **0.57 [0.57, 0.58]** | 38.47 [37.99, 38.81] |
| 10,000,000 | sparse | 1% | — | 5.31 [5.25, 5.34] | **0.64 [0.64, 0.64]** | **0.63 [0.63, 0.64]** | 52.57 [51.86, 53.03] |
| 10,000,000 | sparse | 10% | — | 3.60 [3.59, 3.62] | **0.68 [0.68, 0.68]** | 1.23 [1.23, 1.23] | 1.28 [1.28, 1.29] |
| 10,000,000 | clustered | 1% | 32 | 3.26 [3.22, 3.27] | **0.78 [0.78, 0.79]** | **0.37 [0.37, 0.37]** | 8.89 [8.78, 8.98] |
| 10,000,000 | clustered | 1% | 1024 | 1.23 [1.22, 1.23] | **0.41 [0.41, 0.41]** | **0.77 [0.77, 0.77]** | 8.12 [7.98, 8.21] |
| 10,000,000 | clustered | 10% | 32 | 2.38 [2.37, 2.39] | **0.66 [0.66, 0.67]** | **0.24 [0.24, 0.24]** | 6.49 [6.44, 6.52] |
| 10,000,000 | clustered | 10% | 1024 | 1.04 [1.04, 1.04] | **0.38 [0.38, 0.38]** | **0.47 [0.46, 0.47]** | 8.45 [8.25, 8.55] |
| 10,000,000 | prefix | 1% | — | 1.06 [1.06, 1.07] | 1.60 [1.59, 1.62] | 1.49 [1.48, 1.50] | 8.50 [8.09, 8.67] |
| 10,000,000 | prefix | 10% | — | 1.12 [1.12, 1.13] | 1.13 [1.10, 1.15] | 1.12 [1.12, 1.13] | 8.56 [8.24, 8.78] |
| 10,000,000 | prefix | 50% | — | 1.13 [1.12, 1.13] | **0.98 [0.98, 0.99]** | **0.70 [0.70, 0.71]** | 8.67 [8.46, 8.85] |

What the two tables show, every count holding in both runs (same artifacts;
workload: `search_dv_latency`):

- **Sorted build: `expanse_set` loses all 40 cells**, by 1.06 [1.06, 1.07] to
  6.32 [6.07, 6.60] against `croaring32` and by 1.03 [1.02, 1.03] to
  6.26 [6.04, 6.56] against `croaring32_run` (run 1).
- **Shuffled build: `expanse_set` wins 14 of 20 against each arm**, from
  0.38 [0.38, 0.39] (`clustered` 10%, L = 1024, 10⁷ rows) to
  0.98 [0.98, 0.99] (`prefix` 50%, 10⁷ rows), and loses the 6 others: both
  `sparse` 0.1% cells, `prefix` 10% and 50% at 10⁶ rows, `prefix` 1% and 10%
  at 10⁷ rows (run 1, intervals against `croaring32`).
- **Probe: `expanse_set` wins 10 of 20 against `croaring32` and 11 of 20
  against `croaring32_run`**, losing 9 against each. Against `croaring32` the
  wins run from 0.40 [0.40, 0.41] to 0.92 [0.91, 0.92] and the losses from
  1.23 [1.23, 1.23] to 4.46 [4.40, 4.51]; the 20th cell is the † boundary.
  Against `croaring32_run` the wins run from 0.24 [0.24, 0.24] to
  0.86 [0.85, 0.86] and the losses from 1.12 [1.12, 1.13] to
  2.61 [2.48, 2.71] (run 1).
- **Iteration: `expanse_set` loses all 40 cells**, by 1.27 [1.27, 1.27] to
  52.78 [52.38, 53.14] against `croaring32` and 1.27 [1.27, 1.28] to
  52.62 [52.26, 52.98] against `croaring32_run` (run 1). CRoaring's arms are
  read 256 values per FFI call and the Rust arms one value per `next()`
  (§7.4), so this column compares read interfaces as well as structures.

Across all ten pairs §7.4 names (800 ratios per run), no ratio is `faster` in
one run and `slower` in the other; 16 are `BOUNDARY_RESULT` in one run only
and 12 in both. Every arm's per-cell `ns_per_op` and per-round rows are in the
artifacts.

<!-- RESULTS:END -->

## 3. Honest disclosure

* **Pillar 1 now IS a native-kernel comparison (#339).** `ExpanseSet` gained a
  native structural set-algebra kernel (`intersection_len` / `union_len` /
  `difference_len`, `&` `|` `-` `^`), reported as the **native** arm. The
  **composed** arm (adaptive merge/leapfrog for AND, iterator merge for OR,
  `contains` probe for AND-NOT) is retained as a second arm so the before/after
  is in one table. Both arms measure set-operation *cardinality* (no result set
  is built), isolating algebra compute from allocation, and are timed with the
  same `median_ns_per_op` harness config on the same host.
* **Baseline is `roaring-rs` 0.10, not CRoaring.** `roaring-rs` has only array
  and bitmap containers (no run containers). CRoaring's run containers would
  compress dense/contiguous data further; Pillars 1–3 make **no** claim about
  CRoaring. Pillar 4 measures CRoaring 5.5.5 with and without run containers,
  on deletion-vector position sets only, from a detached crate
  (`crates/expanse-croaring-bench`) so no CI lane needs a C toolchain.
* **Pillar 4's memory census is the same on two hosts; its timings are from
  one.** The byte counts are exact, and the laptop (Apple M1, macOS) and the
  reference host (x86-64, Linux) give identical counts on every row. The
  wall-clock cells come from two runs on the reference host only, at one
  commit, and no other CPU was measured.
* **Cardinality *and* materialization (#348).** Pillar 1's cardinality cells
  build no result set, isolating algebra compute from allocation. #348 adds a
  materializing arm that builds the result set in three ways — v2 direct
  emission, v1 ordered-merge + `insert`, and roaring bitmap `&`/`|`/`-` — so the
  cost of producing (not just counting) the Boolean result is measured, not
  inferred. Every arm asserts the same cardinality as the count cells.
* **WAND roaring-arm consuming semantics (#374).** Roaring's `advance_to`
  cursor consumes the key it yields (one key per target), so in the two shallow
  cells where targets outnumber keys — clustered and sparse (1,333,713 /
  1,333,794 targets vs 10⁶ keys; 13,332,173 / 13,332,249 vs 10⁷, per the
  committed `skips` counts) — the roaring arm exhausts the set before the
  target stream ends. At least 25% of its timed advances there
  ($\geq (\text{skips} - N)/\text{skips}$) run past exhaustion, where
  `roaring-rs` 0.10's `advance_to` observably wraps around and yields keys from
  the start of the set again, while the Expanse arms keep answering real
  queries. The published roaring numbers for those two cells therefore time a
  partially different reduction. The harness now runs a non-timed startup
  verification pass that hard-asserts every pre-exhaustion roaring answer
  against a consuming reference model (previously a `debug_assert`, which never
  ran in the release builds that produced these numbers) and prints the
  unverified tail count each run; re-measuring the shallow cells with an
  exhaustion-free target stream is follow-up work.
* **Wall-clock numbers are single-host, idle.** Load was snapshotted before and
  between arms (see the run log). The deterministic instruction-count arm is the
  noise-free cross-check and lives in CI.
* **No synthetic peer review.** These are direct measurements; no LLM panel
  reviewed them.

---

## 4. How to reproduce

```bash
# Full suite + charts (from repository root):
./docs/benchmarks/search_inverted_index/run.sh

# Quick smoke (10^4, 10^5 only):
./docs/benchmarks/search_inverted_index/run.sh --quick

# Deterministic instruction counts (Linux + valgrind):
cargo bench -p expanse-trie --bench search_instructions

# Pillar 4, deletion vectors (needs a C compiler; 12 round processes):
./docs/benchmarks/search_inverted_index/run.sh --dv
./docs/benchmarks/search_inverted_index/run.sh --dv --quick   # into results/quick/
# The memory census alone, on a host without /proc load windows:
python3 docs/benchmarks/search_inverted_index/scripts/run_dv.py \
  --census-only docs/benchmarks/search_inverted_index/results/census_dv_memory_<host>.json
```

On a pull request, `/benchmark search_inverted_index_dv` runs `run_all.py --dv`
on the reference host and uploads `results/baseline_dv_latency.json` and
`results/baseline_dv_memory.json`.

### Directory structure

```
docs/benchmarks/search_inverted_index/
├── README.md                    # This report
├── METHODOLOGY.md               # Rigor, Step 0 claims ceiling, expected losses
├── run.sh                       # 1-command reproduction runner
├── scripts/
│   ├── theme.py                 # Shared dual-theme SVG styling
│   ├── run_all.py               # Master orchestrator (3 wall-clock benches + charts; --dv)
│   ├── run_dv.py                # Pillar 4 runner (deletion vectors, CRoaring arms)
│   └── generate_charts.py       # Dual-theme SVG generator (self-labels wins/losses)
└── results/                     # Raw JSON telemetry + generated SVGs
    ├── baseline_boolean.json
    ├── baseline_wand.json
    ├── baseline_memory.json
    ├── census_dv_memory_m1.json # Pillar 4 memory census (laptop)
    ├── baseline_dv_memory.json  # Pillar 4 memory census (reference host, run 1)
    ├── baseline_dv_memory_run2.json
    ├── baseline_dv_latency.json # Pillar 4 timed cells (reference host, run 1)
    ├── baseline_dv_latency_run2.json
    ├── bench_boolean_and.svg
    ├── bench_boolean_and_materialize.svg
    ├── bench_wand_skipscan.svg
    └── bench_memory_bits.svg
```

The criterion/custom harnesses live in `crates/expanse/benches/search_*.rs`
(`search_boolean`, `search_wand`, `search_memory`, `search_instructions`) with
shared generators in `crates/expanse/benches/search_common/`.
