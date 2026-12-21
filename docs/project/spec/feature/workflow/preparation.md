---
description: Current PRD and task-plan evidence, human approval gates, and workspace placement.
---
# Preparation — Spec

## Required reads

- [project/instrukt/spec/feature/workflow/artifact-currency](artifact-currency.md)

## What it is

The work record keeps versioned preparation artifacts, review verdicts and
approval stamps. The ledger shows current digests, review currency and the
status of the human approval gates.

## Canonical fields

### Approval gates (Invariant 3)

<!-- planned-change:enforce-prd-review-approval-gate -->
- For a feature or any todo with a PRD, `--build-started` and
  `--finalize-ready` require a human approval of the current PRD.
<!-- change:enforce-prd-review-approval-gate -->
- For a feature or any todo with a PRD, PRD approval requires both a current
  independent approving `prd_review` verdict (bound to the current `prd` and
  `prd-review-findings` versions in strict sequence order, uninvalidated, and
  recorded by an agent session distinct from the claimant, drivers, retained
  `prd` writers, and sessions that moved the workspace head) and a current
  human approval of that PRD version recorded after the review verdict. Every
  PRD approval write (`--by human`, `--carry-from`, `--github-comment`),
  `--build-started`, `--finalize-ready`, the ledger's `prd_approval` gate, and
  pending finalize-handoff standing enforce this joint requirement; human-wait
  signaling (`waiting_for_human_approval`, board `Needs you`, and GitHub issue
  `**Awaiting approval:** prd`) activates only once that current independent
  approving `prd_review` verdict stands and human approval is still
  outstanding.
<!-- /planned-change:enforce-prd-review-approval-gate -->
- For a repository todo classified irreversible while the project's effective
  `workflow.irreversible_sign_off` setting is on, `--build-started` and
  `--finalize-ready` require a human irreversibility sign-off bound to the
  todo's current preparation digest
  (`project/instrukt/spec/feature/workflow/irreversible-work-sign-off`). The
  todo enters `waiting_for_human_approval` for this gate once it reaches a
  blocked boundary: a continuing-owner repository todo with a current internal
  `irreversibility_wait` stamp recorded on its build-entry attempt
  (`project/instrukt/spec/feature/work/stamps`), or a todo already in active
  build. Unstarted and mid-preparation todos — including `change` or `bug`
  todos classified during intake or diagnosis before build entry — do not wait
  prematurely.
- Human approval stays current for the approved task-plan version through
  dependency waits, settlement, upgrade and subsequent runs. Dispatch and
  firing start both require that approval. A new plan version needs fresh
  authorization. Approval alone never selects a conversation or an instant.
- Only a human approval stamp satisfies these gates, bound to the current
  target digest; nothing configures another approver. A peer approval stamp
  recorded earlier stays in the record as history and satisfies no gate.

### Carry and attribution

`--carry-from <stamp-id>` applies to PRD and task-plan approvals only,
requires a standing preparation approval verdict with matching current
artifact and findings digests, and is refused during a GitHub-mention turn
(`project/instrukt/spec/feature/work/approvals`). It retains the original
approver and approval source; an irreversibility sign-off is never carried.
GitHub comment gate approvals and change requests are recorded by
`todo-owner` through `instrukt todo stamp --github-comment` under
`work`'s owner-only admission rules; a project owner's one-click
`needs-sign-off` label removal on a waiting todo's issue is admitted directly
by `work`'s reflection pass (`project/instrukt/spec/feature/work/github-record`).

### Single workspace

Repository todos record a single `<slug>/work` branch and worktree. Placement
uses the published todo branch when present or the published default branch
for a new workspace. Task child assignments carry no Git placement.

## Use cases

### UC-PR2: Record a decision for a human approval gate

```gherkin
Given a todo's current artifact requires human approval
When a human approval of the current digest is recorded
Then the ledger marks the corresponding gate approved
And the record retains that decision's attribution
```

### UC-PR3: Release an attempt without changing repository files

```gherkin
Given a todo has a bound workspace attempt
When its session records role completion from the unchanged clean head
Then the completion stamp and attempt release commit together
```

### UC-PR4: Gate feature implementation on human PRD approval

<!-- planned-change:enforce-prd-review-approval-gate -->
```gherkin
Given a feature has a current PRD without a human approval
When a caller records build start against the current plan
Then the write is refused
When a human approval of the PRD is recorded for the current digest
Then the PRD gate admits the build-start stamp
```
<!-- change:enforce-prd-review-approval-gate -->
```gherkin
Given a feature or todo carrying a PRD lacks a current independent approving prd_review verdict or subsequent human approval
When a caller records build start or finalize readiness
Then the write is refused
When an independent reviewer approves the current PRD and findings and a human approval is then recorded for that PRD
Then the PRD gate admits the build-start stamp
```
<!-- /planned-change:enforce-prd-review-approval-gate -->

## See Also

- [general/policy/human-contract](../../../../domain/general/policy/human-contract.md)
- [project/instrukt/spec/domain/workflow](../../domain/workflow.md)
