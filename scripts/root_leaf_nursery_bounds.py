#!/usr/bin/env python3
"""scripts/root_leaf_nursery_bounds.py — math-first bounds for the per-tree
512 B shared multi-class root-leaf nursery SlabPage (Refs #1742).

AGENTS.md §8.8 commit 1: derives exact per-array byte accounting, allocation
block counts, eager freelist-link store reductions, and page-zeroing byte
reductions for small `ExpanseMap` (`JudyL`) and `ExpanseSet` (`Judy1`) trees
backed by a single per-tree 512 B shared multi-class nursery `SlabPage`
(`NURSERY_PAGE_SIZE = 512`, `SLAB_HEADER = 64`, handle `712 B` unchanged),
retired cleanly when a standalone root leaf promotes to a level-8 trie at
`ROOT_LEAF_CAP + 1 = 32` keys.

Primary sources:
- Bonwick, J. (1994), "The Slab Allocator: An Object-Caching Kernel Memory
  Allocator", USENIX Summer 1994 Technical Conference, §§2–3 (slab page layout,
  freelist linkage, and small-footprint object caching).
- Knuth, D. E. (1997), "The Art of Computer Programming, Volume 1: Fundamental
  Algorithms", 3rd ed., §2.5 (Dynamic Storage Allocation — sequential bump fit
  and prefix reclamation).

Usage:
    python3 scripts/root_leaf_nursery_bounds.py --self-test
    python3 scripts/root_leaf_nursery_bounds.py
"""
from __future__ import annotations

import json
import re
import sys
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
ALLOC_RS = REPO / "crates/expanse/src/alloc.rs"

SLAB_PAGE_SIZE = 4096
NURSERY_PAGE_SIZE = 512
SLAB_HEADER = 64
HANDLE_MAP_64 = 712
ROOT_LEAF_CAP = 31

# Root-leaf class steps (bytes at RAW_ALIGN = 8) stepped through as population
# grows from 1 to k <= 31 (`crates/expanse/src/leaf.rs::cap_class`:
# 1, 2, 4, 8, 12, 16, 24, 32 slots).
# Sizes <= 250 B map to slab classes in `CLASS_SPECS`; 256, 384, 512 B at
# `RAW_ALIGN` have `class_for_raw(bytes) == None` and go to the system allocator
# (`alloc_system` / `dealloc`), leaving only the final live block (> 250 B)
# allocated when outgrown.
MAP_ROOT_STEPS: list[tuple[int, int]] = [
    (1, 16),
    (2, 32),
    (3, 64),
    (5, 128),
    (9, 192),
    (13, 256),
    (17, 384),
    (25, 512),
]

SET_ROOT_STEPS: list[tuple[int, int]] = [
    (1, 8),
    (2, 16),
    (3, 32),
    (5, 64),
    (9, 96),
    (13, 128),
    (17, 192),
    (25, 256),
]


def is_raw_slab_class(block_bytes: int) -> bool:
    """True when `(block_bytes, RAW_ALIGN)` is served by a slab class (`<= 250`
    among the root-leaf steps; `256` at `RAW_ALIGN` has no entry in
    `CLASS_SPECS`)."""
    if block_bytes <= 0:
        raise ValueError("block_bytes must be positive")
    return block_bytes <= 250


def blocks_per_4k_page(block_bytes: int) -> int:
    """Blocks of `block_bytes` carved from one 4 KiB slab page (`slab_blocks`).

    Source: Bonwick (1994) §2.1 (`(page_size - header_size) // block_size`).
    """
    if block_bytes <= 0 or block_bytes > SLAB_PAGE_SIZE - SLAB_HEADER:
        raise ValueError(f"block_bytes={block_bytes} outside 4 KiB slab payload")
    return (SLAB_PAGE_SIZE - SLAB_HEADER) // block_bytes


def map_steps_for_keys(keys: int) -> list[int]:
    """Root-leaf byte sizes stepped through when inserting `keys` (`1..=31`)
    distinct keys into an initially empty `ExpanseMap`."""
    if not (1 <= keys <= ROOT_LEAF_CAP):
        raise ValueError(f"keys={keys} must be in 1..={ROOT_LEAF_CAP}")
    return [b for min_k, b in MAP_ROOT_STEPS if keys >= min_k]


def set_steps_for_keys(keys: int) -> list[int]:
    """Root-leaf byte sizes stepped through when inserting `keys` (`1..=31`)
    distinct keys into an initially empty `ExpanseSet`."""
    if not (1 <= keys <= ROOT_LEAF_CAP):
        raise ValueError(f"keys={keys} must be in 1..={ROOT_LEAF_CAP}")
    return [b for min_k, b in SET_ROOT_STEPS if keys >= min_k]


def main_small_map_bytes_and_blocks(
    keys: int, handle: int = HANDLE_MAP_64
) -> tuple[int, int]:
    """Exact `(total_bytes, live_global_blocks)` held by one boxed `ExpanseMap`
    (`JudyL` array) of `keys` (`1..=31`) keys on `main` (4 KiB slab page per
    touched slab class, plus the live system block when `last > 250`, plus the
    boxed handle when `handle > 0`).

    Source: Bonwick (1994) §2.1 per-cache slab footprint.
    """
    if handle < 0:
        raise ValueError("handle must be non-negative")
    steps = map_steps_for_keys(keys)
    slab_classes = [b for b in steps if is_raw_slab_class(b)]
    live_sys = steps[-1] if not is_raw_slab_class(steps[-1]) else 0
    sys_blocks = 1 if live_sys > 0 else 0
    handle_blocks = 1 if handle > 0 else 0
    total_bytes = handle + len(slab_classes) * SLAB_PAGE_SIZE + live_sys
    total_blocks = handle_blocks + len(slab_classes) + sys_blocks
    return total_bytes, total_blocks


def nursery_small_map_bytes_and_blocks(
    keys: int,
    nursery_bytes: int = NURSERY_PAGE_SIZE,
    handle: int = HANDLE_MAP_64,
) -> tuple[int, int]:
    """Exact `(total_bytes, live_global_blocks)` held by one boxed `ExpanseMap`
    (`JudyL` array) of `keys` (`1..=31`) keys under a single shared multi-class
    root-leaf nursery `SlabPage` of `nursery_bytes`.

    Verifies sequential bump fit (`SLAB_HEADER + sum(slab_classes) <=
    nursery_bytes`); any step exceeding the remaining bump space would spill to
    a 4 KiB page.

    Source: Knuth (1997) TAOCP Vol. 1 §2.5 sequential bump allocation.
    """
    if nursery_bytes <= SLAB_HEADER or handle < 0:
        raise ValueError("nursery_bytes must exceed SLAB_HEADER and handle >= 0")
    steps = map_steps_for_keys(keys)
    slab_classes = [b for b in steps if is_raw_slab_class(b)]
    bump = SLAB_HEADER
    spill_4k_pages = 0
    for b in slab_classes:
        if bump + b <= nursery_bytes:
            bump += b
        else:
            spill_4k_pages += 1
    live_sys = steps[-1] if not is_raw_slab_class(steps[-1]) else 0
    sys_blocks = 1 if live_sys > 0 else 0
    handle_blocks = 1 if handle > 0 else 0
    nursery_blocks = 1 if slab_classes else 0
    total_bytes = (
        handle
        + nursery_blocks * nursery_bytes
        + spill_4k_pages * SLAB_PAGE_SIZE
        + live_sys
    )
    total_blocks = handle_blocks + nursery_blocks + spill_4k_pages + sys_blocks
    return total_bytes, total_blocks


def nursery_small_set_held_bytes(
    keys: int, nursery_bytes: int = NURSERY_PAGE_SIZE
) -> tuple[int, int]:
    """Returns `(main_held_bytes, nursery_held_bytes)` (handle excluded) for an
    `ExpanseSet` of `keys` (`1..=31`) keys when prefix reclamation reuses the
    freed `[SLAB_HEADER .. last_live_offset)` prefix whenever the sole live
    allocation is the previous step's block (`pop = 16 -> 17`: `[64..280)` =
    `216 B >= 192 B`, disjoint from live `128 B` at `[280..408)`).

    Source: Knuth (1997) TAOCP Vol. 1 §2.5 coalesced prefix reuse.
    """
    if nursery_bytes <= SLAB_HEADER:
        raise ValueError("nursery_bytes must exceed SLAB_HEADER")
    steps = set_steps_for_keys(keys)
    slab_classes = [b for b in steps if is_raw_slab_class(b)]
    live_sys = steps[-1] if not is_raw_slab_class(steps[-1]) else 0
    main_held = len(slab_classes) * SLAB_PAGE_SIZE + live_sys

    bump = SLAB_HEADER
    last_off = SLAB_HEADER
    last_len = 0
    spill_4k_pages = 0
    for b in slab_classes:
        if bump + b <= nursery_bytes:
            last_off = bump
            last_len = b
            bump += b
        elif SLAB_HEADER + b <= last_off:
            # All blocks prior to `[last_off .. last_off + last_len)` were freed
            # during root-leaf growth, so `[SLAB_HEADER .. last_off)` is free and
            # disjoint from the sole live block.
            last_off = SLAB_HEADER
            last_len = b
        else:
            spill_4k_pages += 1
    _ = last_len
    nursery_held = (
        (nursery_bytes if slab_classes else 0)
        + spill_4k_pages * SLAB_PAGE_SIZE
        + live_sys
    )
    return main_held, nursery_held


def eager_carve_link_stores_map(keys: int) -> tuple[int, int]:
    """Returns `(main_link_stores, nursery_link_stores)` executed during slab
    carving when building an `ExpanseMap` of `keys` (`1..=31`) keys.

    Source: Bonwick (1994) §2.2 upfront freelist construction vs §3.2 bump carve.
    """
    steps = map_steps_for_keys(keys)
    slab_classes = [b for b in steps if is_raw_slab_class(b)]
    main_stores = sum(blocks_per_4k_page(b) - 1 for b in slab_classes)
    # Bump-carving from the zeroed 512 B nursery page links 0 blocks onto
    # freelists at carve time (blocks enter a freelist only if later freed).
    return main_stores, 0


def slab_zero_bytes_map(
    keys: int, nursery_bytes: int = NURSERY_PAGE_SIZE
) -> tuple[int, int]:
    """Returns `(main_zero_bytes, nursery_zero_bytes)` written across slab page
    allocations and block hand-offs when building an `ExpanseMap` of `keys`
    (`1..=31`) keys.

    - `main`: `alloc_zeroed(4096)` per touched class + `zero_fill!` of each
      carved block.
    - `nursery`: one `alloc_zeroed(nursery_bytes)` (`512 B`); freshly bump-carved
      nursery blocks are already zeroed without a second `write_bytes` pass.
    """
    if nursery_bytes <= SLAB_HEADER:
        raise ValueError("nursery_bytes must exceed SLAB_HEADER")
    steps = map_steps_for_keys(keys)
    slab_classes = [b for b in steps if is_raw_slab_class(b)]
    main_zero = len(slab_classes) * SLAB_PAGE_SIZE + sum(slab_classes)
    nursery_zero = nursery_bytes if slab_classes else 0
    return main_zero, nursery_zero


def post_promotion_nursery_retained_bytes(promoted_keys: int) -> int:
    """Nursery bytes retained after a standalone `ExpanseMap` or `ExpanseSet`
    promotes from `Root::Leaf` (`31` keys) to `Root::Tree` (`>= 32` keys) and
    `retire_nursery_if_sole_live` unlinks and deallocates the empty nursery page
    before trie construction."""
    if promoted_keys <= ROOT_LEAF_CAP:
        raise ValueError(f"promoted_keys={promoted_keys} must exceed {ROOT_LEAF_CAP}")
    return 0


def engine_source_problems(text: str) -> list[str]:
    """Checks `crates/expanse/src/alloc.rs` constants mirrored by this model."""
    problems: list[str] = []
    m = re.search(r"^const SLAB_PAGE_SIZE: usize = (\d+);", text, re.M)
    if not m or int(m.group(1)) != SLAB_PAGE_SIZE:
        problems.append("alloc.rs: SLAB_PAGE_SIZE is not 4096")
    if not re.search(r"^const SLAB_HEADER: usize = CACHE_LINE;", text, re.M):
        problems.append("alloc.rs: SLAB_HEADER is no longer CACHE_LINE (64)")
    return problems


def predictions() -> dict[str, object]:
    rows = []
    for k in (1, 10, 20, 31):
        m_bytes, m_blocks = main_small_map_bytes_and_blocks(k)
        n_bytes, n_blocks = nursery_small_map_bytes_and_blocks(k)
        m_held, _ = main_small_map_bytes_and_blocks(k, handle=0)
        n_held, _ = nursery_small_map_bytes_and_blocks(k, handle=0)
        m_stores, n_stores = eager_carve_link_stores_map(k)
        m_zero, n_zero = slab_zero_bytes_map(k)
        rows.append(
            {
                "keys": k,
                "main_total_bytes": m_bytes,
                "main_blocks": m_blocks,
                "nursery_total_bytes": n_bytes,
                "nursery_blocks": n_blocks,
                "total_bytes_ratio": round(m_bytes / n_bytes, 3),
                "main_held_bytes": m_held,
                "nursery_held_bytes": n_held,
                "held_bytes_ratio": round(m_held / n_held, 3),
                "main_carve_link_stores": m_stores,
                "nursery_carve_link_stores": n_stores,
                "main_slab_zero_bytes": m_zero,
                "nursery_slab_zero_bytes": n_zero,
            }
        )
    return {
        "nursery_page_size": NURSERY_PAGE_SIZE,
        "slab_header": SLAB_HEADER,
        "expanse_map_handle_bytes": HANDLE_MAP_64,
        "post_promotion_32_nursery_bytes": post_promotion_nursery_retained_bytes(32),
        "judyl_small_arrays": rows,
    }


class TestRootLeafNurseryBounds(unittest.TestCase):
    def test_main_matches_pinned_capi_table(self) -> None:
        # Pinned in `crates/expanse-capi/tests/test_judyl_small_array_bytes.rs`.
        expected_main = [
            (1, 4_808, 2),
            (10, 21_192, 6),
            (20, 21_576, 7),
            (31, 21_704, 7),
        ]
        for k, want_bytes, want_blocks in expected_main:
            self.assertEqual(
                main_small_map_bytes_and_blocks(k), (want_bytes, want_blocks), k
            )

    def test_nursery_small_map_exact_bytes_and_blocks(self) -> None:
        # 64 + 16 + 32 + 64 + 128 + 192 = 496 <= 512 B: all 5 slab classes fit
        # in one 512 B nursery page with 16 B spare.
        expected_nursery = [
            (1, 1_224, 2),
            (10, 1_224, 2),
            (20, 1_608, 3),
            (31, 1_736, 3),
        ]
        for k, want_bytes, want_blocks in expected_nursery:
            self.assertEqual(
                nursery_small_map_bytes_and_blocks(k), (want_bytes, want_blocks), k
            )
        # Held bytes without the 712 B boxed handle (`bytes_per_key.rs` rows):
        self.assertEqual(nursery_small_map_bytes_and_blocks(1, handle=0), (512, 1))
        self.assertEqual(nursery_small_map_bytes_and_blocks(20, handle=0), (896, 2))
        # Ratios on stress-ng hashjudy cells:
        self.assertAlmostEqual(21_192 / 1_224, 17.3137, places=3)
        self.assertAlmostEqual(21_576 / 1_608, 13.4179, places=3)

    def test_nursery_small_set_fits_one_512b_page_across_all_31_keys(self) -> None:
        # At 20 keys: main carves 7 x 4096 = 28,672 B; prefix reclaim at key 17
        # places 192 B into [64..256) beside live 128 B at [280..408), keeping
        # mem_held at 512 B (56.0x lower). At 31 keys: 512 + 256 = 768 B.
        self.assertEqual(nursery_small_set_held_bytes(1), (4_096, 512))
        self.assertEqual(nursery_small_set_held_bytes(16), (24_576, 512))
        self.assertEqual(nursery_small_set_held_bytes(20), (28_672, 512))
        self.assertEqual(nursery_small_set_held_bytes(31), (28_928, 768))

    def test_link_stores_and_zero_bytes_reductions(self) -> None:
        # 251 + 125 + 62 + 30 + 20 = 488 link stores -> 0; 20,912 -> 512 zero B.
        self.assertEqual(eager_carve_link_stores_map(20), (488, 0))
        self.assertEqual(slab_zero_bytes_map(20), (20_912, 512))
        self.assertEqual(post_promotion_nursery_retained_bytes(32), 0)

    def test_engine_constants_and_invalid_inputs(self) -> None:
        text = ALLOC_RS.read_text()
        self.assertEqual(engine_source_problems(text), [])
        self.assertTrue(
            engine_source_problems(
                text.replace(
                    "const SLAB_PAGE_SIZE: usize = 4096;",
                    "const SLAB_PAGE_SIZE: usize = 8192;",
                )
            )
        )
        with self.assertRaises(ValueError):
            map_steps_for_keys(0)
        with self.assertRaises(ValueError):
            map_steps_for_keys(32)
        with self.assertRaises(ValueError):
            blocks_per_4k_page(0)
        with self.assertRaises(ValueError):
            nursery_small_map_bytes_and_blocks(10, nursery_bytes=64)
        with self.assertRaises(ValueError):
            post_promotion_nursery_retained_bytes(31)


def main() -> int:
    if "--self-test" in sys.argv:
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(
            TestRootLeafNurseryBounds
        )
        ok = unittest.TextTestRunner(verbosity=1).run(suite).wasSuccessful()
        return 0 if ok else 1
    print(json.dumps(predictions(), indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
