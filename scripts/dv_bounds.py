#!/usr/bin/env python3
"""
scripts/dv_bounds.py — deletion-vector position sets, the exact portable
Roaring size of each, and the floor a full-block trie pays for the same set
(docs/benchmarks/search_inverted_index/METHODOLOGY.md §7).

AGENTS.md §8.8 commit 1: the quantities the pre-registration reads are
computed here, in committed Python with pinned tests. No harness and no
measurement lives in this file.

What is derived:

1. The position sets. A deletion vector marks deleted rows of one data file by
   their 0-based row position (Iceberg V3 `deletion-vector-v1`,
   https://iceberg.apache.org/puffin-spec/; Velox
   `velox/connectors/hive/iceberg/DeletionVectorWriter.h:74-76`). `gen_positions`
   builds the suite's three shapes from one xorshift64 stream
   (`crates/expanse/benches/dns_common/mod.rs::XorShift`, the same three
   shifts), and `crates/expanse-croaring-bench/src/lib.rs::positions` is its
   Rust twin. The suite runner checks the two agree on every cell (count, sum
   and an xor fold), so a size predicted here is a size of the set the harness
   built. Which shape stands for what, and where each parameter comes from, is
   METHODOLOGY §7.2; nothing here argues it.

2. The exact portable Roaring size of a 32-bit set, with and without run
   containers, as CRoaring 5.5.5 computes it (the version `croaring-sys 5.5.5`
   vendors; `CRoaring/roaring.c` and `roaring.h` of that crate):
     - container type before `run_optimize`: array at cardinality <= 4096
       (`DEFAULT_MAX_SIZE`, roaring.h:2764), bitmap above;
     - serialized container bytes: array 2c (roaring.h:2899-2901), bitmap 8192
       (roaring.h:3738-3740), run 2 + 4r (roaring.h:4292-4295);
     - `run_optimize` turns an array into a run container iff the run form is
       strictly smaller, and a bitmap iff 8192 is strictly larger
       (roaring.c:10702-10760, `convert_run_optimize`);
     - header: 8 + 8n without runs; with runs 4 + ceil(n/8) + 4n, plus 4n of
       offsets when n >= 4 (`NO_OFFSET_THRESHOLD`, roaring.h:8288;
       roaring.c:22863-22876, `ra_portable_header_size_from_counts`).
   The 64-bit portable format (the Iceberg and Velox blob body) is an 8-byte
   group count and, per group of positions sharing their upper 32 bits, a
   4-byte key and that group's 32-bit bitmap (Velox
   `DeletionVectorWriter.h:97-101`, `.cpp:234-257`). Velox's writer never
   emits run containers (`kSerialCookieNoRun`, `.cpp:37`, `.h:103-104`), so
   its blob body is `roaring64_portable_bytes(groups, run=False)`.

3. Expected runs of a uniform sparse container, to say before any data
   whether `run_optimize` can change a sparse cell. A c-subset of a span of S
   positions drawn uniformly has c - E[present adjacent pairs] runs, and each
   of the S - 1 adjacent pairs is wholly present with probability
   c(c - 1) / (S(S - 1)), so E[runs] = c - c(c - 1) / S. (Linearity of
   expectation over the S - 1 pair indicators; hypergeometric inclusion
   probability, Feller vol. 1 ch. II §6.)

4. A floor on the bytes `ExpanseSet` spends on a set that covers whole
   aligned 256-position blocks. A fully populated level-1 expanse is a
   `FullExpanse` edge and has no node (docs/ARCHITECTURE.md §1, "full-expanse
   tags"; `crates/expanse/src/mutate.rs:1126`); a level >= 2 full expanse is
   never made (`crates/expanse/src/algebra_build.rs:1468`). Each such edge is
   one 16-byte `Edge` (docs/ARCHITECTURE.md §3.1) in a
   parent branch, so a set with B whole blocks costs at least 16B bytes of
   edges. Nothing is derived for partial blocks: there the engine's leaf
   forms decide, and the harness measures them (an empirical residual).

Usage:
  python3 scripts/dv_bounds.py              # run the pinned tests, then print the predictions table
  python3 scripts/dv_bounds.py --self-test  # run the pinned tests only
"""

from __future__ import annotations

import math
import sys

MASK64 = (1 << 64) - 1

# --- CRoaring 5.5.5 constants (see the module docstring for line citations) ---
CONTAINER_SPAN = 1 << 16
DEFAULT_MAX_SIZE = 4096
BITMAP_BYTES = 8192
NO_OFFSET_THRESHOLD = 4

# --- Expanse constants ---
EDGE_BYTES = 16  # 64-bit `Edge` (AGENTS.md §2.1 invariant 2)
FULL_BLOCK = 256  # a level-1 expanse: one key byte

# --- Generator streams (mirrored in crates/expanse-croaring-bench/src/lib.rs) ---
POP_SEED = 0x0D7E_1E7E_0000_0001
MISS_SEED = 0x0D7E_1E7E_0000_0002
HIT_SEED = 0x0D7E_1E7E_0000_0003
ORDER_SEED = 0x0D7E_1E7E_0000_0004
PROBE_SEED = 0x0D7E_1E7E_0000_0005

#: The suite's cells (METHODOLOGY §7.2): `(dist, delete_fraction, run_len)`;
#: `run_len` is 0 where the shape has none.
SHAPES = (
    ("sparse", 0.001, 0),
    ("sparse", 0.01, 0),
    ("sparse", 0.1, 0),
    ("clustered", 0.01, 32),
    ("clustered", 0.01, 1024),
    ("clustered", 0.1, 32),
    ("clustered", 0.1, 1024),
    ("prefix", 0.01, 0),
    ("prefix", 0.1, 0),
    ("prefix", 0.5, 0),
)
ROWS = (1_000_000, 10_000_000)
#: `--quick`: one data-file size and one cell per shape.
ROWS_QUICK = (1_000_000,)
SHAPES_QUICK = (("sparse", 0.01, 0), ("clustered", 0.01, 32), ("prefix", 0.1, 0))


class XorShift:
    """xorshift64 with shifts (13, 7, 17), `dns_common::XorShift`."""

    def __init__(self, seed: int) -> None:
        if seed == 0:
            raise ValueError("xorshift64 has no zero state")
        self.s = seed & MASK64

    def next(self) -> int:
        s = self.s
        s ^= (s << 13) & MASK64
        s ^= s >> 7
        s ^= (s << 17) & MASK64
        self.s = s
        return s

    def below(self, n: int) -> int:
        if n <= 0:
            raise ValueError("n must be positive")
        return self.next() % n


def deleted_count(rows: int, frac: float) -> int:
    """Number of deleted positions of a cell: round(rows * frac), at least 1."""
    if rows <= 0 or not 0.0 < frac < 1.0:
        raise ValueError("rows must be positive and frac in (0, 1)")
    return max(1, round(rows * frac))


def gen_positions(dist: str, rows: int, k: int, run_len: int, seed: int = POP_SEED) -> list[int]:
    """The cell's deleted positions, ascending and distinct.

    - `sparse`: draws `next() % rows` until `k` distinct positions.
    - `clustered`: draws a start `next() % (rows - run_len + 1)` and adds the
      run `[start, start + run_len)` in ascending order, skipping positions
      already present, until `k` positions; the last run is cut at `k`.
    - `prefix`: `[0, k)`.
    """
    if not 0 < k <= rows:
        raise ValueError("need 0 < k <= rows")
    if dist == "prefix":
        return list(range(k))
    rng = XorShift(seed)
    present: set[int] = set()
    if dist == "sparse":
        if k > rows // 2:
            raise ValueError("sparse rejection sampling needs k <= rows / 2")
        while len(present) < k:
            present.add(rng.below(rows))
        return sorted(present)
    if dist == "clustered":
        if not 0 < run_len <= rows:
            raise ValueError("clustered needs 0 < run_len <= rows")
        while len(present) < k:
            start = rng.below(rows - run_len + 1)
            for p in range(start, start + run_len):
                if p not in present:
                    present.add(p)
                    if len(present) == k:
                        break
        return sorted(present)
    raise ValueError(f"unknown distribution {dist!r}")


def fingerprint(positions: list[int]) -> dict:
    """What the runner compares with the Rust generator's own report."""
    x = 0
    for p in positions:
        x ^= (p * 0x9E37_79B9_7F4A_7C15) & MASK64
    return {"count": len(positions), "sum": sum(positions), "xor_fold": x}


def container_census(positions: list[int]) -> list[tuple[int, int, int]]:
    """`(key, cardinality, runs)` per 2^16 container of an ascending set.

    Keys are the upper 16 bits of a 32-bit position; a position at or above
    2^32 is refused (`group_census` splits those first).
    """
    out: list[tuple[int, int, int]] = []
    prev = -2
    for p in positions:
        if not 0 <= p < (1 << 32):
            raise ValueError("container_census takes 32-bit positions; use group_census")
        if p <= prev:
            raise ValueError("positions must be ascending and distinct")
        key = p >> 16
        if not out or out[-1][0] != key:
            out.append((key, 1, 1))
        else:
            k0, card, runs = out[-1]
            out[-1] = (k0, card + 1, runs + (0 if p == prev + 1 else 1))
        prev = p
    return out


def container_bytes(card: int, runs: int, run_optimized: bool) -> tuple[str, int]:
    """CRoaring's type and serialized bytes for one container."""
    if not 1 <= runs <= card <= CONTAINER_SPAN:
        raise ValueError("need 1 <= runs <= card <= 65536")
    if card <= DEFAULT_MAX_SIZE:
        kind, size = "array", 2 * card
    else:
        kind, size = "bitmap", BITMAP_BYTES
    if run_optimized:
        run_size = 2 + 4 * runs
        if run_size < size:  # strict, for both conversions (roaring.c:10702-10760)
            kind, size = "run", run_size
    return kind, size


def roaring32_portable_bytes(census: list[tuple[int, int, int]], run_optimized: bool) -> int:
    """Portable serialized size of one 32-bit bitmap (`roaring_bitmap_portable_size_in_bytes`)."""
    n = len(census)
    kinds = [container_bytes(c, r, run_optimized) for _, c, r in census]
    body = sum(size for _, size in kinds)
    has_run = any(kind == "run" for kind, _ in kinds)
    if has_run:
        header = 4 + (n + 7) // 8 + (4 * n if n < NO_OFFSET_THRESHOLD else 8 * n)
    else:
        header = 4 + 4 + 8 * n
    return header + body


def group_census(positions: list[int]) -> list[tuple[int, list[tuple[int, int, int]]]]:
    """`(upper 32 bits, container census of the low 32 bits)` per 64-bit group."""
    groups: list[tuple[int, list[int]]] = []
    for p in positions:
        hi = p >> 32
        if not groups or groups[-1][0] != hi:
            groups.append((hi, []))
        groups[-1][1].append(p & 0xFFFF_FFFF)
    return [(hi, container_census(lows)) for hi, lows in groups]


def roaring64_portable_bytes(positions: list[int], run_optimized: bool) -> int:
    """64-bit portable size: 8-byte group count, then per group a 4-byte key and its bitmap."""
    return 8 + sum(4 + roaring32_portable_bytes(c, run_optimized)
                   for _, c in group_census(positions))


def velox_dv_body_bytes(positions: list[int]) -> int:
    """The bitmap body Velox's `DeletionVectorWriter::serialize` emits: no run containers."""
    return roaring64_portable_bytes(positions, run_optimized=False)


def expected_runs_uniform(c: int, span: int = CONTAINER_SPAN) -> float:
    """E[runs] of a uniform c-subset of `span` positions: c - c(c - 1) / span."""
    if not 0 <= c <= span or span < 1:
        raise ValueError("need 0 <= c <= span")
    return c - c * (c - 1) / span


def run_optimize_converts_uniform(c: int, span: int = CONTAINER_SPAN) -> bool:
    """Whether `run_optimize` is expected to convert a uniform container of cardinality c."""
    if c == 0:
        return False
    kind_size = 2 * c if c <= DEFAULT_MAX_SIZE else BITMAP_BYTES
    return 2 + 4 * expected_runs_uniform(c, span) < kind_size


def expanse_full_block_floor(positions: list[int]) -> int:
    """16 bytes per whole aligned 256-position block: the `FullExpanse` edges alone."""
    blocks: dict[int, int] = {}
    for p in positions:
        blocks[p // FULL_BLOCK] = blocks.get(p // FULL_BLOCK, 0) + 1
    return EDGE_BYTES * sum(1 for n in blocks.values() if n == FULL_BLOCK)


def cell_prediction(dist: str, rows: int, frac: float, run_len: int) -> dict:
    """Everything this module predicts for one cell, for the runner and the table."""
    k = deleted_count(rows, frac)
    pos = gen_positions(dist, rows, k, run_len)
    census = container_census(pos)
    kinds = [container_bytes(c, r, True)[0] for _, c, r in census]
    return {
        "distribution": dist, "rows": rows, "delete_fraction": frac, "run_len": run_len,
        "fingerprint": fingerprint(pos),
        "containers": len(census),
        "runs": sum(r for _, _, r in census),
        "run_containers_after_optimize": kinds.count("run"),
        "roaring32_portable_bytes": roaring32_portable_bytes(census, False),
        "roaring32_portable_bytes_run": roaring32_portable_bytes(census, True),
        "roaring64_portable_bytes": roaring64_portable_bytes(pos, False),
        "roaring64_portable_bytes_run": roaring64_portable_bytes(pos, True),
        "velox_dv_body_bytes": velox_dv_body_bytes(pos),
        "expanse_full_block_floor_bytes": expanse_full_block_floor(pos),
    }


# --------------------------------------------------------------------------
# pinned tests
# --------------------------------------------------------------------------

def _check(cond: bool, what: str) -> None:
    if not cond:
        raise AssertionError(what)


def self_test() -> int:
    # xorshift64: the first draw from seed 1 is fixed by the three shifts.
    _check(XorShift(1).next() == 0x0000_0000_4082_2041, "xorshift64 first draw from seed 1")
    try:
        XorShift(0)
        raise AssertionError("seed 0 must be refused")
    except ValueError:
        pass

    # One full container as a prefix: 65,536 positions, one run.
    full = list(range(CONTAINER_SPAN))
    _check(container_census(full) == [(0, 65536, 1)], "full container census")
    _check(roaring32_portable_bytes(container_census(full), False) == 8 + 8 + 8192,
           "no-run portable size of a full container (8208)")
    # With runs: cookie 4 + run bitset 1 + 4 per container, no offsets below 4.
    _check(roaring32_portable_bytes(container_census(full), True) == 4 + 1 + 4 + 6,
           "run portable size of a full container (15)")
    _check(roaring64_portable_bytes(full, True) == 8 + 4 + 15, "64-bit wrapper adds 12")
    _check(velox_dv_body_bytes(full) == 8 + 4 + 8208, "Velox body: no-run 64-bit form")

    # Three isolated positions: one array container of 6 bytes.
    iso = [1, 3, 5]
    _check(container_census(iso) == [(0, 3, 3)], "isolated census")
    _check(roaring32_portable_bytes(container_census(iso), False) == 22, "array portable size")
    _check(roaring32_portable_bytes(container_census(iso), True) == 22,
           "run_optimize keeps an array whose run form is larger (14 < 2 + 12)")
    # Two adjacent positions: array 4 bytes, run 6 bytes: stays an array.
    _check(container_bytes(2, 1, True) == ("array", 4), "a 2-run of length 2 stays an array")
    # Four containers with runs carry offsets (8 per container).
    four = [i * CONTAINER_SPAN + j for i in range(4) for j in range(10)]
    _check(roaring32_portable_bytes(container_census(four), True) == 4 + 1 + 32 + 4 * 6,
           "offsets appear at NO_OFFSET_THRESHOLD containers")
    _check(container_census([0, 1, 2, 70000]) == [(0, 3, 1), (1, 1, 1)], "keys split at 2^16")
    try:
        container_census([2, 1])
        raise AssertionError("descending input must be refused")
    except ValueError:
        pass
    # A bitmap container converts only when 2 + 4r < 8192, i.e. r <= 2047.
    _check(container_bytes(5000, 2047, True) == ("run", 8190), "bitmap to run at 2047 runs")
    _check(container_bytes(5000, 2048, True) == ("bitmap", 8192), "bitmap kept at 2048 runs")

    # Expected runs of a uniform subset.
    _check(expected_runs_uniform(CONTAINER_SPAN) == 1.0, "a full span is one run")
    _check(expected_runs_uniform(1) == 1.0, "one position is one run")
    _check(abs(expected_runs_uniform(2) - (2 - 2 / CONTAINER_SPAN)) < 1e-15, "two positions")
    # The sparse cells' densities never convert; a 99%-full container does.
    for frac in (0.001, 0.01, 0.1):
        _check(not run_optimize_converts_uniform(round(frac * CONTAINER_SPAN)),
               f"uniform density {frac} keeps its container type")
    _check(run_optimize_converts_uniform(round(0.99 * CONTAINER_SPAN)), "99% density converts")

    # Expanse floor: one full container is 256 whole blocks, 16 bytes each.
    _check(expanse_full_block_floor(full) == 256 * 16, "full-container floor (4096)")
    _check(expanse_full_block_floor(list(range(255))) == 0, "a partial block costs no floor")

    # Generators: shapes, counts, and the values the runner's cross-check reads.
    _check(gen_positions("prefix", 100, 7, 0) == list(range(7)), "prefix")
    sp = gen_positions("sparse", 1000, 10, 0)
    _check(len(sp) == 10 and sp == sorted(set(sp)) and sp[-1] < 1000, "sparse shape")
    cl = gen_positions("clustered", 10_000, 100, 32)
    _check(len(cl) == 100 and cl == sorted(set(cl)), "clustered shape")
    _check(sum(1 for _, _, r in container_census(cl) for _ in range(r)) <= 4,
           "100 clustered positions in runs of 32 are at most 4 runs")
    _check(deleted_count(1_000_000, 0.001) == 1000, "deleted count")
    # Pinned fingerprints of the quick cells. The prefix sum is closed-form
    # (k(k - 1) / 2); the other two values were produced by this generator and
    # are pinned so that a change to it fails here and not only in the
    # runner's cross-check against `crates/expanse-croaring-bench`, whose test
    # `quick_cell_fingerprints_match_dv_bounds` pins the same three tuples.
    pins = {
        ("sparse", 0.01, 0): (10_000, 5_053_165_711, 0xC39A_81F6_84DB_8F93),
        ("clustered", 0.01, 32): (10_000, 4_692_581_550, 0x9EE5_D8B6_3A33_ED92),
        ("prefix", 0.1, 0): (100_000, 100_000 * 99_999 // 2, 0xD140_4480_332B_FAC0),
    }
    for (dist, frac, run), (count, total, fold) in pins.items():
        fp = fingerprint(gen_positions(dist, 1_000_000, deleted_count(1_000_000, frac), run))
        _check((fp["count"], fp["sum"], fp["xor_fold"]) == (count, total, fold),
               f"fingerprint of {dist}/{frac}/{run}: {fp}")
    print("dv_bounds.py --self-test: all checks passed")
    return 0


def table() -> None:
    cols = ("rows", "dist", "frac", "L", "containers", "runs", "run_cont",
            "r32", "r32_run", "velox_body", "expanse_floor")
    print(" ".join(f"{c:>12}" for c in cols))
    for rows in ROWS:
        for dist, frac, run in SHAPES:
            p = cell_prediction(dist, rows, frac, run)
            vals = (rows, dist, frac, run, p["containers"], p["runs"],
                    p["run_containers_after_optimize"], p["roaring32_portable_bytes"],
                    p["roaring32_portable_bytes_run"], p["velox_dv_body_bytes"],
                    p["expanse_full_block_floor_bytes"])
            print(" ".join(f"{v:>12}" for v in vals))


def main() -> int:
    rc = self_test()
    if "--self-test" not in sys.argv[1:]:
        table()
    return rc


if __name__ == "__main__":
    sys.exit(main())
