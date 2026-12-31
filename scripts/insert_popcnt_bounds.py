#!/usr/bin/env python3
"""scripts/insert_popcnt_bounds.py: Callgrind bounds for cheaper population
counts on the plain insert walks (Refs #1679, AGENTS.md section 8.8 commit 1).

No engine change is measured here. The inputs are an exact census of the
unmodified engine; everything called a projection is arithmetic on it.

Background. The default x86-64 build has no `popcnt`, so `count_ones()` lowers
to a software sequence. #1900 dispatched the remove walks at entry and rejected
the same thing on the inserts: the check costs 4 to 6 instructions on every
insert, including those that count nothing (`set_subtree_split_control/e1024`
+2.372%, `map_insert/dense_leaf` +1.070%).

Two narrower changes, each measured alone if attempted:

A. `map_insert_with_path_flat` decides the BranchB upgrade with
   `bitmap.count()`, a vectorised 4-word count. The set walk has used the cached
   `pop_counts` sum (`mutate::branch_b_child_count`) since #1865. A gives the
   plain map walk the same helper. No dispatch and no new code path.
B. A check at each rank site, not at walk entry: `cmpb`, `jne`, then `popcnt`
   as inline `asm!` (a `#[target_feature]` function cannot inline into the walk,
   so it would cost a call). An insert that reaches no bitmap node executes
   nothing extra. The CPUID probe has to run elsewhere, such as where a bitmap
   node is built, so that the walk only reads the state.

Census. Counts of the multiply (`imul $0x1010101`) and `psadbw` that end each
software sequence, by address, from Callgrind `--dump-instr=yes` and
`objdump -d` over the `instructions` bench at a3735c33a: rustc 1.101.0,
`x86_64-unknown-linux-gnu`, no `target-cpu`, valgrind 3.22. Local replica; the
CI `instruction-counts` table is the record for any change. Sequence lengths
are read from the same disassembly.

Not derivable, and why a passing bound here is not a prediction that the change
passes: both walks are single very large functions, and an edit can change
register allocation on paths it does not touch. #1900 saw +420,083 Ir on
`map_insert/dense_leaf` from that alone. `headroom_ir` states how much of it
each arm can absorb.

Usage:
    python3 scripts/insert_popcnt_bounds.py              # table, then tests
    python3 scripts/insert_popcnt_bounds.py --self-test  # tests only
"""
from __future__ import annotations

import sys
import unittest
from typing import NamedTuple

# Instructions per sequence, counted in the disassembly.
SWAR_RANK = 15    # mov shr and sub mov and shr and add mov shr add and imul shr
VEC_COUNT = 37    # 2 loads, 29 for two SSE2 byte counts, 6 to sum and move out
CACHED_COUNT = 5  # branch_b_child_count: mov add movabs imul shr
SITE_CHECK = 2    # cmpb $2, STATE(%rip); jne
POPCNT = 1
# Four `popcnt` from memory and three `add`: the count inside #1900's clone.
POPCNT_COUNT = 7
# AGENTS.md section 6 review threshold, percent.
REVIEW_PCT = 0.1


class Arm(NamedTuple):
    """One arm's census on the unmodified engine."""

    ir: int         # total instructions
    ranks: int      # 32-bit software counts in the plain insert walk
    b1_pairs: int   # LeafBitmapL inserts, which run two of those back to back
    counts: int     # vectorised BranchB counts (map walk only)


CENSUS: dict[str, Arm] = {
    "blobmap_churn/random": Arm(73_460_571, 100_000, 0, 23_297),
    "blobmap_insert/random": Arm(31_312_118, 48_419, 0, 33_363),
    "blobmap_insert_inline/random": Arm(28_911_251, 48_419, 0, 33_363),
    "blobmap_insert_reclaiming/random": Arm(506_447, 0, 0, 0),
    "bytesmap_churn/routes": Arm(123_650_641, 100_000, 0, 23_358),
    "bytesmap_fixed8_insert/zmap": Arm(55_586_220, 48_426, 0, 33_429),
    "bytesmap_insert/routes": Arm(58_858_225, 48_411, 0, 33_379),
    "domain_dict_insert/routes": Arm(87_445_882, 7_175, 0, 102),
    "map_churn/random": Arm(57_995_559, 100_000, 0, 0),
    "map_clear_refill/random": Arm(26_910_793, 48_388, 0, 33_363),
    "map_insert/clustered": Arm(17_056_199, 135_272, 43_532, 132),
    "map_insert/dense_leaf": Arm(22_781_499, 15_168, 0, 329),
    "map_insert/linear_leaf": Arm(24_628_243, 27_885, 0, 1_669),
    "map_insert/random": Arm(24_887_177, 48_419, 0, 33_363),
    "map_insert/sequential": Arm(8_772_425, 3_426, 418, 187),  # + 87_598 at the cursor site
    "map_insert/small": Arm(24_119_684, 64_780, 0, 3_051),
    "map_oscillate/random": Arm(3_805_891, 0, 0, 0),
    "map_rebuild_drained/random60": Arm(38_359_447, 80_075, 0, 2_985),
    "map_refill/random": Arm(45_015_523, 48_388, 0, 33_363),
    "map_small_tree/hashjudy": Arm(16_784_732, 0, 0, 0),
    "ordered_bytesmap_insert/clean": Arm(45_667_386, 135_962, 44_049, 187),
    "ordered_bytesmap_insert/escaped": Arm(63_242_665, 83_507, 0, 36_530),
    "set_clear_refill/random": Arm(20_954_191, 48_388, 0, 0),
    "set_insert/clustered": Arm(10_657_800, 48_208, 0, 0),
    "set_insert/dense_leaf": Arm(17_868_689, 15_168, 0, 0),
    "set_insert/linear_leaf": Arm(18_763_279, 27_885, 0, 0),
    "set_insert/random": Arm(19_694_519, 48_419, 0, 0),
    "set_insert/sequential": Arm(3_109_918, 3_515, 0, 0),
    "set_insert/sparse": Arm(22_497_052, 83_508, 0, 0),
    "set_oscillate/random": Arm(3_405_884, 0, 0, 0),
    "set_rebuild_drained/random60": Arm(14_780_794, 0, 0, 0),
    "set_refill/random": Arm(39_627_288, 48_388, 0, 0),
    "set_subtree_boundary_oscillate/band2": Arm(15_038_198, 16_384, 0, 0),
    "set_subtree_boundary_oscillate/band9": Arm(62_272_758, 73_728, 0, 0),
    "set_subtree_split/e1024": Arm(10_876_244, 26_624, 0, 0),
    "set_subtree_split_control/e1024": Arm(386_124, 0, 0, 0),
    "short_bytesmap_insert/zmap": Arm(41_640_161, 46_952, 0, 40_143),
    "strmap_churn/routes": Arm(117_275_513, 0, 0, 0),
    "strmap_clear_refill/routes": Arm(51_994_638, 11_249, 0, 102),
    "strmap_insert/routes": Arm(42_418_152, 3_660, 0, 102),
    "strmap_insert_plain/routes": Arm(42_418_152, 3_660, 0, 102),
    "strmap_oscillate/routes": Arm(26_866_206, 0, 0, 0),
    "strmap_raw_insert/clean": Arm(40_812_162, 135_962, 44_049, 187),
    "strmap_refill/routes": Arm(100_886_879, 11_249, 0, 102),
    "strmap_refill_small/routes": Arm(86_336_430, 0, 0, 0),
    "strmap_transcode_insert/clean": Arm(45_114_347, 135_962, 44_049, 187),
    "strmap_transcode_insert/escaped": Arm(94_429_591, 83_507, 0, 36_530),
}

# #1900 variant "h2" (dispatch at insert-walk entry): base Ir, delta percent,
# inserts. From the PR's local table.
H2 = {
    "map_insert/random": (25_239_040, -6.188, 50_000),
    "map_insert/clustered": (17_262_558, -10.516, 50_000),
    "set_insert/random": (19_684_251, -2.190, 50_000),
    "set_insert/clustered": (10_663_785, -4.927, 50_000),
}


def _check(arm: Arm) -> None:
    if arm.ir <= 0 or min(arm[1:]) < 0 or 2 * arm.b1_pairs > arm.ranks:
        raise ValueError(f"impossible census {arm}")


def saving_a(arm: Arm) -> int:
    """Ir saved by reading the cached child count instead of counting."""
    _check(arm)
    return arm.counts * (VEC_COUNT - CACHED_COUNT)


def saving_b(arm: Arm) -> int:
    """Ir saved by a check and `popcnt` per site; a pair shares one check."""
    _check(arm)
    per_rank = SWAR_RANK - SITE_CHECK - POPCNT
    return arm.ranks * per_rank + arm.b1_pairs * SITE_CHECK


def cost_b_without_popcnt(arm: Arm) -> int:
    """Ir that B adds on a CPU without `popcnt`: the checks, saving nothing."""
    _check(arm)
    return (arm.ranks - arm.b1_pairs) * SITE_CHECK


def saving_entry(arm: Arm, inserts: int, check: int) -> int:
    """Ir saved by #1900's rejected shape, `check` Ir on every insert."""
    _check(arm)
    if inserts <= 0 or check < 0:
        raise ValueError("inserts must be positive and check non-negative")
    return (
        arm.ranks * (SWAR_RANK - POPCNT)
        + arm.counts * (VEC_COUNT - POPCNT_COUNT)
        - inserts * check
    )


def headroom_ir(arm: Arm, saving: int) -> int:
    """Unplanned Ir an arm can absorb before it is over the review threshold."""
    _check(arm)
    return saving + int(arm.ir * REVIEW_PCT / 100)


def table() -> str:
    rows = [
        "| arm | Ir | A | B | A + B | B without `popcnt` | headroom, A + B (Ir) |",
        "|---|---:|---:|---:|---:|---:|---:|",
    ]
    for name, arm in CENSUS.items():
        a, b = saving_a(arm), saving_b(arm)
        pct = [f"{-100 * s / arm.ir:+.2f}%" for s in (a, b, a + b)]
        worse = 100 * cost_b_without_popcnt(arm) / arm.ir
        rows.append(
            f"| `{name}` | {arm.ir:,} | {pct[0]} | {pct[1]} | {pct[2]} "
            f"| {worse:+.2f}% | {headroom_ir(arm, a + b):,} |"
        )
    return "\n".join(rows)


class Tests(unittest.TestCase):
    def test_reference_values(self) -> None:
        arm = CENSUS["map_insert/random"]
        self.assertEqual(saving_a(arm), 33_363 * 32)
        self.assertEqual(saving_b(arm), 48_419 * 12)
        pair = CENSUS["map_insert/clustered"]
        self.assertEqual(saving_b(pair), 135_272 * 12 + 43_532 * 2)

    def test_model_retrodicts_1900(self) -> None:
        """The census and sequence lengths have to explain a measured change.

        The entry check measured 4 to 6 Ir per insert in #1900. Codegen moves
        that the model does not contain are allowed 1% of the arm.
        """
        for name, (base, pct, inserts) in H2.items():
            measured = -pct / 100 * base
            low = saving_entry(CENSUS[name], inserts, 6)
            high = saving_entry(CENSUS[name], inserts, 4)
            slack = 0.01 * base
            self.assertLess(low - slack, measured, name)
            self.assertGreater(high + slack, measured, name)

    def test_entry_check_cannot_pay_where_nothing_is_counted(self) -> None:
        arm = CENSUS["set_subtree_split_control/e1024"]
        loss = -saving_entry(arm, 1_024, 6)
        self.assertGreater(100 * loss / arm.ir, 1.0)
        self.assertEqual(saving_b(arm), 0)
        self.assertEqual(cost_b_without_popcnt(arm), 0)

    def test_a_cannot_reach_the_set_walk(self) -> None:
        for name, arm in CENSUS.items():
            if name.startswith("set_"):
                self.assertEqual(arm.counts, 0, name)

    def test_no_arm_loses_on_a_popcnt_cpu(self) -> None:
        for name, arm in CENSUS.items():
            self.assertGreaterEqual(saving_a(arm), 0, name)
            self.assertGreaterEqual(saving_b(arm), 0, name)

    def test_control_headroom_is_under_one_instruction_per_insert(self) -> None:
        arm = CENSUS["set_subtree_split_control/e1024"]
        self.assertLess(headroom_ir(arm, saving_b(arm)), 1_024)

    def test_invalid_input(self) -> None:
        for bad in (Arm(0, 0, 0, 0), Arm(1, -1, 0, 0), Arm(9, 1, 1, 0)):
            with self.assertRaises(ValueError):
                saving_a(bad)
        with self.assertRaises(ValueError):
            saving_entry(Arm(9, 1, 0, 0), 0, 4)


if __name__ == "__main__":
    if "--self-test" not in sys.argv:
        print(table())
    unittest.main(argv=[sys.argv[0]])
