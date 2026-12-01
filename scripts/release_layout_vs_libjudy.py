#!/usr/bin/env python3
"""Apply a four-build vs_libjudy pre-registration to its artifacts.

Usage: python3 scripts/release_layout_vs_libjudy.py --dir DIR --out FILE [--prereg FILE]
       python3 scripts/release_layout_vs_libjudy.py --self-test
DIR holds run1-P.json ... run2-A.json, as scripts/release_layout_vs_libjudy.sh writes them.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

BUILDS = ("P", "R", "V", "A")
RUNS = ("run1", "run2")
CELLS = 12
KEEP = ("point", "ci_lower", "ci_upper", "ci_method")


def cells(doc: dict) -> dict:
    return {f"{s['dist']}/{s['pop']}/{s['metric']}": {k: s[k] for k in KEEP}
            for s in doc["series"]
            if s["arm"] == "expanse_dl" and s["metric"] in ("ins_ns", "get_ns")}


def outcome(runs: list[dict]) -> str:
    if all(r["ci_upper"] < 1 for r in runs):
        return "WIN"
    return "LOSS" if all(r["ci_lower"] > 1 for r in runs) else "BOUNDARY"


def effect(x: list[dict], p: list[dict], noise: float) -> str:
    gap = min(abs(a["point"] - b["point"]) for a, b in zip(x, p, strict=True))
    if gap > noise and all(a["ci_upper"] < b["ci_lower"] for a, b in zip(x, p, strict=True)):
        return "FASTER"
    if gap > noise and all(a["ci_lower"] > b["ci_upper"] for a, b in zip(x, p, strict=True)):
        return "SLOWER"
    return "NONE"


def analyse(d: dict) -> dict:
    """`d[build][run]` is `cells()` of one artifact."""
    keys = set(d["P"]["run1"])
    if len(keys) != CELLS or any(set(d[b][r]) != keys for b in BUILDS for r in RUNS):
        raise SystemExit(f"expected the same {CELLS} cells in every artifact")
    out = {}
    for k in sorted(keys):
        v = {b: [d[b][r][k] for r in RUNS] for b in BUILDS}
        noise = max(abs(a["point"] - p["point"]) for a, p in zip(v["A"], v["P"], strict=True))
        out[k] = {"runs": v, "noise": round(noise, 4),
                  "outcome": {b: outcome(v[b]) for b in BUILDS},
                  "layout_effect": {b: effect(v[b], v["P"], noise) for b in ("R", "V")}}
    return out


def self_test() -> int:
    def c(x):
        return {"point": x, "ci_lower": x - .005, "ci_upper": x + .005, "ci_method": "bca"}
    ks = [f"d/{i}/get_ns" for i in range(CELLS)]
    d = {b: {r: {k: c(x) for k in ks} for r in RUNS}
         for b, x in (("P", 1.2), ("A", 1.21), ("R", 0.9), ("V", 1.215))}
    r = analyse(d)[ks[0]]
    assert r["outcome"] == {"P": "LOSS", "A": "LOSS", "R": "WIN", "V": "LOSS"}, r
    assert r["layout_effect"] == {"R": "FASTER", "V": "SLOWER"}, r
    d["A"]["run2"][ks[0]] = c(1.25)
    assert analyse(d)[ks[0]]["layout_effect"]["V"] == "NONE", "an effect inside the noise counted"
    d["R"]["run2"][ks[0]] = c(1.0)
    assert analyse(d)[ks[0]]["outcome"]["R"] == "BOUNDARY"
    del d["V"]["run2"][ks[0]]
    try:
        analyse(d)
    except SystemExit:
        print("release_layout_vs_libjudy self-test: ok")
        return 0
    raise AssertionError("a missing cell was accepted")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--dir")
    ap.add_argument("--out")
    ap.add_argument("--prereg", default="results/release_layout_vs_libjudy_preregistration.yaml")
    ap.add_argument("--self-test", action="store_true")
    a = ap.parse_args()
    if a.self_test:
        return self_test()
    if not a.dir or not a.out:
        ap.error("--dir and --out are required")
    if not Path(a.prereg).is_file():
        ap.error(f"no such pre-registration: {a.prereg}")
    docs = {b: {r: json.loads((Path(a.dir) / f"{r}-{b}.json").read_text()) for r in RUNS} for b in BUILDS}
    stock = {d["provenance"].get("stock_libjudy") for x in docs.values() for d in x.values()}
    commits = {d["provenance"].get("commit") for x in docs.values() for d in x.values()}
    if len(stock) != 1 or len(commits) != 1:
        raise SystemExit(f"runs disagree: stock {stock}, commit {commits}")
    res = {"issue": 1759, "workload_id": "capi_bench_vs_libjudy",
           "preregistration": a.prereg,
           "stock_libjudy": stock.pop(), "commit": commits.pop(),
           "cells": analyse({b: {r: cells(d) for r, d in x.items()} for b, x in docs.items()})}
    for k, v in res["cells"].items():
        print(k, v["outcome"], v["layout_effect"], v["noise"],
              {b: [x["point"] for x in v["runs"][b]] for b in BUILDS})
    Path(a.out).write_text(json.dumps(res, indent=1) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
