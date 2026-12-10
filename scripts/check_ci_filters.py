#!/usr/bin/env python3
"""Exercise `ci.yml`'s path filters against a golden change-set -> job-set table.

The filters in `.github/workflows/ci.yml` decide which jobs run for a given
diff. Until this script existed they were *asserted* and never *exercised*:
every defect in them (#620, #671, and the batch this file was written for) was
found by accident, after the fact, on a PR that had already merged.

This is a gross-breakage tripwire, not a picomatch reimplementation -- the same
framing as `check_chart_layout.py`. It implements the subset of glob syntax the
workflow actually uses (`**`, `*`, `?`, literals, `!` exclusions) under
dorny/paths-filter's `some-with-excludes` quantifier, and evaluates the `||`
chains in each job's `if:`. A pattern form that appears in `ci.yml` and is not
in that subset is a hard error, never a silent mismatch (AGENTS.md 8.1).

Checks, each with `--self-test` coverage (4 and 5 are the job-diff lane: every
job's closed selection must run, and real edits of `ci.yml` go through the
differ; see `JOBDIFF_CASES`):

  1. `check_golden_table`   -- the change-set -> job-set cases below.
  2. `check_outputs_consumed` -- every declared `detect-changes` output is read
     by at least one job's `if:`. A filter nobody consumes is a lie: the `docs`
     filter was declared, documented in `docs/CI.md` as gating `docs-lint`, and
     read by zero jobs.
  3. `check_if_shape`       -- every job except the declared unconditional ones
     carries an `if:`, and every term in it is one this evaluator understands.
  4. `check_selected_jobs_can_run` -- selecting any job selects what it needs,
     and every selected job runs.
  5. `check_jobdiff_cases` -- the job-diff golden table.

Run:  python3 scripts/check_ci_filters.py [--self-test]
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

try:
    import yaml
except ImportError:  # pragma: no cover - CI always has it
    print("::error::PyYAML is required by check_ci_filters.py", file=sys.stderr)
    raise

sys.path.insert(0, str(Path(__file__).resolve().parent))

from ci_job_diff import close_over_needs, diff_jobs  # noqa: E402

REPO_ROOT = Path(__file__).resolve().parent.parent
CI_YML = REPO_ROOT / ".github" / "workflows" / "ci.yml"

# Jobs that must NOT carry an `if:`. Maintained here rather than inferred, so
# that making a fourth job unconditional is a reviewed line in a diff.
#   detect-changes -- computes the filters every other `if:` reads.
#   docs-lint      -- its hygiene sweep reads `git ls-files`, i.e. the whole
#                     tree, so a diff-scoped filter cannot bound it.
#   ci-gate        -- the rollup; runs `always()`.
UNCONDITIONAL_JOBS = frozenset({"detect-changes", "docs-lint", "ci-gate"})

# The slow lanes wait for this job (`needs: [..., fast-lane]`): it runs only
# once lint and docs-lint have passed, and never on a draft pull request or on
# a push to main that lands a tree CI already passed in full. Its `if:` reads job results and event fields rather than filter
# outputs, so it is checked by `check_fast_lane`, not `evaluate_if`.
FAST_LANE_JOB = "fast-lane"
# The jobs that run before (or regardless of) the fast lane. Every other job
# must list FAST_LANE_JOB in its `needs`, or it bypasses the gate and takes a
# runner on every draft, every push to main and every run whose lint failed.
FAST_LANE_EXEMPT = frozenset({"detect-changes", "lint", "docs-lint", FAST_LANE_JOB, "ci-gate"})
# Clauses the fast lane's `if:` must carry; each is one of its three purposes.
FAST_LANE_CLAUSES = (
    "needs.docs-lint.result == 'success'",
    "(github.event_name != 'push' || !(needs.detect-changes.outputs.push-verified == 'true'))",
    "!github.event.pull_request.draft",
)


def job_needs(body) -> list[str]:
    needs = (body or {}).get("needs") or []
    return [needs] if isinstance(needs, str) else list(needs)


def gated_jobs(jobs) -> set[str]:
    """The jobs that run only when the fast lane succeeded."""
    return {name for name, body in jobs.items() if FAST_LANE_JOB in job_needs(body)}


def check_fast_lane(jobs) -> list[str]:
    if FAST_LANE_JOB not in jobs:
        return [f"ci.yml has no {FAST_LANE_JOB!r} job -- the slow lanes are ungated"]
    errs = []
    for name in sorted(set(jobs) - FAST_LANE_EXEMPT):
        if FAST_LANE_JOB not in job_needs(jobs[name]):
            errs.append(
                f"{name!r} does not list {FAST_LANE_JOB!r} in `needs` -- it would run on "
                "draft pull requests, verified pushes to main and runs whose lint failed"
            )
    expr = str(jobs[FAST_LANE_JOB].get("if") or "")
    for clause in FAST_LANE_CLAUSES:
        if clause not in expr:
            errs.append(f"{FAST_LANE_JOB!r} `if:` lacks {clause!r}")
    return errs

# ---------------------------------------------------------------------------
# Golden table: (label, changed paths, jobs that MUST run, jobs that MUST NOT)
#
# `must_run` and `must_not_run` are both partial -- a case names the jobs whose
# behaviour it is pinning, not the full matrix -- so adding a job does not
# invalidate every case. The point of each case is named in its label.
# ---------------------------------------------------------------------------
GOLDEN_CASES = [
    (
        "docs-only PR wakes nothing expensive (#671: this was 69 jobs)",
        ["docs/BENCHMARKING.md", "README.md"],
        {"docs-lint"},
        {"test", "miri", "test-asan", "loom", "fuzz-smoke", "instruction-counts", "lint"},
    ),
    (
        "a core trie edit wakes the safety lane",
        ["crates/expanse/src/leaf.rs"],
        {"lint", "test", "miri", "test-asan", "instruction-counts"},
        set(),
    ),
    (
        "a core trie edit re-checks every ablation configuration (Refs #1280: "
        "the default-feature clippy never compiled them)",
        ["crates/expanse/src/sync.rs"],
        {"ablation-clippy", "lint"},
        set(),
    ),
    (
        "hot-bench reaches `lint` (check_bench_shapes reads its src/bin) "
        "but not the safety lane",
        ["crates/expanse-hot-bench/src/bin/ffi_probe.rs"],
        {"lint"},
        {"miri", "test-asan", "fuzz-smoke", "instruction-counts"},
    ),
    (
        "the writer-scaling driver's `scripts/` imports reach its self-test",
        ["scripts/bca_bootstrap.py"],
        {"writer-scaling-selftest", "ycsb-concurrent-selftest", "lint"},
        {"miri", "test-asan"},
    ),
    (
        "the ycsb-concurrent driver's bounds script reaches its self-test",
        ["scripts/ycsb_concurrent_bounds.py"],
        {"ycsb-concurrent-selftest", "lint"},
        {"miri", "test-asan", "writer-scaling-selftest"},
    ),
    (
        "the public-api snapshot reaches the job that diffs against it",
        [".github/public-api/expanse-trie.txt"],
        {"public-api", "lint"},
        {"miri", "fuzz-smoke"},
    ),
    (
        "a macOS rustflags change reaches the Rust lanes",
        [".cargo/config.toml"],
        {"test", "lint"},
        set(),
    ),
    (
        "a Ruby binding edit does not wake the Rust safety lane",
        ["bindings/ruby/lib/expanse.rb"],
        {"test-ruby", "lint"},
        {"miri", "test-asan", "fuzz-smoke", "instruction-counts"},
    ),
    (
        "a Python file under bindings/ reaches the construction-label census in "
        "`lint` (#880), which sweeps every importer of the BCa estimator",
        ["bindings/python/bench_concurrency.py"],
        {"lint"},
        {"miri", "test-asan", "fuzz-smoke"},
    ),
    (
        "the pinned valgrind build reaches every Callgrind job, the RocksDB "
        "bound included (#1216)",
        [".github/actions/valgrind/action.yml"],
        {"instruction-counts", "callgrind-smoke", "test-aarch64", "rocksdb-locate-ir-bound"},
        set(),
    ),
    (
        "a TSan suppression edit reaches the guard scripts",
        [".github/tsan-suppressions.txt"],
        {"lint"},
        {"miri", "test-asan"},
    ),
    (
        "the detached SQLite crate runs its own job and `lint`, never the "
        "workspace safety lane (it is excluded from `rust-src`)",
        ["crates/expanse-sqlite/src/table.rs"],
        {"test-sqlite", "lint"},
        {"test", "miri", "test-asan", "fuzz-smoke", "instruction-counts", "msrv"},
    ),
    (
        "an engine edit also rebuilds the SQLite crate that links it",
        ["crates/expanse/src/strmap.rs"],
        {"test-sqlite", "test", "lint"},
        set(),
    ),
    (
        "a binding-only edit does not compile SQLite",
        ["bindings/ruby/lib/expanse.rb"],
        {"test-ruby"},
        {"test-sqlite"},
    ),
]


# ---------------------------------------------------------------------------
# Glob matching -- the picomatch subset `ci.yml` uses.
# ---------------------------------------------------------------------------
_SUPPORTED_SEGMENT = re.compile(r"^[A-Za-z0-9_.*?/\-]*$")


def glob_to_regex(pattern: str) -> re.Pattern[str]:
    """Translate one path glob to an anchored regex.

    Supports `**` (any number of path segments), `*` and `?` (within one
    segment), and literals. Any other metacharacter is refused rather than
    silently mistranslated.
    """
    if not _SUPPORTED_SEGMENT.match(pattern):
        raise ValueError(
            f"unsupported glob syntax in ci.yml filter: {pattern!r} -- "
            "extend check_ci_filters.py rather than letting it mis-match"
        )
    parts = pattern.split("/")
    out: list[str] = []
    for idx, part in enumerate(parts):
        last = idx == len(parts) - 1
        if part == "**":
            out.append(".*" if last else "(?:[^/]*/)*")
            continue
        seg = ""
        for ch in part:
            if ch == "*":
                seg += "[^/]*"
            elif ch == "?":
                seg += "[^/]"
            else:
                seg += re.escape(ch)
        out.append(seg)
        if not last:
            out.append("/")
    return re.compile("".join(out) + r"\Z")


def file_matches(path: str, patterns: list[str]) -> bool:
    """`some-with-excludes`: some positive matches and no `!` exclusion does."""
    positives = [p for p in patterns if not p.startswith("!")]
    negatives = [p[1:] for p in patterns if p.startswith("!")]
    if any(glob_to_regex(n).match(path) for n in negatives):
        return False
    return any(glob_to_regex(p).match(path) for p in positives)


def evaluate_filters(filters: dict[str, list[str]], changed: list[str]) -> dict[str, bool]:
    return {
        name: any(file_matches(p, patterns) for p in changed)
        for name, patterns in filters.items()
    }


# ---------------------------------------------------------------------------
# `if:` evaluation
# ---------------------------------------------------------------------------
_OUTPUT_TERM = re.compile(
    r"needs\.detect-changes\.outputs\.([A-Za-z0-9_-]+)\s*==\s*'true'"
)
_PUSH_TERM = re.compile(r"github\.event_name\s*!=\s*'pull_request'")
# `contains(needs.detect-changes.outputs.changed-jobs, '|<job-id>|')` -- the
# per-job term that replaced `.github/workflows/ci.yml` sitting in `rust-src`.
_JOBDIFF_TERM = re.compile(
    r"contains\(\s*needs\.detect-changes\.outputs\.changed-jobs\s*,\s*'\|([A-Za-z0-9_-]+)\|'\s*\)"
)


def evaluate_if(expr: str, outputs: dict[str, bool], *, is_pull_request: bool = True,
                changed_jobs: str = ""):
    """Evaluate an `if:` expression. Returns (runs, unknown_terms)."""
    if expr is None:
        return True, []
    body = expr.strip()
    if body.startswith("${{") and body.endswith("}}"):
        body = body[3:-2].strip()
    if body == "always()":
        return True, []
    unknown: list[str] = []
    result = False
    for term in body.split("||"):
        term = term.strip()
        m = _OUTPUT_TERM.fullmatch(term)
        if m:
            result = result or outputs.get(m.group(1), False)
            continue
        if _PUSH_TERM.fullmatch(term):
            result = result or (not is_pull_request)
            continue
        m = _JOBDIFF_TERM.fullmatch(term)
        if m:
            # `changed_jobs` is the delimited string the workflow would see.
            result = result or (f"|{m.group(1)}|" in (changed_jobs or ""))
            continue
        unknown.append(term)
    return result, unknown


def load_ci(path: Path = CI_YML):
    doc = yaml.safe_load(path.read_text())
    jobs = doc["jobs"]
    detect = jobs["detect-changes"]
    filters_raw = None
    for step in detect["steps"]:
        if isinstance(step.get("uses"), str) and "paths-filter" in step["uses"]:
            filters_raw = step["with"]["filters"]
            break
    if filters_raw is None:
        raise RuntimeError("could not find the paths-filter step in detect-changes")
    filters = yaml.safe_load(filters_raw)
    return doc, jobs, filters, detect.get("outputs", {})


def jobs_for_change(jobs, filters, changed, changed_jobs=""):
    outputs = evaluate_filters(filters, changed)
    running = set()
    for name, body in jobs.items():
        if name == FAST_LANE_JOB:
            # The golden cases model a ready pull request whose lint passed.
            running.add(name)
            continue
        runs, _ = evaluate_if(body.get("if"), outputs, changed_jobs=changed_jobs)
        if runs:
            running.add(name)
    # A job whose `if:` is true is still skipped when any job it transitively
    # needs was skipped: GitHub's implicit success() carries a skip down the
    # whole `needs:` chain, through the fast lane too even though the fast lane
    # itself succeeds (a skipped `lint` skipped every job behind it, observed on
    # run 36287802296; a skipped `test-java` skipped `pack-java`, run
    # 38468032048). The rollup (`always()`) and the fast lane are exempt.
    ran = set(running)
    for name in jobs:
        if name == FAST_LANE_JOB or name not in ran or _runs_regardless(jobs[name]):
            continue
        if any(anc not in ran for anc in close_over_needs(jobs, [name])):
            running.discard(name)
    return running


def _runs_regardless(body) -> bool:
    return str((body or {}).get("if") or "").strip() == "always()"



JOB_SNAPSHOT = REPO_ROOT / ".github" / "ci-jobs.txt"


def check_job_snapshot(jobs) -> list[str]:
    """The committed job list, checked the way `check_public_api.py` checks the
    Rust surface.

    Running the full matrix on a workflow edit proved the jobs that still exist
    pass; it never proved a job was not *deleted*. This does, and it is why
    `ci.yml` no longer needs to sit in `rust-src`. A deliberate change shows up
    as a reviewable diff in `.github/ci-jobs.txt`.
    """
    if not JOB_SNAPSHOT.exists():
        return [f"{JOB_SNAPSHOT} is missing -- regenerate it with --write-snapshot"]
    recorded = [ln.strip() for ln in JOB_SNAPSHOT.read_text().splitlines() if ln.strip()]
    live = sorted(jobs)
    if recorded == live:
        return []
    errs = []
    for gone in sorted(set(recorded) - set(live)):
        errs.append(
            f"job {gone!r} is in .github/ci-jobs.txt but no longer in ci.yml -- if the "
            "removal is intended, regenerate the snapshot so a reviewer sees it"
        )
    for added in sorted(set(live) - set(recorded)):
        errs.append(
            f"job {added!r} is new in ci.yml and not in .github/ci-jobs.txt -- "
            "regenerate the snapshot with --write-snapshot"
        )
    if not errs:
        errs.append(".github/ci-jobs.txt is out of order -- regenerate it")
    return errs


# ---------------------------------------------------------------------------
# Checks
# ---------------------------------------------------------------------------
def check_golden_table(jobs, filters) -> list[str]:
    errs = []
    for label, changed, must_run, must_not in GOLDEN_CASES:
        running = jobs_for_change(jobs, filters, changed)
        known = set(jobs)
        for job in sorted(must_run & known):
            if job not in running:
                errs.append(f"{label}: expected {job!r} to RUN for {changed}, it was skipped")
        for job in sorted(must_not & known):
            if job in running:
                errs.append(f"{label}: expected {job!r} to be SKIPPED for {changed}, it ran")
    return errs


# Golden table for the job-diff lane: (label, jobs whose definition an edit to
# ci.yml touches, jobs that MUST run, jobs that MUST NOT). Each case edits the
# named jobs in a copy of the real workflow and runs the result through
# `ci_job_diff.diff_jobs`, with every path filter false -- a diff that touches
# only `.github/workflows/ci.yml` and matches no filter.
JOBDIFF_CASES = [
    (
        "a downstream job's edit runs the prerequisite it needs",
        {"pack-java"},
        {"pack-java", "test-java", "lint"},
        {"miri", "pack-dotnet", "test-dotnet"},
    ),
    (
        "an upstream job's edit does not force its dependant",
        {"test-java"},
        {"test-java", "lint"},
        {"pack-java", "miri"},
    ),
    (
        "an edit to a job behind the fast lane runs `lint`, which releases it",
        {"miri"},
        {"miri", "lint", "fast-lane"},
        {"test-asan", "pack-java"},
    ),
    (
        "an edit to the rollup does not wake the matrix it summarises",
        {"ci-gate"},
        {"ci-gate"},
        {"miri", "test-java", "test-dotnet"},
    ),
    (
        "the dependabot shape: action bumps inside both pack jobs and several "
        "leaf jobs, with neither test job edited",
        {"ci-gate", "docs-lint", "fuzz-smoke", "instruction-counts", "pack-dotnet",
         "pack-java", "rocksdb-locate-ir-bound", "test-node", "test-ruby",
         "test-wasm64", "wasm-fuel"},
        {"pack-java", "test-java", "pack-dotnet", "test-dotnet", "fuzz-smoke", "test-node"},
        {"miri", "test-asan", "loom"},
    ),
]


def _edited_workflow(text: str, names) -> str:
    """`text` with every job in `names` given a changed definition."""
    doc = yaml.safe_load(text)
    for name in names:
        doc["jobs"][name]["x-golden-edit"] = True
    return yaml.safe_dump(doc, sort_keys=False)


def check_jobdiff_cases(jobs, filters, text: str) -> list[str]:
    errs = []
    known = set(jobs)
    for label, edited, must_run, must_not in JOBDIFF_CASES:
        all_changed, selected, reason = diff_jobs(text, _edited_workflow(text, edited & known))
        if all_changed:
            errs.append(f"{label}: the differ failed closed ({reason}), so the case cannot run")
            continue
        running = jobs_for_change(jobs, filters, [], "|" + "|".join(selected) + "|")
        for job in sorted(must_run & known):
            if job not in running:
                errs.append(
                    f"{label}: expected {job!r} to RUN when {sorted(edited)} are edited, it was skipped"
                )
        for job in sorted(must_not & known):
            if job in running:
                errs.append(
                    f"{label}: expected {job!r} to be SKIPPED when {sorted(edited)} are edited, it ran"
                )
    return errs


def check_selected_jobs_can_run(jobs, filters) -> list[str]:
    """A job the job-diff selects, and each job it needs, runs.

    For every job, take the closed selection the differ would emit for an edit
    to that job alone, and require every member to run under it. A member that
    does not -- an `if:` without the `changed-jobs` clause, a prerequisite the
    closure cannot reach -- is skipped by GitHub while the gate floor holds its
    `if:` true, which fails the rollup.
    """
    errs = []
    for name in sorted(jobs):
        selected = close_over_needs(jobs, [name])
        running = jobs_for_change(jobs, filters, [], "|" + "|".join(selected) + "|")
        for member in selected:
            if member not in running:
                via = "" if member == name else f" (a prerequisite of {name!r})"
                errs.append(
                    f"{member!r}{via} is selected when {name!r}'s definition changes "
                    "but does not run: its `if:` lacks the "
                    f"`contains(...changed-jobs, '|{member}|')` clause, or a job it "
                    "needs is skipped"
                )
    return errs


def check_outputs_consumed(jobs, declared_outputs) -> list[str]:
    consumed = set()
    for body in jobs.values():
        expr = body.get("if")
        if not expr:
            continue
        consumed.update(_OUTPUT_TERM.findall(str(expr)))
        if _JOBDIFF_TERM.search(str(expr)):
            consumed.add("changed-jobs")
    dead = sorted(set(declared_outputs) - consumed)
    return [
        f"detect-changes declares output {o!r} that no job's `if:` reads -- "
        "delete it or give it a consumer" for o in dead
    ]


def check_lint_reads_lane_filters(jobs) -> list[str]:
    """`lint` must read every filter output a job behind the fast lane reads.

    A change that matches only a filter `lint` does not read skips `lint`, and
    that skips every job behind the fast lane (see `jobs_for_change`), so the
    lane the filter exists to wake never runs.
    """
    if "lint" not in jobs:
        return ["ci.yml has no 'lint' job"]
    lint_reads = set(_OUTPUT_TERM.findall(str(jobs["lint"].get("if") or "")))
    errs = []
    for name in sorted(gated_jobs(jobs)):
        expr = str(jobs[name].get("if") or "")
        for out in sorted(set(_OUTPUT_TERM.findall(expr)) - lint_reads):
            errs.append(
                f"{name!r} runs on filter {out!r}, which 'lint' does not read -- a change "
                f"matching only {out!r} skips 'lint' and with it {name!r}"
            )
    return errs


def check_if_shape(jobs) -> list[str]:
    errs = []
    for name, body in jobs.items():
        expr = body.get("if")
        if name == FAST_LANE_JOB:
            continue  # checked by check_fast_lane
        if name in UNCONDITIONAL_JOBS:
            if expr is not None and name != "ci-gate":
                errs.append(f"{name!r} is declared unconditional but carries an `if:`")
            continue
        if expr is None:
            errs.append(
                f"{name!r} has no `if:` -- it will run on every pull request. Gate it, "
                "or add it to UNCONDITIONAL_JOBS with a reason."
            )
            continue
        _, unknown = evaluate_if(expr, {})
        for term in unknown:
            errs.append(f"{name!r}: `if:` term not understood by this gate: {term!r}")
    return errs


# ---------------------------------------------------------------------------
def self_test() -> int:
    failures = []

    def check(label, got, want):
        if got != want:
            failures.append(f"{label}: got {got!r}, want {want!r}")

    # glob subset
    check("crates/** matches nested", bool(glob_to_regex("crates/**").match("crates/a/b.rs")), True)
    check("crates/** vs other top dir", bool(glob_to_regex("crates/**").match("docs/a.md")), False)
    check("*.md is top-level only", bool(glob_to_regex("*.md").match("README.md")), True)
    check("*.md does not cross /", bool(glob_to_regex("*.md").match("docs/x.md")), False)
    check("components/**/*.md", bool(glob_to_regex("components/**/*.md").match("components/a/b.md")), True)
    check("rust-toolchain* suffix", bool(glob_to_regex("rust-toolchain*").match("rust-toolchain.toml")), True)
    # `crates/expanse/**` must not swallow the detached hot-bench crate; this
    # exact confusion is why hot-bench matched no filter at all.
    check(
        "crates/expanse/** vs expanse-hot-bench",
        bool(glob_to_regex("crates/expanse/**").match("crates/expanse-hot-bench/src/bin/x.rs")),
        False,
    )
    # some-with-excludes
    pats = ["crates/**", "!crates/expanse-hot-bench/**"]
    check("exclusion wins", file_matches("crates/expanse-hot-bench/src/bin/x.rs", pats), False)
    check("exclusion is per-file", file_matches("crates/expanse/src/leaf.rs", pats), True)
    # unsupported syntax is refused, not mistranslated
    try:
        glob_to_regex("crates/{a,b}/**")
        failures.append("brace glob should have raised")
    except ValueError:
        pass
    # `if:` evaluation
    runs, unk = evaluate_if(
        "needs.detect-changes.outputs.rust-src == 'true' || github.event_name != 'pull_request'",
        {"rust-src": False},
    )
    check("PR with filter false skips", (runs, unk), (False, []))
    runs, _ = evaluate_if(
        "needs.detect-changes.outputs.rust-src == 'true' || github.event_name != 'pull_request'",
        {"rust-src": False},
        is_pull_request=False,
    )
    check("push runs it anyway", runs, True)
    runs, unk = evaluate_if("needs.detect-changes.outputs.nope == 'yes'", {})
    check("unrecognised term is reported", len(unk), 1)

    # The ci.yml narrowing that replaced `.github/workflows/ci.yml` in
    # `rust-src`. A workflow-only diff that touches one job's definition must
    # run that job and not the other 42.
    gate = ("needs.detect-changes.outputs.rust-src == 'true'"
            " || needs.detect-changes.outputs.ci-workflow-all == 'true'"
            " || contains(needs.detect-changes.outputs.changed-jobs, '|miri|')")
    runs, _ = evaluate_if(gate, {"rust-src": False, "ci-workflow-all": False},
                          changed_jobs="|miri|")
    check("job whose definition changed runs", runs, True)
    runs, _ = evaluate_if(gate, {"rust-src": False, "ci-workflow-all": False},
                          changed_jobs="|lint|")
    check("job whose definition did not change skips", runs, False)
    # fail-closed path: the differ could not narrow, so everything runs
    runs, _ = evaluate_if(gate, {"rust-src": False, "ci-workflow-all": True},
                          changed_jobs="")
    check("fail-closed runs everything", runs, True)
    # `contains` is substring, so the delimiters are load-bearing
    gate64 = ("contains(needs.detect-changes.outputs.changed-jobs, '|test-wasm|')")
    runs, _ = evaluate_if(gate64, {}, changed_jobs="|test-wasm64|")
    check("test-wasm64 does not trigger test-wasm", runs, False)

    # The motivating defect, pinned (AGENTS.md 8.12.3): a declared-but-unread
    # output must fail, or this gate is measuring the wrong invariant.
    synthetic_jobs = {"a": {"if": "needs.detect-changes.outputs.rust-src == 'true'"}}
    errs = check_outputs_consumed(synthetic_jobs, {"rust-src": "x", "docs": "y"})
    check("dead output is caught", len(errs), 1)
    check("live output is not flagged", len(check_outputs_consumed(synthetic_jobs, {"rust-src": "x"})), 0)
    # an ungated job must fail
    check("ungated job is caught", len(check_if_shape({"newjob": {}})), 1)

    # The fast lane: a job that forgets `needs: fast-lane` runs on every draft
    # and every push to main, which is the load this gate exists to remove.
    fl_if = " && ".join(("!cancelled()",) + FAST_LANE_CLAUSES)
    fl_jobs = {
        "detect-changes": {}, "lint": {}, "docs-lint": {}, "ci-gate": {},
        FAST_LANE_JOB: {"needs": ["lint", "docs-lint"], "if": fl_if},
        "miri": {"needs": ["detect-changes", FAST_LANE_JOB]},
    }
    check("gated matrix passes", check_fast_lane(fl_jobs), [])
    check("gated set", gated_jobs(fl_jobs), {"miri"})
    missing = dict(fl_jobs, miri={"needs": ["detect-changes"]})
    check("job without the fast lane is caught", len(check_fast_lane(missing)), 1)
    for clause in FAST_LANE_CLAUSES:
        weak = dict(fl_jobs)
        weak[FAST_LANE_JOB] = {"if": fl_if.replace(clause, "true")}
        check(f"fast lane without {clause!r} is caught", len(check_fast_lane(weak)), 1)
    check("absent fast lane is caught",
          len(check_fast_lane({k: v for k, v in fl_jobs.items() if k != FAST_LANE_JOB})), 1)

    # `lint` must read every lane filter: a change matching only a filter it
    # does not read skips `lint`, and every job behind the fast lane with it.
    ruby_if = "needs.detect-changes.outputs.ruby == 'true' || github.event_name != 'pull_request'"
    lane_jobs = dict(fl_jobs, **{
        "lint": {"if": "needs.detect-changes.outputs.rust-src == 'true' || "
                       "needs.detect-changes.outputs.ruby == 'true'"},
        "miri": {"needs": ["detect-changes", FAST_LANE_JOB],
                 "if": "needs.detect-changes.outputs.rust-src == 'true'"},
        "test-ruby": {"needs": ["detect-changes", FAST_LANE_JOB], "if": ruby_if},
    })
    check("lint reading every lane filter passes", check_lint_reads_lane_filters(lane_jobs), [])
    blind = dict(lane_jobs, lint={"if": "needs.detect-changes.outputs.rust-src == 'true'"})
    check("lint not reading a lane filter is caught",
          len(check_lint_reads_lane_filters(blind)), 1)
    lane_filters = {"rust-src": ["crates/**"], "ruby": ["bindings/ruby/**"]}
    check("a lane-only change runs its lane when lint reads the filter",
          "test-ruby" in jobs_for_change(lane_jobs, lane_filters, ["bindings/ruby/x.rb"]), True)
    check("a skipped lint skips the lane (run 36287802296)",
          "test-ruby" in jobs_for_change(blind, lane_filters, ["bindings/ruby/x.rb"]), False)

    # A selected job runs only if every job it needs runs. The pack job below
    # is the shape that failed: its own clause is present, its prerequisite's
    # is the only thing that decides whether it runs.
    def jd(name):
        return f"contains(needs.detect-changes.outputs.changed-jobs, '|{name}|')"

    sel_jobs = {
        "detect-changes": {},
        "docs-lint": {},
        "lint": {"if": jd("lint")},
        FAST_LANE_JOB: {"needs": ["lint", "docs-lint"], "if": "!cancelled()"},
        "test-x": {"needs": ["detect-changes", FAST_LANE_JOB], "if": jd("test-x")},
        "pack-x": {"needs": ["detect-changes", FAST_LANE_JOB, "test-x"], "if": jd("pack-x")},
        "ci-gate": {"if": "always()", "needs": ["lint", "test-x", "pack-x"]},
    }
    check("every selection can run", check_selected_jobs_can_run(sel_jobs, {}), [])
    # a prerequisite whose `if:` lacks the clause: selecting its dependant cannot run it
    no_clause = dict(sel_jobs, **{"test-x": {"needs": ["detect-changes", FAST_LANE_JOB],
                                              "if": "github.event_name != 'pull_request'"}})
    errs = check_selected_jobs_can_run(no_clause, {})
    check("prerequisite without the clause is caught",
          any("'test-x' (a prerequisite of 'pack-x')" in e for e in errs), True)
    # the clause on the dependant removed
    no_own = dict(sel_jobs, **{"pack-x": {"needs": ["detect-changes", FAST_LANE_JOB, "test-x"],
                                           "if": "github.event_name != 'pull_request'"}})
    check("job without its own clause is caught",
          any(e.startswith("'pack-x' is selected") for e in check_selected_jobs_can_run(no_own, {})),
          True)
    # a prerequisite that cannot be selected from the dependant (closure is by
    # `needs:`): a missing edge leaves the dependant skipped on its own edit
    check("a job runs when it and its prerequisites are selected",
          "pack-x" in jobs_for_change(sel_jobs, {}, [], "|pack-x|test-x|lint|"), True)
    check("a job selected without its prerequisite is skipped (run 38468032048)",
          "pack-x" in jobs_for_change(sel_jobs, {}, [], "|pack-x|"), False)
    cut = dict(sel_jobs, **{"test-x": dict(sel_jobs["test-x"], **{"if": "github.event_name != 'pull_request'"})})
    check("skip propagates down `needs:` (run 38468032048)",
          "pack-x" in jobs_for_change(cut, {}, [], "|pack-x|"), False)

    if failures:
        for f in failures:
            print(f"::error::check_ci_filters self-test: {f}")
        print(f"self-test FAILED ({len(failures)} case(s))")
        return 1
    print("check_ci_filters --self-test: all cases passed")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--self-test", action="store_true", help="run the gate's own unit cases")
    ap.add_argument("--write-snapshot", action="store_true",
                    help="regenerate .github/ci-jobs.txt from ci.yml")
    args = ap.parse_args()
    if args.self_test:
        return self_test()

    _, jobs, filters, declared_outputs = load_ci()
    if args.write_snapshot:
        JOB_SNAPSHOT.write_text("\n".join(sorted(jobs)) + "\n")
        print(f"wrote {JOB_SNAPSHOT} ({len(jobs)} jobs)")
        return 0
    errs = []
    errs += check_job_snapshot(jobs)
    errs += check_if_shape(jobs)
    errs += check_fast_lane(jobs)
    errs += check_lint_reads_lane_filters(jobs)
    errs += check_outputs_consumed(jobs, declared_outputs)
    errs += check_golden_table(jobs, filters)
    errs += check_selected_jobs_can_run(jobs, filters)
    errs += check_jobdiff_cases(jobs, filters, CI_YML.read_text())
    if errs:
        for e in errs:
            print(f"::error::{e}")
        print(f"\nci.yml path filters: {len(errs)} problem(s)")
        return 1
    print(
        f"ci.yml path filters OK: {len(jobs)} jobs, {len(filters)} filters, "
        f"{len(GOLDEN_CASES)} golden cases, {len(JOBDIFF_CASES)} job-diff cases"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
