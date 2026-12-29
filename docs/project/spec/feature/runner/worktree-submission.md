---
description: Neutral submission of a clean, non-canonical ad-hoc worktree head via `instrukt repo submit` — verifying Git and worktree-ownership facts, recording a durable submission fact in runner state, and emitting `runner.worktree_submitted` without CLI workflow policing.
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

A refused invocation records no submission fact and emits no event. Company
home repositories (repositories whose project layer declares
`company_repository: true`) submit knowledge proposals through pull-request
review (`project/instrukt/spec/domain/company`), not ad-hoc worktree
submission; this exclusion reads the repository's `company_repository: true`
setting rather than the `~/.instrukt/companies/` path prefix or the caller's
session binding, so ordinary registered projects under `<company>/projects/<name>/`
submit ad-hoc worktrees normally (`project/instrukt/policy/standing-agent-freedom`).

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
  remote canonical main contains its submitted `head` under the post-merge
  cleanup and retirement rules of
  `project/instrukt/spec/feature/runner/worktree-reclamation`.

### Event emission and neutrality

An admitted invocation appends one `runner.worktree_submitted` event carrying
the submission facts to the runner's durable event log
(`project/instrukt/spec/feature/runner/event-envelope`,
`project/instrukt/spec/feature/runner/event-transport`). On a runner-enabled
host (`runner.runtime` configured), `runner.worktree_submitted` activates
subscribed standing agents automatically without a separate events opt-in; on a
plain non-runner CLI machine without `runner.runtime` configured, the durable
submission fact and local event log entry are still recorded while subscriptions
remain inert (`project/instrukt/spec/feature/runner/event-activation`).

`instrukt repo submit` performs no workflow policing and no merge-readiness
gating (`general/principle/trust-and-guardrails`). It checks no review verdict,
no review exemption, no CI status, no pull-request state, and no owner
approval.

<!-- planned:work-from-any-computer -->

### From a build computer

On a build computer that is not the project's home computer
(`project/instrukt/spec/feature/runner/build-computers`) the
worktree and Git facts are verified where the worktree is. The commits go to
the home computer, which records the submission as one for its integrator. The
submission succeeds only once the home computer holds both; when it cannot be
reached nothing is submitted. Review evidence of commits made there is kept and
read on the home computer under the rules it has for its own. The build
computer keeps the worktree as one that waits for its merge, and releases it
there under `project/instrukt/spec/feature/runner/worktree-reclamation`.

<!-- /planned:work-from-any-computer -->

## Use cases

### UC-WS1: Submit an ad-hoc worktree head for integration

```gherkin
Given a developer's agent has committed work on a non-canonical branch in a clean linked ad-hoc worktree of a registered project
When the agent submits the worktree for integration
Then a durable submission is recorded for that project, branch, exact head commit, worktree and session
And the submission is published for integration without gating on review verdicts or checks
```

### UC-WS2: Supersede an active ad-hoc worktree submission with a newer commit

```gherkin
Given a developer's ad-hoc worktree already has an active submission for an earlier commit
And the developer commits a newer change on that branch outside any agent session
When the developer submits the worktree again
Then the prior active submission for that worktree is replaced with the newer commit and no guessed session
And a fresh submission notice is published for integration
```

### UC-WS3: Refuse ad-hoc submission from an ineligible checkout state

```gherkin
Scenario Outline: Refuse ad-hoc submission when checkout preconditions are not met
  Given a developer's checkout fails ad-hoc submission eligibility because it is <ineligible_state>
  When the developer submits that checkout for integration
  Then the submission is refused naming the cause and remedy
  And no submission is recorded or published

  Examples:
    | ineligible_state              |
    | a dirty working tree          |
    | the primary checkout          |
    | on the canonical branch       |
    | on a detached head            |
    | in an unregistered repository |
```

### UC-WS4: Keep todo-owned worktrees on the todo lifecycle

```gherkin
Given a developer's registered project has work tracking enabled
And a clean linked worktree on a non-canonical branch is recorded as a todo's workspace
When a developer's agent attempts to submit that worktree as an ad-hoc worktree
Then the submission is refused naming the todo ownership boundary
And no submission is recorded or published
```

<!-- planned:work-from-any-computer -->

### UC-WS6: Hand in a small change and close the computer

```gherkin
Given a developer's agent on a build computer has a reviewed change in a clean ad-hoc worktree there
When the agent submits the worktree for integration
Then the change is submitted for integration on the home computer, with its review
And it can be delivered while the build computer is closed
```

<!-- /planned:work-from-any-computer -->

## Known caveats

- Submitting records the exact `HEAD` commit present at invocation time. Later
  commits made in the same worktree are not part of that submission until
  submitted again.

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/domain/repository](../../domain/repository.md)
- [project/instrukt/spec/feature/repository/attributed-commit](../repository/attributed-commit.md)
- [project/instrukt/spec/feature/runner/worktree-reclamation](worktree-reclamation.md)
- [project/instrukt/spec/feature/configuration/roles-and-capabilities](../configuration/roles-and-capabilities.md)
- [project/instrukt/spec/feature/runner/event-envelope](event-envelope.md)
- [project/instrukt/spec/feature/runner/event-transport](event-transport.md)
- [general/policy/commits](../../../../domain/general/policy/commits.md)
- [general/principle/trust-and-guardrails](../../../../domain/general/principle/trust-and-guardrails.md)
