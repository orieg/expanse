#!/usr/bin/env python3
"""scripts/iter_batched_composed_bounds.py — math-first instruction bounds for
adopting ExpanseSet::iter_batched() in the composed Boolean operations
(Refs #1871, #1923).

AGENTS.md §8.8 commit 1: pure bound functions with reference-pinned unit tests
computing expected instruction reductions on `search_instructions`
(`expanse_composed_{and,or,andnot}`) from the deterministic Callgrind baselines
on `main` (`4095cd9bc`, CI run 52034053717, job 160898821893).

Key structural insights captured by the model:
1. Coupon-collector occupancy in `search_instructions`: `POP = 50_000` draws
   from `universe = 2 * POP = 100_000` (`search_instructions.rs:56-62`). For
   uniform `"sparse"` draws, expected distinct cardinality is
   `U * (1 - (1 - 1/U)^N) ~= 39,346.8` keys over `[0, 100_000)`, a leaf density
   of ~39.3% (bitmap-leaf regime, not wide 64-bit sparse-immediate leaves).
2. `expanse_composed_or` runs `Peekable` over two iterators (`expanse_or_count`),
   matching the `set_or_count` -> `set_or_count_batched` kernel where shrinking
   `next()` removes two inlined `RawIter::next` state machines from the merge
   loop (-34.3% to -66.0% on `instructions.rs`).
3. `expanse_composed_andnot` (`for x in a { if !b.contains(x) }`) executes `|A|`
   iterator steps plus `|A|` invariant `b.contains(x)` point lookups (~90% of
   total instructions on bitmap-leaf sets), so its fractional reduction is
   bounded by the iterator share `|A| * delta_iter_step / baseline_andnot_ir`
   (~1% to 8%), strictly negative (< 0%) rather than a 30%+ total drop.

Usage:
    python3 scripts/iter_batched_composed_bounds.py --self-test
    python3 scripts/iter_batched_composed_bounds.py
"""
from __future__ import annotations

import json
import math
import sys
import unittest

# Deterministic x86-64 Callgrind baselines on `main` at `4095cd9bc`
# (CI run 52034053717, job 160898821893; workloads `core_instructions` and
# `domain_search_instructions`).
SET_ITERATE_50K_IR = {
    "sequential": (569_066, 488_428),
    "sparse": (4_619_197, 1_067_809),
    "random": (5_794_523, 5_426_172),
}

SET_OR_COUNT_IR = {
    "sequential": (2_648_195, 1_559_845),
    "clustered": (2_674_989, 1_598_577),
    "sparse": (6_351_072, 2_157_075),
    "random": (6_634_898, 4_357_267),
}

SEARCH_COMPOSED_MAIN_IR = {
    "and": {
        "dense": 1_303_809,
        "clustered": 1_911_460,
        "sparse": 2_173_081,
        "zipfian": 1_024_862,
    },
    "or": {
        "dense": 4_940_544,
        "clustered": 4_610_015,
        "sparse": 4_867_452,
        "zipfian": 2_086_821,
    },
    "andnot": {
        "dense": 6_121_567,
        "clustered": 5_473_949,
        "sparse": 5_714_482,
        "zipfian": 2_594_251,
    },
}


def expected_dedup_cardinality(draws: int, universe: int) -> float:
    """Expected distinct items after `draws` uniform-with-replacement samples
    from `universe` items: `U * (1 - (1 - 1/U)^N)`.

    Source: W. Feller, *An Introduction to Probability Theory and Its
    Applications*, Vol. 1, 3rd ed. (Wiley, 1968), Ch. IV (classical occupancy).
    """
    if draws < 0:
        raise ValueError(f"draws must be >= 0, got {draws}")
    if universe <= 0:
        raise ValueError(f"universe must be > 0, got {universe}")
    if draws == 0:
        return 0.0
    # Use expm1(draws * log1p(-1/universe)) for numerical stability at large U.
    p_nonempty = -math.expm1(draws * math.log1p(-1.0 / universe))
    return universe * p_nonempty


def peekable_or_predicted_ir(
    baseline_or_ir: int,
    plain_ref_ir: int,
    batched_ref_ir: int,
) -> float:
    """Predicted Callgrind instructions for a `Peekable` two-set union merge
    (`expanse_or_count`) scaled by the measured `set_or_count_batched /
    set_or_count` ratio on the matching leaf-density regime.

    Source: deterministic Callgrind linear instruction-retirement invariance on
    fixed control-flow/data fixtures (`docs/CI.md` §4.1; `benches/instructions.rs`
    `set_or_count` vs `set_or_count_batched`).
    """
    if baseline_or_ir <= 0 or plain_ref_ir <= 0 or batched_ref_ir <= 0:
        raise ValueError("instruction counts must be positive")
    return baseline_or_ir * (batched_ref_ir / plain_ref_ir)


def subtractive_iter_predicted_ir(
    baseline_op_ir: int,
    iter_steps: float,
    plain_step_ir: float,
    batched_step_ir: float,
) -> float:
    """Additive instruction model for an operation executing `iter_steps`
    forward iterator calls plus an invariant non-iterator kernel (such as
    `b.contains(x)` in `expanse_andnot_count` or key comparisons in
    `expanse_and_merge`):

        Ir_predicted = baseline_op_ir - iter_steps * (plain_step_ir - batched_step_ir)

    Source: Amdahl / additive instruction-retirement decomposition over disjoint
    subroutines (`docs/BENCHMARKING.md`, Callgrind deterministic accounting).
    """
    if baseline_op_ir <= 0:
        raise ValueError(f"baseline_op_ir must be > 0, got {baseline_op_ir}")
    if iter_steps < 0:
        raise ValueError(f"iter_steps must be >= 0, got {iter_steps}")
    if plain_step_ir <= 0 or batched_step_ir <= 0:
        raise ValueError("per-step instruction counts must be > 0")
    predicted = baseline_op_ir - iter_steps * (plain_step_ir - batched_step_ir)
    if predicted <= 0:
        raise ValueError(f"inconsistent step budget: predicted={predicted} <= 0")
    return predicted


def relative_delta_pct(baseline_ir: float, predicted_ir: float) -> float:
    """Percentage change `(predicted - baseline) / baseline * 100.0`."""
    if baseline_ir <= 0 or predicted_ir <= 0:
        raise ValueError("instruction totals must be > 0")
    return ((predicted_ir - baseline_ir) / baseline_ir) * 100.0


def predictions() -> dict[str, object]:
    """Compute pre-registration projections for `search_instructions`
    (`POP = 50_000`, `universe = 100_000`).
    """
    pop = 50_000
    universe = 100_000
    n_sparse_dedup = expected_dedup_cardinality(pop, universe)

    seq_plain_step = SET_ITERATE_50K_IR["sequential"][0] / 50_000.0
    seq_batch_step = SET_ITERATE_50K_IR["sequential"][1] / 50_000.0

    # Because `search_instructions` sets `universe = 100_000` for POP = 50_000,
    # dense (~100% density), clustered (128-key runs in 100k), sparse (~39.3%
    # density), and zipfian (concentrated on low IDs) are all bitmap-leaf
    # dominated. We therefore use the conservative bitmap-leaf (`sequential` /
    # `clustered`) per-step savings rather than the wide-64-bit `sparse` ratio.
    or_regime_map = {
        "dense": "sequential",
        "clustered": "clustered",
        "sparse": "sequential",
        "zipfian": "sequential",
    }
    est_card = {
        "dense": 50_000.0,
        "clustered": 43_000.0,
        "sparse": n_sparse_dedup,
        "zipfian": 15_000.0,
    }

    out: dict[str, dict[str, dict[str, float]]] = {"or": {}, "and": {}, "andnot": {}}
    for dist, base_ir in SEARCH_COMPOSED_MAIN_IR["or"].items():
        ref_plain, ref_batch = SET_OR_COUNT_IR[or_regime_map[dist]]
        pred = peekable_or_predicted_ir(base_ir, ref_plain, ref_batch)
        out["or"][dist] = {
            "baseline_ir": float(base_ir),
            "predicted_ir": round(pred, 1),
            "predicted_delta_pct": round(relative_delta_pct(base_ir, pred), 2),
        }

    for dist, base_ir in SEARCH_COMPOSED_MAIN_IR["and"].items():
        # Symmetric lockstep merge advances roughly `|A| + |B|` steps (slightly
        # fewer when one stream exhausts early). Use `1.5 * |A|` as a
        # conservative lower-bound step count on the saving.
        steps = 1.5 * est_card[dist]
        pred = subtractive_iter_predicted_ir(base_ir, steps, seq_plain_step, seq_batch_step)
        out["and"][dist] = {
            "baseline_ir": float(base_ir),
            "predicted_ir": round(pred, 1),
            "predicted_delta_pct": round(relative_delta_pct(base_ir, pred), 2),
        }

    for dist, base_ir in SEARCH_COMPOSED_MAIN_IR["andnot"].items():
        steps = est_card[dist]
        pred = subtractive_iter_predicted_ir(base_ir, steps, seq_plain_step, seq_batch_step)
        out["andnot"][dist] = {
            "baseline_ir": float(base_ir),
            "predicted_ir": round(pred, 1),
            "predicted_delta_pct": round(relative_delta_pct(base_ir, pred), 2),
        }

    return {
        "search_instructions_sparse_expected_dedup": round(n_sparse_dedup, 2),
        "seq_plain_ir_per_key": round(seq_plain_step, 4),
        "seq_batched_ir_per_key": round(seq_batch_step, 4),
        "cells": out,
        "gates": {
            "T1_composed_or_all_dists_max_delta_pct": -25.0,
            "T2_composed_and_andnot_all_dists_max_delta_pct": 0.0,
            "G1_untargeted_arms_max_delta_pct": 0.1,
        },
    }


class TestIterBatchedComposedBounds(unittest.TestCase):
    def test_coupon_collector_reference_values(self) -> None:
        # Exact analytical values:
        # N = 1, U = 10 -> 1.0
        self.assertAlmostEqual(expected_dedup_cardinality(1, 10), 1.0, places=12)
        # N = 2, U = 2 -> 2 * (1 - 0.25) = 1.5
        self.assertAlmostEqual(expected_dedup_cardinality(2, 2), 1.5, places=12)
        # N = 0 -> 0.0
        self.assertEqual(expected_dedup_cardinality(0, 100), 0.0)
        # N = 50_000, U = 100_000 -> ~100_000 * (1 - e^-0.5) ~= 39346.93 (finite-U: 39347.01)
        dedup = expected_dedup_cardinality(50_000, 100_000)
        self.assertAlmostEqual(dedup, 100_000.0 * (1.0 - (1.0 - 1.0 / 100_000.0) ** 50_000), places=6)
        self.assertTrue(39_300.0 < dedup < 39_400.0)

    def test_invalid_inputs_raise(self) -> None:
        with self.assertRaises(ValueError):
            expected_dedup_cardinality(-1, 10)
        with self.assertRaises(ValueError):
            expected_dedup_cardinality(10, 0)
        with self.assertRaises(ValueError):
            peekable_or_predicted_ir(0, 100, 50)
        with self.assertRaises(ValueError):
            subtractive_iter_predicted_ir(100, 50, 10.0, 5.0)  # 100 - 250 <= 0
        with self.assertRaises(ValueError):
            relative_delta_pct(0.0, 10.0)

    def test_or_predictions_clear_t1_with_margin(self) -> None:
        p = predictions()
        cells = p["cells"]
        assert isinstance(cells, dict)
        for dist, row in cells["or"].items():
            # Conservative sequential/clustered Peekable scaling predicts ~-40% to -41%,
            # well below the -25.0% pre-registered T1 ceiling.
            self.assertLess(row["predicted_delta_pct"], -35.0, msg=dist)

    def test_and_andnot_predictions_strictly_negative(self) -> None:
        p = predictions()
        cells = p["cells"]
        assert isinstance(cells, dict)
        for op in ("and", "andnot"):
            for dist, row in cells[op].items():
                self.assertLess(row["predicted_delta_pct"], -0.5, msg=f"{op}/{dist}")
        # Verify Amdahl dilution on andnot/dense: saving is modest (~-1.3%),
        # confirming why -25% applies to Peekable OR (T1) and < 0% to AND/AND-NOT (T2).
        self.assertGreater(cells["andnot"]["dense"]["predicted_delta_pct"], -5.0)


def main() -> int:
    if "--self-test" in sys.argv[1:]:
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(TestIterBatchedComposedBounds)
        result = unittest.TextTestRunner(verbosity=2).run(suite)
        return 0 if result.wasSuccessful() else 1
    print(json.dumps(predictions(), indent=2, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
