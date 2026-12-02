#!/usr/bin/env python3
"""
Runner for the DNS-shaped key suite (docs/benchmarks/dns_names/).

Five harnesses (`crates/expanse/benches/dns_*.rs`), per METHODOLOGY.md:

  dns_get                     12 round processes   results/baseline_get_a2.json
  dns_predecessor             12 round processes   results/baseline_predecessor.json
  dns_closest_encloser        12 round processes   results/baseline_closest_encloser.json
  dns_predecessor_concurrent   8 round processes   results/baseline_concurrent_readers.json
  dns_memory                   1 process           results/baseline_memory.json

A timed harness times one round per process (`--round K`, arm order rotated by
`K`), because a later round in the same process reuses memory the round before
it freed. This runner starts the processes, each inside one load window
(`bench_windowed.run_bench_window`; AGENTS.md section 8.17), merges their
rows, and adds to every cell the per-arm medians and the paired per-round
ratio of the subject arm to each other arm: the geometric mean of the
per-round ratios with a BCa 95% interval on the per-round log ratios. The
concurrent artifact carries S(W) = throughput(W) / throughput(1) per round
with its interval. The memory census is exact and has no interval; after the
last timed process the runner adds to it the bounds
`scripts/dns_name_bounds.py` derives for the same names (prediction E1).

`--c-arms` runs amendment A3's four binaries instead
(`crates/expanse-dns-bench/src/bin/dns_c_*.rs`, a detached crate that links
Knot DNS's qp-trie from the `third_party/knot` submodule), and nothing else:

  dns_c_get                   12 round processes   results/baseline_c_get.json
  dns_c_predecessor           12 round processes   results/baseline_c_predecessor.json
  dns_c_closest_encloser      12 round processes   results/baseline_c_closest_encloser.json
  dns_c_memory                 1 process           results/baseline_c_memory.json

Their paired ratios are each arm over `knot_qp`.

`--c-arms --bind` runs the same four binaries built with the crate's `bind`
feature (amendment A4), which adds BIND 9's qp-trie. It first runs
`fetch_bind.sh`, which downloads a pinned BIND release and the -dev packages
its build needs and builds libisc and libdns under the crate's target
directory; nothing is installed. The artifacts are
`results/baseline_c_bind_*.json`, with every arm also paired over `bind_qp`.

`--c-arms --dns` is that build's four binaries read for amendment A5: the arm
`expanse_dns` (`ExpanseDnsMap` on wire names) paired over each twin, and the
census with the arm's row. It writes `results/baseline_c_dns_a11_*.json`
(amendment A11, which adds the census row `expanse_dns_shrunk`; A10's
`baseline_c_dns_a10_*.json` added `expanse_dns_name` on the predecessor lookup;
A5's `baseline_c_dns_*.json`, A6's `baseline_c_dns_a6_*.json`, A7's
`baseline_c_dns_a7_*.json` and A9's `baseline_c_dns_a9_*.json` are records of
the harness and of the map before it; A5's to A7's hold no census). After the last timed process the runner adds
to the census what `scripts/dns_name_bounds.py` derives for the map's trie
and for the string map on the same names (prediction J2).

`--quick` writes to the gitignored results/quick/ and never touches a
committed artifact (section 8.5). Its processes are too short for a load
window each, so one window spans them all.

The written artifacts are judged by `check_bench_provenance.findings_for`,
and a finding fails the run. Two entry points hold the host-wide benchmark
lock and the core pin before calling this file: the bare-metal workflow and
../run.sh. Running this file directly skips both.

  run_all.py [--c-arms [--bind | --dns]] [--quick] [--rounds N] [--host-desc D] [--run-id URL]
  run_all.py --self-test
"""

import argparse
import json
import math
import os
import platform
import statistics
import subprocess
import sys
import tempfile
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

SUITE = "dns_names"
ISSUE = 1800

CONFIDENCE = 0.95
RESAMPLES = 2000
SEED = 42
#: BCa needs n >= 3 (`scripts/bca_bootstrap.py`).
MIN_ROUNDS = 3

#: Round processes per timed harness (METHODOLOGY sections 3 and 5).
ROUNDS = 12
ROUNDS_CONCURRENT = 8
ROUNDS_QUICK = 3

SUBJECT = "expanse_ordered"
#: The arms each timed harness runs, subject first.
TIMED = {
    # `_a2`: the five-arm harness of METHODOLOGY amendment A2. The four-arm
    # artifacts G1 to G3 were judged on keep the name `baseline_get.json`.
    "dns_get": ("baseline_get_a2.json",
                ("expanse_ordered", "expanse_ordered_pre_encoded", "expanse_direct",
                 "btreemap", "qp_trie")),
    "dns_predecessor": ("baseline_predecessor.json",
                        ("expanse_ordered", "expanse_ordered_owned", "expanse_direct",
                         "btreemap")),
    "dns_closest_encloser": ("baseline_closest_encloser.json",
                             ("expanse_ordered", "expanse_direct", "btreemap", "qp_trie")),
}
#: Extra pairs beside subject-over-arm: the allocating predecessor against the twin.
#: On `dns_get`, the pre-encoded arm (A2) against the subject and each other arm.
PRE = "expanse_ordered_pre_encoded"
EXTRA_PAIRS = {
    "dns_predecessor": (("expanse_ordered_owned", "btreemap"),),
    "dns_get": ((PRE, SUBJECT), (PRE, "qp_trie"), (PRE, "expanse_direct"), (PRE, "btreemap")),
}
CONCURRENT = ("dns_predecessor_concurrent", "baseline_concurrent_readers.json")
CONCURRENT_ARMS = ("clone_per_reader", "sync_locked", "sync_get", "sync_reader_get")
READERS = (1, 2, 4, 8)
MEMORY = ("dns_memory", "baseline_memory.json")
ARTIFACTS = [f for f, _ in TIMED.values()] + [CONCURRENT[1], MEMORY[1]]

#: Amendment A3: the C qp-trie arm, in a detached crate of its own.
C_CRATE = REPO_ROOT / "crates" / "expanse-dns-bench" / "Cargo.toml"
KNOT_DIR = REPO_ROOT / "third_party" / "knot"
KNOT = "knot_qp"
C_TIMED = {
    "dns_c_get": ("baseline_c_get.json",
                  ("expanse_ordered", "expanse_ordered_pre_encoded", "expanse_direct",
                   "qp_trie", KNOT)),
    "dns_c_predecessor": ("baseline_c_predecessor.json",
                          ("expanse_ordered", "expanse_direct", "btreemap", KNOT)),
    "dns_c_closest_encloser": ("baseline_c_closest_encloser.json",
                               ("expanse_ordered", "expanse_direct", "qp_trie", KNOT)),
}
C_MEMORY = ("dns_c_memory", "baseline_c_memory.json")
C_ARTIFACTS = [f for f, _ in C_TIMED.values()] + [C_MEMORY[1]]
#: K0 (A3.4): the suite's own subject-over-`qp_trie` ratio, re-read in this build.
C_CONTROL = (SUBJECT, "qp_trie")
#: Amendment A4: the same binaries with the `bind` feature, and their arms.
BIND = "bind_qp"
BIND_FETCH = BASE_DIR / "scripts" / "fetch_bind.sh"
BIND_DIR = C_CRATE.parent / "target" / "bind"
BIND_ARMS = {
    "dns_c_get": (BIND, "bind_qp_keyed"),
    "dns_c_predecessor": (BIND,),
    "dns_c_closest_encloser": (BIND, "bind_qp_lookup"),
}
#: Pairs beside every non-BIND arm over `bind_qp`: the arms that skip a
#: conversion against each other, and each arm against the one-call lookup.
BIND_EXTRA_PAIRS = {
    "dns_c_get": ((PRE, "bind_qp_keyed"), ("expanse_direct", "bind_qp_keyed")),
    "dns_c_closest_encloser": tuple(
        (a, "bind_qp_lookup") for a in ("expanse_ordered", "expanse_direct", "qp_trie", KNOT)),
}
C_BIND_ARTIFACTS = [f.replace("baseline_c_", "baseline_c_bind_") for f in C_ARTIFACTS]
#: Amendment A5: `expanse_dns` in the `bind` build, and what it is paired over.
DNS = "expanse_dns"
DNS_PAIRS = {
    "dns_c_get": (BIND, KNOT, "expanse_direct", "bind_qp_keyed", "qp_trie"),
    "dns_c_predecessor": (BIND, KNOT, "expanse_direct", "btreemap"),
    "dns_c_closest_encloser": ("bind_qp_lookup", KNOT, "expanse_direct", BIND, "qp_trie"),
}
#: The mode's artifacts carry the amendment that last changed the map.
DNS_STEM = "baseline_c_dns_a11_"
#: Amendment A10: `ExpanseDnsMap::predecessor_name`, which writes the name it
#: found, beside `expanse_dns`, whose name the harness reads from its table.
DNS_NAME = "expanse_dns_name"
DNS_EXTRA_ARMS = {"dns_c_predecessor": (DNS_NAME,)}
DNS_NAME_PAIRS = (DNS, BIND, "expanse_direct")
C_DNS_ARTIFACTS = [f.replace("baseline_c_", DNS_STEM) for f in C_ARTIFACTS]
ALL_TIMED = {**TIMED, **C_TIMED}
MEMORIES = (MEMORY[0], C_MEMORY[0])


def timed_arms(bench: str, bind: bool, dns: bool = False) -> tuple:
    return (ALL_TIMED[bench][1] + (BIND_ARMS[bench] if bind else ())
            + (((DNS,) + DNS_EXTRA_ARMS.get(bench, ())) if dns else ()))

ESTIMATOR_RATIO = (
    "paired per round: the first-named arm's ns per operation over the second's, so a "
    "value below 1 means the first-named arm is faster. The point is the geometric mean "
    "of the per-round ratios and the interval is BCa 95% on the per-round log ratios "
    "(2000 resamples), which is not the quotient of the two per-arm medians. In the "
    "concurrent artifact `scaling` is throughput at W readers over throughput at 1 "
    "reader, paired per round, mean with BCa 95% on the per-round quotients, and "
    "`clone_per_reader_over_sync_locked` is a throughput ratio (above 1 = the cloned "
    "readers do more)")
ESTIMATOR_COLUMNS = (
    "`ns_per_op` and `ops_per_s` are medians over the cell's round processes of that "
    "round's one timed pass; the memory census publishes exact requested bytes, one "
    "count per cell")
ESTIMATOR_RAW = (
    "every timed cell carries rounds_raw, one row per (round process, arm) with that "
    "process's load window; the memory census (under `memory`) has no rounds")


def interval(samples: list[float], log: bool) -> dict:
    """Interval of `samples`: the mean, or with `log` the geometric mean (BCa on the logs)."""
    data = [math.log(s) for s in samples] if log else list(samples)
    back = math.exp if log else (lambda x: x)
    if len(data) < MIN_ROUNDS:
        return {"point": back(math.fsum(data) / len(data)), "ci_lower": None,
                "ci_upper": None, "ci_method": None, "n": len(data),
                "why_no_interval": f"fewer than {MIN_ROUNDS} rounds; BCa needs n >= 3"}
    point, lo, hi, ci_method = bca_bootstrap_ci_with_method(data, CONFIDENCE, RESAMPLES, SEED)
    return {"point": back(point), "ci_lower": back(lo), "ci_upper": back(hi),
            "ci_method": ci_method, "n": len(data)}


def by_round(rows: list[dict], arm: str, field: str) -> dict[int, float]:
    """`{round: value}` of `field` over `arm`'s rows; a round measured twice is refused."""
    out = {}
    for r in rows:
        if r["arm"] != arm:
            continue
        if r["round"] in out:
            raise RuntimeError(f"{arm}/{field}: round {r['round']} measured twice")
        out[r["round"]] = float(r[field])
    return out


def paired(num: dict[int, float], den: dict[int, float], what: str, log: bool) -> dict:
    """Interval of the per-round quotient `num / den` over the rounds both carry."""
    rounds = sorted(set(num) & set(den))
    if not rounds or len(rounds) != len(num) or len(rounds) != len(den):
        raise RuntimeError(f"{what}: the two arms were not measured in the same rounds")
    for rd in rounds:
        if num[rd] <= 0.0 or den[rd] <= 0.0:
            raise RuntimeError(f"{what}: round {rd} has a non-positive sample")
    return interval([num[rd] / den[rd] for rd in rounds], log)


def worst_window(rows: list[dict]) -> dict:
    """The cell's load: the largest host and foreign busy-CPU figure over its round processes."""
    def top(key):
        vals = [r["load"].get(key) for r in rows if isinstance(r.get("load"), dict)]
        vals = [v for v in vals if isinstance(v, (int, float)) and not isinstance(v, bool)]
        return max(vals) if vals else None
    return {"aggregation": "maximum over the cell's round processes",
            "busy_cpus_since_prev": top("busy_cpus_since_prev"),
            "own_busy_cpus": top("own_busy_cpus"),
            "foreign_busy_cpus": top("foreign_busy_cpus")}


def merge_cells(runs: list, list_key: str, key_fields: tuple) -> list[dict]:
    """One cell list from `(payload, window)` per round process, rows carrying their window."""
    first = runs[0][0][list_key]
    cells = []
    for idx, cell in enumerate(first):
        key = tuple(cell[f] for f in key_fields)
        rows = []
        for payload, window in runs:
            other = payload[list_key][idx]
            if tuple(other[f] for f in key_fields) != key:
                raise RuntimeError(f"round processes disagree on the cells at index {idx}")
            # Exact fields (probe counts, hits) must not move between rounds.
            for f, v in cell.items():
                if f != "rounds_raw" and other[f] != v:
                    raise RuntimeError(f"{key}: `{f}` differs between round processes")
            rows.extend({**r, "load": window} for r in other["rounds_raw"])
        cells.append({**{k: v for k, v in cell.items() if k != "rounds_raw"},
                      "rounds_raw": rows})
    return cells


def annotate_timed(bench: str, cells: list[dict], bind: bool = False,
                   dns: bool = False) -> None:
    """Per-arm medians and the paired ratios of one timed harness's cells, in place."""
    arms = timed_arms(bench, bind, dns)
    for cell in cells:
        series = {a: by_round(cell["rounds_raw"], a, "ns_per_op") for a in arms}
        cell["ns_per_op"] = {a: statistics.median(series[a].values()) for a in arms}
        if bench in C_TIMED:
            pairs = [(a, KNOT) for a in arms if a != KNOT]
            pairs += [C_CONTROL] if C_CONTROL[1] in arms else []
            if bind:
                pairs += [(a, BIND) for a in arms
                          if not a.startswith("bind_") and a not in (DNS, DNS_NAME)]
                pairs += list(BIND_EXTRA_PAIRS.get(bench, ()))
            if dns:
                pairs = [p for p in pairs if DNS not in p] + [(DNS, t) for t in DNS_PAIRS[bench]]
                pairs += [(a, t) for a in DNS_EXTRA_ARMS.get(bench, ()) for t in DNS_NAME_PAIRS]
        else:
            pairs = ([(SUBJECT, a) for a in arms if a not in (SUBJECT, PRE)]
                     + list(EXTRA_PAIRS.get(bench, ())))
        cell["ratios"] = {f"{n}_over_{d}": paired(series[n], series[d], f"{bench} {n}/{d}", True)
                          for n, d in pairs}
        cell["rounds"] = len(series[SUBJECT])


def annotate_concurrent(cells: list[dict]) -> dict:
    """S(W) per cell in place; returns the cloned-over-locked throughput ratio at each W."""
    series = {(c["arm"], c["readers"]): by_round(c["rounds_raw"], c["arm"], "ops_per_s")
              for c in cells}
    for cell in cells:
        arm, w = cell["arm"], cell["readers"]
        cell["ops_per_s"] = statistics.median(series[(arm, w)].values())
        cell["scaling"] = paired(series[(arm, w)], series[(arm, 1)], f"S({w}) {arm}", False)
        cell["rounds"] = len(series[(arm, w)])
        cell["load"] = worst_window(cell["rounds_raw"])
    return {str(w): paired(series[("clone_per_reader", w)], series[("sync_locked", w)],
                           f"clone/locked W={w}", True)
            for w in sorted({c["readers"] for c in cells})}


def build_artifact(bench: str, runs: list, prov: dict, bind: bool = False,
                   dns: bool = False) -> dict:
    """Merges and annotates one harness's `(payload, window)` runs into its artifact."""
    head = {k: v for k, v in runs[0][0].items()
            if k not in ("cells", "throughput", "memory", "round")}
    if bench in ALL_TIMED:
        cells = merge_cells(runs, "cells", ("population", "order", "probe_class"))
        annotate_timed(bench, cells, bind, dns)
        return attach({**head, "rounds": len(runs), "cells": cells}, prov)
    if bench == CONCURRENT[0]:
        cells = merge_cells(runs, "throughput", ("arm", "readers"))
        ratio = annotate_concurrent(cells)
        return attach({**head, "rounds": len(runs), "throughput": cells,
                       "clone_per_reader_over_sync_locked": ratio}, prov)
    (payload, window), = runs
    art = attach({**head, "memory": payload["memory"]}, prov)
    art["load"] = window
    return art


def derived_bounds(populations: list[int]) -> list[dict]:
    """What `scripts/dns_name_bounds.py` derives for the suite's names (prediction E1)."""
    import dns_name_bounds as b  # noqa: PLC0415 -- CPU-heavy; imported after the last timed process
    out = []
    for n in populations:
        names = b.gen_names(n)
        nul_total = sum(len(b.key_nul(nm)) for nm in names)
        lo, hi = b.btreemap_bytes_bounds(n, nul_total)
        row = {"population": n, "key_nul_bytes": nul_total,
               "btreemap_bytes_bounds": [lo, hi]}
        for arm, enc in (("expanse_direct", "direct"), ("expanse_ordered", "ordered_bytes_stored")):
            c = b.strmap_census([b.ENCODERS[enc](nm) for nm in names])
            row[arm] = {"shells": c["shells"], "suffixes": c["suffixes"],
                        "over_submaps": c["over_submaps"],
                        "mem_used_lower_bound": b.mem_used_lower_bound(c)}
        out.append(row)
    return out


def derived_dns_bounds(populations: list[int]) -> list[dict]:
    """What `scripts/dns_name_bounds.py` derives for `ExpanseDnsMap`'s trie and for
    the string map under `key_direct`, on the suite's names (prediction J2)."""
    import dns_name_bounds as b  # noqa: PLC0415 -- CPU-heavy; imported after the last timed process
    out = []
    for n in populations:
        keys = [b.key_direct(nm) for nm in b.gen_names(n)]
        trie = b.dns_trie_census(keys)
        out.append({
            "population": n,
            "expanse_dns": {"nodes": trie["nodes"], "leaves": trie["leaves"],
                            "leaf_names": trie["leaf_names"], "terminals": trie["terminals"],
                            "over_submaps": trie["over_submaps"],
                            "mean_levels": trie["mean_levels"],
                            "mem_used_lower_bound": b.dns_mem_used_lower_bound(trie)},
            "expanse_direct": {"mem_used_lower_bound":
                               b.mem_used_lower_bound(b.strmap_census(keys))},
        })
    return out


def parse_payload(bench: str, stdout: str) -> dict:
    start = stdout.find("{")
    if start == -1:
        print(f"{bench} printed no JSON payload:\n{stdout}", file=sys.stderr)
        sys.exit(1)
    return json.loads(stdout[start:])


def harness_args(bench: str, quick: bool, rnd: int) -> list[str]:
    args = (["--quick"] if quick else []) + ["--json"]
    return args if bench in MEMORIES else args + ["--round", str(rnd)]


def plan(quick: bool, rounds: int | None) -> list[tuple[str, int]]:
    """(harness, round processes), timed harnesses first and the census last."""
    def n(default):
        return rounds if rounds is not None else (ROUNDS_QUICK if quick else default)
    return ([(b, n(ROUNDS)) for b in TIMED] + [(CONCURRENT[0], n(ROUNDS_CONCURRENT))]
            + [(MEMORY[0], 1)])


def plan_c(quick: bool, rounds: int | None) -> list[tuple[str, int]]:
    """A3's (binary, round processes), the timed ones first and the census last."""
    n = rounds if rounds is not None else (ROUNDS_QUICK if quick else ROUNDS)
    return [(b, n) for b in C_TIMED] + [(C_MEMORY[0], 1)]


def artifact_name(bench: str, bind: bool = False, dns: bool = False) -> str:
    if dns:
        return artifact_name(bench).replace("baseline_c_", DNS_STEM)
    if bind:
        return artifact_name(bench).replace("baseline_c_", "baseline_c_bind_")
    if bench in ALL_TIMED:
        return ALL_TIMED[bench][0]
    if bench == C_MEMORY[0]:
        return C_MEMORY[1]
    return CONCURRENT[1] if bench == CONCURRENT[0] else MEMORY[1]


def fetch_bind() -> dict:
    """Builds BIND's libisc and libdns under the crate's target directory (A4.1).

    Returns the facts the artifact records. Fatal on any failure: the script
    names what failed, and a `--bind` run without BIND must not exist.
    """
    print(f"==> fetch_bind.sh into {BIND_DIR.relative_to(REPO_ROOT)}", flush=True)
    env = dict(os.environ)
    env.setdefault("FETCH_BIND_JOBS", "8")
    res = subprocess.run(["bash", str(BIND_FETCH), str(BIND_DIR)], env=env)
    if res.returncode != 0:
        sys.exit("fetch_bind.sh failed; no benchmark was run")
    facts = dict(line.split("=", 1) for line in
                 (BIND_DIR / "bind.env").read_text(encoding="utf-8").splitlines() if "=" in line)
    # Paths stay out of the artifact: only what identifies the build.
    cflags = " ".join(t for t in facts["BIND_CFLAGS"].split() if not t.startswith("-I"))
    return {"source": "BIND release tarball, lib/dns/qp.c through libdns, unmodified",
            "version": facts["BIND_VERSION"], "tarball_sha256": facts["BIND_SHA256"],
            "recipe_sha256": facts["BIND_RECIPE"], "cflags": cflags,
            "checks": "REQUIRE / INSIST on", "variant": "dns_qp_t, compacted after the load"}


def build_c(benches: list[str], bind: bool = False) -> dict[str, Path]:
    """Builds A3's binaries in their detached crate; `{binary: executable}`.

    The crate's build script fails when `third_party/knot` is not checked out,
    so a missing competitor stops the run here and never yields a run without
    the arm (AGENTS.md section 8.1).
    """
    cmd = ["cargo", "build", "--release", "--manifest-path", str(C_CRATE),
           "--message-format=json-render-diagnostics"]
    env = dict(os.environ)
    if bind:
        cmd += ["--features", "bind"]
        env["EXPANSE_BIND_ENV"] = str(BIND_DIR / "bind.env")
    for b in benches:
        cmd += ["--bin", b]
    out = subprocess.run(cmd, cwd=REPO_ROOT, check=True, stdout=subprocess.PIPE, text=True,
                         env=env).stdout
    built = {}
    for b in benches:
        found = bench_windowed.pick_executable(out, "bin", b)
        if found is None:
            sys.exit(f"`{' '.join(cmd)}` named no executable for {b!r}")
        built[b] = found[0]
    return built


def c_arm_facts() -> dict:
    """What the C arm was built from, for the artifact."""
    def out(cmd, cwd=None):
        res = subprocess.run(cmd, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                             text=True)
        if res.returncode != 0:
            sys.exit(f"`{' '.join(cmd)}` failed:\n{res.stdout}")
        return res.stdout.strip()
    return {"knot_qp": {"source": "third_party/knot, src/contrib/qp-trie/trie.c, unmodified",
                        "commit": out(["git", "rev-parse", "HEAD"], KNOT_DIR),
                        "describe": out(["git", "describe", "--tags", "--always"], KNOT_DIR),
                        "cflags": "-O3 -DNDEBUG -std=gnu11, no -march",
                        "cc": out([os.environ.get("CC", "cc"), "--version"]).splitlines()[0]}}


def run_c(prov: dict, steps: list[tuple[str, int]], built: dict[str, Path], quick: bool) -> dict:
    """A3's binaries: one load window per process, or under `quick` one window over them all."""
    out = {b: [] for b, _ in steps}
    label = "quick/c-arms"
    start = begin_cell(prov, f"cell:{label}") if quick else None
    for bench, n in steps:
        print(f"==> {bench} ({n} process(es){', quick' if quick else ''})", flush=True)
        for r in range(n):
            if not quick:
                label = f"{bench}/round={r}"
                start = begin_cell(prov, f"cell:{label}")
            res = subprocess.run([str(built[bench]), *harness_args(bench, quick, r)],
                                 cwd=REPO_ROOT, stdout=subprocess.PIPE,
                                 stderr=subprocess.PIPE, text=True)
            window = None if quick else end_cell(start)
            if res.returncode != 0:
                print(f"{bench} round {r} failed:\n{res.stderr}", file=sys.stderr)
                sys.exit(1)
            if not quick:
                prov.setdefault("windows", []).append({"id": label, "load": window})
            out[bench].append((parse_payload(bench, res.stdout), window))
    if quick:
        window = end_cell(start)
        prov.setdefault("windows", []).append({"id": label, "load": window})
        out = {b: [(p, window) for p, _ in ps] for b, ps in out.items()}
    prov["load_windows"] = True
    return out


def run_full(prov: dict, steps: list[tuple[str, int]]) -> dict:
    """Every harness, one load window per process: `{harness: [(payload, window)]}`."""
    out = {}
    for bench, n in steps:
        print(f"==> {bench} ({n} process(es))", flush=True)
        out[bench] = []
        for r in range(n):
            res, window = bench_windowed.run_bench_window(
                prov, "expanse-trie", bench, harness_args(bench, False, r),
                label=f"{bench}/round={r}")
            if res.returncode != 0:
                print(f"{bench} round {r} failed:\n{res.stderr}", file=sys.stderr)
                sys.exit(1)
            out[bench].append((parse_payload(bench, res.stdout), window))
    return out


def run_quick(prov: dict, steps: list[tuple[str, int]]) -> dict:
    """Every harness's processes inside one load window (a quick process is too short for one)."""
    built = {b: bench_windowed.build("expanse-trie", "bench", b) for b, _ in steps}
    label = "quick/all-harnesses"
    start = begin_cell(prov, f"cell:{label}")
    outs = {}
    for bench, n in steps:
        exe, pkg_dir = built[bench]
        print(f"==> {bench} ({n} process(es), quick)", flush=True)
        outs[bench] = []
        for r in range(n):
            argv = bench_windowed.harness_argv(exe, "bench", harness_args(bench, True, r))
            res = subprocess.run(argv, cwd=pkg_dir, stdout=subprocess.PIPE,
                                 stderr=subprocess.PIPE, text=True)
            if res.returncode != 0:
                print(f"{bench} round {r} failed:\n{res.stderr}", file=sys.stderr)
                sys.exit(1)
            outs[bench].append(parse_payload(bench, res.stdout))
    window = end_cell(start)
    prov["load_windows"] = True
    prov.setdefault("windows", []).append({"id": label, "load": window})
    return {b: [(p, window) for p in ps] for b, ps in outs.items()}


def summarize(bench: str, art: dict) -> None:
    """The console summary a pull request comment shows. The artifact is the record."""
    def fmt(iv):
        if iv["ci_lower"] is None:
            return f"{iv['point']:.3f} (no interval)"
        return f"{iv['point']:.3f} [{iv['ci_lower']:.3f}, {iv['ci_upper']:.3f}] ({iv['ci_method']})"
    for c in art.get("cells", []):
        print(f"  {bench} n={c['population']} order={c['order']} class={c['probe_class']}")
        for arm, ns in c["ns_per_op"].items():
            print(f"      {arm:40} {ns:10.2f} ns/op")
        for name, iv in c["ratios"].items():
            print(f"      {name:40} {fmt(iv)}")
    for c in art.get("throughput", []):
        print(f"  {bench} {c['arm']:17} W={c['readers']} {c['ops_per_s'] / 1e6:9.3f} Mops/s  "
              f"S(W) {fmt(c['scaling'])}")
    for w, iv in art.get("clone_per_reader_over_sync_locked", {}).items():
        print(f"  {bench} clone_per_reader / sync_locked throughput at W={w}: {fmt(iv)}")
    for r in art.get("memory", []):
        print(f"  {bench} n={r['population']} order={r['order']:8} {r['arm']:16} "
              f"{r['bytes_per_name']:8.2f} B/name requested")


def write_all(runs: dict, prov: dict, out_dir: Path, bind: bool = False,
              dns: bool = False) -> None:
    out_dir.mkdir(parents=True, exist_ok=True)
    for bench, pairs in runs.items():
        art = build_artifact(bench, pairs, prov, bind, dns)
        summarize(bench, art)
        path = out_dir / artifact_name(bench, bind, dns)
        path.write_text(json.dumps(art, indent=2) + "\n", encoding="utf-8")
        print(f"    wrote {path}")


def add_dns_bounds(out_dir: Path) -> None:
    """Adds J2's derived bounds to the `--dns` census, after every timed process."""
    path = out_dir / artifact_name(C_MEMORY[0], dns=True)
    art = json.loads(path.read_text(encoding="utf-8"))
    pops = sorted({r["population"] for r in art["memory"]})
    art["derived"] = {"source": "scripts/dns_name_bounds.py", "bounds": derived_dns_bounds(pops)}
    path.write_text(json.dumps(art, indent=2) + "\n", encoding="utf-8")


def add_bounds(out_dir: Path) -> None:
    """Adds the derived bounds to the written memory artifact, after every timed process."""
    path = out_dir / MEMORY[1]
    art = json.loads(path.read_text(encoding="utf-8"))
    pops = sorted({r["population"] for r in art["memory"]})
    art["derived"] = {"source": "scripts/dns_name_bounds.py", "bounds": derived_bounds(pops)}
    path.write_text(json.dumps(art, indent=2) + "\n", encoding="utf-8")


def judge_written(out_dir: Path, artifacts: list[str]) -> list[str]:
    written = [(f, json.loads((out_dir / f).read_text(encoding="utf-8")))
               for f in artifacts if (out_dir / f).is_file()]
    return bench_windowed.judge(SUITE, written)


# --------------------------------------------------------------------------
# self-test
# --------------------------------------------------------------------------

def _synthetic(bench: str, rd: int, bind: bool = False, dns: bool = False) -> dict:
    """What one round process of `bench` prints: round `rd` alone."""
    head = {"benchmark": bench, "workload_id": bench, "quick": True, "round": rd,
            "min_window_ns": 20_000_000}
    if bench in ALL_TIMED:
        arms = timed_arms(bench, bind, dns)
        rows = [{"round": rd, "arm": a, "ns_per_op": 100.0 * (k + 1) + rd * (k + 1),
                 "reps": 3, "position": k} for k, a in enumerate(arms)]
        return {**head, "cells": [{"population": 1000, "order": "sorted",
                                   "probe_class": "x", "probes": 500, "rounds_raw": rows}]}
    if bench == CONCURRENT[0]:
        cells = [{"population": 1000, "order": "sorted", "arm": a, "readers": w,
                  "probe_class": "x",
                  "rounds_raw": [{"round": rd, "arm": a, "readers": w, "window_s": 0.1,
                                  "cpus_allowed": "0-15",
                                  "ops_per_s": (1e6 + rd) * (w if a != "sync_locked" else 1)}]}
                 for a in CONCURRENT_ARMS for w in READERS]
        return {**head, "throughput": cells}
    arm = KNOT if bench == C_MEMORY[0] else "btreemap"
    return {**head, "memory": [{"population": 1000, "order": "sorted", "arm": arm,
                                "requested_bytes": 80000, "allocations": 1100,
                                "bytes_per_name": 80.0}]}


def self_test() -> int:
    """The merge, annotation and stamping path, judged by the gate without running a bench."""
    prov = {"suite": SUITE, "issue": ISSUE, "commit": "abc1234", "host": host_facts(),
            "estimators": estimators(ESTIMATOR_RATIO, ESTIMATOR_COLUMNS, ESTIMATOR_RAW),
            "loads": []}
    add_load(prov, "start")
    window = {"since": "cell:x", "wall_s": 3.0, "busy_cpus_since_prev": 1.0,
              "own_busy_cpus": 0.99, "foreign_busy_cpus": 0.01}
    prov["load_windows"] = True
    prov["windows"] = [{"id": "x", "load": window}]
    prov["loads"].append({"label": "end", "busy_cpus_since_prev": 1.0})
    # The concurrent artifact owes the per-CPU governor map (the gate's
    # attribution rule); off Linux `host_facts` cannot read one.
    prov["host"].setdefault("scaling_governor_by_cpu", {"0": "performance"})
    prov["host"].setdefault("scaling_governor_pin_set", "0")

    benches = [b for b, _ in plan(True, None)]
    assert [artifact_name(b) for b in benches] == ARTIFACTS, "every harness has its artifact"
    arts = {}
    for bench in benches:
        n = 1 if bench == MEMORY[0] else 3
        art = build_artifact(bench, [(_synthetic(bench, rd), window) for rd in range(n)], prov)
        got = bench_windowed.judge(SUITE, [(artifact_name(bench), art)])
        assert got == [], f"{bench}: the harness's shape must pass the gate: {got}"
        arts[bench] = art

    # A paired ratio is formed per round, as a geometric mean: subject
    # 100 + rd against btreemap (fourth arm) 400 + 4 rd is exactly 1/4 each round,
    # and the pre-encoded arm (second) over the subject exactly 2.
    cell = arts["dns_get"]["cells"][0]
    r = cell["ratios"]["expanse_ordered_over_btreemap"]
    assert abs(r["point"] - 1 / 4) < 1e-12 and r["ci_method"] is not None, r
    pre = cell["ratios"]["expanse_ordered_pre_encoded_over_expanse_ordered"]
    assert abs(pre["point"] - 2.0) < 1e-12, pre
    assert "expanse_ordered_over_expanse_ordered_pre_encoded" not in cell["ratios"]
    assert cell["ns_per_op"]["expanse_ordered"] == 101.0, cell["ns_per_op"]
    assert all(row["load"] == window for row in cell["rounds_raw"]), "each row carries its window"
    assert "expanse_ordered_owned_over_btreemap" in arts["dns_predecessor"]["cells"][0]["ratios"]
    # S(W): the cloned readers scale with W, the locked ones do not.
    by = {(c["arm"], c["readers"]): c for c in arts[CONCURRENT[0]]["throughput"]}
    assert abs(by[("clone_per_reader", 8)]["scaling"]["point"] - 8.0) < 1e-9
    assert abs(by[("sync_locked", 8)]["scaling"]["point"] - 1.0) < 1e-9
    assert by[("sync_locked", 8)]["load"]["foreign_busy_cpus"] == 0.01
    ratio = arts[CONCURRENT[0]]["clone_per_reader_over_sync_locked"]["8"]
    assert abs(ratio["point"] - 8.0) < 1e-9, ratio
    assert "load" in arts[MEMORY[0]], "the census carries its one window"

    # A3: every arm is paired over `knot_qp`, and K0's control pair rides along
    # where `qp_trie` is an arm. Arm k reads (100 + rd)(k + 1), so the subject
    # (first) over `knot_qp` (fifth on get) is exactly 1/5 each round.
    c_benches = [b for b, _ in plan_c(True, None)]
    assert [artifact_name(b) for b in c_benches] == C_ARTIFACTS, "every A3 binary has its artifact"
    assert not set(C_ARTIFACTS) & set(ARTIFACTS), "A3 never overwrites a suite artifact"
    for bench in c_benches:
        n = 1 if bench == C_MEMORY[0] else 3
        art = build_artifact(bench, [(_synthetic(bench, rd), window) for rd in range(n)], prov)
        got = bench_windowed.judge(SUITE, [(artifact_name(bench), art)])
        assert got == [], f"{bench}: the binary's shape must pass the gate: {got}"
        arts[bench] = art
    c_cell = arts["dns_c_get"]["cells"][0]
    assert abs(c_cell["ratios"]["expanse_ordered_over_knot_qp"]["point"] - 1 / 5) < 1e-12
    assert set(c_cell["ratios"]) == {
        "expanse_ordered_over_knot_qp", "expanse_ordered_pre_encoded_over_knot_qp",
        "expanse_direct_over_knot_qp", "qp_trie_over_knot_qp",
        "expanse_ordered_over_qp_trie"}, c_cell["ratios"].keys()
    pred = arts["dns_c_predecessor"]["cells"][0]["ratios"]
    assert set(pred) == {"expanse_ordered_over_knot_qp", "expanse_direct_over_knot_qp",
                         "btreemap_over_knot_qp"}, pred.keys()
    assert arts[C_MEMORY[0]]["memory"][0]["arm"] == KNOT and "load" in arts[C_MEMORY[0]]

    # A4: the `bind` build adds arms and pairs every non-BIND arm over
    # `bind_qp`; its artifacts have names of their own.
    assert not set(C_BIND_ARTIFACTS) & set(C_ARTIFACTS + ARTIFACTS)
    assert [artifact_name(b, True) for b in c_benches] == C_BIND_ARTIFACTS
    for bench in c_benches:
        n = 1 if bench == C_MEMORY[0] else 3
        art = build_artifact(bench, [(_synthetic(bench, rd, True), window) for rd in range(n)],
                             prov, True)
        got = bench_windowed.judge(SUITE, [(artifact_name(bench, True), art)])
        assert got == [], f"{bench} --bind: the binary's shape must pass the gate: {got}"
        arts[bench + "+bind"] = art
    b_get = arts["dns_c_get+bind"]["cells"][0]["ratios"]
    # Subject (first arm) over bind_qp (sixth): exactly 1/6 each round.
    assert abs(b_get["expanse_ordered_over_bind_qp"]["point"] - 1 / 6) < 1e-12, b_get
    assert {"knot_qp_over_bind_qp", "expanse_ordered_pre_encoded_over_bind_qp_keyed",
            "expanse_direct_over_bind_qp_keyed", "expanse_ordered_over_knot_qp",
            "expanse_ordered_over_qp_trie"} <= set(b_get), b_get.keys()
    # The two servers' tries against each other ride along, BIND's over Knot's.
    assert "bind_qp_over_knot_qp" in b_get and "bind_qp_over_bind_qp" not in b_get, b_get.keys()
    b_enc = arts["dns_c_closest_encloser+bind"]["cells"][0]["ratios"]
    assert {"expanse_ordered_over_bind_qp_lookup", "knot_qp_over_bind_qp_lookup",
            "expanse_ordered_over_bind_qp"} <= set(b_enc), b_enc.keys()
    assert "expanse_ordered_over_bind_qp" in arts["dns_c_predecessor+bind"]["cells"][0]["ratios"]

    # A5: `expanse_dns` is the last arm of the `bind` build and is paired over
    # each twin; the mode has the build's four artifacts under names of its own.
    assert not set(C_DNS_ARTIFACTS) & set(C_BIND_ARTIFACTS + C_ARTIFACTS + ARTIFACTS)
    assert len(C_DNS_ARTIFACTS) == len(C_TIMED) + 1
    assert artifact_name(C_MEMORY[0], dns=True) in C_DNS_ARTIFACTS
    # J2's bounds: the trie's structure and both lower bounds, at the pinned population.
    (row,) = derived_dns_bounds([2000])
    assert (row["expanse_dns"]["nodes"], row["expanse_dns"]["leaves"],
            row["expanse_dns"]["mem_used_lower_bound"]) == (1, 832, 44608), row
    assert row["expanse_direct"]["mem_used_lower_bound"] == 829 * 48 + 21840 + 34432, row
    for bench in C_TIMED:
        art = build_artifact(bench, [(_synthetic(bench, rd, True, True), window)
                                     for rd in range(3)], prov, True, True)
        got = bench_windowed.judge(SUITE, [(artifact_name(bench, True, True), art)])
        assert got == [], f"{bench} --dns: the binary's shape must pass the gate: {got}"
        ratios = art["cells"][0]["ratios"]
        assert {f"{DNS}_over_{t}" for t in DNS_PAIRS[bench]} <= set(ratios), ratios.keys()
        # Nothing is paired over the arm but A10's name-returning twin of it.
        over_dns = {k for k in ratios if k.endswith(f"_over_{DNS}")}
        want = {f"{a}_over_{DNS}" for a in DNS_EXTRA_ARMS.get(bench, ())}
        assert over_dns == want, ratios.keys()
        assert {f"{a}_over_{t}" for a in DNS_EXTRA_ARMS.get(bench, ())
                for t in DNS_NAME_PAIRS + (KNOT,)} <= set(ratios), ratios.keys()
    # Arm k reads (100 + rd)(k + 1): `expanse_dns` (eighth on get) over
    # `bind_qp` (sixth) is exactly 8/6 each round.
    d_get = build_artifact("dns_c_get", [(_synthetic("dns_c_get", rd, True, True), window)
                                         for rd in range(3)], prov, True, True)
    assert abs(d_get["cells"][0]["ratios"]["expanse_dns_over_bind_qp"]["point"] - 8 / 6) < 1e-12
    # The A4 mode reads the same binaries and ignores the arm's rows.
    plain = build_artifact("dns_c_get", [(_synthetic("dns_c_get", rd, True, True), window)
                                         for rd in range(3)], prov, True)
    assert not any(DNS in k for k in plain["cells"][0]["ratios"]), plain["cells"][0]["ratios"]
    assert DNS not in plain["cells"][0]["ns_per_op"]

    # Fewer than three rounds carry no interval and say why.
    short = interval([1.0, 2.0], True)
    assert short["ci_lower"] is None and "why_no_interval" in short, short
    # A round measured by two processes, or arms measured in different rounds,
    # cannot be paired; a moved exact field is refused.
    try:
        build_artifact("dns_get", [(_synthetic("dns_get", 0), window)] * 3, prov)
        raise AssertionError("a round measured twice must raise")
    except RuntimeError:
        pass
    try:
        paired({0: 1.0, 1: 1.0, 2: 1.0}, {0: 1.0, 1: 1.0}, "unpaired", True)
        raise AssertionError("an unpaired ratio must raise")
    except RuntimeError:
        pass
    moved = [(_synthetic("dns_get", rd), window) for rd in range(3)]
    moved[2][0]["cells"][0]["probes"] += 1
    try:
        build_artifact("dns_get", moved, prov)
        raise AssertionError("an exact field that moves between rounds must raise")
    except RuntimeError:
        pass
    # A payload without rounds is named by the gate rather than written quietly.
    bare = attach({"cells": [{"population": 1, "ns_per_op": {}}]}, prov)
    got = bench_windowed.judge(SUITE, [("baseline_get_a2.json", bare)])
    assert any("rounds_raw" in g for g in got), f"a cell with no rounds must be a finding: {got}"

    # The derived bounds are the script's own, at a population its tests pin.
    with tempfile.TemporaryDirectory() as tmp:
        (Path(tmp) / MEMORY[1]).write_text(json.dumps(arts[MEMORY[0]]), encoding="utf-8")
        add_bounds(Path(tmp))
        d = json.loads((Path(tmp) / MEMORY[1]).read_text())["derived"]["bounds"][0]
        assert d["population"] == 1000 and d["expanse_ordered"]["shells"] > 0, d
    print("dns_names run_all.py --self-test: all checks passed")
    return 0


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.strip().splitlines()[0])
    ap.add_argument("--c-arms", action="store_true",
                    help="run amendment A3's C qp-trie binaries instead of the suite's harnesses")
    ap.add_argument("--bind", action="store_true",
                    help="with --c-arms: add BIND 9's qp-trie (A4); fetches and builds BIND first")
    ap.add_argument("--dns", action="store_true",
                    help="with --c-arms: the BIND build's timed binaries read for the "
                         "`expanse_dns` arm (A5)")
    ap.add_argument("--quick", action="store_true", help="smoke run into results/quick/ (gitignored)")
    ap.add_argument("--rounds", type=int, help="round processes per timed harness")
    ap.add_argument("--host-desc", default="", help="anonymized host description (never a hostname)")
    ap.add_argument("--run-id", default="", help="CI run URL this artifact came from")
    ap.add_argument("--self-test", action="store_true")
    args = ap.parse_args()
    if args.self_test:
        sys.exit(self_test())
    if args.rounds is not None and args.rounds < 1:
        sys.exit("--rounds takes a positive integer")
    quick = args.quick
    out_dir = RESULTS_DIR / "quick" if quick else RESULTS_DIR
    c_arms, dns = args.c_arms, args.dns
    bind = args.bind or dns
    if bind and not c_arms:
        sys.exit("--bind and --dns are modes of --c-arms")
    if args.bind and dns:
        sys.exit("--bind and --dns write different artifacts: give one")
    steps = plan_c(quick, args.rounds) if c_arms else plan(quick, args.rounds)
    artifacts = (C_DNS_ARTIFACTS if dns else C_BIND_ARTIFACTS if bind
                 else C_ARTIFACTS if c_arms else ARTIFACTS)

    pin = os.environ.get("EXPANSE_BENCH_PIN_APPLIED", "unset")
    prov = {
        "suite": SUITE,
        "issue": ISSUE,
        "commit": git_sha(REPO_ROOT),
        "host": host_facts(),
        "estimators": estimators(ESTIMATOR_RATIO, ESTIMATOR_COLUMNS, ESTIMATOR_RAW),
        "core_pin": pin,
        "host_description": args.host_desc or None,
        "run_id": args.run_id or None,
        "quick": quick,
        "rounds_planned": dict(steps),
        "loads": [],
    }
    # Build every harness before the first snapshot, so compilation is not
    # running beside, or immediately before, a timed process.
    if c_arms:
        bind_facts = fetch_bind() if bind else None
        built = build_c([b for b, _ in steps], bind)
        prov["c_arms"] = c_arm_facts()
        if bind:
            prov["c_arms"][BIND] = bind_facts
        add_load(prov, "start")
        runs = run_c(prov, steps, built, quick)
    else:
        for bench, _ in steps:
            bench_windowed.build("expanse-trie", "bench", bench)
        add_load(prov, "start")
        runs = run_quick(prov, steps) if quick else run_full(prov, steps)
    add_load(prov, "end")
    write_all(runs, prov, out_dir, bind, dns)
    # Python CPU, so only after the last timed process and the closing snapshot.
    if not c_arms:
        add_bounds(out_dir)
    elif dns:
        add_dns_bounds(out_dir)
    # Each artifact was stamped before the bounds step; re-stamp so the
    # provenance block is the same object in every artifact of the run.
    rewrite((out_dir / f for f in artifacts), prov)

    findings = judge_written(out_dir, artifacts)
    print(f"==> check_bench_provenance: {len(artifacts)} artifact(s), {len(findings)} finding(s)")
    if findings and platform.system() != "Linux":
        # Off Linux there is no /proc, so no load window can be measured and
        # the gate's findings say exactly that. A run there is a smoke run.
        for f in findings:
            print(f"::notice::not admissible off Linux: {f}")
        if not quick:
            sys.exit("a full run needs /proc load windows: run it on the Linux reference host")
        return
    for f in findings:
        print(f"::error::{f}", file=sys.stderr)
    if findings:
        sys.exit(1)


if __name__ == "__main__":
    main()
