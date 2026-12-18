---
source_sha256: 6e002dcee6a2feecdddb82fbe15728d36d5985522a515e629a076bcb98c6c316
model: gpt-6.2-sol
---
- goal = prepare candidate in `<slug>/work`, synchronize accepted upstream main when needed, push `origin/<slug>/work`, record `--finalize-ready` after current independent approval and live verification.
## Preconditions
- MUST have `instrukt todo artifacts read {slug} review-findings` with APPROVE; build-review stamp current for target/report; no child workspace attempt open.
- MUST independently review and live-verification reclassify any new commit from finalization (incl. merging accepted upstream main into retained worktree predating delivered verification stack) before `--finalize-ready`.
- MUST before Step 5 `--finalize-ready` have exact candidate HEAD current handoff-admitting verification disposition: `pass` | `tier_0_skip` | `hotfix_deferred` with tracked follow-up todo under `sdlc/policy/live-verification` Exceptions, bound to current `verification-findings` as ledger handoff gate in `instrukt todo show {slug}` reports.
- MUST real-occurrence `bug` (`sdlc/concept/defect-evidence`) have `instrukt todo artifacts read {slug} escape-assessment` recorded; exception emergency hotfix `hotfix_deferred` whose tracked follow-up delivers post-hotfix `escape-assessment`.
- MUST complete build/review sections if `quality-checklist` present; resolve deferrals and record processing.
## Steps
1. MUST read current approval/processed deferrals; work directly in `<slug>/work` on todo branch while no workspace attempt is open.
2. MUST fetch/merge accepted upstream main when needed, resolve conflicts preserving accepted upstream behavior and approved intent; run only checks warranted by affected use cases per testing policy; commit resolutions.
3. MUST publish `git push origin HEAD`; verify clean worktree head, local todo branch, published remote todo head match.
4. MUST if Step 2 produced a new commit obtain fresh independent exact-SHA `build-reviewer` `APPROVE` and live-verification disposition (Step 4b of `sdlc/procedure/lifecycle/overview`) at that HEAD before proceeding.
5. MUST confirm matching clean worktree/local branch/remote head identities, current independent `build_review` `APPROVE`, current exact-SHA handoff-admitting verification disposition (`pass` | `tier_0_skip` | `hotfix_deferred` under `sdlc/policy/live-verification` Exceptions), no open workspace attempt or unprocessed deferrals -> record `instrukt todo stamp {slug} --finalize-ready` (commits readiness and `workflow.finalized` together for exact project/todo/SHA), release claim via `instrukt todo update {slug} --unclaim`, finish thread cleanly per `sdlc/procedure/lifecycle/overview`.
- outputs = latest upstream main merged when needed and pushed to captured `origin/<slug>/work` branch; readiness bound to matching clean worktree/local branch/remote head handing exact candidate to standing integrator.
## Recovery
- MUST resolve sync conflicts or publication failures directly in `<slug>/work` before re-running review/verification and stamping readiness; dirty/conflicted work establishes neither completion nor readiness.
- MUST return changed intent/reviewed-contract defect to owning preparation/remediation step under `sdlc/procedure/lifecycle/overview`; publication/record-write failures remain explicit obligations.
- MUST readiness-only retry re-check matching candidate identities and stamp `--finalize-ready` once current independent review, verification, and approvals stand at HEAD.
