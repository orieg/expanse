#!/usr/bin/env python3
"""scripts/slab_pooling_bounds.py — math-first bounds for process-wide slab
pooling of small JudyL arrays (R6, Refs #1742).

AGENTS.md §8.8 commit 1: the bytes a many-small-arrays program holds per array,
with and without slab pooling, as functions with pinned tests. The
pre-registration (docs/benchmarks/stressng_comparison/METHODOLOGY.md §15)
invokes `predictions()` and records what it returns. Nothing here is a
measurement of the pooled build.

The model.

- Unpooled (main). A plain tree's `NodeAlloc` carves one 4 KiB slab page for
  every slab class (blocks of 256 B or less) it has ever allocated from, and
  keeps the page until the tree is dropped or released. An array therefore
  holds its handle, one page per class touched, and its system-served blocks
  (classes above 256 B, and sizes no class serves).
- Pooled. The pages belong to one process-wide arena per class and are shared
  by every tree. A tree takes one block from its class's arena when its own
  freelist is empty and keeps freed blocks on that freelist, so per class it
  holds the most blocks it ever had live at once. N identical arrays then
  hold N handles, N times the system bytes, and per class
  ceil(N * blocks / blocks_per_page) pages.

Inputs. `CENSUS_MAIN` is the allocator census of one `ExpanseMap` built by
inserting keys `(i + 1) * 0x9E3779B97F4A7C15` for i in 0..k, read with
`alloc_census()` after every insert on main `26554c53e`: per slab class the
most live blocks seen between operations. A class with a page but a peak of 0
between operations held a block inside one operation, so the model counts
`max(peak, 1)` blocks for it. The handle is `size_of::<ExpanseMap>()` = 712 B,
pinned by `crates/expanse-capi/tests/test_judyl_small_array_bytes.rs`, whose
table this module reproduces (`unpooled_bytes`).

What is not modelled: the system allocator's per-chunk overhead and the
alignment padding of 4 KiB-aligned pages, which resident memory (RSS) sees and
the counting allocator does not; and blocks held only inside one operation
beyond the rule above.

Usage:
    slab_pooling_bounds.py --self-test
    slab_pooling_bounds.py             # prints predictions() as JSON
"""
from __future__ import annotations

import json
import math
import re
import sys
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
ALLOC_RS = REPO / "crates/expanse/src/alloc.rs"

SLAB_PAGE_SIZE = 4096
SLAB_HEADER = 64
HANDLE = 712

# keys -> (per-class (block bytes, peak live blocks between operations, page
# carved), system-served live bytes). Main `26554c53e`, see the module doc.
CENSUS_MAIN: dict[int, tuple[list[tuple[int, int]], int]] = {
    1: ([(16, 1)], 0),
    10: ([(16, 1), (32, 1), (64, 1), (128, 1), (192, 1)], 0),
    20: ([(16, 1), (32, 1), (64, 1), (128, 1), (192, 1)], 384),
    31: ([(16, 1), (32, 1), (64, 1), (128, 1), (192, 1)], 512),
    # Two 64 B and two 128 B classes (raw and cache-line aligned); the aligned
    # 64 B class peaked at 0 between operations.
    50: ([(16, 1), (32, 1), (64, 7), (64, 0), (128, 8), (128, 1), (192, 1)], 0),
    100: ([(16, 1), (32, 1), (64, 7), (64, 0), (128, 8), (128, 1), (192, 8)], 1024),
}

# (arrays, keys) of the deterministic census cells the pre-registration names.
CELLS: list[tuple[int, int]] = [
    (100_000, 1),
    (100_000, 10),
    (100_000, 20),
    (100_000, 31),
    (20_000, 50),
    (10_000, 100),
]

# The small-array fast path (`small-array-fast-path`) keeps an array of at
# most this many keys in one 512 B box and no tree.
X1_CAP = 31
X1_BOX = 512


def blocks_per_page(block: int) -> int:
    """Blocks of `block` bytes carved from one slab page (`slab_blocks`)."""
    if block <= 0 or block > SLAB_PAGE_SIZE - SLAB_HEADER:
        raise ValueError("block must be in 1..=page payload")
    return (SLAB_PAGE_SIZE - SLAB_HEADER) // block


def unpooled_bytes(classes: int, system_bytes: int, handle: int = HANDLE) -> int:
    """Bytes one array holds on main: its handle, one page per slab class it
    touched, and its system-served blocks."""
    if classes < 0 or system_bytes < 0 or handle < 0:
        raise ValueError("counts must be non-negative")
    return handle + classes * SLAB_PAGE_SIZE + system_bytes


def pooled_pages(arrays: int, blocks: int, block: int) -> int:
    """Arena pages of one class holding `blocks` blocks for each of `arrays`
    arrays, packed with no hole (identical arrays, built and kept)."""
    if arrays <= 0 or blocks < 0:
        raise ValueError("arrays must be positive and blocks non-negative")
    return math.ceil(arrays * blocks / blocks_per_page(block))


def pooled_bytes_per_array(
    arrays: int, classes: list[tuple[int, int]], system_bytes: int, handle: int = HANDLE
) -> float:
    """Process bytes per array under pooling: handles, system bytes, and the
    arena pages, divided by the number of arrays. A class carved on main but
    with no block live between operations holds one block (module doc)."""
    if system_bytes < 0 or handle < 0:
        raise ValueError("counts must be non-negative")
    pages = sum(pooled_pages(arrays, max(peak, 1), block) for block, peak in classes)
    return handle + system_bytes + pages * SLAB_PAGE_SIZE / arrays


def cell(arrays: int, keys: int) -> dict[str, float]:
    """Unpooled and pooled bytes per array for one cell, with and without the
    small-array fast path, and the ratios."""
    classes, system = CENSUS_MAIN[keys]
    main = unpooled_bytes(len(classes), system)
    pooled = pooled_bytes_per_array(arrays, classes, system)
    x1 = float(X1_BOX) if keys <= X1_CAP else float(main)
    x1_pooled = float(X1_BOX) if keys <= X1_CAP else pooled
    return {
        "arrays": arrays,
        "keys": keys,
        "unpooled": main,
        "pooled": round(pooled, 2),
        "ratio_unpooled_over_pooled": round(main / pooled, 3),
        "x1": x1,
        "x1_pooled": round(x1_pooled, 2),
        "ratio_x1_over_x1_pooled": round(x1 / x1_pooled, 3),
    }


def predictions() -> list[dict[str, float]]:
    return [cell(a, k) for a, k in CELLS]


def engine_source_problems(text: str) -> list[str]:
    """Every mismatch between the constants here and alloc.rs."""
    problems = []
    m = re.search(r"^const SLAB_PAGE_SIZE: usize = (\d+);", text, re.M)
    if not m or int(m.group(1)) != SLAB_PAGE_SIZE:
        problems.append("alloc.rs: SLAB_PAGE_SIZE is not 4096")
    if not re.search(r"^const SLAB_HEADER: usize = CACHE_LINE;", text, re.M):
        problems.append("alloc.rs: SLAB_HEADER is no longer CACHE_LINE (64)")
    return problems


class Tests(unittest.TestCase):
    def test_blocks_per_page(self) -> None:
        # The census's `blocks_per_page` column on main.
        self.assertEqual(blocks_per_page(16), 252)
        self.assertEqual(blocks_per_page(32), 126)
        self.assertEqual(blocks_per_page(64), 63)
        self.assertEqual(blocks_per_page(128), 31)
        self.assertEqual(blocks_per_page(192), 21)
        with self.assertRaises(ValueError):
            blocks_per_page(0)

    def test_unpooled_matches_the_pinned_capi_table(self) -> None:
        # crates/expanse-capi/tests/test_judyl_small_array_bytes.rs EXPECTED.
        for keys, want in ((1, 4_808), (10, 21_192), (20, 21_576), (31, 21_704)):
            classes, system = CENSUS_MAIN[keys]
            self.assertEqual(unpooled_bytes(len(classes), system), want, keys)

    def test_pooled_pages(self) -> None:
        self.assertEqual(pooled_pages(100_000, 1, 16), 397)
        self.assertEqual(pooled_pages(100_000, 1, 192), 4_762)
        self.assertEqual(pooled_pages(1, 1, 192), 1)
        with self.assertRaises(ValueError):
            pooled_pages(0, 1, 16)

    def test_pooled_one_key(self) -> None:
        # 712 + 397 * 4096 / 100000.
        self.assertAlmostEqual(pooled_bytes_per_array(100_000, [(16, 1)], 0), 728.26112)

    def test_pooled_ten_keys(self) -> None:
        # Pages 397 + 794 + 1588 + 3226 + 4762 = 10767.
        got = pooled_bytes_per_array(100_000, CENSUS_MAIN[10][0], 0)
        self.assertAlmostEqual(got, 712 + 10_767 * 4096 / 100_000)
        self.assertAlmostEqual(21_192 / got, 18.3796, places=3)

    def test_zero_peak_counts_one_block(self) -> None:
        self.assertEqual(
            pooled_bytes_per_array(1, [(64, 0)], 0), pooled_bytes_per_array(1, [(64, 1)], 0)
        )

    def test_a_single_array_saves_nothing(self) -> None:
        # One array alone still needs one page per class: pooling helps only
        # when many arrays share pages.
        classes, system = CENSUS_MAIN[10]
        self.assertEqual(pooled_bytes_per_array(1, classes, system), unpooled_bytes(5, system))

    def test_x1_band_is_unchanged_by_pooling(self) -> None:
        for arrays, keys in CELLS:
            c = cell(arrays, keys)
            if keys <= X1_CAP:
                self.assertEqual(c["x1"], c["x1_pooled"])

    def test_engine_constants(self) -> None:
        self.assertEqual(engine_source_problems(ALLOC_RS.read_text()), [])
        mutated = ALLOC_RS.read_text().replace(
            "const SLAB_PAGE_SIZE: usize = 4096;", "const SLAB_PAGE_SIZE: usize = 8192;"
        )
        self.assertTrue(engine_source_problems(mutated))


def main() -> int:
    if "--self-test" in sys.argv:
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(Tests)
        ok = unittest.TextTestRunner(verbosity=1).run(suite).wasSuccessful()
        return 0 if ok else 1
    print(json.dumps(predictions(), indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
