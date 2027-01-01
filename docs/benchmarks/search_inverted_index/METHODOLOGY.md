# Search / Inverted-Index Benchmark Methodology — ExpanseSet vs Roaring

## 1. Problem statement

Search engines (Lucene, Tantivy, Quickwit) and OLAP engines (ClickHouse,
Pinot) store document IDs in **posting lists** and evaluate queries as Boolean
algebra over them (`AND`/`OR`/`AND NOT`), with dynamic pruning (WAND / MaxScore)
that skips postings via *advance-to-target*. **Roaring bitmaps** are the de
facto industry standard for these integer sets.

This suite measures where `ExpanseSet` (the Judy1 set: an expanse-partitioned
digital trie with SIMD/SWAR bitmap leaves) stands against Roaring on the three
operations that dominate an inverted index: Boolean algebra, WAND skip-scan,
and memory footprint.

The comparison baseline is **`roaring` 0.10** (the pure-Rust `roaring-rs` crate,
already a dependency), 64-bit variant `RoaringTreemap`, since document IDs here
are 64-bit.

---

## 2. Step 0 — Claims ceiling and expected losses (pre-registered)

This is written **before** the numbers and states, up front, the cells where
`ExpanseSet` is expected to **lose**. This project publishes losing cells
(the hashbrown suite corrected its own claims when a "win" did not reproduce);
the honest framing here matters more than usual because the underlying premise
is asymmetric:

### 2.1 The load-bearing honesty caveat: ExpanseSet has no native set algebra

> **Update (#339, superseding this pre-registration).** The native kernel this
> section says does *not* exist has since landed: `ExpanseSet::intersection_len`
> / `union_len` / `difference_len` (+ `&` `|` `-` `^`), a structural lockstep
> descent (`crates/expanse/src/algebra.rs`). Pillar 1 now measures **composed
> vs native vs roaring** per cell. The pre-registered expectation below —
> "Roaring wins every symmetric cell, often by 1–3 orders of magnitude" — held
> for the **composed** arm (4×–1413×) and is **refuted for the native arm**,
> which is within 3.84× on every symmetric cell and faster than Roaring on 15 of
> 48 symmetric cells (per the committed #348-run artifact,
> `results/baseline_boolean.json`), and faster on the dense/zipfian skewed AND
> (see README §Pillar 1). The text below is preserved as the original
> pre-registration.
>
> **Update (#348, second resolution — materialization).** #339 measured
> *cardinality* only; its materializing ops still merged the two iterators and
> re-inserted each key. #348 makes materialization structural (direct emission
> from the lockstep walk). Pillar 1 now carries a materializing arm measured in
> three ways (v2 direct emission, v1 ordered-merge + insert, roaring bitmap); the
> cardinality cells are unchanged (this pillar's kernel did not change in #348).
>
> Pre-registered targets for #348 *(target, not measured)* were: dense 1e7
> ≤ 1.2× roaring, clustered 1e7 ≤ 1.5×, no symmetric cell > 2×, each materialized
> cell within 2× of the corresponding cardinality cell. **Measured outcome: all
> four targets are MISSED.** v2 materialization at N=10⁷ vs roaring is dense AND
> 2.6×, clustered AND 7.1×, sparse AND 11.7×, zipfian AND 1.4×; v2/cardinality at
> N=10⁷ is 2.2×–6.0× (building the result tree costs more than counting it). The
> honest result: **v2 direct emission is 7×–225× faster at N=10⁷ than the v1
> insert-based path it replaces** (3.2× floor across the full 10⁴–10⁷ sweep,
> zipfian AND at 10⁴) — that is the #348 deliverable ("materializing ops are not
> structural" → now they are) — but it does not reach roaring on the symmetric
> cells, which need the level-2 65,536-key bitmap leaf that #348 explicitly left
> out of scope (a new node form with its own density-crossover design note). The
> gap is dispatch granularity + dependent loads, identical to the cardinality
> pillar's.
>
> **Frozen negative result (#348).** A prefetch + SIMD `BranchU × BranchU`
> presence-mask step was implemented and parity-tested but **dropped**: it caused
> a controlled +61 % dense-cardinality regression at N=10⁷ (native AND
> 56.5 µs → 90.9 µs; reference host, `4d720b0c` vs `c129836d`, composed/roaring
> controls identical to 4 s.f.), because `BranchU × BranchU` is by definition the
> high-overlap regime (both ≥ 192/256 populated) where a presence-mask skip has
> nothing to skip. Prefetch rode the same commit and was not isolated. Details in
> `ALGORITHMS.md` §3.4.

The issue motivating this suite describes "direct bitwise algebra (AND, OR,
AND NOT, XOR) executed directly over compressed trie edges." **That kernel did
not exist in the code when this suite was first written (#337); it landed in
#339.** `crates/expanse/src/set.rs` exposes point ops
(`contains`/`insert`/`remove`), ordered navigation (`next_at_or_after`,
`prev_at_or_before`, `first`/`last`, `by_count`, `count_range`), and iteration
(`iter`/`range`) — but **no** `intersection`/`union`/`difference` method, and no
`BitAnd`/`BitOr`/`BitXor` impl.

Therefore Pillar 1 does **not** compare two native set-algebra kernels. It
compares:

* **Roaring** — native, container-level kernels (`intersection_len` etc.) that
  move 64 docIDs per machine word in bitmap containers and gallop over array
  containers; and
* **ExpanseSet** — the Boolean result **composed at the application level** from
  the navigation primitives that do exist (lockstep iterator merge, leapfrog
  `next_at_or_after`, `contains` probing). This is exactly what an engine using
  `ExpanseSet` as a posting-list backend must do today.

**Consequence (expected):** Roaring is expected to win **every symmetric Boolean
cell, often by 1–3 orders of magnitude**, because per-element navigation cannot
match word-parallel container algebra. We report the measured factor rather
than hiding it. The claim ceiling for Pillar 1 is *"here is the real cost of
using ExpanseSet as a posting-list backend today, and how far a native kernel
would have to close the gap"* — **not** "ExpanseSet's set algebra beats
Roaring."

### 2.2 Roaring-rs scope: no run containers

`roaring-rs` 0.10 implements only **array** and **bitmap** containers — it has
**no run containers** and no `run_optimize`. CRoaring (the C library, exposed in
Rust as `croaring`) does have run containers and would compress dense/contiguous
data further. This suite compares against the pure-Rust crate that ships as a
dependency; **it does not claim anything about CRoaring**. A `croaring` arm is
named as future work (it did not build cleanly cross-platform here without
adding a C toolchain dependency to the matrix).

> **Update (pre-registration of §7).** A CRoaring arm, with and without run
> containers, is pre-registered in §7 for deletion-vector position sets. It
> lives in a detached crate so no CI lane needs the C toolchain. The text
> above is preserved as written.

### 2.3 Per-pillar expectation table

| Pillar / cell | Expectation for ExpanseSet | Why |
|---|---|---|
| **P1 AND/OR — dense, symmetric** | **Lose, large margin** | Roaring bitmap containers do word-parallel algebra; Expanse walks per element. |
| **P1 AND/OR — sparse/zipfian, symmetric** | **Lose, smaller margin** | Roaring array-container gallop + word ops vs per-element merge. Zipfian is the closest symmetric cell. |
| **P1 AND — skewed size (tiny B into huge A)** | **Closest cell; possibly competitive** | Leapfrog touches ~\|B\|·depth elements; the candidate cell for parity, reported explicitly. |
| **P2 WAND skip-scan** | **Genuine contest** | `next_at_or_after` is a real O(depth) primitive; Roaring `advance_to` is a warm cursor. Small strides favour the cursor; deep skips over a big list may favour the fixed-depth re-descent. |
| **P2 instruction counts** | **Fairest arm** | Deterministic retired-instruction counts under callgrind — no wall-clock noise, both sides under one simulator. |
| **P3 memory — clustered/dense** | **Competitive at large N** | Bitmap leaves pack contiguous runs; but small N pays trie branch overhead (reported per-size). |
| **P3 memory — sparse 64-bit** | **Expected loss** | Deep low-occupancy trie branches vs Roaring's 2 B/docID array containers. |
| **P3 memory — multi-tenant shard** | **Candidate win** | Shared high-bit prefixes collapse in the trie; Roaring pays a container per populated 2^16 block. |

Any cell whose measured result contradicts this table is reported as-is; the
table is the pre-registration, not the conclusion.

> **Update (#340).** The **P2 WAND skip-scan** row is resolved: the pre-registered
> "deep skips may favour the fixed-depth re-descent" was refuted for the stateless
> `next_at_or_after`, and #340 adds a stateful cursor arm that reuses its descent
> path. See the Pillar 2 update note in §3 and the measured three-arm table in the
> README. The row above is preserved as the original pre-registration.

---

## 3. The three pillars

### Pillar 1 — Boolean posting-list algebra (`search_boolean`)
* **Operations:** `AND` (∩), `OR` (∪), `AND NOT` (∖), measured as **cardinality**
  (no result materialization), so the number is algebra compute, not allocation,
  **and** — since #348 — as **materialization** (the result set built: v2 direct
  emission vs v1 ordered-merge + insert vs roaring bitmap), so the cost of
  producing the result is measured too. Materializing arms are timed with
  `median_ns_per_build`: a timed repetition's results are kept in a vector
  reserved before the window and dropped after it, so teardown is outside the
  window and the process holds one repetition's results at a time.
* **ExpanseSet strategy:** adaptive — lockstep iterator **merge** when the two
  lists are within 32× in size, **leapfrog** `next_at_or_after` when one is
  ≥32× smaller (a query planner's choice). OR is an iterator merge; AND-NOT
  walks the left list and probes the right with `contains`.
* **Roaring strategy:** native `intersection_len` / `union_len` /
  `difference_len`.
* **Distributions:** dense, clustered, sparse, zipfian (see below). Density is
  set so `n/universe ≈ 0.5` and intersections are non-trivial.
* **Sizes:** 10^4, 10^5, 10^6, 10^7 docIDs per list (quick mode: 10^4, 10^5).
* **Skewed arm:** \|A\| ∈ {10^6, 10^7}, \|B\| = \|A\|/1000, AND only.

> **Update (#610 Resolved) — k-Way Aggregate Set Algebra.**
> The pairwise set-algebra kernels (#339 cardinality, #348 direct-emission materialization)
> required folding multi-predicate queries two operands at a time, allocating intermediate tries
> and re-walking them. Issue #610 adds $k$-way aggregate set algebra:
> `intersection_len_many`, `union_len_many`, `intersection_many`, `union_many` over `&[&ExpanseSet]`
> and `&[&ExpanseSet32]`.
>
> - **Novelty tier claimed:** `Engineering` (per Rule 18 / `GEMINI.md §1.7`).
> - **Primary hypothesis:** Direct $k$-way structural lockstep trie descent eliminates intermediate
>   allocations and achieves higher prune selectivity than pairwise cascades for $k \ge 3$,
>   beating the pairwise-composed Expanse baseline and matching/beating `roaring::MultiOps`
>   on structured posting-list intersections.
> - **Verification outcome (measured: Apple M-series, commit 109dc311):**
>   - **AND speedup over pairwise:** Mean 21.86× speedup, BCa 95% bootstrap CI [2.44×, 56.98×].
>     The CI lower bound ($2.44 \ge 1.0$) **PASSES** the pre-registered floor.
>     On dense cells ($k = 5, N = 100,000$; workload: domain_search_boolean), $k$-way intersection achieves 12,072 ns vs 10,737,958 ns
>     pairwise (>800× speedup due to avoiding intermediate materialized tries).
>   - **OR speedup over pairwise:** Mean 2.72× speedup, BCa 95% bootstrap CI [2.02×, 3.63×].
>     The CI lower bound ($2.02 \ge 1.0$) **PASSES** the pre-registered floor.
>   - **Comparison against `roaring::MultiOps`:** On clustered posting lists ($k = 5, N = 100,000$; workload: domain_search_boolean),
>     $k$-way intersection executes in 205,502 ns vs 938,253 ns for `roaring::MultiOps` (4.56× lower latency).
>   - **Expected losses confirmed:** $k = 2$ general walker overhead is eliminated by fast-pathing to
>     pairwise (`intersection(b)` / `union(b)`).
> - **Competitor twin:** `roaring::MultiOps` over `RoaringTreemap` at identical PRNG seed and key streams.

### Pillar 2 — WAND dynamic skip-scan (`search_wand`, `search_instructions`)

> **Update (#340, resolving the P2 pre-registration).** The Step-0 hypothesis
> (§2.3) — that Expanse's fixed-depth re-descent could beat Roaring's warm cursor
> on deep skips — was **refuted** for the *stateless* `next_at_or_after`, which
> re-descends from the root every call and lost every regime by 2×–4×. #340 adds
> the missing piece: a **stateful cursor** (`ExpanseSet::cursor().advance_to`)
> that keeps its descent path and re-descends only from the deepest ancestor
> whose expanse still covers the next target — a leaf-local search for near skips.
> The harness now measures **three arms** (stateless / cursor / Roaring); the
> stateless numbers are kept alongside for comparison. The original
> pre-registration and the two-arm framing are preserved below.

* **Primitive:** advance to the next docID `≥ target` over a **monotonically
  increasing** target sequence (the block-max WAND pivot advance).
* **ExpanseSet (stateless):** `next_at_or_after(target)` — a stateless O(depth)
  re-descent from the trie root per call.
* **ExpanseSet (cursor, #340):** `cursor().advance_to(target)` — a stateful
  forward cursor reusing the held descent path; leaf-local for near targets,
  O(levels crossed) for mid targets, root re-descent only for far/cross-expanse
  targets. Answers the same "smallest key `≥ target`" query as the stateless arm,
  so the two arms' sinks are bit-identical.
* **Roaring:** `iter().advance_to(target)` — a stateful forward cursor.
* **Regimes:** `shallow` (stride ≈ 1, near-full sweep), `medium` (stride ≈ 64),
  `deep` (few long-range skips). Wall-clock ns/skip in `search_boolean`'s
  sibling `search_wand`; **deterministic retired-instruction counts** per skip
  in `search_instructions` (iai-callgrind, Linux only).

### Pillar 3 — Memory footprint (`search_memory`)
* **Metric:** live resident **heap bits per docID**, via a custom `GlobalAlloc`
  hook that tracks net live bytes (the same technique as the hashbrown memory
  pillar) — the fair apples-to-apples footprint while the set is queryable.
* **Secondary:** Roaring `serialized_size()` (the portable-format figure the
  Roaring literature quotes) and ExpanseSet `mem_used()` (the engine's own live
  accounting) as cross-checks.
* **Distributions:** dense, clustered, sparse, and multi-tenant `shard`
  (`(tenant<<40)|doc`). **Sizes:** 10^4, 10^5, 10^6.

---

## 4. Distributions

| Name | Shape | Real-world analogue |
|---|---|---|
| `dense` | contiguous run `[start, start+n)` | a term in every doc of a segment |
| `clustered` | bursts of 128 contiguous docIDs at random bases | topical / time-partitioned batches |
| `sparse` | uniform-random over `[0, 2n)` | a rare term scattered across the ID space |
| `zipfian` | power-law over `[1, 2n]`, s = 0.99 | recency/popularity-skewed assignment |
| `shard` | `(tenant<<40) \| doc`, 16 tenants (memory only) | multi-tenant shard IDs across the 64-bit space |

All generators are seeded (`StdRng`), so lists are byte-for-byte reproducible.
Correctness is asserted in-harness: every ExpanseSet cardinality is
`debug_assert_eq!` against the Roaring result before timing.

---

## 5. Measurement discipline

Follows `docs/BENCHMARKING.md`:

1. **Wall-clock harnesses** (`search_boolean`, `search_wand`, `search_memory`)
   use a median-of-batches microbench helper: each batch grows its repetition
   count until it accumulates ≥ 30–60 ms, then reports ns/op; the median of 5
   batches (3 in quick mode) is taken. Results pass through `black_box`.
2. **Published wall-clock numbers come only from the quiet reference host**, not
   from CI runners or a laptop under load. System load is snapshotted before and
   between arms; a run is discarded if a non-target process exceeds the
   `docs/BENCHMARKING.md` contention threshold.
3. **Deterministic instruction counts** (`search_instructions`, iai-callgrind)
   are exact and reproducible regardless of host load — the fairest
   cross-library arm. Requires valgrind (Linux; no arm64 macOS support).
4. `rm -rf target/criterion` is not required (these harnesses do not use the
   criterion sampler), but a clean `target` avoids stale-binary confusion.

Every published number is tagged with the measured host and commit. CI ratios
are **not** publishable numbers.

---

## 6. Reproducing

```bash
# From repository root — full suite + charts:
./docs/benchmarks/search_inverted_index/run.sh

# Quick smoke (10^4, 10^5 only):
./docs/benchmarks/search_inverted_index/run.sh --quick

# Deterministic instruction counts (Linux + valgrind):
cargo bench -p expanse-trie --bench search_instructions
```

JSON telemetry and SVG charts are written to
`docs/benchmarks/search_inverted_index/results/`.

---

## 7. Deletion-vector cells and the CRoaring run-container arm (pre-registration)

This section is written before any of its harnesses ran (AGENTS.md §8.8
commit 2). Its bounds are `scripts/dv_bounds.py` (commit 1, `fbef177e`); the
harnesses, the runner and every number land after it. Nothing below is
edited to match an outcome: a result that contradicts it is reported against
it, under §7.8's verdict rules.

### 7.1 Why these cells

§2.2 scoped Pillars 1–3 to `roaring-rs` 0.10, which has no run containers,
and named a `croaring` arm as future work. Run containers matter most where
sets are made of runs, and one widespread Roaring use whose sets can be
run-shaped is the **deletion vector**: the set of deleted row positions of
one data file. Iceberg V3 stores it as a Roaring bitmap in the portable
format (Puffin `deletion-vector-v1`, https://iceberg.apache.org/puffin-spec/),
and Paimon keeps one per data file, a 32-bit `RoaringBitmap` by default and a
64-bit one with `deletion-vectors.bitmap64`
(https://paimon.apache.org/docs/master/concepts/spec/tableindex/). Velox
writes the Iceberg form (`velox/connectors/hive/iceberg/DeletionVectorWriter.*`)
and reads both (`velox/dwio/common/RoaringBitmapView.h:26-30`).

These cells ask a narrower question than Pillars 1–3: **what does a set of
deleted row positions cost in `ExpanseSet` against Roaring with and without
run containers**, in bytes, build time, membership probes and ordered
iteration. They do not measure Puffin I/O, CRC framing, deserialisation or a
scan's row-range apply.

### 7.2 Workloads: position shapes and where each parameter comes from

Every cell is one data file of **R rows** with **k = round(R · f)** deleted
positions in `[0, R)`, generated by `scripts/dv_bounds.py::gen_positions` and
its Rust twin (`crates/expanse-croaring-bench/src/lib.rs`), which the runner
checks agree on every cell (count, sum, xor fold).

| Parameter | Values | Source |
|---|---|---|
| R, rows per data file | 10⁶, 10⁷ (`--quick`: 10⁶) | **Assumed, bracketed.** Iceberg's default `write.target-file-size-bytes` is 536870912 (512 MB) (https://iceberg.apache.org/docs/latest/configuration/). Rows per file then depend on the encoded row width, which no source read here gives: at an assumed 50–100 B per row a 512 MB file holds about 5.4–10.7 M rows. The two sizes bracket the lower end of that range. |
| Position width | all positions < 2³² | **Derived.** R ≤ 10⁷ < 2³², so the 64-bit portable form holds exactly one group: the Iceberg / Velox format partitions positions by their upper 32 bits and keeps a 32-bit Roaring bitmap per group (`DeletionVectorWriter.h:46-48`, `:97-101`; Puffin spec). This is why a 32-bit arm family is measured beside the 64-bit one. |
| `sparse`, f ∈ {0.1%, 1%, 10%} | uniform positions without replacement | **Shape assumed** (row-at-a-time deletes or updates scattered across a file, such as point deletes by key on a file not sorted by that key). **Fractions assumed**; no source read here gives deletion-vector densities. |
| `clustered`, f ∈ {1%, 10%} × run length L ∈ {32, 1024} | runs of L consecutive positions at uniform starts, overlaps merged, the last run cut at k | **Shape assumed** (an update or delete whose predicate matches a contiguous row range of a file sorted on the predicate's column). **L and f assumed.** |
| `prefix`, f ∈ {1%, 10%, 50%} | positions `[0, k)` | **Shape assumed** (retention deleting the oldest rows of a file written in arrival order). |
| Insertion order | `sorted` (primary) and `shuffled` | **Sourced for `sorted`.** Velox's writer collects positions in arrival order and keeps a sorted prefix because new deletes are "usually already in order" (`DeletionVectorWriter.h:120-123`); its sink adds them one row at a time (`IcebergDeletionVectorSink.cpp:215`, `:240`). `shuffled` is a Fisher–Yates permutation from the suite PRNG (AGENTS.md §8.12.4). |

**Insertion order, justified.** The *content* of every arm is a function of
the set alone: the portable Roaring size is computed from containers, and
`ExpanseSet::mem_used` is order-invariant
(`crates/expanse/tests/test_mem_used_order_invariant.rs`). **Build cost** and
**allocator-requested bytes** are not: a Roaring array container inserts by
shifting a sorted array, its capacity grows in steps, and the trie's nodes are
allocated in a different sequence. So the memory census measures both orders,
the build timing measures both orders, and the probe and iteration cells read
the `sorted` build only (the order a writer produces). `insertion_order` is
therefore `both` in both shape tables.

### 7.3 Arms

| Arm | Structure | Width | Notes |
|---|---|---|---|
| `expanse_set` | `ExpanseSet` | 64 | subject |
| `expanse_set32` | `ExpanseSet32` | 32 | the 32-bit trie (8-byte `Edge32`) |
| `roaring_rs_treemap` | `roaring::RoaringTreemap` 0.10.12 | 64 | the suite's existing twin; array and bitmap containers only |
| `roaring_rs` | `roaring::RoaringBitmap` 0.10.12 | 32 | same, 32-bit |
| `croaring64` | `croaring::Bitmap64` 2.9.0 (CRoaring 5.5.5 `roaring64_bitmap_t`) | 64 | no `run_optimize`: the container mix Velox writes |
| `croaring64_run` | same, then `run_optimize()` | 64 | the step iceberg-cpp takes before serialising (below) |
| `croaring32` | `croaring::Bitmap` 2.9.0 (`roaring_bitmap_t`) | 32 | no `run_optimize` |
| `croaring32_run` | same, then `run_optimize()` | 32 | |

Every arm is built by inserting the k positions one at a time in the cell's
order (`add` / `insert`); the `_run` arms then call `run_optimize()` once,
which converts a container to a run container only where that is strictly
smaller (`scripts/dv_bounds.py` docstring, item 2). No arm calls
`shrink_to_fit`; the memory census adds `expanse_set_shrunk` and
`expanse_set32_shrunk` rows (`shrink_to_fit()` after the build) as rows of
their own, never in place of the built arm.

**Why a run-optimised arm is the realistic one.** Velox's writer emits only
array and bitmap containers (`kSerialCookieNoRun`, `DeletionVectorWriter.cpp:37`;
`.h:103-104`), while its reader accepts run containers
(`DeletionVectorReader.cpp:34-35`, `:242-243`; `RoaringBitmapView.h:77`).
iceberg-cpp's `RoaringPositionBitmap::Optimize()` applies run-length encoding
to the containers where that is more compact
(https://cpp.iceberg.apache.org/api/classiceberg_1_1RoaringPositionBitmap.html).
That Iceberg's Java writer does the same before `serialize` is stated only by
a secondary source read here (DataDog iceberg-go's `table/dv` documentation,
https://pkg.go.dev/github.com/DataDog/iceberg-go/table/dv) and is
**unverified** against the Java source. Both container mixes are measured.

**Integration.** `croaring` 2.9.0 and `croaring-sys` 5.5.5 (Apache-2.0, exact
pins) compile CRoaring's amalgamation with `cc` at the profile's opt level and
no `-march`, as the Rust arms are built; CRoaring's own run-time ISA dispatch
is left as a consumer gets it. They live in a detached bench-only crate,
`crates/expanse-croaring-bench`, outside the root workspace for the reason
`expanse-dns-bench` is (its `Cargo.toml` states it; in addition `croaring`
2.9 declares `rust-version = "1.95.0"`, above the workspace floor). The
`roaring-rs` arms are in the same binary, so all eight arms share one
process, one allocator and one build profile.

### 7.4 Metrics and instruments

1. **Bytes per position (memory census, `dv_memory`).** Exact; nothing is
   timed. Rust arms: the `Layout::size` of every live allocation, from a
   `GlobalAlloc` hook. CRoaring arms: CRoaring's memory hook
   (`roaring_init_memory_hook`), installed before any CRoaring allocation,
   counting the size each call requested; the hook's own size header is not
   counted, so both instruments count requested bytes (the `dns_c_memory`
   convention). The hook's counters must read zero before each CRoaring
   build and zero after the drop, or the run fails. Secondary columns:
   `ExpanseSet::mem_used()`, and each Roaring arm's portable serialized size
   (`get_serialized_size_in_bytes::<Portable>`, `serialized_size()`).
2. **Build (`dv_latency`).** ns per position to insert the k positions into
   an empty structure in the cell's order, plus `run_optimize()` for the
   `_run` arms. The timed pass keeps each repetition's structure in a vector
   reserved before the window and drops them after it (AGENTS.md §8.6).
3. **Membership probe (`dv_latency`).** 2m probes, m = min(k, 131072): m hits
   drawn uniformly with replacement from the present positions
   (`HIT_SEED`), and m misses drawn **from the same generator** on a separate
   stream (`MISS_SEED`) and rejected on membership — further uniform draws
   for `sparse`, positions of further runs for `clustered`, and the
   continuation `[k, k + m)` of the append stream for `prefix` — permuted
   together (`PROBE_SEED`). Exactly 50% hit. ns per probe.
4. **Ordered iteration (`dv_latency`).** Every position in ascending order,
   folded into a sink. ns per position. Each arm is read by its library's
   whole-set read: the Rust iterators for `ExpanseSet`, `ExpanseSet32` and
   `roaring-rs`, and CRoaring's batch read (`next_many`, which calls
   `roaring_uint32_iterator_read` / `roaring64_iterator_read`, 256 values a
   call) for the `croaring` arms, because its per-value iterator crosses the
   FFI boundary once per value and a C consumer would not read that way. The
   arms therefore differ in read interface, and the shape table says so.

Timed cells follow `dns_names`' protocol: one round per process, arm order
rotated by the round, one discarded warm-up pass per arm calibrating the
repetitions to a 20 ms window, 12 round processes on the reference host
(3 under `--quick`), each in its own load window, and every paired ratio
reported as the geometric mean of per-round ratios with a BCa 95% interval
on the per-round log ratios (2000 resamples). Pairs: `expanse_set` over each
64-bit and each CRoaring arm; `expanse_set32` over `roaring_rs`,
`croaring32` and `croaring32_run`; `croaring32_run` over `croaring32`; and
`croaring64` over `croaring32`.

### 7.5 What the bounds module predicts exactly (instrument checks)

These are deterministic and evaluated on every run; a failure stops the
runner rather than becoming a finding about a structure.

- **K1.** The Rust generator reproduces `dv_bounds.gen_positions` on every
  cell: equal `fingerprint` (count, sum, xor fold).
- **K2.** CRoaring's portable size equals `dv_bounds` on every cell and
  order, for `croaring32` (`roaring32_portable_bytes(run=False)`),
  `croaring32_run` (`run=True`), `croaring64` and `croaring64_run`
  (`roaring64_portable_bytes`). `croaring64`'s size is also the body Velox's
  writer emits for the same positions (`velox_dv_body_bytes`).
- **K3.** `roaring_rs`'s `serialized_size()` equals `croaring32`'s portable
  size (both write the no-run portable layout).
- **K4.** `expanse_set`'s `mem_used()` is at least
  `expanse_full_block_floor` on every cell, and identical in both orders.

### 7.6 Predictions (memory: exact counts, so a verdict is a comparison)

| ID | Prediction | Basis |
|---|---|---|
| M1 | `croaring32_run` and `croaring32` request **identical** bytes on all six `sparse` cells, in both orders; likewise `croaring64_run` and `croaring64` | Derived: no sparse cell has a container `run_optimize` converts (`dv_bounds.py` table, column `run_cont` = 0; `run_optimize_converts_uniform` is false at 0.1–10%) |
| M2 | `expanse_set` requests **more** bytes than `croaring32_run` on all six `prefix` cells and on both `clustered` L = 1024 cells at R = 10⁷ | Derived in part: `expanse_set` is bounded below by 16 B per whole 256-block (`expanse_full_block_floor`: 624–312,496 B on these cells), while a one-run container serialises to 6 B per 2¹⁶ positions. CRoaring's in-memory per-container overhead (structs, array capacity) is **assumed** small beside that; the census measures it |
| M3 | On `prefix` f ∈ {10%, 50%} (four cells), `expanse_set` requests **fewer** bytes than `croaring32` (the no-run container mix Velox writes) | Derived in part: a full 2¹⁶ span is one 8,192-byte bitmap container in Roaring, and in the trie one `BranchU` of 256 `FullExpanse` edges, 4,096 B of edges. Node headers and the trie allocator's page slack are **not** derived; this is the contest the cell decides |
| M4 | `expanse_set` requests **more** bytes than `croaring32` on all six `sparse` cells | Expected loss, as for Pillar 3's sparse cells (§2.3): a lone position in an array container costs 2 B; a trie key costs leaf and branch space. Magnitude not predicted |
| M5 | `expanse_set32` requests **fewer** bytes than `expanse_set` on every cell, in both orders | Assumed from the 8-byte `Edge32` against the 16-byte `Edge`; the leaf layouts differ too and are not derived |
| M6 | `roaring_rs_treemap` and `croaring64` request **more** bytes than `croaring32_run` on every `prefix` and `clustered` cell | Derived: neither has run containers, and `dv_bounds` lists at least one container `run_optimize` converts on each of those cells (column `run_cont` ≥ 1) |

### 7.7 Predictions (timed)

No measurement of these structures on these shapes exists in this
repository, so no timed direction below rests on one. Three are stated, each
from a mechanism that is itself unmeasured; every other timed cell is
reported as exploratory, with its interval, and no claim is made from it
until two runs agree (`docs/BENCHMARKING.md` rule 18).

| ID | Prediction | Mechanism (hypothesis) |
|---|---|---|
| T1 | Iteration: `croaring32_run` is faster per position than `expanse_set` on the six `prefix` cells | a run container's batch read writes consecutive values with no per-value lookup; the trie iterator yields one key per `next()` call |
| T2 | Build: `shuffled` is slower than `sorted` for `croaring32` on both `sparse` f = 10% cells | a shuffled insert into an array container shifts the array's tail; a sorted one appends |
| T3 | Build: `croaring32_run` over `croaring32` is above 1 on every cell | `run_optimize` scans every container once, after the same inserts |

### 7.8 Verdicts

- **Memory (M1–M6) and instrument checks (K1–K4):** exact. A prediction is
  `CONFIRMED` on a cell when its comparison holds and `REFUTED` when it does
  not; a prediction over several cells is reported per cell, never as a
  majority. A K1–K4 failure stops the runner.
- **Timed (T1–T3 and the exploratory cells):** a ratio is `faster` when its
  BCa 95% interval lies wholly below 1, `slower` when wholly above, and
  `BOUNDARY_RESULT` otherwise. A prediction is `CONFIRMED` only when two
  reference-host runs both put it on the predicted side, `REFUTED` when both
  put it on the other, and `INCONCLUSIVE` otherwise.
- **Admissibility:** wall-clock figures are published only from the
  reference host under the bench lock and the P-core pin, with per-process
  load windows (AGENTS.md §8.17). A laptop run is a diagnostic: its memory
  census is exact and may be published with its host and commit; its
  timings are not.

### 7.9 Expected losses, stated now

`expanse_set` is expected to lose bytes to `croaring32` on every `sparse`
cell (M4) and to `croaring32_run` on every run-shaped cell named in M2: the
first because of per-key trie overhead at low density, the second because a
run container is a constant-size record per run while the trie's smallest
record for a full block is a 16-byte edge. The cells this design can win are
M3's, against the no-run form Velox writes today; the cells it is expected to
lose are published beside them.

### 7.10 Amendment A1 (after the first census, so not a pre-registration)

The first census (laptop, harness commit `220b2eeb`) passed K1, K2, K3 and
K4's floor clause on every cell, and failed K4's second clause —
`expanse_set`'s `mem_used()` identical in both orders — on 7 of 20 cells
(all six `prefix` cells and `clustered` f = 10%, L = 1024 at 10⁷ rows). The
clause rested on `crates/expanse/tests/test_mem_used_order_invariant.rs`,
whose doc comment states the invariant for the key sets it pins; these sets
are outside them. A minimal case outside this harness: 257 positions
`[0, 257)` inserted ascending give `mem_used()` 192, inserted shuffled or
descending 128 (`ExpanseSet`, same build). The cause is not investigated
here.

So the order clause of §7.5 K4 was an assumption, and the census refutes it.
**Change, made after seeing the data:** the clause is recorded per cell as
`K4b` (`CONFIRMED` / `REFUTED`) in `memory_predictions` instead of stopping
the runner. K1–K3 and K4's floor clause stay fatal: they are what establish
that the harness measured the sets `dv_bounds` predicts, and they passed. No
other threshold, cell or prediction changed. The text of §7.1–§7.9 is left
as it was written.

### 7.11 Results against §7.5–§7.8 (after the runs, so not a pre-registration)

Two reference-host runs at commit `bc0d3125`, each one `run_all.py --dv`
under the bench lock and the P-core pin (CPUs 0–15), 12 round processes for
the timed cells *(measured: 12th Gen Intel Core i9-12900F, 24 threads, 30 MiB
L3, Linux 6.8.0-138-generic; commit `bc0d3125`; run 1
`results/baseline_dv_latency.json` and `results/baseline_dv_memory.json`,
https://github.com/orieg/expanse/actions/runs/48152422749; run 2
`results/baseline_dv_latency_run2.json` and
`results/baseline_dv_memory_run2.json`,
https://github.com/orieg/expanse/actions/runs/48175075204; workloads:
`search_dv_latency`, `search_dv_memory`)*. The runs did not overlap; each
run's host activity log recorded at most 0.07 (run 1) and 0.04 (run 2)
core-equivalents of foreign load.

**Memory (§7.5, §7.6).** Both reference-host censuses are identical to each
other and to the laptop census of §7.10 (`results/census_dv_memory_m1.json`,
commit `30fa04ad`; no file under `crates/` differs between the two commits):
the same requested bytes, allocation count, `mem_used()` and portable size on
all 400 rows, and the same verdict on every one of the 176
`memory_predictions` entries. So the counts are: K1–K3 and K4's floor hold on
all 20 cells; K4b is refuted on the same 7 cells as on the laptop (amendment
A1, tracked in #1918); M1 24/24, M2 16/16, M4 12/12 and M6 56/56 confirmed;
M3 confirmed on 2 and refuted on 6; M5 confirmed on 33 and refuted on 7. The
per-cell statements in README Pillar 4 hold for all three censuses.

**Correction after these censuses (#1918).** The K4b refutation traced to the
insert path: a full `LeafBitmap1` that an ascending build filled while it
still skipped levels kept its 64-byte node when a later insert split it down
to level 1, where a build that filled it in place holds a `FullExpanse` edge
and no node. The engine now converts it at the split
(`mutate::fold_full_split_child`), so the sorted `expanse_set` builds of these
censuses are no longer what the engine produces. Their `mem_used()` and
requested-byte figures, and the K4b verdicts, are pending re-run (#1918, #332);
the artifacts are left as measured.

**Timed (§7.7), by §7.8's rule** (`CONFIRMED` only when both runs put a cell
on the predicted side):

| ID | Cells | Run 1 | Run 2 | Verdict |
|---|--:|---|---|---|
| T1 | 6 | 6 `faster` | 6 `faster` | **CONFIRMED** on 6 of 6 |
| T2 | 2 | 2 `slower` | 2 `slower` | **CONFIRMED** on 2 of 2 |
| T3 | 40 | 33 `slower`, 7 `BOUNDARY_RESULT` | 31 `slower`, 9 `BOUNDARY_RESULT` | **CONFIRMED** on 28; **INCONCLUSIVE** on 12; refuted on none |

- T1, `croaring32_run` / `expanse_set`, iteration: points 0.114–0.126 in both
  runs, every BCa 95% interval inside [0.113, 0.130].
- T2, `croaring32` shuffled / sorted build, `sparse` 10%: 10⁶ rows
  9.18 [9.11, 9.24] (run 1) and 9.21 [9.14, 9.27] (run 2); 10⁷ rows
  12.89 [12.83, 12.94] and 12.91 [12.87, 12.96].
- T3, `croaring32_run` / `croaring32` build: on the 28 confirmed cells the
  points are 1.003–1.194 across both runs. The 12 INCONCLUSIVE cells, each
  with every point in [0.989, 1.012]:
  - `BOUNDARY_RESULT` in both runs (4): 10⁶ rows `sparse` 0.1%, 1% and 10%,
    shuffled; 10⁷ rows `prefix` 50%, sorted.
  - in run 1 only (3): 10⁶ rows `clustered` 10% L = 1024, shuffled; 10⁷ rows
    `prefix` 10%, sorted; 10⁷ rows `sparse` 1%, sorted.
  - in run 2 only (5): 10⁶ rows `prefix` 50%, sorted and shuffled; 10⁷ rows
    `prefix` 1%, 10% and 50%, shuffled.

T3 predicted `run_optimize()` would make every build slower; where it
resolves, the cost is at most 19.4% of the build, and on the cells it does
not resolve it is within about ±1.2% of zero. The mechanisms in §7.7's table
were not measured by these runs, so the confirmations establish the
directions, not the stated causes.

**Exploratory cells.** Across the ten pairs of §7.4 (800 ratios per run), no
ratio is `faster` in one run and `slower` in the other; 16 are
`BOUNDARY_RESULT` in one run only and 12 in both. The primary comparisons,
`expanse_set` over `croaring32` and over `croaring32_run`, are tabulated per
cell in README Pillar 4. They are reported as observations: none was
pre-registered as a prediction.
