#!/usr/bin/env python3
"""scripts/full_expanse32_bounds.py — exact structural memory and cursor-hop
bounds for 32-bit level-1 `FullExpanse` (`T_FULL` / `Tag32::FullExpanse`) and
tightest-ancestor `RawIter32::seek_forward` (`SetCursor32` / `MapCursor32`,
Refs #1962).

AGENTS.md §8.8 commit 1 (math-first validation):
1. Level-1 set full-subexpanse compression (`T_FULL` / `Tag32::FullExpanse`,
   inverse feature `ablation-no-full-expanse32`):
   In `crates/expanse/src/node32.rs`, `size_of::<LeafBitmap1_32>() == 64`
   (`#[repr(C, align(32))]` over `[u64; 4]` + `u16` + `u8` + `u8`) and
   `size_of::<BranchU32>() == 2,080`. Without `T_FULL`, every full 256-key
   level-1 set block `[256*q, 256*q + 255]` allocates a `64 B` `LeafBitmap1_32`
   in `trie32::Arena`. Encoding full 256-key level-1 blocks directly in the
   parent `Edge32` (`T_FULL = 15`, `w0 = 0`, `0 B` heap allocation — the 32-bit
   twin of 64-bit `EdgeType::FullExpanse` from D. Baskins, *Judy1/JudyL Shop
   Manual*, Hewlett-Packard, 2002) eliminates exactly `64 * F` bytes of
   `mem_used()`, where `F` is the number of full 256-key aligned level-1 blocks.

2. Tightest-ancestor `RawIter32::seek_forward` (`cursor32.rs` / `trie32.rs`,
   inverse feature `ablation-root-seek-cursor32`):
   For a monotone skip-scan advancing by stride `s >= 1` across a contiguous
   32-bit key range `[0, N)` in a 4-level 256-ary trie (C. Clarke, G. Cormack,
   & F. Burkowski, "Shortest Substring Ranking", Text REtrieval Conference /
   galloping & trie-ancestor skip-scan; issue #340 `RawIter::seek_forward`):
   - Stateless root re-descent (`self.walk = None`, `ExpanseSet32::next`)
     descends all `4` levels (`3` branch lookups + `1` leaf search) on every
     forward `advance_to(target)` call (`3.0` branch child lookups per seek).
   - Tightest-ancestor `seek_forward` stays inside the current level-1 leaf
     whenever `floor(target / 256) == floor(cur / 256)` (`0` branch lookups),
     climbs to level 2 when only byte 1 changes (`1` branch lookup + `1` leaf
     reposition), climbs to level 3 when byte 2 changes (`2` branch lookups),
     and reaches the level-4 root branch only when byte 3 (`>> 24`) changes
     (`3` branch lookups).

Usage:
    python3 scripts/full_expanse32_bounds.py --self-test
    python3 scripts/full_expanse32_bounds.py
"""
from __future__ import annotations

import json
import sys
import unittest

LEAF_BITMAP1_32_BYTES = 64
BRANCH_U32_BYTES = 2080
LEVEL1_SPAN = 256
TRIE32_LEVELS = 4


def count_full_level1_blocks_contiguous(start_key: int, count: int) -> int:
    """Exact number of full aligned 256-key `[256*q, 256*q + 255]` level-1
    blocks covered by the contiguous 32-bit range `[start_key, start_key + count)`.

    Reference: D. Baskins, *Judy1/JudyL Shop Manual*, Hewlett-Packard, 2002
    (256-ary byte-digit expanse partitioning at level 1).
    """
    if start_key < 0 or count < 0 or start_key + count > (1 << 32):
        raise ValueError(
            f"invalid u32 contiguous range start={start_key}, count={count}"
        )
    if count < LEVEL1_SPAN:
        return 0
    end_excl = start_key + count
    first_aligned_block = (start_key + LEVEL1_SPAN - 1) // LEVEL1_SPAN
    last_aligned_block_excl = end_excl // LEVEL1_SPAN
    return max(0, last_aligned_block_excl - first_aligned_block)


def full_expanse32_bytes_saved(full_blocks: int) -> int:
    """Exact `Arena::bytes_in_use()` (`mem_used()`) reduction when `full_blocks`
    256-key `LeafBitmap1_32` nodes (`64 B` each) collapse to `0 B` `T_FULL` edges.
    """
    if full_blocks < 0:
        raise ValueError(f"full_blocks must be >= 0, got {full_blocks}")
    return full_blocks * LEAF_BITMAP1_32_BYTES


def post_full_expanse32_mem_used(
    baseline_mem_used_bytes: int,
    start_key: int,
    count: int,
) -> int:
    """Exact post-`T_FULL` `mem_used()` for a contiguous `[start_key, start_key + count)`
    `ExpanseSet32` given its pre-`T_FULL` `mem_used()`.
    """
    if baseline_mem_used_bytes < 0:
        raise ValueError(
            f"baseline_mem_used_bytes must be >= 0, got {baseline_mem_used_bytes}"
        )
    saved = full_expanse32_bytes_saved(
        count_full_level1_blocks_contiguous(start_key, count)
    )
    if saved > baseline_mem_used_bytes:
        raise ValueError(
            f"saved bytes {saved} exceed baseline {baseline_mem_used_bytes}"
        )
    return baseline_mem_used_bytes - saved


def seek_forward_branch_lookups_contiguous(
    population: int,
    stride: int,
) -> tuple[int, int]:
    """Exact `(root_redescent_branch_lookups, tightest_ancestor_branch_lookups)`
    across a monotone cursor `advance_to` sweep `target = stride, 2*stride, ...`
    starting from `cur = 0` over `[0, population)` in a full 4-level 256-ary trie.

    At each step `cur -> target` (`0 <= cur < target < population`):
    - Root re-descent visits all 3 branch levels (`L4`, `L3`, `L2`) = `3` lookups.
    - Tightest-ancestor `seek_forward` visits `0` branches if `cur >> 8 == target >> 8`
      (leaf-local), `1` branch (`L2`) if `cur >> 16 == target >> 16`, `2` branches
      (`L3`, `L2`) if `cur >> 24 == target >> 24`, and `3` branches (`L4`, `L3`, `L2`)
      otherwise.

    Reference: D. E. Knuth, *The Art of Computer Programming, Vol. 3: Sorting
    and Searching*, 2nd ed., Addison-Wesley, 1998, §6.3 (Digital Searching).
    """
    if population <= 0 or population > (1 << 32):
        raise ValueError(f"population out of range: {population}")
    if stride <= 0:
        raise ValueError(f"stride must be > 0, got {stride}")

    cur = 0
    target = stride
    root_lookups = 0
    ancestor_lookups = 0
    while target < population:
        root_lookups += TRIE32_LEVELS - 1
        xor_key = cur ^ target
        if (xor_key >> 8) == 0:
            hops = 0
        elif (xor_key >> 16) == 0:
            hops = 1
        elif (xor_key >> 24) == 0:
            hops = 2
        else:
            hops = 3
        ancestor_lookups += hops
        cur = target
        target += stride
    return (root_lookups, ancestor_lookups)


def predictions() -> dict[str, object]:
    # 1. `bytes_per_key_32`: Clustered sensor timestamps (`1_700_000_000 + i`, N = 10,000)
    sensor_base = 3_152
    sensor_blocks = count_full_level1_blocks_contiguous(1_700_000_000, 10_000)
    sensor_post = post_full_expanse32_mem_used(sensor_base, 1_700_000_000, 10_000)

    # 2. `search_inverted_index` M5 worst refutation cell: `prefix` 50% at 10^7 rows
    #    (`0..5,000,000`, `expanse_set32` = 1,409,600 B vs 64-bit `expanse_set` = 323,968 B)
    m5_base = 1_409_600
    m5_set64 = 323_968
    m5_blocks = count_full_level1_blocks_contiguous(0, 5_000_000)
    m5_post = post_full_expanse32_mem_used(m5_base, 0, 5_000_000)

    # 3. Cursor skip-scan branch-lookup reductions over N = 100,000 keys
    shallow_root, shallow_anc = seek_forward_branch_lookups_contiguous(100_000, 16)
    medium_root, medium_anc = seek_forward_branch_lookups_contiguous(100_000, 512)

    return {
        "sensor_10k_full_blocks": sensor_blocks,
        "sensor_10k_mem_used_before_after_bytes": [sensor_base, sensor_post],
        "sensor_10k_bpk_before_after": [sensor_base / 10_000, sensor_post / 10_000],
        "m5_prefix50_10m_full_blocks": m5_blocks,
        "m5_prefix50_10m_mem_used_before_after_bytes": [m5_base, m5_post],
        "m5_prefix50_10m_ratio_vs_set64_before_after": [
            round(m5_base / m5_set64, 4),
            round(m5_post / m5_set64, 4),
        ],
        "cursor32_100k_stride16_branch_lookups_root_vs_ancestor": [
            shallow_root,
            shallow_anc,
        ],
        "cursor32_100k_stride512_branch_lookups_root_vs_ancestor": [
            medium_root,
            medium_anc,
        ],
    }


class FullExpanse32BoundsTests(unittest.TestCase):
    def test_sensor_timestamps_10k_exact_bytes(self) -> None:
        # 1_700_000_000 == 0x6553_F100 (already 256-aligned!):
        # 10,000 = 39 * 256 + 16 -> 39 full 256-key blocks + 16-key tail.
        self.assertEqual(1_700_000_000 % 256, 0)
        blocks = count_full_level1_blocks_contiguous(1_700_000_000, 10_000)
        self.assertEqual(blocks, 39)
        self.assertEqual(full_expanse32_bytes_saved(blocks), 2_496)
        # Published `visualizer_data.json` baseline: 3,152 B -> 656 B (0.0656 B/key).
        self.assertEqual(
            post_full_expanse32_mem_used(3_152, 1_700_000_000, 10_000),
            656,
        )

    def test_unaligned_contiguous_range_block_counting(self) -> None:
        # [1, 512): [1..255] is partial (255), [256..511] is 1 full block.
        self.assertEqual(count_full_level1_blocks_contiguous(1, 511), 1)
        # [1, 511): [256..510] has only 255 keys -> 0 full blocks.
        self.assertEqual(count_full_level1_blocks_contiguous(1, 510), 0)

    def test_search_m5_prefix50_exact_byte_identity(self) -> None:
        # 5,000,000 = 19,531 * 256 + 64 -> 19,531 full blocks + 1 partial 64-key bitmap leaf.
        blocks = count_full_level1_blocks_contiguous(0, 5_000_000)
        self.assertEqual(blocks, 19_531)
        # Verify the exact pre-change byte decomposition on `main`:
        # 19,532 LeafBitmap1_32 (64 B) + 76 BranchU32 (2,080 B) + L2/L3 BranchB32 (1,472 B)
        self.assertEqual(
            (blocks + 1) * LEAF_BITMAP1_32_BYTES + 76 * BRANCH_U32_BYTES + 1_472,
            1_409_600,
        )
        post = post_full_expanse32_mem_used(1_409_600, 0, 5_000_000)
        self.assertEqual(post, 159_616)
        self.assertLess(post, 323_968)

    def test_seek_forward_shallow_stride_eliminates_93pct_branch_lookups(self) -> None:
        # Stride 16 crosses a 256-key leaf boundary only once every 16 seeks!
        root, anc = seek_forward_branch_lookups_contiguous(4_096, 16)
        # 255 seeks total: 255 * 3 = 765 root lookups; only 15 cross a 256-boundary (all within 65,536 -> 1 hop each).
        self.assertEqual(root, 765)
        self.assertEqual(anc, 15)

    def test_seek_forward_medium_stride_climbs_only_needed_levels(self) -> None:
        # Stride 256 over 65,536 + 256 keys (256 seeks):
        # First 255 seeks stay within byte 2 (0..65,535) -> 1 hop each (255);
        # 256th seek crosses 65,535 -> 65,536 (byte 2 changes) -> 2 hops; total = 257 vs 256*3 = 768.
        root, anc = seek_forward_branch_lookups_contiguous(65_792, 256)
        self.assertEqual(root, 768)
        self.assertEqual(anc, 257)

    def test_invalid_inputs_raise_value_error(self) -> None:
        with self.assertRaises(ValueError):
            count_full_level1_blocks_contiguous(-1, 10)
        with self.assertRaises(ValueError):
            count_full_level1_blocks_contiguous(0, (1 << 32) + 1)
        with self.assertRaises(ValueError):
            full_expanse32_bytes_saved(-1)
        with self.assertRaises(ValueError):
            post_full_expanse32_mem_used(100, 0, 512)
        with self.assertRaises(ValueError):
            seek_forward_branch_lookups_contiguous(0, 16)
        with self.assertRaises(ValueError):
            seek_forward_branch_lookups_contiguous(1000, 0)


if __name__ == "__main__":
    if "--self-test" in sys.argv:
        sys.argv.remove("--self-test")
        unittest.main()
    else:
        print(json.dumps(predictions(), indent=2))
