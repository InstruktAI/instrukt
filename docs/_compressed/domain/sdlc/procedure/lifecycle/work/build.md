---
source_sha256: 41b7c485cff9bb994829146bd0da9718fa1219219ba781123fb1a8516ed8b32a
model: gpt-6.3-astra
---
- builder = deliver approved intent via `implementation-plan` tasks | fast track directly from `input` and `diagnosis`; review-ready changes; candidate verification belongs to integration.
- preconditions = readable `input` all kinds; features approved `prd` derives requirements; settled bug `diagnosis` sharpens symptom never replaces intent; when planning dispatched `instrukt todo artifacts read {slug} implementation-plan` readable; fast track bounded bugs/small localized changes no plan required; scope implementable in one build phase.
- MUST read `architecture` when present/not skipped; delivery reasoning, consult pending domain/design snippets in `<slug>/work`.
- MUST record builder gates under `## Build Gates (Builder)` in `quality-checklist` when present; fast track needs neither checklist nor separate `setup` child.
## Steps
- MUST first read applicable sdlc principles per `sdlc` domain rendering; discover artifacts per `sdlc/policy/preparation-artifact-quality` via `instrukt todo artifacts list {slug}`; read `log` when present and every relevant artifact.
- MUST apply `sdlc/policy/testing` and project testing ruling to all test instructions; author/change tests only when permitted; integration owns suite execution, hooks/CI own checks; no applicable tests -> `N/A` with governing contract.
- MUST confirm ≥20 GiB free disk before building binaries or containers. Below floor before or during build -> follow reclamation and stop conditions in `general/policy/shared-machine-resources`.
- remediation round = brief names `review-findings`, `verification-findings` or integrate kickback failure -> adjudicate/remediate per `sdlc/procedure/lifecycle/fix-review-findings` instead of task steps; release via `instrukt todo stamp {slug} --build-complete` incl. evidence-only rejection.
- 1. MUST read `input` intent/scope, feature `prd`, bug `diagnosis` when present; derived artifacts never widen intent.
- 2. MUST read `architecture` when present/not skipped and pending domain/design snippets in `<slug>/work` for context/invariants; prepared success criteria = verification contract.
- 3. MUST read plan if present via `instrukt todo artifacts read {slug} implementation-plan`, identify tasks not yet committed; fast track derive minimal bounded implementation from `input` + settled `diagnosis`, stop/escalate to `todo-orchestrator` if blast radius exceeds small localized change.
- 4. MUST follow scenario delta of prepared artifacts/feature specs; fast track without spec delta bind/update tests for `input` per `sdlc/policy/testing`: added -> spec-mirrored test fails -> implement -> passes; changed -> update bound test to new contract fails -> code -> passes; removed -> delete bound test then exclusively covered code; NEVER invent scenarios.
- 5. MUST execute sequentially; before editing resolve todo root `git rev-parse --show-toplevel`; resolve each target from root+repo-relative path, use relative where supported else construct absolute from fresh root; never reuse paths from project/other worktrees; after every edit verify target `git -C <worktree-root> diff -- <relative-path>`.
- MUST follow step 4 build mode; one commit per task = completion record; plan prepare-owned, not writable by work phase; keep commit-based flow in current worktree.
- MUST resolve intent before fixing test/check vs code disagreement; identify leading side for objective, fix stale side.
- MUST select owner and observable test boundary per `sdlc/policy/testing`, language and project, never logger assertions, log-level checks, config/model shape, private-helper calls, constructor/DI wiring captures or mock-call echoes; reinterpret such plan tasks to nearest behavior, if none surface plan defect not fake coverage.
- MUST read every project verification snapshot diff; if matches stated intent use documented project snapshot-update option and commit snapshots with task; read project test docs, no instrukt update flag; if mismatch fix code not snapshot (`sdlc/procedure/snapshot-testing`).
- 6. MUST build tasks only, handle exactly reachable conditions of changed behavior (`sdlc/concept/defect-evidence`), show what reaches each; when party without asset reach can drive input, implement all controls required by `sdlc/policy/security-awareness` incl. defense in depth.
- MUST record outside-task matters in `deferrals` per `sdlc/procedure/lifecycle/work/deferrals` and continue: out-of-scope task as deferred task; outside observation as observation (what, where, how noticed).
- 7. MUST stop/report blocker when plan asks free-text classifier/scorer/judge/evaluator/auto-fixer or test/replay/score document/prompt/skill; `general/principle/intelligence-boundaries` outranks plan, plan must change; never substitute code for agent judgment; detection = hardcoded vocabulary (`_ACK_*`, `_KEYWORDS`, `_HINTS`), regex/word-count semantic thresholds, `is_meaningful` / `should_emit` / `is_actionable` on natural language, artifact auto-fixers for rubrics; defining test = unnecessary if briefing were right?
- 8. MUST own implementation within frozen intent, plan tasks, quality gates; file placement/helper names/decomposition anticipated not bound (`sdlc/policy/preparation-artifact-quality`); record departure+reason in todo `log` for reviewer; kick back to `todo-orchestrator` when code reality invalidates contract/reviewed decision, not mere prose difference; NEVER revise plan to match build.
- material discovered decision = alternatives change scope/ownership/contract/risk -> kickback; `log` records evidence/reason never authorizes.
- MUST first remove/undo own earlier cause of problem, never add mechanism accommodating own introduced state/premise/branch; technical uncertainty to reviewer via evidence | orchestrator via kickback; asking human outside lane = defect (`general/policy/human-contract`).
- 9. MUST planned preparatory deepening as separate commit before behavior, never fold in; unassessed structural debt same (`sdlc/policy/definition-of-done`): behavior-preserving, owner-local, contract-preserving, one coherent commit, within cost cap -> own commit + build report; else `deferrals` ratchet candidate naming failed condition; never leave change path worse.
## Test-quality self-review
- MUST apply every `TQ-*` predicate before completion, one line per ID under `Build Gates (Builder)` in checklist or summary in build report; concrete evidence if triggered | reasoned `N/A`; name production mutation each behavioral/smoke test kills; green suite only execution evidence.
## Pre-completion checklist
- 1. MUST deliver every plan task by commit or explicitly defer in `deferrals`; without plan deliver complete `input` intent.
- 2. MUST confirm added/changed bound tests fail before and pass after implementation per project contract (`sdlc/policy/testing`); record integration evidence, no full-suite gate.
- 3. MUST where test authorship permitted bind all in-scope added/changed scenarios, delete removed scenarios' tests.
- 4. MUST no weakened/deleted spec-bound assertions or orphan bindings in scope; `instrukt specs coverage --check` on demand.
- 5. MUST evidence or reasoned `N/A` for every `TQ-*` in checklist or fast-track report.
- 6. MUST record applicable quality obligations; hooks/CI own checks.
- 7. MUST browser-automation smoke changed browser frontend/web UI path when live app/browser local | emergency hotfix defers downstream `verifier` per `sdlc/policy/live-verification`; record path/result in checklist or fast-track report; when `execution_host: ci` and downstream `verifier` (`sdlc/procedure/lifecycle/work/verify`) covers build, note explicitly not nested container/browser workarounds.
- MUST verify other user-facing changes observable (CLI/TUI/interactive); record checks and observed results in checklist or fast-track report; if impossible record gap explicitly there.
- 8. MUST clean worktree `git status`; commit all remaining files, all belong to task.
- 9. MUST verify commits `git log --oneline -10`.
- 10. MUST stamp `instrukt todo stamp {slug} --build-complete`.
- outputs = implemented code, per-task commits, optional `deferrals` (task/ratchet/observation).
## Report format
- MUST report BUILD COMPLETE: {slug}; Tasks completed: {count}; Commits made: {count}; Tests: <bindings and integration-verification obligations, or N/A with governing contract>; Project checks: <existing evidence or pending candidate verification>; Ready for review.
## Recovery
- MUST analyze task error and retry; stuck after two attempts -> stop/report blocker.
- MUST recover orchestrator-surfaced failures: upstream merge conflict within outstanding shared todo attempt, fetch accepted upstream, preserve behavior/reapply approved intent, run affected use-case checks, commit resolution/re-stamp; successor after confirmed failed release continues same tree head, original build base preserved.
- MUST recover failed project checks, dirty tree, missing stamp, stale branch publication in worktree and record result; orchestrator never edits code/tests; integration owns candidate verification.
- MUST if sync impossible report reason, current shared head, native status and preserved work to parent; dirty/conflicted work outstanding for in-place recovery; stopped child + clean tree allow record-only failed release before shared successor; completion stamp means completed build.
- MUST report explicitly when facts/procedure insufficient -- brief defect, correct outcome.
