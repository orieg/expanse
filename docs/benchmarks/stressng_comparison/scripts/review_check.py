#!/usr/bin/env python3
"""Recomputes this suite's published comparisons from the committed artifacts.

For a reviewer without access to the hosts (README.md, "Review kit"): it needs
a checkout and Python, no network, no build and no third-party package. For
every artifact pair in `PAIRS` it takes `rounds_raw`, one value per stress-ng
process, and checks

1. each process's `valid` flag against METHODOLOGY.md §7 (exit status 0,
   foreign load read and at most 0.5 core-equivalents);
2. the stored ratio of means and BCa interval, recomputed with the
   repository's estimator;
3. for the pre-registered runs, that the README prints each recomputed row,
   with its §8 verdict where the metric is primary. The README's memory tables
   cover W = 1 only; the count of memory rows it leaves out is printed.

It then judges every primary cell-metric again with a second interval that
shares no code with the first: Welch's t interval on the log of the ratio of
means (delta method). Cells where the two intervals give different verdicts
are listed. That is information for the reviewer, not a failure.

What it cannot see: whether the recorded values are what stress-ng printed on
the host. Only a run on another machine tests that.

Usage: review_check.py [--table] | --self-test
  --table prints every primary cell-metric with both intervals.
Exit status: 0 when checks 1-3 hold, 1 otherwise.
"""
import copy
import json
import math
import statistics
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

SUITE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(SUITE.parent.parent.parent / "scripts"))
from bca_bootstrap import bca_bootstrap_ratio_ci_with_method  # noqa: E402

FOREIGN_MAX = 0.5
MIN_VALID = 8
TOL = 1e-9
# (label, artifact stem, numerator arm, whether it is a pre-registered run)
PAIRS = [
    ("pre-registered, reference host", "baseline_ref", "E", True),
    ("pre-registered, second host", "baseline_zen5", "E", True),
    ("judy cells on main", "diagnostic_delete_main_ref", "N", False),
    ("sparsematrix judy cells on main", "diagnostic_sm_main_ref", "N", False),
    ("hashjudy cells on main", "diagnostic_hj_main_ref", "N", False),
]
# Two-sided 97.5% points of Student's t, df 1-30.
T975 = [12.706, 4.303, 3.182, 2.776, 2.571, 2.447, 2.365, 2.306, 2.262, 2.228,
        2.201, 2.179, 2.160, 2.145, 2.131, 2.120, 2.110, 2.101, 2.093, 2.086,
        2.080, 2.074, 2.069, 2.064, 2.060, 2.056, 2.052, 2.048, 2.045, 2.042]


def welch_log_ratio(num, den):
    """95% interval on mean(num)/mean(den): Welch's t on the log ratio."""
    parts = []
    for xs in (num, den):
        mean = math.fsum(xs) / len(xs)
        parts.append((mean, statistics.variance(xs) / len(xs) / mean ** 2, len(xs) - 1))
    (mn, vn, dn), (md, vd, dd) = parts
    ratio, var = mn / md, vn + vd
    if var == 0:
        return ratio, ratio
    df = var ** 2 / (vn ** 2 / dn + vd ** 2 / dd)
    half = T975[max(1, min(30, math.floor(df))) - 1] * math.sqrt(var)
    return ratio * math.exp(-half), ratio * math.exp(half)


def verdict(cis):
    """METHODOLOGY.md §8 on the two runs' intervals."""
    if all(lo > 1.0 for lo, _ in cis):
        return "FASTER"
    if all(hi < 1.0 for _, hi in cis):
        return "SLOWER"
    if all(lo >= 0.95 and hi <= 1.05 for lo, hi in cis):
        return "EQUIVALENT"
    return "INCONCLUSIVE"


def is_primary(metric):
    return metric.startswith(("judy-", "hashjudy-")) and metric.endswith("-per-sec")


def close(a, b):
    return a is not None and b is not None and abs(a - b) <= TOL * max(1.0, abs(b))


def check_cell(cell, arm):
    """(problems, BCa interval, Welch interval) of one stored cell."""
    problems, name = [], f"{cell['workload_id']} W{cell['w']} {cell['metric']}"
    values = {arm: [], "S": []}
    for r in cell["rounds_raw"]:
        foreign = r["foreign_busy_cpus"]
        want = r["rc"] == 0 and foreign is not None and foreign <= FOREIGN_MAX
        if r["valid"] != want:
            problems.append(f"{name}: round {r['round']} arm {r['arm']} is marked valid={r['valid']}")
        if want:
            values[r["arm"]].append(r["value"])
    num, den = values[arm], values["S"]
    if min(len(num), len(den)) < MIN_VALID:
        if cell["ratio"] is not None:
            problems.append(f"{name}: an interval from fewer than {MIN_VALID} valid processes")
        return problems, None, None
    ratio, lo, hi, ci_method = bca_bootstrap_ratio_ci_with_method(num, den, num_resamples=2000, seed=42)
    got = {"ratio": ratio, "ci_lower": lo, "ci_upper": hi}
    for key, val in got.items():
        if not close(val, cell[key]):
            problems.append(f"{name}: {key} stored {cell[key]}, recomputed {val}")
    if ci_method != cell["ci_method"]:
        problems.append(f"{name}: ci_method stored {cell['ci_method']}, recomputed {ci_method}")
    return problems, (ratio, lo, hi), welch_log_ratio(num, den)


def check_pair(label, runs, arm, registered, readme):
    """(problems, lines of the --table output, summary line) of one artifact pair."""
    problems, rows, seen = [], [], []
    for n, art in enumerate(runs, 1):
        out = {}
        for cell in art["cells"]:
            if cell.get("pair", f"{arm}/S") != f"{arm}/S":
                continue
            found, bca, welch = check_cell(cell, arm)
            problems += [f"run {n}: {p}" for p in found]
            out[(cell["workload_id"], cell["w"], cell["metric"])] = (bca, welch)
        seen.append(out)
    if not seen[0] or seen[0].keys() != seen[1].keys():
        problems.append("the two runs do not hold the same cells")
        return problems, rows, f"{label}: not comparable"
    counts, differs, below, unprinted = {}, 0, 0, 0
    for key in sorted(seen[0]):
        cells = [run[key] for run in seen]
        if any(bca is None for bca, _ in cells):
            v = w = "INCONCLUSIVE"
            text = ["no interval", "no interval"]
        else:
            v = verdict([bca[1:] for bca, _ in cells])
            w = verdict([welch for _, welch in cells])
            text = [f"{r:.3f} [{lo:.3f}, {hi:.3f}]" for (r, lo, hi), _ in cells]
        primary = is_primary(key[2])
        if registered and key[2] == "max-rss" and key[1] != 1:
            unprinted += 1
        elif registered and key[2] != "wall":
            shown = f"| `{key[0]}` | {key[1]} | `{key[2]}` | {text[0]} | {text[1]} | {v if primary else ''}"
            if shown.rstrip() not in readme:
                problems.append(f"README.md does not print the recomputed row: {shown}")
        if not primary:
            continue
        counts[v] = counts.get(v, 0) + 1
        if v == "SLOWER" and all(bca[2] < 0.95 for bca, _ in cells):
            below += 1
        mark = ""
        if v != w:
            differs += 1
            mark = f"  <-- Welch: {w}"
        rows.append((bool(mark), f"  {key[0]} W{key[1]} {key[2]}: {text[0]} | {text[1]}  {v}{mark}"))
    tally = ", ".join(f"{counts[k]} {k}" for k in sorted(counts))
    summary = (f"{label}: {sum(counts.values())} primary cell-metrics ({tally}); "
               f"{below} SLOWER with both upper ends below 0.95; "
               f"{differs} change verdict under the Welch interval"
               + (f"; {unprinted} max-rss rows at W > 1 are in the artifacts only" if unprinted else ""))
    return problems, rows, summary


def load(stem):
    return [json.loads((SUITE / "results" / f"{stem}_run{n}.json").read_text()) for n in (1, 2)]


def check_published(pair):
    """`check_pair` on one entry of PAIRS and the committed README."""
    label, stem, arm, registered = pair
    return check_pair(label, load(stem), arm, registered, (SUITE / "README.md").read_text())


def self_test():
    """Each check fails on its own planted defect, and passes without one."""
    readme = (SUITE / "README.md").read_text()
    runs = load("baseline_ref")
    for art in runs:
        art["cells"] = [c for c in art["cells"] if c["workload_id"] == "sng_judy_1k" and c["w"] == 1]

    def problems(edit=None, text=readme):
        arts = copy.deepcopy(runs)
        if edit:
            edit(arts[0]["cells"][0])
        return check_pair("fixture", arts, "E", True, text)[0]

    def raw_value(c):
        c["rounds_raw"][0]["value"] *= 1.01

    def flag(c):
        c["rounds_raw"][0]["foreign_busy_cpus"] = 0.9

    def bound(c):
        c["ci_upper"] += 1e-6

    def method(c):
        c["ci_method"] = "bc"

    row = next(line for line in readme.splitlines()
               if line.startswith("| `sng_judy_1k` | 1 | `judy-delete-operations-per-sec` | 0.814"))
    cases = [
        ("unmodified", problems(), None),
        ("raw value", problems(raw_value), "ratio stored"),
        ("validity flag", problems(flag), "is marked valid=True"),
        ("interval bound", problems(bound), "ci_upper stored"),
        ("method label", problems(method), "ci_method stored"),
        ("README verdict", problems(text=readme.replace(row, row.replace("SLOWER", "FASTER"))),
         "does not print the recomputed row"),
    ]
    for name, found, want in cases:
        if want is None:
            assert not found, f"{name}: {found}"
        else:
            assert any(want in p for p in found), f"{name}: no {want!r} in {found}"
        print(f"  ok: {name}")
    # A reference value computed by hand: equal samples of mean 2 and 1 with
    # variance 1 at n = 2 give var = 1/8 + 1/2 and df = 1.4706, so t(1) applies.
    s = math.sqrt(0.5)
    lo, hi = welch_log_ratio([2 - s, 2 + s], [1 - s, 1 + s])
    assert close(math.log(hi / 2), 12.706 * math.sqrt(0.625)), (lo, hi)
    assert close(lo * hi, 4.0), (lo, hi)
    print("  ok: Welch reference value")
    return 0


def main():
    args = sys.argv[1:]
    if args == ["--self-test"]:
        return self_test()
    if args not in ([], ["--table"]):
        print(__doc__, file=sys.stderr)
        return 2
    bad = 0
    with ProcessPoolExecutor() as pool:
        results = list(pool.map(check_published, PAIRS))
    for problems, rows, summary in results:
        print(summary)
        for marked, line in rows:
            if marked or args:
                print(line)
        for p in problems:
            print(f"  PROBLEM: {p}")
        bad += len(problems)
    print(f"{bad} problem(s)")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
