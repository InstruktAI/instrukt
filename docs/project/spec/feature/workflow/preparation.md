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

- For a feature or any todo with a PRD, `--build-started` and
  `--finalize-ready` require a human approval of the current PRD.
- Task-run dispatch and `--task-firing-started` require a human approval of
  the current task plan.
- Only a human approval stamp satisfies either gate, bound to the current
  target digest; nothing configures another approver. A peer approval stamp
  recorded earlier stays in the record as history and satisfies neither gate.

<!-- planned-change:github-mention-todo-agent -->
### Carry and attribution

`--carry-from <stamp-id>` requires a standing preparation approval verdict
with matching current artifact and findings digests. It retains the original
approver and approval source.
<!-- change:github-mention-todo-agent -->
### Carry and attribution

`--carry-from <stamp-id>` requires a standing preparation approval verdict
with matching current artifact and findings digests, and is refused during a
GitHub-mention turn (`project/instrukt/spec/feature/work/approvals`). It
retains the original approver and approval source. GitHub gate approvals and
change requests are recorded by `todo-orchestrator` through
`instrukt todo stamp --github-comment` under `work`'s owner-only admission
rules rather than by the runner's reflection pass.
<!-- /planned-change:github-mention-todo-agent -->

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
