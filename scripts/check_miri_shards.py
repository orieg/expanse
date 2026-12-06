#!/usr/bin/env python3
"""scripts/check_miri_shards.py — Miri shard census for `expanse-trie`.

Covers both sharded Miri lanes: the nightly Tier-3 lane (below) and the
per-PR Tier-1 lane (`ci.yml`, job `miri`; see "Tier 1" at the end of this
docstring).

The nightly Miri lane (`.github/workflows/nightly.yml`, job `miri-full`) runs
the crate's tests as a matrix of shards because one job never fits the hosted
runner's cap. A shard scheme has two ways to rot silently:

1. A lib test can belong to no shard, or to two. libtest filters are substring
   matches, so a shard filter `map::` also selects `blobmap::`, `bytesmap::`,
   `strmap::` and `mutate_map::`, and `map32::` selects `blobmap32::` — the
   scheme this script replaced ran `blobmap` twice and put `strmap` in the
   set/map shard by accident. Lib shards are therefore defined here as a map
   from **top-level module** to shard, and each shard runs its tests by exact
   name (`--exact`), never by substring.
2. An integration target (`crates/expanse/tests/*.rs`) can be added without a
   shard. Every such file must either be a matrix entry or carry a file-level
   `#![cfg(not(miri))]`.

Rules (each fatal):
- Every lib test (from `cargo test -p expanse-trie --lib -- --list`) is
  assigned to exactly one lib shard; `lib-rest` is the complement of the
  named shards, so a new module lands there rather than nowhere.
- Every module named in `LIB_SHARDS` has at least one test (no stale entries).
- The matrix `shard:` list in `nightly.yml` equals the lib shard names plus
  the integration targets that are not `#![cfg(not(miri))]`.
- Every entry in the matrix that is not a lib shard is an existing file under
  `crates/expanse/tests/`, or `capi-<name>` for a C ABI target
  `crates/expanse-capi/tests/<name>.rs`.
- The `capi-` entries of the matrix equal `CAPI_SHARDS`, and each names an
  existing file that is not file-level `#![cfg(not(miri))]`.

Tier 1 (per-PR, `ci.yml` job `miri`) is a matrix whose shards carry libtest
*substring* filters, written out again in `scripts/gate.sh` and `AGENTS.md`
§5 as one unsharded command. Rules (each fatal):
- The `miri` job declares `name: <prefix> (${{ matrix.shard }})` and a positive
  integer `timeout-minutes`.
- The shards are named `1 of N` .. `N of N`, and no filter word is in two.
- The union of the shards' filter words equals the `gate.sh` list and the
  `AGENTS.md` list.
- Every lib test any filter word selects is selected by exactly one shard,
  every shard selects a test, and every filter word matches a test.
- The `ablation_` step's `if: matrix.shard == '...'` names a shard.

With `--check-margin`, queries the `N` most recent consecutive full `ci.yml`
runs on `main` (default: 10 runs, skipping `push-verified` fast-lane-only push
runs via `release_ci_gate.classify`) through `check-suites/{id}/check-runs` and
fails closed if fewer than `N` full runs exist, if any Tier-1 Miri shard did
not conclude `success` (including `cancelled` at the timeout), or if any shard's
wall-clock duration (`completed_at - started_at`) leaves less than
`--min-margin-seconds` (default: 180 s = 3 min) below `ci.yml`'s
`timeout-minutes` (#1641).

Usage:
  python3 scripts/check_miri_shards.py                 # census (runs cargo)
  python3 scripts/check_miri_shards.py --list-file F   # census from a saved --list
  python3 scripts/check_miri_shards.py --select SHARD  # print the exact test
                                                       # names of a lib shard,
                                                       # reading `--list` output
                                                       # on stdin (used by the
                                                       # workflow)
  python3 scripts/check_miri_shards.py --check-margin [--repo OWNER/NAME]
                                       [--branch main] [--runs 10]
                                       [--min-margin-seconds 180]
  python3 scripts/check_miri_shards.py --self-test
"""

from __future__ import annotations

import argparse
from datetime import datetime
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
NIGHTLY = ROOT / ".github" / "workflows" / "nightly.yml"
CI = ROOT / ".github" / "workflows" / "ci.yml"
GATE = ROOT / "scripts" / "gate.sh"
AGENTS = ROOT / "AGENTS.md"
TESTS_DIR = ROOT / "crates" / "expanse" / "tests"

# Top-level lib module -> shard. Anything not listed runs in `lib-rest`.
# Sizing reference: a full run on a 5 GHz core (docs/CI.md §5, Tier 3).
LIB_SHARDS: dict[str, list[str]] = {
    "lib-cursor": ["cursor", "cursor32"],
    "lib-set": ["set", "set32"],
    "lib-map": ["map", "map32"],
    "lib-sync": ["sync"],
    # Its own shard: with `sync` it ran past the 180-minute job budget
    # (docs/CI.md §5, Tier 3).
    "lib-sync32": ["sync32"],
    "lib-blobmap-bits": ["blobmap", "bits"],
    # Split from `lib-rest`, which ran past the 180-minute job budget once
    # these two modules' joined-writer validation tests landed (docs/CI.md §5,
    # Tier 3).
    "lib-strmap": ["strmap"],
    "lib-bytesmap": ["bytesmap"],
}
REST_SHARD = "lib-rest"

# C ABI integration targets (`crates/expanse-capi/tests/<name>.rs`) the nightly
# lane runs whole, as the matrix entry `capi-<name>`. Declared rather than
# discovered: most of that crate's targets drive the `Judy*` drop-in or the
# shared containers' threaded paths, and the three single-threaded shared-map
# targets run per PR (`ci.yml`, job `miri`). A target belongs here when its
# handles' `Box` round trips and raw out-pointer writes are reached by no
# other Miri lane.
CAPI_TESTS_DIR = ROOT / "crates" / "expanse-capi" / "tests"
CAPI_PREFIX = "capi-"
CAPI_SHARDS: list[str] = ["test_dnsmap_capi"]

FILE_LEVEL_NOT_MIRI = re.compile(r"^#!\[cfg\(not\(miri\)\)\]", re.M)
SHARD_LINE = re.compile(r"^\s*shard:\s*\[([^\]]*)\]", re.M)


def parse_list_output(text: str) -> list[str]:
    """Names from `cargo test -- --list` (`path::to::test: test` lines)."""
    return [ln[: -len(": test")] for ln in text.splitlines() if ln.endswith(": test")]


def module_of(test_name: str) -> str:
    return test_name.split("::", 1)[0]


def shard_of(test_name: str) -> str:
    mod = module_of(test_name)
    for shard, mods in LIB_SHARDS.items():
        if mod in mods:
            return shard
    return REST_SHARD


def assign(tests: list[str]) -> dict[str, list[str]]:
    out: dict[str, list[str]] = {s: [] for s in [*LIB_SHARDS, REST_SHARD]}
    for t in tests:
        out[shard_of(t)].append(t)
    return out


def matrix_shards(nightly_text: str) -> list[str]:
    m = SHARD_LINE.search(nightly_text)
    if not m:
        raise RuntimeError("nightly.yml: no `shard: [...]` matrix line found")
    return [s.strip() for s in m.group(1).split(",") if s.strip()]


def integration_targets(tests_dir: Path) -> tuple[list[str], list[str]]:
    """(miri-runnable targets, file-level not(miri) targets)."""
    runnable, excluded = [], []
    for f in sorted(tests_dir.glob("*.rs")):
        if FILE_LEVEL_NOT_MIRI.search(f.read_text(encoding="utf-8")):
            excluded.append(f.stem)
        else:
            runnable.append(f.stem)
    return runnable, excluded


def capi_census(actual: list[str], capi_dir: Path, capi_shards: list[str]) -> list[str]:
    """The matrix's `capi-` entries against the declared C ABI targets."""
    errors: list[str] = []
    listed = [s[len(CAPI_PREFIX) :] for s in actual if s.startswith(CAPI_PREFIX)]
    for name in capi_shards:
        f = capi_dir / f"{name}.rs"
        if not f.exists():
            errors.append(f"CAPI_SHARDS names `{name}` but crates/expanse-capi/tests/{name}.rs does not exist")
        elif FILE_LEVEL_NOT_MIRI.search(f.read_text(encoding="utf-8")):
            errors.append(f"CAPI_SHARDS lists `{name}`, which is `#![cfg(not(miri))]` and cannot run")
        if name not in listed:
            errors.append(f"nightly.yml matrix is missing C ABI target `{CAPI_PREFIX}{name}`")
    for name in listed:
        if name not in capi_shards:
            errors.append(f"nightly.yml matrix names `{CAPI_PREFIX}{name}`, which CAPI_SHARDS does not declare")
    return errors


def census(
    tests: list[str],
    nightly_text: str,
    tests_dir: Path,
    capi_dir: Path | None = None,
    capi_shards: list[str] | None = None,
) -> list[str]:
    errors: list[str] = []
    by_shard = assign(tests)

    # Each test in exactly one shard is structural in `assign`; what can rot
    # is the module map itself.
    present = {module_of(t) for t in tests}
    for shard, mods in LIB_SHARDS.items():
        for mod in mods:
            if mod not in present:
                errors.append(f"{shard}: module `{mod}` has no tests — stale LIB_SHARDS entry")
    seen: dict[str, str] = {}
    for shard, mods in LIB_SHARDS.items():
        for mod in mods:
            if mod in seen:
                errors.append(f"module `{mod}` listed in both {seen[mod]} and {shard}")
            seen[mod] = shard
    for shard, names in by_shard.items():
        if not names:
            errors.append(f"{shard}: selects no tests")

    runnable, _excluded = integration_targets(tests_dir)
    expected = [*LIB_SHARDS, REST_SHARD, *runnable]
    actual = matrix_shards(nightly_text)
    for s in expected:
        if s not in actual:
            kind = "lib shard" if s.startswith("lib-") else "integration target"
            errors.append(f"nightly.yml matrix is missing {kind} `{s}`")
    errors += capi_census(
        actual,
        CAPI_TESTS_DIR if capi_dir is None else capi_dir,
        CAPI_SHARDS if capi_shards is None else capi_shards,
    )
    for s in actual:
        if s.startswith(CAPI_PREFIX):
            continue
        if s.startswith("lib-") and s not in (*LIB_SHARDS, REST_SHARD):
            errors.append(f"nightly.yml matrix names unknown lib shard `{s}`")
        elif not s.startswith("lib-") and not (tests_dir / f"{s}.rs").exists():
            errors.append(f"nightly.yml matrix names `{s}` but crates/expanse/tests/{s}.rs does not exist")
        elif not s.startswith("lib-") and s not in runnable:
            errors.append(f"nightly.yml matrix lists `{s}`, which is `#![cfg(not(miri))]` and cannot run")
    return errors


TIER1_JOB = re.compile(r"^  miri:\n(.*?)(?=^  \S)", re.M | re.S)
TIER1_NAME = re.compile(r"^\s*name:\s*(.+?)\s*\(\$\{\{\s*matrix\.shard\s*\}\}\)\s*$", re.M)
TIER1_TIMEOUT = re.compile(r"^\s*timeout-minutes:\s*(\d+)\s*$", re.M)
TIER1_SHARD = re.compile(r'^\s*- shard:\s*(.+?)\s*\n\s*filter:\s*"([^"]*)"', re.M)
TIER1_ABLATION_IF = re.compile(r"^\s*if:\s*matrix\.shard\s*==\s*'([^']*)'", re.M)
# The unsharded Tier-1 command in gate.sh and AGENTS.md: the `--lib --` form
# with no `--features`, continued over backslash-newlines.
TIER1_CMD = re.compile(r"cargo miri test -p expanse-trie --lib -- ((?:[^\n\\]|\\\n)*)")

DEFAULT_REPO = "orieg/expanse"
DEFAULT_BRANCH = "main"
# Ten consecutive full `ci.yml` runs on `main`: spans multiple slow-SKU
# `ubuntu-26.04` placements (4 slow-SKU shard-3 runs > 900 s appeared in the
# latest 10 full runs measured for #1641, docs/CI.md §5).
DEFAULT_MARGIN_RUNS = 10
# Three minutes (180 s = 15% of the 20-minute / 1,200 s job cap), leaving at
# most 1,020 s per shard. Observed across 31 consecutive full `main` runs
# (46132247236..47225471990): shard maxima 548 s, 729 s, 969 s, 846 s (worst
# headroom 231 s on shard 3). Trips while > 2 minutes of headroom remain before
# a shard hits the cancellation cliff.
DEFAULT_MIN_MARGIN_S = 180
RUNS_PER_PAGE = 30
CHECK_RUNS_PER_PAGE = 100
MAX_RUN_PAGES = 15
SHARD_SUFFIX_RE = re.compile(r"^(\d+) of (\d+)$")


def _tier1_body(ci_text: str) -> str:
    m = TIER1_JOB.search(ci_text)
    if not m:
        raise RuntimeError("ci.yml: no `miri:` job found")
    return m.group(1)


def tier1_job_spec(ci_text: str) -> tuple[str, int]:
    """(check-run name prefix, timeout_minutes) from ci.yml's `miri` job."""
    body = _tier1_body(ci_text)
    nm = TIER1_NAME.search(body)
    if not nm:
        raise RuntimeError("ci.yml: `miri` job has no `name: <prefix> (${{ matrix.shard }})` line")
    tm = TIER1_TIMEOUT.search(body)
    if not tm:
        raise RuntimeError("ci.yml: `miri` job has no integer `timeout-minutes:` line")
    timeout_min = int(tm.group(1))
    if timeout_min <= 0:
        raise RuntimeError(f"ci.yml: `miri` job `timeout-minutes` must be positive, found {timeout_min}")
    return nm.group(1), timeout_min


def tier1_shards(ci_text: str) -> tuple[list[tuple[str, list[str]]], list[str]]:
    """([(shard name, filter words)], ablation-step shard names) from ci.yml."""
    body = _tier1_body(ci_text)
    shards = [(name, words.split()) for name, words in TIER1_SHARD.findall(body)]
    if not shards:
        raise RuntimeError("ci.yml: the `miri` job has no `- shard:` / `filter:` matrix entries")
    return shards, TIER1_ABLATION_IF.findall(body)


def tier1_command_words(text: str, where: str) -> list[str]:
    m = TIER1_CMD.search(text)
    if not m:
        raise RuntimeError(f"{where}: no unsharded Tier-1 `cargo miri test -p expanse-trie --lib -- ...` command found")
    return m.group(1).replace("\\\n", " ").split()


def tier1_census(tests: list[str], ci_text: str, gate_text: str, agents_text: str) -> list[str]:
    errors: list[str] = []
    tier1_job_spec(ci_text)
    shards, ablation_ifs = tier1_shards(ci_text)
    names = [n for n, _ in shards]
    n = len(shards)
    if names != [f"{i} of {n}" for i in range(1, n + 1)]:
        errors.append(f"Tier-1 shards must be named `1 of {n}` .. `{n} of {n}` in order, found {names}")
    owner: dict[str, str] = {}
    for name, words in shards:
        for w in words:
            if w in owner:
                errors.append(f"Tier-1 filter `{w}` is in both `{owner[w]}` and `{name}`")
            owner.setdefault(w, name)
    union = set(owner)
    for where, text in (("scripts/gate.sh", gate_text), ("AGENTS.md", agents_text)):
        listed = set(tier1_command_words(text, where))
        for w in sorted(union - listed):
            errors.append(f"Tier-1 filter `{w}` is in ci.yml but not in {where}")
        for w in sorted(listed - union):
            errors.append(f"Tier-1 filter `{w}` is in {where} but in no ci.yml shard")
    for w in sorted(union):
        if not any(w in t for t in tests):
            errors.append(f"Tier-1 filter `{w}` matches no lib test — stale")
    for name, words in shards:
        if not any(w in t for t in tests for w in words):
            errors.append(f"Tier-1 shard `{name}` selects no tests")
    for t in tests:
        hit = [name for name, words in shards if any(w in t for w in words)]
        if len(hit) > 1:
            errors.append(f"Tier-1 test `{t}` is selected by shards {hit}")
    for a in ablation_ifs:
        if a not in names:
            errors.append(f"ci.yml `miri` step runs on shard `{a}`, which is not a Tier-1 shard")
    return errors


def cargo_list() -> list[str]:
    cp = subprocess.run(
        ["cargo", "test", "-q", "-p", "expanse-trie", "--lib", "--", "--list"],
        cwd=ROOT,
        capture_output=True,
        text=True,
    )
    if cp.returncode != 0:
        raise RuntimeError(f"cargo test --list failed ({cp.returncode}):\n{cp.stderr}")
    return parse_list_output(cp.stdout)


def _parse_iso_utc(ts: str | None) -> tuple[datetime | None, str | None]:
    if not ts or not isinstance(ts, str):
        return None, f"missing timestamp ({ts!r})"
    norm = ts[:-1] + "+00:00" if ts.endswith("Z") else ts
    try:
        dt = datetime.fromisoformat(norm)
    except ValueError as exc:
        return None, f"malformed ISO-8601 timestamp {ts!r}: {exc}"
    if dt.tzinfo is None:
        return None, f"timestamp lacks UTC offset ({ts!r})"
    return dt, None


def evaluate_tier1_margin(
    classified_runs: list[tuple[dict, str, list[dict]]],
    *,
    name_prefix: str,
    timeout_s: int,
    required_runs: int,
    min_margin_s: int,
) -> tuple[list[str], list[dict]]:
    """Pure margin gate over newest-first `(run, cls, check_runs)` records.

    Returns `(errors, run_summaries)`. Fails closed when:
      - `required_runs < 1` or `min_margin_s` is outside `[0, timeout_s)`,
      - fewer than `required_runs` `"full"` runs are present (`"partial"` and
        `"pending"` runs do not satisfy the window),
      - a full run has no Tier-1 Miri check-runs or an incomplete `1 of k` ..
        `k of k` shard partition,
      - any shard did not complete with `conclusion == "success"`, or
      - any shard's `completed_at - started_at` leaves `< min_margin_s` below
        `timeout_s`.
    """
    if required_runs < 1:
        return [f"--runs must be >= 1, got {required_runs}"], []
    if timeout_s <= 0:
        return [f"timeout_s must be > 0, got {timeout_s}"], []
    if min_margin_s < 0 or min_margin_s >= timeout_s:
        return [f"--min-margin-seconds must be in [0, {timeout_s}), got {min_margin_s}"], []

    full = [(run, crs) for run, cls, crs in classified_runs if cls == "full"][:required_runs]
    if len(full) < required_runs:
        partial_n = sum(1 for _, cls, _ in classified_runs if cls == "partial")
        pending_n = sum(1 for _, cls, _ in classified_runs if cls == "pending")
        return [
            f"need {required_runs} consecutive full ci.yml run(s), found {len(full)} "
            f"(skipped {partial_n} partial fast-lane run(s) and {pending_n} pending run(s))"
        ], []

    errors: list[str] = []
    summaries: list[dict] = []
    prefix_open = f"{name_prefix} ("
    ceiling_s = timeout_s - min_margin_s

    for run, crs in full:
        rid = run.get("id")
        sha = str(run.get("head_sha") or "")[:8]
        event = str(run.get("event") or "?")
        ident = f"run {rid} ({sha}, {event})"

        matched: list[tuple[str, dict]] = []
        for cr in crs:
            cname = str(cr.get("name") or "")
            if cname.startswith(prefix_open) and cname.endswith(")"):
                shard = cname[len(prefix_open) : -1]
                matched.append((shard, cr))

        if not matched:
            errors.append(f"{ident}: full ci.yml run has no `{name_prefix} (...)` check-runs")
            continue

        seen_shards: dict[str, dict] = {}
        totals: set[int] = set()
        bad_names = False
        for shard, cr in matched:
            if shard in seen_shards:
                errors.append(f"{ident}: duplicate check-run for shard `{shard}`")
                bad_names = True
                continue
            seen_shards[shard] = cr
            sm = SHARD_SUFFIX_RE.match(shard)
            if not sm:
                errors.append(f"{ident}: shard `{shard}` is not in `<i of k>` form")
                bad_names = True
            else:
                totals.add(int(sm.group(2)))

        if bad_names:
            continue
        if len(totals) != 1:
            errors.append(f"{ident}: inconsistent shard denominators {sorted(totals)} in {sorted(seen_shards)}")
            continue
        k = next(iter(totals))
        expected = [f"{i} of {k}" for i in range(1, k + 1)]
        if sorted(seen_shards) != sorted(expected):
            missing = [s for s in expected if s not in seen_shards]
            extra = [s for s in seen_shards if s not in expected]
            errors.append(f"{ident}: incomplete shard set (missing {missing}, unexpected {extra})")
            continue

        shard_rows: list[tuple[str, str, int | None, int | None]] = []
        for shard in expected:
            cr = seen_shards[shard]
            status = cr.get("status")
            conc = cr.get("conclusion")
            t0, e0 = _parse_iso_utc(cr.get("started_at"))
            t1, e1 = _parse_iso_utc(cr.get("completed_at"))
            dur_s: int | None = None
            margin_s: int | None = None
            ts_err = e0 or e1
            if t0 is not None and t1 is not None:
                raw = int(round((t1 - t0).total_seconds()))
                if raw >= 0:
                    dur_s = raw
                    margin_s = timeout_s - dur_s
                else:
                    ts_err = f"completed_at precedes started_at ({raw}s)"

            if status != "completed" or conc != "success":
                dur_note = f" after {dur_s}s" if dur_s is not None else ""
                errors.append(
                    f"{ident} shard `{shard}`: status={status!r}, conclusion={conc!r}{dur_note} "
                    "(must complete with 'success'; a job hitting timeout-minutes ends 'cancelled')"
                )
            elif dur_s is None or margin_s is None:
                errors.append(
                    f"{ident} shard `{shard}`: missing or inverted timestamps ({ts_err}; "
                    f"started_at={cr.get('started_at')!r}, completed_at={cr.get('completed_at')!r})"
                )
            elif margin_s < min_margin_s:
                errors.append(
                    f"{ident} shard `{shard}`: took {dur_s}s of {timeout_s}s limit "
                    f"(margin {margin_s}s < required {min_margin_s}s; ceiling {ceiling_s}s)"
                )
            shard_rows.append((shard, str(conc), dur_s, margin_s))

        summaries.append({"id": rid, "sha": sha, "event": event, "shards": shard_rows})

    return errors, summaries


def fetch_classified_main_runs(
    repo: str,
    branch: str,
    required_runs: int,
) -> tuple[list[tuple[dict, str, list[dict]]], int]:
    """Fetch completed `ci.yml` runs on `branch` until `required_runs` full runs are collected.

    Uses `release_ci_gate` for transient-5xx retry and `full`/`partial`
    classification, and queries `check-suites/{id}/check-runs` rather than
    `actions/runs/{id}/jobs`: on a 73-job `ci.yml` run, `/jobs` hydrates all
    ~1,500 step records and returns HTTP 502 even at `per_page=10`, whereas
    `check-runs` omits step arrays and returns byte-identical job conclusions
    and timestamps in one page.
    """
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import release_ci_gate as rcg

    collected: list[tuple[dict, str, list[dict]]] = []
    full_count = 0
    pages_read = 0
    for page in range(1, MAX_RUN_PAGES + 1):
        raw = rcg._gh([
            "api",
            f"repos/{repo}/actions/workflows/{rcg.WORKFLOW}/runs"
            f"?branch={branch}&status=completed&per_page={RUNS_PER_PAGE}&page={page}",
        ])
        body = json.loads(raw)
        runs = body.get("workflow_runs") or []
        pages_read += 1
        if not runs:
            break
        for run in runs:
            cs_id = run.get("check_suite_id")
            if not cs_id:
                raise RuntimeError(f"run {run.get('id')} has no check_suite_id")
            crs = [
                cr
                for p in rcg._pages(
                    f"repos/{repo}/check-suites/{cs_id}/check-runs"
                    f"?filter=latest&per_page={CHECK_RUNS_PER_PAGE}"
                )
                for cr in p.get("check_runs", [])
            ]
            cls = rcg.classify(run, crs)
            collected.append((run, cls, crs))
            if cls == "full":
                full_count += 1
                if full_count >= required_runs:
                    return collected, pages_read
        if len(runs) < RUNS_PER_PAGE:
            break
    return collected, pages_read


def run_margin_check(
    repo: str,
    branch: str,
    required_runs: int,
    min_margin_s: int,
    ci_text: str,
) -> int:
    try:
        name_prefix, timeout_min = tier1_job_spec(ci_text)
    except RuntimeError as exc:
        print(f"::error::check_miri_shards.py: {exc}")
        return 1
    timeout_s = timeout_min * 60
    ceiling_s = timeout_s - min_margin_s

    try:
        classified, pages_read = fetch_classified_main_runs(repo, branch, required_runs)
    except (RuntimeError, json.JSONDecodeError, KeyError) as exc:
        print(
            f"::error::check_miri_shards.py: cannot read {branch} ci.yml runs from {repo} ({exc}) "
            "-- failing closed"
        )
        return 1

    errors, summaries = evaluate_tier1_margin(
        classified,
        name_prefix=name_prefix,
        timeout_s=timeout_s,
        required_runs=required_runs,
        min_margin_s=min_margin_s,
    )
    partial_n = sum(1 for _, cls, _ in classified if cls == "partial")
    print(
        f"Tier-1 Miri shard margin check on {repo}@{branch}: "
        f"limit={timeout_s}s ({timeout_min}m), required_margin={min_margin_s}s, "
        f"ceiling={ceiling_s}s, window={len(summaries)}/{required_runs} full run(s) "
        f"(scanned {len(classified)} completed run(s) across {pages_read} page(s), "
        f"skipped {partial_n} partial fast-lane run(s))"
    )
    for row in summaries:
        cells = ", ".join(
            f"{sh}: {dur}s (margin {mg}s)" if dur is not None else f"{sh}: {conc}"
            for sh, conc, dur, mg in row["shards"]
        )
        print(f"  run {row['id']} ({row['sha']}, {row['event']:<17}) -> {cells}")

    if summaries:
        by_shard: dict[str, list[int]] = {}
        for row in summaries:
            for sh, conc, dur, _mg in row["shards"]:
                if conc == "success" and dur is not None:
                    by_shard.setdefault(sh, []).append(dur)
        for sh, durs in by_shard.items():
            sd = sorted(durs)
            med = sd[len(sd) // 2]
            worst = max(sd)
            print(
                f"  summary {sh:<8}: n={len(sd)} min={min(sd)}s median={med}s "
                f"max={worst}s worst_margin={timeout_s - worst}s"
            )

    if errors:
        for e in errors:
            print(f"::error::check_miri_shards.py: {e}")
        print(f"check_miri_shards.py --check-margin: {len(errors)} fatal finding(s)")
        return 1
    print(
        f"check_miri_shards.py --check-margin: all shards across {len(summaries)} consecutive "
        f"full `{branch}` runs stayed >= {min_margin_s}s below the {timeout_s}s limit; ok"
    )
    return 0


def self_test() -> None:
    tests = [
        "cursor::tests::a",
        "cursor32::tests::b",
        "set::tests::c",
        "map::tests::d",
        "set32::tests::e",
        "map32::tests::f",
        "sync::tests::g",
        "sync32::tests::h",
        "blobmap::tests::i",
        "bits::tests::j",
        "strmap::tests::k",
        "bytesmap::tests::l",
        "mutate_map::tests::m",
        "blobmap32::tests::n",
        "leaf::tests::o",
    ]
    # The motivating defect: substring filters put strmap/bytesmap/mutate_map in
    # the set/map shard and blobmap32 in it too, and ran blobmap twice. By
    # module strmap and bytesmap have shards of their own, mutate_map and
    # blobmap32 are `lib-rest`, and blobmap is in one shard only.
    by = assign(tests)
    assert shard_of("strmap::tests::k") == "lib-strmap"
    assert shard_of("bytesmap::tests::l") == "lib-bytesmap"
    assert shard_of("mutate_map::tests::m") == REST_SHARD
    assert shard_of("blobmap32::tests::n") == REST_SHARD
    assert sum("blobmap::tests::i" in v for v in by.values()) == 1
    assert sorted(sum(by.values(), [])) == sorted(tests), "every test in exactly one shard"

    import tempfile

    with tempfile.TemporaryDirectory() as td:
        d = Path(td)
        (d / "linearizability.rs").write_text("fn main(){}\n")
        (d / "proptest_model.rs").write_text("//! doc\n#![cfg(not(miri))]\n")
        good_yaml = "    shard: [lib-cursor, lib-set, lib-map, lib-sync, lib-sync32, lib-blobmap-bits, lib-strmap, lib-bytesmap, lib-rest, linearizability]\n"
        assert census(tests, good_yaml, d, d, []) == [], census(tests, good_yaml, d, d, [])

        # 1. New integration file with no shard and no not(miri) gate → fatal.
        (d / "test_new_thing.rs").write_text("#[test] fn t(){}\n")
        errs = census(tests, good_yaml, d, d, [])
        assert any("missing integration target `test_new_thing`" in e for e in errs), errs
        (d / "test_new_thing.rs").unlink()

        # 2. Matrix names a file that does not exist → fatal.
        errs = census(tests, good_yaml.replace("linearizability", "linearizability, ghost"), d, d, [])
        assert any("ghost.rs does not exist" in e for e in errs), errs

        # 3. Matrix lists a not(miri) target → fatal.
        errs = census(tests, good_yaml.replace("linearizability", "linearizability, proptest_model"), d, d, [])
        assert any("proptest_model" in e and "cannot run" in e for e in errs), errs

        # 4. Matrix drops a lib shard → fatal.
        errs = census(tests, good_yaml.replace("lib-sync, ", ""), d, d, [])
        assert any("missing lib shard `lib-sync`" in e for e in errs), errs

        # 5. Stale module in the map → fatal.
        errs = census([t for t in tests if not t.startswith("cursor32::")], good_yaml, d, d, [])
        assert any("`cursor32` has no tests" in e for e in errs), errs

        # 7. C ABI targets: the matrix's `capi-` entries equal the declared
        # list, each a file that Miri can run. One control per clause.
        c = d / "capi"
        c.mkdir()
        (c / "test_x_capi.rs").write_text("#[test] fn t(){}\n")
        (c / "test_gated_capi.rs").write_text("#![cfg(not(miri))]\n")
        capi_yaml = good_yaml.replace("linearizability]", "linearizability, capi-test_x_capi]")
        assert census(tests, capi_yaml, d, c, ["test_x_capi"]) == []
        assert census(tests, good_yaml, d, c, []) == []
        errs = census(tests, good_yaml, d, c, ["test_x_capi"])
        assert any("missing C ABI target `capi-test_x_capi`" in e for e in errs), errs
        errs = census(tests, capi_yaml, d, c, [])
        assert any("`capi-test_x_capi`, which CAPI_SHARDS does not declare" in e for e in errs), errs
        errs = census(tests, capi_yaml.replace("test_x_capi", "test_ghost_capi"), d, c, ["test_ghost_capi"])
        assert any("test_ghost_capi.rs does not exist" in e for e in errs), errs
        errs = census(tests, capi_yaml.replace("test_x_capi", "test_gated_capi"), d, c, ["test_gated_capi"])
        assert any("test_gated_capi" in e and "cannot run" in e for e in errs), errs
        # The declared list names real files in this checkout.
        assert capi_census([CAPI_PREFIX + n for n in CAPI_SHARDS], CAPI_TESTS_DIR, CAPI_SHARDS) == []

        # 6. Matrix line absent → loud failure, not a pass.
        try:
            census(tests, "steps: []\n", d, d, [])
        except RuntimeError as e:
            assert "no `shard:" in str(e)
        else:
            raise AssertionError("missing matrix line must raise")

    # --select output is exact names, one per line, for the named shard only.
    sel = select(tests, "lib-blobmap-bits")
    assert sel == ["blobmap::tests::i", "bits::tests::j"], sel
    assert select(tests, REST_SHARD) == [
        "mutate_map::tests::m",
        "blobmap32::tests::n",
        "leaf::tests::o",
    ]
    # A shard whose modules are all gated off Miri selects nothing; that is
    # reported, not fatal (the workflow warns and skips).
    assert select([t for t in tests if not t.startswith("sync::")], "lib-sync") == []
    assert select(tests, "lib-sync") == ["sync::tests::g"]
    assert select(tests, "lib-sync32") == ["sync32::tests::h"]
    assert select(tests, "lib-strmap") == ["strmap::tests::k"]
    assert select(tests, "lib-bytesmap") == ["bytesmap::tests::l"]
    # Tier 1. A test two shards select, a filter word the other lists lack,
    # a stale word, a misnamed shard, a dangling ablation `if:`, and a missing
    # `name` or `timeout-minutes` on `miri:` are each fatal on their own.
    t1 = ["map::tests::compact_a", "map::tests::occ_engine_x", "blobmap::tests::deferred_y", "leaf::tests::z"]
    ci = (
        "jobs:\n  miri:\n"
        "    name: Safety / Tier 1 Miri Fast Smoke (${{ matrix.shard }})\n"
        "    timeout-minutes: 20\n"
        "    strategy:\n      matrix:\n        include:\n"
        '          - shard: 1 of 2\n            filter: "map::tests::compact_ leaf::"\n'
        '          - shard: 2 of 2\n            filter: "map::tests::occ_engine_x blobmap::tests::deferred"\n'
        "    steps:\n      - name: ab\n        if: matrix.shard == '2 of 2'\n  next:\n    x: 1\n"
    )
    assert tier1_job_spec(ci) == ("Safety / Tier 1 Miri Fast Smoke", 20)
    # Also check the real ci.yml resolves cleanly.
    live_prefix, live_timeout = tier1_job_spec(CI.read_text(encoding="utf-8"))
    assert live_prefix == "Safety / Tier 1 Miri Fast Smoke" and live_timeout > 0
    cmd = "cargo miri test -p expanse-trie --lib -- leaf:: map::tests::compact_ \\\n  map::tests::occ_engine_x blobmap::tests::deferred\n"
    assert tier1_census(t1, ci, cmd, cmd) == [], tier1_census(t1, ci, cmd, cmd)
    errs = tier1_census(t1, ci.replace('"map::tests::occ_engine_x blob', '"map:: blob'), cmd.replace("occ_engine_x", "occ_engine_x map::"), cmd.replace("occ_engine_x", "occ_engine_x map::"))
    assert any("`map::tests::compact_a` is selected by shards" in e for e in errs), errs
    errs = tier1_census(t1, ci, cmd.replace(" leaf::", ""), cmd)
    assert any("`leaf::` is in ci.yml but not in scripts/gate.sh" in e for e in errs), errs
    errs = tier1_census(t1, ci, cmd, cmd.replace("leaf::", "leaf:: node::"))
    assert any("`node::` is in AGENTS.md but in no ci.yml shard" in e for e in errs), errs
    errs = tier1_census([x for x in t1 if not x.startswith("leaf")], ci, cmd, cmd)
    assert any("`leaf::` matches no lib test" in e for e in errs), errs
    errs = tier1_census(t1, ci.replace("shard: 2 of 2", "shard: 2 of 3"), cmd, cmd)
    assert any("must be named" in e for e in errs), errs
    errs = tier1_census(t1, ci.replace("== '2 of 2'", "== '3 of 3'"), cmd, cmd)
    assert any("shard `3 of 3`, which is not a Tier-1 shard" in e for e in errs), errs
    for broken_ci, needle in (
        ("jobs:\n  lint:\n    x: 1\n", "no `miri:` job"),
        (ci.replace("    timeout-minutes: 20\n", ""), "no integer `timeout-minutes:`"),
        (ci.replace("timeout-minutes: 20", "timeout-minutes: 0"), "must be positive"),
        (ci.replace("    name: Safety / Tier 1 Miri Fast Smoke (${{ matrix.shard }})\n", ""), "no `name:"),
    ):
        try:
            tier1_census(t1, broken_ci, cmd, cmd)
        except RuntimeError as e:
            assert needle in str(e), (needle, str(e))
        else:
            raise AssertionError(f"broken ci.yml ({needle}) must raise")

    # Tier-1 margin check (#1641): pure evaluation + fail-closed cases.
    pfx = "Safety / Tier 1 Miri Fast Smoke"

    def mk_cr(shard: str, dur_s: int, conc: str = "success", status: str = "completed") -> dict:
        mm, ss = divmod(dur_s, 60)
        return {
            "name": f"{pfx} ({shard})",
            "status": status,
            "conclusion": conc,
            "started_at": "2026-12-03T10:00:00Z",
            "completed_at": f"2026-12-03T10:{mm:02d}:{ss:02d}Z",
        }

    def mk_run(rid: int, cls: str, durs: tuple[int, int], conc_2: str = "success") -> tuple[dict, str, list[dict]]:
        r = {"id": rid, "head_sha": f"{rid:08x}deadbeef", "event": "push"}
        if cls == "partial":
            return r, "partial", [mk_cr("1 of 2", 0, conc="skipped"), mk_cr("2 of 2", 0, conc="skipped")]
        return r, cls, [mk_cr("1 of 2", durs[0]), mk_cr("2 of 2", durs[1], conc=conc_2)]

    # 1. Partial fast-lane runs are skipped; 3 full runs within 1200 - 180 = 1020 s pass,
    #    including exact boundary 1020 s (margin == 180 s).
    window_ok = [
        mk_run(105, "partial", (0, 0)),
        mk_run(104, "full", (420, 1020)),
        mk_run(103, "partial", (0, 0)),
        mk_run(102, "full", (510, 890)),
        mk_run(101, "full", (390, 760)),
    ]
    errs, sums = evaluate_tier1_margin(
        window_ok, name_prefix=pfx, timeout_s=1200, required_runs=3, min_margin_s=180
    )
    assert errs == [] and [s["id"] for s in sums] == [104, 102, 101], (errs, sums)

    # 2. 1 second over ceiling (1021 s -> margin 179 s < 180 s) fails.
    errs, _ = evaluate_tier1_margin(
        [mk_run(104, "full", (420, 1021)), mk_run(102, "full", (510, 890))],
        name_prefix=pfx,
        timeout_s=1200,
        required_runs=2,
        min_margin_s=180,
    )
    assert any("margin 179s < required 180s" in e for e in errs), errs

    # 3. Cancelled shard (how Actions terminates a job at timeout-minutes) fails even if < ceiling.
    errs, _ = evaluate_tier1_margin(
        [mk_run(104, "full", (420, 900), conc_2="cancelled"), mk_run(102, "full", (510, 890))],
        name_prefix=pfx,
        timeout_s=1200,
        required_runs=2,
        min_margin_s=180,
    )
    assert any("conclusion='cancelled'" in e for e in errs), errs

    # 4. Fewer than `required_runs` full runs (partial runs must NEVER count as passing) fails closed.
    errs, _ = evaluate_tier1_margin(
        [mk_run(105, "partial", (0, 0)), mk_run(104, "full", (420, 600))],
        name_prefix=pfx,
        timeout_s=1200,
        required_runs=2,
        min_margin_s=180,
    )
    assert any("need 2 consecutive full ci.yml run(s), found 1" in e for e in errs), errs

    # 5. Incomplete shard partition (missing `2 of 2`) or zero Miri check-runs on a full run fails closed.
    r_missing = ({"id": 201, "head_sha": "11112222", "event": "schedule"}, "full", [mk_cr("1 of 2", 400)])
    errs, _ = evaluate_tier1_margin(
        [r_missing], name_prefix=pfx, timeout_s=1200, required_runs=1, min_margin_s=180
    )
    assert any("incomplete shard set" in e for e in errs), errs
    r_none = ({"id": 202, "head_sha": "33334444", "event": "schedule"}, "full", [])
    errs, _ = evaluate_tier1_margin(
        [r_none], name_prefix=pfx, timeout_s=1200, required_runs=1, min_margin_s=180
    )
    assert any("no `Safety / Tier 1 Miri Fast Smoke (...)` check-runs" in e for e in errs), errs

    # 6. Historical shard-count transition (e.g. `1..3 of 3` followed by `1..4 of 4`) passes when each run's
    #    own `1..k of k` partition is complete and within margin.
    r_4 = (
        {"id": 302, "head_sha": "aaaa1111", "event": "push"},
        "full",
        [mk_cr(f"{i} of 4", 500) for i in range(1, 5)],
    )
    r_3 = (
        {"id": 301, "head_sha": "bbbb2222", "event": "push"},
        "full",
        [mk_cr(f"{i} of 3", 600) for i in range(1, 4)],
    )
    errs, _ = evaluate_tier1_margin(
        [r_4, r_3], name_prefix=pfx, timeout_s=1200, required_runs=2, min_margin_s=180
    )
    assert errs == [], errs

    # 7. Missing/inverted timestamps and invalid CLI bounds fail closed.
    bad_ts = dict(mk_cr("1 of 2", 300), completed_at="2026-12-03T09:59:00Z")
    errs, _ = evaluate_tier1_margin(
        [({"id": 401, "head_sha": "cccc3333", "event": "push"}, "full", [bad_ts, mk_cr("2 of 2", 300)])],
        name_prefix=pfx,
        timeout_s=1200,
        required_runs=1,
        min_margin_s=180,
    )
    assert any("missing or inverted timestamps" in e for e in errs), errs
    errs, _ = evaluate_tier1_margin([], name_prefix=pfx, timeout_s=1200, required_runs=0, min_margin_s=180)
    assert errs and "--runs must be >= 1" in errs[0]
    errs, _ = evaluate_tier1_margin([], name_prefix=pfx, timeout_s=1200, required_runs=1, min_margin_s=1200)
    assert errs and "--min-margin-seconds must be in [0, 1200)" in errs[0]

    # 8. `run_margin_check` fails closed (exit 1) when `fetch_classified_main_runs` raises an API error.
    import contextlib
    import io

    _mod = sys.modules[__name__]
    _orig_fetch = _mod.fetch_classified_main_runs
    _mod.fetch_classified_main_runs = lambda repo, branch, n: (_ for _ in ()).throw(RuntimeError("HTTP 502"))
    buf = io.StringIO()
    try:
        with contextlib.redirect_stdout(buf):
            assert run_margin_check("o/r", "main", 2, 180, ci) == 1
    finally:
        _mod.fetch_classified_main_runs = _orig_fetch
    assert "::error::check_miri_shards.py:" in buf.getvalue() and "failing closed" in buf.getvalue(), buf.getvalue()

    print("check_miri_shards.py --self-test: ok")


def select(tests: list[str], shard: str) -> list[str]:
    if shard not in (*LIB_SHARDS, REST_SHARD):
        raise SystemExit(f"--select: `{shard}` is not a lib shard (lib shards: {', '.join([*LIB_SHARDS, REST_SHARD])})")
    return assign(tests)[shard]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--list-file", type=Path, help="saved `cargo test -- --list` output instead of running cargo")
    ap.add_argument("--select", metavar="SHARD", help="print the exact test names of a lib shard; reads `--list` output on stdin")
    ap.add_argument(
        "--check-margin",
        action="store_true",
        help="verify Tier-1 Miri shard job times over consecutive full `main` runs stay below timeout-minutes by the required margin",
    )
    ap.add_argument("--repo", default=DEFAULT_REPO, help=f"GitHub repository OWNER/NAME (default: {DEFAULT_REPO})")
    ap.add_argument("--branch", default=DEFAULT_BRANCH, help=f"branch whose full ci.yml runs are checked (default: {DEFAULT_BRANCH})")
    ap.add_argument("--runs", type=int, default=DEFAULT_MARGIN_RUNS, help=f"consecutive full runs required (default: {DEFAULT_MARGIN_RUNS})")
    ap.add_argument(
        "--min-margin-seconds",
        type=int,
        default=DEFAULT_MIN_MARGIN_S,
        help=f"minimum headroom below timeout-minutes required on every shard (default: {DEFAULT_MIN_MARGIN_S})",
    )
    args = ap.parse_args()

    if args.self_test:
        self_test()
        return 0
    if args.check_margin:
        return run_margin_check(
            args.repo,
            args.branch,
            args.runs,
            args.min_margin_seconds,
            CI.read_text(encoding="utf-8"),
        )
    if args.select:
        # The census runs on the native list; the workflow feeds this the
        # Miri-visible list, which is smaller (`sync::tests` is
        # `cfg(all(test, not(miri)))`, so `lib-sync` keeps only the other
        # `sync` test modules under the interpreter). An empty selection is therefore a legitimate
        # outcome of gating, not an error: print nothing and say so on stderr,
        # and let the workflow surface the skip as a warning annotation.
        names = select(parse_list_output(sys.stdin.read()), args.select)
        if not names:
            print(f"--select {args.select}: no tests visible to this build", file=sys.stderr)
        else:
            print("\n".join(names))
        return 0

    tests = parse_list_output(args.list_file.read_text()) if args.list_file else cargo_list()
    errors = census(tests, NIGHTLY.read_text(encoding="utf-8"), TESTS_DIR)
    errors += tier1_census(
        tests,
        CI.read_text(encoding="utf-8"),
        GATE.read_text(encoding="utf-8"),
        AGENTS.read_text(encoding="utf-8"),
    )
    by = assign(tests)
    for shard in [*LIB_SHARDS, REST_SHARD]:
        mods = sorted({module_of(t) for t in by[shard]})
        print(f"  {shard:<18} {len(by[shard]):3d} tests  modules: {', '.join(mods)}")
    if errors:
        for e in errors:
            print(f"::error::check_miri_shards.py: {e}")
        print(f"check_miri_shards.py: {len(errors)} fatal finding(s)")
        return 1
    shards, _ = tier1_shards(CI.read_text(encoding="utf-8"))
    for name, words in shards:
        picked = [t for t in tests if any(w in t for w in words)]
        print(f"  Tier-1 {name:<11} {len(picked):3d} tests  filters: {' '.join(words)}")
    print(
        f"check_miri_shards.py: {len(tests)} lib tests in {len(LIB_SHARDS) + 1} shards, integration targets covered, "
        f"{len(CAPI_SHARDS)} C ABI target(s) listed; Tier-1 shards partition their filter; ok"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
