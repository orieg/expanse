#!/usr/bin/env python3
"""scripts/batch_lockstep_dispatch_bounds.py — structural bounds for
batch-length dispatch between the round-robin batched descent (`BATCH_WIDTH = 8`)
and the no-hint level-synchronous descent (`LOCKSTEP_GROUP = 64`,
`PF_SCALAR_NOHINT`) (Refs #1920, #1929).

AGENTS.md §8.8 commit 1 and §8.19: this design is informed by #1929's reference-
host measurements (`docs/BENCHMARKING.md`, "Result: switching the shipped batch
entries"), where an unconditional switch to `lockstep::<64, PF_SCALAR_NOHINT>`
won `cold_dram`, `warm`, `dense_sorted`, `switch_calls_32` and `switch_calls_64`
(`0.559x` to `0.987x` vs `batch/8`) while failing `switch_calls_8`
(`1.110x` to `1.113x` vs `1.020x` bound).

This module quantifies the two structural regimes and documents why
`LOCKSTEP_MIN_KEYS = 2 * BATCH_WIDTH = 16` is the chosen cutoff tested by
`switch_calls_16`:

1. Exact zero-refill depth coherence of `batch_driver::<W>` for `n <= W`
   (`n <= 8`):
   `batch_driver::<W>` (`crates/expanse/src/get.rs`) loads `min(n, W)` lanes at
   level 8 before entering its step loop. Its depth-desynchronization
   `branch-misses` cliff arises only when `next < n` refills a retired slot at
   level 8 while surviving lanes stand deeper in the trie. Whenever `n <= W`,
   `next == n` after initialization: zero refills and zero cross-wave depth-
   skewed steps occur, inside a `256 B` (`4` cache lines) stack frame rather
   than `lockstep_driver::<64>`'s `2,048 B` (`32` cache lines, `8x`), while
   retaining `PF_NODE` child prefetches. Thus calls of `n <= 8` keys must stay
   on the round-robin driver.

2. Deterministic cold-DRAM level-synchronous lane occupancy from
   `map::tests::batch_lane_occupancy_profile_cold_dram` (`map.rs:7570`):
    On `main`, the deterministic 4,000,000-key random trie probed with 200,000
    `50%` hit / `50%` miss keys has exact descent-step histogram
    `[(3, 78_951), (4, 121_049)]` (`p_3 = 0.394755`, `p_4 = 0.605245`, mean
    `3.605245` levels). Under i.i.d. draws from that histogram, expected mean
    active lanes in a level-synchronous group of `K` keys is:
        L_lockstep(K) = K * E[D] / E[max(D_1, ..., D_K)]
    giving `7.21` active lanes at `K = 8`, `10.82` at `K = 12`, `12.62` at
    `K = 14`, `14.42` at `K = 16`, and `16.22` at `K = 18` (matching the
    `chunked(#294)` column of `batch_lane_occupancy_profile_cold_dram` to two
    decimal places for every `K >= 8`, where `p_3^K < 6e-4`). Against Golden
    Cove's `12..16` L1D fill buffers (Intel 64 and IA-32 Architectures
    Optimization Reference Manual, §2.2), reaching `L_lockstep(K) >= M_fb`
    without software prefetches (`PF_NONE` inside `PF_SCALAR_NOHINT`) requires
    `K >= 14` (for `12` fill buffers) to `K >= 18` (for `16` fill buffers).

Chosen cutoff: neither structural bound uniquely pins a single integer optimum.
`LOCKSTEP_MIN_KEYS = 2 * BATCH_WIDTH = 16` is chosen as the structural cutoff —
the point where `batch_driver::<8>` completes a full secondary wave of `8`
mid-walk refills, the smallest power-of-two multiple of `BATCH_WIDTH` inside the
`[14, 18]` fill-buffer band, and an exact divisor of `CHUNK = 1,024` — and
`switch_calls_16` is pre-registered to test that cutoff directly.

Usage:
    python3 scripts/batch_lockstep_dispatch_bounds.py --self-test
    python3 scripts/batch_lockstep_dispatch_bounds.py
"""
from __future__ import annotations

import json
import sys
import unittest
from typing import Mapping, Sequence

BATCH_WIDTH = 8
LOCKSTEP_GROUP = 64
LOCKSTEP_MIN_KEYS = 2 * BATCH_WIDTH
LANE_BYTES = 24
INDEX_BYTES = 8
CACHE_LINE_BYTES = 64

# Deterministic 4M-key, 200k-probe (50% hit / 50% miss) descent-step histogram
# produced by `map::tests::batch_lane_occupancy_profile_cold_dram` (`map.rs:7570`).
COLD_DRAM_4M_STEP_HISTOGRAM: dict[int, int] = {
    3: 78_951,
    4: 121_049,
}

# Golden Cove / Alder Lake P-core L1D fill-buffer band (Intel Optimization
# Reference Manual §2.2: 12 baseline floor, 16 upper architectural count).
GOLDEN_COVE_FILL_BUFFERS_BAND = (12, 16)


def driver_stack_bytes(lanes: int) -> int:
    """Stack buffer footprint in bytes for `[Lane; lanes]` + `[usize; lanes]`
    on 64-bit targets (`size_of::<Lane>() == 24`, `size_of::<usize>() == 8`).
    """
    if lanes <= 0:
        raise ValueError(f"lanes must be > 0, got {lanes}")
    return lanes * (LANE_BYTES + INDEX_BYTES)


def round_robin_refill_and_desync_counts(
    key_depths: Sequence[int],
    width: int = BATCH_WIDTH,
) -> tuple[int, int]:
    """Exact state-machine simulation of `batch_driver::<W>` (`get.rs:1384-1424`).

    Returns `(refills, desync_steps)` where `refills` is the count of mid-walk
    `next < n` lane refills and `desync_steps` is the count of `step` calls
    executed with cross-wave depth skew (`max(steps_taken) - min(steps_taken) > 1`).
    """
    if width <= 0:
        raise ValueError(f"width must be > 0, got {width}")
    for d in key_depths:
        if d <= 0:
            raise ValueError(f"every key depth must be >= 1, got {d}")

    n = len(key_depths)
    if n == 0:
        return (0, 0)

    live = min(width, n)
    lanes: list[tuple[int, int]] = [(0, key_depths[idx]) for idx in range(live)]
    nxt = live
    refills = 0
    desync_steps = 0

    while live > 0:
        i = 0
        while i < live:
            steps_now = [lanes[j][0] for j in range(live)]
            if max(steps_now) - min(steps_now) > 1:
                desync_steps += 1
            taken, needed = lanes[i]
            taken += 1
            if taken == needed:
                if nxt < n:
                    lanes[i] = (0, key_depths[nxt])
                    nxt += 1
                    refills += 1
                    i += 1
                else:
                    live -= 1
                    if i < live:
                        lanes[i] = lanes[live]
            else:
                lanes[i] = (taken, needed)
                i += 1

    return (refills, desync_steps)


def lockstep_expected_active_lanes(
    step_histogram: Mapping[int, int],
    group_len: int,
) -> float:
    """Exact analytical expected active lanes `K * E[D] / E[max(D_1, ..., D_K)]`
    for `group_len = K` i.i.d. probes drawn from `step_histogram` (`depth -> count`).

    Source: order-statistic expectation `P(max <= m) = F(m)^K` (H. A. David and
    H. N. Nagaraja, *Order Statistics*, 3rd ed., Wiley, 2003, Ch. 2) combined
    with the ratio-of-totals sweep occupancy `chunked` in `crates/expanse/src/map.rs`.
    """
    if group_len <= 0:
        raise ValueError(f"group_len must be > 0, got {group_len}")
    if not step_histogram:
        raise ValueError("step_histogram must be non-empty")
    total = sum(step_histogram.values())
    if total <= 0:
        raise ValueError("total count in step_histogram must be > 0")
    for d, c in step_histogram.items():
        if d <= 0 or c < 0:
            raise ValueError(f"invalid histogram entry {d}: {c}")

    depths_sorted = sorted(d for d, c in step_histogram.items() if c > 0)
    mean_d = sum(d * c for d, c in step_histogram.items()) / total

    # Exact PMF of M = max(D_1, ..., D_K) via CDF differences F(m)^K - F(m-1)^K.
    cum = 0
    prev_cdf_k = 0.0
    expected_max = 0.0
    for d in depths_sorted:
        cum += step_histogram[d]
        cdf_k = (cum / total) ** group_len
        expected_max += d * (cdf_k - prev_cdf_k)
        prev_cdf_k = cdf_k

    return (group_len * mean_d) / expected_max


def min_keys_for_active_lanes(
    step_histogram: Mapping[int, int],
    target_active_lanes: float,
    max_search: int = 256,
) -> int:
    """Smallest `K >= 1` such that `lockstep_expected_active_lanes(hist, K) >= target`."""
    if target_active_lanes <= 0:
        raise ValueError(f"target_active_lanes must be > 0, got {target_active_lanes}")
    for k in range(1, max_search + 1):
        if lockstep_expected_active_lanes(step_histogram, k) >= target_active_lanes:
            return k
    raise ValueError(f"target {target_active_lanes} not reached by K={max_search}")


def predictions() -> dict[str, object]:
    rr_bytes = driver_stack_bytes(BATCH_WIDTH)
    ls_bytes = driver_stack_bytes(LOCKSTEP_GROUP)
    sample_depths_8 = [3, 4, 3, 4, 4, 3, 4, 4]
    sample_depths_16 = sample_depths_8 * 2
    refills_8, desync_8 = round_robin_refill_and_desync_counts(sample_depths_8, BATCH_WIDTH)
    refills_16, desync_16 = round_robin_refill_and_desync_counts(sample_depths_16, BATCH_WIDTH)
    fb_lo, fb_hi = GOLDEN_COVE_FILL_BUFFERS_BAND
    k_fb_lo = min_keys_for_active_lanes(COLD_DRAM_4M_STEP_HISTOGRAM, fb_lo)
    k_fb_hi = min_keys_for_active_lanes(COLD_DRAM_4M_STEP_HISTOGRAM, fb_hi)
    occupancy_curve = {
        str(k): round(lockstep_expected_active_lanes(COLD_DRAM_4M_STEP_HISTOGRAM, k), 2)
        for k in (1, 2, 4, 8, 12, 14, 16, 18, 24, 32, 64)
    }
    return {
        "batch_width": BATCH_WIDTH,
        "lockstep_group": LOCKSTEP_GROUP,
        "chosen_lockstep_min_keys": LOCKSTEP_MIN_KEYS,
        "fill_buffer_min_keys_band": [k_fb_lo, k_fb_hi],
        "cold_dram_4m_lockstep_active_lanes": occupancy_curve,
        "round_robin_stack_bytes": rr_bytes,
        "round_robin_stack_lines": rr_bytes // CACHE_LINE_BYTES,
        "lockstep_stack_bytes": ls_bytes,
        "lockstep_stack_lines": ls_bytes // CACHE_LINE_BYTES,
        "stack_footprint_ratio": ls_bytes / rr_bytes,
        "n8_refills": refills_8,
        "n8_desync_steps": desync_8,
        "n16_refills": refills_16,
        "n16_desync_steps": desync_16,
    }


class TestBatchLockstepDispatchBounds(unittest.TestCase):
    def test_stack_footprints_exact(self) -> None:
        self.assertEqual(driver_stack_bytes(8), 256)
        self.assertEqual(driver_stack_bytes(64), 2048)
        self.assertEqual(driver_stack_bytes(64) // driver_stack_bytes(8), 8)

    def test_zero_desync_whenever_n_at_most_width(self) -> None:
        for n in range(0, BATCH_WIDTH + 1):
            depths = [(idx % 5) + 2 for idx in range(n)]
            refills, desync = round_robin_refill_and_desync_counts(depths, BATCH_WIDTH)
            self.assertEqual(refills, 0, msg=f"n={n}")
            self.assertEqual(desync, 0, msg=f"n={n}")

    def test_full_wave_refill_at_2w(self) -> None:
        depths_16 = [3, 4, 3, 4, 4, 3, 4, 4] * 2
        refills, desync = round_robin_refill_and_desync_counts(depths_16, BATCH_WIDTH)
        self.assertEqual(refills, BATCH_WIDTH)
        self.assertGreater(desync, 0)

    def test_cold_dram_occupancy_matches_map_rs_census(self) -> None:
        # Pinned against `map::tests::batch_lane_occupancy_profile_cold_dram`
        # (`chunked(#294)` output on the 4M random trie, 200k 50%-hit probes).
        # Note `map.rs:7585-7588` pushes deterministic `[hit, miss]` pairs so
        # every pair has max depth 4 (`W=2 -> 1.80`, `W=4 -> 3.61`), whereas
        # i.i.d. draws have `E[max] = 4 - p_3^W` (`W=2 -> 1.88`, `W=4 -> 3.63`).
        # For every `W >= 8`, `p_3^W < 6e-4`, so i.i.d. and `chunked(#294)`
        # agree to two decimal places:
        # W=1 -> 1.00, W=8 -> 7.21, W=12 -> 10.82, W=16 -> 14.42,
        # W=24 -> 21.63, W=32 -> 28.84.
        expected = {
            1: 1.00,
            8: 7.21,
            12: 10.82,
            16: 14.42,
            24: 21.63,
            32: 28.84,
        }
        for w, ref_val in expected.items():
            got = round(lockstep_expected_active_lanes(COLD_DRAM_4M_STEP_HISTOGRAM, w), 2)
            self.assertAlmostEqual(got, ref_val, places=2, msg=f"W={w}")

    def test_fill_buffer_band_brackets_chosen_cutoff(self) -> None:
        k_12 = min_keys_for_active_lanes(COLD_DRAM_4M_STEP_HISTOGRAM, 12)
        k_16 = min_keys_for_active_lanes(COLD_DRAM_4M_STEP_HISTOGRAM, 16)
        self.assertEqual(k_12, 14)
        self.assertEqual(k_16, 18)
        self.assertTrue(k_12 <= LOCKSTEP_MIN_KEYS <= k_16)

    def test_invalid_inputs_raise(self) -> None:
        with self.assertRaises(ValueError):
            driver_stack_bytes(0)
        with self.assertRaises(ValueError):
            round_robin_refill_and_desync_counts([3, 0], 8)
        with self.assertRaises(ValueError):
            lockstep_expected_active_lanes({}, 8)
        with self.assertRaises(ValueError):
            lockstep_expected_active_lanes(COLD_DRAM_4M_STEP_HISTOGRAM, 0)
        with self.assertRaises(ValueError):
            min_keys_for_active_lanes(COLD_DRAM_4M_STEP_HISTOGRAM, 0)


def main() -> int:
    if "--self-test" in sys.argv[1:]:
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(
            TestBatchLockstepDispatchBounds
        )
        result = unittest.TextTestRunner(verbosity=2).run(suite)
        return 0 if result.wasSuccessful() else 1
    print(json.dumps(predictions(), indent=2, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
