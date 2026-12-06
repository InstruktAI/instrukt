---
source_sha256: 58a12a94283916abd29116f522946c22020c01f75ea3a73b0588e1beb76904ee
model: gpt-6.2-sol
---
- goal = prepare candidate in bound finalizer worktree, report role completion to `todo-orchestrator`, record readiness after atomic completion and current independent approval; blockers report affected evidence and preserved location.
- MAY claim-holding `todo-orchestrator` stamp `--finalize-ready` directly without `finalizer` if no separate merge/sync needed.
## Preconditions
- MUST have `instrukt todo artifacts read {slug} review-findings` with APPROVE; admission bound build-review stamp current for target/report.
- MUST independently review and live-verification reclassify changes during finalization (incl. merging accepted upstream main into retained worktree predating delivered verification stack) after completion/release.
- MUST before Step 5 `--finalize-ready` have exact candidate HEAD current handoff-admitting verification disposition: `pass` | `tier_0_skip` | `hotfix_deferred` with tracked follow-up todo under `sdlc/policy/live-verification` Exceptions, bound to current `verification-findings` as ledger handoff gate in `instrukt todo show {slug}` reports.
- MUST real-occurrence `bug` (`sdlc/concept/defect-evidence`) have `instrukt todo artifacts read {slug} escape-assessment` recorded; exception emergency hotfix `hotfix_deferred` whose tracked follow-up delivers post-hotfix `escape-assessment`.
- MUST complete build/review sections if `quality-checklist` present; resolve deferrals and record processing.
## Steps
1. MUST read current approval/processed deferrals; work in bound shared todo worktree on todo branch.
2. MUST fetch/merge accepted upstream main, resolve conflicts preserving accepted upstream behavior and approved intent; run only checks warranted by affected use cases per testing policy; commit resolutions.
3. MUST publish `git push origin HEAD`; verify clean worktree head, local todo branch, published remote todo head match.
4. MUST record `instrukt todo stamp {slug} --role-complete` at exact head -> atomic attempt release; report completion and changed todo content/review evidence to parent; changed candidate independently reviewed and live-verification reclassified at current shared head after release (Step 4b of `sdlc/procedure/lifecycle/overview`).
5. MUST after parent confirms current independent approval, current exact-SHA handoff-admitting verification disposition (`pass` | `tier_0_skip` | `hotfix_deferred` under `sdlc/policy/live-verification` Exceptions), no outstanding workspace role -> recheck matching identities, record `instrukt todo stamp {slug} --finalize-ready` against retained binding; record-only write commits readiness and `workflow.finalized` together for exact project/todo/SHA; further workspace changes require new attempt.
- MUST report candidate SHA, synchronization/publication outcomes, completion stamp, readiness evidence to orchestrator; mismatch/blocker retains cause and preserved shared-work location.
- outputs = latest upstream main merged and pushed to captured `origin/<slug>/work` branch; readiness bound to matching clean worktree/local branch/remote head; completion/readiness reported to `todo-orchestrator`, exact candidate handoff to standing integrator.
## Recovery
- MUST resolve sync within outstanding attempt; report blocker to parent with reason, native status, shared head/workspace evidence; dirty/conflicted work remains outstanding for in-place recovery.
- MAY failed release under todo-attempt contract with native stop evidence and clean tree; successor continues same worktree/current head; failure establishes neither completion nor readiness.
- MUST return changed intent/reviewed-contract defect via orchestrator kickback; publication/record-write failures remain explicit obligations.
- MUST readiness-only retry use retained successful binding after current review/release; further workspace changes require new assignment.
