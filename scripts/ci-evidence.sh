#!/bin/sh
# Read-only GitHub Actions evidence checks with bounded API request budgets
# (project/instrukt/policy/testing, project/instrukt/spec/domain/distribution).
#   scripts/ci-evidence.sh --pr-eligible
#   scripts/ci-evidence.sh --push-proof
#   scripts/ci-evidence.sh --edge-macos-base <published-sha> <head-sha>
set -eu

script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
export CI_EVIDENCE_SCRIPT_DIR="$script_dir"

exec python3 - "$@" <<'PY'
import json
import os
import re
import subprocess
import sys

SHA_RE = re.compile(r"^[0-9a-f]{40}$")
ZERO_SHA = "0" * 40
REQUIRED_JOBS = (
    "shellcheck",
    "fmt, clippy, test (ubuntu-latest)",
    "dependency audit",
    "pinned Graphify contract",
    "pinned T3 contract",
)
PROOF_STEP = "Record push-reuse proof"
EDGE_MACOS_RE = re.compile(
    r"^macos / clippy, test, doctests \(macos-latest\) \[([0-9a-f]{40})\]$"
)


def is_sha(val: str) -> bool:
    return bool(SHA_RE.match(val))


def git_is_ancestor(base: str, head: str) -> bool:
    res = subprocess.run(
        ["git", "merge-base", "--is-ancestor", base, head],
        capture_output=True,
    )
    return res.returncode == 0


def git_rev_parse(spec: str) -> str | None:
    res = subprocess.run(
        ["git", "rev-parse", "--verify", spec],
        capture_output=True,
        text=True,
    )
    if res.returncode != 0:
        return None
    out = res.stdout.strip()
    return out if is_sha(out) else None


def parse_gh_response(raw: str) -> tuple[dict[str, str], object | None]:
    headers: dict[str, str] = {}
    body = raw
    if raw.startswith("HTTP/"):
        sep = "\r\n\r\n" if "\r\n\r\n" in raw else "\n\n"
        while body.startswith("HTTP/") and sep in body:
            head_block, body = body.split(sep, 1)
            headers = {}
            for line in head_block.splitlines()[1:]:
                if ":" in line:
                    k, v = line.split(":", 1)
                    headers[k.strip().lower()] = v.strip()
    try:
        return headers, json.loads(body)
    except json.JSONDecodeError:
        return headers, None


class BudgetTracker:
    def __init__(self, caller: str, complete_lookup_cost: int) -> None:
        self.caller = caller
        self.complete_lookup_cost = complete_lookup_cost
        self.runs_calls = 0
        self.jobs_calls = 0
        self.uncharged_calls = 0
        self.low_allowance = False
        self.last_remaining: int | None = None

    def can_spend(self, remaining_in_current: int) -> bool:
        if self.last_remaining is None:
            return True
        if self.last_remaining < self.complete_lookup_cost + remaining_in_current:
            self.low_allowance = True
            return False
        return True

    def get_json(self, kind: str, endpoint: str) -> object | None:
        if kind == "runs":
            self.runs_calls += 1
        else:
            self.jobs_calls += 1
        res = subprocess.run(
            ["gh", "api", "--include", "--method", "GET", endpoint],
            capture_output=True,
            text=True,
        )
        headers, payload = parse_gh_response(res.stdout)
        rem_raw = headers.get("x-ratelimit-remaining")
        if rem_raw is not None:
            if rem_raw.isdigit():
                self.last_remaining = int(rem_raw)
            else:
                self.last_remaining = 0
                self.low_allowance = True
        if res.returncode != 0:
            return None
        return payload

    def write_summary(self, outcome: str) -> None:
        path = os.environ.get("GITHUB_STEP_SUMMARY", "")
        if not path:
            return
        total = self.runs_calls + self.jobs_calls
        allowance = "low" if self.low_allowance else "ok"
        block = (
            f"### CI Evidence Actions Budget ({self.caller})\n"
            f"- charged_requests: {total} (runs: {self.runs_calls}, jobs: {self.jobs_calls})\n"
            f"- uncharged_requests: {self.uncharged_calls}\n"
            f"- allowance: {allowance}\n"
            f"- outcome: {outcome}\n\n"
        )
        with open(path, "a", encoding="utf-8") as handle:
            handle.write(block)


def pr_eligible() -> int:
    def emit(ok: bool, reason: str) -> int:
        print(f"eligible={'true' if ok else 'false'}")
        print(f"reason={reason}")
        return 0

    if os.environ.get("GITHUB_EVENT_NAME") != "pull_request":
        return emit(False, "not-pull-request")
    repo = os.environ.get("GITHUB_REPOSITORY", "")
    if not repo:
        return emit(False, "missing-repository")
    if os.environ.get("PR_BASE_REPO", "") != repo or os.environ.get("PR_HEAD_REPO", "") != repo:
        return emit(False, "repository-mismatch")
    if os.environ.get("PR_BASE_REF", "") != "main":
        return emit(False, "non-main-base")
    base_sha = os.environ.get("BASE_SHA", "")
    head_sha = os.environ.get("HEAD_SHA", "")
    if not is_sha(base_sha) or not is_sha(head_sha):
        return emit(False, "invalid-pr-sha")
    if not os.environ.get("GITHUB_HEAD_REF", ""):
        return emit(False, "missing-head-ref")
    if not git_is_ancestor(base_sha, head_sha):
        return emit(False, "base-not-ancestor")
    checked_tree = git_rev_parse("HEAD^{tree}")
    head_tree = git_rev_parse(f"{head_sha}^{{tree}}")
    if not checked_tree or checked_tree != head_tree:
        return emit(False, "merge-tree-mismatch")
    scope_script = os.path.join(
        os.environ["CI_EVIDENCE_SCRIPT_DIR"], "check-docs-units-and-budget.sh"
    )
    scope = subprocess.run([scope_script, "--scope"], capture_output=True, text=True)
    if scope.returncode != 0:
        return emit(False, "scope-check-failed")
    if scope.stdout.strip() != "canonical":
        return emit(False, "non-canonical-scope")
    return emit(True, "canonical-equivalent")


def push_proof() -> int:
    tracker = BudgetTracker("push_proof", complete_lookup_cost=2)

    def finish(reused: bool, reason: str) -> int:
        tracker.write_summary(reason)
        print(f"reused={'true' if reused else 'false'}")
        print(f"reason={reason}")
        return 0

    if os.environ.get("GITHUB_EVENT_NAME") != "push":
        return finish(False, "not-push-event")
    if os.environ.get("GITHUB_REF") != "refs/heads/main":
        return finish(False, "non-main-push")
    repo = os.environ.get("GITHUB_REPOSITORY", "")
    before = os.environ.get("BEFORE_SHA", "")
    after = os.environ.get("AFTER_SHA", "")
    gh_sha = os.environ.get("GITHUB_SHA", "")
    if not repo or not is_sha(before) or before == ZERO_SHA or not is_sha(after) or after != gh_sha:
        return finish(False, "invalid-push-identity")
    if not git_is_ancestor(before, after):
        return finish(False, "before-not-ancestor")

    runs_url = f"repos/{repo}/actions/workflows/ci.yml/runs?event=pull_request&head_sha={after}&per_page=100"
    runs_data = tracker.get_json("runs", runs_url)
    if not isinstance(runs_data, dict):
        return finish(False, "runs-api-error")
    total_runs = runs_data.get("total_count")
    workflow_runs = runs_data.get("workflow_runs")
    if not isinstance(total_runs, int) or not isinstance(workflow_runs, list):
        return finish(False, "invalid-runs-payload")
    if total_runs > len(workflow_runs):
        return finish(False, "incomplete-runs-page")

    latest = None
    for run in workflow_runs:
        if not isinstance(run, dict):
            continue
        if run.get("event") != "pull_request" or run.get("head_sha") != after:
            continue
        run_repo = (run.get("repository") or {}).get("full_name") if isinstance(run.get("repository"), dict) else None
        head_repo = (run.get("head_repository") or {}).get("full_name") if isinstance(run.get("head_repository"), dict) else None
        if run_repo == repo and head_repo == repo:
            latest = run
            break
    if latest is None:
        return finish(False, "no-matching-pr-run")
    if latest.get("status") != "completed" or latest.get("conclusion") != "success":
        return finish(False, "latest-pr-run-not-green")
    run_id = latest.get("id")
    attempt = latest.get("run_attempt")
    if not isinstance(run_id, int) or run_id <= 0 or not isinstance(attempt, int) or attempt <= 0:
        return finish(False, "invalid-run-metadata")

    if not tracker.can_spend(remaining_in_current=1):
        return finish(False, "low-allowance")

    jobs_url = f"repos/{repo}/actions/runs/{run_id}/attempts/{attempt}/jobs?per_page=100"
    jobs_data = tracker.get_json("jobs", jobs_url)
    if not isinstance(jobs_data, dict):
        return finish(False, "jobs-api-error")
    total_jobs = jobs_data.get("total_count")
    jobs = jobs_data.get("jobs")
    if not isinstance(total_jobs, int) or not isinstance(jobs, list):
        return finish(False, "invalid-jobs-payload")
    if total_jobs > len(jobs):
        return finish(False, "incomplete-jobs-page")

    expected_changes = f"changed inputs ({before}..{after})"
    counts: dict[str, int] = {name: 0 for name in (*REQUIRED_JOBS, expected_changes)}
    changes_job: dict[str, object] | None = None
    for job in jobs:
        if not isinstance(job, dict):
            return finish(False, "invalid-job-entry")
        if "run_id" in job and job.get("run_id") != run_id:
            return finish(False, "job-run-mismatch")
        if "run_attempt" in job and job.get("run_attempt") != attempt:
            return finish(False, "job-attempt-mismatch")
        name = job.get("name")
        if not isinstance(name, str):
            continue
        if name.startswith("changed inputs") and name != expected_changes:
            return finish(False, "changes-binding-mismatch")
        if name in counts:
            counts[name] += 1
            if job.get("status") != "completed" or job.get("conclusion") != "success":
                return finish(False, "required-job-not-green")
            if name == expected_changes:
                changes_job = job

    if any(count != 1 for count in counts.values()) or changes_job is None:
        return finish(False, "missing-or-duplicate-required-job")

    steps = changes_job.get("steps")
    if not isinstance(steps, list):
        return finish(False, "missing-proof-step")
    proof_steps = [
        step for step in steps
        if isinstance(step, dict) and step.get("name") == PROOF_STEP
    ]
    if len(proof_steps) != 1:
        return finish(False, "missing-or-duplicate-proof-step")
    if proof_steps[0].get("status") != "completed" or proof_steps[0].get("conclusion") != "success":
        return finish(False, "proof-step-not-green")
    return finish(True, "verified-pr-run")


def edge_macos_base(published_sha: str, head_sha: str) -> int:
    tracker = BudgetTracker("edge_history", complete_lookup_cost=5)

    def finish(verified: str, reason: str) -> int:
        tracker.write_summary(reason)
        print(f"verified_sha={verified}")
        print(f"reason={reason}")
        return 0

    repo = os.environ.get("GITHUB_REPOSITORY", "")
    if not repo or not is_sha(published_sha) or not is_sha(head_sha) or not git_is_ancestor(published_sha, head_sha):
        return finish(published_sha, "invalid-edge-baseline")
    if published_sha == head_sha:
        return finish(published_sha, "already-at-published")

    current_run_raw = os.environ.get("GITHUB_RUN_ID", "")
    current_run_id = int(current_run_raw) if current_run_raw.isdigit() else None

    runs_url = f"repos/{repo}/actions/workflows/edge-release.yml/runs?event=workflow_run&per_page=100"
    runs_data = tracker.get_json("runs", runs_url)
    if not isinstance(runs_data, dict):
        return finish(published_sha, "runs-api-error")
    workflow_runs = runs_data.get("workflow_runs")
    if not isinstance(workflow_runs, list):
        return finish(published_sha, "invalid-runs-payload")

    inspected = 0
    cap_hit = False
    for run in workflow_runs:
        if not isinstance(run, dict):
            continue
        run_id = run.get("id")
        attempt = run.get("run_attempt")
        if not isinstance(run_id, int) or run_id <= 0 or not isinstance(attempt, int) or attempt <= 0:
            continue
        if current_run_id is not None and run_id == current_run_id:
            continue
        if run.get("event") != "workflow_run":
            continue
        run_repo = (run.get("repository") or {}).get("full_name") if isinstance(run.get("repository"), dict) else None
        if run_repo != repo:
            continue
        if run.get("status") != "completed" or run.get("conclusion") != "success":
            continue
        if inspected >= 4:
            cap_hit = True
            break
        if not tracker.can_spend(remaining_in_current=4 - inspected):
            return finish(published_sha, "low-allowance")
        inspected += 1
        jobs_url = f"repos/{repo}/actions/runs/{run_id}/attempts/{attempt}/jobs?per_page=100"
        jobs_data = tracker.get_json("jobs", jobs_url)
        if not isinstance(jobs_data, dict):
            return finish(published_sha, "jobs-api-error")
        total_jobs = jobs_data.get("total_count")
        jobs = jobs_data.get("jobs")
        if not isinstance(total_jobs, int) or not isinstance(jobs, list) or total_jobs > len(jobs):
            return finish(published_sha, "incomplete-jobs-page")

        matched: list[tuple[dict[str, object], str]] = []
        for job in jobs:
            if not isinstance(job, dict):
                return finish(published_sha, "invalid-job-entry")
            if "run_id" in job and job.get("run_id") != run_id:
                return finish(published_sha, "job-run-mismatch")
            if "run_attempt" in job and job.get("run_attempt") != attempt:
                return finish(published_sha, "job-attempt-mismatch")
            name = job.get("name")
            if not isinstance(name, str):
                continue
            m = EDGE_MACOS_RE.match(name)
            if m:
                matched.append((job, m.group(1)))
        if len(matched) != 1:
            continue
        job_obj, v_sha = matched[0]
        if job_obj.get("status") != "completed" or job_obj.get("conclusion") != "success":
            continue
        if v_sha != published_sha and git_is_ancestor(published_sha, v_sha) and git_is_ancestor(v_sha, head_sha):
            return finish(v_sha, "verified-edge-macos")

    return finish(published_sha, "budget-cap-reached" if cap_hit else "no-newer-macos-evidence")


def main(argv: list[str]) -> int:
    if argv == ["--pr-eligible"]:
        return pr_eligible()
    if argv == ["--push-proof"]:
        return push_proof()
    if len(argv) == 3 and argv[0] == "--edge-macos-base":
        return edge_macos_base(argv[1], argv[2])
    sys.stderr.write(
        "usage: scripts/ci-evidence.sh [--pr-eligible | --push-proof | --edge-macos-base PUB HEAD]\n"
    )
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
PY
