#!/usr/bin/env python3
"""Re-run the jobs GitHub never gave a runner.

A hosted-runner job that no runner picks up is ended by GitHub after about
15 minutes: conclusion `cancelled`, no steps, and an annotation reading "The
job was not acquired by Runner of type hosted even after multiple attempts".
Nothing ran, so nothing was verified, and `ci-gate` rightly fails. The cause is
runner capacity, not the commit, and only another attempt can clear it.

This script, run by `.github/workflows/rerun-unacquired.yml` when a watched run
finishes and on a timer, makes that attempt. It re-runs a finished run's failed jobs when all of these hold:

  * the run is one of WATCHED (workflow and event), at most MAX_AGE_H old, and
    the newest of its workflow, event and branch;
  * at least one job carries GitHub's not-acquired annotation;
  * no other job failed, apart from the rollup gate, which fails because of the
    unacquired job and is judged again by the re-run. A run holding a real
    failure is left red: a retry would hide a flaky test;
  * it has had fewer than MAX_ATTEMPTS attempts;
  * for a pull request: it is open, not a draft, and its head is still the
    run's commit.

It never turns a job green: the re-run has to pass. `release.yml` and a manual
or release-triggered `python.yml` are not watched, because those publish.

A run left alone is named with the reason. An API error fails the job.

Run:  rerun_unacquired.py --repo OWNER/NAME [--dry-run]
      rerun_unacquired.py --self-test
"""

from __future__ import annotations

import argparse
import contextlib
import datetime
import io
import pathlib
import subprocess
import sys

import release_ci_gate

# Workflow file -> the events whose runs may be re-run. A `python.yml` run by
# `workflow_dispatch` or `release` can publish to PyPI, and a re-run keeps the
# original inputs.
WATCHED = {
    "ci.yml": frozenset({"pull_request", "push", "schedule", "workflow_dispatch"}),
    "python.yml": frozenset({"push", "schedule"}),
}
NOT_ACQUIRED = "was not acquired by Runner"
GATE_JOB = "CI Gate / All Checks Passed"
MAX_ATTEMPTS = 5
MAX_AGE_H = 24
FAILED = frozenset({"failure", "timed_out", "cancelled", "abandoned", "startup_failure", "action_required"})


def newest(runs: list[dict]) -> list[dict]:
    """The latest run per event and branch, finished or not: an older one is superseded."""
    best: dict[tuple, dict] = {}
    for r in runs:
        key = (r.get("event"), r.get("head_branch"), (r.get("head_repository") or {}).get("full_name"))
        if key not in best or r["id"] > best[key]["id"]:
            best[key] = r
    return sorted(best.values(), key=lambda r: r["id"])


def may_be_unacquired(job: dict) -> bool:
    """No runner and no steps: worth the annotation request that decides it."""
    return job.get("conclusion") in ("cancelled", "abandoned") and not job.get("steps")


def verdict(run: dict, jobs: list[dict], unacquired: set[int], pull: dict | None) -> tuple[bool, str]:
    """(re-run?, reason). `unacquired` holds the ids of the jobs GitHub annotated."""
    lost = [j["name"] for j in jobs if j["id"] in unacquired]
    if not lost:
        return False, "no job lacked a runner"
    real = [j["name"] for j in jobs
            if j.get("conclusion") in FAILED and j["id"] not in unacquired and j["name"] != GATE_JOB]
    if real:
        return False, f"it also failed on its own: {', '.join(sorted(real))}"
    if run["run_attempt"] >= MAX_ATTEMPTS:
        return False, f"attempt {run['run_attempt']} of {MAX_ATTEMPTS} still lacked a runner for: {', '.join(sorted(lost))}"
    if run["event"] == "pull_request":
        if pull is None:
            return False, "its pull request is not open at this commit"
        if pull.get("draft"):
            return False, "its pull request is a draft"
    return True, f"no runner for: {', '.join(sorted(lost))}"


def _items(path: str, key: str | None = None) -> list[dict]:
    pages = release_ci_gate._pages(path)
    return [x for page in pages for x in (page[key] if key else page)]


def open_pull(repo: str, run: dict) -> dict | None:
    """The open pull request whose head is the run's commit, or None."""
    owner = ((run.get("head_repository") or {}).get("owner") or {}).get("login")
    if not owner:  # the fork was deleted
        return None
    pulls = _items(f"repos/{repo}/pulls?state=open&head={owner}:{run['head_branch']}&per_page=100")
    return next((p for p in pulls if p["head"]["sha"] == run["head_sha"]), None)


def sweep(repo: str, now: datetime.datetime, dry_run: bool) -> int:
    since = (now - datetime.timedelta(hours=MAX_AGE_H)).strftime("%Y-%m-%dT%H:%M:%SZ")
    errors = 0
    for workflow, events in WATCHED.items():
        runs = _items(f"repos/{repo}/actions/workflows/{workflow}/runs?created=%3E%3D{since}&per_page=100",
                      "workflow_runs")
        for run in newest([r for r in runs if r["event"] in events]):
            if run["status"] != "completed" or run["conclusion"] in ("success", "skipped"):
                continue
            jobs = _items(f"repos/{repo}/actions/runs/{run['id']}/jobs?filter=latest&per_page=100", "jobs")
            unacquired = {
                j["id"] for j in jobs if may_be_unacquired(j) and any(
                    NOT_ACQUIRED in (a.get("message") or "")
                    for a in _items(f"repos/{repo}/check-runs/{j['id']}/annotations?per_page=100"))
            }
            pull = open_pull(repo, run) if unacquired and run["event"] == "pull_request" else None
            go, why = verdict(run, jobs, unacquired, pull)
            label = f"{workflow} run {run['id']} ({run['event']}, {run['head_branch']}, attempt {run['run_attempt']})"
            if not go:
                level = "warning" if unacquired else "notice"
                print(f"::{level}::left alone: {label}: {why}")
                continue
            if dry_run:
                print(f"would re-run {label}: {why}")
                continue
            proc = subprocess.run(
                ["gh", "api", "-X", "POST", f"repos/{repo}/actions/runs/{run['id']}/rerun-failed-jobs"],
                capture_output=True, text=True)
            if proc.returncode != 0:
                errors += 1
                print(f"::error::could not re-run {label}: {proc.stderr.strip()}")
            else:
                print(f"::notice::re-ran {label}: {why}")
    return 1 if errors else 0


def self_test() -> int:
    import yaml  # here only: the sweep needs nothing beyond the standard library

    failures: list[str] = []

    def check(label, got, want):
        if got != want:
            failures.append(f"{label}: got {got!r}, want {want!r}")

    def run(i=1, event="schedule", branch="main", attempt=1, status="completed", conclusion="failure"):
        return {"id": i, "event": event, "head_branch": branch, "run_attempt": attempt, "status": status,
                "conclusion": conclusion, "head_sha": "a" * 40,
                "head_repository": {"full_name": "o/r", "owner": {"login": "o"}}}

    def job(i, name, conclusion="success", steps=1):
        return {"id": i, "name": name, "conclusion": conclusion, "steps": [{}] * steps}

    mac = job(1, "Bindings / Ruby (macos-latest)", "cancelled", 0)
    gate = job(2, GATE_JOB, "failure", 8)
    ok = job(3, "Core / Lint")
    broken = job(4, "Core / Workspace Tests (ubuntu-26.04)", "failure", 9)
    stopped = job(5, "Bindings / Go (macos-latest)", "cancelled", 0)

    check("a lost runner alone is re-run", verdict(run(), [mac, gate, ok], {1}, None)[0], True)
    check("a real failure beside it is not", verdict(run(), [mac, gate, broken], {1}, None)[0], False)
    check("a cancelled job without the annotation counts as its own failure",
          verdict(run(), [mac, gate, stopped], {1}, None)[0], False)
    check("a red gate with no lost runner is not", verdict(run(), [gate, ok], set(), None)[0], False)
    check("the last allowed attempt is not retried",
          [verdict(run(attempt=a), [mac, gate], {1}, None)[0] for a in (MAX_ATTEMPTS - 1, MAX_ATTEMPTS)],
          [True, False])
    pr = run(event="pull_request", branch="feat/x")
    check("a pull request moved on, closed, draft, ready",
          [verdict(pr, [mac, gate], {1}, p)[0] for p in (None, {"draft": True}, {"draft": False})],
          [False, False, True])
    check("only an unstarted, cancelled job is asked about",
          [may_be_unacquired(j) for j in (mac, gate, ok, broken, job(6, "x", "cancelled", 2))],
          [True, False, False, False, False])
    check("a newer unfinished run supersedes; another branch or event does not",
          [r["id"] for r in newest([run(1), run(2, status="queued"), run(3, branch="b"), run(4, event="push")])],
          [2, 3, 4])
    check("no publishing run is watched",
          ("release.yml" in WATCHED, WATCHED["python.yml"] & {"workflow_dispatch", "release"}), (False, frozenset()))

    # `workflow_run` names workflows by title, so a renamed one would silently start no sweep.
    workflows = pathlib.Path(__file__).resolve().parent.parent / ".github" / "workflows"
    parsed = {f: yaml.safe_load((workflows / f).read_text()) for f in (*WATCHED, "rerun-unacquired.yml")}
    trigger = parsed["rerun-unacquired.yml"][True]["workflow_run"]  # YAML 1.1 reads the key `on` as True
    check("the workflows that start a sweep are the watched ones",
          (sorted(trigger["workflows"]), trigger["types"]), (sorted(parsed[f]["name"] for f in WATCHED), ["completed"]))

    # The sweep end to end: the request it sends, and that a dry run sends none.
    posts: list[list[str]] = []
    note = {"message": "The job was not acquired by Runner of type hosted even after multiple attempts"}

    def pages(path):
        if "/workflows/ci.yml/" in path:
            return [{"workflow_runs": [run(7)]}]
        if "/workflows/" in path:
            return [{"workflow_runs": []}]
        if "/jobs?" in path:
            return [{"jobs": [mac, gate]}, {"jobs": [ok]}]
        return [[note]] if "/check-runs/1/" in path else [[]]

    def fake_run(args, **_kw):
        posts.append(args)
        return subprocess.CompletedProcess(args, 0, "", "")

    saved = release_ci_gate._pages, subprocess.run
    release_ci_gate._pages, subprocess.run = pages, fake_run
    try:
        now = datetime.datetime(2026, 1, 2, tzinfo=datetime.timezone.utc)
        # Captured: a `::notice::re-ran` from a fixture would annotate the CI run.
        with contextlib.redirect_stdout(io.StringIO()):
            dry, sent = sweep("o/r", now, True), list(posts)
            real = sweep("o/r", now, False)
        check("exit codes", (dry, real), (0, 0))
        check("dry run sends nothing", sent, [])
        check("sweep re-runs the failed jobs of that run", [p[-1] for p in posts],
              ["repos/o/r/actions/runs/7/rerun-failed-jobs"])
    finally:
        release_ci_gate._pages, subprocess.run = saved

    for f in failures:
        print(f"::error::rerun_unacquired self-test: {f}")
    if not failures:
        print("rerun_unacquired --self-test: all cases passed")
    return 1 if failures else 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--repo")
    args = ap.parse_args()
    if args.self_test:
        return self_test()
    if not args.repo:
        ap.error("--repo is required")
    return sweep(args.repo, datetime.datetime.now(datetime.timezone.utc), args.dry_run)


if __name__ == "__main__":
    sys.exit(main())
