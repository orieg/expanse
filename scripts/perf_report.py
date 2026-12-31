#!/usr/bin/env python3
"""Render the CI performance and architecture telemetry report from benchmark output.

Turns `cargo bench --bench instructions` output (callgrind counts, see
`docs/BENCHMARKING.md`) into a structured markdown report comparing this branch
against its merge base, plus deterministic memory density and cache simulation.

Why a comparison and not just numbers: callgrind counts are exact and
reproducible, so a delta between two commits is real signal at 0.1%
resolution — unlike wall-clock, where this project has already measured
a ~15-20% noise floor on shared CI runners. The report therefore leads
with deterministic instruction and memory deltas.

Usage:
    perf_report.py --head head.txt [--base base.txt] [--bytes bytes.txt]
                   [--bytes32 bytes32.txt] [--base-ref main]
                   [--vs-stock vs_stock.txt] [--v3 v3.txt]
                   [--head-to-head head_to_head.md] > report.md
"""

from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
from pathlib import Path
from typing import Any, Dict, List, Tuple

ANSI = re.compile(r"\x1b\[[0-9;]*m")
# Matches headers like:
# "instructions::cost::map_insert random:"random""
# "smoke_cost::map_insert sequential"
# "cost::set32_insert"
HEADER = re.compile(r"^([\w:]+)::(\w+)(?:\s+([^:\s]+):?.*)?$")
METRIC = re.compile(r"^\s{2,}([\w+ ]+):\s+([\d,]+)\|")

# `.github/bench-suites.json` is the single source of truth for the suite
# vocabulary (#410) and, since #413, for which arms are third-party baselines
# and which Expanse arm each one is the symmetric twin of. Detection is never
# heuristic: an arm this file does not classify is reported as undeclared
# rather than quietly assumed to be our own code.
BENCH_SUITES = Path(__file__).resolve().parent.parent / ".github" / "bench-suites.json"

METRICS = ["Instructions", "Estimated Cycles", "L1 Hits", "LL Hits", "RAM Hits"]
NOISE_PCT = 0.1

# Operations count (N) per arm, which `Ins / Op` divides by. These entries
# describe arms of the harnesses no `HARNESS_BENCH_N_MAP` scope claims:
# `instructions.rs` (POP = 50,000), `search_instructions.rs` and
# `leaf_cap_cascaded.rs`. An arm of a scoped harness never reads this map.
BENCH_N_MAP: Dict[str, int] = {
    # Point Queries & Lookups
    "map_get": 50_000,
    "set_contains": 50_000,
    # Batched descent (#430): same probe count as their scalar twins, so the
    # per-key columns are directly comparable.
    "map_get_batch": 50_000,
    "set_contains_batch": 50_000,
    # Cascaded-regime read path (#715, `benches/leaf_cap_cascaded.rs`): 1M
    # probes per arm over a 1M-key structure at λ = 30.52.
    "cascaded_set_contains": 1_000_000,
    "cascaded_map_get": 1_000_000,
    "map32_get": 500,
    # Range Scans & Ordered Traversal (100 windows * 100 span = 10,000 keys)
    "map_range": 10_000,
    "set_range": 10_000,
    "map_iterate": 50_000,
    "set_iterate": 50_000,
    # `dense_leaf` generates `(POP / 32) * 32 = 1,562 * 32 = 49,984` keys across
    # 32-key `LeafBitmap1` leaves (`pop = 32 > LEAF1_CAP = 25`).
    "set_iterate/dense_leaf": 49_984,
    # The compare suite's 10,000-key iteration cells (#1687).
    "map_iterate/random_10k": 10_000,
    "map_iterate/sparse_10k": 10_000,
    "set_iterate/random_10k": 10_000,
    "set_iterate/sparse_10k": 10_000,
    # The buffered-batch candidate (#1871): the same walks as their
    # `*_iterate` twins, so the per-key columns compare directly.
    "map_iterate_batched": 50_000,
    "set_iterate_batched": 50_000,
    "set_iterate_batched/dense_leaf": 49_984,
    "map_iterate_batched/random_10k": 10_000,
    "map_iterate_batched/sparse_10k": 10_000,
    "set_iterate_batched/random_10k": 10_000,
    "set_iterate_batched/sparse_10k": 10_000,
    # Composed union by a `Peekable` merge (#1871): one op per union key,
    # the 33,333 draw indices divisible by 2 or 3 (`built_set_pair`).
    "set_or_count": 33_333,
    "set_or_count_batched": 33_333,
    # Snapshot by deep copy (#1103): keys copied.
    "map_clone": 50_000,
    "set_clone": 50_000,
    "map_nav": 50_000,
    "map_prev": 50_000,
    "set_nav": 50_000,
    "set_prev": 50_000,
    "map_cursor_scan": 50_000,
    "map_range_cursor_scan": 50_000,
    "map_count_below": 50_000,
    "set_count_below": 50_000,
    # Inclusive range counts (`count_range`): one call per range, 50k ranges
    # in every cell (`short`, `pair` and `whole` shapes).
    "map_count_range": 50_000,
    "set_count_range": 50_000,
    "blobmap32_scan": 2_000,
    # Mutations & Churn
    "map_insert": 50_000,
    "set_insert": 50_000,
    "map_ins_slot": 50_000,
    "map_remove": 50_000,
    "set_remove": 50_000,
    # The stress-ng `judy` stressor's phases (#1666): `gen_index(i)` keys at
    # its `--judy-size` minimum, default and maximum; one op per key.
    "map_ins_slot/gen_4m": 4_194_304,
    # The arm-level entry is `gen_256k`, stress-ng's default size.
    "map_remove_revgen": 262_144,
    "map_remove_revgen/gen_1k": 1_024,
    "map_remove_revgen/gen_4m": 4_194_304,
    # The stress-ng `sparsematrix` judy gets (#1680): hit phase plus miss
    # phase, two probes per draw. The arm-level entry is `sm_10k`.
    "map_get_slot_ptr": 20_000,
    "map_get_slot_ptr/sm_1m": 2_000_000,
    # `map_get` over the same sparsematrix maps and probes, through `get`.
    "map_get/sm_10k": 20_000,
    "map_get/sm_1m": 2_000_000,
    # One op is one small tree's whole life: box, 20 inserts, mem_used, free.
    "map_small_tree": 500,
    # Drain/refill and oscillation (#1119): an oscillate cycle is one insert
    # plus one remove; refill counts the drain and the refill; clear_refill
    # counts the refill.
    "map_oscillate": 50_000,
    "set_oscillate": 50_000,
    "map_refill": 100_000,
    "set_refill": 100_000,
    "map_clear_refill": 50_000,
    "set_clear_refill": 50_000,
    "map_churn": 50_000,
    # Remove retention (docs/benchmarks/remove_retention/METHODOLOGY.md §7):
    # `*_remove_partial` counts its 137,500 removes (200,000 -> 62,500); the
    # oscillation counts OSC_CYCLES (8) x SUBTREE_E (1,024) x 2 x band
    # operations (band2 is the base entry); the isolating pairs count one operation per driven expanse
    # (SUBTREE_E = 1,024).
    "set_remove_partial": 137_500,
    "map_remove_partial": 137_500,
    # `*_rebuild_drained` counts the 62,500 keys the drained tree keeps: one
    # clone of it plus the drop of the drained tree.
    "set_rebuild_drained": 62_500,
    "map_rebuild_drained": 62_500,
    # `*_compact_drained` counts the same 62,500 keys: one compact() of the
    # drained tree (METHODOLOGY section 12.7; Refs #1200).
    "set_compact_drained": 62_500,
    "map_compact_drained": 62_500,
    "sync_set_compact_drained": 62_500,
    "sync_map_compact_drained": 62_500,
    "sync_set_compact_baseline": 62_500,
    "sync_map_compact_baseline": 62_500,
    # 32-bit rebuild and compact arms of the remove-retention suite (#1200):
    # 62,500 keys kept after partial draining.
    "set32_rebuild_drained": 62_500,
    "map32_rebuild_drained": 62_500,
    "set32_compact_drained": 62_500,
    "map32_compact_drained": 62_500,
    # `*_shrink_drained` counts the same 62,500 keys: one shrink_to_fit() of the
    # drained tree.
    "set_shrink_drained": 62_500,
    "map_shrink_drained": 62_500,
    "map_regrow_after_shrink": 137_500,
    # Bulk construction: `ExpanseMap::from_sorted_iter` and `collect()` over
    # the same 50,000 entries.
    "map_from_sorted_iter": 50_000,
    "map_collect": 50_000,
    # 32-bit bulk construction arms (#1200 Path B): 10,000 keys/entries.
    "set32_from_sorted_iter": 10_000,
    "set32_insert_sorted": 10_000,
    "map32_from_sorted_iter": 10_000,
    "map32_insert_sorted": 10_000,
    "set_subtree_boundary_oscillate": 32_768,
    "set_subtree_boundary_oscillate/band9": 147_456,
    "set_subtree_split": 1_024,
    "set_subtree_split_control": 1_024,
    "set_subtree_condense": 1_024,
    "set_subtree_condense_control": 1_024,
    # Concurrent wrappers on one thread (#568): the `OCC=true` engine with
    # an uncontended mutex; same probe count as their plain twins.
    "sync_map_insert": 50_000,
    "sync_set_insert": 50_000,
    "sync_map_get": 50_000,
    "sync_map_prev_locked": 50_000,
    "sync_map_prev": 50_000,
    "sync_set_prev_locked": 50_000,
    "sync_set_next_after_scan_locked": 50_000,
    "sync_set_prev": 50_000,
    "sync_set_next_after_scan": 50_000,
    # Full ascending scans (#1142): one step per entry of the 50k-key map.
    "sync_map_next_after_scan": 50_000,
    "sync_map_scan": 50_000,
    # Concurrent counts under a writer (#1144): `COUNT_OPS` steps each over
    # the 50k-key map (`benches/instructions.rs`).
    "sync_map_count_locked": 1_000,
    "sync_map_write_twin": 1_000,
    "sync_map_count_after_write": 1_000,
    "sync_set_contains": 50_000,
    "sync_map_churn": 50_000,
    "sync_map_remove": 50_000,
    "sync_map_compare_exchange": 50_000,
    "sync_map_update": 50_000,
    "sync_set_churn": 50_000,
    "sync_set_remove": 50_000,
    # A shared top `BranchU` across its demotion floor (#1079): the drain arms
    # remove its `FLOOR_DIGITS` (200) one-key digits; the band arm counts
    # band crossings, two per cycle over `BAND_CYCLES` (100).
    "sync_map_drain_floor": 200,
    "sync_set_drain_floor": 200,
    "sync_map_branchu_band": 200,
    "set32_insert": 10_000,
    "map32_insert": 10_000,
    "map32_remove": 2_000,
    "set32_remove": 2_000,
    # The `SyncExpanseMap32` writer on one thread (#1187): `S32W_OPS`
    # mutations per arm (`benches/instructions.rs`).
    "sync32_map_write": 2_000,
    # One `SyncExpanseMap32` reader's `try_get` (#1274): `S32R_OPS` probes,
    # half hits and half misses (`benches/instructions.rs`).
    "sync32_map_get": 4_000,
    # 32-bit ordered walks over the 2,000-key `keys32` maps and sets.
    "map32_iterate": 2_000,
    "set32_iterate": 2_000,
    # 32-bit ordered navigation from each of the 2,000 `keys32` probes.
    "map32_nav": 2_000,
    "map32_prev": 2_000,
    # The range arms walk `0..=Key32::MAX / 2`: every sequential and clustered
    # key lies below it, but the uniform-random keys span all 32 bits and
    # 1,007 of the 2,000 do (replicating `keys32("random")`).
    "map32_range": 2_000,
    "map32_for_each_range": 2_000,
    "set32_range": 2_000,
    "map32_range/random": 1_007,
    "map32_for_each_range/random": 1_007,
    "set32_range/random": 1_007,
    # 32-bit skip-scan cursor arms (#1962): 500 ascending stride-4 targets.
    "set32_cursor_advance": 500,
    "set32_cursor_advance_stateless": 500,
    "map32_cursor_advance": 500,
    "map32_cursor_advance_stateless": 500,
    # String maps: one pass over `str_keys` (POP = 50,000); churn counts one
    # per key, as `map_churn` does.
    "strmap_insert": 50_000,
    "strmap_insert_plain": 50_000,
    "strmap_get": 50_000,
    "strmap_churn": 50_000,
    "strmap_oscillate": 50_000,
    "strmap_refill": 100_000,
    "strmap_clear_refill": 50_000,
    # 50 drain-and-refill cycles of 1,000 keys.
    "strmap_refill_small": 100_000,
    # Prefix scan (#1096): entries yielded by 64 prefixes over `path_keys`;
    # `built_path_strmap` asserts the count, so it cannot drift from the arm.
    "strmap_prefix_scan": 12_547,
    # `paths_dense` (λ = 0.954, the suite's 1M key-sharing regime).
    "strmap_prefix_scan/paths_dense": 12_544,
    # The same scans through `cursor_prefix`: same entry counts.
    "strmap_prefix_bounded": 12_547,
    "strmap_prefix_bounded/paths_dense": 12_544,
    # Per-prefix intercept: 64 seeks, one step each.
    "strmap_prefix_seek": 64,
    # Unbounded cursor walk over every path key.
    "strmap_cursor_scan": 50_000,
    # Order-preserving escape transcoding arms, ordered bytes map wrapper arms, and raw string map twins (#808, `docs/ARCHITECTURE.md` §3.7.6).
    "strmap_transcode_insert": 50_000,
    "strmap_transcode_get": 50_000,
    "strmap_transcode_cursor": 50_000,
    "ordered_bytesmap_insert": 50_000,
    "ordered_bytesmap_get": 50_000,
    "ordered_bytesmap_cursor": 50_000,
    "ordered_bytesmap_cursor_into": 50_000,
    "strmap_raw_insert": 50_000,
    "strmap_raw_get": 50_000,
    "strmap_raw_cursor": 50_000,
    "domain_dict_insert": 50_000,
    "domain_dict_get": 50_000,
    "bytesmap_insert": 50_000,
    "bytesmap_get": 50_000,
    "bytesmap_churn": 50_000,
    # zmap-shaped 8-byte keys (#1671): POP inserts or removes; the get arm
    # probes POP present keys and POP absent ones from the same generator,
    # shuffled together (50% hits).
    "bytesmap_fixed8_insert": 50_000,
    "bytesmap_fixed8_get": 100_000,
    "bytesmap_fixed8_remove": 50_000,
    # `ExpanseShortBytesMap` twins (#1681): the zmap shape as above, and the
    # `routes` get over the 50k present keys.
    "short_bytesmap_insert": 50_000,
    "short_bytesmap_get": 100_000,
    "short_bytesmap_get/routes": 50_000,
    "short_bytesmap_remove": 50_000,
    # `short` string keys (#730): one pass over `short_keys` (POP = 50,000),
    # plain and through `SyncExpanseStrMap` on one thread.
    "strmap_get_short": 50_000,
    "sync_strmap_get_short": 50_000,
    # `ExpanseDnsMap` on wire names: one pass over `dns_wire_names`
    # (POP = 50,000), the conversion to the stored key included.
    "dnsmap_get": 50_000,
    "dnsmap_closest_encloser": 50_000,
    "dnsmap_predecessor": 50_000,
    "dnsmap_predecessor_name": 50_000,
    "sync_strmap_insert_short": 50_000,
    "sync_strmap_churn_short": 50_000,
    # The coarse-mutex wrappers' mutations on one thread (#929): one pass over
    # `str_keys` or `keys("random")` (POP = 50,000); churn counts one per key.
    "sync_strmap_insert": 50_000,
    "sync_strmap_remove": 50_000,
    "sync_strmap_churn": 50_000,
    "sync_strmap_update": 50_000,
    "sync_strmap_compare_exchange": 50_000,
    # Ascending UUIDv4 strings through the string wrapper (#1162): one pass
    # over `uuid_keys_sorted` (UUID_POP = 20,000).
    "sync_strmap_insert_sorted": 20_000,
    "sync_strmap_scan_locked": 50_000,
    "sync_strmap_next_after_scan_locked": 50_000,
    "sync_strmap_scan_pointops": 50_000,
    "sync_strmap_scan": 50_000,
    # Short scans through the string batch cursor (#1645): counted per scan,
    # the unit a refill cap would change; SHORT_SCANS = 1,000.
    "sync_strmap_short_scan": 1_000,
    "sync_strmap_short_scan_capped": 1_000,
    # Whole-tree memory reads through the string wrapper (#1586): each
    # `mem_used` walks every shell and suffix leaf; MEM_USED_READS = 4.
    "sync_strmap_mem_used": 4,
    "sync_bytesmap_insert": 50_000,
    "sync_bytesmap_remove": 50_000,
    "sync_bytesmap_churn": 50_000,
    "sync_blobmap_insert": 50_000,
    "sync_blobmap_remove": 50_000,
    # Every probe absent (#1280): `fresh_keys("random")`, POP = 50,000.
    "sync_blobmap_remove_miss": 50_000,
    "sync_blobmap_churn": 50_000,
    # The byte-string and blob map paths the arms above left uncovered (#929):
    # one pass over `str_keys` or `keys("random")` (POP = 50,000). `overwrite`
    # is one present-key insert per key; churn counts one per key.
    "bytesmap_remove": 50_000,
    "bytesmap_overwrite": 50_000,
    "blobmap_insert": 50_000,
    "blobmap_insert_inline": 50_000,
    "blobmap_get": 50_000,
    "blobmap_remove": 50_000,
    "blobmap_overwrite": 50_000,
    "blobmap_churn": 50_000,
    "sync_bytesmap_get": 50_000,
    "sync_bytesmap_overwrite": 50_000,
    "sync_bytesmap_update": 50_000,
    "sync_bytesmap_compare_exchange": 50_000,
    "sync_blobmap_get": 50_000,
    "sync_blobmap_get_into": 50_000,
    "sync_blobmap_overwrite": 50_000,
    "sync_blobmap_compare_exchange": 50_000,
    # One compaction each, counted per live record it moves (POP = 50,000).
    "blobmap_compact": 50_000,
    "sync_blobmap_compact": 50_000,
    # Inserts triggering the compaction / reclamation path at the capacity ceiling (N = 1,000, 10 reclaims).
    "blobmap_insert_reclaiming": 1_000,
    "sync_blobmap_insert_reclaiming": 1_000,
    # Plain inserts after a compaction, reaching the advance that frees its
    # retired chunk set (#1481): 2 x ADVANCE_EVERY + 1 = 65.
    "sync_blobmap_reclaim_free": 65,
    # Search suite (`search_instructions.rs`): one arm is one whole set-algebra
    # call over a prepared pair, so N = 1 is the ops count and `Ins / Op` reads
    # as instructions per operation. Declared, not left to the fallback in
    # `get_bench_n`, which cannot tell a one-operation arm from an arm nobody
    # registered (§8.1). `scripts/check_bench_shapes.py` fails on an arm that
    # reaches that fallback.
    "expanse_composed_and": 1,
    "expanse_composed_andnot": 1,
    "expanse_composed_or": 1,
    "expanse_materialize": 1,
    "expanse_native_and": 1,
    "expanse_native_andnot": 1,
    "expanse_native_or": 1,
    "expanse_wand": 1,
    "roaring_and": 1,
    "roaring_andnot": 1,
    "roaring_materialize": 1,
    "roaring_or": 1,
    "roaring_wand": 1,
}

# Operations counts scoped to one harness (#981). An arm's name does not
# identify its harness: `map_get` is 50,000 probes in `instructions.rs` and
# 10,000 in the trie smoke harness, so a map keyed by arm name alone divided
# every harness by whichever population its key happened to describe.
#
# A scope is the `<bench target>::<group>` prefix iai-callgrind prints ahead
# of each arm (`parse_full` records it in `origins`), or `<bench target>` alone
# when one count table serves every group of that target. The group is needed
# where a target names two harnesses: both `smoke_instructions.rs` files build
# the bench target `smoke_instructions`, told apart by their groups.
#
# A scoped harness is closed: an arm missing from its scope is unregistered
# (a named `::notice::` here, an error in `scripts/check_bench_shapes.py`) and
# never falls through to `BENCH_N_MAP`, which is how the defect arose.
HARNESS_BENCH_N_MAP: Dict[str, Dict[str, int]] = {
    # `crates/expanse-capi/benches/vs_stock.rs`: `POP = 30_000`; every arm is
    # one pass over `keys(dist)` or its shuffled probe stream, and
    # `str_keys(dist)` derives from `keys(dist)`, so the `judysl_*` arms run
    # `POP` too. `random_big` runs `POP_BIG = 1_500_000`. Churn counts one per
    # probe (an upsert, a fresh insert and its delete), as `map_churn` does.
    "vs_stock": {
        "judyl_insert": 30_000,
        "judyl_get": 30_000,
        "judyl_get/random_big": 1_500_000,
        "judyl_churn": 30_000,
        # The remaining JudyL entry points (#1742), over the `POP` array: one
        # call per probe. A traversal (`judyl_next`, `judyl_prev`) is `POP`
        # steps and the miss that ends it; `judyl_free` is one call, counted
        # per key freed.
        "judyl_del": 30_000,
        "judyl_count": 30_000,
        "judyl_by_count": 30_000,
        "judyl_first": 30_000,
        "judyl_last": 30_000,
        "judyl_next": 30_000,
        "judyl_prev": 30_000,
        # Every 64th probe (`EMPTY_STRIDE`): ceil(30_000 / 64) searches.
        "judyl_first_empty": 469,
        "judyl_next_empty": 469,
        "judyl_last_empty": 469,
        "judyl_prev_empty": 469,
        "judyl_free": 30_000,
        # Whole lives of `SMALL_ARRAYS = 1_000` arrays of 1 to 64 keys: the
        # count is arrays, so `Ins / Op` is instructions per array life.
        "judyl_small_array": 1_000,
        "judy1_set": 30_000,
        "judy1_test": 30_000,
        # The remaining Judy1 entry points, over the `POP` array, counted as
        # their JudyL twins are: one call per probe, a traversal per step,
        # every 64th probe for the empty-index searches, `judy1_free` per key.
        "judy1_unset": 30_000,
        "judy1_count": 30_000,
        "judy1_by_count": 30_000,
        "judy1_first": 30_000,
        "judy1_last": 30_000,
        "judy1_next": 30_000,
        "judy1_prev": 30_000,
        "judy1_first_empty": 469,
        "judy1_next_empty": 469,
        "judy1_last_empty": 469,
        "judy1_prev_empty": 469,
        "judy1_free": 30_000,
        "judysl_insert": 30_000,
        "judysl_get": 30_000,
        # The remaining JudySL entry points, over the `POP` string array: one
        # call per probe, a traversal per step, `judysl_free` per key freed.
        "judysl_del": 30_000,
        "judysl_first": 30_000,
        "judysl_last": 30_000,
        "judysl_next": 30_000,
        "judysl_prev": 30_000,
        "judysl_free": 30_000,
        # zmap-shaped 8-byte JudyHS keys (#1671): `POP` inserts or deletes;
        # the get arm probes every present key and `POP` absent ones.
        "judyhs_insert": 30_000,
        "judyhs_get": 60_000,
        "judyhs_del": 30_000,
        # ~40-byte route keys (#1681): `POP` inserts or deletes; the get arm
        # probes every present key and `POP` absent ones.
        "judyhs_long_insert": 30_000,
        "judyhs_long_get": 60_000,
        "judyhs_long_del": 30_000,
        # OQGraph's two-bit colour map (#1682): every Judy1 call of one
        # breadth-first search's tape, 12n + 2 for n vertices (8n tests, 3n
        # sets, n unsets, 2 frees; `colour_map_common::census`). The bare name
        # is the `n10k` count.
        "judy1_colour": 120_002,
        "judy1_colour/n100k": 1_200_002,
    },
    # `crates/expanse/benches/smoke_instructions.rs`: `POP = 10_000`, one pass
    # over `keys(dist)`, `str_keys` or the shuffled probe stream per arm.
    "smoke_instructions::smoke_cost": {
        "map_get": 10_000,
        "set_contains": 10_000,
        "map_insert": 10_000,
        "set_insert": 10_000,
        "map_ins_slot": 10_000,
        "map_churn": 10_000,
        "strmap_insert": 10_000,
        "strmap_get": 10_000,
        "strmap_churn": 10_000,
        "bytesmap_insert": 10_000,
        "bytesmap_get": 10_000,
        "bytesmap_churn": 10_000,
    },
    # `crates/expanse/benches/rmw_instructions.rs` (#1395): `POP = 50_000`, one
    # `compare_exchange` or `update` per key of a shuffled probe stream per arm.
    # The target alone scopes it: every arm sits in the one `rmw` group.
    "rmw_instructions": {
        "sync_map_cas": 50_000,
        "sync_map_update_rmw": 50_000,
        "sync_strmap_cas": 50_000,
        "sync_strmap_update_rmw": 50_000,
        "sync_bytesmap_cas": 50_000,
        "sync_bytesmap_update_rmw": 50_000,
        "sync_bytesmap_cas_remove": 50_000,
        "sync_blobmap_cas": 50_000,
        "sync_blobmap_update_rmw": 50_000,
        "sync_map_cas_insert": 50_000,
        "sync_strmap_cas_insert": 50_000,
        "sync_bytesmap_cas_insert": 50_000,
    },
    # `crates/expanse-capi/benches/smoke_instructions.rs`: `POP = 10_000`, one
    # pass over `keys(dist)`, `str_keys` or the shuffled probe stream per arm.
    "smoke_instructions::smoke_capi_cost": {
        "judyl_insert": 10_000,
        "judyl_get": 10_000,
        "judy1_set": 10_000,
        "judy1_test": 10_000,
        "judysl_insert": 10_000,
        "judysl_get": 10_000,
    },
}

# Subsystem categories for structured reporting
CATEGORIES: List[Tuple[str, str, set[str]]] = [
    (
        "point_queries",
        "#### 🔍 Point Queries & Lookups",
        {
            "map_get",
            "map_get_slot_ptr",
            "set_contains",
            "map_get_batch",
            "set_contains_batch",
            "cascaded_set_contains",
            "cascaded_map_get",
            "map32_get",
            "sync32_map_get",
            "sync_map_get",
            "sync_set_contains",
            "judyl_get",
            "judyl_count",
            "judyl_by_count",
            "judy1_count",
            "judy1_by_count",
            "judy1_test",
            "judy1_colour",
            "judysl_get",
            "judyhs_get",
            "bytesmap_fixed8_get",
            "judyhs_long_get",
            "short_bytesmap_get",
            "strmap_get",
            "strmap_transcode_get",
            "ordered_bytesmap_get",
            "strmap_raw_get",
            "domain_dict_get",
            "bytesmap_get",
            "strmap_get_short",
            "sync_strmap_get_short",
            "dnsmap_get",
            "dnsmap_closest_encloser",
            "dnsmap_predecessor",
            "dnsmap_predecessor_name",
            "blobmap_get",
            "sync_bytesmap_get",
            "sync_blobmap_get",
            "sync_blobmap_get_into",
        },
    ),
    (
        "range_scans",
        "#### ⚡ Range Scans & Ordered Traversal",
        {
            "map_range",
            "set_range",
            "map_iterate",
            "set_iterate",
            "map_iterate_batched",
            "set_iterate_batched",
            "set_or_count",
            "set_or_count_batched",
            "map_clone",
            "set_clone",
            "map_nav",
            "map_prev",
            "set_nav",
            "set_prev",
            "map32_nav",
            "map32_prev",
            "judyl_first",
            "judyl_last",
            "judyl_next",
            "judyl_prev",
            "judyl_first_empty",
            "judyl_next_empty",
            "judyl_last_empty",
            "judyl_prev_empty",
            "judy1_first",
            "judy1_last",
            "judy1_next",
            "judy1_prev",
            "judy1_first_empty",
            "judy1_next_empty",
            "judy1_last_empty",
            "judy1_prev_empty",
            "judysl_first",
            "judysl_last",
            "judysl_next",
            "judysl_prev",
            "sync_map_prev_locked",
            "sync_map_prev",
            "sync_set_prev_locked",
            "sync_set_next_after_scan_locked",
            "sync_set_prev",
            "sync_set_next_after_scan",
            "map_cursor_scan",
            "map_range_cursor_scan",
            "sync_map_next_after_scan",
            "sync_map_scan",
            "map_count_below",
            "set_count_below",
            "map_count_range",
            "set_count_range",
            "sync_map_count_locked",
            "sync_map_count_after_write",
            "blobmap32_scan",
            "map32_iterate",
            "map32_range",
            "map32_for_each_range",
            "set32_iterate",
            "set32_range",
            "set32_cursor_advance",
            "set32_cursor_advance_stateless",
            "map32_cursor_advance",
            "map32_cursor_advance_stateless",
            "strmap_prefix_scan",
            "strmap_prefix_bounded",
            "strmap_prefix_seek",
            "strmap_cursor_scan",
            "sync_strmap_scan_locked",
            "sync_strmap_next_after_scan_locked",
            "sync_strmap_scan_pointops",
            "sync_strmap_scan",
            "sync_strmap_short_scan",
            "sync_strmap_short_scan_capped",
            "sync_strmap_mem_used",
            "strmap_transcode_cursor",
            "ordered_bytesmap_cursor",
            "ordered_bytesmap_cursor_into",
            "strmap_raw_cursor",
        },
    ),
    (
        "mutations",
        "#### ✍️ Mutations & Churn",
        {
            "map_insert",
            "set_insert",
            "map_ins_slot",
            "map_small_tree",
            "map_remove",
            "map_remove_revgen",
            "set_remove",
            "map_oscillate",
            "set_oscillate",
            "map_refill",
            "set_refill",
            "map_clear_refill",
            "set_clear_refill",
            "map_churn",
            "set_remove_partial",
            "map_remove_partial",
            "set_rebuild_drained",
            "map_rebuild_drained",
            "set_compact_drained",
            "map_compact_drained",
            "sync_set_compact_drained",
            "sync_map_compact_drained",
            "sync_set_compact_baseline",
            "sync_map_compact_baseline",
            "set32_rebuild_drained",
            "map32_rebuild_drained",
            "set32_compact_drained",
            "map32_compact_drained",
            "set_shrink_drained",
            "map_shrink_drained",
            "map_regrow_after_shrink",
            "map_from_sorted_iter",
            "map_collect",
            "set32_from_sorted_iter",
            "set32_insert_sorted",
            "map32_from_sorted_iter",
            "map32_insert_sorted",
            "set_subtree_boundary_oscillate",
            "set_subtree_split",
            "set_subtree_split_control",
            "set_subtree_condense",
            "set_subtree_condense_control",
            "sync_map_insert",
            "sync_set_insert",
            "sync_map_churn",
            "sync_map_remove",
            "sync_map_compare_exchange",
            "sync_map_update",
            "sync_map_write_twin",
            "sync_set_churn",
            "sync_set_remove",
            "sync_map_drain_floor",
            "sync_set_drain_floor",
            "sync_map_branchu_band",
            "set32_insert",
            "map32_remove",
            "set32_remove",
            "sync32_map_write",
            "judyl_insert",
            "judy1_set",
            "judyl_churn",
            "judyl_del",
            "judyl_free",
            "judyl_small_array",
            "judy1_unset",
            "judy1_free",
            "judysl_del",
            "judysl_free",
            "judysl_insert",
            "judyhs_insert",
            "judyhs_del",
            "bytesmap_fixed8_insert",
            "bytesmap_fixed8_remove",
            "judyhs_long_insert",
            "judyhs_long_del",
            "short_bytesmap_insert",
            "short_bytesmap_remove",
            "map32_insert",
            "strmap_insert",
            "strmap_insert_plain",
            "strmap_transcode_insert",
            "ordered_bytesmap_insert",
            "strmap_raw_insert",
            "domain_dict_insert",
            "strmap_churn",
            "strmap_oscillate",
            "strmap_refill",
            "strmap_clear_refill",
            "strmap_refill_small",
            "bytesmap_insert",
            "bytesmap_churn",
            "sync_strmap_insert_short",
            "sync_strmap_churn_short",
            "sync_strmap_insert",
            "sync_strmap_remove",
            "sync_strmap_churn",
            "sync_strmap_update",
            "sync_strmap_compare_exchange",
            "sync_strmap_insert_sorted",
            "sync_bytesmap_insert",
            "sync_bytesmap_remove",
            "sync_bytesmap_churn",
            "sync_blobmap_insert",
            "sync_blobmap_remove",
            "sync_blobmap_remove_miss",
            "sync_blobmap_churn",
            "bytesmap_remove",
            "bytesmap_overwrite",
            "blobmap_insert",
            "blobmap_insert_inline",
            "blobmap_remove",
            "blobmap_overwrite",
            "blobmap_churn",
            "blobmap_compact",
            "blobmap_insert_reclaiming",
            "sync_bytesmap_overwrite",
            "sync_bytesmap_update",
            "sync_bytesmap_compare_exchange",
            "sync_blobmap_overwrite",
            "sync_blobmap_compare_exchange",
            "sync_blobmap_compact",
            "sync_blobmap_insert_reclaiming",
            "sync_blobmap_reclaim_free",
        },
    ),
]


def parse_full(text: str) -> tuple[dict[str, dict[str, int]], dict[str, tuple[str, str]]]:
    """Parses one bench run's output.

    Returns `(counts, origins)` where `counts` is `{benchmark id -> {metric ->
    count}}` and `origins` is `{benchmark id -> (bench target, group)}` taken
    from the `<target>::<group>::<bench>` header iai-callgrind prints. The
    group is the `library_benchmark_group!` name declared in the bench source,
    so sectioning the report by it cannot drift from the source the way a
    second hardcoded name list would.
    """
    out: dict[str, dict[str, int]] = {}
    origins: dict[str, tuple[str, str]] = {}
    current: str | None = None
    for line in ANSI.sub("", text).splitlines():
        head = HEADER.match(line)
        if head:
            prefix, bench, arg = head.groups()
            current = f"{bench}/{arg}" if arg else bench
            target, _, group = prefix.rpartition("::")
            out[current] = {}
            origins[current] = (target, group)
            continue
        metric = METRIC.match(line)
        if metric and current:
            name, value = metric.group(1).strip(), metric.group(2).replace(",", "")
            try:
                out[current][name] = int(value)
            except ValueError:
                pass
    counts = {k: v for k, v in out.items() if v}
    return counts, {k: v for k, v in origins.items() if k in counts}


def parse(text: str) -> dict[str, dict[str, int]]:
    """{benchmark id -> {metric -> count}} from one bench run's output."""
    return parse_full(text)[0]


def load_arm_declarations(path: Path | str | None = None) -> dict[str, dict[str, Any]]:
    """`{bench target -> arms block}` from `.github/bench-suites.json`.

    A missing or unreadable manifest is not fatal — the report degrades to the
    pre-#413 shape (every arm treated as ours, no twin ratios) rather than
    failing a benchmark run over report metadata.
    """
    manifest_path = Path(path) if path else BENCH_SUITES
    try:
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as exc:
        print(f"warning: {manifest_path}: {exc}", file=sys.stderr)
        return {}
    out: dict[str, dict[str, Any]] = {}
    for suite in manifest.get("suites", []):
        arms = suite.get("arms")
        target = suite.get("target")
        if arms and target:
            out[target] = arms
    return out


def classify_arms(
    names: list[str],
    origins: dict[str, tuple[str, str]],
    declarations: dict[str, dict[str, Any]],
) -> tuple[set[str], list[str]]:
    """Splits run arms into third-party baselines and undeclared arms.

    Baseline membership is read from the manifest, never inferred from the
    arm's name: an arm whose bench target declares an `arms` block but which
    that block does not classify comes back in `undeclared` so the report can
    say so, rather than being silently treated as Expanse's own code.
    """
    baselines: set[str] = set()
    undeclared: list[str] = []
    for name in names:
        target = origins.get(name, ("", ""))[0]
        arms = declarations.get(target)
        if not arms:
            continue
        fn = name.split("/")[0]
        twins = arms.get("twins", [])
        if any(fn == t.get("baseline") for t in twins):
            baselines.add(name)
        elif any(fn == t.get("subject") for t in twins) or fn in set(arms.get("unpaired", [])):
            continue
        else:
            undeclared.append(name)
    return baselines, undeclared


def twin_rows(
    head: dict[str, dict[str, int]],
    origins: dict[str, tuple[str, str]],
    declarations: dict[str, dict[str, Any]],
    base: dict[str, dict[str, int]] | None = None,
) -> list[dict[str, Any]]:
    """One row per declared twin pair that this run measured on both sides.

    Each row carries *both* comparisons a reader needs about one arm — how it
    moved against the merge base, and where it stands against the competitor
    baseline over the same input — so the report never asks them to join two
    tables written in two framings (#421).

    Every field is computed from the parsed artifact; nothing here is a
    stamped narrative constant (AGENTS.md 8.2).
    """
    rows: list[dict[str, Any]] = []
    for name in head:
        target, group = origins.get(name, ("", ""))
        arms = declarations.get(target)
        if not arms:
            continue
        fn, _, arg = name.partition("/")
        twin = next((t for t in arms.get("twins", []) if t.get("subject") == fn), None)
        if not twin:
            continue
        peer = f"{twin['baseline']}/{arg}" if arg else twin["baseline"]
        if peer not in head:
            continue
        s_ins = head[name].get("Instructions", 0)
        b_ins = head[peer].get("Instructions", 0)
        if not b_ins:
            continue
        s_cyc = head[name].get("Estimated Cycles", 0)
        b_cyc = head[peer].get("Estimated Cycles", 0)
        # Merge-base counterparts. `None` means this run measured no base pass
        # for the arm — rendered as `new`, never as a fabricated 0%.
        s_base = (base or {}).get(name, {}).get("Instructions")
        b_base = (base or {}).get(peer, {}).get("Instructions")
        rows.append(
            {
                "target": target,
                "group": group,
                "arg": arg or "—",
                "subject": name,
                "subject_fn": fn,
                "baseline": peer,
                "subject_ins": s_ins,
                "baseline_ins": b_ins,
                "subject_base_ins": s_base,
                "baseline_base_ins": b_base,
                "subject_delta": pct(s_ins, s_base) if s_base else None,
                "ratio": s_ins / b_ins,
                # The same ratio at the merge base. With a pinned dependency
                # this moves exactly with `subject_delta`; if the baseline ever
                # does move (crate or compiler bump) the two diverge, and this
                # is the column that shows it.
                "base_ratio": (s_base / b_base) if s_base and b_base else None,
                "cycles_ratio": (s_cyc / b_cyc) if b_cyc else None,
                "subject_label": arms.get("subject_label", "Expanse"),
                "baseline_label": arms.get("baseline_label", twin["baseline"]),
            }
        )
    return rows


def baseline_pinned_note(
    rows: list[dict[str, Any]],
    base_present: bool,
    baseline_label: str,
    base_ref: str,
) -> str:
    """One derived sentence about whether the ratio column has one moving side.

    A ratio reads as two-sided by default. When the competitor is a pinned
    dependency its arm measures identically in both passes, so every movement
    in the ratio column is our arm's movement — a reader must not think two
    things are varying. Which case holds is read out of this run's own two
    passes, never assumed (AGENTS.md 8.2).
    """
    denominators = {r["baseline"]: (r["baseline_ins"], r["baseline_base_ins"]) for r in rows}
    if not denominators:
        return ""
    if not base_present:
        return (
            f"This run has no merge-base pass, so whether the {baseline_label} arms "
            "moved cannot be established from it. Do not read the ratio column as "
            "one-sided here."
        )
    moved = [(n, b, h) for n, (h, b) in denominators.items() if b is not None and b != h]
    unknown = [n for n, (_, b) in denominators.items() if b is None]
    if moved:
        detail = ", ".join(f"`{n}`: {b:,} → {h:,}" for n, b, h in sorted(moved))
        return (
            f"**{len(moved)} {baseline_label} arm(s) moved between the merge-base and "
            f"head passes** ({detail}). Both sides of the ratio column changed in this "
            "run, so a movement in it is not attributable to our arm alone. A baseline "
            "move is a dependency or toolchain fact, not a change this branch made."
        )
    if unknown:
        arm_list = ", ".join(f"`{n}`" for n in sorted(unknown))
        return (
            f"**{len(unknown)} {baseline_label} arm(s) have no merge-base counterpart** "
            f"({arm_list}), so this run cannot show that the ratio column's denominator "
            "held still. Read those ratios as absolute standings only."
        )
    sample_name, (sample_ins, _) = sorted(denominators.items())[0]
    return (
        f"**The {baseline_label} side is pinned.** All {len(denominators)} baseline arm(s) "
        f"measured identically in the merge-base (`{base_ref}`) and head passes — "
        f"`{sample_name}` is {sample_ins:,} in both — so the ratio column's denominator "
        "does not vary. Every movement in it is our arm's movement, rescaled; it changes "
        "otherwise only when the dependency crate or the compiler is bumped."
    )


def render_twins(
    rows: list[dict[str, Any]],
    base_ref: str = "origin/main",
    base_present: bool = False,
    baseline_ledger: list[dict[str, Any]] | None = None,
) -> list[str]:
    """Section 1's symmetric-twin table: one row per Expanse arm, carrying both
    the merge-base delta and the competitor ratio.

    Split framings were the defect this shape fixes (#421): a delta-framed
    table and an absolute-framed one, in two places, with nothing marking the
    switch. Here both columns sit on the same row under their own headers, so
    neither frame can be carried into the other.

    The ratio is given as a bare number in a labelled column and is never
    narrated. Prose of the form "Nx more than" states `(N+1)x` the baseline,
    not `Nx` — it overstates by one multiple of the denominator — and "Nx
    fewer" is not a defined quantity at all. Both forms shipped here before
    (#413); a labelled column cannot be misread that way.

    Deliberately verdict-free. The ratio is the deliverable; whether a given
    value clears a gate is a separate question with its own metric (#403's
    Track 2 threshold is written for wall-clock, not instructions), and this
    report does not answer it."""
    if not rows:
        # No pair measured on both sides. Any baseline arm this run *did*
        # measure still has to be inspectable rather than dropped.
        ledger = render_baseline_ledger(baseline_ledger or [], "Third-party", base_ref)
        return ledger + [""] if ledger else []
    labels = sorted({(r["subject_label"], r["baseline_label"]) for r in rows})
    subject_label, baseline_label = labels[0] if len(labels) == 1 else ("Expanse", "baseline")
    pair = " vs ".join(labels[0]) if len(labels) == 1 else "Expanse vs baseline"
    # The division is spelled out in the header so a bare `3.51x` cannot be
    # read backwards. `ratio_reading` used to state direction in a sentence,
    # but phrased it "Nx more than B", which asserts (N+1)xB -- wrong by one
    # multiple of the denominator. Encoding the division here keeps the
    # direction the sentence supplied without restating the arithmetic.
    ratio_header = (
        f"{subject_label} &divide; {baseline_label} (instruction count, not time)"
    )
    if base_present:
        intro = (
            f"One row per {subject_label} arm, carrying both comparisons: how the arm "
            f"moved against the merge base, and where it stands against the "
            f"{baseline_label} arm built from the same generated input by the same setup "
            "function. The two columns are different questions in different frames — a "
            "percentage change and an absolute standing — and neither is derived from "
            "the other."
        )
        lines = [
            f"#### ⚖️ {pair} — symmetric twins (identical inputs)",
            "",
            intro,
            "",
            f"| Group | Case | Arm | Instructions | vs `{base_ref}` | {ratio_header} |",
            "|:---|:---|:---|---:|---:|---:|",
        ]
    else:
        # No merge-base pass: there is no delta to put beside the ratio, and an
        # all-`—` column would read as "no change" rather than "not measured".
        lines = [
            f"#### ⚖️ {pair} — symmetric twins (identical inputs)",
            "",
            f"One row per {subject_label} arm against the {baseline_label} arm built "
            "from the same generated input by the same setup function. This run has no "
            f"merge-base pass, so it carries where each arm stands and not how it moved.",
            "",
            f"| Group | Case | Arm | Instructions | {ratio_header} |",
            "|:---|:---|:---|---:|---:|",
        ]
    for r in rows:
        cells = [
            f"| `{r['group']}` | `{r['arg']}` | `{r['subject_fn']}` | {r['subject_ins']:,} "
        ]
        if base_present:
            delta = fmt_delta(r["subject_delta"]) if r["subject_delta"] is not None else "`new`"
            cells.append(f"| {delta} ")
        if r.get("base_ratio"):
            cells.append(f"| {r['ratio']:.2f}x &larr; {r['base_ratio']:.2f}x |")
        else:
            cells.append(f"| {r['ratio']:.2f}x |")
        lines.append("".join(cells))
    note = baseline_pinned_note(rows, base_present, baseline_label, base_ref)
    if note:
        lines += ["", note]
    lines += [
        "",
        f"The ratio column is **reported, not graded**: instructions measure how much "
        f"work a kernel does, not how long it takes, and no gate in this repo is "
        f"written against it. `vs {baseline_label}` is an exact count ratio over "
        "identical input — it is not a wall-clock ratio and does not predict one.",
    ]
    cycles = [r for r in rows if r["cycles_ratio"]]
    if cycles:
        worst = max(cycles, key=lambda r: r["cycles_ratio"])
        best = min(cycles, key=lambda r: r["cycles_ratio"])
        lines += [
            "",
            f"Modeled est.-cycles ratio over the same pairs spans "
            f"**{best['cycles_ratio']:.2f}x** (`{best['subject']}`) to "
            f"**{worst['cycles_ratio']:.2f}x** (`{worst['subject']}`).",
        ]
    lines.extend(render_baseline_ledger(baseline_ledger or [], baseline_label, base_ref))
    lines.append("")
    return lines


def render_baseline_ledger(
    ledger: list[dict[str, Any]],
    baseline_label: str,
    base_ref: str,
) -> list[str]:
    """Third-party baseline arms, collapsed: absolute counts kept available but
    subordinate.

    A baseline is the reference the ratio column divides by, not a subject this
    branch is answerable for, so it gets no row in the merge-base comparison
    (#421). Its count still has to be inspectable — that is what this block is.
    """
    if not ledger:
        return []
    lines = [
        "",
        "<details>",
        f"<summary><b>{baseline_label} baseline arms — absolute instruction counts "
        f"({len(ledger)} arms)</b></summary>",
        "",
        f"Reference arms, not subjects: third-party code this branch does not change. "
        f"They are excluded from the merge-base comparison and from the regression "
        f"gate, and appear above only as the denominator of the `vs {baseline_label}` "
        "column.",
        "",
        f"| Baseline arm | Instructions | At merge base `{base_ref}` |",
        "|:---|---:|---:|",
    ]
    for entry in ledger:
        base_ins = entry.get("base_ins")
        if base_ins is None:
            at_base = "not measured"
        elif base_ins == entry["ins"]:
            at_base = "identical"
        else:
            at_base = f"{base_ins:,}"
        lines.append(f"| `{entry['name']}` | {entry['ins']:,} | {at_base} |")
    lines += ["", "</details>"]
    return lines


def pct(head: int, base: int) -> float:
    """Percent change of `head` over `base`.

    A zero base is refused rather than rendered as "no change": a count of 0
    is a broken instrument, and the old `0.0` return turned a base pass that
    counted nothing into a green gate over every arm (#1216). Zero-count arms
    are removed at the parse boundary (`apply_zero_count_policy`), so nothing
    reaching this function should carry one.
    """
    if base == 0:
        raise ValueError(f"pct: zero base (head={head}); a zero count must be rejected before comparison")
    return (head - base) / base * 100.0


def parse_allow_regression(pr_body: str) -> str | None:
    """Extracts a regression-override reason from a PR body.

    Only the strict `allow-regression: <nonempty reason>` form (optionally
    inside an HTML comment) is accepted — the directive must *begin its own
    line*, then a colon plus a reason on that same line. A bare
    `allow-regression` substring, `perf-override: approved`, or a quoted copy
    of the policy text (`allow-regression: <reason>`) does NOT approve
    anything: a PR quoting the docs must never silently pass the gate.

    The line anchor is load-bearing, not cosmetic. Without it any prose
    mention arms the override, because the reason group swallows the rest of
    the line: a PR describing this very mechanism in a markdown table cell
    (``| with `allow-regression:` in the PR body | exit 0 |``) parsed as the
    reason "` in the PR body | exit 0 |" and silently approved every
    regression on every perf gate in the run. Found that way, on #437.
    """
    for match in re.finditer(
        r"^[ \t]*(?:<!--[ \t]*)?allow-regression:[ \t]*([^\n]+)",
        pr_body,
        re.IGNORECASE | re.MULTILINE,
    ):
        reason = match.group(1).strip()
        # Strip trailing HTML-comment close / stray backticks from inline quoting.
        reason = re.sub(r"(?:--!?>|`)+\s*$", "", reason).strip()
        if reason and not reason.lower().startswith("<reason>"):
            return reason
    return None


# A citation that locates a measurement: a CI run URL, or a repo-relative path
# to a committed artifact. A bare commit SHA does not qualify — it names a
# revision, not a measurement of it.
CITATION = re.compile(
    r"https?://github\.com/[\w.-]+/[\w.-]+/actions/runs/\d+"
    r"|(?:results|docs|crates|scripts|benches)/[\w./-]+\.(?:json|txt|csv|md|svg)",
    re.IGNORECASE,
)


def override_citation(reason: str) -> str | None:
    """The resolvable citation in an `allow-regression:` reason, if any.

    AGENTS.md §6 admits the override only when its reason carries a citation
    that locates the measurement behind it — a CI run URL or a committed
    artifact path — so every number the reason states can be checked against
    a source. §8.7 already requires that of published numbers; the override
    line was the one place a number decided a gate outcome while exempt.

    Unsourced prose approves nothing. On #524 the reason
    "reduces random lookup branch mispredictions by 45.6% (1.49 vs 2.74 per
    probe)" turned the gate green over 25 regressions, worst +48.33%; the
    count behind that figure appears in no run, and it compared a hit=100 arm
    against a hit=50 baseline. The like-for-like value was -5.8%.
    """
    match = CITATION.search(reason)
    return match.group(0) if match else None


def override_names_arms(reason: str, regressed: list[str]) -> list[str]:
    """The regressed arms an override reason does **not** name.

    AGENTS.md §6: an `allow-regression:` reason "must name the arms it
    approves". A citation locates the measurement; naming the arms is what
    bounds the approval to them. Without it one line silently approves every
    regression in the run, including ones nobody looked at — the override
    stops being a decision about specific numbers and becomes a blanket
    disarm.

    #822 is the shape this exists to catch: `allow-regression: zero-sharing
    per-writer coordination under feature lock-padded (refs CI run …)`. It
    carries a resolvable citation, so `override_citation` admitted it — but it
    names no arm, states no number, and the run it cites is a *failure* at a
    superseded head. Had the final run regressed, that line would have turned
    the gate green over arms it never mentioned.

    An arm is named if its benchmark id appears in the reason, in whole or as
    its bench-name tail (`instructions::cost::sync_map_insert/random` is named
    by "sync_map_insert"), so a reason may use the short form a human writes.
    """
    unnamed: list[str] = []
    haystack = reason.lower()
    for name in regressed:
        tail = name.rsplit("::", 1)[-1]
        stem = tail.split("/", 1)[0]
        if tail.lower() in haystack or stem.lower() in haystack:
            continue
        unnamed.append(name)
    return unnamed


# A citation locates a measurement; freshness decides whether it is a
# measurement *of the code under review*. AGENTS.md §6 already voids an
# override whose citation is unresolvable — a citation that resolves to a run
# which never produced a report, or to an artifact regenerated before the very
# change it is asked to excuse, is unresolvable in substance while resolving
# syntactically.
#
# Three merged overrides motivate this, one per shape:
#
#   #822  cited run 34490311084 — conclusion `failure`, head 2cf974a9, which
#         the branch's later force-push rewrote away. Its Callgrind job failed
#         at the guard with every benchmark step green, so the run does hold a
#         report — of a commit that is not in the history.
#   #827  cited run 34528753689 — conclusion `cancelled`, head dfc5f456, again
#         rewritten away by a rebase. Its Callgrind job reports "regression
#         guard did not run — missing benchmark output", so the +1.35% and
#         +0.85% quoted from it appear nowhere in it. (Both figures were in
#         fact correct; the post-rebase run measured them. The line cited a
#         run that could not have.)
#   #826  cited BOTH `docs/benchmarks/concurrency/results/fallback_maturity.json`
#         and run 34520803753. The run was `success` at an ancestor — valid.
#         The artifact was last regenerated by #828, *after* #826's own leaf
#         change, so at gate time it described the ladder #826 replaced. Only
#         the artifact was checked, because `override_citation` returns the
#         first match and the path precedes the URL in that sentence.
#
# #826 is why every citation is checked rather than the first: its two
# citations disagreed — one valid, one stale — and which the gate saw was
# decided by word order alone. There the stale one happened to come first, so
# first-match would have caught it; write the same sentence with the run URL
# first and it would not. An override rests on every source it names.

# Terminal conclusions that carry no usable measurement. A run that was
# cancelled, timed out or never started may have skipped the very job whose
# numbers are quoted — which is exactly what happened on #827.
#
# `failure` is not among them. A PR with a real regression concludes `failure`
# *because* its guard tripped on numbers it measured, and CI reads the PR body
# from the event payload, so no run can cite itself: the regressing run is the
# only run that measures the regression. A `failure` run is admitted when its
# measurement jobs show the numbers exist (`measurement_problem`) — #841 had to
# commit a copy of its own run's counts to cite them before this distinction.
DEAD_CONCLUSIONS = frozenset(
    {
        "cancelled",
        "timed_out",
        "action_required",
        "startup_failure",
        "stale",
        "skipped",
    }
)

# The conclusion a run reaches when a regression guard trips. It is decided
# per job, never per run: the same conclusion also covers a benchmark that
# crashed before the guard could read anything.
GUARD_TRIP_CONCLUSION = "failure"

# `ci.yml` jobs that produce gated numbers, and the one step in each that
# gates them. Every step before the guard produces the numbers; the guard reads
# them, renders the report and fails the job when a regression trips. So a job
# that failed *at* its guard with every earlier step green holds a report, and
# one that failed earlier never reached it. The self-test pins these names
# against `ci.yml`, and pins that no earlier step in the job runs the gate — a
# step that both measured and gated would make a trip and a crash look alike.
MEASUREMENT_JOBS: dict[str, str] = {
    "Perf / Callgrind Deterministic Instructions": "Generate Report and Enforce Regression Guard",
    "Perf / Callgrind Fast Smoke (Ubuntu)": "Generate Report and Enforce Regression Guard",
    "Core / AArch64 Linux Tests & Callgrind": "Generate AArch64 Report and Enforce Regression Guard",
    "Perf / WebAssembly Fuel (wasm32 + wasm64, deterministic)": (
        "Fuel regression guard vs committed baseline"
    ),
}

# Display names a measurement job carried before a rename, mapped to its
# current name. A cited run keeps the name its job had when it ran, so without
# this a run from before the rename would have that job ignored and could be
# admitted although the job crashed before its guard. Never pinned against
# ci.yml: these names are the ones it no longer has.
RENAMED_MEASUREMENT_JOBS: dict[str, str] = {
    # The ubuntu-24.04-arm pool now serves Neoverse-V3 as well as N2.
    "Core / AArch64 Linux Tests & Callgrind (Neoverse N2)": "Core / AArch64 Linux Tests & Callgrind",
}

# Step conclusions under which a pre-guard step left its output behind. A step
# is `skipped` either because its `if:` was false (the merge-base pass on a
# push) or because an earlier step failed — and that earlier failure is itself
# visible, so `skipped` alone never hides a crash.
PRODUCED_STEP_CONCLUSIONS = frozenset({"success", "skipped"})

# Guard-step conclusions under which the guard ran to completion on the numbers.
RAN_GUARD_CONCLUSIONS = frozenset({"success", "failure"})

# `<sha>...<pr_head>` compare statuses under which the run's commit is reachable
# from the PR head. `diverged` means the cited commit was rewritten away;
# `behind` means the run measured a descendant the PR head does not contain.
REACHABLE_STATUSES = frozenset({"ahead", "identical"})

RUN_URL = re.compile(
    r"https?://github\.com/([\w.-]+/[\w.-]+)/actions/runs/(\d+)", re.IGNORECASE
)

# Freshness applies to *data* artifacts — a number resolves to a data file.
# Prose and figures (`.md`, `.svg`) are cited as rules and context, not as the
# source of a figure, and voiding an override because `docs/BENCHMARKING.md`
# predates the diff would be a false void.
DATA_ARTIFACT = re.compile(
    r"(?:results|docs/benchmarks)/[\w./-]+\.(?:json|csv|txt)", re.IGNORECASE
)

# Paths whose changes can move a gated number. An artifact regenerated before
# the newest commit touching these cannot describe the head being gated.
GATED_SOURCE_PATHS = ("crates", "include")


def override_citations(reason: str) -> list[str]:
    """Every citation in an `allow-regression:` reason, in order.

    `override_citation` answers "is this reason sourced at all", which is the
    §6 admission test. This answers "which sources does it rest on", which is
    what freshness is checked against: a reason carrying two citations rests on
    both. #826's two disagreed — a `success` run at an ancestor, and an
    artifact regenerated only after the change it was excusing — and nothing
    but word order decided which one `override_citation` returned.
    """
    return [m.group(0) for m in CITATION.finditer(reason)]


def _gh_json(path: str) -> dict[str, Any] | None:
    """`gh api <path>` as JSON, or None if the API is unavailable.

    None is "could not check" and never "checked and clean" (§8.1): the caller
    reports the citation as unverified and leaves the gate exactly as it found
    it, per §8.11.5's fail-open-with-notice contract for fork PRs and offline
    development environments.
    """
    try:
        out = subprocess.run(
            ["gh", "api", path],
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )
    except (OSError, subprocess.SubprocessError):
        return None
    if out.returncode != 0:
        return None
    try:
        parsed = json.loads(out.stdout)
    except json.JSONDecodeError:
        return None
    return parsed if isinstance(parsed, dict) else None


def gh_run_lookup(repo: str, run_id: str) -> dict[str, Any] | None:
    """`{conclusion, head_sha}` for a workflow run, or None if unavailable."""
    return _gh_json(f"repos/{repo}/actions/runs/{run_id}")


def gh_run_jobs(repo: str, run_id: str) -> list[dict[str, Any]] | None:
    """Every job of a run's latest attempt, with its steps, or None.

    None when any page is unavailable or the pages do not add up to the run's
    `total_count`: a partial job list could omit the very job that crashed, so
    it is "could not check", never a list to decide on.
    """
    jobs: list[dict[str, Any]] = []
    for page in range(1, 11):
        body = _gh_json(f"repos/{repo}/actions/runs/{run_id}/jobs?per_page=100&page={page}")
        if body is None:
            return None
        batch = body.get("jobs")
        total = body.get("total_count")
        if not isinstance(batch, list) or not isinstance(total, int):
            return None
        jobs.extend(j for j in batch if isinstance(j, dict))
        if len(jobs) >= total or not batch:
            return jobs if len(jobs) == total else None
    return None


def measurement_problem(jobs: list[dict[str, Any]]) -> str | None:
    """Why a `failure` run holds no usable measurement, or None if it does.

    Decided from the jobs listed in `MEASUREMENT_JOBS`. A measurement job that
    the path filter skipped measured nothing and is ignored; every one that
    started must have reached its guard, and at least one must have started.
    A run whose only failures are elsewhere (a lint job) still holds its
    numbers and is admitted here — the reachability check that follows is what
    ties them to the code under review.

    Residual: a guard step also fails when its head parse is empty, which
    follows a benchmark that exited 0 having printed nothing parseable. The
    step conclusions cannot tell that from a regression trip; only the job log
    can.
    """
    started = 0
    for job in jobs:
        name = str(job.get("name") or "")
        guard = MEASUREMENT_JOBS.get(RENAMED_MEASUREMENT_JOBS.get(name, name))
        if guard is None:
            continue
        conclusion = str(job.get("conclusion") or "").lower()
        if conclusion == "skipped":
            continue
        started += 1
        if conclusion == "success":
            continue
        if conclusion != GUARD_TRIP_CONCLUSION:
            return f"job `{name}` concluded `{conclusion or 'none'}` — it never reached its report"
        steps = sorted(
            (s for s in job.get("steps") or [] if isinstance(s, dict)),
            key=lambda s: int(s.get("number") or 0),
        )
        if not any(s.get("name") == guard for s in steps):
            return f"job `{name}` has no `{guard}` step — its report cannot be located"
        for step in steps:
            step_conclusion = str(step.get("conclusion") or "").lower()
            if step.get("name") == guard:
                if step_conclusion not in RAN_GUARD_CONCLUSIONS:
                    return (
                        f"job `{name}`'s regression guard concluded "
                        f"`{step_conclusion or 'none'}` — it never read the numbers"
                    )
                break
            if step_conclusion not in PRODUCED_STEP_CONCLUSIONS:
                return (
                    f"job `{name}` step `{step.get('name')}` concluded "
                    f"`{step_conclusion or 'none'}` before the regression guard ran — "
                    "the numbers it would report were never produced"
                )
    if not started:
        return "no measurement job ran in it — it holds no gated numbers"
    return None


# The flags that make a step a regression gate: `perf_report.py` and
# `wasm_fuel.py` fail their step on a regression only with these.
GATE_FLAGS = ("--fail-on-regression", "--check-baseline")


# Every `--head` file a measurement job's guard step must gate (#1958). Without
# this check `search-instruction-counts.txt` was written only to
# `$GITHUB_STEP_SUMMARY` and skipped by `--fail-on-regression`.
REQUIRED_GUARD_HEADS: dict[str, tuple[str, ...]] = {
    "Perf / Callgrind Deterministic Instructions": (
        "instruction-counts.txt",
        "rmw-instruction-counts.txt",
        "search-instruction-counts.txt",
    ),
}


def measurement_jobs_drift(ci_text: str) -> list[str]:
    """Where `ci.yml` no longer matches the layout `measurement_problem` reads.

    Each job in `MEASUREMENT_JOBS` must exist under its display name, carry
    its guard step, run a gate flag in that step, and run none in any step
    before it. The last is what makes a step conclusion evidence: a step that
    measured *and* gated fails the same way on a regression and on a crash.
    """
    blocks: list[list[str]] = []
    for line in ci_text.splitlines():
        if re.match(r"^  [A-Za-z0-9_-]+:\s*$", line):
            blocks.append([])
        elif blocks:
            blocks[-1].append(line)
    named: dict[str, list[str]] = {}
    for body in blocks:
        for line in body:
            m = re.match(r"^    name:\s*(.+?)\s*$", line)
            if m:
                named[m.group(1).strip("'\"")] = body
                break

    drift: list[str] = []
    for job_name, guard in MEASUREMENT_JOBS.items():
        body = named.get(job_name)
        if body is None:
            drift.append(f"job `{job_name}` not found in ci.yml")
            continue
        steps: list[tuple[str | None, str]] = []
        for line in body:
            if line.startswith("      - "):
                m = re.match(r"^      - name:\s*(.+?)\s*$", line)
                steps.append((m.group(1).strip("'\"") if m else None, line + "\n"))
            elif steps and not line.lstrip().startswith("#"):
                steps[-1] = (steps[-1][0], steps[-1][1] + line + "\n")
        names = [n for n, _ in steps]
        if guard not in names:
            drift.append(f"job `{job_name}` has no `{guard}` step")
            continue
        at = names.index(guard)
        for name, text in steps[:at]:
            if any(flag in text for flag in GATE_FLAGS):
                where = f"step `{name}`" if name else "an unnamed step"
                drift.append(
                    f"job `{job_name}` runs the gate before `{guard}` (in {where}) — "
                    "a failure there cannot be told from a crash"
                )
        if not any(flag in steps[at][1] for flag in GATE_FLAGS):
            drift.append(f"job `{job_name}`'s `{guard}` step runs no gate ({', '.join(GATE_FLAGS)})")
        for req_head in REQUIRED_GUARD_HEADS.get(job_name, ()):
            if f"--head {req_head}" not in steps[at][1]:
                drift.append(
                    f"job `{job_name}`'s `{guard}` step does not gate `--head {req_head}`"
                )
    return drift


def gh_ancestry(repo: str, sha: str, pr_head: str) -> str | None:
    """GitHub's compare status for `<sha>...<pr_head>`, or None if unavailable.

    The API is used rather than `git merge-base --is-ancestor` because a commit
    rewritten away by a force-push is unreachable locally but still resolvable
    through the API — and "unreachable locally" is indistinguishable from a
    shallow clone, so deciding it with local objects would misreport.
    """
    body = _gh_json(f"repos/{repo}/compare/{sha}...{pr_head}")
    if body is None:
        return None
    status = body.get("status")
    return status if isinstance(status, str) else None


def _git(*args: str) -> str | None:
    try:
        out = subprocess.run(
            ["git", *args], capture_output=True, text=True, timeout=30, check=False
        )
    except (OSError, subprocess.SubprocessError):
        return None
    return out.stdout.strip() if out.returncode == 0 else None


def git_tracked(path: str) -> bool | None:
    """Whether `path` is tracked at HEAD; None if git cannot answer."""
    out = _git("ls-files", "--error-unmatch", "--", path)
    if out is None:
        # `ls-files --error-unmatch` exits non-zero for an untracked path, so a
        # failure here is the answer "not tracked" whenever git itself ran.
        return False if _git("rev-parse", "--git-dir") is not None else None
    return True


def git_commit_time(rev_range: str | None, *paths: str) -> int | None:
    """Author time of the newest commit touching `paths`, or None."""
    args = ["log", "-1", "--format=%ct"]
    if rev_range:
        args.append(rev_range)
    out = _git(*args, "--", *paths)
    if out is None:
        return None
    return int(out) if out.isdigit() else None


def check_citation_freshness(
    reason: str,
    *,
    pr_head: str | None,
    base_ref: str | None,
    run_lookup: Any = gh_run_lookup,
    jobs_lookup: Any = gh_run_jobs,
    ancestry: Any = gh_ancestry,
    tracked: Any = git_tracked,
    commit_time: Any = git_commit_time,
) -> tuple[list[str], list[str]]:
    """`(problems, unverified)` for the citations an override reason rests on.

    A non-empty `problems` voids the override the same way an absent citation
    does: the gate stays armed and says which citation failed and why.
    `unverified` names citations the available instruments could not decide —
    reported as a notice, never as a pass (§8.1, §8.11.5).

    A cited run that concluded `failure` is admitted only when its measurement
    jobs reached their guards (`measurement_problem`): a tripped guard read
    real numbers, a crashed benchmark left none.
    """
    problems: list[str] = []
    unverified: list[str] = []

    newest_code: int | None = None
    code_range = f"{base_ref}..HEAD" if base_ref else None

    for citation in override_citations(reason):
        run = RUN_URL.fullmatch(citation)
        if run:
            repo, run_id = run.group(1), run.group(2)
            body = run_lookup(repo, run_id)
            if body is None:
                unverified.append(f"run {run_id} (GitHub API unavailable)")
                continue
            conclusion = str(body.get("conclusion") or "").lower()
            if not conclusion:
                # Still running. It may yet succeed, and citing the sibling job
                # of the run now gating is legitimate — so this is undecidable,
                # not a finding either way.
                unverified.append(f"run {run_id} (still in progress; no conclusion yet)")
                continue
            if conclusion in DEAD_CONCLUSIONS:
                problems.append(
                    f"run {run_id} concluded `{conclusion}` — a run that did not "
                    "complete may have skipped the job whose numbers are quoted"
                )
                continue
            if conclusion == GUARD_TRIP_CONCLUSION:
                # A tripped guard and a crashed benchmark both conclude
                # `failure`; only the jobs tell them apart.
                jobs = jobs_lookup(repo, run_id)
                if jobs is None:
                    unverified.append(
                        f"run {run_id} (concluded `failure`; its jobs could not be read "
                        "to tell a tripped guard from a crashed benchmark)"
                    )
                    continue
                missing = measurement_problem(jobs)
                if missing:
                    problems.append(f"run {run_id} concluded `failure` and {missing}")
                    continue
            head_sha = str(body.get("head_sha") or "")
            if not pr_head or not head_sha:
                unverified.append(f"run {run_id} (no head revision to compare against)")
                continue
            status = ancestry(repo, head_sha, pr_head)
            if status is None:
                unverified.append(f"run {run_id} (could not compare {head_sha[:8]} to head)")
            elif status not in REACHABLE_STATUSES:
                problems.append(
                    f"run {run_id} measured {head_sha[:8]}, which is `{status}` "
                    "relative to the PR head — it did not measure this code"
                )
            continue

        is_tracked = tracked(citation)
        if is_tracked is None:
            unverified.append(f"`{citation}` (git unavailable)")
            continue
        if not is_tracked:
            problems.append(f"`{citation}` is not a tracked file — the citation resolves to nothing")
            continue
        if not DATA_ARTIFACT.fullmatch(citation):
            continue
        if not code_range:
            # Without the base ref there is no branch to bound the comparison
            # to, and "newest crates/ commit in all of history" would void
            # every citation of an older baseline artifact. Report, never guess.
            unverified.append(f"`{citation}` (no base ref to date the branch's changes against)")
            continue
        if newest_code is None:
            newest_code = commit_time(code_range, *GATED_SOURCE_PATHS)
        if newest_code is None:
            # Either the branch changes no gated source — which is not
            # staleness — or git could not answer, which is not a finding.
            continue
        artifact_at = commit_time(None, citation)
        if artifact_at is None:
            unverified.append(f"`{citation}` (no commit history)")
        elif artifact_at < newest_code:
            problems.append(
                f"`{citation}` was last regenerated before this branch's newest "
                f"change under {'/'.join(GATED_SOURCE_PATHS)} — it describes the "
                "code this PR replaced (§8.7)"
            )

    return problems, unverified


def load_shapes_by_stem() -> dict[str, dict[str, str]] | None:
    """`{harness file stem -> workload shape}`, or None if unavailable.

    iai-callgrind names a bench `<target>::<group>::<bench>` and the target is
    the harness file stem, so this is the key a measured row joins on: target
    `search_instructions` resolves to `benches/search_instructions.rs` and
    thence to workload id `domain_search_instructions` (#487).
    """
    try:
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import check_bench_shapes

        return check_bench_shapes.shapes_by_stem(check_bench_shapes.get_repo_root())
    except Exception:
        return None


def load_ambiguous_stems() -> dict[str, list[str]]:
    """`{stem -> [workload ids]}` for bench targets that name several harnesses.

    Such a target cannot be joined to one shape, and guessing would state a
    population and hit rate the number may not have. Reported as ambiguous so
    the harness or its bench target gets renamed, rather than silently either
    mislabelled or counted as undeclared.
    """
    try:
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import check_bench_shapes

        return check_bench_shapes.ambiguous_stems(check_bench_shapes.get_repo_root())
    except Exception:
        return {}


def unresolved_shape_targets(
    names: list[str],
    origins: dict[str, tuple[str, str]] | None,
    shapes: dict[str, dict[str, str]] | None,
    ambiguous: dict[str, list[str]] | None = None,
) -> list[str]:
    """Bench targets in this report that resolve to no workload declaration.

    §8.1: a number whose shape cannot be resolved must not render as though it
    had one. A new bench target reaching a published report without a
    `# Workload shape` table is the condition #487 exists to prevent, so it is
    fatal rather than a blank cell.
    """
    if shapes is None:
        return []
    missing = set()
    for name in names:
        target = (origins or {}).get(name, ("", ""))[0]
        if target and target not in shapes and target not in (ambiguous or {}):
            missing.add(target)
    return sorted(missing)


def ambiguous_shape_targets(
    names: list[str],
    origins: dict[str, tuple[str, str]] | None,
    ambiguous: dict[str, list[str]] | None,
) -> list[str]:
    """Targets in this report whose name matches more than one harness."""
    if not ambiguous:
        return []
    hit = set()
    for name in names:
        target = (origins or {}).get(name, ("", ""))[0]
        if target in ambiguous:
            hit.add(target)
    return sorted(hit)


def render_workload_shapes(
    names: list[str],
    origins: dict[str, tuple[str, str]] | None,
    shapes: dict[str, dict[str, str]] | None,
    ambiguous: dict[str, list[str]] | None = None,
) -> list[str]:
    """The shape of every arm above, so a number is never read out of context.

    Two figures from harnesses whose probe cardinality differed by 366x once
    read as one observation in this repository's own documentation. The
    declarations that prevent that now exist and are gated; this renders them
    beside the numbers they describe (#487, #453 item A).
    """
    if shapes is None:
        return []
    present: dict[str, str] = {}
    for name in names:
        target = (origins or {}).get(name, ("", ""))[0]
        shape = shapes.get(target) if target else None
        if shape:
            present[shape["workload_id"]] = target
    clashing = [
        t
        for t in sorted(ambiguous or {})
        if any((origins or {}).get(n, ("", ""))[0] == t for n in names)
    ]
    if not present and not clashing:
        return []

    try:
        sys.path.insert(0, str(Path(__file__).resolve().parent))
    except Exception:
        return []

    lines = [
        "<details><summary><b>Workload shapes</b> — what each arm above measures</summary>",
        "",
        "| Workload | Population | Probes & reuse | Hit rate | Value dereference |",
        "|:---|:---|:---|:---|:---|",
    ]
    by_stem = {v: k for k, v in present.items()}
    for target in sorted(by_stem):
        sh = shapes[target]
        lines.append(
            f"| `{sh['workload_id']}` | {sh.get('population', '—')} | "
            f"{sh.get('probes_and_reuse', '—')} | {sh.get('hit_rate', '—')} | "
            f"{sh.get('value_dereference', '—')} |"
        )
    for target in clashing:
        lines.append(
            f"| `{target}` ⚠️ | *ambiguous* | *ambiguous* | *ambiguous* | *ambiguous* |"
        )

    lines += [
        "",
        "<sub>Declared in each harness's <code># Workload shape</code> table and gated by "
        "<code>scripts/check_bench_shapes.py</code>. Two figures are comparable only when "
        "their workload rows are (AGENTS.md §8.12). An arm marked <i>ambiguous</i> has a bench "
        "target name shared by more than one harness, so no shape can be attached to it "
        "without guessing — rename the target or the harness to resolve it.</sub>",
        "",
        "</details>",
        "",
    ]
    return lines


def callgrind_artifact(
    counts: dict[str, dict[str, int]],
    origins: dict[str, tuple[str, str]] | None,
    suite: str,
    host_desc: str,
    commit: str,
    run_id: str,
) -> dict[str, Any]:
    """A per-run artifact for a Callgrind suite, parallel to the criterion one.

    `bench_baseline.py --harvest` turns criterion's per-sample data into BCa
    intervals, but an iai-callgrind suite writes no `target/criterion`, so the
    Callgrind and `vs_stock` tables in `docs/visualizer_data.json` resolved to
    a test rather than to a run (#382 item 8). This emits the counts the report
    already parses, in the same artifact shape, so a published instruction
    figure resolves to the run that produced it (AGENTS.md §8.7).

    No interval is attached, deliberately. Callgrind counts are exact integers
    with zero run-to-run variance — §8.4 scopes interval requirements to
    continuous and sampling metrics, and an interval on an exact count would be
    wrong rather than missing. The `statistics` block says so rather than
    leaving a reader to wonder why the field is absent.
    """
    arms = []
    for name in sorted(counts):
        target, group = (origins or {}).get(name, ("", ""))
        arms.append(
            {
                "id": name,
                "bench_target": target,
                "group_id": group,
                "unit": "count",
                "metrics": dict(sorted(counts[name].items())),
            }
        )
    return {
        "schema": "expanse.baseline.v1",
        "kind": "callgrind_counts",
        "suite": suite,
        "provenance": {
            # Anonymised hardware description, never a hostname (§7 Privacy).
            "host_description": host_desc,
            "commit": commit,
            "run_id": run_id,
            "generated_by": "scripts/perf_report.py --emit-json",
            "source": "iai-callgrind stdout, parsed by perf_report.parse_full",
            # Which stock build a vs_stock ratio divides by; set by the
            # bare-metal workflow from scripts/stock_libjudy.py.
            **(
                {"stock_libjudy": os.environ["EXPANSE_STOCK_LIBJUDY"]}
                if suite == "vs_stock" and os.environ.get("EXPANSE_STOCK_LIBJUDY")
                else {}
            ),
        },
        "statistics": {
            "estimator": "exact counts retired under Valgrind/Callgrind",
            "method": "deterministic instrumentation, not sampling",
            "interval": None,
            "why_no_interval": (
                "Callgrind counts are exact integers with zero run-to-run "
                "variance. AGENTS.md §8.4 scopes CI requirements to continuous "
                "and sampling metrics; an interval here would be wrong, not "
                "missing."
            ),
        },
        "arms": arms,
    }


def head_parse_fatals(
    head: dict[str, dict[str, int]],
    base: dict[str, dict[str, int]] | None,
    min_base_fraction: float = 0.5,
) -> list[str]:
    """Fatal conditions for `--fail-on-regression` mode.

    A crashed benchmark run must never render '0 Regressions': an empty head
    parse, or a head that lost most of the base's arms (partial crash), is a
    hard failure rather than a quietly green report.
    """
    fatals: list[str] = []
    if not head:
        fatals.append(
            "head benchmark output parsed to zero benchmarks — the benchmark run "
            "crashed or produced no parseable output; refusing to report a green "
            "regression gate for a run that measured nothing"
        )
    elif base and len(head) < len(base) * min_base_fraction:
        fatals.append(
            f"head parsed only {len(head)} benchmark(s) vs {len(base)} in base "
            f"(<{min_base_fraction:.0%}) — partial benchmark crash suspected; "
            "the missing arms cannot be compared"
        )
    return fatals


def zero_count_arms(parsed: dict[str, dict[str, int]] | None) -> list[str]:
    """Arms whose `Instructions` count parsed as 0.

    No arm executes zero instructions. A 0 means Callgrind collected nothing
    for that arm (#1216: all 133 arms of a base pass read 0 while the workload
    ran under valgrind), so the count is not a measurement.
    """
    return sorted(n for n, m in (parsed or {}).items() if m.get("Instructions") == 0)


ZERO_BASE_POLICIES = ("no-baseline", "fatal")


def apply_zero_count_policy(
    head: dict[str, dict[str, int]],
    base: dict[str, dict[str, int]] | None,
    zero_base: str = "no-baseline",
) -> tuple[dict[str, dict[str, int]], dict[str, dict[str, int]] | None, list[str], list[str]]:
    """Removes zero-count arms before anything compares them.

    Returns `(head, base, fatals, notes)`:

    - a zero **head** arm is always fatal: the run under review measured
      nothing for it;
    - a zero **base** arm is fatal under `zero_base="fatal"` (a dispatch that
      named its base explicitly) and otherwise dropped from the comparison
      with a note, so a broken merge base degrades to NO BASELINE instead of
      blocking every pull request. A base left with no arm becomes `None`,
      which renders the NO BASELINE section.
    """
    if zero_base not in ZERO_BASE_POLICIES:
        raise ValueError(f"zero_base must be one of {ZERO_BASE_POLICIES}, not {zero_base!r}")
    fatals: list[str] = []
    notes: list[str] = []

    zero_head = zero_count_arms(head)
    if zero_head:
        fatals.append(
            f"head pass counted 0 instructions on {len(zero_head)}/{len(head)} arm(s) "
            f"({', '.join(f'`{n}`' for n in zero_head[:5])}{', …' if len(zero_head) > 5 else ''}) "
            "— Callgrind collected nothing for them, so they are not measurements"
        )
        head = {n: m for n, m in head.items() if n not in set(zero_head)}

    zero_base_arms = zero_count_arms(base)
    if base and zero_base_arms:
        summary = (
            f"base pass counted 0 instructions on {len(zero_base_arms)}/{len(base)} arm(s) "
            f"({', '.join(f'`{n}`' for n in zero_base_arms[:5])}{', …' if len(zero_base_arms) > 5 else ''})"
        )
        if zero_base == "fatal":
            fatals.append(
                f"{summary} — the base comparison measured nothing and cannot be reported"
            )
        else:
            notes.append(
                f"{summary}; those arms are excluded from the comparison"
            )
        base = {n: m for n, m in base.items() if n not in set(zero_base_arms)} or None
    return head, base, fatals, notes


def missing_arms(
    head: dict[str, dict[str, int]],
    base: dict[str, dict[str, int]] | None,
) -> list[str]:
    """Arms present in base but absent from head — reported explicitly, never
    silently dropped from the comparison."""
    if not base:
        return []
    return sorted(set(base) - set(head))


def verdict(delta: float) -> str:
    """Marker for one delta. Fewer instructions is better, always."""
    if abs(delta) < NOISE_PCT:
        return "="
    return "🟢" if delta < 0 else "🔴"


def fmt_delta(delta: float, is_bold: bool = True) -> str:
    if abs(delta) < NOISE_PCT:
        return "—"
    if is_bold:
        return f"**{delta:+.2f}%**"
    return f"{delta:+.2f}%"


def normalize_bench_name(bench_name: str) -> str:
    """Strips arms suffixes like _stock, _expanse, _expanse_dl and argument parts."""
    base_name = bench_name.split("/")[0]
    for suffix in ("_expanse_dl", "_expanse", "_stock"):
        if base_name.endswith(suffix):
            base_name = base_name[: -len(suffix)]
            break
    return base_name


def ops_candidates(bench_name: str) -> list[str]:
    """Keys an arm's ops count may be registered under, most specific first.

    A per-distribution entry (`map32_range/random`) wins over its arm's; the
    suffixed twins of one family (`judyl_get_stock/random_big`) resolve through
    the normalised name, with and without the distribution.
    """
    clean_name = normalize_bench_name(bench_name)
    base_name, _, arg = bench_name.partition("/")
    out: list[str] = []
    for key in (
        bench_name,
        f"{clean_name}/{arg}" if arg else clean_name,
        clean_name,
        base_name,
    ):
        if key not in out:
            out.append(key)
    return out


def harness_scope(origin: tuple[str, str] | None) -> str | None:
    """The `HARNESS_BENCH_N_MAP` scope an arm's origin falls under, if any."""
    if not origin:
        return None
    target, group = origin
    for scope in (f"{target}::{group}", target):
        if scope in HARNESS_BENCH_N_MAP:
            return scope
    return None


def ops_entry(
    bench_name: str, origin: tuple[str, str] | None = None
) -> tuple[str | None, str] | None:
    """`(scope, key)` of the ops entry an arm resolves to, or None.

    `scope` is None for a `BENCH_N_MAP` entry. An arm of a scoped harness is
    looked up in its scope only (#981).
    """
    scope = harness_scope(origin)
    table = HARNESS_BENCH_N_MAP[scope] if scope else BENCH_N_MAP
    for key in ops_candidates(bench_name):
        if key in table:
            return scope, key
    return None


def get_bench_n(bench_name: str, origin: tuple[str, str] | None = None) -> int:
    """Returns the operations count N for one arm (e.g. 'map_get/random' -> 50000).

    `origin` is the arm's `(bench target, group)` from `parse_full`. It decides
    which harness's counts apply: the same arm name runs different populations
    in different harnesses (#981).
    """
    entry = ops_entry(bench_name, origin)
    if entry is not None:
        scope, key = entry
        return (HARNESS_BENCH_N_MAP[scope] if scope else BENCH_N_MAP)[key]
    base_name = bench_name.split("/")[0]
    # An explicit count suffix on the arm name ('foo_10k'), anchored to the end:
    # an unanchored digit search read N = 32 out of `map32_range`.
    match = re.search(r"_(\d+[km]?)$", base_name.lower())
    if match:
        val_str = match.group(1)
        if val_str.endswith("m"):
            return int(val_str[:-1]) * 1_000_000
        elif val_str.endswith("k"):
            return int(val_str[:-1]) * 1_000
        elif val_str.isdigit() and int(val_str) > 1:
            return int(val_str)
    # Fail-open with a named notice (§8.11.5): the report still renders, but an
    # unregistered arm no longer passes as "one operation per invocation". A
    # genuinely one-op arm is declared with an explicit `1` above.
    scope = harness_scope(origin)
    print(
        f"::notice::perf_report: no ops entry for '{bench_name}'"
        + (f" in harness '{'::'.join(origin)}'" if origin else "")
        + " — `Ins / Op` shows the raw count (N = 1). Register it in "
        + (f"HARNESS_BENCH_N_MAP['{scope}']" if scope else "BENCH_N_MAP")
        + "; scripts/check_bench_shapes.py fails on this.",
        file=sys.stderr,
    )
    return 1


def format_n(n: int) -> str:
    """Formats N for table display, e.g. 50000 -> '50k', 500 -> '500', 1000000 -> '1M'."""
    if n >= 1_000_000:
        if n % 1_000_000 == 0:
            return f"{n // 1_000_000}M"
        return f"{n / 1_000_000:.1f}M"
    if n >= 1_000:
        if n % 1_000 == 0:
            return f"{n // 1_000}k"
        return f"{n / 1_000:.1f}k"
    return str(n)


def format_ins_per_op(ins: int, n: int, bold: bool = False) -> str:
    """Computes and formats Instructions / Op (N).

    N = 1 means no per-op count is known for this arm; printing the total a
    second time under a per-op heading is noise that reads like a measurement.
    Suppressed instead.
    """
    if n <= 1:
        return "—"
    ins_per_op = ins / n
    n_str = format_n(n)
    if bold:
        return f"**{ins_per_op:,.1f}** ({n_str})"
    return f"{ins_per_op:,.1f} ({n_str})"


def categorize_benchmarks(
    benchmarks: list[str],
    origins: dict[str, tuple[str, str]] | None = None,
) -> list[tuple[str, str, list[str]]]:
    """Partitions benchmark names into sections in fixed display order.

    Named subsystem categories come first. A `library_benchmark_group!` whose
    arms the named categories do not cover *at all* becomes its own section,
    titled with the group name the bench source declared — read out of the
    run's own headers, so a suite's grouping cannot drift from a second
    hardcoded list here. A group the named categories already split up (the
    core `instructions::cost` group) keeps its leftovers in 'Other & General',
    where they are genuinely miscellaneous rather than a coherent group.
    """
    categorized: list[tuple[str, str, list[str]]] = []
    seen = set()

    for cat_id, cat_title, prefix_set in CATEGORIES:
        matched = []
        for name in benchmarks:
            clean_name = normalize_bench_name(name)
            base_name = name.split("/")[0]
            if clean_name in prefix_set or base_name in prefix_set or name in prefix_set:
                matched.append(name)
                seen.add(name)
        if matched:
            categorized.append((cat_id, cat_title, matched))

    # A group is "claimed" when a named category already took any of its arms.
    claimed_groups = {
        (origins or {}).get(name, ("", ""))[1] for name in benchmarks if name in seen
    }

    rest = [name for name in benchmarks if name not in seen]
    by_group: dict[tuple[str, str], list[str]] = {}
    ungrouped: list[str] = []
    for name in rest:
        target, group = (origins or {}).get(name, ("", ""))
        if group and group not in claimed_groups:
            by_group.setdefault((target, group), []).append(name)
        else:
            ungrouped.append(name)

    for (target, group), members in by_group.items():
        label = f"{target}::{group}" if target else group
        categorized.append((f"group:{label}", f"#### 🧩 `{label}`", members))

    # Fallback: ensures no benchmark is ever dropped from the report.
    if ungrouped:
        categorized.append(("uncategorized", "#### 📦 Other & General", ungrouped))

    return categorized


def parse_bytes_64(text: str | None) -> tuple[bool, list[dict[str, Any]]]:
    """Parses bytes_per_key output table for 64-bit server architecture.
    
    Returns (all_compliant, rows).
    """
    if not text:
        return True, []

    all_compliant = "MEMORY BUDGET EXCEEDED" not in text
    rows_dict: dict[str, dict[str, Any]] = {}

    # Parse 1,000,000 population rows
    # Line pattern: dist pop set_bpk map_bpk
    # Ceilings mirror the enforced maxima in examples/bytes_per_key.rs (the CI
    # `memory-budget` gate); the displayed ceiling is derived from the values
    # this table actually enforces, never a separate hand-written figure.
    budgets = {
        "sequential": ("**Sequential**", 0.10, 9.00),
        "clustered": ("**Clustered**", 0.50, 9.00),
        "clustered-wide": ("**Clustered-Wide**", 0.30, 9.00),
        "random": ("**Random (Uniform)**", 9.00, 18.00),
        "sparse": ("**Sparse (High 24-bit)**", 17.00, 17.00),
    }

    for line in text.splitlines():
        parts = line.strip().split()
        if len(parts) >= 4 and parts[1] == "1000000":
            dist = parts[0].lower()
            if dist in budgets:
                try:
                    set_bpk = float(parts[2])
                    map_bpk = float(parts[3])
                    label, set_max, map_max = budgets[dist]
                    passed = set_bpk <= set_max and map_bpk <= map_max
                    if not passed:
                        all_compliant = False
                    rows_dict[dist] = {
                        "dist": label,
                        "pop": "1,000,000",
                        "set_bpk": f"**{set_bpk:.2f} B**",
                        "map_bpk": f"**{map_bpk:.2f} B**",
                        "ceiling": f"set ≤ {set_max:.2f} · map ≤ {map_max:.2f} B",
                        "status": "🟢 Pass" if passed else "🔴 Fail",
                    }
                except ValueError:
                    pass

    canonical_order = ["sequential", "clustered", "clustered-wide", "random", "sparse"]
    rows = [rows_dict[k] for k in canonical_order if k in rows_dict]
    # Append any remaining parsed rows not in canonical list
    for k, v in rows_dict.items():
        if k not in canonical_order:
            rows.append(v)

    return all_compliant, rows


def render_bytes_64_table(rows: list[dict[str, Any]], raw_fallback: str | None) -> list[str]:
    if not rows:
        if raw_fallback and raw_fallback.strip():
            return [
                "<details open>",
                "<summary><b>64-Bit Server Architecture (Bytes per Key)</b></summary>",
                "",
                "```",
                raw_fallback.strip(),
                "```",
                "",
                "</details>",
                "",
            ]
        return []

    lines = [
        "<details open>",
        "<summary><b>64-Bit Server Architecture (Bytes per Key)</b></summary>",
        "",
        "| Distribution | Population | ExpanseSet (B/key) | ExpanseMap (B/key) | Enforced Ceiling | Status |",
        "|:---|---:|---:|---:|---:|:---:|",
    ]
    for r in rows:
        lines.append(
            f"| {r['dist']} | {r['pop']} | {r['set_bpk']} | {r['map_bpk']} | {r['ceiling']} | {r['status']} |"
        )
    lines += [
        "",
        "*(Map bytes/key include the full 8-byte payload inline).* ",
        "</details>",
        "",
    ]
    return lines


def parse_bytes_32(text: str | None) -> tuple[bool, list[dict[str, Any]]]:
    """Parses bytes_per_key_32 output for 32-bit embedded architecture.

    The harness prints the guard it enforces beside each figure, so this reads
    the ceiling rather than keeping a second copy of it. It used to map arm
    titles onto a hardcoded ceilings table by substring, which had two silent
    failure modes: a new arm whose title contained an existing arm's keyword
    was reported under the wrong ceiling, and one that matched no keyword was
    dropped from the table entirely. Both are gone -- there is nothing left to
    match, and an unparseable row is now reported instead of skipped.

    Returns (all_compliant, rows).
    """
    if not text:
        return True, []

    rows: list[dict[str, Any]] = []
    all_compliant = "exceeded guard" not in text.lower()

    # Match lines like:
    # 1. Clustered sensor timestamps (N = 10000): 3120 bytes (0.3120 B/key, guard 1.00)
    pattern = re.compile(
        r"^\d+\.\s+([^(]+)\s*\(N\s*=\s*(\d+)\):\s*(\d+)\s*bytes\s*"
        r"\(([0-9.]+)\s*B/key,\s*guard\s*([0-9.]+)\)"
    )
    # A density line the pattern cannot read is a format drift between the
    # harness and this parser. Silently dropping it would under-report the
    # census, so it is surfaced (AGENTS.md 8.1).
    density_line = re.compile(r"^\d+\.\s+.*B/key")

    unparsed: list[str] = []
    for line in text.splitlines():
        stripped = line.strip()
        m = pattern.match(stripped)
        if not m:
            if density_line.match(stripped):
                unparsed.append(stripped)
            continue
        raw_title, n_str, total_bytes_str, bpk_str, guard_str = m.groups()
        bpk = float(bpk_str)
        guard_val = float(guard_str)
        passed = bpk <= guard_val
        if not passed:
            all_compliant = False
        rows.append(
            {
                "workload": f"**{raw_title.strip()}**",
                "pop": f"{int(n_str):,}",
                "total_bytes": f"{int(total_bytes_str):,} B",
                "bpk": f"**{bpk:.2f} B**",
                "ceiling": f"\u2264 {guard_val:.2f} B",
                "status": "\U0001F7E2 Pass" if passed else "\U0001F534 Over",
            }
        )

    if unparsed:
        all_compliant = False
        rows.append(
            {
                "workload": "**\u26a0 unreadable density line(s)**",
                "pop": "\u2014",
                "total_bytes": "\u2014",
                "bpk": "\u2014",
                "ceiling": "\u2014",
                "status": f"\U0001F534 {len(unparsed)} line(s) the parser could not read",
            }
        )

    return all_compliant, rows

def render_bytes_32_table(rows: list[dict[str, Any]], raw_fallback: str | None) -> list[str]:
    if not rows:
        if raw_fallback and raw_fallback.strip():
            return [
                "<details>",
                "<summary><b>32-Bit Embedded Architecture (RV32 / ESP32 / Cortex-M): bytes/key</b></summary>",
                "",
                "```",
                raw_fallback.strip(),
                "```",
                "",
                "</details>",
                "",
            ]
        return []

    lines = [
        "<details>",
        "<summary><b>32-Bit Embedded Architecture (RV32 / ESP32 / Cortex-M)</b></summary>",
        "",
        "| Embedded Workload | Population | Total Allocated | Bytes / Key | Enforced Ceiling | Status |",
        "|:---|---:|---:|---:|---:|:---:|",
    ]
    for r in rows:
        lines.append(
            f"| {r['workload']} | {r['pop']} | {r['total_bytes']} | {r['bpk']} | {r['ceiling']} | {r['status']} |"
        )
    lines += ["</details>", ""]
    return lines


def render_cache_simulation(
    head: dict[str, dict[str, int]],
) -> list[str]:
    """Renders Section 4: Callgrind-Modeled Memory Hierarchy Simulation table."""
    lines = [
        "### 4. 🔬 Callgrind-Modeled Memory Hierarchy Simulation",
        "",
        "<details>",
        "<summary><b>Modeled Cache Accesses & Miss Ratios (Simulation)</b></summary>",
        "",
        "| Benchmark | Total Instructions | Est. Cycles | Modeled L1 Hits | Modeled LL Hits | Modeled RAM Misses | Simulated Hit Ratio |",
        "|:---|---:|---:|---:|---:|---:|---:|",
    ]

    for name, metrics in head.items():
        ins = metrics.get("Instructions")
        cyc = metrics.get("Estimated Cycles")
        l1 = metrics.get("L1 Hits", 0)
        ll = metrics.get("LL Hits", 0)
        ram = metrics.get("RAM Hits", 0)
        if ins is None or cyc is None:
            continue

        total_accesses = l1 + ll + ram
        if total_accesses > 0:
            hit_ratio = (l1 + ll) / total_accesses * 100.0
            hit_ratio_str = f"{hit_ratio:.2f}%"
        else:
            hit_ratio_str = "—"

        lines.append(
            f"| `{name}` | {ins:,} | {cyc:,} | {l1:,} | {ll:,} | {ram:,} | {hit_ratio_str} |"
        )

    lines += ["", "</details>", ""]
    return lines


def render_v3(
    v3: dict[str, dict[str, int]],
    head: dict[str, dict[str, int]],
) -> list[str]:
    lines: list[str] = [
        "<details>",
        "<summary><b>Modern Architecture (<code>x86-64-v3</code>: AVX2 / BMI2 / POPCNT) vs Baseline (<code>x86-64-v1</code>)</b></summary>",
        "",
        "**What this compares:** this branch compiled with `-C target-cpu=x86-64-v3` against the baseline binary. "
        "Demonstrates the hardware acceleration enabled when running on modern CPUs or via `glibc-hwcaps`.",
        "",
        "| | Benchmark | Baseline (v1) | x86-64-v3 | Delta (v3 vs v1) | Est. Cycles Delta |",
        "|---|---|---:|---:|---:|---:|",
    ]
    for name, v3_metrics in v3.items():
        h = head.get(name)
        if not h:
            continue
        v1_ins = h.get("Instructions", 0)
        v3_ins = v3_metrics.get("Instructions", 0)
        v1_cyc = h.get("Estimated Cycles", 0)
        v3_cyc = v3_metrics.get("Estimated Cycles", 0)
        if not v1_ins or not v3_ins:
            # An arm with no (or a zero) count on either build is not a
            # comparison; `pct` refuses a zero base rather than call it flat.
            continue
        d_ins = pct(v3_ins, v1_ins)
        d_cyc = pct(v3_cyc, v1_cyc) if v1_cyc else 0.0
        lines.append(
            f"| {verdict(d_ins)} | `{name}` | {v1_ins:,} | {v3_ins:,} | {fmt_delta(d_ins)} | {fmt_delta(d_cyc)} |"
        )
    lines += ["", "</details>", ""]
    return lines


def render_vs_stock(counts: dict[str, dict[str, int]]) -> list[str]:
    """The headline comparison: our C ABI against stock libjudy's, in
    instruction count, paired by benchmark name."""
    sides = (("_expanse_dl", "dl"), ("_expanse", "ours"), ("_stock", "stock"))
    pairs: dict[str, dict[str, dict[str, int]]] = {}
    for name, metrics in counts.items():
        bench, _, arg = name.partition("/")
        for suffix, side in sides:
            if bench.endswith(suffix):
                key = f"{bench[: -len(suffix)]}/{arg}" if arg else bench[: -len(suffix)]
                pairs.setdefault(key, {})[side] = metrics
                break
    pairs = {k: v for k, v in pairs.items() if "stock" in v and ("dl" in v or "ours" in v)}
    if not pairs:
        return []

    have_dl = any("dl" in v for v in pairs.values())
    lines = [
        "### vs stock libjudy (deterministic C ABI instructions)",
        "",
        "The comparison that decides whether libexpanse is a viable drop-in: "
        "**identical C ABI calls, identical key streams**, instruction count. "
        "Deterministic, so this is reviewable per PR — unlike wall-clock "
        "ratios on shared runners.",
        "",
    ]
    if have_dl:
        lines += [
            "**Read the `.so` column.** `libexpanse.so` and stock are both reached "
            "by `dlopen` + resolved symbols, so they are the same shape; the `rlib` "
            "column is our code linked directly into the harness with LTO. "
            "Ratio = ours ÷ stock. **Below 1.00 means libexpanse does less work.**",
            "",
            "| | Operation | libexpanse `.so` | stock libjudy | **ratio (.so)** "
            "| ratio (rlib) | est. cycles (.so) |",
            "|---|---|---:|---:|---:|---:|---:|",
        ]
    else:
        lines += [
            "Ratio = ours ÷ stock. **Below 1.00 means libexpanse does less work.**",
            "",
            "| | Operation | libexpanse | stock libjudy | ratio | est. cycles ratio |",
            "|---|---|---:|---:|---:|---:|",
        ]
    for name in sorted(pairs):
        sides_here = pairs[name]
        stock = sides_here["stock"]
        s_ins = stock.get("Instructions", 0)
        s_cyc = stock.get("Estimated Cycles", 0)
        if not s_ins:
            continue
        primary = sides_here.get("dl") or sides_here["ours"]
        o_ins = primary.get("Instructions", 0)
        o_cyc = primary.get("Estimated Cycles", 0)
        ratio = o_ins / s_ins
        cyc_ratio = (o_cyc / s_cyc) if s_cyc else 0.0
        mark = "🟢" if ratio < 1.0 else ("🟡" if ratio <= 1.25 else "🔴")
        if have_dl:
            rlib = sides_here.get("ours")
            r_ins = rlib.get("Instructions", 0) if rlib else 0
            rlib_cell = f"{r_ins / s_ins:.2f}x" if r_ins else "—"
            lines.append(
                f"| {mark} | `{name}` | {o_ins:,} | {s_ins:,} | **{ratio:.2f}x** "
                f"| {rlib_cell} | {cyc_ratio:.2f}x |"
            )
        else:
            lines.append(
                f"| {mark} | `{name}` | {o_ins:,} | {s_ins:,} | **{ratio:.2f}x** "
                f"| {cyc_ratio:.2f}x |"
            )
    lines.append("")
    return lines


def check_regressions(
    head: dict[str, dict[str, int]],
    base: dict[str, dict[str, int]] | None,
    max_regression_pct: float = 1.5,
    max_regressed_count: int = 1,
    noise_floor: float = 0.5,
    allowed: bool = False,
    allow_reason: str | None = None,
    baseline_arms: set[str] | None = None,
    void_reason: str | None = None,
    stale_citations: list[str] | None = None,
) -> tuple[bool, list[str]]:
    """Evaluates if head introduces unacceptable instruction regressions vs base.

    Third-party baseline arms are excluded: they are not our code, so a change
    in one is a dependency fact, never a regression this PR introduced.

    Returns (has_unacceptable_regression, list_of_error_messages).
    """
    if not base or not head:
        return False, []

    regressions: list[tuple[str, float, int, int]] = []
    for name, metrics in head.items():
        if name in (baseline_arms or set()):
            continue
        b = base.get(name)
        if not b:
            continue
        ins = metrics.get("Instructions", 0)
        b_ins = b.get("Instructions", 0)
        d_ins = pct(ins, b_ins)
        if d_ins > noise_floor:
            regressions.append((name, d_ins, ins, b_ins))

    if not regressions:
        return False, []

    worst = max(r[1] for r in regressions)
    is_violating = worst > max_regression_pct or len(regressions) > max_regressed_count

    if not is_violating:
        return False, []

    messages = []
    if allowed:
        # §6: the reason must name the arms it approves. A citation says where
        # the measurement is; the arm names say which regressions this line is
        # a decision about. Approving arms it never mentions is a blanket
        # disarm, so an override that names none of them is void the same way
        # an unsourced one is (#822).
        unnamed = (
            override_names_arms(allow_reason, [r[0] for r in regressions]) if allow_reason else []
        )
        if unnamed and len(unnamed) == len(regressions):
            messages.append(
                f"> [!CAUTION]\n"
                f"> **Regression override is void — names no regressed arm**: {len(regressions)} "
                f"benchmark(s) regressed > {noise_floor}% (worst: {worst:+.2f}%, threshold: "
                f"{max_regression_pct}%).\n"
                f"> An `allow-regression:` line is present and carries a citation, but its reason "
                f"names none of the arms below, so it approves nothing in particular "
                f"(AGENTS.md \u00a76). The regression stands unapproved.\n"
                f"> Reason as given: {allow_reason}\n>"
            )
            for name, d_ins, ins, b_ins in sorted(regressions, key=lambda x: -x[1]):
                messages.append(f"> - `{name}`: {fmt_delta(d_ins, is_bold=False)} ({ins:,} vs {b_ins:,})")
            return True, messages
        messages.append(f"> [!NOTE]\n> **Performance regression override acknowledged**: {allow_reason or 'Approved'}\n>")
        if unnamed:
            messages.append(
                "> [!WARNING]\n> The reason does not name "
                + ", ".join(f"`{u}`" for u in sorted(unnamed))
                + " — the override is scoped to the arms it names (AGENTS.md \u00a76).\n>"
            )
        for name, d_ins, ins, b_ins in sorted(regressions, key=lambda x: -x[1]):
            messages.append(f"> - `{name}`: {fmt_delta(d_ins, is_bold=False)} ({ins:,} vs {b_ins:,})")
        return False, messages

    if void_reason and stale_citations:
        messages.append(
            f"> [!CAUTION]\n"
            f"> **Regression override is void — citation does not measure this code**: "
            f"{len(regressions)} benchmark(s) regressed > {noise_floor}% "
            f"(worst: {worst:+.2f}%, threshold: {max_regression_pct}%).\n"
            f"> The `allow-regression:` reason carries a citation, but it does not resolve to a "
            f"measurement of the head being gated (AGENTS.md \u00a76, \u00a78.7). "
            f"The regression stands unapproved.\n>"
        )
        for problem in stale_citations:
            messages.append(f"> - {problem}")
        messages.append(f"> Reason as given: {void_reason}\n>")
    elif void_reason:
        messages.append(
            f"> [!CAUTION]\n"
            f"> **Regression override is void — no resolvable citation**: {len(regressions)} benchmark(s) "
            f"regressed > {noise_floor}% (worst: {worst:+.2f}%, threshold: {max_regression_pct}%).\n"
            f"> An `allow-regression:` line is present but its reason cites no CI run URL and no committed "
            f"artifact path, so the numbers in it cannot be checked (AGENTS.md \u00a76, \u00a78.7). "
            f"The regression stands unapproved.\n"
            f"> Reason as given: {void_reason}\n>"
        )
    else:
        messages.append(
            f"> [!CAUTION]\n"
            f"> **Performance regression detected**: {len(regressions)} benchmark(s) regressed > {noise_floor}% "
            f"(worst: {worst:+.2f}%, threshold: {max_regression_pct}%).\n"
            f"> To approve an intentional regression, add `allow-regression: <reason>` to the PR body. The "
            f"reason must cite a CI run URL or a committed artifact path that its numbers appear in.\n>"
        )
    for name, d_ins, ins, b_ins in sorted(regressions, key=lambda x: -x[1]):
        messages.append(f"> - `{name}`: {fmt_delta(d_ins, is_bold=False)} ({ins:,} vs {b_ins:,})")

    return True, messages


def render(
    head: dict[str, dict[str, int]],
    base: dict[str, dict[str, int]] | None,
    bytes_table: str | None,
    base_ref: str,
    vs_stock: dict[str, dict[str, int]] | None = None,
    v3: dict[str, dict[str, int]] | None = None,
    bytes32_table: str | None = None,
    head_to_head: str | None = None,
    bindings_status: str | None = None,
    has_violation: bool = False,
    is_allowed_override: bool = False,
    base_requested: bool = False,
    gate_armed: bool = False,
    head_fatals: list[str] | None = None,
    base_notes: list[str] | None = None,
    origins: dict[str, tuple[str, str]] | None = None,
    baseline_arms: set[str] | None = None,
    undeclared_arms: list[str] | None = None,
    twins: list[dict[str, Any]] | None = None,
    shapes: dict[str, dict[str, str]] | None = None,
    ambiguous: dict[str, list[str]] | None = None,
) -> str:
    # 1. Parse memory density tables and verify compliance
    compliant_64, rows_64 = parse_bytes_64(bytes_table)
    compliant_32, rows_32 = parse_bytes_32(bytes32_table)

    baseline_arms = baseline_arms or set()

    # 2. Evaluate overall instruction delta stats
    regressed = improved = unchanged = 0
    worst = float("-inf")
    best = float("inf")
    best_bench = ""

    all_bench_names = list(head.keys())
    # Arms this PR is answerable for: third-party baselines are excluded from
    # every count below, since they are not our code.
    gated_names = [n for n in all_bench_names if n not in baseline_arms]
    comparable = 0
    if base:
        comparable = sum(
            1 for n in gated_names if base.get(n) and "Instructions" in base[n]
        )
    new_arms = len(gated_names) - comparable

    if base:
        for name, metrics in head.items():
            if name in baseline_arms:
                continue
            ins = metrics.get("Instructions")
            if ins is None:
                continue
            b = base.get(name)
            if not b or "Instructions" not in b:
                continue
            b_ins = b["Instructions"]
            d_ins = pct(ins, b_ins)
            if abs(d_ins) < NOISE_PCT:
                unchanged += 1
            elif d_ins < 0:
                improved += 1
                if d_ins < best:
                    best = d_ins
                    best_bench = name
            else:
                regressed += 1
                if d_ins > worst:
                    worst = d_ins

    # 3. Build Executive Header Chips
    if head_fatals:
        # A run that failed an integrity check measured nothing trustworthy,
        # so no chip below may read green over it (#1216).
        reg_chip = "🔴 **Integrity failure — no valid comparison**"
        opt_chip = "—"
    elif not base:
        if base_requested or gate_armed:
            reg_chip = "⚠️ **NO BASELINE — gate did not run**"
        else:
            reg_chip = "⚪ **No Baseline**"
        opt_chip = "—"
    elif comparable == 0:
        # A baseline exists but shares no arm with head: nothing *could* have
        # regressed. Reporting "0 Regressions" here would invite a reader to
        # conclude the run validated something.
        reg_chip = "⚪ **Nothing comparable — no arm has a merge-base counterpart**"
        opt_chip = "—"
    elif has_violation:
        reg_chip = f"🔴 **{regressed} Regressions**"
        opt_chip = f"🚀 **{best:+.2f}% ins** (`{best_bench}`)" if improved else "—"
    elif is_allowed_override and regressed > 0:
        reg_chip = f"🟡 **{regressed} Regressed (Approved)**"
        opt_chip = f"🚀 **{best:+.2f}% ins** (`{best_bench}`)" if improved else "—"
    elif regressed > 0:
        reg_chip = f"🟡 **{regressed} Regressed (< threshold)**"
        opt_chip = f"🚀 **{best:+.2f}% ins** (`{best_bench}`)" if improved else "—"
    else:
        reg_chip = f"🟢 **0 Regressions** ({comparable}/{len(gated_names)} arms compared)"
        opt_chip = f"🚀 **{best:+.2f}% ins** (`{best_bench}`)" if improved else "—"

    # An empty parse is a parse failure, never silent compliance: a supplied
    # bytes table that yields zero rows must not render "✅ 100% Compliant".
    if not bytes_table:
        chip_64 = "—"
    elif not rows_64:
        chip_64 = "⚠️ **Unparsed (no rows)**"
    elif compliant_64:
        chip_64 = "✅ **100% Compliant**"
    else:
        chip_64 = "🔴 **Exceeded Ceiling**"

    if not bytes32_table:
        chip_32 = "—"
    elif not rows_32:
        chip_32 = "⚠️ **Unparsed (no rows)**"
    elif compliant_32:
        chip_32 = "✅ **100% Compliant**"
    else:
        chip_32 = "🔴 **Exceeded Ceiling**"

    chip_bindings = bindings_status or "⚪ **Not measured (see nightly)**"

    lines: list[str] = [
        "## 📊 Expanse CI Performance & Architecture Telemetry",
        "",
        "| Regression Gate | Top Optimization | 64-Bit Memory Density | 32-Bit Embedded Density | Bindings Invariants |",
        "|:---:|:---:|:---:|:---:|:---:|",
        f"| {reg_chip} | {opt_chip} | {chip_64} | {chip_32} | {chip_bindings} |",
        "",
        f"> **Context & Baseline**: Compares this branch against **merge base `{base_ref}` (expanse's own previous code)**. "
        "Instructions measure *computational work/cost*, not wall-clock time. Fewer instructions is strictly better.",
        "",
    ]

    # Loud, honest degradation: a baseline that failed to materialize means the
    # regression gate did not run — say so prominently, not via a quiet chip.
    if not base and (base_requested or gate_armed):
        if base_notes:
            # Every base arm read 0 and was dropped: the base pass ran but
            # Callgrind collected nothing, which is not the same as no output.
            detail = "The base pass " + "; ".join(base_notes).removeprefix("base pass ") + ". "
        elif base_requested:
            detail = (
                "A base benchmark file was supplied but parsed to **zero benchmarks** "
                "(the base pass failed to build, crashed, or produced no output). "
            )
        else:
            detail = "No base benchmark output was supplied to `--base`. "
        lines += [
            "> [!WARNING]",
            "> ### ⚠️ NO BASELINE — regression gate did not run",
            f"> {detail}Head numbers below are reported **without comparison**; "
            "this change has NOT been checked for instruction regressions.",
            "",
        ]

    # A run whose arms are all new establishes a baseline; it validates nothing.
    if base and comparable == 0 and gated_names:
        lines += [
            "> [!WARNING]",
            "> ### ⚪ Nothing comparable — this run gated nothing",
            f"> All {len(gated_names)} Expanse arm(s) here are absent from merge base "
            f"`{base_ref}`, so no arm could have regressed. This run **establishes** a "
            "baseline for them; it does not validate a change against one.",
            "",
        ]
    elif base and new_arms:
        lines += [
            f"> **{new_arms} of {len(gated_names)} Expanse arm(s) are new** (no counterpart "
            f"in merge base `{base_ref}`) and are therefore outside the regression gate; "
            f"{comparable} arm(s) were compared.",
            "",
        ]

    if undeclared_arms:
        arm_list = ", ".join(f"`{n}`" for n in undeclared_arms)
        lines += [
            "> [!WARNING]",
            f"> **{len(undeclared_arms)} arm(s) not classified in `.github/bench-suites.json`** — "
            "their suite declares an `arms` block, but these arms appear in neither a "
            "`twins` pair nor `unpaired`, so the report cannot say whether they are our "
            f"code or a third-party baseline: {arm_list}",
            "",
        ]

    if base and base_notes:
        for note in base_notes:
            lines += [
                "> [!WARNING]",
                f"> **Zero-count base arms**: {note}.",
                "",
            ]

    for fatal in head_fatals or []:
        lines += [
            "> [!CAUTION]",
            f"> **Benchmark output integrity failure**: {fatal}",
            "",
        ]

    lines += [
        "---",
        "",
    ]

    # Section 1: Deterministic Instructions vs Merge Base
    lines.append(f"### 1. Deterministic Instructions vs Merge Base (`{base_ref}`)")
    lines.append("")

    # Third-party baselines are the reference the twin ratio divides by, not
    # subjects this branch is answerable for. They get no row here; their
    # absolute counts stay available in the collapsed ledger under the twin
    # table (#421).
    categories = categorize_benchmarks(gated_names, origins)

    if base:
        for cat_id, cat_title, bench_list in categories:
            lines.append(cat_title)
            lines.append(
                "| Status | Benchmark | Instructions | vs `main` | Ins / Op ($N$) | Est. Cycles | vs `main` |"
            )
            lines.append(
                "|:---:|:---|---:|---:|---:|---:|---:|"
            )
            for name in bench_list:
                metrics = head[name]
                ins = metrics.get("Instructions", 0)
                cyc = metrics.get("Estimated Cycles", 0)
                n = get_bench_n(name, (origins or {}).get(name))
                b = base.get(name)

                if not b or "Instructions" not in b:
                    ins_op_str = format_ins_per_op(ins, n, bold=False)
                    lines.append(f"| 🆕 | `{name}` | {ins:,} | — | {ins_op_str} | {cyc:,} | — |")
                    continue

                b_ins = b.get("Instructions", 0)
                b_cyc = b.get("Estimated Cycles", cyc)
                d_ins = pct(ins, b_ins)
                d_cyc = pct(cyc, b_cyc) if b_cyc else 0.0

                is_improved = d_ins < -NOISE_PCT
                is_regressed = d_ins > NOISE_PCT
                status_icon = verdict(d_ins)

                ins_op_str = format_ins_per_op(ins, n, bold=is_improved or is_regressed)
                lines.append(
                    f"| {status_icon} | `{name}` | {ins:,} | {fmt_delta(d_ins)} | {ins_op_str} | {cyc:,} | {fmt_delta(d_cyc)} |"
                )
            lines.append("")

        # Arms measured on base but absent from head are reported, not
        # silently dropped from the comparison.
        dropped = missing_arms(head, base)
        if dropped:
            arm_list = ", ".join(f"`{name}`" for name in dropped)
            lines += [
                "> [!WARNING]",
                f"> **{len(dropped)} arm(s) present in base `{base_ref}` but missing from head** — "
                f"not compared (benchmark removed, renamed, or crashed): {arm_list}",
                "",
            ]
    else:
        for cat_id, cat_title, bench_list in categories:
            lines.append(cat_title)
            lines.append("| Benchmark | Instructions | Ins / Op ($N$) | Est. Cycles |")
            lines.append("|:---|---:|---:|---:|")
            for name in bench_list:
                metrics = head[name]
                ins = metrics.get("Instructions", 0)
                cyc = metrics.get("Estimated Cycles", 0)
                n = get_bench_n(name, (origins or {}).get(name))
                ins_op_str = format_ins_per_op(ins, n, bold=False)
                lines.append(f"| `{name}` | {ins:,} | {ins_op_str} | {cyc:,} |")
            lines.append("")

    # The competitor ratio the symmetric twins exist to produce, joined onto
    # the same row as each arm's merge-base delta.
    baseline_ledger = [
        {
            "name": name,
            "ins": head[name].get("Instructions", 0),
            "base_ins": (base or {}).get(name, {}).get("Instructions"),
        }
        for name in sorted(baseline_arms)
        if name in head
    ]
    lines.extend(
        render_twins(
            twins or [],
            base_ref=base_ref,
            base_present=bool(base),
            baseline_ledger=baseline_ledger,
        )
    )

    # Workload shapes for every arm rendered above (#487).
    lines += render_workload_shapes(all_bench_names, origins, shapes, ambiguous)

    lines.append("---")
    lines.append("")

    # Section 2: Comparative Wall-Clock Throughput vs Industry Standards
    if head_to_head and head_to_head.strip():
        lines.append("### 2. ⚔️ Comparative Wall-Clock Throughput vs Industry Standards")
        lines.append("")
        lines.append(
            "> **Wall-Clock Notice**: Indicative throughput measured on CI host via `scripts/bench_report.py` (job: `instructions / comparative`). "
            "Shared CI runners have ~15-20% thermal noise floor; no CI gating is performed on wall-clock metrics. "
            "Formal quiet-host measurements come from the dedicated-host `/bench` bare-metal runs (`docs/BENCHMARKING.md`)."
        )
        lines.append("")
        lines.append(head_to_head.strip())
        lines.append("")
        lines.append("---")
        lines.append("")

    # vs stock libjudy table (deterministic C ABI instructions)
    if vs_stock:
        stock_lines = render_vs_stock(vs_stock)
        if stock_lines:
            lines.extend(stock_lines)
            lines.append("---")
            lines.append("")

    # Modern architecture (x86-64-v3) table
    if v3:
        v3_lines = render_v3(v3, head)
        if v3_lines:
            lines.extend(v3_lines)

    # Section 3: Memory Density Ledgers
    if bytes_table or bytes32_table:
        lines.append("### 3. 💾 Memory Density Ledgers (Allocator Accounting)")
        lines.append("")
        if bytes_table:
            lines.extend(render_bytes_64_table(rows_64, bytes_table))
        if bytes32_table:
            lines.extend(render_bytes_32_table(rows_32, bytes32_table))
        lines.append("---")
        lines.append("")

    # Section 4: Callgrind-Modeled Memory Hierarchy Simulation
    lines.extend(render_cache_simulation(head))
    lines.append("---")
    lines.append("")

    # Section 5: Cross-Language Bindings & FFI Invariants
    baseline_legend = (
        "Third-party baseline arms are not subjects of this comparison — they are not "
        "our code, not compared to the merge base and not gated; their absolute counts "
        "are in the collapsed baseline ledger under the symmetric-twin table. "
        if baseline_ledger
        else ""
    )
    lines.extend([
        "### 5. 🌐 Cross-Language Bindings & FFI Invariants",
        "",
        "- **Native / FFI Engine Core**: 0 heap allocations during point lookup & ordered scan (zero-allocation engine contract). All 9 language bindings funnel through the same `libexpanse.so` (`cdylib`), covered deterministically by the C ABI instruction gate above.",
        "- **Runtime Allocation Budgets**: Go reports 0 B/op & 0 allocs/op natively in `go test -bench`; Python/Node/.NET/Java allocation budgets constrained to runtime-level primitive boxing only (no intermediate buffer or array allocations).",
        "- **FFI & Marshalling Overhead**: Tracked against historical baseline in nightly verification runs (`scripts/bench_bindings.py --check-baseline`).",
        "",
        "---",
        "<sub>🟢 less work · 🔴 more work · = within noise ($< 0.1\\%$) · 🆕 new benchmark. "
        + baseline_legend +
        "Instructions reflect exact deterministic computational work vs previous code. Full cross-language benchmarks: <code>docs/BINDINGS_BENCHMARKS.md</code>.</sub>\n",
    ])

    return "\n".join(lines)


def read(path: str | None) -> str | None:
    if not path:
        return None
    try:
        with open(path, encoding="utf-8", errors="replace") as fh:
            return fh.read()
    except OSError as exc:
        print(f"warning: {exc}", file=sys.stderr)
        return None


SELF_TEST_HEAD = """\
instructions::cost::map_get random:"random"
  Instructions:              1000|1000            (No change)
  Estimated Cycles:          2000|2000            (No change)
instructions::cost::map_insert
  Instructions:              3000|3000            (No change)
  Estimated Cycles:          6000|6000            (No change)
"""

# A miniature of the search suite: two library_benchmark_group!s, each pairing
# an Expanse arm with its symmetric Roaring twin over the same input.
# `expanse_native_and` sits at exactly 1.64x its baseline — the ratio at which
# the removed "Nx more than" phrasing overstated by 61% (#421).
SELF_TEST_TWIN_HEAD = """\
search_instructions::boolean::expanse_and dense:expanse_pair("dense")
  Instructions:              4000|5000            (-20.00000%)
  Estimated Cycles:          8000|10000           (-20.00000%)
search_instructions::boolean::expanse_native_and dense:expanse_pair("dense")
  Instructions:              1640|N/A             (*********)
  Estimated Cycles:          3280|N/A             (*********)
search_instructions::boolean::roaring_and dense:roaring_pair("dense")
  Instructions:              1000|1000            (No change)
  Estimated Cycles:          2500|2500            (No change)
search_instructions::materialize::expanse_materialize dense:expanse_pair("dense")
  Instructions:              1000|1000            (No change)
  Estimated Cycles:          2000|2000            (No change)
search_instructions::materialize::roaring_materialize dense:roaring_pair("dense")
  Instructions:              4000|4000            (No change)
  Estimated Cycles:          8000|8000            (No change)
"""

# The merge-base pass for the same miniature: `expanse_and` moved,
# `expanse_materialize` held still, `expanse_native_and` did not exist yet,
# and both Roaring arms — a pinned dependency — measured identically.
SELF_TEST_TWIN_BASE = """\
search_instructions::boolean::expanse_and dense:expanse_pair("dense")
  Instructions:              5000|N/A             (*********)
  Estimated Cycles:         10000|N/A             (*********)
search_instructions::boolean::roaring_and dense:roaring_pair("dense")
  Instructions:              1000|N/A             (*********)
  Estimated Cycles:          2500|N/A             (*********)
search_instructions::materialize::expanse_materialize dense:expanse_pair("dense")
  Instructions:              1000|N/A             (*********)
  Estimated Cycles:          2000|N/A             (*********)
search_instructions::materialize::roaring_materialize dense:roaring_pair("dense")
  Instructions:              4000|N/A             (*********)
  Estimated Cycles:          8000|N/A             (*********)
"""

SELF_TEST_ARMS = {
    "suites": [
        {
            "name": "search_instructions",
            "target": "search_instructions",
            "arms": {
                "subject_label": "Expanse",
                "baseline_label": "Roaring",
                "twins": [
                    {"subject": "expanse_and", "baseline": "roaring_and"},
                    {"subject": "expanse_native_and", "baseline": "roaring_and"},
                    {"subject": "expanse_materialize", "baseline": "roaring_materialize"},
                ],
                "unpaired": [],
            },
        }
    ]
}


# The motivating defect of #1216, verbatim: the first arm of the v0.8.2 base
# pass in bench_baremetal.yml run 36265221866 (`extended`, ref f70af2e2). All
# 133 base arms read like this; the head pass (`SELF_TEST_ZERO_HEAD`, its first
# arm verbatim) compared against them and the report rendered a green gate.
SELF_TEST_ZERO_BASE = """\
instructions::cost::map_insert sequential:keys("sequential")
  Baselines:                 baremetal_base|baremetal_base (old)
  Instructions:                           0|N/A                  (*********)
  L1 Hits:                                0|N/A                  (*********)
  LL Hits:                                0|N/A                  (*********)
  RAM Hits:                               0|N/A                  (*********)
  Total read+write:                       0|N/A                  (*********)
  Estimated Cycles:                       0|N/A                  (*********)
"""
SELF_TEST_ZERO_HEAD = """\
instructions::cost::map_insert sequential:keys("sequential")
  Baselines:                               |baremetal_base
  Instructions:                     8939376|0                    (+++inf+++)
  Estimated Cycles:                13183588|0                    (+++inf+++)
"""


def _self_test_zero_counts() -> None:
    """A pass that counted 0 instructions never renders as a result (#1216)."""
    import contextlib
    import io
    import tempfile

    head = parse(SELF_TEST_ZERO_HEAD)
    base = parse(SELF_TEST_ZERO_BASE)
    # The parser reads the verbatim zero as 0, so the fixture exercises the
    # real path rather than an unparsed file.
    assert base == {"map_insert/sequential": base["map_insert/sequential"]}, base
    assert base["map_insert/sequential"]["Instructions"] == 0, base
    assert zero_count_arms(base) == ["map_insert/sequential"]
    assert zero_count_arms(head) == []

    # `pct` refuses a zero base instead of calling it "no change".
    try:
        pct(8939376, 0)
    except ValueError:
        pass
    else:
        raise AssertionError("pct must refuse a zero base")

    # Dispatch policy: an explicitly requested base that counted nothing is
    # fatal, and nothing is left to compare against.
    h, b, fatals, notes = apply_zero_count_policy(head, base, "fatal")
    assert b is None and fatals and not notes, (b, fatals, notes)
    assert "base pass counted 0 instructions on 1/1 arm(s)" in fatals[0], fatals
    out = render(head=h, base=b, bytes_table=None, base_ref="v0.8.2",
                 base_requested=True, head_fatals=fatals)
    assert "🟢 **0 Regressions**" not in out, out
    assert "🔴 **Integrity failure" in out, out

    # Merge-base policy (ci.yml): the same base degrades to NO BASELINE, which
    # names the zero counts, and is not an integrity failure.
    h, b, fatals, notes = apply_zero_count_policy(head, base, "no-baseline")
    assert b is None and not fatals and notes, (b, fatals, notes)
    out = render(head=h, base=b, bytes_table=None, base_ref="origin/main",
                 base_requested=True, base_notes=notes)
    assert "NO BASELINE — regression gate did not run" in out, out
    assert "counted 0 instructions" in out, out
    assert "🟢 **0 Regressions**" not in out, out

    # A partly zero base keeps its valid arms and says which were dropped.
    good = parse(SELF_TEST_HEAD)
    mixed = dict(good)
    mixed.update(base)
    h, b, fatals, notes = apply_zero_count_policy(good, mixed, "no-baseline")
    assert set(b) == set(good) and notes and not fatals, (b, notes, fatals)
    out = render(head=h, base=b, bytes_table=None, base_ref="origin/main", base_notes=notes)
    assert "Zero-count base arms" in out, out

    # A zero head arm is fatal under either policy.
    for policy in ZERO_BASE_POLICIES:
        h, _, fatals, _ = apply_zero_count_policy(base, good, policy)
        assert fatals and "head pass counted 0" in fatals[0] and not h, (policy, fatals)

    # End to end through `main`: the #1216 pair exits 1 under `--zero-base
    # fatal` WITHOUT `--fail-on-regression` (the bare-metal call does not arm
    # the gate), and 0 under the default merge-base policy.
    with tempfile.TemporaryDirectory() as tmp:
        hp, bp = Path(tmp, "head.txt"), Path(tmp, "base.txt")
        hp.write_text(SELF_TEST_ZERO_HEAD)
        bp.write_text(SELF_TEST_ZERO_BASE)
        for policy, want in (("fatal", 1), ("no-baseline", 0)):
            argv = ["perf_report.py", "--head", str(hp), "--base", str(bp),
                    "--base-ref", "v0.8.2", "--zero-base", policy]
            saved = sys.argv
            out_buf, err_buf = io.StringIO(), io.StringIO()
            try:
                sys.argv = argv
                with contextlib.redirect_stdout(out_buf), contextlib.redirect_stderr(err_buf):
                    rc = main()
            finally:
                sys.argv = saved
            assert rc == want, (policy, rc, err_buf.getvalue())
            assert "🟢 **0 Regressions**" not in out_buf.getvalue(), (policy, out_buf.getvalue())
        # A zero head fails even under the lenient policy.
        hp.write_text(SELF_TEST_ZERO_BASE)
        saved = sys.argv
        try:
            sys.argv = ["perf_report.py", "--head", str(hp)]
            with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                assert main() == 1
            # And no artifact is written from it.
            sys.argv = ["perf_report.py", "--head", str(hp), "--emit-json", str(Path(tmp, "a.json"))]
            with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                assert main() == 1
            assert not Path(tmp, "a.json").exists()
        finally:
            sys.argv = saved
        # The report-free mode the workflow runs from its own commit.
        hp.write_text(SELF_TEST_ZERO_HEAD)
        with contextlib.redirect_stderr(io.StringIO()):
            assert check_zero_counts_cli(str(hp), str(bp), "fatal") == 1
            assert check_zero_counts_cli(str(hp), str(bp), "no-baseline") == 0
            assert check_zero_counts_cli(str(bp), None, "no-baseline") == 1
            assert check_zero_counts_cli(str(Path(tmp, "absent.txt")), None, "fatal") == 1


def _self_arm(header: str, ins: int) -> str:
    """One iai-callgrind arm block, as `parse_full` reads it."""
    return (
        f"{header}\n"
        f"  Instructions:              {ins}|{ins}            (No change)\n"
        f"  Estimated Cycles:          {2 * ins}|{2 * ins}            (No change)\n"
    )


def _self_test_harness_scoped_ops() -> None:
    """`Ins / Op` divides each arm by its own harness's ops count (#981).

    The motivating defect: the ops maps were keyed by arm name alone, so the
    trie smoke harness's `strmap_get` (10,000 probes) was divided by the
    50,000 that `instructions.rs`'s arm of the same name runs, and every
    `vs_stock` arm (30,000) by the same 50,000. One arm name, two harnesses,
    two counts: each rendered row must carry its own harness's.
    """
    import contextlib
    import io

    full, full_origins = parse_full(
        _self_arm('instructions::cost::strmap_get routes:"routes"', 1_000_000)
    )
    smoke, smoke_origins = parse_full(
        _self_arm('smoke_instructions::smoke_cost::strmap_get routes:"routes"', 1_000_000)
        + _self_arm('smoke_instructions::smoke_capi_cost::judyl_get random:"random"', 1_000_000)
    )
    stock, stock_origins = parse_full(
        _self_arm('vs_stock::vs_stock::judyl_get_expanse random:"random"', 1_500_000)
        + _self_arm('vs_stock::vs_stock::judyl_get_stock random_big:"random_big"', 3_000_000)
    )

    def row(out: str, name: str) -> str:
        return next(l for l in out.splitlines() if l.startswith(f"| `{name}` |"))

    out_full = render(head=full, base=None, bytes_table=None, base_ref="main", origins=full_origins)
    out_smoke = render(head=smoke, base=None, bytes_table=None, base_ref="main", origins=smoke_origins)
    out_stock = render(head=stock, base=None, bytes_table=None, base_ref="main", origins=stock_origins)
    # One arm name in two harnesses, each divided by its own population.
    assert "| 20.0 (50k) |" in row(out_full, "strmap_get/routes"), out_full
    assert "| 100.0 (10k) |" in row(out_smoke, "strmap_get/routes"), out_smoke
    # The two smoke harnesses share a bench target; their groups tell them apart.
    assert "| 100.0 (10k) |" in row(out_smoke, "judyl_get/random"), out_smoke
    assert "| 50.0 (30k) |" in row(out_stock, "judyl_get_expanse/random"), out_stock
    # A per-distribution entry inside a scope wins over the arm's, and the
    # suffixed twin resolves through the normalised name.
    assert "| 2.0 (1.5M) |" in row(out_stock, "judyl_get_stock/random_big"), out_stock

    # A scoped harness is closed: an arm it does not register falls through to
    # the named notice, never to the same-named `BENCH_N_MAP` entry that
    # describes another harness.
    assert "map_get_batch" in BENCH_N_MAP
    err = io.StringIO()
    with contextlib.redirect_stderr(err):
        n = get_bench_n("map_get_batch/random", ("smoke_instructions", "smoke_cost"))
    assert n == 1, n
    assert "::notice::" in err.getvalue(), err.getvalue()
    assert "smoke_instructions::smoke_cost" in err.getvalue(), err.getvalue()
    # An arm with no known origin keeps reading `BENCH_N_MAP`.
    assert get_bench_n("strmap_get/routes") == 50_000


def self_test() -> int:
    """Unit-style checks for the parsing and gating helpers. No cargo required."""
    # 1. Parser basics.
    head = parse(SELF_TEST_HEAD)
    assert set(head) == {"map_get/random", "map_insert"}, head
    assert head["map_get/random"]["Instructions"] == 1000

    # 2. Empty / near-empty head parse is fatal for the armed gate.
    assert head_parse_fatals({}, None), "empty head parse must be fatal"
    assert head_parse_fatals({}, head), "empty head parse must be fatal with base too"
    assert not head_parse_fatals(head, head), "identical head/base must not be fatal"
    base_big = {f"bench_{i}": {"Instructions": 100} for i in range(6)}
    partial_head = {"bench_0": {"Instructions": 100}}
    assert head_parse_fatals(partial_head, base_big), "losing most base arms must be fatal"

    # 3. Base-present/head-missing arms are reported explicitly.
    base = dict(head)
    base["map_remove"] = {"Instructions": 500, "Estimated Cycles": 900}
    assert missing_arms(head, base) == ["map_remove"]
    out = render(head=head, base=base, bytes_table=None, base_ref="origin/main")
    assert "missing from head" in out and "`map_remove`" in out, "missing arms must be rendered"

    # 4. allow-regression: strict form only.
    assert parse_allow_regression("allow-regression: intentional SIMD trade-off") == "intentional SIMD trade-off"
    assert parse_allow_regression("<!-- allow-regression: hardening cost -->") == "hardening cost"
    # `--!>` also closes an HTML comment; stripping only `-->` left it on the reason.
    assert parse_allow_regression("<!-- allow-regression: hardening cost --!>") == "hardening cost"
    assert parse_allow_regression("we may need allow-regression at some point") is None
    assert parse_allow_regression("add `allow-regression: <reason>` to the PR body.") is None
    assert parse_allow_regression("allow-regression:") is None
    # The directive must begin its own line. These are all prose *about* the
    # override, and none may arm it. The table-cell case is the exact string
    # from #437's PR body, which did arm it before the anchor was added; keep
    # it verbatim so the hole cannot reopen.
    assert (
        parse_allow_regression(
            "| same, with `allow-regression:` in the PR body | exit 0, approved |"
        )
        is None
    )
    assert parse_allow_regression("the `allow-regression: <reason>` override works") is None
    assert parse_allow_regression("see allow-regression: policy in AGENTS.md") is None
    # ...while the real forms still work, including indented and comment-wrapped.
    assert (
        parse_allow_regression("  allow-regression: indented but standalone")
        == "indented but standalone"
    )
    assert (
        parse_allow_regression("intro\n<!-- allow-regression: wrapped -->\noutro") == "wrapped"
    )
    assert parse_allow_regression("perf-override: approved") is None
    # A quoted policy line must not shadow a real approval further down.
    assert parse_allow_regression(
        "docs say `allow-regression: <reason>`\n\nallow-regression: OCC hardening cost"
    ) == "OCC hardening cost"

    # 4b. An override reason must cite a run or an artifact (#527). Prose that
    # states a number without a source approves nothing — the #524 shape.
    assert override_citation(
        "#480 trade: reduces random lookup branch mispredictions by 45.6% "
        "(1.49 vs 2.74 per probe) via independent L1 loads"
    ) is None
    assert override_citation("intentional SIMD trade-off") is None
    assert override_citation("approved by review") is None
    assert (
        override_citation("TLB win, run https://github.com/orieg/expanse/actions/runs/33325789949")
        == "https://github.com/orieg/expanse/actions/runs/33325789949"
    )
    assert override_citation("paired CI in results/baseline_vs_libjudy.json")  == "results/baseline_vs_libjudy.json"
    # A bare SHA names a revision, not a measurement of it.
    assert override_citation("measured at commit 4c4e852") is None

    # 4c. An override must name the arms it approves (#822, AGENTS.md §6).
    # The motivating line verbatim: it carries a resolvable citation, so
    # `override_citation` admits it, but it names no arm — and the run it
    # cites is a failure at a superseded head.
    pr822 = (
        "zero-sharing per-writer coordination under feature lock-padded "
        "(refs CI run https://github.com/orieg/expanse/actions/runs/34490311084)"
    )
    assert override_citation(pr822) is not None, "the #822 line is sourced; that is not the defect"
    assert override_names_arms(
        pr822, ["instructions::cost::sync_map_insert/random", "instructions::cost::sync_set_insert/random"]
    ) == [
        "instructions::cost::sync_map_insert/random",
        "instructions::cost::sync_set_insert/random",
    ], "the #822 reason names no regressed arm"

    # A reason naming an arm by its short bench name covers it.
    assert override_names_arms("sync_map_insert pays for the OLC bracket, run https://x/1",
                               ["instructions::cost::sync_map_insert/random"]) == []
    # ... and does not thereby cover a different arm.
    assert override_names_arms("sync_map_insert only, run https://x/1",
                               ["instructions::cost::sync_map_insert/random",
                                "instructions::cost::sync_set_insert/random"]) == [
        "instructions::cost::sync_set_insert/random"
    ]

    # An override that names none of the regressed arms leaves the gate armed,
    # even though it is sourced.
    named_none_head = {"instructions::cost::sync_map_insert/random": {"Instructions": 140}}
    named_none_base = {"instructions::cost::sync_map_insert/random": {"Instructions": 100}}
    violated, msgs = check_regressions(
        named_none_head, named_none_base, allowed=True, allow_reason=pr822
    )
    assert violated, "a sourced override naming no arm must not approve the regression"
    assert any("names no regressed arm" in m for m in msgs), msgs

    # 4d. A citation must resolve to a measurement of the code under review
    # (#822, #826, #827). The instruments are injected so the self-test decides
    # these offline; the defaults shell out to `gh` and `git`.
    RUN_826 = "https://github.com/orieg/expanse/actions/runs/34520803753"
    ART_826 = "docs/benchmarks/concurrency/results/fallback_maturity.json"
    HEAD = "1839df01"

    def fresh(reason, *, runs, ancestries, tracked_paths=(ART_826,), times=None, jobs=None):
        return check_citation_freshness(
            reason,
            pr_head=HEAD,
            base_ref="origin/main",
            run_lookup=lambda repo, rid: runs.get(rid),
            jobs_lookup=lambda repo, rid: (jobs or {}).get(rid),
            ancestry=lambda repo, sha, head: ancestries.get(sha),
            tracked=lambda p: p in tracked_paths,
            commit_time=lambda rng, *paths: (times or {}).get(paths[0] if not rng else "CODE"),
        )

    # Job fixtures carry the step names of the real jobs, in order, as the
    # `actions/runs/{id}/jobs` API lists them; `overrides` sets the conclusion
    # of named steps, and every other step up to the guard is `success`.
    X86 = "Perf / Callgrind Deterministic Instructions"
    X86_STEPS = (
        "Set up job",
        "Run actions/checkout@v7",
        "Run dtolnay/rust-toolchain@stable",
        "Run Swatinem/rust-cache@v2",
        "Install valgrind and stock libjudy",
        "Install iai-callgrind-runner",
        "Build libexpanse.so for the same-shape arm",
        "Instruction and cache-miss counts (merge base)",
        "Instruction and cache-miss counts (this branch, baseline)",
        "Instruction and cache-miss counts (this branch, x86-64-v3 modern)",
        "bytes/key table (64-bit)",
        "bytes/key table (32-bit embedded)",
        "libexpanse vs stock libjudy (instructions)",
        "Search suite instruction counts (search_instructions)",
        "RMW instruction counts (rmw_instructions)",
        "Head-to-Head Comparative Benchmark (Expanse vs hashbrown vs BTreeMap)",
        "Generate Report and Enforce Regression Guard",
        "Post or Update Benchmark PR Comment",
        "Complete job",
    )
    WASM = "Perf / WebAssembly Fuel (wasm32 + wasm64, deterministic)"
    WASM_STEPS = (
        "Set up job",
        "Run actions/checkout@v7",
        "Install wasmtime (pinned to the baseline's version)",
        "Driver self-test (fail-then-pass pins of the gate policy)",
        "Fuel counts, wasm32 (32-bit engine)",
        "Fuel counts, wasm64 (64-bit engine)",
        "Fuel regression guard vs committed baseline",
        "Publish tables to the job summary",
        "Complete job",
    )

    def job(name, steps, conclusion, **overrides):
        return {
            "name": name,
            "conclusion": conclusion,
            "steps": [
                {"number": i, "name": s, "conclusion": overrides.get(s, "success")}
                for i, s in enumerate(steps, start=1)
            ],
        }

    def other(name, conclusion):
        return {"name": name, "conclusion": conclusion, "steps": []}

    def broke(name, steps, at, how, guard):
        # Step `at` ends `how`; the steps after it are skipped, except the
        # guard, which is `if: always()` and fails on the output that is missing.
        after = steps[steps.index(at) + 1 :]
        overrides = {s: "skipped" for s in after if s not in (guard, "Complete job")}
        overrides[at] = how
        overrides[guard] = "failure"
        return job(name, steps, "cancelled" if how == "cancelled" else "failure", **overrides)

    GUARD = "Generate Report and Enforce Regression Guard"
    tripped_x86 = job(
        X86, X86_STEPS, "failure",
        **{GUARD: "failure", "Post or Update Benchmark PR Comment": "skipped"},
    )
    rollup_failed = other("CI Gate / All Checks Passed", "failure")

    # #822 verbatim: conclusion `failure` at a head the force-push rewrote away.
    # Its Callgrind job failed at the guard with every benchmark step green, as
    # did docs-lint — so the run holds a report, and what voids the line is that
    # the report is of a commit that is no longer in the history.
    run_822 = {"34490311084": {"conclusion": "failure", "head_sha": "2cf974a9"}}
    jobs_822 = {
        "34490311084": [
            other("Docs / Hygiene (time estimates, PII, provenance)", "failure"),
            tripped_x86,
            job(WASM, WASM_STEPS, "success"),
            rollup_failed,
        ]
    }
    problems, unverified = fresh(
        pr822, runs=run_822, ancestries={"2cf974a9": "diverged"}, jobs=jobs_822
    )
    assert not unverified, unverified
    assert len(problems) == 1 and "is `diverged`" in problems[0], problems

    # #841, the defect this admits: a real regression trips the guard, so the
    # run that measured it concludes `failure`, and CI reads the body from the
    # event payload, so no run can cite itself. #841 committed a copy of run
    # 34579106296's counts to have anything to cite. Its line verbatim, with the
    # run URL in place of that artifact path — the citation it could not make.
    RUN_841 = "https://github.com/orieg/expanse/actions/runs/34579106296"
    pr841 = (
        "sync_map_remove +37.03% (66,727,059 vs 48,695,311) and sync_map_churn +0.60% "
        "(158,426,509 vs 157,476,428) are the covered fallback the BranchU guard sends an "
        "immediate's last-key removal to under a compressed parent, replacing the in-place "
        "store that left a null child in a packed subarray; counts in " + RUN_841
    )
    run_841 = {"34579106296": {"conclusion": "failure", "head_sha": "2804a495"}}
    jobs_841 = {"34579106296": [tripped_x86, job(WASM, WASM_STEPS, "success"), rollup_failed]}
    problems, unverified = fresh(
        pr841, runs=run_841, ancestries={"2804a495": "ahead"}, jobs=jobs_841
    )
    assert not problems and not unverified, (problems, unverified)

    # ...and the pre-fix rule, which voided every `failure`, would have voided
    # it: the admission rests on reading the jobs, not on the conclusion. With
    # the jobs unreadable it is undecidable — a notice, never a pass (§8.11.5).
    problems, unverified = fresh(pr841, runs=run_841, ancestries={"2804a495": "ahead"}, jobs={})
    assert not problems, problems
    assert len(unverified) == 1 and "tell a tripped guard from a crashed benchmark" in unverified[0], unverified

    # A benchmark step that failed never produced the numbers the guard would
    # read. The guard still runs (`if: always()`) and fails on the missing
    # output — the same step conclusion as a trip — so the earlier step decides.
    crashed_x86 = broke(
        X86, X86_STEPS, "Instruction and cache-miss counts (this branch, baseline)", "failure", GUARD
    )
    problems, _ = fresh(
        pr841,
        runs=run_841,
        ancestries={"2804a495": "ahead"},
        jobs={"34579106296": [crashed_x86, rollup_failed]},
    )
    assert len(problems) == 1, problems
    assert "(this branch, baseline)` concluded `failure` before the regression guard ran" in problems[0], problems

    # #827's Callgrind job shape — a benchmark step `cancelled`, the guard
    # failing on missing output — stays void inside a `failure` run too.
    cancelled_x86 = broke(
        X86, X86_STEPS, "Instruction and cache-miss counts (this branch, x86-64-v3 modern)",
        "cancelled", GUARD,
    )
    problems, _ = fresh(
        pr841,
        runs=run_841,
        ancestries={"2804a495": "ahead"},
        jobs={"34579106296": [cancelled_x86, rollup_failed]},
    )
    assert len(problems) == 1 and "concluded `cancelled` — it never reached its report" in problems[0], problems

    # A guard that did not run to completion never read the numbers, even with
    # every benchmark step green.
    problems, _ = fresh(
        pr841, runs=run_841, ancestries={"2804a495": "ahead"},
        jobs={"34579106296": [job(X86, X86_STEPS, "failure", **{GUARD: "cancelled"})]},
    )
    assert len(problems) == 1 and "regression guard concluded `cancelled`" in problems[0], problems

    # A measurement job whose only failed step comes after the guard still
    # holds its report: the guard ran to completion on the numbers.
    late_x86 = job(X86, X86_STEPS, "failure", **{"Post or Update Benchmark PR Comment": "failure"})
    problems, _ = fresh(
        pr841, runs=run_841, ancestries={"2804a495": "ahead"},
        jobs={"34579106296": [late_x86, rollup_failed]},
    )
    assert not problems, problems

    # Every measurement job that started must have reached its guard, not one
    # of them: a line may quote numbers from either, and the reason does not say
    # which job a figure came from.
    problems, _ = fresh(
        pr841, runs=run_841, ancestries={"2804a495": "ahead"},
        jobs={"34579106296": [tripped_x86, crashed_x86 | {"name": "Perf / Callgrind Fast Smoke (Ubuntu)"}]},
    )
    assert len(problems) == 1 and "Fast Smoke" in problems[0], problems

    # A `failure` run in which no measurement job ran holds no gated numbers:
    # the path filter skipped them, and the failure is somewhere else.
    problems, _ = fresh(
        pr841, runs=run_841, ancestries={"2804a495": "ahead"},
        jobs={"34579106296": [other(X86, "skipped"), other(WASM, "skipped"), rollup_failed]},
    )
    assert len(problems) == 1 and "no measurement job ran" in problems[0], problems

    # A cited run keeps the job names it ran under. A run from before the
    # AArch64 job's rename, whose AArch64 job failed in its census step, holds
    # no AArch64 numbers: the old name must still be read as a measurement
    # job, or that crash is ignored and the run admitted on its x86 trip.
    old_aarch64 = {
        "name": "Core / AArch64 Linux Tests & Callgrind (Neoverse N2)",
        "conclusion": "failure",
        "steps": [
            {"number": 1, "name": "Set up job", "conclusion": "success"},
            {"number": 5, "name": "Hardware Capability Census (lscpu, /proc/cpuinfo, CTR_EL0 cache-line)", "conclusion": "failure"},
            {"number": 20, "name": "Generate AArch64 Report and Enforce Regression Guard", "conclusion": "failure"},
        ],
    }
    problems, _ = fresh(
        pr841, runs=run_841, ancestries={"2804a495": "ahead"},
        jobs={"34579106296": [tripped_x86, old_aarch64]},
    )
    assert len(problems) == 1 and "Hardware Capability Census" in problems[0], problems
    assert set(RENAMED_MEASUREMENT_JOBS.values()) <= set(MEASUREMENT_JOBS), RENAMED_MEASUREMENT_JOBS

    # A guard step the job does not have cannot have run. This is #827's
    # wasm-fuel shape: the job measured and gated in one step, so a failure of
    # that step was a trip or a crash with nothing to tell them apart. The job
    # now measures in two steps and gates in a third (pinned against ci.yml
    # below); a run from before the split stays void.
    unsplit_wasm = {
        "name": WASM,
        "conclusion": "failure",
        "steps": [
            {"number": 1, "name": "Set up job", "conclusion": "success"},
            {"number": 9, "name": "Fuel counts, wasm32 (32-bit engine) vs committed baseline", "conclusion": "failure"},
            {"number": 10, "name": "Fuel counts, wasm64 (64-bit engine) vs committed baseline", "conclusion": "skipped"},
        ],
    }
    problems, _ = fresh(
        pr841, runs=run_841, ancestries={"2804a495": "ahead"},
        jobs={"34579106296": [tripped_x86, unsplit_wasm]},
    )
    assert len(problems) == 1 and "has no `Fuel regression guard vs committed baseline` step" in problems[0], problems

    # After the split, a fuel regression trips the guard with both measurement
    # steps green, and the run holds the fuel numbers.
    tripped_wasm = job(WASM, WASM_STEPS, "failure", **{"Fuel regression guard vs committed baseline": "failure"})
    problems, _ = fresh(
        pr841, runs=run_841, ancestries={"2804a495": "ahead"},
        jobs={"34579106296": [job(X86, X86_STEPS, "success"), tripped_wasm]},
    )
    assert not problems, problems
    # The fuel guard is not `if: always()`: after a failed measurement it is
    # skipped rather than failed, and the earlier step still decides.
    crashed_wasm = job(
        WASM, WASM_STEPS, "failure",
        **{
            "Fuel counts, wasm64 (64-bit engine)": "failure",
            "Fuel regression guard vs committed baseline": "skipped",
        },
    )
    problems, _ = fresh(
        pr841, runs=run_841, ancestries={"2804a495": "ahead"},
        jobs={"34579106296": [job(X86, X86_STEPS, "success"), crashed_wasm]},
    )
    assert len(problems) == 1 and "wasm64 (64-bit engine)` concluded `failure`" in problems[0], problems

    # An admitted `failure` run is still held to reachability: the measurement
    # exists, but of which code is a separate question.
    problems, _ = fresh(
        pr841, runs=run_841, ancestries={"2804a495": "diverged"}, jobs=jobs_841
    )
    assert len(problems) == 1 and "is `diverged`" in problems[0], problems

    # The job and step names are pinned against ci.yml, and so is the layout
    # the rule depends on: the gate runs in the guard step and in no step
    # before it. The pre-split wasm-fuel job — measurement and gate in one step
    # — is the layout that fails.
    ci_text = (Path(__file__).resolve().parent.parent / ".github/workflows/ci.yml").read_text(
        encoding="utf-8"
    )
    drift = measurement_jobs_drift(ci_text)
    assert drift == [], drift
    # #1958: omitting `--head search-instruction-counts.txt` from the guard step
    # let a +22.65% search_instructions regression exit green.
    ungated_search_ci = ci_text.replace("--head search-instruction-counts.txt", "--head skipped.txt")
    drift_search = measurement_jobs_drift(ungated_search_ci)
    assert any("--head search-instruction-counts.txt" in d for d in drift_search), drift_search
    unsplit_ci = (
        "jobs:\n"
        "  wasm-fuel:\n"
        f"    name: {WASM}\n"
        "    steps:\n"
        "      - uses: actions/checkout@v7\n"
        "      - name: Fuel counts, wasm32 (32-bit engine) vs committed baseline\n"
        "        run: python3 scripts/wasm_fuel.py --build wasm32 --check-baseline b.json\n"
        "      - name: Fuel regression guard vs committed baseline\n"
        "        run: python3 scripts/wasm_fuel.py --result r.json --check-baseline b.json\n"
    )
    drift = measurement_jobs_drift(unsplit_ci)
    assert any("runs the gate before" in d and WASM in d for d in drift), drift
    assert any(X86 in d and "not found" in d for d in drift), drift

    # #827 verbatim: conclusion `cancelled`; its Callgrind job never ran, so the
    # +1.35% / +0.85% it quotes appear nowhere in it. Both figures were in the
    # post-rebase run — the defect is the citation, not the numbers.
    pr827 = (
        "Phase 4A BranchU null-slot OLC in-place trade (15.05 pp fallback reduction in "
        "docs/benchmarks/concurrency/results/fallback_maturity.json vs +1.35% sync_map_insert "
        "and +0.85% sync_map_churn; measured in CI run "
        "https://github.com/orieg/expanse/actions/runs/34528753689)"
    )
    assert override_citation(pr827) is not None, "the #827 line is sourced; that is not the defect"
    problems, _ = fresh(
        pr827,
        runs={"34528753689": {"conclusion": "cancelled", "head_sha": "dfc5f456"}},
        ancestries={"dfc5f456": "diverged"},
        times={ART_826: 200, "CODE": 100},
    )
    assert any("concluded `cancelled`" in p for p in problems), problems

    # A run that succeeded but at a rewritten head measured other code.
    problems, _ = fresh(
        pr827,
        runs={"34528753689": {"conclusion": "success", "head_sha": "dfc5f456"}},
        ancestries={"dfc5f456": "diverged"},
        times={ART_826: 200, "CODE": 100},
    )
    assert any("is `diverged`" in p for p in problems), problems

    # #826 verbatim (abridged to its two citations): the run was `success` at an
    # ancestor — valid — but the artifact was last regenerated by #828, AFTER
    # #826's own leaf change, so at gate time it described the ladder #826
    # replaced. `override_citation` returns the first match, and the path
    # precedes the URL, so first-match happens to see the stale one here — and
    # would not, were the URL written first. Both are checked.
    pr826 = (
        "Phase 1.5C leaf tail-coarsening trade (~23% fewer reallocations at mature "
        f"occupancy in {ART_826} vs ~1-3% wider scan/shift operations on map_insert; "
        f"measured in CI run {RUN_826})"
    )
    assert override_citation(pr826) == ART_826, "the artifact precedes the URL — that is the trap"
    ok_run = {"34520803753": {"conclusion": "success", "head_sha": "14c12649"}}
    problems, _ = fresh(
        pr826,
        runs=ok_run,
        ancestries={"14c12649": "ahead"},
        times={ART_826: 100, "CODE": 200},  # artifact older than the branch's code change
    )
    assert len(problems) == 1 and "describes the code this PR replaced" in problems[0], problems

    # Regenerating the artifact after the code change clears it — which is what
    # #828 did, and the state the same line would be admitted in.
    problems, unverified = fresh(
        pr826, runs=ok_run, ancestries={"14c12649": "ahead"}, times={ART_826: 300, "CODE": 200}
    )
    assert not problems and not unverified, (problems, unverified)

    # An `identical` head is the ordinary same-head case and is admitted.
    problems, _ = fresh(
        pr827,
        runs={"34528753689": {"conclusion": "success", "head_sha": HEAD}},
        ancestries={HEAD: "identical"},
        times={ART_826: 300, "CODE": 200},
    )
    assert not problems, problems

    # A citation naming a path that is not tracked resolves to nothing.
    problems, _ = fresh(
        "trade, see results/baseline_imaginary.json",
        runs={}, ancestries={}, tracked_paths=(),
    )
    assert any("not a tracked file" in p for p in problems), problems

    # Prose and figures are cited as rules and context, never as the source of a
    # figure, so freshness does not apply to them — voiding an override because
    # `docs/BENCHMARKING.md` predates the diff would be a false void.
    problems, _ = fresh(
        "exempt under docs/BENCHMARKING.md rule 16, run " + RUN_826,
        runs=ok_run,
        ancestries={"14c12649": "ahead"},
        tracked_paths=("docs/BENCHMARKING.md",),
        times={"docs/BENCHMARKING.md": 1, "CODE": 999},
    )
    assert not problems, problems

    # §8.11.5: an unavailable API is reported, never silently passed.
    problems, unverified = fresh(pr822, runs={}, ancestries={})
    assert not problems and len(unverified) == 1 and "API unavailable" in unverified[0], unverified

    # A stale citation voids the override and the report says which one.
    stale_head = {"instructions::cost::sync_map_insert/random": {"Instructions": 140}}
    stale_base = {"instructions::cost::sync_map_insert/random": {"Instructions": 100}}
    violated, msgs = check_regressions(
        stale_head,
        stale_base,
        allowed=False,
        void_reason=pr827,
        stale_citations=["run 34528753689 concluded `cancelled` — ..."],
    )
    assert violated, "a stale citation must leave the gate armed"
    joined = "\n".join(msgs)
    assert "does not measure this code" in joined, joined
    assert "34528753689" in joined, "the report must name the failing citation"

    # Without a base ref the branch's changes cannot be dated, and "newest
    # crates/ commit in all of history" would void every citation of an older
    # baseline artifact. Reported, never guessed.
    problems, unverified = check_citation_freshness(
        pr826,
        pr_head=HEAD,
        base_ref=None,
        run_lookup=lambda repo, rid: ok_run.get(rid),
        ancestry=lambda repo, sha, head: "ahead",
        tracked=lambda path: True,
        commit_time=lambda rng, *paths: 1,
    )
    assert not problems, problems
    assert any("no base ref" in u for u in unverified), unverified

    # A run with no conclusion is still going: it may yet succeed, and the
    # sibling job of the run now gating is a legitimate citation. Undecidable,
    # not a finding either way.
    problems, unverified = fresh(
        pr822,
        runs={"34490311084": {"conclusion": None, "head_sha": "2cf974a9"}},
        ancestries={"2cf974a9": "ahead"},
    )
    assert not problems and any("in progress" in u for u in unverified), (problems, unverified)

    # A workflow that never ran sources nothing.
    problems, _ = fresh(
        pr822,
        runs={"34490311084": {"conclusion": "skipped", "head_sha": "2cf974a9"}},
        ancestries={"2cf974a9": "ahead"},
    )
    assert any("concluded `skipped`" in p for p in problems), problems

    # A branch that changes no gated source has nothing to be stale against.
    problems, _ = fresh(
        pr826, runs=ok_run, ancestries={"14c12649": "ahead"}, times={ART_826: 100}
    )
    assert not problems, problems

    # Naming the arm approves it.
    violated, msgs = check_regressions(
        named_none_head,
        named_none_base,
        allowed=True,
        allow_reason="sync_map_insert pays the bracket, run https://github.com/orieg/expanse/actions/runs/1",
    )
    assert not violated, msgs

    # An unsourced override leaves the gate armed and says why.
    regressed_head = {"map_get/random": {"Instructions": 1_480_000}}
    regressed_base = {"map_get/random": {"Instructions": 1_000_000}}
    failed, msgs = check_regressions(
        regressed_head, regressed_base, allowed=False, void_reason="45.6% faster, trust me"
    )
    assert failed is True
    assert "Regression override is void" in "\n".join(msgs)
    assert "45.6% faster, trust me" in "\n".join(msgs)
    # A cited override that names the arm still approves. The arm name is not
    # decoration: before #822's follow-up this fixture read "TLB win, run …",
    # which names nothing and now correctly leaves the gate armed.
    failed, msgs = check_regressions(
        regressed_head,
        regressed_base,
        allowed=True,
        allow_reason="map_get TLB win, run https://github.com/orieg/expanse/actions/runs/1",
    )
    assert failed is False
    assert "override acknowledged" in "\n".join(msgs)

    # 5. Baseline degradation is loud, not a quiet chip.
    out = render(head=head, base=None, bytes_table=None, base_ref="origin/main", base_requested=True)
    assert "NO BASELINE — regression gate did not run" in out
    out = render(head=head, base=None, bytes_table=None, base_ref="origin/main", gate_armed=True)
    assert "NO BASELINE — regression gate did not run" in out
    out = render(head=head, base=None, bytes_table=None, base_ref="origin/main")
    assert "NO BASELINE" not in out and "⚪ **No Baseline**" in out

    # 6. Empty bytes-per-key parse renders a warning chip, never compliance.
    out = render(head=head, base=head, bytes_table="garbage with no rows", base_ref="origin/main")
    assert "⚠️ **Unparsed (no rows)**" in out
    assert "100% Compliant" not in out

    # 7. The memory table prints the ceilings it actually enforces.
    compliant, rows = parse_bytes_64("random 1000000 8.50 17.50\n")
    assert compliant and len(rows) == 1
    assert rows[0]["ceiling"] == "set ≤ 9.00 · map ≤ 18.00 B", rows[0]["ceiling"]
    compliant, rows = parse_bytes_64("random 1000000 9.50 17.50\n")
    assert not compliant, "8.50->9.50 must exceed the enforced set ceiling of 9.00"

    # 8. Regression detection still fires.
    regressed_head = {"map_get/random": {"Instructions": 1200}, "map_insert": {"Instructions": 3000}}
    has_violation, msgs = check_regressions(regressed_head, head, max_regression_pct=5.0)
    assert has_violation and msgs, "a +20% single-arm regression must violate the 5% gate"

    # ---- #413: the report must publish what the symmetric twins measure ----
    twin_head, twin_origins = parse_full(SELF_TEST_TWIN_HEAD)
    assert twin_origins["expanse_and/dense"] == ("search_instructions", "boolean")
    decls = {
        s["target"]: s["arms"] for s in SELF_TEST_ARMS["suites"]
    }
    names = list(twin_head)
    baselines, undeclared = classify_arms(names, twin_origins, decls)

    # 9. Baseline arms are declared, never inferred from the arm's name.
    assert baselines == {"roaring_and/dense", "roaring_materialize/dense"}, baselines
    assert undeclared == [], undeclared
    stripped = {
        "search_instructions": {
            "twins": [{"subject": "expanse_and", "baseline": "roaring_and"}],
            "unpaired": [],
        }
    }
    _, undeclared_now = classify_arms(names, twin_origins, stripped)
    assert undeclared_now == [
        "expanse_native_and/dense",
        "expanse_materialize/dense",
        "roaring_materialize/dense",
    ], undeclared_now
    out = render(
        head=twin_head,
        base=twin_head,
        bytes_table=None,
        base_ref="origin/main",
        origins=twin_origins,
        undeclared_arms=undeclared_now,
    )
    assert "not classified in `.github/bench-suites.json`" in out, out

    # 10. #421 done-when 1: one row per Expanse arm carries BOTH the merge-base
    #     delta and the competitor ratio — the reader never joins two tables
    #     written in two framings.
    twin_base = parse(SELF_TEST_TWIN_BASE)
    rows = twin_rows(twin_head, twin_origins, decls, twin_base)
    assert {r["arg"] for r in rows} == {"dense"} and len(rows) == 3, rows
    by_subject = {r["subject"]: r for r in rows}
    assert abs(by_subject["expanse_and/dense"]["ratio"] - 4.0) < 1e-9
    assert abs(by_subject["expanse_materialize/dense"]["ratio"] - 0.25) < 1e-9
    assert abs(by_subject["expanse_native_and/dense"]["ratio"] - 1.64) < 1e-9
    assert abs(by_subject["expanse_and/dense"]["subject_delta"] + 20.0) < 1e-9
    out = render(
        head=twin_head,
        base=twin_base,
        bytes_table=None,
        base_ref="origin/main",
        origins=twin_origins,
        baseline_arms=baselines,
        twins=rows,
    )
    twin_block = out.split("symmetric twins")[1].split("\n---\n")[0]
    twin_table = [
        line
        for line in twin_block.split("<details>")[0].splitlines()
        if line.startswith("| `")
    ]
    assert len(twin_table) == 3, twin_table
    joined = next(line for line in twin_table if "`expanse_and`" in line)
    assert "**-20.00%**" in joined and "4.00x" in joined, joined
    # Both columns are labelled in one header row, so the frame switch is marked.
    header = next(line for line in twin_block.splitlines() if line.startswith("| Group"))
    assert "vs `origin/main`" in header, header
    assert "Expanse &divide; Roaring (instruction count, not time)" in header, header
    # The division must be explicit: a bare ratio in a column headed only
    # "vs Roaring" can be read either way round.
    assert "&divide;" in header, header

    # 10b. #421 done-when 3: no prose sentence asserts a comparative claim from
    #      the ratio. "Nx more than" means (N+1)x the baseline, so it overstated
    #      by one whole multiple of the denominator; "Nx fewer" is not a defined
    #      quantity at all. Neither form may come back.
    assert "x more" not in out, out
    assert "x fewer" not in out, out
    assert "retires" not in out, out
    # "instructions retired" is CPU-architecture jargon for a report read by
    # people who mostly want to know whether a number went up. Say what it is.
    assert "retired" not in out, out
    # The 1.64x arm renders as a bare ratio under the labelled column — the
    # reading that phrasing got wrong by 61%.
    native = next(line for line in twin_table if "`expanse_native_and`" in line)
    assert "1.64x" in native, native
    assert "2.64" not in out, out
    # The ratio is reported, not graded: no pass/fail verdict is invented.
    for verdict_marker in ("🟢", "🔴", "🟡", "Pass", "Fail"):
        assert verdict_marker not in twin_block, (verdict_marker, twin_block)

    # 10c. #421 done-when 5: an arm with no merge-base counterpart reads `new`,
    #      never a fabricated number.
    assert "| `new` |" in native, native
    assert by_subject["expanse_native_and/dense"]["subject_delta"] is None
    # With no merge-base pass at all the delta column is absent rather than a
    # column of em-dashes that would read as "no change".
    out_nobase = render(
        head=twin_head,
        base=None,
        bytes_table=None,
        base_ref="origin/main",
        origins=twin_origins,
        baseline_arms=baselines,
        twins=twin_rows(twin_head, twin_origins, decls),
    )
    nobase_block = out_nobase.split("symmetric twins")[1].split("\n---\n")[0]
    assert "vs `origin/main`" not in nobase_block, nobase_block
    assert "| Group | Case | Arm | Instructions | Expanse &divide; Roaring" in nobase_block, nobase_block
    assert "`new`" not in nobase_block, nobase_block

    # 10d. #421 done-when 4: the pinned-baseline caveat sits next to the ratio
    #      column, and is derived from this run's own two passes.
    assert "The Roaring side is pinned." in twin_block, twin_block
    assert "`roaring_and/dense` is 1,000 in both" in twin_block, twin_block
    assert "Every movement in it is our arm's movement" in twin_block, twin_block
    # It is not a stamped constant: when a baseline arm does move, the report
    # says so instead of claiming the denominator held still.
    moved_base = {k: dict(v) for k, v in twin_base.items()}
    moved_base["roaring_and/dense"]["Instructions"] = 900
    moved_rows = twin_rows(twin_head, twin_origins, decls, moved_base)
    moved_note = baseline_pinned_note(moved_rows, True, "Roaring", "origin/main")
    assert "is pinned" not in moved_note, moved_note
    assert "900 → 1,000" in moved_note, moved_note
    # ... and with no merge-base pass at all it claims neither.
    no_base_note = baseline_pinned_note(rows, False, "Roaring", "origin/main")
    assert "is pinned" not in no_base_note, no_base_note
    assert "no merge-base pass" in no_base_note, no_base_note

    # 11. #421 done-when 2: no third-party baseline arm appears as a subject row.
    #     Its absolute count stays available, but subordinate.
    section_1 = out.split("### 1.")[1].split("symmetric twins")[0]
    baseline_rows = [
        line
        for line in section_1.splitlines()
        if line.startswith("|") and "`roaring" in line
    ]
    assert baseline_rows == [], baseline_rows
    ledger = out.split("baseline arms — absolute instruction counts")[1]
    assert "`roaring_and/dense` | 1,000 | identical |" in ledger, ledger
    assert "`roaring_materialize/dense` | 4,000 | identical |" in ledger, ledger
    assert "<details>" in twin_block, twin_block
    # ... and a dependency's own drift is never this PR's regression.
    roaring_moved = {k: dict(v) for k, v in twin_head.items()}
    roaring_moved["roaring_and/dense"]["Instructions"] = 100_000
    violation, _ = check_regressions(
        roaring_moved, twin_head, max_regression_pct=1.5, baseline_arms=baselines
    )
    assert not violation, "a third-party baseline arm must not trip our regression gate"
    violation, _ = check_regressions(roaring_moved, twin_head, max_regression_pct=1.5)
    assert violation, "sanity: without the declaration it would have tripped"

    # 12. Done-when 3: no row prints Ins / Op with N = 1.
    assert format_ins_per_op(1_303_484, 1) == "—"
    assert format_ins_per_op(1_000_000, 50_000) == "20.0 (50k)"
    assert "(1)" not in out, out
    # ... and each arm is divided by its own harness's count (#981).
    _self_test_harness_scoped_ops()

    # 13. Done-when 4: a run whose arms are all new says so rather than
    #     reporting 0 Regressions.
    all_new_base = {"expanse_and/dense": {"Instructions": 4000, "Estimated Cycles": 8000}}
    fresh = {k: v for k, v in twin_head.items() if k != "expanse_and/dense"}
    out_new = render(
        head=fresh,
        base=all_new_base,
        bytes_table=None,
        base_ref="origin/main",
        origins=twin_origins,
        baseline_arms=baselines,
    )
    assert "0 Regressions" not in out_new, out_new
    assert "Nothing comparable — this run gated nothing" in out_new, out_new
    # A partially-new run states how much of it was actually compared, and the
    # count covers Expanse arms only — a baseline is not an arm we compared.
    assert "0 Regressions** (2/3 arms compared)" in out, out
    assert "**1 of 3 Expanse arm(s) are new**" in out, out

    # 14. Done-when 5: search arms are sectioned by their declared
    #     library_benchmark_group!, not dumped into "Other & General".
    assert "#### 🧩 `search_instructions::boolean`" in out, out
    assert "#### 🧩 `search_instructions::materialize`" in out, out
    assert "Other & General" not in out, out
    # A group the named categories already split keeps its leftovers in
    # "Other & General" — `instructions::cost` must not become a section.
    mixed, mixed_origins = parse_full(
        # An arm no named category claims (`strmap_get` served here until it
        # was categorized, so the fixture uses a name nothing will ever claim).
        SELF_TEST_HEAD + 'instructions::cost::uncategorized_probe routes:"routes"\n'
        "  Instructions:              9000|9000            (No change)\n"
        "  Estimated Cycles:         18000|18000           (No change)\n"
    )
    out_mixed = render(
        head=mixed, base=mixed, bytes_table=None, base_ref="origin/main", origins=mixed_origins
    )
    assert "#### 📦 Other & General" in out_mixed, out_mixed
    assert "instructions::cost`" not in out_mixed, out_mixed

    # 12. Workload shapes are joined onto measured rows, and a target with no
    #     declaration is fatal rather than a blank cell (#487, §8.1).
    real_shapes = load_shapes_by_stem()
    assert real_shapes, "workload shape declarations must be loadable"
    assert "search_instructions" in real_shapes, sorted(real_shapes)[:5]
    # The self-test corpus's target resolves, so the block renders.
    shape_lines = render_workload_shapes(
        list(twin_head), twin_origins, real_shapes
    )
    assert any("Workload shapes" in l for l in shape_lines), shape_lines
    assert any("domain_search_instructions" in l for l in shape_lines), shape_lines
    # fail-then-pass: an undeclared target is reported, not silently dropped.
    ghost, ghost_origins = parse_full(
        'ghost_harness::grp::mystery d:x("d")\n  Instructions:              4000|4000            (No change)\n'
    )
    assert ghost_origins["mystery/d"][0] == "ghost_harness", ghost_origins
    assert unresolved_shape_targets(list(ghost), ghost_origins, real_shapes) == ["ghost_harness"]
    assert unresolved_shape_targets(list(twin_head), twin_origins, real_shapes) == []
    # An unreadable declaration set resolves to no targets rather than false ones.
    assert unresolved_shape_targets(list(ghost), ghost_origins, None) == []
    assert render_workload_shapes(list(ghost), ghost_origins, real_shapes) == []
    # A target naming two harnesses is reported as ambiguous, never joined to
    # one of them: core and capi both ship benches/smoke_instructions.rs.
    amb = load_ambiguous_stems()
    assert amb.get("smoke_instructions") == ["capi_smoke_instructions", "core_smoke_instructions"], amb
    clash, clash_origins = parse_full(
        'smoke_instructions::grp::probe d:x("d")\n  Instructions:              4000|4000            (No change)\n'
    )
    assert ambiguous_shape_targets(list(clash), clash_origins, amb) == ["smoke_instructions"]
    # It renders as explicitly ambiguous rather than being given a shape.
    amb_lines = render_workload_shapes(list(clash), clash_origins, real_shapes, amb)
    assert any("ambiguous" in l for l in amb_lines), amb_lines
    assert not any("core_smoke_instructions" in l for l in amb_lines), amb_lines
    # ...and is not also miscounted as an undeclared harness.
    assert unresolved_shape_targets(list(clash), clash_origins, real_shapes, amb) == []
    # Without the ambiguity map it would be — which is why main passes it.
    assert unresolved_shape_targets(list(clash), clash_origins, real_shapes) == ["smoke_instructions"]

    # 13. Callgrind counts emit as a per-run artifact with no interval (#382).
    art = callgrind_artifact(
        twin_head, twin_origins, "search_instructions", "test host", "abc1234", "run/1"
    )
    assert art["kind"] == "callgrind_counts", art["kind"]
    assert art["schema"] == "expanse.baseline.v1"
    assert art["statistics"]["interval"] is None
    assert "wrong, not" in art["statistics"]["why_no_interval"], art["statistics"]
    assert art["provenance"]["host_description"] == "test host"
    ids = [a["id"] for a in art["arms"]]
    assert ids == sorted(ids), "arms must be ordered so the artifact diffs cleanly"
    first = art["arms"][0]
    assert first["bench_target"] == "search_instructions", first
    assert first["metrics"]["Instructions"] == twin_head[first["id"]]["Instructions"]
    # Every parsed arm reaches the artifact -- a silently dropped arm would make
    # a published figure resolve to a run that never measured it.
    assert len(art["arms"]) == len(twin_head), (len(art["arms"]), len(twin_head))

    # --- parse_bytes_32: the guard comes from the harness, not a mirror ---
    b32 = (
        "1. Clustered sensor timestamps (N = 10000): 3120 bytes (0.3120 B/key, guard 1.00)\n"
        "2. Sparse 29-bit CAN IDs (N = 500): 4928 bytes (9.8560 B/key, guard 20.00)\n"
        "5. Uniform-random 32-bit keys (N = 5000): 67100 bytes (13.4200 B/key, guard 20.00)\n"
    )
    ok32, rows32 = parse_bytes_32(b32)
    assert ok32, "clean 32-bit census should be compliant"
    assert len(rows32) == 3, f"expected 3 rows, got {len(rows32)}"
    # The motivating defect: an arm whose title contains another arm's keyword
    # used to be reported under that arm's ceiling. Titles no longer select
    # anything, so the uniform arm keeps its own 20.00 and not the 1.00 the
    # word "sensor" would once have pulled in.
    collide = "9. Uniform-random sensor-shaped sparse keys (N = 5000): 67100 bytes (13.4200 B/key, guard 20.00)\n"
    okc, rowsc = parse_bytes_32(collide)
    assert okc and len(rowsc) == 1, "colliding title must still parse"
    assert rowsc[0]["ceiling"] == "\u2264 20.00 B", f"guard came from the title, not the harness: {rowsc[0]}"
    # An arm over its guard fails even when the harness did not print the
    # panic text (e.g. output captured before the abort flushed).
    over = "3. IPv4 subnet routing map (N = 2000): 99999 bytes (49.9995 B/key, guard 24.00)\n"
    oko, _ = parse_bytes_32(over)
    assert not oko, "a row above its guard must be non-compliant"
    # A density line this parser cannot read is surfaced, never dropped: that
    # is the other half of the old silent-skip behaviour.
    drift = "4. Some new arm (N = 10): 100 bytes (10.0000 B/key)\n"
    okd, rowsd = parse_bytes_32(drift)
    assert not okd, "unreadable density line must fail the census"
    assert any("unreadable" in r["workload"] for r in rowsd), rowsd

    # 7. Zero-count passes (#1216).
    _self_test_zero_counts()

    print("perf_report.py --self-test: all checks passed")
    return 0


def check_zero_counts_cli(head_path: str, base_path: str | None, zero_base: str) -> int:
    """`--check-zero-counts`: the zero-count policy alone, as an exit status."""
    head_text = read(head_path)
    if head_text is None:
        print(f"::error::{head_path} is missing or unreadable", file=sys.stderr)
        return 1
    base_text = read(base_path) if base_path else None
    _, _, fatals, notes = apply_zero_count_policy(
        parse(head_text), parse(base_text) if base_text else None, zero_base
    )
    for note in notes:
        print(f"::warning::{note}", file=sys.stderr)
    for fatal in fatals:
        print(f"::error::{fatal}", file=sys.stderr)
    return 1 if fatals else 0


def main() -> int:
    ap = argparse.ArgumentParser(description="Render Expanse CI Performance & Architecture Telemetry Report")
    ap.add_argument("--head", help="bench output for this branch (required unless --self-test)")
    ap.add_argument("--base", help="bench output for the merge base")
    ap.add_argument("--bytes", help="bytes_per_key output")
    ap.add_argument("--bytes32", help="bytes_per_key_32 output")
    ap.add_argument("--base-ref", default="main")
    ap.add_argument("--emit-json", help="write a per-run Callgrind counts artifact to this path (#382 item 8)")
    ap.add_argument("--suite", default="", help="suite name recorded in the emitted artifact")
    ap.add_argument("--host-desc", default="", help="anonymised host description for the artifact provenance")
    ap.add_argument("--commit", default="", help="commit the artifact was measured at")
    ap.add_argument("--run-id", default="", help="CI run URL the artifact was measured in")
    ap.add_argument("--vs-stock", help="vs_stock bench output")
    ap.add_argument("--v3", help="bench output for x86-64-v3")
    ap.add_argument("--head-to-head", help="head-to-head comparison markdown report (bench_report.py)")
    ap.add_argument("--bindings-status", help="summary status chip for bindings invariants")
    ap.add_argument("--fail-on-regression", action="store_true", help="fail if regressions exceed threshold")
    ap.add_argument("--max-regression-pct", type=float, default=1.5, help="maximum single-benchmark regression pct allowed")
    ap.add_argument("--allow-regression", action="store_true", help="override/approve intentional regressions")
    ap.add_argument("--allow-regression-reason", help="reason for approving regression")
    ap.add_argument("--pr-body-file", help="path to PR body markdown to check for override markers")
    ap.add_argument(
        "--pr-head",
        help="PR head SHA; an `allow-regression:` citation must resolve to a "
        "measurement of a commit reachable from it (AGENTS.md §6)",
    )
    ap.add_argument(
        "--bench-suites",
        help="path to the bench-suite manifest declaring baseline arms and their twins "
        f"(default: {BENCH_SUITES})",
    )
    ap.add_argument(
        "--zero-base",
        choices=ZERO_BASE_POLICIES,
        default="no-baseline",
        help="how a base arm that counted 0 instructions is treated: dropped from the "
        "comparison (NO BASELINE when every arm is), or fatal. A zero head arm is always "
        "fatal. Default: no-baseline, so a broken merge base never blocks a pull request",
    )
    ap.add_argument(
        "--check-zero-counts",
        action="store_true",
        help="only apply the zero-count policy to --head (and --base) and exit 1 on a "
        "fatal; renders no report and reads nothing beyond the two files, so the "
        "workflow can run it from its own commit against output of an older ref",
    )
    ap.add_argument("--self-test", action="store_true", help="run unit-style checks on the parsing/gating helpers and exit")
    args = ap.parse_args()

    if args.self_test:
        return self_test()
    if not args.head:
        ap.error("--head is required unless --self-test is given")
    if args.check_zero_counts:
        return check_zero_counts_cli(args.head, args.base, args.zero_base)

    head_text = read(args.head)
    if head_text is None:
        print("## 📊 Expanse CI Performance & Architecture Telemetry\n\nBenchmarks did not run.\n")
        if args.fail_on_regression:
            print(
                "::error::head benchmark output is missing/unreadable — the "
                "benchmark run produced nothing to gate on; failing instead of "
                "reporting a green regression gate",
                file=sys.stderr,
            )
            return 1
        return 0
    base_text = read(args.base)
    stock_text = read(args.vs_stock)
    v3_text = read(args.v3)

    head_parsed, head_origins = parse_full(head_text)

    # Per-run Callgrind artifact (#382 item 8). Written before any gate can
    # fail: a completed measurement must not be lost to a later failure, which
    # is the same rule #449 established for the criterion harvest.
    if args.emit_json:
        if not head_parsed:
            print(
                "::error::--emit-json requested but no benchmark arms parsed from "
                "--head; refusing to write an empty artifact",
                file=sys.stderr,
            )
            return 1
        zero = zero_count_arms(head_parsed)
        if zero:
            print(
                f"::error::--emit-json requested but {len(zero)} arm(s) in --head counted 0 "
                "instructions; refusing to write them into an artifact as measurements",
                file=sys.stderr,
            )
            return 1
        artifact = callgrind_artifact(
            head_parsed,
            head_origins,
            args.suite,
            args.host_desc,
            args.commit,
            args.run_id,
        )
        Path(args.emit_json).parent.mkdir(parents=True, exist_ok=True)
        Path(args.emit_json).write_text(
            json.dumps(artifact, indent=2) + "\n", encoding="utf-8"
        )
        print(f"perf_report.py: wrote {len(artifact['arms'])} arm(s) to {args.emit_json}")
    base_parsed = parse(base_text) if base_text else None
    base_requested = bool(args.base)

    # Zero-count arms leave the parse here, before anything compares them.
    fatals = head_parse_fatals(head_parsed, base_parsed)
    head_parsed, base_parsed, zero_fatals, base_notes = apply_zero_count_policy(
        head_parsed, base_parsed, args.zero_base
    )
    fatals += zero_fatals

    declarations = load_arm_declarations(args.bench_suites)
    baseline_arms, undeclared = classify_arms(
        list(head_parsed), head_origins, declarations
    )
    twins = twin_rows(head_parsed, head_origins, declarations, base_parsed)

    # Every measured arm must resolve to a declared workload shape (#487).
    # An unreadable declaration set is itself fatal: silently rendering numbers
    # with no shape is the condition the declarations exist to prevent (§8.1).
    shapes = load_shapes_by_stem()
    if shapes is None:
        fatals.append(
            "workload shape declarations could not be loaded "
            "(scripts/check_bench_shapes.py) — every number in this report would "
            "render with no resolvable workload id"
        )
    else:
        ambiguous = load_ambiguous_stems()
        clashing = ambiguous_shape_targets(list(head_parsed), head_origins, ambiguous)
        for target in clashing:
            # Not fatal: `smoke_instructions` is a live bench target in both
            # `expanse` and `expanse-capi`, so failing here would break the
            # smoke gate over a pre-existing naming collision. The report marks
            # those rows *ambiguous* instead — which satisfies the rule that a
            # number must not render as though its shape were known — and this
            # says so in the log so the collision gets renamed deliberately.
            print(
                f"::warning::bench target `{target}` names more than one harness "
                f"({', '.join(ambiguous[target])}); its rows render as ambiguous "
                "because no shape can be attached without guessing",
                file=sys.stderr,
            )
        missing_shapes = unresolved_shape_targets(
            list(head_parsed), head_origins, shapes, ambiguous
        )
        if missing_shapes:
            fatals.append(
                "bench target(s) with no `# Workload shape` declaration: "
                + ", ".join(f"`{t}`" for t in missing_shapes)
                + " — add the table to the harness so its numbers carry their shape"
            )

    # Check for PR body override markers (strict `allow-regression: <reason>`
    # form only; a bare substring or quoted policy text approves nothing).
    allowed = args.allow_regression
    allow_reason = args.allow_regression_reason
    void_reason: str | None = None
    stale_citations: list[str] = []
    # Artifact freshness is dated against the branch's own changes, so it needs
    # a base ref that actually resolves. `--base-ref` defaults to a name that
    # may not exist locally; only an explicit one is trusted here.
    base_ref_for_freshness = args.base_ref if "--base-ref" in sys.argv else None
    if args.pr_body_file:
        pr_body = read(args.pr_body_file) or ""
        reason = parse_allow_regression(pr_body)
        if reason:
            if override_citation(reason):
                # Sourced. A citation that resolves syntactically can still be
                # a measurement of code this branch does not contain, so every
                # citation it rests on is checked for freshness before the
                # override is admitted (#822, #826, #827).
                problems, unverified = check_citation_freshness(
                    reason,
                    pr_head=args.pr_head or os.environ.get("PR_HEAD_SHA"),
                    base_ref=base_ref_for_freshness,
                )
                for item in unverified:
                    print(
                        "::notice::allow-regression citation not verified — "
                        f"{item}; freshness check skipped for it",
                        file=sys.stderr,
                    )
                if problems:
                    void_reason = reason
                    stale_citations = problems
                else:
                    allowed = True
                    allow_reason = reason
            else:
                # Present but unsourced: the gate stays armed and says why.
                void_reason = reason

    has_violation, reg_messages = check_regressions(
        head_parsed,
        base_parsed,
        max_regression_pct=args.max_regression_pct,
        allowed=allowed,
        allow_reason=allow_reason,
        baseline_arms=baseline_arms,
        void_reason=void_reason,
        stale_citations=stale_citations,
    )

    is_allowed_override = allowed and bool(reg_messages) and not has_violation

    rendered = render(
        head=head_parsed,
        base=base_parsed,
        bytes_table=read(args.bytes),
        base_ref=args.base_ref,
        vs_stock=parse(stock_text) if stock_text else None,
        v3=parse(v3_text) if v3_text else None,
        bytes32_table=read(args.bytes32),
        head_to_head=read(args.head_to_head),
        bindings_status=args.bindings_status,
        has_violation=has_violation,
        is_allowed_override=is_allowed_override,
        base_requested=base_requested,
        gate_armed=args.fail_on_regression,
        head_fatals=fatals,
        base_notes=base_notes,
        shapes=shapes,
        ambiguous=ambiguous if shapes is not None else None,
        origins=head_origins,
        baseline_arms=baseline_arms,
        undeclared_arms=undeclared,
        twins=twins,
    )

    if reg_messages:
        rendered += "\n### 🛡️ Regression Guard\n\n" + "\n".join(reg_messages) + "\n"

    print(rendered, end="")

    # An integrity failure (empty or crashed head, zero counts, unshaped
    # arms) fails the run whether or not the regression gate is armed: the
    # gate is a policy choice, but a run that measured nothing is not a
    # result under any policy (#1216 passed because the bare-metal call does
    # not arm the gate).
    if fatals:
        for fatal in fatals:
            print(f"::error::{fatal}", file=sys.stderr)
        return 1

    if args.fail_on_regression and has_violation:
        for msg in reg_messages:
            # Strip markdown blockquote prefix for stderr log annotations
            clean_msg = re.sub(r"^>\s*\[!(?:CAUTION|WARNING|NOTE)\]\n?>\s*", "", msg)
            clean_msg = re.sub(r"^>\s*[-*]?\s*", "  - ", clean_msg, flags=re.MULTILINE)
            clean_msg = clean_msg.replace("**", "").replace("`", "").strip()
            print(f"::error::{clean_msg}", file=sys.stderr)
        return 1

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
