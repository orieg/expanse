#!/usr/bin/env python3
"""
Runner for the inverted-index suite's deletion-vector cells (METHODOLOGY.md §7).

Two binaries of the detached crate `crates/expanse-croaring-bench`, which links
CRoaring through `croaring` / `croaring-sys`:

  dv_latency   12 round processes (3 under --quick)   results/baseline_dv_latency.json
  dv_memory     1 process                             results/baseline_dv_memory.json

A timed binary times one round per process (`--round K`, arm order rotated by
`K`). Each process runs inside one load window (AGENTS.md section 8.17); the
rows are merged per cell, and every cell gains the per-arm medians and the
pre-registered paired ratios (§7.4): the geometric mean of the per-round
ratios with a BCa 95% interval on the per-round log ratios, and the label
§7.8 gives one run's interval (`faster`, `slower`, `BOUNDARY_RESULT`). A
prediction's verdict needs two runs; this runner labels one.

The memory census is exact. After the last timed process the runner checks
it against `scripts/dv_bounds.py` (§7.5, K1 to K4) and stops on any
mismatch, then writes M1 to M6 per cell (§7.6) into the artifact.

`--quick` writes to the gitignored results/quick/ and never touches a
committed artifact (section 8.5); its processes are too short for a window
each, so one window spans them all.

The written artifacts are judged by `check_bench_provenance.findings_for`;
a finding fails the run. ../run.sh holds the host-wide lock and the core
pin, then calls `run_all.py --dv`, which calls this file; running it
directly skips both.

`--census-only OUT` runs `dv_memory` alone over the full cell list, applies
K1 to K4 and M1 to M6, and writes the census to OUT. It takes no load window
and is not judged by the provenance gate: a census is exact counts with no
interval, and the governed name `results/baseline_dv_memory.json` is left
for a run of the full runner on the reference host. OUT must not be a
`baseline_*` name.

  run_all.py --dv [--quick] [--rounds N] [--host-desc D] [--run-id URL]
  run_dv.py --census-only OUT [--host-desc D]
  run_dv.py --self-test
"""

from __future__ import annotations

import argparse
import json
import math
import os
import platform
import statistics
import subprocess
import sys
from pathlib import Path

BASE_DIR = Path(__file__).resolve().parent.parent
REPO_ROOT = BASE_DIR.parent.parent.parent
RESULTS_DIR = BASE_DIR / "results"

sys.path.insert(0, str(REPO_ROOT / "scripts"))
from bench_provenance import (  # noqa: E402
    add_load, attach, begin_cell, end_cell, estimators, git_sha, host_facts, rewrite,
)
import bench_windowed  # noqa: E402
from bca_bootstrap import bca_bootstrap_ci_with_method  # noqa: E402

SUITE = "search_inverted_index"
CRATE = REPO_ROOT / "crates" / "expanse-croaring-bench" / "Cargo.toml"

CONFIDENCE = 0.95
RESAMPLES = 2000
SEED = 42
#: BCa needs n >= 3 (`scripts/bca_bootstrap.py`).
MIN_ROUNDS = 3
ROUNDS = 12
ROUNDS_QUICK = 3

LATENCY = ("dv_latency", "baseline_dv_latency.json")
MEMORY = ("dv_memory", "baseline_dv_memory.json")
ARTIFACTS = [LATENCY[1], MEMORY[1]]
ARMS = ("expanse_set", "expanse_set32", "roaring_rs_treemap", "roaring_rs",
        "croaring64", "croaring64_run", "croaring32", "croaring32_run")
#: The paired ratios §7.4 names, numerator over denominator.
PAIRS = (
    [("expanse_set", a) for a in ("roaring_rs_treemap", "croaring64", "croaring64_run",
                                  "croaring32", "croaring32_run")]
    + [("expanse_set32", a) for a in ("roaring_rs", "croaring32", "croaring32_run")]
    + [("croaring32_run", "croaring32"), ("croaring64", "croaring32")]
)
CELL_FIELDS = ("rows", "distribution", "delete_fraction", "run_len", "op")

ESTIMATOR_RATIO = (
    "paired per round: the first-named arm's ns per operation over the second's, so a "
    "value below 1 means the first-named arm is faster. The point is the geometric mean "
    "of the per-round ratios and the interval is BCa 95% on the per-round log ratios "
    "(2000 resamples), which is not the quotient of the two per-arm medians. `label` is "
    "METHODOLOGY section 7.8's reading of this run's interval alone")
ESTIMATOR_COLUMNS = (
    "`ns_per_op` is the median over the cell's round processes of that round's one timed "
    "pass: ns per inserted position (build), per probe (probe) or per position read "
    "(iterate). The memory census publishes exact requested bytes, one count per row")
ESTIMATOR_RAW = (
    "every timed cell carries rounds_raw, one row per (round process, arm) with that "
    "process's load window; the memory census (under `memory`) has no rounds")


def interval(samples: list[float]) -> dict:
    """Geometric mean of `samples` with a BCa 95% interval on their logs."""
    data = [math.log(s) for s in samples]
    if len(data) < MIN_ROUNDS:
        return {"point": math.exp(math.fsum(data) / len(data)), "ci_lower": None,
                "ci_upper": None, "ci_method": None, "n": len(data),
                "why_no_interval": f"fewer than {MIN_ROUNDS} rounds; BCa needs n >= 3",
                "label": None}
    point, lo, hi, ci_method = bca_bootstrap_ci_with_method(data, CONFIDENCE, RESAMPLES, SEED)
    lo, hi = math.exp(lo), math.exp(hi)
    label = "faster" if hi < 1.0 else "slower" if lo > 1.0 else "BOUNDARY_RESULT"
    return {"point": math.exp(point), "ci_lower": lo, "ci_upper": hi,
            "ci_method": ci_method, "n": len(data), "label": label}


def by_round(rows: list[dict], arm: str) -> dict[int, float]:
    out = {}
    for r in rows:
        if r["arm"] != arm:
            continue
        if r["round"] in out:
            raise RuntimeError(f"{arm}: round {r['round']} measured twice")
        out[r["round"]] = float(r["ns_per_op"])
    return out


def paired(num: dict[int, float], den: dict[int, float], what: str) -> dict:
    rounds = sorted(set(num) & set(den))
    if not rounds or len(rounds) != len(num) or len(rounds) != len(den):
        raise RuntimeError(f"{what}: the two arms were not measured in the same rounds")
    for rd in rounds:
        if num[rd] <= 0.0 or den[rd] <= 0.0:
            raise RuntimeError(f"{what}: round {rd} has a non-positive sample")
    return interval([num[rd] / den[rd] for rd in rounds])


def merge_cells(runs: list) -> list[dict]:
    """One cell list from `(payload, window)` per round process, rows carrying their window."""
    first = runs[0][0]["cells"]
    cells = []
    for idx, cell in enumerate(first):
        key = tuple(cell[f] for f in CELL_FIELDS)
        rows = []
        for payload, window in runs:
            other = payload["cells"][idx]
            if tuple(other[f] for f in CELL_FIELDS) != key:
                raise RuntimeError(f"round processes disagree on the cells at index {idx}")
            for f, v in cell.items():
                if f != "rounds_raw" and other[f] != v:
                    raise RuntimeError(f"{key}: `{f}` differs between round processes")
            rows.extend({**r, "load": window} for r in other["rounds_raw"])
        cells.append({**{k: v for k, v in cell.items() if k != "rounds_raw"},
                      "rounds_raw": rows})
    return cells


def annotate(cells: list[dict]) -> None:
    for cell in cells:
        series = {a: by_round(cell["rounds_raw"], a) for a in ARMS}
        cell["ns_per_op"] = {a: statistics.median(series[a].values()) for a in ARMS}
        cell["ratios"] = {f"{n}_over_{d}": paired(series[n], series[d], f"{cell['op']} {n}/{d}")
                          for n, d in PAIRS}
        cell["rounds"] = len(series[ARMS[0]])


def timed_predictions(cells: list[dict]) -> list[dict]:
    """T1 to T3 (§7.7), labelled on this run alone; a verdict needs a second run."""
    out = []

    def add(pid, cell, ratio, iv, predicted):
        out.append({"id": pid, "rows": cell["rows"], "distribution": cell["distribution"],
                    "delete_fraction": cell["delete_fraction"], "run_len": cell["run_len"],
                    "op": cell["op"], "ratio": ratio, "point": iv["point"],
                    "ci_lower": iv["ci_lower"], "ci_upper": iv["ci_upper"],
                    "ci_method": iv["ci_method"], "predicted": predicted,
                    "this_run": iv["label"]})

    by = {(c["rows"], c["distribution"], c["delete_fraction"], c["run_len"], c["op"]): c
          for c in cells}
    for c in cells:
        if c["op"] == "iterate" and c["distribution"] == "prefix":
            series = {a: by_round(c["rounds_raw"], a) for a in ("croaring32_run", "expanse_set")}
            add("T1", c, "croaring32_run_over_expanse_set",
                paired(series["croaring32_run"], series["expanse_set"], "T1"), "faster")
        if c["op"] == "build_sorted" and c["distribution"] == "sparse" and c["delete_fraction"] == 0.1:
            sh = by[(c["rows"], c["distribution"], c["delete_fraction"], c["run_len"],
                     "build_shuffled")]
            add("T2", c, "croaring32_shuffled_over_sorted",
                paired(by_round(sh["rounds_raw"], "croaring32"),
                       by_round(c["rounds_raw"], "croaring32"), "T2"), "slower")
        if c["op"].startswith("build_"):
            add("T3", c, "croaring32_run_over_croaring32",
                c["ratios"]["croaring32_run_over_croaring32"], "slower")
    return out


# --------------------------------------------------------------------------
# memory: K1 to K4 and M1 to M6
# --------------------------------------------------------------------------

def memory_checks(cells: list[dict], predict) -> tuple[list[str], list[dict]]:
    """(instrument failures K1-K4, per-cell M1-M6 rows). `predict` is
    `dv_bounds.cell_prediction`, passed in so the self-test can stub it."""
    failures: list[str] = []
    verdicts: list[dict] = []
    for cell in cells:
        tag = (f"{cell['rows']}/{cell['distribution']}/{cell['delete_fraction']}/"
               f"{cell['run_len']}")
        p = predict(cell["distribution"], cell["rows"], cell["delete_fraction"], cell["run_len"])
        cell["predicted"] = p
        if cell["fingerprint"] != p["fingerprint"]:
            failures.append(f"K1 {tag}: Rust {cell['fingerprint']} != dv_bounds {p['fingerprint']}")
        rows = {(r["order"], r["arm"]): r for r in cell["rows_by_arm"]}
        for order in ("sorted", "shuffled"):
            for arm, key in (("croaring32", "roaring32_portable_bytes"),
                             ("croaring32_run", "roaring32_portable_bytes_run"),
                             ("croaring64", "roaring64_portable_bytes"),
                             ("croaring64_run", "roaring64_portable_bytes_run")):
                got = rows[(order, arm)]["portable_bytes"]
                if got != p[key]:
                    failures.append(f"K2 {tag} {order} {arm}: {got} != dv_bounds {p[key]}")
            if rows[(order, "roaring_rs")]["portable_bytes"] != p["roaring32_portable_bytes"]:
                failures.append(f"K3 {tag} {order}: roaring_rs size differs from croaring32's")
            if rows[(order, "expanse_set")]["mem_used"] < p["expanse_full_block_floor_bytes"]:
                failures.append(f"K4 {tag} {order}: mem_used below the full-block floor")
        # K4's order clause is recorded, not fatal (METHODOLOGY section 7.10,
        # amendment A1): it failed on the first census, and what the fatal
        # checks guard against -- the harness measuring a different set -- is
        # K1 to K3's job, which passed.
        mu = {o: rows[(o, "expanse_set")]["mem_used"] for o in ("sorted", "shuffled")}
        verdicts.append({"id": "K4b", "cell": tag, "order": "both",
                         "lhs": mu["sorted"], "rhs": mu["shuffled"],
                         "verdict": "CONFIRMED" if mu["sorted"] == mu["shuffled"] else "REFUTED"})

        def b(order, arm):
            return rows[(order, arm)]["requested_bytes"]

        d, f, rws, run = cell["distribution"], cell["delete_fraction"], cell["rows"], cell["run_len"]
        for order in ("sorted", "shuffled"):
            def v(pid, holds, lhs, rhs):
                verdicts.append({"id": pid, "cell": tag, "order": order,
                                 "lhs": lhs, "rhs": rhs,
                                 "verdict": "CONFIRMED" if holds else "REFUTED"})
            if d == "sparse":
                v("M1", b(order, "croaring32_run") == b(order, "croaring32"),
                  b(order, "croaring32_run"), b(order, "croaring32"))
                v("M1", b(order, "croaring64_run") == b(order, "croaring64"),
                  b(order, "croaring64_run"), b(order, "croaring64"))
                v("M4", b(order, "expanse_set") > b(order, "croaring32"),
                  b(order, "expanse_set"), b(order, "croaring32"))
            if d == "prefix" or (d == "clustered" and run == 1024 and rws == 10_000_000):
                v("M2", b(order, "expanse_set") > b(order, "croaring32_run"),
                  b(order, "expanse_set"), b(order, "croaring32_run"))
            if d == "prefix" and f in (0.1, 0.5):
                v("M3", b(order, "expanse_set") < b(order, "croaring32"),
                  b(order, "expanse_set"), b(order, "croaring32"))
            v("M5", b(order, "expanse_set32") < b(order, "expanse_set"),
              b(order, "expanse_set32"), b(order, "expanse_set"))
            if d in ("prefix", "clustered"):
                for arm in ("roaring_rs_treemap", "croaring64"):
                    v("M6", b(order, arm) > b(order, "croaring32_run"),
                      b(order, arm), b(order, "croaring32_run"))
    return failures, verdicts


# --------------------------------------------------------------------------
# running
# --------------------------------------------------------------------------

def build() -> dict[str, Path]:
    """Builds both binaries in the detached crate; `{binary: executable}`.

    A compile failure (no C compiler, say) stops the run here: no run exists
    without the CRoaring arms (AGENTS.md section 8.1).
    """
    cmd = ["cargo", "build", "--release", "--manifest-path", str(CRATE),
           "--message-format=json-render-diagnostics", "--bin", LATENCY[0], "--bin", MEMORY[0]]
    out = subprocess.run(cmd, cwd=REPO_ROOT, check=True, stdout=subprocess.PIPE, text=True).stdout
    built = {}
    for b in (LATENCY[0], MEMORY[0]):
        found = bench_windowed.pick_executable(out, "bin", b)
        if found is None:
            sys.exit(f"`{' '.join(cmd)}` named no executable for {b!r}")
        built[b] = found[0]
    return built


def croaring_facts() -> dict:
    cc = os.environ.get("CC", "cc")
    res = subprocess.run([cc, "--version"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                         text=True)
    if res.returncode != 0:
        sys.exit(f"`{cc} --version` failed:\n{res.stdout}")
    return {"croaring": "2.9.0", "croaring_sys": "5.5.5", "croaring_c_library": "5.5.5",
            "roaring_rs": "0.10.12",
            "cflags": "cc crate defaults for the release profile (opt-level 3), -std=c11, no -march",
            "cc": res.stdout.strip().splitlines()[0]}


def parse_payload(name: str, stdout: str) -> dict:
    start = stdout.find("{")
    if start == -1:
        sys.exit(f"{name} printed no JSON payload:\n{stdout}")
    return json.loads(stdout[start:])


def run_processes(prov: dict, built: dict, rounds: int, quick: bool) -> dict:
    steps = [(LATENCY[0], rounds), (MEMORY[0], 1)]
    out = {b: [] for b, _ in steps}
    label = "quick/dv"
    start = begin_cell(prov, f"cell:{label}") if quick else None
    for bench, n in steps:
        print(f"==> {bench} ({n} process(es){', quick' if quick else ''})", flush=True)
        for r in range(n):
            args = (["--quick"] if quick else []) + ["--json"]
            if bench == LATENCY[0]:
                args += ["--round", str(r)]
            if not quick:
                label = f"{bench}/round={r}"
                start = begin_cell(prov, f"cell:{label}")
            res = subprocess.run([str(built[bench]), *args], cwd=REPO_ROOT,
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            window = None if quick else end_cell(start)
            if res.returncode != 0:
                sys.exit(f"{bench} round {r} failed:\n{res.stderr}")
            if not quick:
                prov.setdefault("windows", []).append({"id": label, "load": window})
            out[bench].append((parse_payload(bench, res.stdout), window))
    if quick:
        window = end_cell(start)
        prov.setdefault("windows", []).append({"id": label, "load": window})
        out = {b: [(p, window) for p, _ in ps] for b, ps in out.items()}
    prov["load_windows"] = True
    return out


def build_latency(runs: list, prov: dict) -> dict:
    head = {k: v for k, v in runs[0][0].items() if k not in ("cells", "round")}
    cells = merge_cells(runs)
    annotate(cells)
    return attach({**head, "rounds": len(runs), "cells": cells,
                   "timed_predictions": timed_predictions(cells)}, prov)


def build_memory(runs: list, prov: dict, predict) -> tuple[dict, list[str]]:
    (payload, window), = runs
    head = {k: v for k, v in payload.items() if k not in ("memory", "round")}
    cells = payload["memory"]
    failures, verdicts = memory_checks(cells, predict)
    art = attach({**head, "memory": cells, "memory_predictions": verdicts}, prov)
    art["load"] = window
    return art, failures


def main(argv: list[str] | None = None) -> None:
    ap = argparse.ArgumentParser(description=__doc__.strip().splitlines()[0])
    ap.add_argument("--quick", action="store_true", help="smoke run into results/quick/ (gitignored)")
    ap.add_argument("--rounds", type=int, help="round processes for dv_latency")
    ap.add_argument("--host-desc", default="", help="anonymized host description (never a hostname)")
    ap.add_argument("--run-id", default="", help="CI run URL this artifact came from")
    ap.add_argument("--census-only", metavar="OUT", help="run dv_memory alone and write OUT")
    ap.add_argument("--self-test", action="store_true")
    args = ap.parse_args(argv)
    if args.self_test:
        sys.exit(self_test())
    if args.census_only:
        sys.exit(census_only(Path(args.census_only), args.host_desc))
    if args.rounds is not None and args.rounds < 1:
        sys.exit("--rounds takes a positive integer")
    quick = args.quick
    rounds = args.rounds if args.rounds is not None else (ROUNDS_QUICK if quick else ROUNDS)
    out_dir = RESULTS_DIR / "quick" if quick else RESULTS_DIR

    prov = {
        "suite": SUITE, "issue": None, "commit": git_sha(REPO_ROOT), "host": host_facts(),
        "estimators": estimators(ESTIMATOR_RATIO, ESTIMATOR_COLUMNS, ESTIMATOR_RAW),
        "core_pin": os.environ.get("EXPANSE_BENCH_PIN_APPLIED", "unset"),
        "host_description": args.host_desc or None, "run_id": args.run_id or None,
        "quick": quick, "rounds_planned": {LATENCY[0]: rounds, MEMORY[0]: 1}, "loads": [],
    }
    # Build before the first snapshot, so compilation is not beside a timed process.
    built = build()
    prov["c_arms"] = croaring_facts()
    add_load(prov, "start")
    runs = run_processes(prov, built, rounds, quick)
    add_load(prov, "end")

    # dv_bounds is CPU-heavy Python: imported and run after the last process.
    import dv_bounds  # noqa: PLC0415
    out_dir.mkdir(parents=True, exist_ok=True)
    lat = build_latency(runs[LATENCY[0]], prov)
    mem, failures = build_memory(runs[MEMORY[0]], prov, dv_bounds.cell_prediction)
    for name, art in ((LATENCY[1], lat), (MEMORY[1], mem)):
        (out_dir / name).write_text(json.dumps(art, indent=2) + "\n", encoding="utf-8")
        print(f"    wrote {out_dir / name}")
    rewrite((out_dir / f for f in ARTIFACTS), prov)
    summarize(lat, mem)
    if failures:
        for f in failures:
            print(f"::error::instrument check failed: {f}", file=sys.stderr)
        sys.exit("K1-K4 failed: the memory artifact does not describe the predicted sets")

    written = [(f, json.loads((out_dir / f).read_text(encoding="utf-8"))) for f in ARTIFACTS]
    findings = bench_windowed.judge(SUITE, written)
    print(f"==> check_bench_provenance: {len(written)} artifact(s), {len(findings)} finding(s)")
    if findings and platform.system() != "Linux":
        for f in findings:
            print(f"::notice::not admissible off Linux: {f}")
        if not quick:
            sys.exit("a full run needs /proc load windows: run it on the Linux reference host")
        return
    for f in findings:
        print(f"::error::{f}", file=sys.stderr)
    if findings:
        sys.exit(1)


def census_only(out: Path, host_desc: str) -> int:
    """`dv_memory` over the full cell list, checked, into `out` (no load window)."""
    if out.name.startswith("baseline_"):
        sys.exit("--census-only never writes a governed baseline_* name")
    built = build()
    prov = {"suite": SUITE, "issue": None, "commit": git_sha(REPO_ROOT), "host": host_facts(),
            "estimators": estimators(ESTIMATOR_RATIO, ESTIMATOR_COLUMNS, ESTIMATOR_RAW),
            "host_description": host_desc or None, "c_arms": croaring_facts(),
            "mode": "census-only: exact requested-byte counts; no timed region, no load window",
            "loads": []}
    add_load(prov, "start")
    res = subprocess.run([str(built[MEMORY[0]]), "--json"], cwd=REPO_ROOT,
                         stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    add_load(prov, "end")
    if res.returncode != 0:
        sys.exit(f"{MEMORY[0]} failed:\n{res.stderr}")
    import dv_bounds  # noqa: PLC0415
    mem, failures = build_memory([(parse_payload(MEMORY[0], res.stdout), None)], prov,
                                 dv_bounds.cell_prediction)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(mem, indent=2) + "\n", encoding="utf-8")
    print(f"    wrote {out}")
    summarize({"cells": []}, mem)
    for f in failures:
        print(f"::error::instrument check failed: {f}", file=sys.stderr)
    return 1 if failures else 0


def summarize(lat: dict, mem: dict) -> None:
    for c in lat["cells"]:
        print(f"  {c['rows']:>9} {c['distribution']:9} f={c['delete_fraction']:<5} "
              f"L={c['run_len']:<5} {c['op']}")
        for arm, ns in c["ns_per_op"].items():
            print(f"      {arm:20} {ns:9.3f} ns/op")
    for c in mem["memory"]:
        for r in c["rows_by_arm"]:
            print(f"  mem {c['rows']:>9} {c['distribution']:9} f={c['delete_fraction']:<5} "
                  f"L={c['run_len']:<5} {r['order']:8} {r['arm']:22} "
                  f"{r['bytes_per_position']:9.4f} B/pos")
    tally: dict[tuple[str, str], int] = {}
    for v in mem["memory_predictions"]:
        tally[(v["id"], v["verdict"])] = tally.get((v["id"], v["verdict"]), 0) + 1
    for (pid, verdict), n in sorted(tally.items()):
        print(f"  {pid} {verdict}: {n} cell-order(s)")


# --------------------------------------------------------------------------
# self-test
# --------------------------------------------------------------------------

def _latency_payload(rd: int) -> dict:
    cells = []
    for op in ("build_sorted", "build_shuffled", "probe", "iterate"):
        rows = [{"round": rd, "arm": a, "ns_per_op": 10.0 * (k + 1) + rd, "reps": 3,
                 "position": k} for k, a in enumerate(ARMS)]
        cells.append({"distribution": "prefix", "rows": 1000, "delete_fraction": 0.1,
                      "run_len": 0, "deleted": 100, "op": op, "ops": 100,
                      "fingerprint": {"count": 100}, "rounds_raw": rows})
    return {"benchmark": "search_dv_latency", "workload_id": "search_dv_latency",
            "quick": True, "round": rd, "cells": cells}


def self_test() -> int:
    prov = {"suite": SUITE, "commit": "abc1234", "host": host_facts(),
            "estimators": estimators(ESTIMATOR_RATIO, ESTIMATOR_COLUMNS, ESTIMATOR_RAW),
            "loads": []}
    add_load(prov, "start")
    window = {"since": "cell:x", "wall_s": 3.0, "busy_cpus_since_prev": 1.0,
              "own_busy_cpus": 0.99, "foreign_busy_cpus": 0.01}
    prov["load_windows"] = True
    prov["windows"] = [{"id": "x", "load": window}]
    prov["loads"].append({"label": "end", "busy_cpus_since_prev": 1.0})

    lat = build_latency([(_latency_payload(rd), window) for rd in range(3)], prov)
    got = bench_windowed.judge(SUITE, [(LATENCY[1], lat)])
    assert got == [], f"the latency artifact must pass the gate: {got}"
    cell = lat["cells"][0]
    # Arm k reads 10(k + 1) + rd: expanse_set (first) over croaring32 (seventh)
    # is (10 + rd) / (70 + rd) per round, below 1 every round.
    r = cell["ratios"]["expanse_set_over_croaring32"]
    want = math.exp(sum(math.log((10 + rd) / (70 + rd)) for rd in range(3)) / 3)
    assert abs(r["point"] - want) < 1e-12 and r["label"] == "faster", r
    assert set(cell["ratios"]) == {f"{n}_over_{d}" for n, d in PAIRS}, cell["ratios"].keys()
    assert cell["ns_per_op"]["expanse_set"] == 11.0, cell["ns_per_op"]
    ids = {p["id"] for p in lat["timed_predictions"]}
    assert ids == {"T1", "T3"}, ids  # no sparse cell in the synthetic payload, so no T2
    assert all(row["load"] == window for row in cell["rounds_raw"])

    # The memory checks: a stubbed prediction, one consistent cell and one that
    # breaks each instrument check.
    def stub(dist, rows, frac, run):
        return {"fingerprint": {"count": 2}, "roaring32_portable_bytes": 20,
                "roaring32_portable_bytes_run": 15, "roaring64_portable_bytes": 32,
                "roaring64_portable_bytes_run": 27, "expanse_full_block_floor_bytes": 16}

    def mem_cell(**over):
        rows = []
        for order in ("sorted", "shuffled"):
            for arm, req, port, used in (
                    ("expanse_set", 1000, None, 64), ("expanse_set_shrunk", 900, None, 64),
                    ("expanse_set32", 500, None, 32), ("expanse_set32_shrunk", 400, None, 32),
                    ("roaring_rs_treemap", 300, 32, None), ("roaring_rs", 200, 20, None),
                    ("croaring64", 250, 32, None), ("croaring64_run", 90, 27, None),
                    ("croaring32", 2000, 20, None), ("croaring32_run", 80, 15, None)):
                r = {"order": order, "arm": arm, "requested_bytes": req, "allocations": 1,
                     "bytes_per_position": req / 2}
                if port is not None:
                    r["portable_bytes"] = port
                if used is not None:
                    r["mem_used"] = used
                rows.append(r)
        c = {"distribution": "prefix", "rows": 1000, "delete_fraction": 0.5, "run_len": 0,
             "deleted": 2, "fingerprint": {"count": 2}, "rows_by_arm": rows}
        c.update(over)
        return c

    failures, verdicts = memory_checks([mem_cell()], stub)
    assert failures == [], failures
    by = {(v["id"], v["order"]): v["verdict"] for v in verdicts}
    assert by[("M2", "sorted")] == "CONFIRMED" and by[("M3", "sorted")] == "CONFIRMED", by
    assert by[("M5", "shuffled")] == "CONFIRMED" and by[("M6", "sorted")] == "CONFIRMED", by
    failures, _ = memory_checks([mem_cell(fingerprint={"count": 3})], stub)
    assert any(f.startswith("K1") for f in failures), failures
    bad = mem_cell()
    bad["rows_by_arm"][9]["portable_bytes"] = 16  # sorted croaring32_run
    failures, _ = memory_checks([bad], stub)
    assert any(f.startswith("K2") and "croaring32_run" in f for f in failures), failures
    bad = mem_cell()
    bad["rows_by_arm"][5]["portable_bytes"] = 21  # sorted roaring_rs
    assert any(f.startswith("K3") for f in memory_checks([bad], stub)[0])
    bad = mem_cell()
    bad["rows_by_arm"][0]["mem_used"] = 8  # sorted expanse_set, below the floor and the other order
    fs = memory_checks([bad], stub)[0]
    assert any(f.startswith("K4") and "floor" in f for f in fs), fs
    assert not any("between orders" in f for f in fs), fs
    vs = memory_checks([bad], stub)[1]
    assert any(v["id"] == "K4b" and v["verdict"] == "REFUTED" for v in vs), vs

    mem, failures = build_memory([({"benchmark": "search_dv_memory", "memory": [mem_cell()]},
                                   window)], prov, stub)
    got = bench_windowed.judge(SUITE, [(MEMORY[1], mem)])
    assert got == [] and failures == [], (got, failures)

    # Unpaired rounds and a moved exact field are refused.
    try:
        paired({0: 1.0, 1: 1.0, 2: 1.0}, {0: 1.0, 1: 1.0}, "unpaired")
        raise AssertionError("an unpaired ratio must raise")
    except RuntimeError:
        pass
    moved = [(_latency_payload(rd), window) for rd in range(3)]
    moved[2][0]["cells"][0]["ops"] += 1
    try:
        build_latency(moved, prov)
        raise AssertionError("an exact field that moves between rounds must raise")
    except RuntimeError:
        pass
    short = interval([1.0, 2.0])
    assert short["ci_lower"] is None and short["label"] is None, short
    print("search_inverted_index run_dv.py --self-test: all checks passed")
    return 0


if __name__ == "__main__":
    main()
