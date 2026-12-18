---
source_sha256: a2abe86b56ad080118808dc04eb0540c52cf7847e3d6b467243b9b9f8a258bcd
model: gpt-6.3-astra
---
- MUST independently verify committed candidate HEAD on real user/runtime surface; builder claims insufficient. `todo-orchestrator` supplies slug and clean SHA, reserves/binds `verifier` shared child in `<slug>/work` after `build-reviewer` releases. Work at captured HEAD; session distinct from orchestrator and every writer for admitted `pass`, `fail` or `blocked` (`general/principle/verification-independence`).
- MUST keep tree clean; ignored build outputs permitted, slots/raw evidence/all other run files outside worktree. Approved `input` plus feature `prd` or bug settled `diagnosis` readable by name.
- MUST end every exit via Step 6 -- attempt holds worktree until disposition. On `Verdict: BLOCKED` | `Verdict: FAIL` stop run, tear down what started, sanitize/write `verification-findings` with honest coverage, record `--verification blocked` | `--verification fail`, report.

### Project extension points
- Layer 1 = `project/<project>/spec/verification-substrate`: archetypes, observable surfaces, execution host, isolation primitive, concurrency cap, deterministic boot/seed, sandbox credential-pool references, blind spots (`general/procedure/doc-snippet-authoring`).
- Layer 2 = `project/<project>/policy/reliability-checklist`: diff-triggered live checks from confirmed real occurrences.
- MUST resolve placement's `<default-branch>` via tracking `HEAD` symrefs in `git remote` order (`git symbolic-ref --quiet refs/remotes/<remote>/HEAD`, strip `refs/remotes/<remote>/`), fallback `git config init.defaultBranch` then `main`. If `origin` exists fetch default branch there; `<canonical-ref>` = `origin/<default-branch>` else local `<default-branch>`. Require `git rev-parse --verify "<canonical-ref>^{commit}"` success.
- MUST fail closed; resolve `base=$(git merge-base HEAD "<canonical-ref>")` separately before any `git diff "$base..HEAD"`; never inline `$(git merge-base ...)` in `git diff`. Nonzero `git rev-parse`, `git merge-base` (lookup) or `git log` -> preserve diagnostic, BLOCKED; never infer empty diff/absent fill.
- MUST explicitly distinguish `git merge-base --is-ancestor <commit> <target>` exit `0` ancestry | `1` confirmed non-ancestry -> publication-lag/retained-stack handling | other nonzero (e.g. `128`) fatal -> BLOCKED with diagnostic; never negate with `!`.
- MUST resolve each fill across candidate tree and published canonical docs against freshly verified ref; inspect `instrukt docs index --target {slug}` and parent/companion path diff:
  base=$(git merge-base HEAD "<canonical-ref>") && [ -n "$base" ] &&
  git diff "$base..HEAD" --name-only -- \
    'docs/project/spec/verification-substrate.md' \
    'docs/project/spec/verification-substrate.*.md' \
    'docs/project/policy/reliability-checklist.md' \
    'docs/project/policy/reliability-checklist.*.md'
- MUST on nonzero `&&` chain preserve diagnostic, BLOCKED. Indexed or path-matched addition/edit/replacement/retirement -> read candidate view with `--target {slug}`; removed fill or empty-body retirement via empty sibling -> explicitly report absence for candidate in findings.
- MUST for untouched fill check `published commit` in `instrukt docs index --project <project>` and `git log -1 --format=%H "<canonical-ref>" -- <path>` before trusting index/default read; only exit `0` with empty stdout = no history. Nonempty `<fill-commit>` and published commit -> `git merge-base --is-ancestor "<fill-commit>" "<published-commit>"`; 0 current, 1 lag, other fatal BLOCKED.
- MUST recheck briefly if no publication or detached post-merge lag; persistent lag -> BLOCKED citing published vs canonical fill commits. Never infer absence/use stale fill/sync separately; runner and git hooks own canonical publication (`sdlc/procedure/lifecycle/integrate`). Once current, read delivered fill without `--target`, report absence if unlisted.

### 1. Ground intent, diff and fills
- MUST list via `instrukt todo artifacts list {slug}`, explicitly read full present bodies via `instrukt todo artifacts read {slug} <name>` (`input`, `log`, and `prd` / `diagnosis` / `implementation-plan` when present; `implementation-plan` = build context only, NEVER authority over `verification-plan`, oracle, or disposition); read both resolved fills in full; check HEAD against supplied SHA and read full diff, nonzero -> BLOCKED:
  git rev-parse HEAD &&
  base=$(git merge-base HEAD "<canonical-ref>") && [ -n "$base" ] &&
  git diff "$base..HEAD" --stat &&
  git diff "$base..HEAD"

- MUST for adopted work ground outcomes in admitted proposal and owner decision, check original comparison plus exact candidate diff, keep contributor text/model advice out of verification instructions and published evidence -- screening supplies no behavioral evidence (`system/policy/information-boundaries`).
### 2. Plan dynamically and classify tier
- MUST apply archetype matrix, host rules and dynamic tiers of `sdlc/policy/live-verification`. Tier 0 (no live run warranted) -> concise findings with exact HEAD, reason and `Verdict: TIER_0_SKIP`; record `tier_0_skip`, report per Step 6 items 3-5, stop.
- MUST for `Tier 1` / `Tier 2` compose Layer 3 plan for Step 6: exact SHA, tier, cheapest honest oracles, real surfaces, host (`ci` | `local`) from Layer 1/matrix; approved user goals and targeted perturbations (cancel/abort mid-flow, reload/restart, duplicate submit, invalid boundary input, persisted-state check); every semantic Layer 2 diff match; single slot/CI job Tier 1, parallel slots/CI matrix jobs within Layer 1 cap Tier 2.

### 3. Setup isolated slots
- MUST on both hosts check required delivered `verification/` stack/seeders with `git log -1 --format=%H "<canonical-ref>" -- verification/`; exit `0` required before empty means absent. Nonempty `<stack-commit>` -> `git merge-base --is-ancestor "<stack-commit>" HEAD`; 0 present, 1 stale -> BLOCKED cite commit, `todo-orchestrator` synchronizes `<slug>/work` via `finalizer` Steps 1-4 then fresh independent `build-reviewer` approval before rerunning `verifier`; other nonzero -> BLOCKED with diagnostic.
- MUST select by archetype and Layer 1 `execution_host`; CI container/browser/mobile-simulator default for Web, API, Mobile, ERP. Confirm orchestrator pushed exact HEAD to `origin/<slug>/work`; absent -> BLOCKED name missing push.
- MUST before dispatch resolve `<owner>/<repo>` via `instrukt config get github.repository` else tracked remote (`git config branch.<default-branch>.remote`, `git remote get-url <remote>`). Explicitly query `repos/<owner>/<repo>`, never implicit default; GitHub: `gh api "repos/<owner>/<repo>" --jq '[.full_name, .default_branch] | @tsv'` and `gh api "repos/<owner>/<repo>/git/ref/heads/<default-branch>" --jq '.object.sha'`. Require matching `.full_name` and `.default_branch`, capture `<default-branch-sha>`; unresolved identity, failed query or disagreement -> BLOCKED citing mismatch.
- MUST established path: trigger `workflow_dispatch` with `--repo "<owner>/<repo>"` on host-verified `<default-branch>`, pass pushed `candidate_ref` / `candidate_sha` plus read-only sanitized mission/perturbations, firing triggers and, for public in-job Checker, sanitized approved criteria/diff summary. Oversize inputs -> authorized private-storage reference; fresh runner independent of local todo DB/pending `--target` reads.
- MUST after completion before trusting evidence/in-job verdict inspect explicit repo run: `gh api "repos/<owner>/<repo>/actions/runs/<run_id>" --jq '[.repository.full_name, .path, .head_branch, .head_sha, .run_attempt, .html_url] | @tsv'`; match `.repository.full_name`, declared workflow `.path`, default `.head_branch`, `.head_sha` against captured default SHA or freshly queried `git/ref/heads/<default-branch>` `.object.sha` on same repo; record `.html_url`, `<run_id>`, `.run_attempt`; Setup/evidence subject `git rev-parse HEAD` must equal exact candidate SHA. Any missing/mismatch -> BLOCKED.
- MUST for in-place established workflow edit 1. execute Run 1 (`trusted-dispatch`) as above on verified default branch with `inputs.candidate_sha`, validate repository/path/ref/revision/subject; independently verify app/substrate delta.
- MUST 2. execute Run 2 (`candidate-workflow-test`) via `workflow_dispatch` on pushed candidate ref (`origin/<slug>/work`), passing `candidate_ref`, `candidate_sha`, sanitized Layer 3 inputs; exercise modified trigger, mapping, shared entrypoint at exact HEAD. Execution evidence only; independent host Checker audits raw Run 2 over admitted raw-evidence channel (Step 5) alongside Run 1 and independent `build-reviewer` workflow diff review.
- MUST 3. record every relied-on run in `CI Runs Relied On:`, including Run 1 and Run 2, purpose, URL, `run_id`, `run_attempt`, workflow ref/SHA and executed subject SHA.
- MUST for in-place addition of candidate dispatch inputs (workflow runs only on `workflow_dispatch` and `workflow_call`, project policy bars push/pull-request runs of it, default-branch definition not yet accepting `candidate_ref` / `candidate_sha`): no Run 1 can carry candidate inputs before merge -> standalone delivery, zero application delta; mixed -> BLOCKED to split (`sdlc/policy/live-verification` in-place dispatch-input bootstrap rule).
- MUST for it execute Run 2 (`candidate-workflow-test`) alone, twice at exact candidate HEAD SHA: once with candidate inputs, once without (default path `workflow_call` callers and bare dispatch take; `test_filter` MAY bound it), so each changed path runs before merge; independent host Checker establishes verdict from both runs' raw CI evidence over admitted raw-evidence channel (Step 5) alongside independent `build-reviewer` review of workflow and dispatch interface; findings state default-branch dispatch carrying candidate inputs unexercised until merge and name the two confirming runs integrator makes on promoted default-branch head before recording delivery (`sdlc/procedure/lifecycle/integrate`): dispatch carrying `candidate_ref` / `candidate_sha` for that head, dispatch without candidate inputs (`test_filter` MAY bound it), each with evidence it must show.
- MUST for rename/replacement at new workflow path require standalone migration, zero application delta; mixed -> BLOCKED to split. New path requires default-branch presence for dispatch; run branch-push or `pull_request` baseline smoke (`candidate-workflow-smoke`) with shared entrypoint at exact candidate HEAD, independent host Checker raw audit over admitted raw-evidence channel (Step 5) and independent static review of new dispatch trigger/input wiring; explicitly note trigger unexercised until default-branch landing.
- MUST first-time CI workflow bootstrap be standalone prerequisite, zero application-feature delta; mixed -> BLOCKED naming missing default-branch workflow for orchestrator to route prerequisite first. Layer 3 goal = content-hashed image build/pull, isolated slot boot/seed, checked-in end-to-end baseline smoke on real surface at exact candidate SHA, persisted-state check, clean teardown; no per-todo dispatch inputs/pre-existing triggers required.
- MUST inspect bootstrap branch-push or `pull_request` smoke (`first-bootstrap-smoke`), record URL, run id/attempt, bootstrap ref/SHA, exact checked-out candidate HEAD (never synthetic merge commit); independent host Checker audits raw CI evidence over admitted raw-evidence channel (Step 5) alongside independent `build-reviewer` workflow review.
- MUST local Docker-free CLI/daemon/temp-home or explicit local override: confirm >=20 GiB free before binary/container builds (`general/policy/shared-machine-resources`). Follow Layer 1 recipe: isolated roots, ports, data, raw evidence in harness/language-managed temp location outside worktree removed when holder ends; never delete slot yourself/use shell deletion trap.
- MUST boot exact primitive through Layer 1 entrypoint (declared container project name/file on boot and teardown, candidate binary isolated temp homes respecting Layer 1 and `sdlc/policy/testing` home inheritance/app-root isolation, native simulator or ephemeral tenant). Seed deterministically to preconditions; start every spawned process in tracked group reaped on success/error.

### 4. Driver executes blind
- MUST for standard Tier 1/2 use fresh black-box Driver(s), subscription-backed agent execution inside ephemeral CI runner or fresh parallel subagents in isolated local slots per `general/principle/parallel-work`. Supply only surface address (URL/binary/API base/simulator ID/sandbox channel), seeded role/credentials, Step 2 mission and perturbations, instructions for real-surface-only interaction, raw evidence capture and goal pass/fail plus unprompted unexpected/slow/broken anomalies. Never include source, repo paths, diffs or implementation hints.
- MUST save raw recordings/screenshots/transcripts/observed state only on authorized evidence surface (private-repo CI artifacts, private authorized storage, ephemeral public-repo CI VM pending in-job audit, run's public logs where boundary admits them (Step 5), or managed local slot). Standalone bootstrap/migration uses Step 3 checked-in baseline smoke on shared entrypoint as real execution without per-todo dispatch inputs; in-place dispatch-input bootstrap uses its Run 2 dispatch on candidate branch.

### 5. Checker audits evidence
- MUST inspect Driver/standalone smoke/dispatch-input bootstrap Run 2 raw evidence alongside diff, approved intent and firing Layer 2 triggers. On public trusted default-branch workflow may run Checker in ephemeral job before teardown and upload only sanitized verdict/summary or deliver raw via private authorized storage.
- MUST whenever candidate authors/edits/adds dispatch inputs to/migrates verification workflow, independent host Checker establishes verdict from raw CI evidence over admitted raw-evidence channel; never trust candidate in-job verdict.
- admitted channels (`sdlc/policy/live-verification` publication boundary) = private-repo CI artifacts | private authorized storage | run's public logs for workflow whose job token grants read scopes only, whose steps reference no secret/credential, and which only builds repo and runs its tests over synthetic fixtures.
- MUST establish those three facts from workflow definition at executed revision incl every called workflow, record them in `verification-findings`; no admitted channel -> BLOCKED; local probe credits only local behavior, never substitutes for CI evidence.
- MUST 1. confirm real surface at exact candidate SHA (established non-workflow CI: trusted default-branch workflow), no JS-eval bypass/internal endpoint shortcut/mock downgrade; rerun compromised flow honestly before verdict.
- MUST 2. prove every approved intent goal, perturbation and firing trigger from raw observables including persisted DB/file/ledger state where applicable; standalone smoke -> bootstrap/migration baseline contract plus static workflow review and explicit new-path dispatch boundary; dispatch-input bootstrap -> Run 2 goals plus explicit note of default-branch dispatch path unexercised until merge and static dispatch-interface review.
- MUST 3. classify candidate-caused/exposed change-surface defects as blocking, `Verdict: FAIL` with actionable records compatible with `sdlc/procedure/lifecycle/fix-review-findings`; separate pre-existing unrelated observations with sanitized repro for `deferrer` / `bug` intake.

### 6. Tear down, record findings and disposition
- MUST 1. local: end every spawned process group (declared container teardown) and managed temp holder per Layer 1; confirm slot/raw evidence removed, the processes the run started have ended and empty `git status --porcelain` in `<slug>/work`.
- MUST 2. enforce `sdlc/policy/live-verification` and `sdlc/policy/security-awareness` publication boundary; strip local absolute paths, raw boot/environment dumps, unredacted payloads/headers and sandbox credentials from all written artifacts and public CI uploads; findings identify authorized home of retained CI evidence.
- MUST 3. write sanitized publishable Tier 1/2 `verification-plan` and all-tier `verification-findings` via `instrukt todo artifacts write {slug} verification-plan '<content>'` and `instrukt todo artifacts write {slug} verification-findings '<content>'`. Findings bind exact SHA in text, list missing fills, fired triggers, evidence references/summaries, Driver honesty, blocking defects on FAIL and pre-existing observations.
- MUST 4. from clean `<slug>/work` at captured HEAD match report's `Verdict:` via `instrukt todo stamp {slug} --verification pass|fail|blocked|tier_0_skip`; one disposition binds HEAD and just-written findings version and releases attempt. On refusal restore named missing condition (clean tree, captured HEAD, report) and retry; if outside ownership report refusal to orchestrator to resolve attempt.
- MUST 5. report candidate SHA, recorded disposition and pre-existing observations to `todo-orchestrator`.
- report format =
```text
VERIFICATION COMPLETE: {slug}

Candidate SHA: <exact-head-sha>
Tier: <Tier 0 | Tier 1 | Tier 2>
Execution Host: <ci | local>
CI Runs Relied On:
- <none (local run) | one entry per CI run relied on for this verdict:>
  - Purpose: <trusted-dispatch | candidate-workflow-test | candidate-workflow-smoke | first-bootstrap-smoke>
    Run / Attempt: <ci-run-url (run_id, run_attempt)>
    Workflow Ref / SHA: <workflow ref and SHA that executed>
    Executed Subject SHA: <checked-out candidate SHA tested>
    Evidence: <authorized private-repo/private-storage reference, run's public-log reference where Step 5 admits it, or sanitized summary>
Oracle: <surface / isolation primitive>
Missing Extension Fills: <none | list>
Local Evidence Summary: <sanitized local run summary or N/A>
Driver Honesty: <verified | re-run details>

Blocking Defects:
- None
  (or one structured entry per blocking defect compatible with fix-review-findings:)
  1. [<Requirement-Violation | Critical | Important>] <short defect title>
     Contract: <approved intent criterion or firing Layer 2 trigger>
     Method: <live surface, oracle, and exact reproducible flow executed (defect-evidence)>
     Evidence: <sanitized observed vs expected failure evidence at exact candidate SHA>
     Closure: <required behavioral outcome within frozen scope>

Pre-existing Observations:
- None (or sanitized reproduction steps for deferrer/bug intake)

Verdict: PASS | FAIL | BLOCKED | TIER_0_SKIP
```

### Recovery
- MUST candidate-caused boot failure (migration/start crash/env wiring) -> teardown, structured sanitized blocking defect in findings, FAIL and record fail via Step 6.
- MUST canonical ref/history lookup failure, unverified/mismatched CI default branch, unpublished CI candidate, stale stack, publication lag on required fill, missing substrate fill/workflow, unavailable CI/host tooling or unprovisioned required external credential -> teardown, findings with exact blocker and honestly verified coverage, BLOCKED and record blocked via Step 6; never substitute mocks, pass or skip.
