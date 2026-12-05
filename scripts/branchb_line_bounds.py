#!/usr/bin/env python3
"""Line bounds for a `BranchB` without `pop_counts` (#1679, AGENTS.md §8.8 commit 1).

The arithmetic behind "Pre-registration: a `BranchB` without `pop_counts`,
level on line 0" in `docs/BENCHMARKING.md`, computed here rather than narrated
and unit-tested against pinned values.

What it computes
----------------
For the stress-ng `judy` stressor's key set (`gen_index(i) = (~i & 0xff) << 24
| (i & 0xffffff)` for `i` below 4,194,304) and its two phases — the inserts in
ascending `i` (`judy_4m`) and the deletes in reverse `i` (`del_4m`) — how many
times per operation a `JudyL` walk touches the *second* cache line of a
`BranchB`, under three field orders of that node:

* ``main``: `bitmap` 0, `subarrays` 32, `pop_counts` 96, `version` 112,
  `level` 116 (the order on main at 2c654f4e4);
* ``pr1740``: `bitmap` 0, `version` 32, `level` 36, `subarrays` 40,
  `pop_counts` 104 (the rejected #1740 order, which kept the counts);
* ``c1prime``: `bitmap` 0, `version` 32, `level` 36, `subarrays` 40, no
  `pop_counts` — a subexpanse's count is the population count of its 32-bit
  bitmap word, which sits on line 0.

The *direct* fall of a layout is ``main``'s line-1 touches per operation less
the layout's. It is a count of lines touched, the quantity a cache model with
no reuse between visits would charge; it is not a prediction of simulated or
hardware misses, which also move with the working set (a layout that touches
fewer lines evicts fewer others).

How the key set shapes the tree (derived here, from the ladder constants)
-------------------------------------------------------------------------
Byte 3 of a key is ``255 - (i & 0xff)`` and byte 0 is ``i & 0xff``, so under a
byte-3 digit ``d`` byte 0 is fixed and the subtree holds 64 x 256 keys,
byte 2 in ``0..64`` and byte 1 in ``0..256``. Every byte-3 subtree has the
same shape and receives its operations in the same relative order (each
operation touches only its own subtree below the root), so one subtree of
16,384 keys is simulated and its per-operation figures are the whole phase's.
Below the root `BranchU` on byte 3, a walk meets X, the branch on byte 2
(digits 0..63, subexpanses 0 and 1), and Y_j, the branch on byte 1 under
byte-2 digit ``j`` (digits 0..255), whose children are single keys.

Ladder rules mirrored from the engine (`crates/expanse/src/types.rs`,
`crates/expanse/src/mutate.rs`), each checked against the source by the
self-test:

* growth: a linear branch holds at most `BRANCH_L3_CAP` / `BRANCH_L7_CAP`
  children; an insert that would exceed `BRANCH_L7_CAP` promotes to `BranchB`;
  an insert into a `BranchB` holding `BRANCHB_UP` digits upgrades it to
  `BranchU` (`count + 1 > BRANCHB_UP`);
* a linear leaf at levels 2..7 holds `LEAF_CAP` keys; the next insert cascades
  it into a branch over the digit where the keys diverge;
* removal: a `BranchU` left with at most `BRANCHU_TO_B_DOWN` digits demotes to
  `BranchB`; a `BranchB` left with at most `BRANCHB_TO_L7_DOWN` demotes to
  `BranchL7` (`branch_b_below_floor`, `branch_u_below_floor`); no branch
  collapses into a leaf on removal.

Which loads a visit makes (`mutate_map.rs`, map insert and remove walks)
-----------------------------------------------------------------------
* ``pass`` (the digit is present, no child changes): the digit's bitmap word,
  `level`, the subexpanse's subarray pointer.
* ``add`` (an insert adds the digit in place): the bitmap (the whole bitmap's
  count for the `BRANCHB_UP` check), `level`, the subexpanse's count, its
  subarray pointer.
* ``upgrade`` (an insert finds the node full): the bitmap and `level`; the
  rebuild that follows is counted apart.
* ``remove`` (a delete empties the child at the digit): as ``pass``, plus the
  subexpanse's count and the bitmap's count after the clear.

Rebuilds (a leaf cascading into a branch, a promotion or demotion between
forms) read or write whole nodes in every layout. They are counted apart, as
events per operation, and bound the model's uncertainty: the direct fall is
exact for the visits and within that many lines per operation for the whole
phase.

Usage:
    python3 scripts/branchb_line_bounds.py              # the table, then the unit tests
    python3 scripts/branchb_line_bounds.py --self-test  # the unit tests only
    python3 scripts/branchb_line_bounds.py --table      # the table only
"""

from __future__ import annotations

import re
import sys
import unittest
from fractions import Fraction
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
TYPES_RS = REPO_ROOT / "crates" / "expanse" / "src" / "types.rs"
MUTATE_RS = REPO_ROOT / "crates" / "expanse" / "src" / "mutate.rs"

CACHE_LINE = 64

# Ladder constants, mirrored from `types.rs` / `mutate.rs` (self-tested).
BRANCH_L3_CAP = 3
BRANCH_L7_CAP = 7
BRANCHB_TO_L7_DOWN = BRANCH_L7_CAP - 1
BITMAP_TO_UNCOMPRESSED_THRESHOLD = 192
BRANCHU_BAND_WIDTH = 32
BRANCHU_TO_B_DOWN = BITMAP_TO_UNCOMPRESSED_THRESHOLD - BRANCHU_BAND_WIDTH
BRANCHB_UP = BITMAP_TO_UNCOMPRESSED_THRESHOLD
LEAF_CAP = 32

# The stressor's key set: 4 Mi keys = 256 byte-3 subtrees of 64 x 256.
N_KEYS = 4_194_304
B2_DIGITS = 64
B1_DIGITS = 256
SUBTREE_KEYS = B2_DIGITS * B1_DIGITS

# Field byte offsets of `BranchB` under each order. `count` is where a
# subexpanse's count is read: `pop_counts` (2 bytes per subexpanse) or the
# subexpanse's own 32-bit bitmap word.
LAYOUTS = {
    "main": {"bitmap": 0, "subarrays": 32, "pop_counts": 96, "version": 112, "level": 116},
    "pr1740": {"bitmap": 0, "version": 32, "level": 36, "subarrays": 40, "pop_counts": 104},
    "c1prime": {"bitmap": 0, "version": 32, "level": 36, "subarrays": 40, "pop_counts": None},
}

# Measured inputs from #1740 (docs/benchmarks/stressng_comparison/README.md,
# "Rejected increment: a `BranchB`'s level on its first cache line";
# results/branchb_line0/cachesim_arms.json, base aacc1add4, head 3ca8ccdd7).
# Simulated L1D read misses per operation of the instructions.rs gen_4m arms.
PR1740_SIM_INS = (22_942_584 / N_KEYS, 18_459_780 / N_KEYS)  # map_ins_slot/gen_4m
PR1740_SIM_DEL = (32_110_230 / N_KEYS, 28_067_397 / N_KEYS)  # map_remove_revgen/gen_4m
# #1740's stress-ng G/M point estimates on `sng_judy_4m`, both runs of each
# gate, every W (the README's T2/T3 tables): (lowest, highest).
PR1740_DELETE_GM = {"ref": (1.033, 1.043), "zen5": (1.016, 1.026)}
PR1740_INSERT_GM = {"ref": (1.020, 1.032), "zen5": (0.998, 1.008)}
# The PEBS sample (README.md, "Load-sample result (reference host)"): the
# `level` load's L1D misses per delete, median of 12 processes, passes 1-3.
PEBS_LEVEL_MISSES_PER_DELETE = 0.628


def field_line(layout: str, field: str, sub: int = 0) -> int:
    """Cache line (0 or 1) of `field` for subexpanse `sub` under `layout`."""
    if layout not in LAYOUTS:
        raise ValueError(f"unknown layout {layout!r}")
    if not 0 <= sub < 8:
        raise ValueError(f"subexpanse must lie in 0..8, got {sub}")
    off = LAYOUTS[layout]
    if field == "bitmap_word":
        return (off["bitmap"] + 4 * sub) // CACHE_LINE
    if field == "bitmap":
        return off["bitmap"] // CACHE_LINE  # 32 bytes at offset 0, one line
    if field == "subarray":
        return (off["subarrays"] + 8 * sub) // CACHE_LINE
    if field == "count":
        if off["pop_counts"] is None:
            return (off["bitmap"] + 4 * sub) // CACHE_LINE
        return (off["pop_counts"] + 2 * sub) // CACHE_LINE
    if field in ("level", "version"):
        return off[field] // CACHE_LINE
    raise ValueError(f"unknown field {field!r}")


VISIT_FIELDS = {
    "pass": ("bitmap_word", "level", "subarray"),
    "add": ("bitmap", "bitmap_word", "level", "count", "subarray"),
    "upgrade": ("bitmap", "bitmap_word", "level"),
    "remove": ("bitmap", "bitmap_word", "level", "subarray", "count"),
}


def lines_touched(layout: str, kind: str, digit: int) -> frozenset[int]:
    """The `BranchB` lines a visit of `kind` at `digit` touches under `layout`."""
    if kind not in VISIT_FIELDS:
        raise ValueError(f"unknown visit kind {kind!r}")
    if not 0 <= digit < 256:
        raise ValueError(f"digit must lie in 0..256, got {digit}")
    sub = digit >> 5
    return frozenset(field_line(layout, f, sub) for f in VISIT_FIELDS[kind])


def grow_form(children: int) -> str:
    """The branch form an insert walk leaves for `children` digits after growth."""
    if children < 1:
        raise ValueError(f"children must be positive, got {children}")
    if children <= BRANCH_L3_CAP:
        return "L3"
    if children <= BRANCH_L7_CAP:
        return "L7"
    if children <= BRANCHB_UP:
        return "B"
    return "U"


def insert_visits() -> tuple[list[tuple[str, int]], int]:
    """`BranchB` visits of one byte-3 subtree's inserts, and its rebuild events.

    Keys arrive in ascending `(j, b1)`. Returns ``(visits, rebuilds)`` where a
    visit is ``(kind, digit)``.
    """
    visits: list[tuple[str, int]] = []
    rebuilds = 0
    x_children, x_form = 0, None  # X exists as a branch once it has two digits
    y_keys = [0] * B2_DIGITS
    y_form: list[str | None] = [None] * B2_DIGITS  # None: immediate or leaf
    for j in range(B2_DIGITS):
        for b1 in range(B1_DIGITS):
            # X, the byte-2 branch.
            new_child = y_keys[j] == 0
            if x_form is not None:
                if new_child:
                    if x_form == "B":
                        visits.append(("add", j))
                    elif grow_form(x_children + 1) != x_form:
                        rebuilds += 1  # L3 -> L7 or L7 -> B
                    x_form = grow_form(x_children + 1)
                elif x_form == "B":
                    visits.append(("pass", j))
            elif new_child and x_children == 1:
                rebuilds += 1  # the skip splits: X appears with two digits
                x_form = grow_form(2)
            if new_child:
                x_children += 1
            # Y_j, the byte-1 branch under j; each key is its own child.
            p = y_keys[j]
            if y_form[j] is None:
                if p == LEAF_CAP:
                    rebuilds += 1  # the full leaf cascades into a branch
                    y_form[j] = grow_form(p + 1)
            elif y_form[j] == "B":
                if p + 1 > BRANCHB_UP:
                    visits.append(("upgrade", b1))
                    rebuilds += 1
                    y_form[j] = "U"
                else:
                    visits.append(("add", b1))
            y_keys[j] = p + 1
    if x_children != B2_DIGITS or any(k != B1_DIGITS for k in y_keys):
        raise AssertionError("insert simulation did not build the full subtree")
    return visits, rebuilds


def delete_visits() -> tuple[list[tuple[str, int]], int]:
    """`BranchB` visits of one byte-3 subtree's deletes, and its rebuild events.

    The subtree starts as the inserts leave it (X a `BranchB` of 64 digits,
    every Y a `BranchU` of 256) and loses its keys in descending `(j, b1)`.
    """
    _, _ = insert_visits()  # the start state is the one the inserts build
    visits: list[tuple[str, int]] = []
    rebuilds = 0
    x_children, x_form = B2_DIGITS, grow_form(B2_DIGITS)
    for j in reversed(range(B2_DIGITS)):
        y_children, y_form = B1_DIGITS, grow_form(B1_DIGITS)
        for b1 in reversed(range(B1_DIGITS)):
            empties = y_children == 1
            if x_form == "B":
                visits.append(("remove" if empties else "pass", j))
            if y_form == "B":
                visits.append(("remove", b1))
            y_children -= 1
            if y_form == "U" and y_children <= BRANCHU_TO_B_DOWN:
                rebuilds += 1
                y_form = "B"
            elif y_form == "B" and 0 < y_children <= BRANCHB_TO_L7_DOWN:
                rebuilds += 1
                y_form = "L7"
            if empties:
                x_children -= 1
                if x_form == "B" and 0 < x_children <= BRANCHB_TO_L7_DOWN:
                    rebuilds += 1
                    x_form = "L7"
    return visits, rebuilds


def line1_per_op(layout: str, phase: str) -> Fraction:
    """`BranchB` line-1 touches per operation of `phase` under `layout` (exact)."""
    visits, _ = _visits(phase)
    hits = sum(1 for kind, digit in visits if 1 in lines_touched(layout, kind, digit))
    return Fraction(hits, SUBTREE_KEYS)


def rebuilds_per_op(phase: str) -> Fraction:
    """Node rebuilds per operation of `phase`: the model's uncertainty band."""
    _, rebuilds = _visits(phase)
    return Fraction(rebuilds, SUBTREE_KEYS)


def bvisits_per_op(phase: str) -> Fraction:
    """`BranchB` visits per operation of `phase`."""
    visits, _ = _visits(phase)
    return Fraction(len(visits), SUBTREE_KEYS)


_CACHE: dict[str, tuple[list[tuple[str, int]], int]] = {}


def _visits(phase: str) -> tuple[list[tuple[str, int]], int]:
    if phase not in ("insert", "delete"):
        raise ValueError(f"phase must be 'insert' or 'delete', got {phase!r}")
    if phase not in _CACHE:
        _CACHE[phase] = insert_visits() if phase == "insert" else delete_visits()
    return _CACHE[phase]


def direct_fall(layout: str, phase: str) -> Fraction:
    """Line-1 touches per operation removed by `layout`, against `main`."""
    return line1_per_op("main", phase) - line1_per_op(layout, phase)


def screen_floor(layout: str, phase: str, share: float = 0.9) -> float:
    """The smallest simulated-D1mr fall per operation a screen accepts."""
    if not 0.0 < share <= 1.0:
        raise ValueError(f"share must lie in (0, 1], got {share}")
    return share * float(direct_fall(layout, phase))


def measured_over_direct(measured_fall: float, layout: str, phase: str) -> float:
    """How far a measured simulated fall exceeds (above 1) the direct count."""
    d = float(direct_fall(layout, phase))
    if d <= 0.0:
        raise ValueError("the direct fall is not positive")
    return measured_fall / d


def projected_gain(base_gain: tuple[float, float], scale: float) -> tuple[float, float]:
    """A wall-clock gain range scaled by the ratio of direct falls (PROJECTED).

    Assumes the rate gain is proportional to the line-1 touches removed per
    operation — a hypothesis: #1740's own gain did not transfer to its second
    host on inserts, which this scaling cannot represent.
    """
    if scale <= 0.0:
        raise ValueError(f"scale must be positive, got {scale}")
    lo, hi = base_gain
    if lo > hi:
        raise ValueError("gain range is reversed")
    return ((lo - 1.0) * scale, (hi - 1.0) * scale)


def pebs_ceiling(layout: str = "c1prime") -> float:
    """`level`-load misses per delete the layout can remove (PROJECTED).

    The PEBS sample puts 0.628 L1D misses per delete on the `level` load, the
    first line-1 load of every `BranchB` visit. If those misses fall evenly on
    the visits, the layout removes the share of them whose visits no longer
    touch line 1. The even-spread assumption is not measured.
    """
    return PEBS_LEVEL_MISSES_PER_DELETE * float(
        direct_fall(layout, "delete") / line1_per_op("main", "delete")
    )


def render_table() -> str:
    rows = ["| quantity | inserts (`judy_4m`) | deletes (`del_4m`) |", "|---|---|---|"]

    def both(f):
        return f"{f('insert')} | {f('delete')}"

    rows.append("| `BranchB` visits per op | " + both(lambda p: f"{float(bvisits_per_op(p)):.4f}") + " |")
    for lay in LAYOUTS:
        rows.append(
            f"| line-1 touches per op, `{lay}` | "
            + both(lambda p, lay=lay: f"{line1_per_op(lay, p)} = {float(line1_per_op(lay, p)):.4f}")
            + " |"
        )
    for lay in ("pr1740", "c1prime"):
        rows.append(
            f"| direct fall, `{lay}` | "
            + both(lambda p, lay=lay: f"{direct_fall(lay, p)} = {float(direct_fall(lay, p)):.4f}")
            + " |"
        )
    rows.append("| rebuild events per op (uncertainty) | " + both(lambda p: f"{float(rebuilds_per_op(p)):.4f}") + " |")
    rows.append("| screen floor, 0.9 x `c1prime` fall | " + both(lambda p: f"{screen_floor('c1prime', p):.4f}") + " |")
    ins_m = PR1740_SIM_INS[0] - PR1740_SIM_INS[1]
    del_m = PR1740_SIM_DEL[0] - PR1740_SIM_DEL[1]
    rows.append(
        "| #1740 measured sim fall / its direct fall | "
        f"{ins_m:.4f} / {float(direct_fall('pr1740', 'insert')):.4f} = "
        f"{measured_over_direct(ins_m, 'pr1740', 'insert'):.3f} | "
        f"{del_m:.4f} / {float(direct_fall('pr1740', 'delete')):.4f} = "
        f"{measured_over_direct(del_m, 'pr1740', 'delete'):.3f} |"
    )
    out = "\n".join(rows)
    s_del = float(direct_fall("c1prime", "delete") / direct_fall("pr1740", "delete"))
    s_ins = float(direct_fall("c1prime", "insert") / direct_fall("pr1740", "insert"))
    out += "\n\nProjected (hypothesis: rate gain proportional to the direct fall):\n"
    for host in ("ref", "zen5"):
        lo, hi = projected_gain(PR1740_DELETE_GM[host], s_del)
        out += f"  delete rate, {host}: +{100 * lo:.1f}% to +{100 * hi:.1f}% (scale {s_del:.3f})\n"
        lo, hi = projected_gain(PR1740_INSERT_GM[host], s_ins)
        out += f"  insert rate, {host}: {100 * lo:+.1f}% to {100 * hi:+.1f}% (scale {s_ins:.3f})\n"
    out += f"  PEBS ceiling on removable level-load misses per delete: {pebs_ceiling():.3f} of 0.628\n"
    return out


class SourceMirrorTests(unittest.TestCase):
    """The mirrored constants still say what the engine says."""

    def setUp(self):
        self.types = TYPES_RS.read_text()
        self.mutate = MUTATE_RS.read_text()

    def const(self, name: str) -> str:
        m = re.search(rf"pub const {name}: usize = ([^;]+);", self.types)
        self.assertIsNotNone(m, name)
        return m.group(1).strip()

    def test_literals(self):
        self.assertEqual(self.const("BRANCH_L3_CAP"), str(BRANCH_L3_CAP))
        self.assertEqual(self.const("BRANCH_L7_CAP"), str(BRANCH_L7_CAP))
        self.assertEqual(self.const("BITMAP_TO_UNCOMPRESSED_THRESHOLD"), str(BITMAP_TO_UNCOMPRESSED_THRESHOLD))
        self.assertEqual(self.const("LEAF_CAP"), str(LEAF_CAP))

    def test_derived(self):
        self.assertEqual(self.const("BRANCHB_TO_L7_DOWN"), "BRANCH_L7_CAP - 1")
        self.assertEqual(
            self.const("BRANCHU_TO_B_DOWN"), "BITMAP_TO_UNCOMPRESSED_THRESHOLD - BRANCHU_BAND_WIDTH"
        )
        m = re.search(
            r'#\[cfg\(not\(feature = "ablation-one-digit-band"\)\)\]\s*const BRANCHU_BAND_WIDTH: usize = (\d+);',
            self.types,
        )
        self.assertIsNotNone(m, "default BRANCHU_BAND_WIDTH")
        self.assertEqual(int(m.group(1)), BRANCHU_BAND_WIDTH)
        self.assertIn(
            "pub(crate) const BRANCHB_UP: usize = crate::types::BITMAP_TO_UNCOMPRESSED_THRESHOLD;",
            self.mutate,
        )

    def test_floors_are_inclusive(self):
        self.assertIn("digits <= crate::types::BRANCHB_TO_L7_DOWN", self.mutate)
        self.assertIn("digits <= crate::types::BRANCHU_TO_B_DOWN", self.mutate)


class LayoutTests(unittest.TestCase):
    def test_main_reads_level_on_line_1(self):
        self.assertEqual(field_line("main", "level"), 1)
        self.assertEqual(field_line("main", "subarray", 3), 0)
        self.assertEqual(field_line("main", "subarray", 4), 1)
        self.assertEqual(field_line("main", "count", 0), 1)

    def test_c1prime_keeps_line_0_below_digit_96(self):
        for d in range(96):
            for kind in VISIT_FIELDS:
                self.assertEqual(lines_touched("c1prime", kind, d), frozenset({0}), (kind, d))
        for d in range(96, 256):
            self.assertIn(1, lines_touched("c1prime", "pass", d))

    def test_pr1740_count_stays_on_line_1(self):
        self.assertEqual(lines_touched("pr1740", "pass", 10), frozenset({0}))
        self.assertEqual(lines_touched("pr1740", "remove", 10), frozenset({0, 1}))


class TreeShapeTests(unittest.TestCase):
    def test_insert_visit_counts(self):
        visits, rebuilds = insert_visits()
        kinds = {k: sum(1 for kk, _ in visits if kk == k) for k in VISIT_FIELDS}
        # X: pass for j in 7..63 and b1 in 1..255; add for j in 8..63 at b1 = 0.
        # Y: add for b1 in 33..191 and one upgrade at b1 = 192, for each j.
        self.assertEqual(kinds["pass"], 57 * 255)
        self.assertEqual(kinds["add"], 56 + 64 * 159)
        self.assertEqual(kinds["upgrade"], 64)
        self.assertEqual(kinds["remove"], 0)
        # cascade + upgrade per Y, the skip split, L3->L7 and L7->B on X
        self.assertEqual(rebuilds, 64 * 2 + 3)

    def test_delete_visit_counts(self):
        visits, rebuilds = delete_visits()
        kinds = {k: sum(1 for kk, _ in visits if kk == k) for k in VISIT_FIELDS}
        # X: a BranchB while it holds 7..64 digits: j in 6..63, 256 visits each,
        # the last of which empties Y_j. Y: a BranchB for b1 in 6..159.
        self.assertEqual(kinds["pass"], 58 * 255)
        self.assertEqual(kinds["remove"], 58 + 64 * 154)
        # U -> B and B -> L7 per Y, B -> L7 once on X
        self.assertEqual(rebuilds, 64 * 2 + 1)


class BoundTests(unittest.TestCase):
    def test_main_line1_matches_every_visit(self):
        # On main every BranchB visit reads `level` on line 1.
        for phase in ("insert", "delete"):
            self.assertEqual(line1_per_op("main", phase), bvisits_per_op(phase))
        self.assertEqual(line1_per_op("main", "delete"), Fraction(24704, 16384))
        self.assertEqual(line1_per_op("main", "insert"), Fraction(24831, 16384))

    def test_pr1740_reference_consistency(self):
        # 58/64 - 58/16384: X stops touching line 1 except when it loses a child.
        self.assertEqual(direct_fall("pr1740", "delete"), Fraction(58, 64) - Fraction(58, 16384))
        self.assertAlmostEqual(float(direct_fall("pr1740", "delete")), 0.902710, places=6)
        self.assertAlmostEqual(float(direct_fall("pr1740", "insert")), 0.891052, places=6)

    def test_c1prime_bound(self):
        # X (digits < 64) leaves line 1 entirely; Y keeps it for digits >= 96.
        self.assertEqual(direct_fall("c1prime", "delete"), Fraction(161, 128))
        self.assertEqual(direct_fall("c1prime", "insert"), Fraction(18687, 16384))
        self.assertEqual(line1_per_op("c1prime", "delete"), Fraction(1, 4))
        self.assertEqual(line1_per_op("c1prime", "insert"), Fraction(6144, 16384))

    def test_screen_floors(self):
        self.assertAlmostEqual(screen_floor("c1prime", "delete"), 1.132031, places=6)
        self.assertAlmostEqual(screen_floor("c1prime", "insert"), 1.026508, places=6)

    def test_rebuild_band_is_small(self):
        self.assertEqual(rebuilds_per_op("delete"), Fraction(129, 16384))
        self.assertEqual(rebuilds_per_op("insert"), Fraction(131, 16384))
        for phase in ("insert", "delete"):
            self.assertLess(rebuilds_per_op(phase), Fraction(1, 100))

    def test_measured_1740_exceeds_its_direct_fall(self):
        ins = measured_over_direct(PR1740_SIM_INS[0] - PR1740_SIM_INS[1], "pr1740", "insert")
        dele = measured_over_direct(PR1740_SIM_DEL[0] - PR1740_SIM_DEL[1], "pr1740", "delete")
        self.assertAlmostEqual(ins, 1.199463, places=5)
        self.assertAlmostEqual(dele, 1.067770, places=5)

    def test_projection_and_ceiling(self):
        s = float(direct_fall("c1prime", "delete") / direct_fall("pr1740", "delete"))
        self.assertAlmostEqual(s, 1.393374, places=5)
        lo, hi = projected_gain(PR1740_DELETE_GM["ref"], s)
        self.assertAlmostEqual(lo, 0.045981, places=5)
        self.assertAlmostEqual(hi, 0.059915, places=5)
        self.assertAlmostEqual(pebs_ceiling(), 0.523876, places=5)


class ArgumentTests(unittest.TestCase):
    def test_invalid_arguments_raise(self):
        for call in (
            lambda: field_line("nope", "level"),
            lambda: field_line("main", "nope"),
            lambda: field_line("main", "subarray", 8),
            lambda: lines_touched("main", "nope", 0),
            lambda: lines_touched("main", "pass", 256),
            lambda: grow_form(0),
            lambda: line1_per_op("main", "scan"),
            lambda: screen_floor("c1prime", "delete", 0.0),
            lambda: projected_gain((1.0, 1.1), 0.0),
            lambda: projected_gain((1.1, 1.0), 1.0),
            lambda: measured_over_direct(1.0, "main", "delete"),
        ):
            with self.assertRaises(ValueError):
                call()


if __name__ == "__main__":
    if "--table" in sys.argv:
        print(render_table())
        sys.exit(0)
    if "--self-test" not in sys.argv:
        print(render_table())
        print()
    sys.argv = [sys.argv[0]]
    unittest.main()
