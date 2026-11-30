#!/usr/bin/env python3
"""#1759 host stage: H1 to H4 of results/judyl_get_l3_select_preregistration.yaml,
applied to the head of results/judyl_get_x86_preregistration.yaml. Committed
before any of its data.

Counters: the `judyl_get_counters.sh` artifacts of a base and a head build, run
in adjacent pairs; delta = head - base of `expanse_dl`, paired by process index
within a pair, BCa 95%, construction recorded. Wall clock: `vs_libjudy` artifacts.

  H1  sequential/100000 at 50% and 100% hits: mean mispredicts per lookup of the
      head at least 0.2 below the base's, in every pair of runs (any base run
      against any head run).
  H2  there, the upper bound of delta cycles below 0 in every pair.
  H3  on no other cell is the lower bound of delta cycles above 0 in every pair.
  H4  the head's sequential/100000 get interval (expanse_dl over stock) lies below
      the base's in both run pairs, and no other cell's get interval lies above
      the base's in both. Run i of the head is paired with run i of the base.

Usage: python3 scripts/judyl_get_head_vs_base.py --out FILE \\
         --pair LABEL:BASE_DIR:HEAD_DIR (x3) --wall BASE.json:HEAD.json (x2)
       python3 scripts/judyl_get_head_vs_base.py --self-test
"""

from __future__ import annotations

import argparse
import json
import random
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from bca_bootstrap import bca_bootstrap_ci_with_method  # noqa: E402
from judyl_get_counters_analyze import SETS, per_lookup, which_set  # noqa: E402

TARGET = [("sequential", 100_000, 50), ("sequential", 100_000, 100)]
# results/judyl_get_loop_preregistration.yaml: another target cell, and no H1.
STUDIES = {"x86": (TARGET, "sequential/100000", True),
           "loop": ([("random", 100_000, 50)], "random/100000", False),
           # results/judyl_get_entry_preregistration.yaml: both cells, no H1.
           "entry": ([("sequential", 100_000, 50), ("random", 100_000, 50)],
                     "sequential/100000", False)}
MISP = "br_misp_retired.all_branches"
MIN_MISP_DROP = 0.2
MIN_PAIRS = 3
MAX_FOREIGN = 1.0


def foreign(doc: dict) -> float:
    """The worst foreign load recorded in an artifact, or fail."""
    worst = []

    def walk(x):
        if isinstance(x, dict):
            for k, v in x.items():
                if k.startswith("foreign_busy_cpus") and isinstance(v, (int, float)):
                    worst.append(float(v))
                walk(v)
        elif isinstance(x, list):
            for v in x:
                walk(v)

    walk(doc)
    if not worst:
        raise SystemExit("an artifact records no foreign load")
    return max(worst)


def load_run(docs: list[dict]) -> dict:
    """{(dist, pop, hit): {event: per-process values}} for expanse_dl."""
    out: dict = {}
    sets: dict = {}
    for doc in docs:
        if foreign(doc) > MAX_FOREIGN:
            raise SystemExit("void: foreign load above 1.0 core-equivalent")
        s = which_set(doc)
        for (dist, pop, hit, arm), d in per_lookup(doc, s).items():
            if arm == "expanse_dl":
                out.setdefault((dist, pop, hit), {}).update(d)
                sets.setdefault((dist, pop, hit), set()).add(s)
    for k, got in sets.items():
        if got != set(SETS):
            raise SystemExit(f"cell {k}: sets {sorted(got)}")
    return out


def ci(x: list[float]) -> dict:
    m, lo, hi, how = bca_bootstrap_ci_with_method(x)
    return {"mean": m, "ci_lower": lo, "ci_upper": hi, "ci_method": how}


def mean(x: list[float]) -> float:
    return sum(x) / len(x)


def counters(pairs: list[tuple[str, dict, dict]], study: str = "x86") -> dict:
    target, _, with_h1 = STUDIES[study]
    res: dict = {"pairs": {}}
    for label, b, h in pairs:
        if set(b) != set(h):
            raise SystemExit(f"{label}: cells differ")
        res["pairs"][label] = {
            f"{d}/{p}/{q}": {
                "base": {e: mean(v) for e, v in b[(d, p, q)].items()},
                "head": {e: mean(v) for e, v in h[(d, p, q)].items()},
                "delta": {e: ci([y - x for x, y in zip(b[(d, p, q)][e], h[(d, p, q)][e], strict=True)])
                          for e in b[(d, p, q)]},
            }
            for d, p, q in sorted(b)
        }
    h1 = all(mean(b[c][MISP]) - mean(h[c][MISP]) >= MIN_MISP_DROP
             for c in target for _, b, _ in pairs for _, _, h in pairs)
    tk = [f"{d}/{p}/{q}" for d, p, q in target]
    h2 = all(v[k]["delta"]["cycles[T]"]["ci_upper"] < 0 for v in res["pairs"].values() for k in tk)
    cells = next(iter(res["pairs"].values())).keys()
    harmed = [k for k in cells if k not in tk and all(
        v[k]["delta"]["cycles[T]"]["ci_lower"] > 0 for v in res["pairs"].values())]
    res.update(H1=h1 if with_h1 else None, H2=h2, H3=not harmed, H3_harmed=harmed)
    return res


def gets(doc: dict) -> dict:
    return {f"{s['dist']}/{s['pop']}": s for s in doc["series"]
            if s["metric"] == "get_ns" and s["arm"] == "expanse_dl"}


def wall(runs: list[tuple[dict, dict]], study: str = "x86") -> dict:
    tgt = STUDIES[study][1]
    rows = [(gets(b), gets(h)) for b, h in runs]
    if len({d["provenance"].get("stock_libjudy") for r in runs for d in r}) != 1:
        raise SystemExit("wall-clock runs name different stock builds")
    faster = all(h[tgt]["ci_upper"] < b[tgt]["ci_lower"] for b, h in rows)
    harmed = [k for k in rows[0][0] if k != tgt and all(
        h[k]["ci_lower"] > b[k]["ci_upper"] for b, h in rows)]
    keep = ("point", "ci_lower", "ci_upper", "ci_method")
    return {"H4": faster and not harmed, "target_faster": faster, "harmed": harmed,
            "runs": [{k: {"base": {x: b[k][x] for x in keep}, "head": {x: h[k][x] for x in keep}}
                      for k in b} for b, h in rows]}


def _run(misp: float, cyc: float, other: float) -> dict:
    rng = random.Random(3)
    cells = [("sequential", 100_000, q) for q in (50, 100, 0)] + [("random", 100_000, 50)]
    return {c: {MISP: [misp + rng.uniform(-.005, .005) for _ in range(10)],
                "cycles[T]": [(cyc if c in TARGET else other) + rng.uniform(-.1, .1)
                              for _ in range(10)]} for c in cells}


def self_test() -> int:
    b, good = _run(0.85, 67, 80), _run(0.55, 60, 80)
    ok = counters([(f"p{i}", b, good) for i in range(3)])
    assert ok["H1"] and ok["H2"] and ok["H3"], ok
    r = counters([("a", b, good), ("b", b, good), ("c", b, _run(0.70, 60, 80))])
    assert not r["H1"] and r["H2"], "one pair short of 0.2 passed H1"
    r = counters([("a", b, good), ("b", b, good), ("c", b, _run(0.55, 67.05, 80))])
    assert r["H1"] and not r["H2"], "one pair without a cycle gain passed H2"
    r = counters([(f"p{i}", b, _run(0.55, 60, 84)) for i in range(3)])
    assert not r["H3"] and set(r["H3_harmed"]) == {"sequential/100000/0", "random/100000/50"}, r["H3_harmed"]
    r = counters([("a", b, _run(.55, 60, 84)), ("b", b, _run(.55, 60, 84)), ("c", b, good)])
    assert r["H3"], "harm in two pairs of three is not the registered harm"

    def w(seq, rnd):
        return {"provenance": {}, "series": [
            {"dist": d, "pop": 100_000, "metric": "get_ns", "arm": "expanse_dl", "point": x,
             "ci_lower": x - .005, "ci_upper": x + .005, "ci_method": "bca"}
            for d, x in (("sequential", seq), ("random", rnd))]}

    assert wall([(w(1.22, 1.11), w(1.15, 1.11))] * 2)["H4"]
    assert not wall([(w(1.22, 1.11), w(1.15, 1.11)), (w(1.22, 1.11), w(1.215, 1.11))])["H4"]
    assert not wall([(w(1.22, 1.11), w(1.15, 1.13))] * 2)["H4"], "harm in both runs passed H4"
    # The loop study: the target is the random cell, and H1 is not asked.
    loop = [(f"p{i}", b, {**b, ("random", 100_000, 50): {
        **b[("random", 100_000, 50)],
        "cycles[T]": [x - 4 for x in b[("random", 100_000, 50)]["cycles[T]"]]}}) for i in range(3)]
    r = counters(loop, "loop")
    assert r["H1"] is None and r["H2"] and r["H3"], r
    assert not counters([(n, h, x) for n, x, h in loop], "loop")["H2"], "a slower target passed H2"
    r = counters([(n, x, {**h, ("sequential", 100_000, 50): {
        **h[("sequential", 100_000, 50)], "cycles[T]": [c + 2 for c in x[("sequential", 100_000, 50)]["cycles[T]"]]}})
        for n, x, h in loop], "loop")
    assert r["H2"] and not r["H3"], "a slower sequential cell passed the loop study's H3"
    assert wall([(w(1.22, 1.11), w(1.22, 1.07))] * 2, "loop")["H4"]
    # The entry study asks both target cells: random alone is not enough.
    assert not counters(loop, "entry")["H2"], "one of two targets passed the entry study's H2"
    both = [(n, x, {**h, ("sequential", 100_000, 50): {
        **h[("sequential", 100_000, 50)], "cycles[T]": [c - 2 for c in x[("sequential", 100_000, 50)]["cycles[T]"]]}})
        for n, x, h in loop]
    r = counters(both, "entry")
    assert r["H1"] is None and r["H2"] and r["H3"], r
    assert not wall([(w(1.22, 1.11), w(1.24, 1.07))] * 2, "loop")["H4"]

    for bad in ({}, {"x": [{"foreign_busy_cpus_since_prev": 1.2}]}):
        try:
            if foreign(bad) > MAX_FOREIGN:
                raise SystemExit("void")
        except SystemExit:
            continue
        raise AssertionError("an inadmissible load record was accepted")
    print("judyl_get_head_vs_base self-test: ok")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--out")
    ap.add_argument("--study", choices=sorted(STUDIES), default="x86")
    ap.add_argument("--pair", action="append", default=[])
    ap.add_argument("--wall", action="append", default=[])
    ap.add_argument("--self-test", action="store_true")
    a = ap.parse_args()
    if a.self_test:
        return self_test()
    if not a.out or len(a.pair) < MIN_PAIRS or len(a.wall) not in (0, 2):
        ap.error("--out, three --pair and two --wall are required (no --wall if H1 to H3 fail)")
    pairs = []
    for spec in a.pair:
        label, bd, hd = spec.split(":")
        pairs.append((label, *(load_run([json.loads(p.read_text()) for p in sorted(Path(d).glob("*.json"))])
                               for d in (bd, hd))))
    runs = [tuple(json.loads(Path(p).read_text()) for p in spec.split(":")) for spec in a.wall]
    res = {"issue": 1759, "workload_id": "capi_bench_vs_libjudy",
           "estimators": "BCa 95% over process-paired deltas (head - base) within a pair; "
                         "construction in each ci_method",
           "study": a.study, "counters": counters(pairs, a.study)}
    held = all(res["counters"][k] is not False for k in ("H1", "H2", "H3"))
    if held and not runs:
        ap.error("H1 to H3 hold, so H4 decides: two --wall are required")
    # Not run once a counter condition has failed: the merge rule needs all four.
    res["wall_clock"] = wall(runs, a.study) if runs else {"H4": None}
    res["merge"] = held and bool(res["wall_clock"]["H4"])
    for label, v in res["counters"]["pairs"].items():
        for k, c in v.items():
            cy = c["delta"]["cycles[T]"]
            print(label, k, f"cycles {cy['mean']:+.2f} [{cy['ci_lower']:+.2f}, {cy['ci_upper']:+.2f}]",
                  f"misp {c['delta'][MISP]['mean']:+.3f}")
    print({k: res["counters"][k] for k in ("H1", "H2", "H3", "H3_harmed")})
    print({k: v for k, v in res["wall_clock"].items() if k != "runs"}, "merge:", res["merge"])
    Path(a.out).write_text(json.dumps(res, indent=1) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
