#!/usr/bin/env python3
"""Read-only GitHub Actions evidence checks with bounded API request budgets.

Covers pull-request push-reuse eligibility (`--pr-eligible`), main-push proof
verification (`--push-proof`), nightly edge candidate selection
(`--edge-select <main-sha> [<tag-sha>]`), and exact-SHA edge confirmation
(`--edge-confirm <sha>`).
"""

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
MAX_ACTIONS_PAGES = 10
ACTIONS_PER_PAGE = 100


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


def _parse_rev_list(cmd: list[str]) -> list[str] | None:
    res = subprocess.run(cmd, capture_output=True, text=True)
    if res.returncode != 0:
        return None
    commits: list[str] = []
    for raw in res.stdout.splitlines():
        sha = raw.strip()
        if not sha:
            continue
        if not is_sha(sha):
            return None
        commits.append(sha)
    return commits


def git_first_parent_chain(main_sha: str, stop_inclusive: str | None) -> list[str] | None:
    if stop_inclusive is None:
        chain = _parse_rev_list(["git", "rev-list", "--first-parent", main_sha])
        return chain if chain else None
    if not git_is_ancestor(stop_inclusive, main_sha):
        return None
    if stop_inclusive == main_sha:
        return [main_sha]
    first_parents = _parse_rev_list(
        ["git", "rev-list", "--first-parent", f"{stop_inclusive}..{main_sha}"]
    )
    descendants = _parse_rev_list(
        ["git", "rev-list", "--ancestry-path", f"{stop_inclusive}..{main_sha}"]
    )
    if first_parents is None or descendants is None:
        return None
    descendant_set = set(descendants)
    chain = [sha for sha in first_parents if sha in descendant_set]
    chain.append(stop_inclusive)
    return chain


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
    script_dir = os.path.dirname(os.path.abspath(__file__))
    scope_script = os.path.join(script_dir, "check-docs-units-and-budget.sh")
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
        run_repo_obj = run.get("repository")
        head_repo_obj = run.get("head_repository")
        run_repo = run_repo_obj.get("full_name") if isinstance(run_repo_obj, dict) else None
        head_repo = head_repo_obj.get("full_name") if isinstance(head_repo_obj, dict) else None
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
        step for step in steps if isinstance(step, dict) and step.get("name") == PROOF_STEP
    ]
    if len(proof_steps) != 1:
        return finish(False, "missing-or-duplicate-proof-step")
    if proof_steps[0].get("status") != "completed" or proof_steps[0].get("conclusion") != "success":
        return finish(False, "proof-step-not-green")
    return finish(True, "verified-pr-run")


def _matching_main_push_run(run: object, repo: str) -> dict[str, object] | None:
    if not isinstance(run, dict):
        return None
    if run.get("event") != "push" or run.get("head_branch") != "main":
        return None
    run_repo_obj = run.get("repository")
    if isinstance(run_repo_obj, dict) and run_repo_obj.get("full_name") != repo:
        return None
    head_repo_obj = run.get("head_repository")
    if isinstance(head_repo_obj, dict) and head_repo_obj.get("full_name") != repo:
        return None
    head_sha = run.get("head_sha")
    if not isinstance(head_sha, str) or not is_sha(head_sha):
        return None
    return run


def _run_order_key(run: dict[str, object]) -> tuple[int, int]:
    run_id = run.get("id")
    attempt = run.get("run_attempt")
    id_num = run_id if isinstance(run_id, int) else 0
    att_num = attempt if isinstance(attempt, int) else 0
    return (id_num, att_num)


def _is_run_green(run: dict[str, object]) -> bool:
    return run.get("status") == "completed" and run.get("conclusion") == "success"


def _verify_exact_ci_run(
    tracker: BudgetTracker, repo: str, sha: str
) -> tuple[bool | None, str]:
    """Queries the latest `ci.yml` main push run for one exact SHA.

    Returns `(True, "confirmed")` when the latest run completed with success,
    `(False, reason)` when absent or not green, or `(None, reason)` on API
    failure / malformed or incomplete payload.
    """
    runs_url = (
        f"repos/{repo}/actions/workflows/ci.yml/runs"
        f"?branch=main&event=push&head_sha={sha}&per_page={ACTIONS_PER_PAGE}"
    )
    runs_data = tracker.get_json("runs", runs_url)
    if not isinstance(runs_data, dict):
        return None, "runs-api-error"
    total_runs = runs_data.get("total_count")
    workflow_runs = runs_data.get("workflow_runs")
    if not isinstance(total_runs, int) or not isinstance(workflow_runs, list):
        return None, "invalid-runs-payload"
    if total_runs > len(workflow_runs):
        return None, "incomplete-runs-page"

    latest: dict[str, object] | None = None
    for item in workflow_runs:
        matched = _matching_main_push_run(item, repo)
        if matched is None or matched.get("head_sha") != sha:
            continue
        if latest is None or _run_order_key(matched) > _run_order_key(latest):
            latest = matched

    if latest is None:
        return False, "no-ci-run"
    status = latest.get("status")
    conclusion = latest.get("conclusion")
    if status == "completed" and conclusion == "success":
        return True, "confirmed"
    if status == "completed":
        label = conclusion if isinstance(conclusion, str) and conclusion else "unknown"
        return False, f"ci-{label}"
    label = status if isinstance(status, str) and status else "unknown"
    return False, f"ci-{label}"


def edge_select(main_sha: str, tag_sha_raw: str) -> int:
    tracker = BudgetTracker("edge_prepare", complete_lookup_cost=2)

    def fail_closed(reason: str) -> int:
        tracker.write_summary(reason)
        sys.stderr.write(f"ci-evidence: {reason}\n")
        return 1

    def finish(selected: str, reason: str) -> int:
        tracker.write_summary(reason)
        print(f"selected_sha={selected}")
        print(f"reason={reason}")
        return 0

    repo = os.environ.get("GITHUB_REPOSITORY", "")
    if not repo or not is_sha(main_sha):
        return fail_closed("invalid-edge-select-inputs")
    tag_sha: str | None = None
    if tag_sha_raw:
        if not is_sha(tag_sha_raw):
            return fail_closed("invalid-edge-tag-sha")
        tag_sha = tag_sha_raw

    candidates = git_first_parent_chain(main_sha, tag_sha)
    if not candidates:
        return fail_closed("unusable-first-parent-chain")

    latest_by_sha: dict[str, dict[str, object]] = {}
    total_seen = 0
    total_available: int | None = None

    for page in range(1, MAX_ACTIONS_PAGES + 1):
        if page > 1 and not tracker.can_spend(remaining_in_current=2):
            return fail_closed("low-allowance")
        runs_url = (
            f"repos/{repo}/actions/workflows/ci.yml/runs"
            f"?branch=main&event=push&per_page={ACTIONS_PER_PAGE}&page={page}"
        )
        runs_data = tracker.get_json("runs", runs_url)
        if not isinstance(runs_data, dict):
            return fail_closed("runs-api-error")
        total_count = runs_data.get("total_count")
        workflow_runs = runs_data.get("workflow_runs")
        if not isinstance(total_count, int) or not isinstance(workflow_runs, list):
            return fail_closed("invalid-runs-payload")
        if total_available is None:
            total_available = total_count
        expected_cap = min(total_count, MAX_ACTIONS_PAGES * ACTIONS_PER_PAGE)
        total_seen += len(workflow_runs)
        if len(workflow_runs) < ACTIONS_PER_PAGE and total_seen < expected_cap:
            return fail_closed("incomplete-runs-page")

        for item in workflow_runs:
            matched = _matching_main_push_run(item, repo)
            if matched is None:
                continue
            sha = matched["head_sha"]
            if not isinstance(sha, str):
                continue
            prev = latest_by_sha.get(sha)
            if prev is None or _run_order_key(matched) > _run_order_key(prev):
                latest_by_sha[sha] = matched

        exhausted_all = total_seen >= total_count or (len(workflow_runs) == 0 and total_count == 0)

        # Evaluate canonical first-parent candidates newest-first.
        # A green candidate `cand` whose latest attempt is attempt 1 (or with
        # every newer candidate already seen and ruled ineligible, or once all
        # pages are exhausted) cannot be overtaken by a hidden run on a later
        # page because main push runs appear newest-first.
        missing_ahead = False
        chosen: str | None = None
        decisive = False
        for cand in candidates:
            run = latest_by_sha.get(cand)
            if run is None:
                missing_ahead = True
                continue
            if _is_run_green(run):
                attempt = run.get("run_attempt")
                is_first_attempt = not isinstance(attempt, int) or attempt <= 1
                if not missing_ahead or is_first_attempt or exhausted_all:
                    chosen = cand
                    decisive = True
                    break
                # Missing newer candidate ahead of a rerun green candidate:
                # keep paging until that newer candidate is resolved or pages end.
                break
            # Observed non-green latest run rules this candidate out; continue
            # walking older first parents.

        if decisive and chosen is not None:
            if not tracker.can_spend(remaining_in_current=1):
                return fail_closed("low-allowance")
            ok, reason = _verify_exact_ci_run(tracker, repo, chosen)
            if ok is None:
                return fail_closed(reason)
            if not ok:
                return fail_closed(f"selected-exact-proof-failed:{reason}")
            return finish(chosen, "selected")

        if exhausted_all:
            return finish("", "no-eligible-candidate")

        # If the published edge tag itself was observed at attempt 1 and every
        # strictly newer candidate was either ruled non-green or absent before
        # it, no strictly newer commit can appear on older pages.
        if tag_sha is not None:
            tag_run = latest_by_sha.get(tag_sha)
            if tag_run is not None and not _is_run_green(tag_run):
                attempt = tag_run.get("run_attempt")
                if not isinstance(attempt, int) or attempt <= 1:
                    return finish("", "no-eligible-candidate")

    return fail_closed("truncated-runs-window")


def edge_confirm(sha: str) -> int:
    tracker = BudgetTracker("edge_confirm", complete_lookup_cost=1)

    def fail_closed(reason: str) -> int:
        tracker.write_summary(reason)
        sys.stderr.write(f"ci-evidence: {reason}\n")
        return 1

    def finish(confirmed: bool, reason: str) -> int:
        tracker.write_summary(reason)
        print(f"confirmed={'true' if confirmed else 'false'}")
        print(f"reason={reason}")
        return 0

    repo = os.environ.get("GITHUB_REPOSITORY", "")
    if not repo or not is_sha(sha):
        return fail_closed("invalid-edge-confirm-inputs")
    ok, reason = _verify_exact_ci_run(tracker, repo, sha)
    if ok is None:
        return fail_closed(reason)
    return finish(ok, reason)


def parse_edge_releases(page_json_path: str, matches_out_path: str) -> int:
    try:
        with open(page_json_path, encoding="utf-8") as handle:
            data: object = json.load(handle)
    except (OSError, json.JSONDecodeError):
        return 2
    if not isinstance(data, list):
        return 2
    with open(matches_out_path, "a", encoding="utf-8") as out:
        for item in data:
            if isinstance(item, dict) and item.get("tag_name") == "edge":
                out.write("draft\n" if item.get("draft") else "published\n")
    print(len(data))
    return 0


def main(argv: list[str]) -> int:
    if argv == ["--pr-eligible"]:
        return pr_eligible()
    if argv == ["--push-proof"]:
        return push_proof()
    if len(argv) in (2, 3) and argv[0] == "--edge-select":
        tag = argv[2] if len(argv) == 3 else ""
        return edge_select(argv[1], tag)
    if len(argv) == 2 and argv[0] == "--edge-confirm":
        return edge_confirm(argv[1])
    if len(argv) == 3 and argv[0] == "--parse-edge-releases":
        return parse_edge_releases(argv[1], argv[2])
    sys.stderr.write(
        "usage: scripts/ci-evidence.py "
        "[--pr-eligible | --push-proof | --edge-select MAIN [TAG] | "
        "--edge-confirm SHA | --parse-edge-releases PAGE_JSON MATCHES_OUT]\n"
    )
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
