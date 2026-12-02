#!/usr/bin/env python3
"""#1759: events per `JudyLGet` by branch site, from `judyl_get_branch_sites.sh`.

A sample stands for its period; events per lookup are samples x period over
lookups. Sites are `function+offset`: perf prints load addresses, the library
is mapped at a page boundary, and each function here is shorter than a page, so
the low 12 bits fix the offset. A compare and the conditional jump it fuses
with are one branch; the sample lands on either, so `FUSED` folds the two.
Diagnostic: no gate, no interval; the three repeats are printed side by side.

Usage: python3 scripts/judyl_get_branch_sites.py <dir> --commit SHA --out FILE
       python3 scripts/judyl_get_branch_sites.py --self-test
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from collections import defaultdict
from pathlib import Path

PERIOD = {"misp": ("br_misp_retired.all_branches", 2003),
          "taken": ("br_inst_retired.near_taken", 20011),
          "fe16": ("frontend_retired.latency_ge_16", 1009)}
FUNCS = {"locate_slot_popcnt": "locate_slot", "4leaf6search": "leaf::search", "JudyLGet": "JudyLGet"}
FUSED = {"locate_slot+0xa5": "locate_slot+0xa9", "locate_slot+0x1f3": "locate_slot+0x1f7",
         "locate_slot+0x40f": "locate_slot+0x413", "locate_slot+0x2d8": "locate_slot+0x2da",
         "leaf::search+0x22f": "leaf::search+0x232", "leaf::search+0x20d": "leaf::search+0x211",
         "leaf::search+0x85c": "leaf::search+0x85f", "leaf::search+0x883": "leaf::search+0x886",
         "leaf::search+0x88c": "leaf::search+0x890"}
# What each site tests, read off the disassembly of libexpanse at the commit.
MEANING = {
    "locate_slot+0x2f": "node-form dispatch (indirect jump on the edge tag)",
    "locate_slot+0x87": "BranchL3 presence filter: digit absent",
    "locate_slot+0xa9": "BranchL3 digits[0] == digit",
    "locate_slot+0x1f7": "BranchL3 digits[1] == digit",
    "locate_slot+0xe8": "BranchU child is a BranchU",
    "locate_slot+0x152": "BranchB bitmap: digit absent",
    "locate_slot+0x2da": "edge tag is a linear leaf",
    "locate_slot+0x413": "map_keys_offset: population below 3",
    "leaf::search+0x211": "leaf population above 4 (6-byte keys)",
    "leaf::search+0x232": "leaf key 0 == key",
    "leaf::search+0x85f": "leaf key 1 == key",
    "leaf::search+0x886": "leaf key 2 == key",
    "leaf::search+0x890": "leaf population is 4",
}


def site(ip: str, sym: str, base: dict[str, int]) -> str | None:
    for needle, name in FUNCS.items():
        if needle in sym:
            s = f"{name}+0x{(int(ip, 16) - base[name]) % 4096:x}"
            return FUSED.get(s, s)
    return None


def parse_symbols(text: str) -> dict[str, int]:
    """{name: address}; where a symbol repeats, the copy `locate_slot` calls is the last."""
    out = {}
    for line in text.splitlines():
        addr, _, sym = line.split()
        for needle, name in FUNCS.items():
            if sym.endswith(needle):
                out[name] = int(addr, 16)
    return out


def cell(ips: str, echo: str, period: int, base: dict[str, int]) -> dict:
    m = re.search(r"passes=(\d+) ops=(\d+)", echo)
    if not m:
        raise SystemExit(f"no ops= echo: {echo!r}")
    lookups = int(m[1]) * int(m[2])
    out: dict = {"total": 0.0, "in_get": 0.0, "sites": defaultdict(float)}
    for line in ips.splitlines():
        n, ip, rest = line.split(None, 2)
        v = int(n) * period / lookups
        out["total"] += v
        s = site(ip, rest.split(" (")[0], base) if "libexpanse.so" in rest else None
        if s:
            out["in_get"] += v
            out["sites"][s] += v
    return out


def self_test() -> int:
    base = parse_symbols("0000000000001010 t x4leaf6search\n0000000000273170 t y4leaf6search\n"
                         "0000000000271e80 t _Rlocate_slot_popcnt\n000000000004f890 T JudyLGet\n")
    assert base["leaf::search"] == 0x273170 and base["locate_slot"] == 0x271E80
    ips = ("1500 735ea7471f25 _Rlocate_slot_popcnt (/x/libexpanse.so)\n"
           "500 735ea7471f29 _Rlocate_slot_popcnt (/x/libexpanse.so)\n"
           "7 735ea7471f29 _Rlocate_slot_popcnt (/x/bench)\n")
    c = cell(ips, "arm=expanse_dl passes=100 ops=1000", 10, base)
    assert dict(c["sites"]) == {"locate_slot+0xa9": 0.2}, c
    assert abs(c["total"] - 0.2007) < 1e-12 and abs(c["in_get"] - 0.2) < 1e-12, c
    try:
        cell(ips, "no echo", 10, base)
    except SystemExit:
        pass
    else:
        raise AssertionError("a cell with no ops echo was accepted")
    print("judyl_get_branch_sites self-test: ok")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("dir", nargs="?")
    ap.add_argument("--commit")
    ap.add_argument("--out")
    ap.add_argument("--self-test", action="store_true")
    a = ap.parse_args()
    if a.self_test:
        return self_test()
    if not (a.dir and a.commit and a.out):
        ap.error("dir, --commit and --out are required")
    d = Path(a.dir)
    base = parse_symbols((d / "symbols.txt").read_text())
    cells = {}
    for name, (event, period) in PERIOD.items():
        for dist in ("sequential", "random"):
            for hit in (50, 100, 0):
                runs = []
                for r in (1, 2, 3):
                    stem = d / f"{dist}_{hit}_{name}_{r}"
                    if re.search(r"^\s*LOST\w* events", stem.with_suffix(".hdr").read_text(), re.M):
                        raise SystemExit(f"{stem.name}: lost samples")
                    runs.append(cell(stem.with_suffix(".ips").read_text(),
                                     stem.with_suffix(".echo").read_text(), period, base))
                sites = sorted({s for x in runs for s in x["sites"]},
                               key=lambda s: -sum(x["sites"][s] for x in runs))
                cells[f"{dist}/100000/{hit}/{event}"] = {
                    "total": [x["total"] for x in runs], "in_get": [x["in_get"] for x in runs],
                    "sites": {s: {"per_lookup": [x["sites"][s] for x in runs],
                                  **({"meaning": MEANING[s]} if s in MEANING else {})}
                              for s in sites if max(x["sites"][s] for x in runs) >= 0.004}}
    doc = {"workload_id": "capi_bench_vs_libjudy", "issue": 1759, "kind": "diagnostic, no gate",
           "commit": a.commit, "host": "Intel Core i9-12900F reference host, cpu_core PMU, CPU 2",
           "arm": "expanse_dl", "passes": 100, "precise": "/ppu (user space, PEBS)",
           "periods": {e: p for e, p in PERIOD.values()},
           "loadavg": {k: (d / f"load{i}.txt").read_text().split()[:3]
                       for i, k in enumerate(("start", "end"))},
           "cells": cells}
    Path(a.out).write_text(json.dumps(doc, indent=1) + "\n")
    for k, c in cells.items():
        print(k, "in_get", " ".join(f"{x:.3f}" for x in c["in_get"]))
        for s, v in list(c["sites"].items())[:10]:
            print("   ", s, " ".join(f"{x:.3f}" for x in v["per_lookup"]), v.get("meaning", ""))
    return 0


if __name__ == "__main__":
    sys.exit(main())
