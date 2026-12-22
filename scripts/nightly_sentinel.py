#!/usr/bin/env python3
"""scripts/nightly_sentinel.py — one report for a scheduled `nightly.yml` run.

The nightly's own jobs cannot be relied on to report themselves: a job that
hits `timeout-minutes` ends `cancelled`, so its `if: failure()` step never
runs, and a job no runner picked up runs no step at all. This runs as the last
job of the workflow, reads what every other job concluded from the API, and
keeps one issue (label `nightly-failure`) up to date.

What it reports:
- every job that did not conclude `success` or `skipped`, by name and
  conclusion, on the first run that shows it;
- every Miri shard the workflow declares that the run does not contain;
- a Miri shard that succeeded but used more than 75% of its job's
  `timeout-minutes` in this scheduled run and the one before it. One run is not
  enough: the hosted pool mixes CPU models, so a single slow run is expected.

The issue is closed when a run has nothing to report, except when it has ever
listed a fuzz or ThreadSanitizer job: those searches differ between runs, so a
green run does not show that a finding is gone (AGENTS.md §8.11.9). A run that
skipped a Miri job closes nothing.

It exits non-zero when it cannot read the run or write the issue. It exits zero
after reporting: the failed job already turned the run red.

Usage:
  python3 scripts/nightly_sentinel.py --repo O/R --run-id N            # report
  python3 scripts/nightly_sentinel.py --repo O/R --run-id N --dry-run  # print only
  python3 scripts/nightly_sentinel.py --self-test
"""

from __future__ import annotations

import argparse
import contextlib
import io
import json
import re
import sys
from datetime import datetime
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import release_ci_gate as rcg  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
WORKFLOW = "nightly.yml"
# The check-run name of the job that runs this script.
SELF_NAME = "nightly-sentinel"
LABEL = "nightly-failure"
TITLE = "🚨 [Nightly CI Failure] nightly.yml jobs did not succeed on main"
BUDGET_FRACTION = 0.75
# Job id -> the check-run name of one shard.
MIRI_JOBS = {
    "miri-full": "miri-full ({})",
    "miri-ub-sites": "Safety / Miri UB-site census (Sync*) ({}/14)",
}
# A green run of these does not show that a finding is gone.
NONDETERMINISTIC = ("fuzz-long", "Safety / ThreadSanitizer")
KEEP_OPEN = "<!-- nightly-sentinel: keep-open -->"
OK = ("success", "skipped")


def job_body(workflow_text: str, job_id: str) -> str:
    m = re.search(rf"^  {re.escape(job_id)}:\n((?:    .*\n|\s*\n|  #.*\n)*)", workflow_text, re.M)
    if not m:
        raise RuntimeError(f"{WORKFLOW}: no job `{job_id}`")
    return m.group(1)


def miri_limits(workflow_text: str) -> dict[str, int]:
    """Check-run name of every Miri shard the workflow declares -> its limit in seconds."""
    limits: dict[str, int] = {}
    for job_id, name in MIRI_JOBS.items():
        body = job_body(workflow_text, job_id)
        timeout = re.search(r"^    timeout-minutes: (\d+)$", body, re.M)
        shards = re.search(r"^        shard: \[(.+)\]$", body, re.M)
        if not timeout or not shards:
            raise RuntimeError(f"{WORKFLOW}: `{job_id}` has no `timeout-minutes` or no one-line `shard:` list")
        for shard in shards.group(1).split(","):
            limits[name.format(shard.strip())] = int(timeout.group(1)) * 60
    return limits


def duration_s(check_run: dict) -> float | None:
    """Seconds between the two timestamps; None when either is absent."""
    start, end = check_run.get("started_at"), check_run.get("completed_at")
    if not start or not end:
        return None
    parse = lambda t: datetime.fromisoformat(t.replace("Z", "+00:00"))  # noqa: E731
    return (parse(end) - parse(start)).total_seconds()


def over_budget(check_runs: list[dict], limits: dict[str, int]) -> set[str]:
    """Miri shards that succeeded on more than `BUDGET_FRACTION` of their limit."""
    out = set()
    for cr in check_runs:
        limit, took = limits.get(cr["name"]), duration_s(cr)
        if limit and took is not None and cr.get("conclusion") == "success" and took > BUDGET_FRACTION * limit:
            out.add(cr["name"])
    return out


def not_ok(check_runs: list[dict], limits: dict[str, int]) -> list[tuple[str, str]]:
    """(job, what happened) for every job that is not `success`/`skipped`, or is absent."""
    if not check_runs:
        raise RuntimeError("the run lists no jobs")
    found = []
    for cr in check_runs:
        if cr["name"] == SELF_NAME:
            continue
        state = cr.get("conclusion") if cr.get("status") == "completed" else f"not finished ({cr.get('status')})"
        if state not in OK:
            found.append((cr["name"], str(state)))
    names = {cr["name"] for cr in check_runs}
    # A job skipped by its `if:` is one check run under the unexpanded name.
    for job_id, name in MIRI_JOBS.items():
        declared = {n for n in limits if n.startswith(name.split("{}")[0])}
        if miri_skipped(check_runs, job_id):
            continue
        found += [(n, "missing from the run") for n in declared - names]
    return sorted(found)


def miri_skipped(check_runs: list[dict], job_id: str | None = None) -> bool:
    prefixes = [MIRI_JOBS[j].split("(")[0] for j in ([job_id] if job_id else MIRI_JOBS)]
    return any(cr.get("conclusion") == "skipped" and cr["name"].startswith(p.strip())
               for cr in check_runs for p in prefixes)


def decide(failed: list[tuple[str, str]], slow: list[str], skipped: bool, issue: dict | None) -> str:
    """`open`, `comment`, `close`, `green-keep-open` or `none`."""
    if failed or slow:
        return "comment" if issue else "open"
    if not issue or skipped:
        return "none"
    return "green-keep-open" if KEEP_OPEN in (issue.get("body") or "") else "close"


def report(failed: list[tuple[str, str]], slow: list[str], sha: str, url: str) -> str:
    lines = [f"- **Commit**: {sha}", f"- **Run**: {url}", ""]
    if failed:
        lines += ["| job | conclusion |", "|---|---|"]
        lines += [f"| `{n}` | {c} |" for n, c in failed]
        lines += ["", "`cancelled` is a job that hit its `timeout-minutes`, or one no runner picked up."]
    if slow:
        lines += ["", f"Succeeded, but above {BUDGET_FRACTION:.0%} of the job limit in two scheduled runs in a row:"]
        lines += [f"- `{n}`" for n in slow]
    if any(n.startswith("Safety / Miri UB-site census") for n, _ in failed):
        lines += ["", "UB-site census: `python3 scripts/miri_ub_sites.py --check --shard I/14` repeats one shard; "
                  "a site that stopped reproducing is flipped to `clean` in `.github/miri-ub-sites.json`."]
    lines += ["", "What each job runs, and how a Miri shard is sized: `docs/CI.md` §5 and §8."]
    return "\n".join(lines)


def check_runs_of(repo: str, run: dict) -> list[dict]:
    suite = run.get("check_suite_id")
    if not suite:
        raise RuntimeError(f"run {run.get('id')} has no check_suite_id")
    return [cr
            for page in rcg._pages(f"repos/{repo}/check-suites/{suite}/check-runs?filter=latest&per_page=100")
            for cr in page.get("check_runs", [])]


def previous_scheduled(repo: str, run: dict) -> dict | None:
    body = json.loads(rcg._gh(["api", f"repos/{repo}/actions/workflows/{WORKFLOW}/runs"
                                      "?event=schedule&branch=main&status=completed&per_page=20"]))
    older = [r for r in body.get("workflow_runs", []) if r["created_at"] < run["created_at"]]
    return max(older, key=lambda r: r["created_at"], default=None)


def run_sentinel(repo: str, run_id: int, dry_run: bool, workflow_text: str) -> int:
    try:
        limits = miri_limits(workflow_text)
        run = json.loads(rcg._gh(["api", f"repos/{repo}/actions/runs/{run_id}"]))
        now = check_runs_of(repo, run)
        failed = not_ok(now, limits)
        slow = over_budget(now, limits)
        for name in sorted(slow):
            print(f"::notice::{name} used more than {BUDGET_FRACTION:.0%} of its limit in this run")
        if slow:
            before = previous_scheduled(repo, run)
            slow &= over_budget(check_runs_of(repo, before), limits) if before else set()
        issues = [i for page in rcg._pages(f"repos/{repo}/issues?labels={LABEL}&state=open&per_page=100")
                  for i in page]
        issue = next((i for i in issues if i["title"] == TITLE), None)

        action = decide(failed, sorted(slow), miri_skipped(now), issue)
        text = report(failed, sorted(slow), run["head_sha"], run["html_url"])
        print(f"nightly sentinel: {len(now)} job(s), {len(failed)} not ok, {len(slow)} over budget -> {action}")
        if failed or slow:
            print(text)
        if dry_run or action == "none":
            return 0

        marker = KEEP_OPEN if any(n.startswith(NONDETERMINISTIC) for n, _ in failed) else ""
        if action == "open":
            rcg._gh(["api", "--method", "POST", f"repos/{repo}/issues", "-f", f"title={TITLE}",
                     "-f", f"body={text}\n{marker}", "-f", f"labels[]={LABEL}", "-f", "labels[]=bug",
                     "-f", "labels[]=automated-triage"])
            return 0
        path = f"repos/{repo}/issues/{issue['number']}"
        if action == "close":
            text = f"🟢 Every job succeeded on {run['head_sha']} ({run['html_url']}). Closing."
        elif action == "green-keep-open":
            text = (f"🟢 Every job succeeded on {run['head_sha']} ({run['html_url']}). Not closed: a fuzz or "
                    "ThreadSanitizer job was listed here, and one green run does not show that its finding is gone.")
        rcg._gh(["api", "--method", "POST", f"{path}/comments", "-f", f"body={text}"])
        if marker and marker not in (issue.get("body") or ""):
            rcg._gh(["api", "--method", "PATCH", path, "-f", f"body={issue.get('body') or ''}\n{marker}"])
        if action == "close":
            rcg._gh(["api", "--method", "PATCH", path, "-f", "state=closed"])
        return 0
    except (RuntimeError, ValueError, KeyError) as exc:
        print(f"::error::nightly sentinel could not finish ({exc}): this run is NOT known to be green")
        return 1


def self_test() -> int:
    failures: list[str] = []

    def check(label, got, want):
        if got != want:
            failures.append(f"{label}: got {got!r}, want {want!r}")

    # The real workflow: every shard is found, with its own job's limit.
    real = (ROOT / ".github" / "workflows" / WORKFLOW).read_text(encoding="utf-8")
    limits = miri_limits(real)
    import check_miri_shards as cms
    check("miri-full shards", {n for n in limits if n.startswith("miri-full")},
          {f"miri-full ({s})" for s in cms.matrix_shards(real)})
    check("UB-site shards", sum(n.startswith("Safety / Miri UB-site census") for n in limits), 14)
    check("the UB-site name matches the workflow's",
          "name: " + MIRI_JOBS["miri-ub-sites"].format("${{ matrix.shard }}") in real, True)
    # The sentinel must wait for every other job, or it reads unfinished ones.
    jobs = re.findall(r"^  ([a-z][a-z0-9-]*):$", real[real.index("\njobs:"):], re.M)
    needs = re.search(r"^    needs: \[(.+)\]$", job_body(real, SELF_NAME), re.M)
    check("the sentinel needs every other job",
          sorted(n.strip() for n in needs.group(1).split(",")) if needs else None,
          sorted(j for j in jobs if j != SELF_NAME))

    lim = {"miri-full (a)": 1000, "miri-full (b)": 1000}

    def cr(name, conclusion="success", took=100, status="completed"):
        return {"name": name, "status": status, "conclusion": conclusion,
                "started_at": "2026-12-01T00:00:00Z",
                "completed_at": f"2026-12-01T00:{took // 60:02d}:{took % 60:02d}Z" if took is not None else None}

    a, b = cr("miri-full (a)"), cr("miri-full (b)")
    check("all green", not_ok([a, b, cr("go-tag-drift")], lim), [])
    check("a timeout is `cancelled` and is reported (#1880's successor runs were silent)",
          not_ok([cr("miri-full (a)", "cancelled"), b], lim), [("miri-full (a)", "cancelled")])
    check("a failure outside Miri", not_ok([a, b, cr("x", "failure")], lim), [("x", "failure")])
    check("skipped is not a failure", not_ok([a, b, cr("x", "skipped")], lim), [])
    check("an unfinished job", not_ok([a, b, cr("x", None, None, "queued")], lim), [("x", "not finished (queued)")])
    check("the sentinel ignores itself", not_ok([a, b, cr(SELF_NAME, None, None, "in_progress")], lim), [])
    check("a declared shard that never appeared", not_ok([a], lim), [("miri-full (b)", "missing from the run")])
    check("a skipped Miri job is not missing shards", not_ok([cr("miri-full", "skipped"), cr("x")], lim), [])
    check("a skipped Miri job is noticed", miri_skipped([cr("miri-full", "skipped")]), True)

    check("at the budget", over_budget([cr("miri-full (a)", took=750)], lim), set())
    check("one second over", over_budget([cr("miri-full (a)", took=751)], lim), {"miri-full (a)"})
    check("no timestamps", over_budget([cr("miri-full (a)", took=None)], lim), set())
    check("only Miri shards have a budget", over_budget([cr("x", took=999)], lim), set())

    plain, sticky = {"number": 1, "title": TITLE, "body": "b"}, {"number": 1, "title": TITLE, "body": KEEP_OPEN}
    f = [("x", "failure")]
    check("first failure", decide(f, [], False, None), "open")
    check("repeat failure", decide(f, [], False, plain), "comment")
    check("over budget only", decide([], ["miri-full (a)"], False, None), "open")
    check("green", decide([], [], False, plain), "close")
    check("green, nothing open", decide([], [], False, None), "none")
    check("green after a fuzz finding", decide([], [], False, sticky), "green-keep-open")
    check("green but Miri was skipped", decide([], [], True, plain), "none")

    # End to end over a stubbed API: which writes are made.
    small = ("jobs:\n  miri-full:\n    timeout-minutes: 10\n    strategy:\n      matrix:\n        shard: [a]\n"
             "  miri-ub-sites:\n    timeout-minutes: 10\n    strategy:\n      matrix:\n        shard: [1]\n")
    ub = cr("Safety / Miri UB-site census (Sync*) (1/14)")

    def drive(now, before, issue, dry=False, broken=False):
        writes = []

        def fake(args):
            path = args[-1]
            if "--method" in args:
                writes.append((args[2], args[3].split("o/r/")[1], " ".join(args[4:])))
                return "{}"
            if broken:
                raise RuntimeError("HTTP 404")
            if "/check-suites/7/" in path or "/check-suites/6/" in path:
                return json.dumps({"check_runs": now if "/7/" in path else before})
            if "/workflows/" in path:
                return json.dumps({"workflow_runs": [
                    {"id": 6, "check_suite_id": 6, "created_at": "2026-12-01"},
                    {"id": 5, "check_suite_id": 5, "created_at": "2026-11-30"}]})
            if "/issues?" in path:
                return json.dumps([issue] if issue else [])
            return json.dumps({"id": 7, "check_suite_id": 7, "created_at": "2026-12-02",
                               "head_sha": "abc", "html_url": "u"})

        saved, rcg._gh = rcg._gh, fake
        try:
            # Its `::error::` lines would become annotations on the lint job.
            with contextlib.redirect_stdout(io.StringIO()):
                return run_sentinel("o/r", 7, dry, small), writes
        finally:
            rcg._gh = saved

    slow = cr("miri-full (a)", took=500)
    rc, w = drive([cr("miri-full (a)", "cancelled"), ub], [], None)
    check("opens one issue", (rc, [x[:2] for x in w]), (0, [("POST", "issues")]))
    check("the issue names the job", "miri-full (a)" in w[0][2] if w else None, True)
    check("a dry run writes nothing", drive([cr("miri-full (a)", "cancelled"), ub], [], None, dry=True), (0, []))
    check("slow once: nothing", drive([slow, ub], [a, ub], None), (0, []))
    check("slow twice: an issue", [x[:2] for x in drive([slow, ub], [slow, ub], None)[1]], [("POST", "issues")])
    check("green closes", [x[:2] for x in drive([a, ub], [], plain)[1]],
          [("POST", "issues/1/comments"), ("PATCH", "issues/1")])
    w = drive([a, ub, cr("fuzz-long (x)", "failure")], [], plain)[1]
    check("a fuzz failure marks the issue", KEEP_OPEN in w[-1][2] and w[-1][0] == "PATCH", True)
    check("green after it only comments", [x[:2] for x in drive([a, ub], [], sticky)[1]],
          [("POST", "issues/1/comments")])
    check("an API failure is not green", drive([], [], None, broken=True)[0], 1)
    check("an empty job list is not green", drive([], [], None)[0], 1)

    if failures:
        for msg in failures:
            print(f"::error::nightly_sentinel self-test: {msg}")
        return 1
    print("nightly_sentinel --self-test: all cases passed")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--repo")
    ap.add_argument("--run-id", type=int)
    ap.add_argument("--dry-run", action="store_true", help="print the report; write no issue")
    args = ap.parse_args()
    if args.self_test:
        return self_test()
    if not args.repo or not args.run_id:
        ap.error("--repo and --run-id are required")
    text = (ROOT / ".github" / "workflows" / WORKFLOW).read_text(encoding="utf-8")
    return run_sentinel(args.repo, args.run_id, args.dry_run, text)


if __name__ == "__main__":
    sys.exit(main())
