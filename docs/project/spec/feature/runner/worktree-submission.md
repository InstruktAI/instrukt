---
description: Neutral submission of a clean, non-canonical ad-hoc worktree head via `instrukt repo submit` — verifying Git and worktree-ownership facts, recording a durable submission fact in runner state, and emitting `runner.worktree_submitted` without CLI workflow policing.
delivered_by:
  - ad-hoc-worktree-submission
---
# Worktree Submission — Spec

## What it is

Worktree submission hands a committed ad-hoc worktree head to the standing
integrator without manual messaging or thread-id lookup (`general/policy/commits`).
When a developer or an agent acting in a clean, non-canonical linked worktree
runs `instrukt repo submit`, the runner verifies only Git facts and
worktree-ownership boundaries for that worktree, records a durable submission
fact for it, and emits `runner.worktree_submitted` on the runner's durable
event bus (`project/instrukt/spec/feature/runner/event-transport`). Admission,
review coverage, CI verification, and promotion stay with the standing
integrator and the integration gate (`general/principle/trust-and-guardrails`,
`project/instrukt/spec/feature/workflow/integration-gate`).

## Canonical fields

### Command and capability mapping

`instrukt repo submit` sits under `instrukt repo`, beside `commit` and
`reclaim`. It takes no location argument and reads the worktree the caller
stands in.

It maps to the `code-commit` action on the caller's current worktree
(`project/instrukt/spec/feature/configuration/roles-and-capabilities`).

### Worktree and Git-fact verification

Before recording or emitting anything, `instrukt repo submit` verifies only Git
facts and worktree ownership from the caller's worktree:

| Fact | Required condition | Refusal |
| --- | --- | --- |
| Registered project | The worktree is a linked worktree of a registered project checkout on this computer. | Refused; names the missing registered project context. |
| Worktree placement | A linked worktree, not the repository's primary checkout. | Refused; names the primary checkout restriction (`general/policy/commits`). |
| Ownership boundary | Not a todo's recorded workspace when `todos` is enabled on the project (`project/instrukt/spec/domain/workflow`, `project/instrukt/spec/feature/work/todos`). | Refused; names the todo ownership boundary and directs todo work through the todo lifecycle (`general/principle/trust-and-guardrails`). |
| Branch | Attached to a branch that is not the repository's canonical default branch. | Refused for the canonical branch or detached `HEAD`; names the branch requirement (`general/policy/commits`). |
| Cleanliness | No staged, unstaged, or untracked changes in the working tree. | Refused; names the dirty working tree and the door of committing or clearing uncommitted changes. |
| Head | The exact commit SHA at `HEAD`. | Refused if `HEAD` cannot be resolved as a commit. |

A refused invocation records no submission fact and emits no event.

### Submission aggregate and lifecycle

The runner owns the durable worktree-submission aggregate and its complete
lifecycle on this computer (`sdlc/policy/domain-ownership`,
`sdlc/policy/state-storage`). Each active submission records:

| Field | Source |
| --- | --- |
| `project` | The registered project's slug. |
| `branch` | The worktree's checked-out branch name. |
| `head` | The exact commit SHA at `HEAD`. |
| `worktree` | The worktree's path on this computer. |
| `session` | The calling session when the selected runtime resolves one; absent without guessing when unresolved (`project/instrukt/spec/domain/configuration`). |

Lifecycle transitions:

- **Creation and supersession:** An admitted `instrukt repo submit` creates an
  active submission for that worktree. Submitting again from a worktree that
  already has an active submission supersedes the prior submission with the new
  `(project, branch, head, worktree, session)` fact so only the latest
  submission governs reclamation for that worktree.
- **Query:** Runner worktree reclamation reads active submissions per project
  (`project/instrukt/spec/feature/runner/worktree-reclamation`).
- **Retirement:** Runner worktree reclamation retires an active submission once
  remote canonical main contains its submitted `head` and either (a) the
  submitted worktree and local branch are mechanically removed (or already
  absent), or (b) the worktree has moved to newer commits, switched to another
  branch, or become detached, or the submitted branch holds commits beyond the
  submitted `head` (retiring the merged submission while leaving the remaining
  worktree and branch untouched).

### Event emission and neutrality

An admitted invocation appends one `runner.worktree_submitted` event carrying
the submission facts to the runner's durable event log
(`project/instrukt/spec/feature/runner/event-envelope`,
`project/instrukt/spec/feature/runner/event-transport`). When `modules.events`
is disabled on the project, the durable submission fact and local event log
entry are still recorded while transport and standing-agent activation wait on
`modules.events` enablement
(`project/instrukt/spec/feature/runner/event-activation`).

`instrukt repo submit` performs no workflow policing and no merge-readiness
gating (`general/principle/trust-and-guardrails`). It checks no review verdict,
no review exemption, no CI status, no pull-request state, and no owner
approval.

## Use cases

### UC-WS1: Submit an ad-hoc worktree head for integration

```gherkin
Given a developer's agent has committed work on a non-canonical branch in a clean linked ad-hoc worktree of a registered project
When the agent submits the worktree for integration
Then a durable submission is recorded for that project, branch, exact head commit, worktree and session
And the submission is published for integration without gating on review verdicts or checks
But when the caller stands in the primary checkout, in a todo's recorded worktree, on the canonical branch, on a detached head, or in a dirty worktree
Then the submission is refused and nothing is recorded or emitted
```

## Known caveats

- Submitting records the exact `HEAD` commit present at invocation time. Later
  commits made in the same worktree are not part of that submission until
  submitted again (which supersedes the prior submission for that worktree).
- When `modules.events` is disabled on a project, `instrukt repo submit` still
  records the submission fact locally and appends the event to the local log,
  but standing-agent delivery waits until `modules.events` is enabled.

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/domain/repository](../../domain/repository.md)
- [project/instrukt/spec/feature/repository/attributed-commit](../repository/attributed-commit.md)
- [project/instrukt/spec/feature/runner/worktree-reclamation](worktree-reclamation.md)
- [project/instrukt/spec/feature/configuration/roles-and-capabilities](../configuration/roles-and-capabilities.md)
- [project/instrukt/spec/feature/runner/event-envelope](event-envelope.md)
- [project/instrukt/spec/feature/runner/event-transport](event-transport.md)
- [general/policy/commits](../../../../general/policy/commits.md)
- [general/principle/trust-and-guardrails](../../../../general/principle/trust-and-guardrails.md)
