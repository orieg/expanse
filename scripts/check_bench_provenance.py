#!/usr/bin/env python3
"""Committed benchmark artifacts must carry the fields that make them recomputable (#732).

The defect this pins: `hot_comparison`'s and `art_comparison`'s runners took one
load average per phase and kept no raw rows, and `hashbrown_comparison`,
`redis_zset_engine` and `search_inverted_index` took no load snapshot at all. A
reader of those artifacts cannot recompute a published median or ratio, cannot
tell what the ratio column *is*, cannot see the host's frequency governor or
huge-page mode, and cannot tell whether another process was resident while the
numbers were taken. Only `masstree_comparison` published all of it.

`scripts/bench_provenance.py` is that code, shared. This gate is what stops the
fields dropping back out (AGENTS.md section 8.12).

## What is required, and of which artifacts

Every committed `docs/benchmarks/*/results/` artifact whose name matches one of
`ARTIFACT_GLOBS` — the `baseline_*` sweeps, the `ablation*` interventional
arms measured against them, the `ordered_readers_*`, `count_cells_*` and `branchu_band_*` sweeps, the `padded_*`
`lock-padded` comparisons, the `sizing*` pre-registration sizing sweeps and the
`gate_*` evaluations of a pre-registered gate — must carry `provenance.host`,
`provenance.estimators`, load snapshots with a busy-CPU delta and per-cell
`rounds_raw`, **unless it is grandfathered below**.

Seven repository-root artifacts are governed as well, under a relative path
prefixed `results/`: `results/baseline_comparative.json`, the `compare`
suite's pair `results/baseline_compare.json` / `results/baseline_compare_run2.json`
and its trie-adversarial pair `results/baseline_compare_adversarial.json` /
`results/baseline_compare_adversarial_run2.json` (#1693),
the criterion harvests `scripts/bench_baseline.py` writes, and the pair
`results/baseline_vs_libjudy.json` / `results/baseline_vs_libjudy_run2.json`,
the paired-ratio series of `bench_vs_libjudy` (#1214), folded by
`scripts/harvest_vs_libjudy.py` (#1662). Their cells are not under
a `CELL_KEYS` key: a harvest keeps its arms under `arms`, each with its
per-iteration `samples_ns`, and the vs-libjudy series under `series`, each with
its per-round `ratios` — the raw rows a published interval is recomputed from,
so they stand in for `rounds_raw` there (`ROOT_CELL_KEYS`).

Grandfathering is by explicit entry, not by a date or a commit comparison: an
artifact is listed with the commit it was measured at, and the gate fails if
the file on disk carries a *different* commit — that is, if it was re-measured
and not brought up to standard. So an old artifact stays legal until someone
re-runs its suite, and the re-run cannot land without the fields. Removing an
entry is a deliberate, reviewable edit; adding one requires saying why.

A `rounds_raw` requirement is only meaningful where a cell has rounds. Memory
and census artifacts are exact byte counts with no rounds and no interval
(section 8.4), so they are required to carry `host` and `estimators` and are
exempt from `rounds_raw`; the exemption is per artifact and stated, never
inferred from the file being empty of them.

## The concurrent artifacts owe attribution as well (#568 Step 0)

A concurrent sweep's busy-CPU delta is the sweep's own threads — 5.7
core-equivalents on the reference host — so it cannot say whether anything else
was resident, and `scaling_governor` read from `cpu0` cannot say what governor
the other fifteen pinned CPUs ran under. Every `baseline_concurrent*.json` must
therefore carry, per throughput and health cell, `load.foreign_busy_cpus` — the
host's busy CPU over that cell minus the runner's own children's, a number and
never `None` — and `provenance.host.scaling_governor_by_cpu` with the pin set it
was read for. The four artifacts measured before the runners recorded these are
grandfathered by the same commit-pinned mechanism: re-measure at another commit
and the fields are required.

## Writer-scaling cells ran one process each (METHODOLOGY.md §15, #930)

`writer_scaling.py` ran every W cell of a round in one harness process, and
process-wide state carried from one cell into the next moved a cell's
throughput with the cell before it. Every timed cell now runs in a process of
its own, and the artifact says so: every `*writer_scaling*` artifact under
`concurrency/results/` must carry `provenance.cell_isolation == "process"`.
The artifacts measured before the change are grandfathered by the same
commit-pinned mechanism as above, in `CELL_ISOLATION_GRANDFATHERED`: re-measure
one at another commit and the field is required, so a re-run cannot land from
multi-cell processes.

## Which construction produced an interval (#880, #882)

`scripts/bca_bootstrap.py` can now say whether a defensive clamp bound an
interval: `bca_bootstrap_ci_with_method` / `bca_bootstrap_ratio_ci_with_method`
return a fourth value from the `CI_METHOD_*` vocabulary. #882 landed the
capability and converted one harvester; the rest kept the three-value entry
point, so for their cells "this is a BCa interval" stayed an assumption a reader
makes rather than something the artifact states.

A fourth return value callers may ignore is exactly the shape that drifts, and
it drifted inside one PR: `scripts/fit_usl.py` still unpacked two values from
`_bca_from_distribution`, so after #882 its `try` raised `ValueError` on every
call and every interval silently became the plain-percentile fallback. So this
gate carries a producer census:

  - every module that imports `bca_bootstrap` is named in exactly one of
    `CI_METHOD_PRODUCERS` or `CI_METHOD_EXEMPT` — a new interval producer cannot
    appear without saying which it is;
  - a producer calls the `*_with_method` entry points and not the bare
    three-value ones (waivable per line, with a stated reason, for the one
    legitimate use: asserting that both paths agree), does not discard the
    fourth value, and writes the label out once per call site that binds it —
    counted per site, because a file-wide "does `ci_method` appear anywhere"
    check stays green when one site of three stops recording it;
  - and an artifact that records the label for one interval records it for all
    of them — partial adoption is how a field drops back out of half a schema.

The committed artifacts are NOT relabelled. Their intervals can be recomputed
from `rounds_raw`, but only after restoring CPython's pre-3.12 `sum()`
accumulation (3.12 gave it Neumaier compensation, which moves `theta_hat` by a
ULP and with it the selected percentile index). Backfilling would mean
committing a second accumulation path for the estimator — the duplication #880
removed — to add a field whose derived value is `bca` on every cell. Artifacts
gain the label at their next re-run, which the census is what guarantees.

Usage:
  python3 scripts/check_bench_provenance.py
  python3 scripts/check_bench_provenance.py --self-test
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
BENCH = REPO_ROOT / "docs" / "benchmarks"
RESULTS = REPO_ROOT / "results"

# Repository-root artifacts this gate governs (#1214). They publish wall-clock
# intervals the suite READMEs and `docs/BENCHMARKING.md` cite, so a re-run owes
# what a suite artifact owes. Named, not globbed: `results/` also holds
# Callgrind counts, fuel counts and pin-exposure diagnostics, which have no
# load window to carry. The relative path a finding names is `results/<name>`.
ROOT_ARTIFACTS = ("baseline_comparative.json", "baseline_compare.json",
                  "baseline_compare_run2.json", "baseline_compare_adversarial.json",
                  "baseline_compare_adversarial_run2.json", "baseline_vs_libjudy.json",
                  "baseline_vs_libjudy_run2.json", "baseline_compare_set_build_1686.json",
                  "baseline_compare_set_build_1686_run2.json",
                  "baseline_batch_lookup_lockstep_run1.json",
                  "baseline_batch_lookup_lockstep_run2.json",
                  "baseline_batch_lookup_nohint_run1.json",
                  "baseline_batch_lookup_nohint_run2.json",
                  "baseline_batch_lookup_switch_run1.json",
                  "baseline_batch_lookup_switch_run2.json")
ROOT_PREFIX = "results/"

# The cell lists of a root artifact, and the raw rows each cell carries in
# place of `rounds_raw`: a criterion arm's per-iteration samples, and a
# vs-libjudy series' per-round paired ratios. Either recomputes the interval
# published beside it, which is what `rounds_raw` is required for.
ROOT_CELL_KEYS = {"arms": "samples_ns", "series": "ratios"}

# --------------------------------------------------------------------------
# the construction-label producer census (#880)
# --------------------------------------------------------------------------

# Directories swept for modules that import `bca_bootstrap`. A producer that
# lives outside them would not be discovered, so the list is deliberately the
# whole of the tooling and suite-driver tree rather than the files known today.
CI_METHOD_ROOTS = ("scripts", "docs/benchmarks", "bindings", "integrations", "crates")

# Modules that turn samples into a published interval. Each must reach the
# shared estimator through `*_with_method`, keep the fourth value, and name
# `ci_method` in what it writes.
CI_METHOD_PRODUCERS = {
    # The #1096 D2 evaluator: each clause's interval is recorded with its
    # `ci_method`.
    "scripts/patricia_d2_bounds.py",
    # The #1257 W3 encoding timing: per-arm intervals and paired per-round
    # ratios, each recorded with its `ci_method`.
    "scripts/leaf_layout_timing.py",
    # bench_vs_libjudy (#1662): BCa per paired-ratio series, with its `ci_method`.
    "scripts/harvest_vs_libjudy.py",
    "docs/benchmarks/art_comparison/scripts/recompute_and_patch_json.py",
    "docs/benchmarks/concurrency/scripts/ablations.py",
    "docs/benchmarks/concurrency/scripts/mixed_concurrency.py",
    "docs/benchmarks/concurrency/scripts/reclaim_stall.py",
    # METHODOLOGY.md §44 (#1586): per-cell intervals over rounds, the S1/M1
    # intervals and the paired len-control deltas, each with its `ci_method`.
    "docs/benchmarks/concurrency/scripts/strmap_poll_stall.py",
    # METHODOLOGY.md §50 (#1613 lever (b)): the paired T_head / T_base per W,
    # returned with its `ci_method`.
    "scripts/strmap_stall_bounds.py",
    # METHODOLOGY.md §25 (#1270): the injected/control ratio per cell and level.
    "docs/benchmarks/concurrency/scripts/host_guard_sensitivity.py",
    # The #1191 AArch64 default-vs-+rcpc A/B: per-cell paired ratios.
    "docs/benchmarks/concurrency/scripts/rcpc_ab.py",
    # METHODOLOGY.md §26 (#1280): the optimistic blob removal's two-sample
    # build ratios, each recorded with its `ci_method`.
    "docs/benchmarks/concurrency/scripts/blob_remove_gate.py",
    # README §11.8's paired throughput ratio: the interval goes into the README
    # table, which names the construction whenever it is not BCa.
    "docs/benchmarks/concurrency/scripts/tables.py",
    "docs/benchmarks/concurrency/scripts/writer_scaling.py",
    "docs/benchmarks/concurrency/scripts/ycsb_concurrent.py",
    # The hashbrown pillars' per-arm and paired per-round ratio intervals
    # (native, tail latency, key distributions).
    "docs/benchmarks/hashbrown_comparison/scripts/run_all.py",
    # The DNS-shaped key suite (#1800): paired per-round ratios and S(W), each
    # written with its `ci_method`.
    "docs/benchmarks/dns_names/scripts/run_all.py",
    # The inverted-index deletion-vector cells (search_inverted_index
    # METHODOLOGY section 7): paired per-round ratios, each with its `ci_method`.
    "docs/benchmarks/search_inverted_index/scripts/run_dv.py",
    "docs/benchmarks/hot_comparison/scripts/run_all.py",
    "docs/benchmarks/hot_comparison/scripts/run_strings.py",
    "docs/benchmarks/masstree_comparison/scripts/run_all.py",
    # The MariaDB OQGraph x Judy1 evaluation record (#1682): per-cell paired
    # log-ratio intervals over a run's rounds, each written with its `ci_method`.
    "docs/benchmarks/oqgraph_comparison/scripts/analyze.py",
    "docs/benchmarks/rocksdb_memtable/scripts/concurrent_read_scaling.py",
    "docs/benchmarks/rocksdb_memtable/scripts/locate_profile.py",
    "docs/benchmarks/rocksdb_memtable/scripts/single_threaded_bench.py",
    "docs/benchmarks/set_algebra/scripts/harvest_domain.py",
    # The stress-ng x Judy comparison (#1666 item 4): per-cell two-sample E/S
    # intervals over a run's rounds, each recorded with its `ci_method`.
    "docs/benchmarks/stressng_comparison/scripts/analyze.py",
    "docs/benchmarks/stressng_comparison/scripts/diag_lib_ab_analyze.py",
    "docs/benchmarks/stressng_comparison/scripts/diag_find_counters_analyze.py",
    "docs/benchmarks/stressng_comparison/scripts/diag_layout_analyze.py",
    "docs/benchmarks/stressng_comparison/scripts/diag_phase_counters_analyze.py",
    "docs/benchmarks/stressng_comparison/scripts/diag_delete_analyze.py",
    "docs/benchmarks/stressng_comparison/scripts/diag_increment_analyze.py",
    # The zmap x JudyHS evaluation record (#1681): per-arm and two-sample
    # E/S intervals over a run's rounds, printed with their construction.
    "docs/benchmarks/zmap_comparison/scripts/analyze.py",
    "scripts/compare_shift.py",
    "scripts/bench_baseline.py",
    "scripts/bench_counters.py",
    # #1682 measurement (c): the top-node skip's saving per test call, BCa
    # over interleaved process pairs, recorded with its `ci_method`.
    "scripts/colour_top_skip.py",
    # #1682 step A2: front-end node deltas over paired runs, each interval
    # recorded with its `ci_method`.
    "scripts/colour_frontend_analyze.py",
    # #1682 measurement (a): per-category top-down deltas over paired runs,
    # each interval recorded with its `ci_method`.
    "scripts/colour_topdown_analyze.py",
    "scripts/esp32_bench_harvest.py",
    # #1759: JudyLGet counter deltas over paired runs, each interval recorded
    # with its `ci_method`.
    "scripts/judyl_get_counters_analyze.py",
    "scripts/judyl_get_entry3.py",
    "scripts/judyl_get_head_vs_base.py",
    "scripts/line_transfer_matrix.py",
    "scripts/perf_counters.py",
    "scripts/pin_exposure.py",
    # The #730 reduction: per-arm intervals over committed rounds, written into
    # docs/benchmarks/concurrency/README.md §13 with their construction label.
    "scripts/reader_scaling_bounds.py",
    # The single-threaded YCSB driver (#1005): per-cell and paired-ratio
    # intervals for the hashbrown YCSB pillar and the core ycsb/ycsb_dense pair.
    "scripts/ycsb_bench.py",
}

# Importers that are not producers, each with the reason. Exemption is by
# explicit entry and never inferred from a file looking test-shaped.
CI_METHOD_EXEMPT = {
    "scripts/test_bca_bootstrap.py":
        "the estimator's own unit tests: they call the bare entry points on "
        "purpose, to pin that the three-value signatures still return what six "
        "suites' committed intervals came from",
    "scripts/fit_usl.py":
        "reaches `_bca_from_distribution` directly, which returns its label as a "
        "third value; `_ci_bounds` forwards it and `test_ci_bounds_reaches_the_"
        "shared_bca_construction` pins that",
    "docs/benchmarks/stressng_comparison/scripts/review_check.py":
        "recomputes the committed intervals to check them and writes no "
        "artifact; it compares each recomputed label with the stored "
        "`ci_method` and reports a mismatch as a problem",
}

# A bare three-value call, module-qualified or not. `_with_method` spellings do
# not match: the `(` has to follow the name immediately.
BARE_CALL = re.compile(r"(?<![\w.])(?:\w+\.)?bca_bootstrap_(?:ci|ratio_ci)\s*\(")

# A producer may call the bare entry point where that IS the point — an
# equivalence assertion between the two paths. Waived per line, by an explicit
# comment carrying the reason, within this many lines above the call.
BARE_CALL_WAIVER = "# bare-entry-point:"
BARE_CALL_WAIVER_WINDOW = 3

# The label must be written out, not just bound to a local — and counted per
# binding, because a file-wide "does the string `ci_method` appear anywhere"
# check stays green when one call site of several stops recording it. That is
# the same defect shape as a helper-level assertion that survives the call site
# dropping the call: every site is counted, so N bindings need N recordings.
#
# A recording is a dict entry under a string key (`"ci_method": ci_method`,
# including the `.update({...})` form), an assignment into a subscript
# (`cell[f"{role}_ci_method"] = ci_method`), or a `return` that carries the name
# (`scripts/pin_exposure.py`'s `_interval`, whose caller writes the key).
#
# The naming convention for the key is `<prefix>ci_method` beside
# `<prefix>ci_lower`, which is what the artifact-side pairing check reads. A
# suite whose interval is a `[lo, hi]` pair rather than two keys has no
# `ci_lower` to prefix-match and names its own key instead
# (`set_algebra`'s `ci_pooled_bca` / `ci_pooled_bca_method`).
def _recording_patterns(name: str) -> tuple[re.Pattern[str], ...]:
    n = re.escape(name)
    return (
        re.compile(r"""["'][^"'\n]*["']\s*:\s*""" + n + r"\b"),   # {"k": name}
        re.compile(r"\]\s*=\s*" + n + r"\b"),                      # obj[k] = name
        re.compile(r"\breturn\b[^\n]*\b" + n + r"\b"),             # return …, name
    )

# An assignment taking a `*_with_method` result. The LHS is captured so the
# fourth target can be checked: a `_` there is the drift this census exists for,
# and it is the one shape the interpreter cannot catch (unpacking three from
# four already raises).
WITH_METHOD_ASSIGN = re.compile(
    r"^\s*(?P<lhs>[^=\n]+?)\s*=\s*(?:\w+\.)?"
    r"bca_bootstrap_(?:ci|ratio_ci)_with_method\s*\("
)
WITH_METHOD_CALL = re.compile(
    r"(?<![\w.])(?:\w+\.)?bca_bootstrap_(?:ci|ratio_ci)_with_method\s*\("
)
IMPORTS_BCA = re.compile(r"^\s*(?:from\s+bca_bootstrap\s+import|import\s+bca_bootstrap)\b",
                         re.MULTILINE)

# Artifacts measured before the shared module existed. Key: path relative to
# `docs/benchmarks/`. Value: the `provenance.commit`(s) they were measured at —
# a tuple where more than one is legal — or None where the artifact carries no
# commit at all. Re-measuring at any *other* commit makes the gate require the
# fields.
#
# The `art_comparison` artifacts left this table when the suite was re-run at
# the scan-start fix (#745) with the shared module in the tree, and the
# `hot_comparison` single-threaded and concurrent artifacts when it was re-run
# at `0f4fd40c`:
# they now carry `host`, `estimators`, busy-CPU deltas and per-cell
# `rounds_raw`, so the gate enforces them like any other. Only the instrument
# bridge remains, and it is not re-measured by that runner.
GRANDFATHERED = {
    # Process-mode counter artifacts written before `bench_counters.py` recorded
    # host facts and load snapshots. They were outside the gate's scope until it
    # collected `counters_*.json` from every directory under results/; named
    # here so that a re-run lands the fields rather than being skipped.
    "hot_comparison/results/counters_hot_lookup_random_1m.json": ('f173f0e6',),
    "masstree_comparison/results/counters_masstree_insert_random_1m_shuffled.json": ('f173f0e6',),
    "masstree_comparison/results/counters_masstree_insert_random_1m_sorted.json": ('f173f0e6',),
    "masstree_comparison/results/counters_masstree_insert_sparse_1m_sorted.json": ('f173f0e6',),
    "masstree_comparison/results/counters_masstree_str_lookup_counter_1m.json": ('f173f0e6',),
    "masstree_comparison/results/counters_masstree_str_lookup_short_1m.json": ('f173f0e6',),
    "masstree_comparison/results/counters_strmap_hugepage_off_1m.json": ('b18688138a81005327925dd407d1056b6fe9753d',),
    "masstree_comparison/results/counters_strmap_hugepage_on_1m.json": ('b18688138a81005327925dd407d1056b6fe9753d',),
    "masstree_comparison/results/counters_strmap_vs_map_lookup_1m.json": ('43c68caa3dc66fc99b61613ec8d23caa9a5e33db',),
    "hot_comparison/results/baseline_instrument_bridge.json": ("86daaddf",),
    # Its runner (`art_comparison/scripts/run_all.py`) at b447dbc snapshotted
    # before each bench and never after the last, so the first bench's window
    # was never closed: both of its snapshots carry a null
    # `busy_cpus_since_prev` (#1214). The runner now takes a window per bench
    # process and a closing snapshot; a re-run drops this entry.
    "art_comparison/results/baseline_lookup_hit.json": ("b447dbc",),
    # redis_zset_engine, search_inverted_index — these runners took no load
    # snapshot at all before this change, and several of their artifacts are
    # bare JSON arrays. The hashbrown_comparison artifacts left this table when
    # the suite was re-run with per-round processes at 2f82cd07 (#1214).
    "redis_zset_engine/results/baseline_zadd.json": None,
    "redis_zset_engine/results/baseline_range.json": None,
    "redis_zset_engine/results/baseline_rank.json": None,
    "redis_zset_engine/results/baseline_memory.json": None,
    "search_inverted_index/results/baseline_boolean.json": None,
    "search_inverted_index/results/baseline_wand.json": None,
    "search_inverted_index/results/baseline_memory.json": None,
    # Repository-root artifacts, in scope since #1214. The criterion harvest
    # at 7ab53cc8 carries `host_description` as a string rather than a
    # `host` block, no `estimators` block, and its three load snapshots in a
    # hand-taken schema (`load_snapshots`, `busy_core_equivalents`) with no
    # `loads` series; no arm carries a load window. A re-harvest through
    # `bench_baseline.py` with the windowed driver's `--provenance-json`
    # carries all of it and drops this entry.
    "results/baseline_comparative.json": ("7ab53cc8",),
}

# A cell list under this key is a memory census: exact byte counts, no rounds
# and no interval (section 8.4). Required to carry `host` and `estimators`;
# exempt from `rounds_raw`, by a stated rule rather than inferred from the cells
# happening to lack them.
CENSUS_KEYS = {"memory"}

# Whole artifacts that are censuses, for the same reason.
NO_ROUNDS = {
    "art_comparison/results/baseline_memory.json",
    "hot_comparison/results/baseline_memory_curve.json",
    "hot_comparison/results/baseline_string_memory.json",
    "masstree_comparison/results/baseline_memory.json",
    "masstree_comparison/results/baseline_string_memory.json",
    # Requested and usable live bytes per arm and build order, one exact count
    # per cell (patricia_memory); nothing is sampled, so there are no rounds.
    "patricia_comparison/results/baseline_memory.json",
    # Run 2 of the same censuses, committed so the between-run statements in the
    # suite READMEs resolve to an artifact; same deterministic schema.
    "hot_comparison/results/baseline_memory_curve_run2.json",
    "hot_comparison/results/baseline_string_memory_run2.json",
    "masstree_comparison/results/baseline_memory_run2.json",
    "masstree_comparison/results/baseline_string_memory_run2.json",
    # Where one `perf record` per (shape, arm) placed its samples: shares of a
    # single recording, published with no interval and no ratio between runs,
    # so there are no rounds to keep. The verbatim perf text sits beside it in
    # `ms_attribution_raw/`.
    "stressng_comparison/results/diagnostic_ms_attribution_ref.json",
    # The same census for the #1680 shapes: one `perf record` per (shape, arm,
    # kind) and run, events per operation and sample shares with no interval.
    # The perf text sits beside it in `misp_attribution_raw/`.
    "stressng_comparison/results/diagnostic_misp_attribution_ref.json",
    # The same census on an engine increment's head and merge base (the #1680
    # keys-offset table, a recorded negative), one file per run; the perf text
    # sits beside them in `misp_increment_raw/`.
    "stressng_comparison/results/diagnostic_misp_increment_keyoff_ref_run1.json",
    "stressng_comparison/results/diagnostic_misp_increment_keyoff_ref_run2.json",
    # The #1680 heap-trim census: exact counts of allocator calls and program-
    # break moves per (arm, W, repeat), untimed; nothing is sampled, so there
    # are no rounds and no interval. Its cells are a dict keyed "<arm>/W<w>".
    "stressng_comparison/results/diagnostic_trim_census_m1_amd64.json",
    "stressng_comparison/results/diagnostic_trim_census_m1_arm64.json",
    # Per-process aggregates of the 4 Mi phases' [heap] frames: one record per
    # process with its counters and frame statistics, no interval and no
    # ratio, so there are no rounds to summarise. The rounds of the same
    # processes are in diagnostic_big_pfn_ref_run{1,2}.json.
    "stressng_comparison/results/diagnostic_big_pfn_ref_aggregates.json",
    # Per-repetition records of the 4 Mi phases repeated in one process:
    # counters, CPUs and frame counts per repetition, no interval and no
    # ratio. The rounds of the same processes are in
    # diagnostic_big_pf_ref_run{1,2}.json.
    "stressng_comparison/results/diagnostic_big_pf_ref_reps.json",
}

# The comparative suites this gate governs: the ones whose runners drive an
# Expanse arm against a competitor and publish a ratio. Other suites under
# `docs/benchmarks/` (on-device, fuel-counted, single-arm) have their own
# instruments and are not in scope for #732.
SUITES = (
    "art_comparison", "hot_comparison", "hashbrown_comparison",
    "redis_zset_engine", "search_inverted_index", "masstree_comparison",
    "rocksdb_memtable", "concurrency",
    # The core single-threaded YCSB pair (`benches/ycsb.rs`, `ycsb_dense.rs`).
    # Its table resolved to a CI run and to no committed artifact; the directory
    # is named here before the first artifact lands so that artifact is judged
    # by this gate from its first commit (#1005). `scripts/ycsb_bench.py`'s
    # self-test fails if this entry is removed.
    "ycsb",
    # Expanse vs patricia_tree / fast_radix_trie / qp-trie; its first artifacts
    # land with the suite, so they are judged from the first commit.
    "patricia_comparison",
    # stress-ng as a libJudy consumer, stock vs Expanse by library swap (#1666
    # item 4): the pre-registered pair and the old-vs-new library diagnostic.
    "stressng_comparison",
    # `ExpanseOrderedBytesMap` vs BTreeMap and qp-trie on DNS-shaped keys
    # (#1800); its first artifacts land with the suite.
    "dns_names",
)

# The artifact filename families this gate governs, in a suite's `results/`
# directory and in its `multi_writer_olc/`, `step0/`, `at_6f8d6ba5/`, `at_c746f9a5/` and `at_929574b5/`
# subdirectories (`step0/` holds the frozen `a1982ff2` concurrent pair #568
# Step 0 and the METHODOLOGY §8 gate read; `at_6f8d6ba5/` holds the concurrent
# pair the FFI suites published before the `929574b5` re-measurement, which
# `scripts/reader_scaling_bounds.py` and both suites' table generators read;
# `masstree_comparison/results/at_929574b5/` holds the pair it published before
# the design-B re-measurement at `c1b604ad`).
#
# `baseline_*` is a sweep. `ablation*` is the interventional arm measured
# against one (section 8.20): it publishes a wall-clock ratio of a variant
# against the default, so it is a comparative artifact under section 8.17
# exactly like the sweep it is compared to, and a published wall-clock result
# without its load snapshot is inadmissible. `baseline_*` alone missed every
# one of them.
#
# The `ablation*` glob is deliberately wide enough for both spellings on disk:
#   - `ablation_<mechanism>_writer_scaling[_run2].json` — the #568 writer-scaling
#     ablations, whose Hypothesis D verdicts are published in
#     `docs/benchmarks/concurrency/README.md`. Same shape as the `baseline_*`
#     sweeps: a `throughput` cell list plus `provenance`.
#   - `ablations.json` / `ablations_str.json` — the older #789 feature
#     ablations, a different and older shape (cells under `cells`).
# Both families carry host, estimators, busy-CPU deltas and per-cell
# `rounds_raw` today, so neither is grandfathered and the older shape is
# covered rather than excluded.
#
# `ordered_readers_*` is the #900 ordered-read sweep
# (`docs/benchmarks/concurrency/METHODOLOGY.md` §12.4). It publishes P12.5's
# wall-clock ratio, so it is comparative in the same sense; its name also
# carries `writer_scaling`, so it owes the concurrent attribution.
#
# `padded_*` is the `writer_scaling_padded` suite: the `lock-padded` build
# against the default, the same interventional C(W) comparison as an
# `ablation*` artifact under a name the `ablation*` glob does not match. Its
# re-runs for #930 are committed as `padded_writer_scaling_<commit>[_run2].json`
# and publish verdicts in `docs/benchmarks/concurrency/README.md` §11.7.
#
# `combined_*` is the build carrying both `ablation-sharded-alloc` and
# `lock-padded` against the default, from the #930 one-process-per-cell re-run
# (`combined_alloc_padded_writer_scaling_<commit>[_run2].json`, README §11.8):
# the same comparison again, under a name no other glob matches.
#
# `sizing*` is a sweep committed as a pre-registration's sizing input rather
# than as a published result: #958's four `sizing958_writer_scaling_*` runs,
# whose per-round spread sets METHODOLOGY.md §14's round count and whose W = 8
# levels §14.2 quotes. A sizing input is a wall-clock measurement a registered
# number rests on, so it owes the same load snapshots and raw rounds, and none
# of the other globs matches its name.
#
# `diagnostic_*` is the `writer_scaling_diagnostic` suite: a writer-scaling
# sweep with its PMU frequency-droop pass and its `perf c2c` pass. README
# §11.9's contention ranking and droop intervals are read from
# `diagnostic_writer_scaling_<commit>[_run2].json` by `scripts/c2c_ranking.py`,
# and the droop is a wall-clock-derived interval published beside the sweep's
# C(W), so the artifact owes what a sweep owes. None of the other globs matches
# the name.
# README §16's per-wrapper contention ranking is read from
# `c2c_<arm>_writer_scaling_<commit>[_run2].json` by `scripts/c2c_ranking.py`.
# Those artifacts carry the same writer-scaling sweep and the same PMU droop
# intervals as a `diagnostic_*` run, under a name none of the globs above
# matches — the `padded_*` and `combined_*` hole again, one suite later.
ARTIFACT_GLOBS = ("baseline_*.json", "ablation*.json", "ordered_readers_*.json", "count_cells_*.json",
                  "branchu_band_*.json", "padded_*.json", "combined_*.json", "sizing*.json",
                  "diagnostic_*.json", "c2c_*.json", "gate_*.json")

# Keys under which an artifact holds its cells. `throughput_variant` is the
# ablation artifacts' variant arm — the half of the comparison that is not the
# default — and owes its rounds like the `throughput` arm it is divided by.
CELL_KEYS = ("cells", "results", "throughput", "throughput_variant",
             "health", "latency", "memory")

# Concurrent artifacts measured before the runners took a load snapshot per
# cell with the runner's own child CPU split out, and read the governor of
# every pinned CPU (#568 Step 0). Same mechanism as GRANDFATHERED: the entry
# names the commit, and a re-measurement at any other commit must carry
# `load.foreign_busy_cpus` on every throughput and health cell and
# `host.scaling_governor_by_cpu`. Both runs of each suite are listed because
# rule 18 commits both.
# Empty since the four concurrent artifacts were re-measured at a1982ff2 with
# per-cell attribution (#568 Step 0); the mechanism stays for the next artifact
# that predates a field.
ATTRIBUTION_GRANDFATHERED: dict[str, tuple[str, ...]] = {}

# METHODOLOGY.md §15: a writer-scaling artifact says its timed cells ran one
# harness process each. The concurrency suite's `*writer_scaling*` artifacts
# are in scope; the value is exact, because a multi-cell process is the defect.
CELL_ISOLATION_SUITE = "concurrency"
CELL_ISOLATION_NAME_PART = "writer_scaling"
CELL_ISOLATION_VALUE = "process"

# Writer-scaling artifacts measured before the driver ran one process per timed
# cell, pinned to the commit each was measured at. Their timed cells shared a
# process with the cells before them (the throughput and comparison passes); the
# two ordered-reader artifacts already ran one process per cell but predate the
# field. A re-measurement at any other commit must carry the field; removing an
# entry is a deliberate edit.
CELL_ISOLATION_GRANDFATHERED: dict[str, tuple[str, ...]] = {
    "concurrency/results/ablation_alloc_writer_scaling.json": ("e0b287f2",),
    # Selected since the `diagnostic_*` glob; measured before the driver ran one
    # process per timed cell, and published nowhere since the ac8f1c6d runs.
    "concurrency/results/diagnostic_writer_scaling.json": ("1f465728",),
    "concurrency/results/ablation_alloc_writer_scaling_726b01fc.json": ("726b01fc",),
    "concurrency/results/ablation_alloc_writer_scaling_726b01fc_run2.json": ("726b01fc",),
    "concurrency/results/ablation_epoch_writer_scaling.json": ("4f94d0d1",),
    "concurrency/results/ablation_epoch_writer_scaling_post4e.json": ("1f465728",),
    "concurrency/results/ablation_epoch_writer_scaling_post4e_run2.json": ("1f465728",),
    "concurrency/results/ablation_freelist_writer_scaling.json": ("83a9a3f0",),
    "concurrency/results/ablation_freelist_writer_scaling_post4e.json": ("1f465728",),
    "concurrency/results/ablation_freelist_writer_scaling_run2.json": ("83a9a3f0",),
    "concurrency/results/ablation_unstriped_freelist_writer_scaling.json": ("5cf94b17",),
    "concurrency/results/ablation_unstriped_freelist_writer_scaling_run2.json": ("5cf94b17",),
    "concurrency/results/baseline_writer_scaling.json": ("10ce2f9d",),
    "concurrency/results/baseline_writer_scaling_4b_run1.json": ("b1f1520a",),
    "concurrency/results/baseline_writer_scaling_4b_run2.json": ("b1f1520a",),
    "concurrency/results/baseline_writer_scaling_phase4e_run2.json": ("10ce2f9d",),
    "concurrency/results/baseline_writer_scaling_run2.json": ("83a9a3f0",),
    "concurrency/results/ordered_readers_writer_scaling.json": ("5228fc3a",),
    "concurrency/results/ordered_readers_writer_scaling_run2.json": ("5228fc3a",),
    "concurrency/results/padded_writer_scaling_726b01fc.json": ("726b01fc",),
    "concurrency/results/padded_writer_scaling_726b01fc_run2.json": ("726b01fc",),
}

# The cell lists in a concurrent artifact that are timed or counted under
# thread load, and so owe a per-cell attribution. `memory` there is a
# single-writer build-only census (section 8.4) and does not.
# `throughput_variant` is an ablation's interventional arm, measured under the
# same thread load as the default arm it is divided by.
ATTRIBUTED_CELL_KEYS = ("throughput", "throughput_variant", "health")

# Name parts that mark an artifact concurrent: its cells were measured with
# more than one thread running, so #568 Step 0's per-cell attribution applies
# — every timed cell says how much foreign CPU was on the host while it ran,
# and the host block says which governor each pinned CPU was under.
#
# Two families qualify, and matching only the first left the second unchecked:
#   - `baseline_concurrent*` — the FFI reader/writer suites.
#   - `*writer_scaling*` — the multi-writer sweep and its ablation arms, which
#     are concurrent by construction (W writers per cell) and carry every C(W)
#     verdict published in `docs/benchmarks/concurrency/README.md`.
#   - `*ycsb_concurrent*` — the concurrent YCSB suite (METHODOLOGY.md §20): T
#     threads per cell, and a quiet host is one of its void rules.
CONCURRENT_NAME_PARTS = ("baseline_concurrent", "writer_scaling", "ycsb_concurrent")


def is_concurrent(rel: str) -> bool:
    name = Path(rel).name
    return any(part in name for part in CONCURRENT_NAME_PARTS)


def is_root(rel: str) -> bool:
    """A repository-root `results/` artifact, as `rel_path` names one."""
    return rel.startswith(ROOT_PREFIX)


def rel_path(path: Path, bench: Path | None = None, results: Path | None = None) -> str:
    """The name findings and the grandfather tables use for `path`.

    A suite artifact is named relative to `docs/benchmarks/`, as it always
    was; a repository-root artifact is `results/<name>`, which no suite
    directory can produce. A path under neither raises rather than being
    given a name that matches nothing.
    """
    bench, results = bench or BENCH, results or RESULTS
    if path.is_relative_to(bench):
        return path.relative_to(bench).as_posix()
    if path.is_relative_to(results):
        return ROOT_PREFIX + path.relative_to(results).as_posix()
    raise ValueError(f"{path} is under neither docs/benchmarks/ nor results/")


def artifact_path(rel: str) -> Path:
    """The file a `rel_path` name refers to; its inverse."""
    return RESULTS / rel[len(ROOT_PREFIX):] if is_root(rel) else BENCH / rel


def raw_key(rel: str | None, key: str) -> str:
    """The raw-row key a cell under `key` owes: `rounds_raw`, or a root artifact's own."""
    if rel is not None and is_root(rel) and key in ROOT_CELL_KEYS:
        return ROOT_CELL_KEYS[key]
    return "rounds_raw"


def cell_lists(obj: dict, rel: str | None = None) -> list[tuple[str, list]]:
    keys = CELL_KEYS + (tuple(ROOT_CELL_KEYS) if rel is not None and is_root(rel) else ())
    out = []
    for k in keys:
        v = obj.get(k)
        if isinstance(v, list) and v and isinstance(v[0], dict):
            out.append((k, v))
    return out


def has_rounds(cell: dict, raw: str = "rounds_raw") -> bool:
    """Whether a cell carries its rounds (`raw` names the key they sit under).

    Directly, or in the phase objects it groups: `art_comparison`'s
    small-payload cell is one population holding a memory census and three
    timed phases, and the rounds belong to the phases. A cell that groups
    phases and carries nothing anywhere still fails.
    """
    if not isinstance(cell, dict):
        return False
    if cell.get(raw):
        return True
    return any(isinstance(v, dict) and v.get(raw) for v in cell.values())


def _number(v) -> bool:
    return isinstance(v, (int, float)) and not isinstance(v, bool)


def has_measured_window(obj: dict, rel: str | None = None) -> bool:
    """Whether some snapshot closed a measured window.

    The key alone proves nothing: `load_snapshot` writes `busy_cpus_since_prev`
    as null when it has no predecessor, off Linux, or over a window shorter
    than `MIN_WINDOW_S`, and an artifact whose every value is null records no
    host activity at all (#1214). A window counts when a later snapshot in
    `loads` carries the number, or when every cell carries it: on its own
    `load`, which is where `end_cell` puts it rather than in `loads`, or on
    every one of its round rows, where a runner that takes one window per
    round process puts it (`ycsb_bench.py`, `single_threaded_bench.py`).
    """
    loads = obj["provenance"]["loads"]
    if any(isinstance(s, dict) and _number(s.get("busy_cpus_since_prev")) for s in loads[1:]):
        return True

    # A foreign figure is host busy minus own, so a numeric one is a measured
    # window too: `mixed_concurrency.py` aggregates a cell's rounds into
    # `foreign_busy_cpus` alone.
    def measured(entry) -> bool:
        load = entry.get("load") if isinstance(entry, dict) else None
        return isinstance(load, dict) and (_number(load.get("busy_cpus_since_prev"))
                                           or _number(load.get("foreign_busy_cpus")))

    def windowed(cell) -> bool:
        rows = cell.get("rounds_raw") if isinstance(cell, dict) else None
        return measured(cell) or (isinstance(rows, list) and bool(rows)
                                  and all(measured(r) for r in rows))

    # A memory census is exact byte counts with no timed window, exempt here
    # for the reason it is exempt from `rounds_raw`.
    cells = [c for k, cl in cell_lists(obj, rel) if k not in CENSUS_KEYS for c in cl]
    return bool(cells) and all(windowed(c) for c in cells)


def window_problems(rel: str, obj: dict) -> list[str]:
    """Findings for an artifact that declares per-window load (`load_windows`).

    One closing snapshot over a whole run satisfies `has_measured_window` and
    is what #1214 set out to replace, so an artifact that says it windows its
    timed cases carries a measured host and foreign delta on every window.
    """
    windows = obj["provenance"].get("windows")
    if not isinstance(windows, list) or not windows:
        return [f"{rel}: declares `load_windows` but carries no `provenance.windows`"]
    bad = [i for i, w in enumerate(windows)
           if not (isinstance(w, dict) and isinstance(w.get("load"), dict)
                   and _number(w["load"].get("busy_cpus_since_prev"))
                   and _number(w["load"].get("foreign_busy_cpus")))]
    if bad:
        return [f"{rel}: {len(bad)} of {len(windows)} load windows carry no numeric "
                f"`busy_cpus_since_prev` and `foreign_busy_cpus` (first at index {bad[0]}) "
                f"— a window that could not attribute is not a quiet one (section 8.1)"]
    return []


# Diagnostic D2 (#1096, patricia_comparison METHODOLOGY errata A5): whether the
# host admitted a dispatch is decided from the host guard's record in the
# artifact, so a D2 counter artifact without one is not evaluable. The four
# artifacts dispatched under A4, before the workflow wrote the record, are
# named here; they keep their A4 label and any other D2 artifact owes it.
D2_GUARD_PREFIX = "patricia_comparison/results/counters_prefix_scan_d2_"
D2_GUARD_GRANDFATHERED = frozenset(
    f"{D2_GUARD_PREFIX}{pages}_run{run}.json" for pages in ("4k", "2m") for run in (1, 2))


# Ordered readers on the set (#1194, concurrency METHODOLOGY.md §36.12 item 4):
# §36.6 voids a run on foreign load, so the artifact carries the guard's record
# and admissibility is decided from it. No artifact of this suite predates the
# record, so nothing is grandfathered.
GUARD_REQUIRED = frozenset({"concurrency/results/ordered_readers_set_writer_scaling.json"})


def guard_record_problems(rel: str, prov: dict) -> list[str]:
    """Findings when an artifact that owes the guard's record lacks a well-formed `provenance.host_guard`."""
    owes = ((rel.startswith(D2_GUARD_PREFIX) and rel not in D2_GUARD_GRANDFATHERED)
            or rel in GUARD_REQUIRED)
    if not owes:
        return []
    g = prov.get("host_guard")
    if not isinstance(g, dict):
        return [f"{rel}: `provenance.host_guard` missing — a dispatch of this suite is admitted on the host "
                f"guard's record (bench_host_guard.py attach), not on the run log"]
    start, run = g.get("start"), g.get("run")
    missing = []
    if not isinstance(start, dict) or not isinstance(start.get("verdict"), str):
        missing.append("start.verdict")
    if not isinstance(run, dict) or not _number(run.get("samples")):
        missing.append("run.samples")
    if not isinstance(run, dict) or not _number(run.get("voids")):
        missing.append("run.voids")
    if not isinstance(g.get("watcher_ok"), bool):
        missing.append("watcher_ok")
    if missing:
        return [f"{rel}: `provenance.host_guard` lacks {', '.join(missing)}"]
    return []


def check_artifact(rel: str, obj) -> list[str]:
    """Findings for one artifact, already known to be non-grandfathered."""
    problems = []
    if not isinstance(obj, dict):
        return [f"{rel}: is a bare JSON array — wrap it with bench_provenance.attach()"]
    prov = obj.get("provenance")
    if not isinstance(prov, dict):
        return [f"{rel}: no `provenance` block"]
    if not isinstance(prov.get("host"), dict):
        problems.append(f"{rel}: `provenance.host` missing — bench_provenance.host_facts()")
    if not isinstance(prov.get("estimators"), dict):
        problems.append(f"{rel}: `provenance.estimators` missing — "
                        f"say what the ratio column is, not what a reader guesses")
    loads = prov.get("loads")
    if not isinstance(loads, list) or not loads:
        problems.append(f"{rel}: `provenance.loads` missing or empty")
    elif not any("busy_cpus_since_prev" in s for s in loads if isinstance(s, dict)):
        problems.append(f"{rel}: load snapshots carry no `busy_cpus_since_prev` — "
                        f"the load average lags a heavy process by about thirty seconds")
    elif not has_measured_window(obj, rel):
        problems.append(
            f"{rel}: no load window was measured — every `busy_cpus_since_prev` is null, "
            f"so no snapshot closed a window over a timed run (#1214); take a snapshot "
            f"after the runs (bench_provenance.add_load) or a per-cell window "
            f"(begin_cell / end_cell)")
    if prov.get("load_windows"):
        problems.extend(window_problems(rel, obj))
    problems.extend(guard_record_problems(rel, prov))

    if rel in NO_ROUNDS:
        return problems

    if Path(rel).name.startswith(("counters_", "profile_")):
        if not obj.get("rounds_raw"):
            problems.append(f"{rel}: missing `rounds_raw`")
        return problems

    lists = cell_lists(obj, rel)
    if not lists:
        keys = CELL_KEYS + (tuple(ROOT_CELL_KEYS) if is_root(rel) else ())
        problems.append(f"{rel}: no cell list found under any of {keys}")
        return problems
    for key, cells in lists:
        if key in CENSUS_KEYS:
            continue
        raw = raw_key(rel, key)
        without = [i for i, c in enumerate(cells) if not has_rounds(c, raw)]
        if without:
            problems.append(
                f"{rel}: {len(without)} of {len(cells)} cells under `{key}` carry no "
                f"`{raw}` (first at index {without[0]}) — a published median and "
                f"ratio cannot be recomputed without the rounds they summarise"
            )
    return problems


def check_attribution(rel: str, obj) -> list[str]:
    """Findings for a concurrent artifact that is not attribution-grandfathered.

    `foreign_busy_cpus` must be a number on every timed or counted cell: a
    `None` there is a snapshot that could not attribute, which is not a
    smaller finding than a missing one (section 8.1). The governor map must
    be present with the pin set it was read for.
    """
    problems = []
    if not isinstance(obj, dict) or not isinstance(obj.get("provenance"), dict):
        return problems  # check_artifact already reported the block
    host = obj["provenance"].get("host")
    if isinstance(host, dict):
        if "scaling_governor_by_cpu" not in host or "scaling_governor_pin_set" not in host:
            problems.append(
                f"{rel}: `provenance.host` carries no `scaling_governor_by_cpu` / "
                f"`scaling_governor_pin_set` — the governor of cpu0 does not say what the "
                f"other pinned CPUs ran under; bench_provenance.host_facts() records both"
            )
    for key in ATTRIBUTED_CELL_KEYS:
        cells = obj.get(key)
        if not isinstance(cells, list):
            continue
        bad = [i for i, c in enumerate(cells)
               if not (isinstance(c, dict) and isinstance(c.get("load"), dict)
                       and isinstance(c["load"].get("foreign_busy_cpus"), (int, float))
                       and not isinstance(c["load"].get("foreign_busy_cpus"), bool))]
        if bad:
            problems.append(
                f"{rel}: {len(bad)} of {len(cells)} cells under `{key}` carry no numeric "
                f"`load.foreign_busy_cpus` (first at index {bad[0]}) — the sweep's busy-CPU "
                f"delta is its own threads, so a per-cell split of own and foreign CPU is "
                f"what says whether anything else was resident (bench_provenance.begin_cell "
                f"/ end_cell)"
            )
    return problems


def attribution_status(rel: str, obj) -> tuple[bool, str | None]:
    """`(exempt, finding)` for the concurrent-attribution grandfather table.

    Exempt only when the artifact is listed *and* carries a listed commit; a
    listed artifact at another commit was re-measured, is not exempt, and
    says so.
    """
    if rel not in ATTRIBUTION_GRANDFATHERED:
        return False, None
    allowed = ATTRIBUTION_GRANDFATHERED[rel]
    got = obj.get("provenance", {}).get("commit") if isinstance(obj, dict) else None
    if got in allowed:
        return True, None
    return False, (
        f"{rel}: attribution-grandfathered at commit(s) {allowed!r} but carries {got!r} — "
        f"it was re-measured, so it must now carry per-cell load.foreign_busy_cpus and "
        f"host.scaling_governor_by_cpu; drop its ATTRIBUTION_GRANDFATHERED entry"
    )


def provenance_commit_mismatch(obj, head_sha: str) -> str | None:
    """Why `obj` cannot be published as a measurement of `head_sha`, or None.

    Producers record `provenance.commit` as a short hash (`bench_provenance.
    git_sha`) or a full one (`bench_baseline.py`, `perf_report.py`), so a match
    is a prefix match of at least 7 hex digits. An artifact with no
    `provenance.commit` says nothing about its commit and is not refused here;
    whether its file was written by the run is decided by the caller (#1212).
    """
    rec = obj.get("provenance", {}).get("commit") if isinstance(obj, dict) else None
    if rec is None:
        return None
    rec = str(rec).strip().lower()
    head = head_sha.strip().lower()
    if not re.fullmatch(r"[0-9a-f]{7,40}", rec):
        return f"provenance.commit {rec!r} is not a commit hash"
    if not head.startswith(rec):
        return f"provenance.commit {rec} is not the measured commit {head[:12]}"
    return None


def owes_cell_isolation(rel: str) -> bool:
    """A concurrency-suite writer-scaling artifact (METHODOLOGY.md §15)."""
    parts = Path(rel).parts
    return (bool(parts) and parts[0] == CELL_ISOLATION_SUITE
            and CELL_ISOLATION_NAME_PART in Path(rel).name)


def check_cell_isolation(rel: str, obj) -> list[str]:
    """`provenance.cell_isolation == "process"`, unless grandfathered at its commit."""
    if not owes_cell_isolation(rel):
        return []
    if not isinstance(obj, dict) or not isinstance(obj.get("provenance"), dict):
        return []  # check_artifact already reported the block
    got = obj["provenance"].get("cell_isolation")
    if got == CELL_ISOLATION_VALUE:
        # Compliant whatever the table says. An entry for a file re-measured
        # with the field exempts nothing, and a driver's self-test that judges
        # a fresh artifact under a listed name must not fail on the table.
        return []
    got_commit = obj["provenance"].get("commit")
    if rel in CELL_ISOLATION_GRANDFATHERED:
        if got_commit in CELL_ISOLATION_GRANDFATHERED[rel]:
            return []
        note = (f"{rel}: cell-isolation-grandfathered at commit(s) "
                f"{CELL_ISOLATION_GRANDFATHERED[rel]!r} but carries {got_commit!r} — it was "
                f"re-measured, so drop its CELL_ISOLATION_GRANDFATHERED entry; ")
    else:
        note = f"{rel}: "
    return [note + (
        f"`provenance.cell_isolation` is {got!r}, not {CELL_ISOLATION_VALUE!r} — every timed "
        f"writer-scaling cell runs in a harness process of its own, and the artifact says so "
        f"(docs/benchmarks/concurrency/METHODOLOGY.md §15)"
    )]


def grandfather_status(rel: str, obj) -> tuple[bool, str | None]:
    """`(exempt, finding)` for the GRANDFATHERED table.

    Exempt only when listed *and* at a listed commit; a listed artifact at
    another commit was re-measured, is not exempt, and says so — the caller
    then reports what it is missing.
    """
    if rel not in GRANDFATHERED:
        return False, None
    want = GRANDFATHERED[rel]
    allowed = want if isinstance(want, tuple) else (want,)
    got = None
    if isinstance(obj, dict):
        prov = obj.get("provenance")
        # An artifact with no provenance block records its commit at the top
        # level (`results/baseline_vs_libjudy.json`); pin that, so a
        # re-measurement in the old shape is not exempt by carrying none.
        got = prov.get("commit") if isinstance(prov, dict) else obj.get("commit")
    if got in allowed:
        return True, None
    return False, (
        f"{rel}: grandfathered at commit(s) {allowed!r} but carries {got!r} — it "
        f"was re-measured, so it must now carry provenance.host, "
        f"provenance.estimators and per-cell rounds_raw; drop its "
        f"GRANDFATHERED entry"
    )


def findings_for(rel: str, obj) -> list[str]:
    """Every finding for one non-grandfathered artifact, every requirement set."""
    out = check_artifact(rel, obj)
    out.extend(partial_label_problems(rel, obj))
    if is_concurrent(rel):
        exempt, note = attribution_status(rel, obj)
        if note:
            out.append(note)
        if not exempt:
            out.extend(check_attribution(rel, obj))
    out.extend(check_cell_isolation(rel, obj))
    return out


def bca_importers() -> list[str]:
    """Repo-relative paths of every `.py` that imports the shared estimator.

    Discovery, not a list: a new interval producer has to be classified rather
    than added to a table someone remembers to update. A file that only mentions
    `bca_bootstrap` in prose or a string is not an importer and is not swept in.
    """
    found: set[str] = set()
    for root in CI_METHOD_ROOTS:
        base = REPO_ROOT / root
        if not base.is_dir():
            continue
        for path in base.rglob("*.py"):
            try:
                text = path.read_text(encoding="utf-8", errors="replace")
            except OSError:
                continue
            if IMPORTS_BCA.search(text):
                found.add(path.resolve().relative_to(REPO_ROOT).as_posix())
    return sorted(found)


def producer_problems(rel: str, text: str) -> list[str]:
    """Findings for one module declared a construction-label producer."""
    problems = []
    lines = text.splitlines()
    bare = []
    for i, line in enumerate(lines):
        if not BARE_CALL.search(line):
            continue
        window = lines[max(0, i - BARE_CALL_WAIVER_WINDOW):i + 1]
        if any(BARE_CALL_WAIVER in w for w in window):
            continue
        bare.append(i + 1)
    if bare:
        problems.append(
            f"{rel}: line(s) {bare} call the bare three-value entry point — a cell it "
            f"writes cannot say which construction produced its interval; use "
            f"bca_bootstrap_ci_with_method / bca_bootstrap_ratio_ci_with_method (#880), "
            f"or waive the line with a `{BARE_CALL_WAIVER} <reason>` comment above it"
        )
    if not WITH_METHOD_CALL.search(text):
        problems.append(
            f"{rel}: declared a construction-label producer but never calls a "
            f"`*_with_method` entry point — drop its CI_METHOD_PRODUCERS entry or "
            f"convert it"
        )
    bound: dict[str, list[int]] = {}
    for i, line in enumerate(lines, start=1):
        m = WITH_METHOD_ASSIGN.match(line)
        if not m:
            continue
        targets = [t.strip() for t in m.group("lhs").split(",")]
        if len(targets) != 4:
            problems.append(
                f"{rel}:{i}: a `*_with_method` result is bound to {len(targets)} name(s), "
                f"not 4 — the construction label is the fourth value"
            )
            continue
        if targets[3].startswith("_"):
            problems.append(
                f"{rel}:{i}: the construction label is discarded into {targets[3]!r} — "
                f"record it beside the interval instead (#880); a fourth value callers "
                f"throw away is how this capability drifts"
            )
            continue
        bound.setdefault(targets[3], []).append(i)
    if not bound:
        return problems
    for name, sites in sorted(bound.items()):
        pats = _recording_patterns(name)
        # Lines, not pattern hits: `return {"ci_method": ci_method}` is one
        # recording that two of the three patterns match, and counting hits
        # would let it cover a second site that records nothing.
        records = sum(1 for line in lines if any(p.search(line) for p in pats))
        if records < len(sites):
            problems.append(
                f"{rel}: `{name}` is bound at {len(sites)} `*_with_method` call site(s) "
                f"(line(s) {sites}) but written out {records} time(s) — a site whose label "
                f"is never recorded leaves that cell as unlabelled as before #880. Record "
                f"it under a `<prefix>ci_method` key beside the interval's "
                f"`<prefix>ci_lower`, or return it to a caller that does"
            )
    return problems


def ci_method_census() -> list[str]:
    """Every finding from the producer census."""
    problems = []
    importers = bca_importers()
    declared = CI_METHOD_PRODUCERS | set(CI_METHOD_EXEMPT)
    for rel in importers:
        if rel == "scripts/bca_bootstrap.py":
            continue  # the module itself; it defines the entry points
        if rel not in declared:
            problems.append(
                f"{rel}: imports bca_bootstrap but is in neither CI_METHOD_PRODUCERS nor "
                f"CI_METHOD_EXEMPT — say whether it publishes an interval that must name "
                f"its construction (#880), with a reason if it does not"
            )
    for rel in sorted(declared):
        if rel not in importers:
            problems.append(
                f"{rel}: named in the construction-label census but does not import "
                f"bca_bootstrap — the entry is exempting or requiring nothing"
            )
    for rel in sorted(CI_METHOD_PRODUCERS & set(CI_METHOD_EXEMPT)):
        problems.append(f"{rel}: named as both a producer and exempt; it is one or the other")
    for rel in sorted(CI_METHOD_PRODUCERS):
        path = REPO_ROOT / rel
        if not path.is_file():
            continue  # reported above as not importing
        problems.extend(producer_problems(rel, path.read_text(encoding="utf-8")))
    return problems


def _is_interval_pair(v) -> bool:
    """A published `[lo, hi]` pair: two numbers. Not a bool, not a null, not a label.

    Keyed on the value as well as the name, because `ci` alone is too generic a
    key to count by spelling: a `"ci": null` publishes no interval, and a string
    or a three-element list is not one.
    """
    return (isinstance(v, (list, tuple)) and len(v) == 2
            and all(isinstance(x, (int, float)) and not isinstance(x, bool) for x in v))


def ci_method_keys(node, prefix: str = "") -> tuple[set[str], set[str]]:
    """`(interval prefixes, labelled prefixes)` found anywhere under `node`.

    A prefix is whatever precedes `ci_lower`, so `writer_ci_lower` pairs with
    `writer_ci_method` and a bare `ci_lower` with `ci_method`. An interval
    stored as a pair is the same thing spelled differently: `ci: [lo, hi]`
    pairs with `ci_method`, and `p_cores_ci: [lo, hi]` with `p_cores_ci_method`.
    The #802 concurrent artifacts publish every `S(R)` that way, and before the
    pair form was counted they carried intervals this census could not see,
    so they were neither enforced nor named as unlabelled. Walks nested
    dicts, because several suites hold an interval in a sub-object
    (`ns_per_transfer`, a per-condition block) rather than flat on the cell.
    """
    intervals: set[str] = set()
    labelled: set[str] = set()
    if isinstance(node, dict):
        for k, v in node.items():
            if isinstance(k, str) and k.endswith("ci_lower"):
                intervals.add(prefix + k[: -len("ci_lower")])
            elif isinstance(k, str) and k.endswith("ci_method"):
                labelled.add(prefix + k[: -len("ci_method")])
            elif (isinstance(k, str) and (k == "ci" or k.endswith("_ci"))
                  and _is_interval_pair(v)):
                intervals.add(prefix + k[: -len("ci")])
            if isinstance(v, (dict, list)):
                sub_i, sub_l = ci_method_keys(v, f"{prefix}{k}.")
                intervals |= sub_i
                labelled |= sub_l
    elif isinstance(node, list):
        for i, v in enumerate(node):
            if isinstance(v, (dict, list)):
                # The index is part of the prefix, so each cell is paired on its
                # own. Without it one labelled cell would cover every unlabelled
                # cell beside it under the same key — which is precisely the
                # partial adoption this check exists to catch.
                sub_i, sub_l = ci_method_keys(v, f"{prefix}[{i}].")
                intervals |= sub_i
                labelled |= sub_l
    return intervals, labelled


def partial_label_problems(rel: str, obj) -> list[str]:
    """An artifact labels every interval it publishes, or none of them.

    None is the pre-#880 state and is reported by name in the summary, never
    enforced: the committed intervals were not relabelled, because deriving the
    label needs CPython's pre-3.12 `sum()` restored (see the module docstring).
    *Some* is the failure — a converted runner that dropped the label at one of
    its several interval sites, which is how a field falls out of half a schema.
    """
    intervals, labelled = ci_method_keys(obj)
    if not labelled:
        return []
    missing = sorted(intervals - labelled)
    if missing:
        return [
            f"{rel}: records a construction label for some intervals but not for "
            f"{len(missing)} other(s) ({', '.join(f'{p}ci…' for p in missing[:4])}"
            f"{', …' if len(missing) > 4 else ''}) — a runner that names the "
            f"construction names it for every interval it publishes (#880)"
        ]
    return []


def artifacts(bench: Path | None = None, results: Path | None = None) -> list[Path]:
    """Every governed artifact: the suites' `results/` trees, then the root ones.

    `results` defaults to the repository's `results/` only when `bench` does
    too, so a test that points `bench` at a scratch tree sees that tree alone.
    """
    out: list[Path] = []
    for suite in SUITES:
        res = (bench or BENCH) / suite / "results"
        if not res.is_dir():
            continue
        for d in (res, res / "multi_writer_olc", res / "step0", res / "at_6f8d6ba5", res / "at_c746f9a5", res / "at_929574b5"):
            if not d.is_dir():
                continue
            found: set[Path] = set()
            for pattern in ARTIFACT_GLOBS:
                found.update(d.glob(pattern))
            out.extend(sorted(found))
        # A counters artifact is governed wherever it sits under results/. It
        # was collected only from `multi_writer_olc/`, so the ones in results/
        # itself and in every other subdirectory -- `fine_grained_brackets/`,
        # and the per-pin directories a pin-sensitive arm needs -- were never
        # checked.
        seen = {p.resolve() for p in out}
        out.extend(p for pattern in ("counters_*.json", "profile_*.json")
                   for p in sorted(res.rglob(pattern)) if p.resolve() not in seen)
    root = results if results is not None else (RESULTS if bench is None else None)
    if root is not None:
        out.extend(root / name for name in ROOT_ARTIFACTS if (root / name).is_file())
    return out


def run() -> int:
    findings, checked, grandfathered, attribution_grandfathered = [], 0, 0, 0
    isolation_grandfathered = 0
    findings.extend(ci_method_census())
    unlabelled: list[str] = []
    for path in artifacts():
        rel = rel_path(path)
        try:
            obj = json.loads(path.read_text())
        except (OSError, json.JSONDecodeError) as exc:
            findings.append(f"{rel}: cannot be read as JSON ({exc})")
            continue
        exempt, note = grandfather_status(rel, obj)
        if exempt:
            grandfathered += 1
            continue
        if note:
            findings.append(note)
            # Fall through and report exactly what it is missing.
        checked += 1
        if is_concurrent(rel) and attribution_status(rel, obj)[0]:
            attribution_grandfathered += 1
        if (rel in CELL_ISOLATION_GRANDFATHERED and isinstance(obj, dict)
                and obj.get("provenance", {}).get("cell_isolation") != CELL_ISOLATION_VALUE
                and obj.get("provenance", {}).get("commit") in CELL_ISOLATION_GRANDFATHERED[rel]):
            isolation_grandfathered += 1
        intervals, labelled = ci_method_keys(obj)
        if intervals and not labelled:
            unlabelled.append(rel)
        findings.extend(findings_for(rel, obj))

    if unlabelled:
        # Named, never silently skipped (section 8.1). These predate #880's
        # construction label and gain it when their suite is next re-run; the
        # producer census above is what stops a re-run landing without it.
        print(f"check_bench_provenance.py: {len(unlabelled)} artifact(s) publish intervals "
              f"that name no construction (pre-#880, relabelled only by re-measurement): "
              f"{', '.join(unlabelled)}")

    if findings:
        for f in findings:
            print(f"::error::check_bench_provenance.py: {f}")
        print(f"check_bench_provenance.py: {len(findings)} finding(s) over "
              f"{checked} enforced artifact(s)")
        return 1
    print(f"check_bench_provenance.py: {checked} artifact(s) carry host, estimators, "
          f"busy-CPU deltas and per-cell rounds_raw; {grandfathered} grandfathered; "
          f"{attribution_grandfathered} concurrent artifact(s) grandfathered from per-cell "
          f"attribution and the per-CPU governor map (#568 Step 0); {isolation_grandfathered} "
          f"writer-scaling artifact(s) grandfathered from provenance.cell_isolation "
          f"(multi-cell processes, METHODOLOGY.md §15)")
    return 0


# --------------------------------------------------------------------------
# self-test: the motivating defect, pinned (AGENTS.md section 8.12)
# --------------------------------------------------------------------------

_GOOD = {
    "provenance": {
        "commit": "abc1234",
        "host": {"cpu_model": "x", "scaling_governor": "performance"},
        "estimators": {"ratio": "mean(A)/mean(B) with a two-sample BCa 95% interval",
                       "columns": "medians", "raw": "rounds_raw"},
        "loads": [{"label": "start", "load1": 0.0, "busy_cpus_since_prev": None},
                  {"label": "end", "load1": 1.0, "busy_cpus_since_prev": 1.02}],
    },
    "cells": [{"pillar": "lookup_hit",
               "rounds_raw": [{"round": 0, "first_arm": "hot", "hot_ns_per_op": 1.0}]}],
}

# A concurrent artifact as the runners write it from #568 Step 0 on: the
# governor map over the pin set, and a per-cell load with the runner's own
# child CPU split from the host's.
_GOOD_CONC = {
    "provenance": {
        "commit": "fedcba9",
        "host": {"cpu_model": "x", "scaling_governor": "powersave",
                 "scaling_governor_by_cpu": {"0": "powersave", "1": "powersave"},
                 "scaling_governor_pin_set": "0-1",
                 "scaling_governor_pin_source": "EXPANSE_BENCH_PIN_APPLIED"},
        "estimators": {"ratio": "mean(A)/mean(B)", "columns": "medians", "raw": "rounds_raw"},
        "loads": [{"label": "start", "busy_cpus_since_prev": None},
                  {"label": "cell:set:W1:R0", "since": "start", "busy_cpus_since_prev": 1.01,
                   "own_busy_cpus_since_prev": 0.0, "foreign_busy_cpus_since_prev": 1.01},
                  {"label": "after-concurrent", "since": "cell:set:W1:R0",
                   "busy_cpus_since_prev": 1.98, "own_busy_cpus_since_prev": 0.97,
                   "foreign_busy_cpus_since_prev": 1.01}],
    },
    "throughput": [{"arm": "set", "writers": 1, "readers": 0,
                    "rounds_raw": [{"round": 0, "expanse_writer_mops": 8.6}],
                    "load": {"since": "cell:set:W1:R0", "wall_s": 12.0, "busy_cpus_since_prev": 1.98,
                             "own_busy_cpus": 0.97, "foreign_busy_cpus": 1.01}}],
    "health": [{"arm": "set", "writers": 1, "readers": 8,
                "rounds_raw": [{"round": 0, "read_ops": 100}],
                "load": {"since": "cell:set:W1:R8", "wall_s": 6.0, "busy_cpus_since_prev": 9.1,
                         "own_busy_cpus": 8.9, "foreign_busy_cpus": 0.2}}],
    "memory": [{"lambda_target": 1.0, "expanse_alloc_bytes_per_key": 14.1}],
}
# An ablation artifact as `concurrency`'s runner writes it: the default arm
# under `throughput`, the interventional arm under `throughput_variant`, and
# the ratio between the two. Both arms are timed wall-clock cells and both owe
# their rounds. Not `baseline_concurrent*` by name, so it owes host,
# estimators, a busy-CPU delta and per-cell rounds, and not per-cell
# attribution.
_GOOD_ABL = {
    "provenance": {
        "suite": "concurrency",
        "commit": "1a2b3c4",
        # A concurrency writer-scaling artifact says its timed cells ran one
        # process each (METHODOLOGY.md §15).
        "cell_isolation": "process",
        # A writer-scaling name is concurrent (`is_concurrent`), so this
        # fixture owes the per-cell attribution and the per-CPU governor map
        # that #568 Step 0 requires of a concurrent artifact.
        "host": {"cpu_model": "x", "scaling_governor": "performance",
                 "scaling_governor_by_cpu": {"0": "performance", "1": "performance"},
                 "scaling_governor_pin_set": "0-1"},
        "estimators": {"ratio": "median(variant)/median(default)", "raw": "rounds_raw"},
        "loads": [{"label": "start", "load1": 0.4, "busy_cpus_since_prev": None},
                  {"label": "end", "load1": 1.2, "busy_cpus_since_prev": 0.31}],
    },
    "throughput": [{"arm": "map", "writers": 4,
                    "load": {"foreign_busy_cpus": 0.0},
                    "rounds_raw": [{"round": 0, "expanse_writer_mops": 8.6}]}],
    "throughput_variant": [{"arm": "map", "writers": 4,
                            "load": {"foreign_busy_cpus": 0.0},
                            "rounds_raw": [{"round": 0, "expanse_writer_mops": 8.9}]}],
    "comparison": [{"arm": "map", "variant_name": "freelist", "rounds": 8}],
}
_ABL_REL = "concurrency/results/ablation_synthetic_writer_scaling.json"

# A listed path, for the grandfather cases, and an unlisted concurrent path,
# for the field cases — a listed path at a foreign commit is itself a finding.
_CONC_OLD = "hot_comparison/results/baseline_concurrent.json"
_CONC_REL = "hot_comparison/results/baseline_concurrent_run3.json"


def _self_test() -> int:
    import copy
    failures = []

    def expect(name, obj, want_substr, rel="fixture.json"):
        got = findings_for(rel, obj)
        if want_substr is None:
            if got:
                failures.append(f"{name}: expected no finding, got {got}")
            return
        if not any(want_substr in g for g in got):
            failures.append(f"{name}: expected a finding mentioning {want_substr!r}, got {got}")

    expect("a complete artifact passes", copy.deepcopy(_GOOD), None)

    # THE MOTIVATING DEFECT, both halves. "One loadavg per phase and no raw
    # rows" must fail — a gate that passes here measures the wrong invariant.
    no_raw = copy.deepcopy(_GOOD)
    del no_raw["cells"][0]["rounds_raw"]
    expect("no raw rows", no_raw, "rounds_raw")

    one_loadavg = copy.deepcopy(_GOOD)
    one_loadavg["provenance"]["loads"] = [{"label": "start", "load1": 0.0},
                                          {"label": "end", "load1": 1.0}]
    expect("load averages with no jiffy delta", one_loadavg, "busy_cpus_since_prev")

    # #1214: the key present, every value null. `art_comparison`'s lookup_hit
    # artifact at b447dbc, verbatim in shape: a start snapshot and one taken
    # before its bench, and none after it.
    none_only = copy.deepcopy(_GOOD)
    none_only["provenance"]["loads"] = [
        {"label": "start", "load1": 0.4, "busy_cpus_since_prev": None},
        {"label": "before art_lookup_hit", "since": "start", "load1": 0.4,
         "busy_cpus_since_prev": None}]
    expect("every busy_cpus_since_prev null", none_only, "no load window was measured")

    # The per-cell shape the writer_scaling and c2c drivers write: `end_cell`
    # stores the delta on the cell, and `loads` holds two snapshots taken at
    # the same instant. That is a measured window, not a missing one.
    cell_only = copy.deepcopy(_GOOD)
    cell_only["provenance"]["loads"] = [
        {"label": "start", "busy_cpus_since_prev": None},
        {"label": "cell:lookup_hit", "since": "start", "busy_cpus_since_prev": None}]
    cell_only["cells"][0]["load"] = {"since": "cell:lookup_hit", "wall_s": 3.0,
                                     "busy_cpus_since_prev": 1.0, "own_busy_cpus": 0.98,
                                     "foreign_busy_cpus": 0.02}
    expect("windows measured on the cells", cell_only, None)
    cell_partial = copy.deepcopy(cell_only)
    cell_partial["cells"].append({"pillar": "insert", "rounds_raw": [{"round": 0}]})
    expect("one cell of two windowed, none in loads", cell_partial,
           "no load window was measured")
    # One window per round process, stored on each round row: finer than a
    # cell window, and the shape the ycsb and rocksdb drivers write.
    round_rows = copy.deepcopy(cell_only)
    del round_rows["cells"][0]["load"]
    round_rows["cells"][0]["rounds_raw"][0]["load"] = {"busy_cpus_since_prev": 1.1,
                                                       "foreign_busy_cpus": 0.1}
    expect("windows measured on every round row", round_rows, None)
    round_rows["cells"][0]["rounds_raw"].append({"round": 1})
    expect("one round row of two unwindowed", round_rows, "no load window was measured")
    foreign_only = copy.deepcopy(cell_only)
    foreign_only["cells"][0]["load"] = {"scope": "round", "foreign_busy_cpus": 0.02}
    expect("a cell aggregating its rounds' foreign CPU", foreign_only, None)
    foreign_only["cells"][0]["load"]["foreign_busy_cpus"] = None
    expect("an aggregate that could not attribute", foreign_only, "no load window was measured")
    census = copy.deepcopy(cell_only)
    census["memory"] = [{"id": "memory", "bytes_total": 1320704}]
    expect("an untimed census cell owes no window", census, None)

    # An artifact that declares per-window load owes it on every window: one
    # closing snapshot is what #1214 replaced.
    windowed = copy.deepcopy(_GOOD)
    windowed["provenance"]["load_windows"] = True
    windowed["provenance"]["windows"] = [
        {"id": "art_scan/pop=10000/full", "load": {"busy_cpus_since_prev": 1.0,
                                                   "own_busy_cpus": 0.99,
                                                   "foreign_busy_cpus": 0.01}}]
    expect("every declared window measured", windowed, None)
    one_closing = copy.deepcopy(windowed)
    one_closing["provenance"]["windows"] = []
    expect("load_windows with a single closing snapshot", one_closing,
           "carries no `provenance.windows`")
    unattributed = copy.deepcopy(windowed)
    unattributed["provenance"]["windows"].append(
        {"id": "art_scan/pop=100000/full", "load": {"busy_cpus_since_prev": 1.0,
                                                    "foreign_busy_cpus": None}})
    expect("a declared window that could not attribute", unattributed,
           "1 of 2 load windows")

    no_host = copy.deepcopy(_GOOD)
    del no_host["provenance"]["host"]
    expect("no host facts", no_host, "provenance.host")

    no_est = copy.deepcopy(_GOOD)
    del no_est["provenance"]["estimators"]
    expect("no estimators block", no_est, "provenance.estimators")

    no_prov = {"cells": []}
    expect("no provenance block", no_prov, "no `provenance` block")

    expect("a bare array", [1, 2, 3], "bare JSON array")

    # A partially-compliant artifact is a finding, not a pass: one cell without
    # rounds_raw among many is exactly how the field drops out again.
    partial = copy.deepcopy(_GOOD)
    partial["cells"].append({"pillar": "insert"})
    expect("one cell of two without raw rows", partial, "1 of 2 cells")

    # A cell may hold its rounds in the phase objects it groups, and a cell
    # that groups phases and carries rounds nowhere is still a finding
    # (art_comparison's small-payload cell, #745).
    phased = copy.deepcopy(_GOOD)
    phased["cells"] = [{
        "population": 7,
        "memory": {"expanse_bpk": 24.0},
        "lookup_hit": {"rounds_raw": [{"round": 0, "expanse_ns": 1.0}]},
    }]
    expect("a cell whose rounds live in its phases", phased, None)

    phased_empty = copy.deepcopy(_GOOD)
    phased_empty["cells"] = [{"population": 7, "lookup_hit": {"expanse_ns_op": 1.0}}]
    expect("a cell that groups phases and carries no rounds", phased_empty, "rounds_raw")

    # `results` is a cell key: art_comparison's harnesses publish under it, and
    # dropping it from CELL_KEYS would report the suite as having no cells at
    # all rather than checking the cells it has.
    under_results = copy.deepcopy(_GOOD)
    under_results["results"] = under_results.pop("cells")
    expect("cells published under `results`", under_results, None)

    under_results_bad = copy.deepcopy(_GOOD)
    under_results_bad["results"] = under_results_bad.pop("cells")
    del under_results_bad["results"][0]["rounds_raw"]
    expect("`results` cells without raw rows", under_results_bad, "rounds_raw")

    # --- repository-root artifacts (#1214) ---------------------------------
    # The root artifacts are selected, and named `results/<name>`: before,
    # `run()` named every artifact `relative_to(docs/benchmarks)`, which raises
    # for a path outside it, so they could not be selected at all.
    for name in ROOT_ARTIFACTS:
        rel = ROOT_PREFIX + name
        if not (RESULTS / name).is_file():
            failures.append(f"a named root artifact is missing: {rel}")
        elif rel not in {rel_path(p) for p in artifacts()}:
            failures.append(f"artifacts() does not select {rel}")
    if rel_path(RESULTS / "baseline_comparative.json") != "results/baseline_comparative.json":
        failures.append("a root artifact must be named results/<name>")
    if rel_path(BENCH / "ycsb" / "results" / "baseline_x.json") != "ycsb/results/baseline_x.json":
        failures.append("a suite artifact keeps its docs/benchmarks-relative name")
    try:
        rel_path(REPO_ROOT / "scripts" / "baseline_x.json")
        failures.append("a path under neither tree must raise, not be named")
    except ValueError:
        pass
    if is_root("hot_comparison/results/baseline_insert.json"):
        failures.append("a suite artifact is not a root artifact")
    for path in (RESULTS / "baseline_comparative.json", BENCH / "ycsb" / "results" / "b.json"):
        if artifact_path(rel_path(path)) != path:
            failures.append(f"artifact_path does not invert rel_path for {path.name}")

    # A re-harvested criterion baseline, in the shape `bench_baseline.py
    # build_artifact` writes with host, estimators and loads: its arms are
    # its cells and `samples_ns` its raw rows.
    root_rel = "results/baseline_comparative.json"
    fresh = {
        "schema": "expanse.baseline.v1",
        "provenance": {
            "commit": "fedcba98", "host": {"cpu_model": "x"},
            "estimators": {"ratio": "none", "columns": "mean", "raw": "samples_ns"},
            "loads": [{"label": "start", "busy_cpus_since_prev": None}],
        },
        "arms": [{"id": "g/a", "samples_ns": [1.0, 1.1, 1.2]},
                 {"id": "g/b", "samples_ns": [2.0, 2.1, 2.2]}],
    }
    # THE CASE THIS PINS: re-measured, so not exempt, and with no window it
    # fails — it cannot land by keeping the old shape's commit-free silence.
    exempt, note = grandfather_status(root_rel, fresh)
    if exempt or not note or "re-measured" not in note:
        failures.append(f"a root artifact at a new commit must not be grandfathered: {note}")
    expect("a re-harvested root artifact with no window", copy.deepcopy(fresh),
           "no load window was measured", rel=root_rel)
    windowed_arms = copy.deepcopy(fresh)
    for arm in windowed_arms["arms"]:
        arm["load"] = {"busy_cpus_since_prev": 1.0, "foreign_busy_cpus": 0.0}
    expect("a re-harvested root artifact windowed per arm", windowed_arms, None, rel=root_rel)
    no_samples = copy.deepcopy(windowed_arms)
    del no_samples["arms"][1]["samples_ns"]
    expect("a root arm without its samples", no_samples, "carry no `samples_ns`", rel=root_rel)
    # `arms` is a cell list only for a root artifact: a suite artifact with
    # nothing but `arms` still has no cells.
    expect("`arms` is not a suite cell key", copy.deepcopy(windowed_arms), "no cell list",
           rel="hot_comparison/results/baseline_x.json")
    series = {"provenance": copy.deepcopy(fresh["provenance"]),
              "series": [{"id": "sequential/100000/ins", "ratios": [0.6, 0.61, 0.62],
                          "load": {"busy_cpus_since_prev": 1.0, "foreign_busy_cpus": 0.0}}]}
    expect("a vs-libjudy series with per-round ratios and a window", series, None,
           rel="results/baseline_vs_libjudy.json")
    del series["series"][0]["ratios"]
    expect("a vs-libjudy series without its ratios", series, "carry no `ratios`",
           rel="results/baseline_vs_libjudy.json")
    # The vs-libjudy artifact was re-measured (#1662) and is no longer
    # grandfathered, so one in the old shape (no provenance block, even at the
    # commit it was once pinned to) is held to the full check.
    old_shape = {"commit": "4c4e852a51719f705116c0c1e05fc8d9b21c96b7", "series": []}
    if grandfather_status("results/baseline_vs_libjudy.json", old_shape)[0]:
        failures.append("a vs-libjudy artifact in the old shape was exempt")
    expect("a vs-libjudy artifact in the old shape", old_shape, "no `provenance` block",
           rel="results/baseline_vs_libjudy.json")
    # The grandfathered root artifacts are exempt at their recorded commits;
    # the others are held to the full check by `run()`.
    for name in ROOT_ARTIFACTS:
        if ROOT_PREFIX + name not in GRANDFATHERED:
            continue
        path = RESULTS / name
        if path.is_file() and not grandfather_status(ROOT_PREFIX + name,
                                                     json.loads(path.read_text()))[0]:
            failures.append(f"{ROOT_PREFIX}{name} is not exempt at its committed commit")

    # --- the ablation artifacts (section 8.17) -----------------------------
    # THE HOLE THIS CLOSED: `artifacts()` globbed `baseline_*.json` only, so
    # the committed `ablation*.json` artifacts — which publish the Hypothesis D
    # verdicts in `docs/benchmarks/concurrency/README.md` — were never read at
    # all. Field cases on their own do not pin that: `findings_for` is
    # path-agnostic and would have passed them before the fix too. The
    # selection is what has to be pinned, so this asserts both.
    selected = {rel_path(p) for p in artifacts()}
    for name in ("ablation_alloc_writer_scaling.json",
                 "ablation_epoch_writer_scaling.json",
                 "ablation_freelist_writer_scaling.json",
                 "ablation_freelist_writer_scaling_run2.json",
                 # the older #789 feature ablations, a different shape that the
                 # same glob covers and that passes the gate as committed
                 "ablations.json",
                 "ablations_str.json",
                 # the #930 re-runs of arm (a) on the current engine
                 "ablation_alloc_writer_scaling_726b01fc.json",
                 "ablation_alloc_writer_scaling_726b01fc_run2.json"):
        rel = f"concurrency/results/{name}"
        if not (BENCH / rel).is_file():
            failures.append(f"a named ablation artifact is missing: {rel}")
        elif rel not in selected:
            failures.append(f"artifacts() does not select {rel} — ARTIFACT_GLOBS is too narrow")

    # THE HOLE THE `padded_*` GLOB CLOSES: the `writer_scaling_padded` suite
    # writes `padded_writer_scaling.json`, which none of `baseline_*`,
    # `ablation*` or `ordered_readers_*` matches, so its #930 re-runs — which
    # publish README §11.7's `lock-padded` verdicts — would have been read by
    # nothing. Pinned on the committed files, not a fixture, for the reason above.
    for name in ("padded_writer_scaling_726b01fc.json",
                 "padded_writer_scaling_726b01fc_run2.json",
                 "padded_writer_scaling_bad1bd3d.json",
                 "padded_writer_scaling_bad1bd3d_run2.json"):
        rel = f"concurrency/results/{name}"
        if not (BENCH / rel).is_file():
            failures.append(f"a named padded comparison artifact is missing: {rel}")
        elif rel not in selected:
            failures.append(f"artifacts() does not select {rel} — ARTIFACT_GLOBS is too narrow")

    # THE HOLE THE `combined_*` GLOB CLOSES: the #930 one-process-per-cell
    # re-run compares a build with both `ablation-sharded-alloc` and
    # `lock-padded` against the default, committed as
    # `combined_alloc_padded_writer_scaling_<commit>[_run2].json`. None of the
    # other globs matches that name, so the artifacts behind README §11.8's
    # combined-build verdicts would have been read by nothing — the `padded_*`
    # hole again, one build later. The arm (a) re-runs at the same commit are
    # pinned beside them: `ablation*` covers them today, and nothing else says so.
    for name in ("combined_alloc_padded_writer_scaling_bad1bd3d.json",
                 "combined_alloc_padded_writer_scaling_bad1bd3d_run2.json",
                 "ablation_alloc_writer_scaling_bad1bd3d.json",
                 "ablation_alloc_writer_scaling_bad1bd3d_run2.json"):
        rel = f"concurrency/results/{name}"
        if not (BENCH / rel).is_file():
            failures.append(f"a named two-build comparison artifact is missing: {rel}")
        elif rel not in selected:
            failures.append(f"artifacts() does not select {rel} — ARTIFACT_GLOBS is too narrow")
        elif not owes_cell_isolation(rel):
            failures.append(f"owes_cell_isolation() misses {rel}")

    # THE HOLE THE `sizing*` GLOB CLOSES: METHODOLOGY.md §14 sizes #930's round
    # count from four `sizing958_writer_scaling_*` sweeps, and none of the other
    # globs matches that name, so the files a registered number rests on would
    # have been read by nothing. Pinned on the committed files, and they must
    # also be concurrent and owe cell isolation.
    for name in ("sizing958_writer_scaling_bad1bd3d_pin0-15.json",
                 "sizing958_writer_scaling_bad1bd3d_pin0-15_run2.json",
                 "sizing958_writer_scaling_bad1bd3d_percore.json",
                 "sizing958_writer_scaling_bad1bd3d_percore_run2.json"):
        rel = f"concurrency/results/{name}"
        if not (BENCH / rel).is_file():
            failures.append(f"a named sizing artifact is missing: {rel}")
        elif rel not in selected:
            failures.append(f"artifacts() does not select {rel} — ARTIFACT_GLOBS is too narrow")
        if not is_concurrent(rel):
            failures.append(f"is_concurrent() does not cover {name} — CONCURRENT_NAME_PARTS is too narrow")
        if not owes_cell_isolation(rel):
            failures.append(f"owes_cell_isolation() misses the sizing artifact {name}")

    # THE HOLE THE `diagnostic_*` GLOB CLOSES: README §11.9 publishes a
    # contention ranking and the PMU pass's droop intervals from two
    # `writer_scaling_diagnostic` runs, committed as
    # `diagnostic_writer_scaling_<commit>[_run2].json`. None of the other globs
    # matches that name, so the artifacts behind them would have been read by
    # nothing. Pinned on the committed files; they are concurrent and owe cell
    # isolation like every other writer-scaling sweep.
    for name in ("diagnostic_writer_scaling_ac8f1c6d.json",
                 "diagnostic_writer_scaling_ac8f1c6d_run2.json"):
        rel = f"concurrency/results/{name}"
        if not (BENCH / rel).is_file():
            failures.append(f"a named diagnostic artifact is missing: {rel}")
        elif rel not in selected:
            failures.append(f"artifacts() does not select {rel} — ARTIFACT_GLOBS is too narrow")
        if not is_concurrent(rel):
            failures.append(f"is_concurrent() does not cover {name} — CONCURRENT_NAME_PARTS is too narrow")
        if not owes_cell_isolation(rel):
            failures.append(f"owes_cell_isolation() misses the diagnostic artifact {name}")

    # THE HOLE THE `c2c_*` GLOB CLOSES: README §16 publishes a per-wrapper
    # contention ranking, the PMU droop intervals and the host load of six
    # `perf c2c` recordings of the `str`, `bytes` and `blob` writer arms,
    # committed as `c2c_<arm>_writer_scaling_<commit>[_run2].json`. None of the
    # globs above matches that name, so — exactly as with `padded_*`,
    # `combined_*` and `diagnostic_*` before it — the artifacts behind a
    # published section would have been read by nothing. Pinned on the
    # committed files: `findings_for` is path-agnostic and would have passed
    # them without ever being handed them, so the selection is the assertion.
    for name in ("c2c_str_writer_scaling_0c6b7832.json",
                 "c2c_str_writer_scaling_0c6b7832_run2.json",
                 "c2c_bytes_writer_scaling_0c6b7832.json",
                 "c2c_bytes_writer_scaling_0c6b7832_run2.json",
                 "c2c_blob_writer_scaling_0c6b7832.json",
                 "c2c_blob_writer_scaling_0c6b7832_run2.json"):
        rel = f"concurrency/results/{name}"
        if not (BENCH / rel).is_file():
            failures.append(f"a named wrapper c2c artifact is missing: {rel}")
        elif rel not in selected:
            failures.append(f"artifacts() does not select {rel} — ARTIFACT_GLOBS is too narrow")
        if not is_concurrent(rel):
            failures.append(f"is_concurrent() does not cover {name} — CONCURRENT_NAME_PARTS is too narrow")
        if not owes_cell_isolation(rel):
            failures.append(f"owes_cell_isolation() misses the wrapper c2c artifact {name}")

    # The #900 ordered-read sweep is selected by name before it is ever
    # committed, so its first run cannot land outside the gate. A synthetic
    # tree, because the artifact does not exist until the suite runs.
    import tempfile
    with tempfile.TemporaryDirectory() as tmp:
        res = Path(tmp) / "concurrency" / "results"
        res.mkdir(parents=True)
        (res / "ordered_readers_writer_scaling.json").write_text("{}\n", encoding="utf-8")
        if "ordered_readers_writer_scaling.json" not in {p.name for p in artifacts(Path(tmp))}:
            failures.append(
                "artifacts() does not select ordered_readers_writer_scaling.json — "
                "ARTIFACT_GLOBS is too narrow"
            )

    # The concurrent predicate, pinned the same way and for the same reason:
    # `findings_for` is name-agnostic, so a fixture cannot catch a predicate
    # that never selects the artifact. Every writer-scaling sweep and ablation
    # arm is concurrent by construction.
    for name in ("baseline_concurrent.json",
                 "baseline_concurrent_ab.json",
                 "baseline_writer_scaling.json",
                 "baseline_writer_scaling_run2.json",
                 "ablation_alloc_writer_scaling.json",
                 "ablation_epoch_writer_scaling.json",
                 "ablation_freelist_writer_scaling.json",
                 "ablation_freelist_writer_scaling_run2.json",
                 "ablation_alloc_writer_scaling_726b01fc.json",
                 "padded_writer_scaling_726b01fc.json",
                 "padded_writer_scaling_726b01fc_run2.json",
                 "padded_writer_scaling_bad1bd3d.json",
                 "ablation_alloc_writer_scaling_bad1bd3d.json",
                 "combined_alloc_padded_writer_scaling_bad1bd3d.json",
                 "combined_alloc_padded_writer_scaling_bad1bd3d_run2.json",
                 "ordered_readers_writer_scaling.json"):
        if not is_concurrent(f"concurrency/results/{name}"):
            failures.append(
                f"is_concurrent() does not cover {name} — CONCURRENT_NAME_PARTS is too narrow"
            )
    # And a census must not be swept in by the widened match.
    if is_concurrent("masstree_comparison/results/baseline_memory.json"):
        failures.append("is_concurrent() matches a memory census — CONCURRENT_NAME_PARTS is too wide")

    expect("a complete ablation artifact passes", copy.deepcopy(_GOOD_ABL), None, _ABL_REL)

    abl_no_raw = copy.deepcopy(_GOOD_ABL)
    del abl_no_raw["throughput"][0]["rounds_raw"]
    expect("an ablation default arm without raw rows", abl_no_raw, "rounds_raw", _ABL_REL)

    # The variant arm is half the published ratio and is checked as such: a
    # gate that reads only `throughput` reads only the denominator.
    abl_var_no_raw = copy.deepcopy(_GOOD_ABL)
    del abl_var_no_raw["throughput_variant"][0]["rounds_raw"]
    expect("an ablation variant arm without raw rows", abl_var_no_raw,
           "throughput_variant", _ABL_REL)

    abl_no_delta = copy.deepcopy(_GOOD_ABL)
    abl_no_delta["provenance"]["loads"] = [{"label": "start", "load1": 0.4},
                                           {"label": "end", "load1": 1.2}]
    expect("an ablation artifact whose loads carry no jiffy delta", abl_no_delta,
           "busy_cpus_since_prev", _ABL_REL)

    abl_no_host = copy.deepcopy(_GOOD_ABL)
    del abl_no_host["provenance"]["host"]
    expect("an ablation artifact with no host facts", abl_no_host,
           "provenance.host", _ABL_REL)

    abl_no_est = copy.deepcopy(_GOOD_ABL)
    del abl_no_est["provenance"]["estimators"]
    expect("an ablation artifact with no estimators block", abl_no_est,
           "provenance.estimators", _ABL_REL)

    # Every grandfathered path must actually exist, or the list is silently
    # exempting nothing and rotting.
    # Every grandfathered path must exist, or the list is exempting nothing and
    # rotting. The two sensitivity artifacts and the second concurrent run
    # arrive with #731 / #733 / #735, so they are allowed to be absent until
    # then and are named rather than silently skipped.
    pending = {
        "hot_comparison/results/baseline_sensitivity.json",
        "hot_comparison/results/baseline_string_sensitivity.json",
        "hot_comparison/results/baseline_concurrent_run2.json",
    }
    for rel in GRANDFATHERED:
        if artifact_path(rel).is_file():
            continue
        if rel in pending:
            print(f"  note: {rel} not present yet — arrives with #731 / #733 / #735")
            continue
        failures.append(f"GRANDFATHERED names a missing artifact: {rel}")
    for rel in NO_ROUNDS:
        if not (BENCH / rel).is_file():
            failures.append(f"NO_ROUNDS names a missing artifact: {rel}")

    # --- #568 Step 0: per-cell attribution and the per-CPU governor map -----
    # THE MOTIVATING DEFECT: a concurrent artifact whose busy-CPU delta is
    # its own sixteen threads and whose governor is cpu0's. Complete passes;
    # each half missing is a finding; a non-concurrent artifact owes neither.
    expect("a complete concurrent artifact passes", copy.deepcopy(_GOOD_CONC), None, _CONC_REL)

    no_split = copy.deepcopy(_GOOD_CONC)
    del no_split["throughput"][0]["load"]
    expect("a throughput cell with no per-cell load", no_split, "foreign_busy_cpus", _CONC_REL)

    none_split = copy.deepcopy(_GOOD_CONC)
    none_split["health"][0]["load"]["foreign_busy_cpus"] = None
    expect("a health cell whose foreign_busy_cpus is None", none_split,
           "foreign_busy_cpus", _CONC_REL)

    no_map = copy.deepcopy(_GOOD_CONC)
    del no_map["provenance"]["host"]["scaling_governor_by_cpu"]
    expect("cpu0's governor only", no_map, "scaling_governor_by_cpu", _CONC_REL)

    no_set = copy.deepcopy(_GOOD_CONC)
    del no_set["provenance"]["host"]["scaling_governor_pin_set"]
    expect("a governor map with no pin set named", no_set, "scaling_governor_pin_set", _CONC_REL)

    # The requirement is scoped to concurrent artifacts: the same shape under a
    # latency name owes host/estimators/rounds_raw and nothing more.
    expect("a non-concurrent artifact is not asked for attribution",
           copy.deepcopy(_GOOD), None, "hot_comparison/results/baseline_latency.json")
    lat_shaped = copy.deepcopy(_GOOD_CONC)
    del lat_shaped["throughput"][0]["load"]
    expect("a non-concurrent artifact without per-cell load passes", lat_shaped, None,
           "hot_comparison/results/baseline_latency.json")

    # The grandfather mechanism, both directions: the pinned commit is exempt,
    # any other commit is enforced and told why.
    # The list may be empty (every committed concurrent artifact attributed);
    # pin the mechanism on a synthetic entry rather than on a real one.
    old = copy.deepcopy(_GOOD_CONC)
    del old["throughput"][0]["load"]
    del old["provenance"]["host"]["scaling_governor_by_cpu"]
    saved = dict(ATTRIBUTION_GRANDFATHERED)
    ATTRIBUTION_GRANDFATHERED[_CONC_OLD] = ("64f8a3af",)
    try:
        old["provenance"]["commit"] = ATTRIBUTION_GRANDFATHERED[_CONC_OLD][0]
        expect("a pre-attribution run at its pinned commit is exempt", old, None, _CONC_OLD)
        old["provenance"]["commit"] = "0000000"
        expect("the same artifact at another commit is enforced", old, "foreign_busy_cpus", _CONC_OLD)
        expect("... and says the entry must go", old, "ATTRIBUTION_GRANDFATHERED", _CONC_OLD)
    finally:
        ATTRIBUTION_GRANDFATHERED.clear()
        ATTRIBUTION_GRANDFATHERED.update(saved)

    for rel in ATTRIBUTION_GRANDFATHERED:
        if not (BENCH / rel).is_file():
            failures.append(f"ATTRIBUTION_GRANDFATHERED names a missing artifact: {rel}")
        elif not is_concurrent(rel):
            failures.append(f"ATTRIBUTION_GRANDFATHERED lists a non-concurrent artifact: {rel}")

    # --- METHODOLOGY.md §15: writer-scaling cells ran one process each ------
    # THE DEFECT THIS PINS: a writer-scaling sweep ran every W cell of a round
    # in one harness process, and a cell's throughput moved with the cell that
    # ran before it. A new artifact without the field is a finding.
    no_iso = copy.deepcopy(_GOOD_ABL)
    del no_iso["provenance"]["cell_isolation"]
    expect("a writer-scaling artifact that does not say its cells ran one process each",
           no_iso, "cell_isolation", _ABL_REL)
    multi = copy.deepcopy(_GOOD_ABL)
    multi["provenance"]["cell_isolation"] = "round"
    expect("a writer-scaling artifact whose cells shared a process", multi, "'round'", _ABL_REL)
    # Scoped by suite and name: the same shape under another concurrent name
    # owes no field, and a writer-scaling name outside the suite owes none.
    expect("a non-writer-scaling concurrent artifact is not asked for cell isolation",
           copy.deepcopy(_GOOD_CONC), None, _CONC_REL)
    if not owes_cell_isolation("concurrency/results/padded_writer_scaling_726b01fc.json"):
        failures.append("owes_cell_isolation() misses a padded writer-scaling artifact")
    if owes_cell_isolation("concurrency/results/baseline_concurrent_mixed.json"):
        failures.append("owes_cell_isolation() matches a mixed-workload artifact")
    # The grandfather mechanism, both directions, on a synthetic entry.
    saved_iso = dict(CELL_ISOLATION_GRANDFATHERED)
    CELL_ISOLATION_GRANDFATHERED[_ABL_REL] = ("1a2b3c4",)
    try:
        expect("a pre-§15 artifact at its pinned commit is exempt", no_iso, None, _ABL_REL)
        moved = copy.deepcopy(no_iso)
        moved["provenance"]["commit"] = "0000000"
        expect("the same artifact at another commit is enforced", moved, "cell_isolation", _ABL_REL)
        expect("... and says the entry must go", moved, "CELL_ISOLATION_GRANDFATHERED", _ABL_REL)
        fixed = copy.deepcopy(_GOOD_ABL)
        fixed["provenance"]["commit"] = "0000000"
        expect("a listed artifact re-measured with the field passes", fixed, None, _ABL_REL)
    finally:
        CELL_ISOLATION_GRANDFATHERED.clear()
        CELL_ISOLATION_GRANDFATHERED.update(saved_iso)
    for rel in CELL_ISOLATION_GRANDFATHERED:
        if not (BENCH / rel).is_file():
            failures.append(f"CELL_ISOLATION_GRANDFATHERED names a missing artifact: {rel}")
        elif not owes_cell_isolation(rel):
            failures.append(f"CELL_ISOLATION_GRANDFATHERED lists an artifact that owes no field: {rel}")

    # --- #880: which construction produced an interval --------------------
    # THE DEFECT THIS PINS: #882 added a fourth return value naming the
    # construction, and `scripts/fit_usl.py` — inside the same PR — kept
    # unpacking two, so its `try` raised and every interval silently became the
    # percentile fallback. A value callers may ignore drifts, so the census
    # reads the real producer files rather than a fixture: THE CALL SITES ARE
    # THE ASSERTION. Revert any one of them to the bare entry point, or discard
    # the fourth value there, and this goes red.
    real = ci_method_census()
    if real:
        failures.extend(f"the committed census is not clean: {f}" for f in real)

    # The discovery half. A fixture cannot catch a sweep that stops finding the
    # producers — then every rule above would be checking an empty set.
    importers = set(bca_importers())
    for rel in sorted(CI_METHOD_PRODUCERS | set(CI_METHOD_EXEMPT)):
        if rel not in importers:
            failures.append(f"bca_importers() does not find {rel} — CI_METHOD_ROOTS or "
                            f"IMPORTS_BCA is too narrow")
    if "scripts/bca_bootstrap.py" in (CI_METHOD_PRODUCERS | set(CI_METHOD_EXEMPT)):
        failures.append("the estimator module itself must not be in the census tables")
    # And not so wide that prose counts: `bindings/python/bench_concurrency.py`
    # names the module in a disclosure string and imports nothing.
    if "bindings/python/bench_concurrency.py" in importers:
        failures.append("IMPORTS_BCA matched a file that only mentions the module in prose")

    def census_expect(name, source, want_substr):
        got = producer_problems("fixture.py", source)
        if want_substr is None:
            if got:
                failures.append(f"{name}: expected no finding, got {got}")
        elif not any(want_substr in g for g in got):
            failures.append(f"{name}: expected a finding mentioning {want_substr!r}, got {got}")

    good_src = (
        "from bca_bootstrap import bca_bootstrap_ci_with_method\n"
        "def cell(samples):\n"
        "    mean, lo, hi, ci_method = bca_bootstrap_ci_with_method(samples)\n"
        '    return {"ci_lower": lo, "ci_upper": hi, "ci_method": ci_method}\n'
    )
    census_expect("a converted producer passes", good_src, None)

    census_expect(
        "a bare three-value call",
        good_src.replace("mean, lo, hi, ci_method = bca_bootstrap_ci_with_method(samples)",
                         "mean, lo, hi = bca_bootstrap_ci(samples)"),
        "bare three-value entry point")
    census_expect(
        "a bare ratio call",
        good_src.replace("mean, lo, hi, ci_method = bca_bootstrap_ci_with_method(samples)",
                         "mean, lo, hi = bca_bootstrap_ratio_ci(samples, samples)"),
        "bare three-value entry point")
    # A module-qualified bare call is the same defect and was the spelling the
    # esp32 harvester uses.
    census_expect(
        "a module-qualified bare call",
        good_src.replace("mean, lo, hi, ci_method = bca_bootstrap_ci_with_method(samples)",
                         "mean, lo, hi = bca_bootstrap.bca_bootstrap_ci(samples)"),
        "bare three-value entry point")
    # ... and is waivable per line, with a stated reason, for the one legitimate
    # use: asserting the two paths agree.
    census_expect(
        "a waived bare call",
        good_src.replace(
            "    mean, lo, hi, ci_method = bca_bootstrap_ci_with_method(samples)\n",
            "    mean, lo, hi, ci_method = bca_bootstrap_ci_with_method(samples)\n"
            "    # bare-entry-point: the assertion is that both paths agree\n"
            "    assert (mean, lo, hi) == bca_bootstrap_ci(samples)\n"),
        None)

    # THE DRIFT SHAPE the interpreter cannot catch: unpacking three from four
    # raises, but discarding the fourth is silent and compiles forever.
    census_expect(
        "the construction label discarded",
        good_src.replace("mean, lo, hi, ci_method =", "mean, lo, hi, _method ="),
        "discarded")
    census_expect(
        "the label bound but never recorded",
        good_src.replace('"ci_method": ci_method', '"n": 1'),
        "written out 0 time(s)")
    # THE WEAKNESS THIS COUNTS PER SITE: a file-wide "does `ci_method` appear"
    # check stays green when one call site of three stops recording it, because
    # the others still mention the name. Three bindings need three recordings.
    three_sites = (
        "from bca_bootstrap import bca_bootstrap_ci_with_method\n"
        "def a(s):\n"
        "    m, lo, hi, ci_method = bca_bootstrap_ci_with_method(s)\n"
        '    return {"ci_lower": lo, "ci_method": ci_method}\n'
        "def b(s):\n"
        "    m, lo, hi, ci_method = bca_bootstrap_ci_with_method(s)\n"
        '    return {"ci_lower": lo, "ci_method": ci_method}\n'
        "def c(s, cell):\n"
        "    m, lo, hi, ci_method = bca_bootstrap_ci_with_method(s)\n"
        '    cell["x_ci_method"] = ci_method\n'
    )
    census_expect("three sites, three recordings", three_sites, None)
    census_expect(
        "one of three sites stops recording",
        three_sites.replace('    cell["x_ci_method"] = ci_method\n', "    cell\n"),
        "bound at 3 `*_with_method` call site(s)")
    census_expect(
        "a producer that calls nothing",
        "from bca_bootstrap import bca_bootstrap_ci_with_method\n"
        'X = {"ci_method": None}\n',
        "never calls a `*_with_method` entry point")
    # A suite whose interval is a [lo, hi] pair has no `ci_lower` to prefix, and
    # its `<name>_method` key satisfies the source-side rule (set_algebra).
    census_expect(
        "a pair-shaped interval with its own label key",
        "from bca_bootstrap import bca_bootstrap_ratio_ci_with_method\n"
        "def cell(a, b):\n"
        "    r, lo, hi, m = bca_bootstrap_ratio_ci_with_method(a, b)\n"
        '    return {"ci_pooled_bca": [lo, hi], "ci_pooled_bca_method": m}\n',
        None)

    # The classification tables, both directions.
    saved_p, saved_e = set(CI_METHOD_PRODUCERS), dict(CI_METHOD_EXEMPT)
    try:
        CI_METHOD_PRODUCERS.discard("scripts/bench_baseline.py")
        dropped = ci_method_census()
        if not any("neither CI_METHOD_PRODUCERS nor CI_METHOD_EXEMPT" in f
                   and "bench_baseline" in f for f in dropped):
            failures.append(f"an unclassified importer must be a finding, got {dropped}")
        CI_METHOD_PRODUCERS.add("scripts/bench_baseline.py")
        CI_METHOD_PRODUCERS.add("scripts/does_not_exist.py")
        stale = ci_method_census()
        if not any("does not import" in f for f in stale):
            failures.append(f"a stale census entry must be a finding, got {stale}")
        CI_METHOD_PRODUCERS.discard("scripts/does_not_exist.py")
        CI_METHOD_EXEMPT["scripts/bench_baseline.py"] = "both, which is not a state"
        both = ci_method_census()
        if not any("both a producer and exempt" in f for f in both):
            failures.append(f"a doubly-listed module must be a finding, got {both}")
    finally:
        CI_METHOD_PRODUCERS.clear()
        CI_METHOD_PRODUCERS.update(saved_p)
        CI_METHOD_EXEMPT.clear()
        CI_METHOD_EXEMPT.update(saved_e)
    for rel, reason in CI_METHOD_EXEMPT.items():
        if not reason or len(reason) < 20:
            failures.append(f"CI_METHOD_EXEMPT[{rel}] carries no usable reason")

    # --- the artifact side: all intervals labelled, or none ---------------
    # None is the pre-#880 state and is reported by name, not enforced; SOME is
    # the failure, because that is a converted runner dropping the label at one
    # of its several interval sites.
    none_labelled = {"throughput": [{"writer_ci_lower": 1.0, "writer_ci_upper": 2.0,
                                     "scaling_factor_c_n_ci_lower": 0.9,
                                     "scaling_factor_c_n_ci_upper": 1.1}]}
    if partial_label_problems("x.json", none_labelled):
        failures.append("an artifact that labels nothing must not be enforced")
    all_labelled = {"throughput": [{"writer_ci_lower": 1.0, "writer_ci_upper": 2.0,
                                    "writer_ci_method": "bca",
                                    "scaling_factor_c_n_ci_lower": 0.9,
                                    "scaling_factor_c_n_ci_upper": 1.1,
                                    "scaling_factor_c_n_ci_method": "bca"}]}
    if partial_label_problems("x.json", all_labelled):
        failures.append(f"a fully labelled artifact must pass, got "
                        f"{partial_label_problems('x.json', all_labelled)}")
    half = {"throughput": [{"writer_ci_lower": 1.0, "writer_ci_upper": 2.0,
                            "writer_ci_method": "bca",
                            "scaling_factor_c_n_ci_lower": 0.9,
                            "scaling_factor_c_n_ci_upper": 1.1}]}
    got = partial_label_problems("x.json", half)
    if not any("not for 1 other" in g for g in got):
        failures.append(f"a half-labelled artifact must be a finding, got {got}")
    # An interval nested in a sub-object is reached too (`ns_per_transfer`).
    nested = {"cells": [{"ns_per_transfer": {"ci_lower": 1.0, "ci_upper": 2.0}},
                        {"ns_per_transfer": {"ci_lower": 1.0, "ci_upper": 2.0,
                                             "ci_method": "bca"}}]}
    got = partial_label_problems("x.json", nested)
    if not got:
        failures.append("a nested interval must be reached by the pairing check")

    # A counters artifact is collected from any directory under results/, not
    # only `multi_writer_olc/` -- a per-pin subdirectory is where a
    # pin-sensitive arm's replicates go, and it was outside the gate.
    import tempfile  # noqa: PLC0415
    with tempfile.TemporaryDirectory() as td:
        nested = Path(td) / SUITES[0] / "results" / "counters" / "pin_x" / "run1"
        nested.mkdir(parents=True)
        (nested / "counters_probe.json").write_text("{}")
        (Path(td) / SUITES[0] / "results" / "counters_root.json").write_text("{}")
        (nested / "profile_probe.json").write_text("{}")
        names = sorted(p.name for p in artifacts(Path(td)))
    if names != ["counters_probe.json", "counters_root.json", "profile_probe.json"]:
        failures.append(f"counters artifacts under results/** were not all collected: {names}")

    # An interval stored as a `[lo, hi]` pair is an interval. This is the shape
    # every `S(R)` in the #802 concurrent artifacts takes, verbatim from
    # `baseline_concurrent_reads_amended_h1.json`; before the pair form was
    # counted, those artifacts escaped the census entirely.
    s7 = {"scaling": {"paced": {"S(7)": {"point": 0.624, "ci": [0.618, 0.630], "n": 5,
                                         "rounds_raw": [0.62, 0.63, 0.62, 0.62, 0.63]}}}}
    iv, lb = ci_method_keys(s7)
    if iv != {"scaling.paced.S(7)."} or lb:
        failures.append(f"a `ci: [lo, hi]` pair must count as one unlabelled interval, "
                        f"got intervals={iv} labelled={lb}")
    half_pair = {"scaling": {"paced": {"S(4)": {"ci": [0.70, 0.74], "ci_method": "bca"},
                                       "S(7)": {"ci": [0.618, 0.630]}}}}
    if not any("not for 1 other" in g for g in partial_label_problems("x.json", half_pair)):
        failures.append("a half-labelled set of `ci` pairs must be a finding")
    suffixed = {"arms": [{"p_cores_ci": [1.0, 2.0], "p_cores_ci_method": "bca"}]}
    iv, lb = ci_method_keys(suffixed)
    if iv != lb or not iv:
        failures.append(f"`p_cores_ci` must pair with `p_cores_ci_method`, got {iv} / {lb}")
    not_intervals = {"ci": "github-actions", "a": {"ci": None}, "b": {"ci": [1.0, 2.0, 3.0]},
                     "c": {"ci": [True, False]}, "d": {"ci": ["0.1", "0.2"]}}
    iv, _ = ci_method_keys(not_intervals)
    if iv:
        failures.append(f"only a pair of two numbers is an interval, got {iv}")

    # D2 errata A5: a D2 counter artifact owes the host guard's record; the
    # four dispatched under A4 are named, and no other suite's artifact owes it.
    d2 = copy.deepcopy(_GOOD)
    d2["rounds_raw"] = [{"round": 0}]
    d2_rel = D2_GUARD_PREFIX + "2m_a5_run1.json"
    expect("a D2 artifact without the guard record", copy.deepcopy(d2), "`provenance.host_guard` missing", rel=d2_rel)
    d2["provenance"]["host_guard"] = {"start": {"verdict": "quiet"}, "watcher_ok": True,
                                      "run": {"samples": 60, "voids": 0}}
    expect("a D2 artifact with the guard record", copy.deepcopy(d2), None, rel=d2_rel)
    for drop, want in ((("start", "verdict"), "start.verdict"), (("run", "samples"), "run.samples"),
                       (("run", "voids"), "run.voids"), (("watcher_ok",), "watcher_ok")):
        broken = copy.deepcopy(d2)
        node = broken["provenance"]["host_guard"]
        for k in drop[:-1]:
            node = node[k]
        del node[drop[-1]]
        expect(f"a D2 guard record without {want}", broken, f"lacks {want}", rel=d2_rel)
    bare = copy.deepcopy(d2)
    del bare["provenance"]["host_guard"]
    for rel in sorted(D2_GUARD_GRANDFATHERED):
        expect(f"an A4-era D2 artifact ({rel})", copy.deepcopy(bare), None, rel=rel)
    expect("another suite's counter artifact", copy.deepcopy(bare), None,
           rel="patricia_comparison/results/counters_prefix_scan_d1.json")
    if len(D2_GUARD_GRANDFATHERED) != 4 or not all(artifact_path(r).is_file() for r in D2_GUARD_GRANDFATHERED):
        failures.append(f"the A4-era D2 artifacts named must be the four committed ones: {sorted(D2_GUARD_GRANDFATHERED)}")

    # §36.12 item 4: the set ordered-readers artifact owes the same record.
    for rel in sorted(GUARD_REQUIRED):
        expect(f"{rel} without the guard record", copy.deepcopy(bare), "`provenance.host_guard` missing", rel=rel)
        if guard_record_problems(rel, d2["provenance"]):
            failures.append(f"{rel} with a well-formed guard record must owe nothing")

    for msg in failures:
        print(f"  FAIL {msg}")
    if failures:
        print(f"check_bench_provenance.py --self-test: {len(failures)} failure(s)")
        return 1
    print("check_bench_provenance.py --self-test: all checks passed")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--self-test", action="store_true")
    args = ap.parse_args()
    return _self_test() if args.self_test else run()


if __name__ == "__main__":
    sys.exit(main())
