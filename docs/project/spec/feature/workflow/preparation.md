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

<!-- planned-change:hitl-irreversibility-gate -->
- For a feature or any todo with a PRD, `--build-started` and
  `--finalize-ready` require a human approval of the current PRD.
- Task-run dispatch and `--task-firing-started` require a human approval of
  the current task plan.
- Only a human approval stamp satisfies either gate, bound to the current
  target digest; nothing configures another approver. A peer approval stamp
  recorded earlier stays in the record as history and satisfies neither gate.
<!-- change:hitl-irreversibility-gate -->
- For a feature or any todo with a PRD, `--build-started` and
  `--finalize-ready` require a human approval of the current PRD.
- For a repository todo classified irreversible while the project's effective
  `workflow.irreversible_sign_off` setting is on, `--build-started` and
  `--finalize-ready` require a human irreversibility sign-off bound to the
  todo's current preparation digest
  (`project/instrukt/spec/feature/workflow/irreversible-work-sign-off`). The
  todo enters `waiting_for_human_approval` for this gate once it reaches a
  blocked boundary: planned work with an approved `implementation-plan` and
  satisfied PRD approval, a plan-less fast-tracked `change` or `bug` with a
  current internal `irreversibility_wait` stamp recorded on its build-entry
  attempt (`project/instrukt/spec/feature/work/stamps`), or a todo already in
  active build. Unstarted and mid-preparation todos — including `change` or
  `bug` todos classified during intake or diagnosis before planning — do not
  wait prematurely.
- Task-run dispatch and `--task-firing-started` require a human approval of
  the current task plan.
- Only a human approval stamp satisfies these gates, bound to the current
  target digest; nothing configures another approver. A peer approval stamp
  recorded earlier stays in the record as history and satisfies no gate.
<!-- /planned-change:hitl-irreversibility-gate -->

### Carry and attribution

<!-- planned-change:hitl-irreversibility-gate -->
`--carry-from <stamp-id>` requires a standing preparation approval verdict
with matching current artifact and findings digests, and is refused during a
GitHub-mention turn (`project/instrukt/spec/feature/work/approvals`). It
retains the original approver and approval source. GitHub gate approvals and
change requests are recorded by `todo-orchestrator` through
`instrukt todo stamp --github-comment` under `work`'s owner-only admission
rules rather than by the runner's reflection pass.
<!-- change:hitl-irreversibility-gate -->
`--carry-from <stamp-id>` applies to PRD and task-plan approvals only,
requires a standing preparation approval verdict with matching current
artifact and findings digests, and is refused during a GitHub-mention turn
(`project/instrukt/spec/feature/work/approvals`). It retains the original
approver and approval source; an irreversibility sign-off is never carried.
GitHub comment gate approvals and change requests are recorded by
`todo-orchestrator` through `instrukt todo stamp --github-comment` under
`work`'s owner-only admission rules; a project owner's one-click
`needs-sign-off` label removal on a waiting todo's issue is admitted directly
by `work`'s reflection pass (`project/instrukt/spec/feature/work/github-record`).
<!-- /planned-change:hitl-irreversibility-gate -->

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

```gherkin
Given a feature has a current PRD without a human approval
When a caller records build start against the current plan
Then the write is refused
When a human approval of the PRD is recorded for the current digest
Then the PRD gate admits the build-start stamp
```

## See Also

- [general/policy/human-contract](../../../../general/policy/human-contract.md)
- [project/instrukt/spec/domain/workflow](../../domain/workflow.md)
