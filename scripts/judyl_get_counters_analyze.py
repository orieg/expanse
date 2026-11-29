#!/usr/bin/env python3
"""#1759: attribute libexpanse's extra cycles per `JudyLGet` over stock.

Reads the `perf_counters.py --workload judyl_get` artifacts of the event sets
that `results/judyl_get_1759_preregistration.yaml` fixed before any run, and
derives exactly what that file names. Per run, cell (distribution, population,
hit rate) and arm: counts per lookup; the four level-1 top-down categories in
cycles per lookup, converted with the arm's own measured slots per cycle. Then
delta = arm - stock over the paired run indices, BCa 95%, with the construction
recorded, and the pre-registered gate at 50% hits:

    a category carries a cell iff, in EVERY run,
    ci_lower(delta category) >= 0.5 * mean(delta cycles)

Usage:
    python3 scripts/judyl_get_counters_analyze.py --out results/<name>.json \\
        --run run1:<artifact>,<artifact>,... --run run2:... --run run3:...
    python3 scripts/judyl_get_counters_analyze.py --self-test
"""

from __future__ import annotations

import argparse
import json
import random
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from bca_bootstrap import bca_bootstrap_ci_with_method  # noqa: E402
from colour_frontend_analyze import base_name, samples  # noqa: E402

ARMS = ("expanse_dl", "expanse_rlib")
MIN_RUNS = 3
GATE_FRACTION = 0.5
CATEGORIES = ("topdown-fe-bound", "topdown-bad-spec", "topdown-be-bound", "topdown-retiring")
TOPDOWN = (*CATEGORIES, "topdown-fetch-lat", "topdown-mem-bound", "topdown-br-mispredict",
           "topdown-heavy-ops")
SETS = {
    "T": ["slots", *TOPDOWN, "br_misp_retired.all_branches"],
    "M": ["mem_load_retired.l1_miss", "mem_load_retired.l2_miss", "ld_blocks.store_forward",
          "dtlb_load_misses.stlb_hit"],
    "R": ["int_misc.clear_resteer_cycles", "br_inst_retired.all_branches",
          "br_inst_retired.near_taken", "baclears.any"],
    "U": ["idq.dsb_uops", "idq.mite_uops", "idq.ms_uops", "uops_issued.any"],
}
# The cells the wall-clock harness loses, whose gate decides.
LOSING = (("sequential", 100_000), ("random", 100_000), ("clustered", 1_000_000))


def ci(values: list[float]) -> dict:
    mean, lo, hi, method = bca_bootstrap_ci_with_method(values)
    return {"mean": mean, "ci_lower": lo, "ci_upper": hi, "ci_method": method}


def which_set(doc: dict) -> str:
    req = {base_name(e) for e in doc["counters_requested"]}
    hits = [k for k, evs in SETS.items() if set(evs) <= req]
    if len(hits) != 1:
        raise SystemExit(f"artifact requests {sorted(req)}: matches sets {hits}")
    return hits[0]


def per_lookup(doc: dict, set_name: str) -> dict:
    """{(dist, pop, hit, arm): {event: [per-lookup value per run index]}}"""
    out = {}
    for c in doc["cells"]:
        ops = c["distinct_probes"] * c["passes"]
        raw = {base_name(n): samples(c, base_name(n)) for n in c["counters"]}
        d = {f"{e}[{set_name}]" if e in ("cycles", "instructions") else e: [x / ops for x in v]
             for e, v in raw.items()}
        if set_name == "T":
            conv = [y / s for y, s in zip(raw["cycles"], raw["slots"])]
            for e in TOPDOWN:
                d[e] = [x * k / ops for x, k in zip(raw[e], conv)]
        out[(doc["dist"], c["population"], c["hit_pct"], c["arm"])] = d
    return out


def analyse_run(label: str, docs: list[dict]) -> dict:
    cells: dict[tuple, dict[str, list[float]]] = {}
    seen = set()
    for doc in docs:
        if doc["workload"] != "judyl_get":
            raise SystemExit(f"{label}: workload {doc['workload']!r}")
        s = which_set(doc)
        for key, d in per_lookup(doc, s).items():
            if (s, key) in seen:
                raise SystemExit(f"{label}: set {s} cell {key} given twice")
            seen.add((s, key))
            cells.setdefault(key, {}).update(d)
    want = {s for s in SETS}
    for key in cells:
        missing = want - {s for s, k in seen if k == key}
        if missing:
            raise SystemExit(f"{label}: cell {key} misses sets {sorted(missing)}")
    stocks = {d["provenance"].get("stock_libjudy") for d in docs}
    commits = {d["provenance"].get("commit") for d in docs}
    if len(stocks) != 1 or None in stocks or len(commits) != 1:
        raise SystemExit(f"{label}: one stock build and one commit per run, got {stocks}, {commits}")
    out = {"label": label, "commit": commits.pop(), "stock_libjudy": stocks.pop(), "cells": {}}
    for (dist, pop, hit) in sorted({k[:3] for k in cells}):
        base = cells[(dist, pop, hit, "stock")]
        rec = {"per_lookup": {a: {e: sum(v) / len(v) for e, v in cells[(dist, pop, hit, a)].items()}
                              for a in ("stock", *ARMS)}, "delta": {}}
        for arm in ARMS:
            x = cells[(dist, pop, hit, arm)]
            if any(len(x[e]) != len(base[e]) for e in base):
                raise SystemExit(f"{label} {dist}/{pop}/{hit}: unequal run counts")
            rec["delta"][arm] = {e: ci([a - b for a, b in zip(x[e], base[e])]) for e in base}
        dl = rec["delta"]["expanse_dl"]
        floor = GATE_FRACTION * dl["cycles[T]"]["mean"]
        rec["gate_floor"] = floor
        rec["slower"] = dl["cycles[T]"]["ci_lower"] > 0
        rec["gate"] = {c: rec["slower"] and dl[c]["ci_lower"] >= floor for c in CATEGORIES}
        out["cells"][f"{dist}/{pop}/{hit}"] = rec
    return out


def verdict(runs: list[dict]) -> dict:
    out = {}
    for dist, pop in LOSING:
        key = f"{dist}/{pop}/50"
        if not all(r["cells"][key]["slower"] for r in runs):
            out[key] = "NOT_REPRODUCED"
            continue
        carriers = [c for c in CATEGORIES if all(r["cells"][key]["gate"][c] for r in runs)]
        out[key] = carriers[0] if len(carriers) == 1 else ("SPLIT" if not carriers else "MIXED")
    return out


def _fake_run(excess: str, slower: bool = True, commit: str = "c", stock: str = "s") -> list[dict]:
    """One run in which libexpanse's extra cycles are all in `excess`."""
    rng = random.Random(7)
    docs = []
    for dist, pop in LOSING:
        for name, evs in SETS.items():
            cells = []
            for arm in ("stock", *ARMS):
                extra = 12.0 if slower and arm != "stock" else 0.0
                per = {"cycles": 50 + extra, "instructions": 100, "slots": 6 * (50 + extra),
                       **{c: 6.0 * 10 for c in CATEGORIES}}
                per[excess] = 6 * (10 + extra)
                cells.append({"id": f"{arm}", "arm": arm, "population": pop, "hit_pct": 50,
                              "distinct_probes": 2 * pop, "passes": 1, "counters": {
                    f"cpu_core/{e}/": {"status": "ok", "min_pct_running": 100.0, "samples": [
                        per.get(e, 1.0) * 2 * pop * (1 + rng.uniform(-0.005, 0.005))
                        for _ in range(10)]} for e in ("cycles", "instructions", *evs)}})
            docs.append({"workload": "judyl_get", "dist": dist, "cells": cells,
                         "counters_requested": ["cycles", "instructions", *evs],
                         "provenance": {"commit": commit, "stock_libjudy": stock}})
    return docs


def self_test() -> int:
    for cat in CATEGORIES:
        v = verdict([analyse_run(f"r{i}", _fake_run(cat)) for i in range(3)])
        assert set(v.values()) == {cat}, (cat, v)
    # One run that does not show the loss is enough to refuse the cell.
    runs = [analyse_run("a", _fake_run(CATEGORIES[0])), analyse_run("b", _fake_run(CATEGORIES[0])),
            analyse_run("c", _fake_run(CATEGORIES[0], slower=False))]
    assert set(verdict(runs).values()) == {"NOT_REPRODUCED"}
    # Runs that disagree about the category name no carrier.
    runs[2] = analyse_run("c", _fake_run(CATEGORIES[1]))
    assert set(verdict(runs).values()) == {"SPLIT"}, verdict(runs)

    def refused(docs: list[dict]) -> bool:
        try:
            analyse_run("x", docs)
        except SystemExit:
            return True
        return False

    assert refused(_fake_run(CATEGORIES[0])[1:]), "a missing event set was accepted"
    docs = _fake_run(CATEGORIES[0])
    docs[0]["provenance"]["stock_libjudy"] = "other"
    assert refused(docs), "two stock builds in one run were accepted"
    docs = _fake_run(CATEGORIES[0])
    assert refused(docs + [docs[0]]), "a duplicated artifact was accepted"
    docs = _fake_run(CATEGORIES[0])
    docs[0]["cells"][0]["counters"]["cpu_core/slots/"]["min_pct_running"] = 80.0
    assert refused(docs), "a multiplexed counter was accepted"
    print("judyl_get_counters_analyze self-test: ok")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--out")
    ap.add_argument("--run", action="append", default=[])
    ap.add_argument("--self-test", action="store_true")
    a = ap.parse_args()
    if a.self_test:
        return self_test()
    if not a.out or len(a.run) < MIN_RUNS:
        ap.error(f"--out and at least {MIN_RUNS} --run are required")
    runs = []
    for spec in a.run:
        label, _, paths = spec.partition(":")
        runs.append(analyse_run(label, [json.loads(Path(p).read_text()) for p in paths.split(",")]))
    res = {"workload_id": "capi_bench_vs_libjudy", "issue": 1759,
           "preregistration": "results/judyl_get_1759_preregistration.yaml",
           "estimators": "BCa 95% over paired per-run deltas (arm - stock), per run; "
                         "construction in each ci_method",
           "gate": f"ci_lower(delta category) >= {GATE_FRACTION} * mean(delta cycles), every run",
           "runs": runs, "verdict": verdict(runs)}
    for r in runs:
        for key, c in r["cells"].items():
            dl = c["delta"]["expanse_dl"]
            print(r["label"], key, *(f"{e} {dl[e]['mean']:+.2f} [{dl[e]['ci_lower']:+.2f}, "
                                     f"{dl[e]['ci_upper']:+.2f}]" for e in
                                     ("cycles[T]", "instructions[T]", *CATEGORIES)))
    print("verdict:", json.dumps(res["verdict"]))
    Path(a.out).write_text(json.dumps(res, indent=1) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
