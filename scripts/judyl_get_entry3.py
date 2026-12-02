#!/usr/bin/env python3
"""Apply results/judyl_get_entry3_preregistration.yaml (#1759, rule 20).

  judyl_get_entry3.py shift IN OFFSET OUT   hot_layout.ld with every offset moved
  judyl_get_entry3.py verify SO OFFSET      JudyLGet and the walk start where it says
  judyl_get_entry3.py analyze --dir DIR --out FILE
  judyl_get_entry3.py --self-test

DIR holds block{1,2,3}/<layout>-<side>/*.json (perf_counters.py artifacts) and
wall/run{1,2}-{base,head}.json, as scripts/judyl_get_entry3.sh writes them.
"""

from __future__ import annotations

import json
import random
import re
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from bca_bootstrap import bca_bootstrap_ci_with_method  # noqa: E402
from judyl_get_counters_analyze import per_lookup, which_set  # noqa: E402
from judyl_get_head_vs_base import foreign, gets  # noqa: E402

PAGE = 4096
LAYOUTS = {"r": 0x0, "s1": 0x40, "s2": 0x800}
REPORTED = ("v",)
BLOCKS = ("block1", "block2", "block3")
RUNS = 10
TARGETS = ("random/100000/50", "clustered/1000000/50")
POWER_CELL = "sequential/100000/100"
CELLS = tuple(f"{c}/{h}" for c in ("sequential/100000", "random/100000", "clustered/1000000",
                                   "sequential/1000000", "random/1000000") for h in (0, 50, 100))
WIN, HARM, POWER = 2.0, 1.0, 3.0
MECH = (-2.1, -1.9)
MAX_FOREIGN = 1.0
OFFSET_LINE = re.compile(r"\. = ALIGN\(\. - (0x[0-9a-f]+), 4096\) \+ (0x[0-9a-f]+);")


def shift(text: str, by: int) -> str:
    """The linker script with every within-page offset X moved to (X + by) mod 4096."""
    head, body = text.split("SECTIONS", 1)

    def one(m: re.Match) -> str:
        assert m[1] == m[2], m[0]
        x = (int(m[1], 16) + by) % PAGE
        return f". = ALIGN(. - 0x{x:03x}, 4096) + 0x{x:03x};"

    out, n = OFFSET_LINE.subn(one, body)
    if n != body.count("ALIGN(. -") or n == 0:
        raise SystemExit(f"moved {n} of {body.count('ALIGN(. -')} offsets")
    return head + "SECTIONS" + out


def starts(readelf: str) -> dict[str, int]:
    out: dict[str, int] = {}
    for line in readelf.splitlines():
        f = line.split()
        if len(f) >= 8 and f[3] == "FUNC" and f[6] != "UND":
            name = f[7]
            if name == "JudyLGet":
                out["JudyLGet"] = int(f[1], 16)
            elif name.endswith("12expanse_trie3get18locate_slot_popcnt"):
                out["walk"] = int(f[1], 16)
    return out


def verify(so: str, by: int) -> None:
    got = starts(subprocess.run(["readelf", "-sW", so], check=True, capture_output=True, text=True).stdout)
    want = {"walk": (0x6c0 + by) % PAGE, "JudyLGet": (0x9c0 + by) % PAGE}
    have = {k: v % PAGE for k, v in got.items()}
    if have != want:
        raise SystemExit(f"{so}: within-page offsets {have}, expected {want}")
    print(f"{so}: JudyLGet {have['JudyLGet']:#x}, walk {have['walk']:#x}")


def ci(x: list[float]) -> dict:
    m, lo, hi, how = bca_bootstrap_ci_with_method(x)
    return {"mean": m, "ci_lower": lo, "ci_upper": hi, "ci_method": how}


def mean(x: list[float]) -> float:
    return sum(x) / len(x)


def verdict(cyc: dict, taken: dict, wall_ok: bool) -> dict:
    """`cyc[layout][side][cell]` and `taken[side][cell]`: 30 per-lookup values, in
    (block, process) order."""
    out: dict = {"cells": {}}
    for cell in CELLS:
        base = {la: mean(cyc[la]["base"][cell]) for la in LAYOUTS}
        band = 100 * (max(base.values()) - min(base.values())) / base["r"]
        rec: dict = {"band_pct": band, "base_cycles": base, "delta_pct": {}}
        for la in (*LAYOUTS, *REPORTED):
            b, h = cyc[la]["base"][cell], cyc[la]["head"][cell]
            m = mean(b)
            rec["delta_pct"][la] = ci([100 * (y - x) / m for x, y in zip(b, h, strict=True)])
        gated = [rec["delta_pct"][la] for la in LAYOUTS]
        rec["win"] = all(d["ci_upper"] < -max(WIN, band) for d in gated)
        rec["harm"] = all(d["ci_lower"] > max(HARM, band) for d in gated)
        rec["near_taken"] = mean(taken["head"][cell]) - mean(taken["base"][cell])
        out["cells"][cell] = rec
    c = out["cells"]
    out["harmed"] = [k for k in CELLS if c[k]["harm"]]
    out["mechanism"] = all(MECH[0] <= c[k]["near_taken"] <= MECH[1] for k in CELLS)
    out["cycle_win"] = all(c[k]["win"] for k in TARGETS)
    out["wall_win"] = wall_ok
    if out["harmed"]:
        out["verdict"] = "FAIL"
    elif c[POWER_CELL]["band_pct"] > POWER:
        out["verdict"] = "INCONCLUSIVE"
    elif out["cycle_win"] and out["mechanism"] and wall_ok:
        out["verdict"] = "WIN"
    else:
        out["verdict"] = "NO_HARM"
    return out


def wall(runs: list[tuple[dict, dict]]) -> dict:
    rows = [(gets(b), gets(h)) for b, h in runs]
    if len(rows) != 2 or len({d["provenance"].get("stock_libjudy") for r in runs for d in r}) != 1:
        raise SystemExit("wall clock: two runs against one stock build are required")
    tgt = [t.rsplit("/", 1)[0] for t in TARGETS]
    faster = {t: all(h[t]["ci_upper"] < b[t]["ci_lower"] for b, h in rows) for t in tgt}
    harmed = [k for k in rows[0][0] if all(h[k]["ci_lower"] > b[k]["ci_upper"] for b, h in rows)]
    keep = ("point", "ci_lower", "ci_upper", "ci_method")
    return {"ok": all(faster.values()) and not harmed, "faster": faster, "harmed": harmed,
            "runs": [{k: {"base": {x: b[k][x] for x in keep}, "head": {x: h[k][x] for x in keep}}
                      for k in b} for b, h in rows]}


def load(root: Path) -> tuple[dict, dict]:
    cyc: dict = {la: {"base": {}, "head": {}} for la in (*LAYOUTS, *REPORTED)}
    taken: dict = {"base": {}, "head": {}}
    for block in BLOCKS:
        for la in cyc:
            for side in ("base", "head"):
                seen = set()
                for p in sorted((root / block / f"{la}-{side}").glob("*.json")):
                    doc = json.loads(p.read_text())
                    if foreign(doc) > MAX_FOREIGN:
                        raise SystemExit(f"void: {p}: foreign load above {MAX_FOREIGN}")
                    s = which_set(doc)
                    for (d, n, q, arm), ev in per_lookup(doc, s).items():
                        if arm != "expanse_dl":
                            continue
                        key = f"{d}/{n}/{q}"
                        if (s, key) in seen:
                            raise SystemExit(f"{p}: set {s} cell {key} given twice")
                        seen.add((s, key))
                        if s == "T":
                            cyc[la][side].setdefault(key, []).extend(ev["cycles[T]"])
                        elif s == "R":
                            taken[side].setdefault(key, []).extend(ev["br_inst_retired.near_taken"])
                want = {("T", k) for k in CELLS} | ({("R", k) for k in CELLS} if la == "r" else set())
                if seen != want:
                    raise SystemExit(f"{block}/{la}-{side}: {len(seen)} of {len(want)} set-cells")
    sizes = {len(v) for la in cyc.values() for side in la.values() for v in side.values()}
    sizes |= {len(v) for side in taken.values() for v in side.values()}
    if sizes != {RUNS * len(BLOCKS)}:
        raise SystemExit(f"processes per cell: {sorted(sizes)}")
    return cyc, taken


def self_test() -> int:
    sc = "/* . = ALIGN(. - X, 4096) + X; */\nSECTIONS\n{\n . = ALIGN(. - 0x6c0, 4096) + 0x6c0;\n" \
         " . = ALIGN(. - 0xf40, 4096) + 0xf40;\n . = ALIGN(4096);\n}\n"
    s = shift(sc, 0x800)
    assert "ALIGN(. - 0xec0, 4096) + 0xec0" in s and "ALIGN(. - 0x740, 4096) + 0x740" in s, s
    assert shift(sc, 0) == sc and ". = ALIGN(4096);" in s
    real = (Path(__file__).resolve().parents[1] / "crates/expanse-capi/hot_layout.ld").read_text()
    assert shift(real, 0) == real and shift(shift(real, 0x40), 0xfc0) == real
    try:
        shift(sc.replace("0x6c0, 4096) + 0x6c0", "0x6C0, 4096) + 0x6C0"), 64)
        raise AssertionError("an unmatched offset line was accepted")
    except SystemExit:
        pass
    elf = "  9: 00000000000059c0 10 FUNC GLOBAL DEFAULT 12 JudyLGet\n" \
          "  8: 00000000000046c0 10 FUNC LOCAL DEFAULT 12 _RNvNtCsabc_12expanse_trie3get18locate_slot_popcnt\n" \
          "  7: 0 0 FUNC GLOBAL DEFAULT UND JudyLGet\n"
    assert {k: v % PAGE for k, v in starts(elf).items()} == {"JudyLGet": 0x9c0, "walk": 0x6c0}

    rng = random.Random(5)

    def data(change, base_shift=lambda la, c: 0.0):
        """`change(layout, cell)`: the head's change in percent."""
        out = {}
        for la in (*LAYOUTS, *REPORTED):
            out[la] = {"base": {}, "head": {}}
            for c in CELLS:
                b = [100 + base_shift(la, c) + rng.uniform(-.2, .2) for _ in range(30)]
                out[la]["base"][c] = b
                out[la]["head"][c] = [x * (1 + change(la, c) / 100) + rng.uniform(-.2, .2) for x in b]
        return out

    tk = {"base": {c: [20.0] * 30 for c in CELLS}, "head": {c: [18.0] * 30 for c in CELLS}}

    def v(change, shift_=lambda la, c: 0.0, taken=tk, w=True):
        return verdict(data(change, shift_), taken, w)["verdict"]

    good = lambda la, c: -4.0 if c in TARGETS else 0.0  # noqa: E731
    assert v(good) == "WIN"
    assert v(good, w=False) == "NO_HARM", "a wall-clock miss kept the win"
    assert v(lambda la, c: -4.0 if c == TARGETS[0] else 0.0) == "NO_HARM", "one target of two won"
    assert v(lambda la, c: -1.8 if c in TARGETS else 0.0) == "NO_HARM", "a 1.8% gain passed 2%"
    assert v(lambda la, c: good(la, c) if la != "s2" else 0.0) == "NO_HARM", "two layouts of three won"
    bad = lambda la, c: 4.0 if c == POWER_CELL else good(la, c)  # noqa: E731
    assert v(bad) == "FAIL", "harm on one cell in every layout passed"
    assert v(lambda la, c: 4.0 if c == POWER_CELL and la != "s1" else good(la, c)) == "WIN", \
        "harm in two layouts of three is not the registered harm"
    assert v(lambda la, c: 0.8 if c == POWER_CELL else good(la, c)) == "WIN", "0.8% counted as harm"
    assert v(lambda la, c: 4.0 if c == POWER_CELL and la == "v" else good(la, c)) == "WIN", \
        "the reported layout was gated"
    wide = lambda la, c: 5.0 if c == POWER_CELL and la == "s1" else 0.0  # noqa: E731
    assert v(bad, wide) == "INCONCLUSIVE", "a 5% band on the power cell merged"
    tgt_wide = lambda la, c: 5.0 if c == TARGETS[0] and la == "s2" else 0.0  # noqa: E731
    assert v(good, tgt_wide) == "NO_HARM", "a 4% gain beat a 5% band"
    half = {"base": tk["base"], "head": {**tk["head"], CELLS[0]: [19.0] * 30}}
    assert v(good, taken=half) == "NO_HARM", "the win stood without its mechanism"

    def w(rnd, clu, seq=1.2):
        return {"provenance": {}, "series": [
            {"dist": d, "pop": p, "metric": "get_ns", "arm": "expanse_dl", "point": x,
             "ci_lower": x - .003, "ci_upper": x + .003, "ci_method": "bca"}
            for d, p, x in (("random", 100_000, rnd), ("clustered", 1_000_000, clu),
                            ("sequential", 100_000, seq))]}

    assert wall([(w(1.08, 1.015), w(1.05, .99))] * 2)["ok"]
    assert not wall([(w(1.08, 1.015), w(1.05, 1.015))] * 2)["ok"], "one target cell was enough"
    assert not wall([(w(1.08, 1.015), w(1.05, .99)), (w(1.08, 1.015), w(1.08, .99))])["ok"]
    assert not wall([(w(1.08, 1.015), w(1.05, .99, 1.22))] * 2)["ok"], "harm in both runs passed"
    print("judyl_get_entry3 self-test: ok")
    return 0


def main(argv: list[str]) -> int:
    if argv == ["--self-test"]:
        return self_test()
    if argv[:1] == ["shift"] and len(argv) == 4:
        Path(argv[3]).write_text(shift(Path(argv[1]).read_text(), int(argv[2], 0)))
        return 0
    if argv[:1] == ["verify"] and len(argv) == 3:
        verify(argv[1], int(argv[2], 0))
        return 0
    if argv[:1] == ["analyze"] and len(argv) == 5 and argv[1] == "--dir" and argv[3] == "--out":
        root = Path(argv[2])
        w = wall([tuple(json.loads((root / "wall" / f"run{i}-{s}.json").read_text())
                        for s in ("base", "head")) for i in (1, 2)])
        res = {"issue": 1759, "workload_id": "capi_bench_vs_libjudy",
               "preregistration": "results/judyl_get_entry3_preregistration.yaml",
               "estimators": "BCa 95% over (block, process)-paired percent deltas; construction in each ci_method",
               **verdict(*load(root), w["ok"]), "wall_clock": w}
        for k, c in res["cells"].items():
            print(f"{k:24} band {c['band_pct']:4.1f}%", *(f"{la} {d['mean']:+.2f} [{d['ci_lower']:+.2f}, {d['ci_upper']:+.2f}]"
                                                         for la, d in c["delta_pct"].items()))
        print({k: res[k] for k in ("harmed", "mechanism", "cycle_win", "wall_win", "verdict")})
        Path(argv[4]).write_text(json.dumps(res, indent=1) + "\n")
        return 0
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
