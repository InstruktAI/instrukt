---
eval: true
description: 'Synchronize the candidate branch with accepted upstream main when needed, publish origin/<slug>/work, and record finalize readiness after current independent review and live verification.'
visibility: local
---

# Finalize — Procedure

## Required reads

## Goal

Prepare the candidate in `<slug>/work`, synchronize with accepted upstream
main when needed, push `origin/<slug>/work`, and record finalize readiness
after current independent approval and live verification.

## Preconditions

- `instrukt todo artifacts read {slug} review-findings` exists with APPROVE.
- At admission, the bound build-review stamp is current for the target and report.
  Changes made during finalization (including merging accepted upstream main
  for a retained worktree that predates a delivered verification stack) must be
  independently reviewed and live-verification reclassified on the resulting
  HEAD before recording `--finalize-ready`.
- Before recording `--finalize-ready` (Step 5), the exact candidate HEAD
  carries a current verification disposition that admits handoff — `pass`,
  `tier_0_skip`, or `hotfix_deferred` with its tracked follow-up todo under
  `sdlc/policy/live-verification` Exceptions — bound to the current
  `verification-findings`, as the ledger's handoff gate in
  `instrukt todo show {slug}` reports; and for a real-occurrence `bug`
  (`sdlc/concept/defect-evidence`)
  `instrukt todo artifacts read {slug} escape-assessment` is recorded — except
  an emergency hotfix carrying a `hotfix_deferred` disposition, whose tracked
  follow-up todo delivers post-hotfix `escape-assessment`.
- When `quality-checklist` is present, its build and review sections are complete.
- Deferrals are resolved and their processing is recorded.
- No child workspace attempt is open on `<slug>/work`.

## Steps

### Prepare and hand off the candidate

1. Read the current approval and processed deferrals. Work directly in
   `<slug>/work` on the todo branch while no workspace attempt is open.
2. Fetch and merge accepted upstream main when synchronization is needed.
   Resolve conflicts preserving both accepted upstream behavior and the
   approved intent. Run only checks warranted by affected use cases under the
   testing policy and commit resolutions.
3. Publish with `git push origin HEAD`. Verify the clean worktree head,
   local todo branch and published remote todo head match.
4. If Step 2 produced a new commit, obtain a fresh independent exact-SHA
   `build-reviewer` `APPROVE` and live-verification disposition (Step 4b of
   `sdlc/procedure/lifecycle/overview`) at that exact HEAD before proceeding.
5. Confirm matching clean worktree, local branch, and remote HEAD identities,
   current independent `build_review` `APPROVE`, a current exact-SHA
   handoff-admitting verification disposition (`pass`, `tier_0_skip`, or
   `hotfix_deferred` under `sdlc/policy/live-verification` Exceptions), and no
   open workspace attempt or unprocessed deferrals, then record
   `instrukt todo stamp {slug} --finalize-ready`. This record-only write
   commits readiness and `workflow.finalized` together for the exact
   project/todo/SHA. Release the claim via `instrukt todo update {slug} --unclaim`
   and finish the thread cleanly per `sdlc/procedure/lifecycle/overview`.

## Outputs

- Branch synchronized with latest upstream main when needed and pushed to the
  captured `origin/<slug>/work` branch.
- Readiness bound to the matching clean worktree, local branch and remote head,
  handing the exact candidate off to the standing integrator.

## Recovery

- Resolve synchronization conflicts or publication failures directly in
  `<slug>/work` before re-running review/verification and stamping readiness.
  Dirty or conflicted work establishes neither completion nor readiness.
- If a merge or publication blocker reveals changed intent or a
  reviewed-contract defect, return to the owning preparation or remediation step
  under `sdlc/procedure/lifecycle/overview`; publication and record-write
  failures remain explicit obligations.
- A readiness-only retry re-checks matching candidate identities and stamps
  `--finalize-ready` once current independent review, verification, and
  approvals stand at HEAD.
