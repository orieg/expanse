#!/usr/bin/env python3
"""scripts/iter_batched_bitmap_union_bounds.py — structural bounds for
`SetIterBatched` / `MapIterBatched` `MaybeUninit` buffer storage, out-of-line
zero-SWAR `drain_bitmap_set` (`LeafBitmap1`), buffered slice/peek cursor
methods, and composed-union (`expanse_or_count`) adoption (Refs #1871).

AGENTS.md §8.8 commit 1 and §8.19 disclosure: this spike is directly informed by
#1958 (`33b2aad59`, CI run 52707694490, job 163126546591 against merge base
`a79882785`, merged as `ac10caf54`), where wholesale replacement of
`ExpanseSet::iter()` with `ExpanseSet::iter_batched()` across all three composed
Boolean helpers passed T1 on `boolean_or/expanse_composed_or/*` (`2,653,473`
dense `-46.29%`, `2,788,053` clustered `-39.52%`, `3,090,765` sparse `-36.50%`,
`1,488,571` zipfian `-28.67%`) while failing T2 on non-`Peekable`
`expanse_composed_and/*` (`+6.01%` to `+22.65%`) and
`expanse_composed_andnot/*` (`+0.38%` to `+2.49%`).

This module quantifies three orthogonal mechanisms, each isolated by its own
ablation feature or benchmark surface:

1. Dead-store zero-initialization elimination (`[MaybeUninit<...>; N]`,
   ablation inverse `ablation-zeroinit-iter-batch`):
   `SetIterBatched::new` (`crates/expanse/src/iter_batch.rs`) previously wrote
   `keys: [0; N]` (`8 * 64 = 512 B` = `8` cache lines per set iterator;
   `1,024 B` = `16` cache lines for a union iterator pair `(ia, ib)` or for a
   single `MapIterBatched::<64>`), even though `0 <= cur <= len <= N` bounds
   every read to slots written by `RunIter::fill`. Switching to
   `[MaybeUninit<...>; N]` reduces buffer-initialization stores in `new()` to
   `0 B`.

2. Zero-SWAR per-bit branch reduction in `drain_bitmap_set`
   (`LeafCursor::BitmapSet`, ablation inverse `ablation-naive-bitmap-set`):
   Baseline `x86-64-v1` lacks hardware `POPCNT`, so `u64::count_ones()` lowers
   to a ~14-20 instruction SWAR sequence that would penalize sparse bitmap words
   (`< 10` set bits/word). Instead, `drain_bitmap_set` uses a zero-SWAR
   pigeonhole + `BSR` (`leading_zeros`) upper bound on set bits in `w != 0`:
   - Full word (`w == u64::MAX` and `avail >= 64`): fixed-trip `0..64` loop
     (`0` per-bit data-dependent branches vs `128` per-bit checks).
   - Guaranteed-fit partial word (`avail >= 64` OR `64 - leading_zeros(w) <= avail`):
     because any `u64` holds at most 64 set bits (`avail >= 64` holds at `n == 0`
     on every 64-key refill in 1 register compare!) and a non-zero word with
     highest set bit `h = 63 - leading_zeros(w)` holds at most `h + 1` set bits
     (`BSR` + `XOR`, 2 instructions on `x86-64-v1`), `while w != 0` runs with a
     single per-bit guard (`50%` fewer per-bit guards, zero `count_ones()`).
   - Boundary word (`avail < 64` and `64 - leading_zeros(w) > avail`): falls
     back to `while w != 0 && n < cap` (`2` per-bit guards on that boundary word
     only).

3. `Peekable`-free buffered union merge (`SetIterBatched::peek` + `fill_buf` +
   `consume` in `expanse_or_count` only, leaving `expanse_or_build_v1` on
   `iter()`):
   Eliminates `core::iter::Peekable`'s `Option<Option<Key>>` (`16 B` per
   iterator, `32 B` per pair) and drains remaining one-sided tail batches in
   `O(1)` per 64-key batch rather than 64 element-by-element steps.

Usage:
    python3 scripts/iter_batched_bitmap_union_bounds.py --self-test
    python3 scripts/iter_batched_bitmap_union_bounds.py
"""
from __future__ import annotations

import json
import sys
import unittest
from typing import Mapping, Sequence

DEFAULT_BATCH = 64
WORD_BYTES = 8
CACHE_LINE_BYTES = 64
PEEKABLE_OPTION_OPTION_U64_BYTES = 16
U64_MAX = (1 << 64) - 1

MAIN_COMPOSED_OR_IR: dict[str, int] = {
    "dense": 4_940_544,
    "clustered": 4_610_015,
    "sparse": 4_867_452,
    "zipfian": 2_086_821,
}

# `#1958` (`33b2aad59`, run 52707694490 job 163126546591) `Peekable<SetIterBatched>`
# counts that `U1` must strictly improve upon (`<` every cell).
PRIOR_1958_PEEKABLE_OR_IR: dict[str, int] = {
    "dense": 2_653_473,
    "clustered": 2_788_053,
    "sparse": 3_090_765,
    "zipfian": 1_488_571,
}


def zero_init_dead_store_bytes(batch_n: int = DEFAULT_BATCH, *, is_map: bool = False) -> int:
    """Dead-store zero-initialization bytes eliminated per iterator construction."""
    if batch_n <= 0:
        raise ValueError(f"batch_n must be > 0, got {batch_n}")
    arrays = 2 if is_map else 1
    return arrays * batch_n * WORD_BYTES


def leading_zeros_u64(w: int) -> int:
    """64-bit leading-zero count (`0..=64`)."""
    if w < 0 or w > U64_MAX:
        raise ValueError(f"word out of u64 range: {w}")
    return 64 if w == 0 else 64 - w.bit_length()


def alu_guaranteed_fit_u64(w: int, avail: int) -> bool:
    """Pure-ALU sufficient condition for `w.bit_count() <= avail` (`w != 0`),
    requiring zero `POPCNT`, `BSR`, or `BSF` instructions on `x86-64-v1`.

    Scope-of-validity note (AGENTS.md §8.9 / §8.22.5 empirical residual from #1961 Attempt 2):
    `RunIter::fill` enters a fresh `LeafBitmap1` via `RunIter::next()`, which
    consumes bit 0 and sets `n = 1` (`avail = 63`, `w != U64_MAX`), and strided
    bitmaps (`0x5555_5555_5555_5555` for `step_by(2)`, `0x9249_2492_4924_9249`
    for `step_by(3)`) span bit 62/63 (`64 - leading_zeros(w) >= 63 > 32`) while
    paying ~15 `x86-64-v1` `BSR`/`BSF`/`CMOVE` instructions on every `avail < 64`
    word. Partitioning the 64 bit positions into 32 adjacent pairs `(2k, 2k+1)`
    proves `(w & (w >> 1)) == 0 => popcount(w) <= 32` in 3 ALU ops:
      1. `avail >= 64`: any `u64` has `<= 64` set bits.
      2. `avail == 63 and w != U64_MAX`: any non-`U64_MAX` word has `<= 63` bits.
      3. `avail >= 32 and ((w >> 32) == 0 or (w & 0xFFFF_FFFF) == 0 or (w & (w >> 1)) == 0)`:
         all set bits lie in one 32-bit half-word, or at most 1 bit is set in
         each of the 32 disjoint pairs `(2k, 2k+1)`.
      4. `avail == 31 and (w >> 32) == 0 and (w & 1) == 0`: all set bits lie in
         positions `1..=31` (`<= 31` bits, covering `0xFFFF_FFFE` after `next()`).

    Reference: D. E. Knuth, *The Art of Computer Programming*, Vol. 4A,
    Addison-Wesley, 2011, §7.1.3 (Bitwise Tricks and Techniques, pairwise
    population bounds).
    """
    if w <= 0 or w > U64_MAX:
        raise ValueError(f"w must be in 1..=U64_MAX, got {w}")
    if avail < 0:
        raise ValueError(f"avail must be >= 0, got {avail}")
    return (
        avail >= 64
        or (avail == 63 and w != U64_MAX)
        or (
            avail >= 32
            and ((w >> 32) == 0 or (w & 0xFFFF_FFFF) == 0 or (w & (w >> 1)) == 0)
        )
        or (avail == 31 and (w >> 32) == 0 and (w & 1) == 0)
    )


def bitmap_set_per_bit_guard_checks_zero_swar(
    words: Sequence[int],
    cap: int = DEFAULT_BATCH,
) -> tuple[int, int]:
    """Counts per-bit data-dependent loop-guard checks required to drain a
    4-word (256-bit) `LeafBitmap1` across `cap`-sized refills under:
      - `naive`: `while w != 0 && n < cap` (`2` per-bit guards per set bit)
      - `zero_swar`: `w == U64_MAX && avail >= 64` -> `0` per-bit guards;
        `avail >= 64 || (64 - leading_zeros_u64(w)) <= avail` -> `1` per-bit
        guard per set bit; else boundary fallback `while w != 0 && n < cap`
        -> `2` per-bit guards for the bits drained in that boundary step.

    Reference: H. S. Warren, Jr., *Hacker's Delight*, 2nd ed., Addison-Wesley,
    2013, §5-3 (Counting Leading 0's) and §5-4 (Trailing Zeros / `x & (x - 1)`).
    """
    if len(words) != 4:
        raise ValueError(f"LeafBitmap1 has exactly 4 u64 words, got {len(words)}")
    if cap <= 0:
        raise ValueError(f"cap must be > 0, got {cap}")
    for w in words:
        if w < 0 or w > U64_MAX:
            raise ValueError(f"word out of u64 range: {w}")

    total_bits = sum(w.bit_count() for w in words)
    naive_checks = 2 * total_bits

    rem_words = list(words)
    wi = 0
    opt_checks = 0
    while wi < 4:
        n = 0
        while wi < 4 and n < cap:
            w = rem_words[wi]
            if w == 0:
                wi += 1
                continue
            avail = cap - n
            if w == U64_MAX and avail >= 64:
                rem_words[wi] = 0
                n += 64
                wi += 1
                continue
            if avail >= 64 or (64 - leading_zeros_u64(w)) <= avail:
                ones = w.bit_count()
                opt_checks += ones
                rem_words[wi] = 0
                n += ones
                wi += 1
            else:
                while w != 0 and n < cap:
                    w &= w - 1
                    n += 1
                    opt_checks += 2
                rem_words[wi] = w
                if w == 0:
                    wi += 1
        if all(x == 0 for x in rem_words[wi:]):
            break

    return (naive_checks, opt_checks)


def union_observed_deltas_pct(
    base_ir: Mapping[str, int] = MAIN_COMPOSED_OR_IR,
    cand_ir: Mapping[str, int] = PRIOR_1958_PEEKABLE_OR_IR,
) -> dict[str, float]:
    """Exact percentage delta `(cand - base) / base * 100` from `#1958`."""
    if not base_ir or set(base_ir) != set(cand_ir):
        raise ValueError("base_ir and cand_ir must have identical non-empty keys")
    out: dict[str, float] = {}
    for k, b in base_ir.items():
        c = cand_ir[k]
        if b <= 0 or c <= 0:
            raise ValueError(f"instruction counts must be > 0 for {k}: {b}, {c}")
        out[k] = ((c - b) / b) * 100.0
    return out


def predictions() -> dict[str, object]:
    set_dead = zero_init_dead_store_bytes(DEFAULT_BATCH, is_map=False)
    map_dead = zero_init_dead_store_bytes(DEFAULT_BATCH, is_map=True)
    full_naive, full_opt = bitmap_set_per_bit_guard_checks_zero_swar([U64_MAX] * 4, DEFAULT_BATCH)
    dense32_naive, dense32_opt = bitmap_set_per_bit_guard_checks_zero_swar(
        [0xFFFF_FFFF, 0, 0, 0], DEFAULT_BATCH
    )
    highbit_at_fresh_refill = bitmap_set_per_bit_guard_checks_zero_swar(
        [1 << 63 | 0xFF, 0, 0, 0], DEFAULT_BATCH
    )
    return {
        "batch_size": DEFAULT_BATCH,
        "swar_popcnt_calls_per_word": 0,
        "set_iter_zero_init_eliminated_bytes": set_dead,
        "set_iter_zero_init_eliminated_lines": set_dead // CACHE_LINE_BYTES,
        "union_pair_zero_init_eliminated_bytes": 2 * set_dead,
        "map_iter_zero_init_eliminated_bytes": map_dead,
        "peekable_wrapper_eliminated_bytes_pair": 2 * PEEKABLE_OPTION_OPTION_U64_BYTES,
        "full_256_bitmap_per_bit_guards_naive_vs_opt": [full_naive, full_opt],
        "partial_32_bitmap_per_bit_guards_naive_vs_opt": [dense32_naive, dense32_opt],
        "highbit_9key_fresh_refill_guards_naive_vs_opt": list(highbit_at_fresh_refill),
        "prior_1958_composed_or_ir_ceilings": PRIOR_1958_PEEKABLE_OR_IR,
        "prior_1958_composed_or_delta_pct": {
            k: round(v, 2) for k, v in union_observed_deltas_pct().items()
        },
    }


class TestIterBatchedBitmapUnionBounds(unittest.TestCase):
    def test_zero_init_dead_store_bytes(self) -> None:
        self.assertEqual(zero_init_dead_store_bytes(64, is_map=False), 512)
        self.assertEqual(zero_init_dead_store_bytes(64, is_map=True), 1024)

    def test_full_256_leaf_eliminates_per_bit_guards(self) -> None:
        naive, opt = bitmap_set_per_bit_guard_checks_zero_swar([U64_MAX] * 4, 64)
        self.assertEqual(naive, 512)
        self.assertEqual(opt, 0)

    def test_partial_leaf_halves_per_bit_guards_including_high_bit_on_fresh_refill(self) -> None:
        naive, opt = bitmap_set_per_bit_guard_checks_zero_swar([0xFFFF_FFFF, 0, 0, 0], 64)
        self.assertEqual(naive, 64)
        self.assertEqual(opt, 32)
        # Even when bit 63 is set (`64 - leading_zeros == 64`), `avail == 64` at
        # refill start (`n == 0`) takes the single-guard fast path with 0 SWAR.
        w_hi = (1 << 63) | 0x3F  # 7 bits set including bit 63
        naive_hi, opt_hi = bitmap_set_per_bit_guard_checks_zero_swar([w_hi, 0, 0, 0], 64)
        self.assertEqual(naive_hi, 14)
        self.assertEqual(opt_hi, 7)

    def test_bsr_upper_bound_catches_subword_fit_when_avail_below_64(self) -> None:
        # Word 0 has 32 bits (`avail` becomes 32); Word 1 sits in low 20 bits
        # (`64 - leading_zeros <= 20 <= 32`), so BOTH words take single-guard!
        w0 = 0xFFFF_FFFF
        w1 = 0x0005_5555  # 10 bits set, highest bit 18 -> 19 <= 32
        naive, opt = bitmap_set_per_bit_guard_checks_zero_swar([w0, w1, 0, 0], 64)
        self.assertEqual(naive, 84)
        self.assertEqual(opt, 42)

    def test_prior_1958_composed_or_deltas_match_ci_run_52707694490(self) -> None:
        deltas = union_observed_deltas_pct()
        self.assertAlmostEqual(deltas["dense"], -46.2919, places=3)
        self.assertAlmostEqual(deltas["clustered"], -39.5218, places=3)
        self.assertAlmostEqual(deltas["sparse"], -36.5014, places=3)
        self.assertAlmostEqual(deltas["zipfian"], -28.6680, places=3)

    def test_alu_guaranteed_fit_soundness_and_strided_coverage(self) -> None:
        # Must reject boundary counterexamples where popcount(w) == avail + 1.
        self.assertFalse(alu_guaranteed_fit_u64(U64_MAX, 63))
        self.assertTrue(alu_guaranteed_fit_u64(U64_MAX - 1, 63))
        self.assertFalse(alu_guaranteed_fit_u64(0x5555_5555_5555_5557, 32))
        self.assertTrue(alu_guaranteed_fit_u64(0x5555_5555_5555_5555, 32))
        self.assertTrue(alu_guaranteed_fit_u64(0x9249_2492_4924_9249, 32))
        self.assertTrue(alu_guaranteed_fit_u64(0xFFFF_FFFF_0000_0000, 32))
        self.assertFalse(alu_guaranteed_fit_u64(0x0000_0000_FFFF_FFFF, 31))
        self.assertTrue(alu_guaranteed_fit_u64(0x0000_0000_FFFF_FFFE, 31))
        # Exhaustive soundness check across structured edge patterns and all avail in 0..=65.
        samples = [
            1,
            U64_MAX,
            U64_MAX - 1,
            U64_MAX >> 1,
            0x0000_0000_FFFF_FFFF,
            0x0000_0000_FFFF_FFFE,
            0x0000_0001_FFFF_FFFE,
            0xFFFF_FFFF_0000_0000,
            0xFFFF_FFFF_0000_0001,
            0x5555_5555_5555_5555,
            0x5555_5555_5555_5557,
            0xAAAA_AAAA_AAAA_AAAA,
            0x9249_2492_4924_9249,
            (1 << 63) | 1,
        ]
        for w in samples:
            pop = w.bit_count()
            for avail in range(0, 66):
                if alu_guaranteed_fit_u64(w, avail):
                    self.assertLessEqual(pop, avail, f"unsound for w={w:#x}, avail={avail}")

    def test_invalid_inputs_raise(self) -> None:
        with self.assertRaises(ValueError):
            zero_init_dead_store_bytes(0)
        with self.assertRaises(ValueError):
            leading_zeros_u64(-1)
        with self.assertRaises(ValueError):
            bitmap_set_per_bit_guard_checks_zero_swar([0, 0, 0], 64)
        with self.assertRaises(ValueError):
            bitmap_set_per_bit_guard_checks_zero_swar([0, 0, 0, 0], 0)
        with self.assertRaises(ValueError):
            union_observed_deltas_pct({}, {})


def main() -> int:
    if "--self-test" in sys.argv[1:]:
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(
            TestIterBatchedBitmapUnionBounds
        )
        result = unittest.TextTestRunner(verbosity=2).run(suite)
        return 0 if result.wasSuccessful() else 1
    print(json.dumps(predictions(), indent=2, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
