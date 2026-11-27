---
description: Neutral submission of a clean, non-canonical worktree head via `instrukt repo submit` — verifying Git worktree facts, recording a durable submission fact, and emitting `repo.submitted` without CLI workflow policing.
delivered_by:
  - ad-hoc-worktree-submission
---
# Worktree Submission — Spec

## What it is

Worktree submission hands a committed ad-hoc worktree head to the standing
integrator without manual messaging or thread-id lookup (`general/policy/commits`).
When a developer or an agent acting in a clean, non-canonical linked worktree
runs `instrukt repo submit`, instrukt verifies only Git facts of that worktree,
records a durable submission fact for it, and emits `repo.submitted` on the
runner's durable event bus. Admission, review coverage, CI verification, and
promotion stay with the standing integrator and the integration gate
(`general/principle/trust-and-guardrails`,
`project/instrukt/spec/feature/workflow/integration-gate`).

## Canonical fields

### Command and capability mapping

`instrukt repo submit` sits under `instrukt repo`, beside `commit` and
`reclaim`. It takes no location argument and reads the worktree the caller
stands in.

It maps to the `code-commit` action under
`project/instrukt/spec/feature/configuration/roles-and-capabilities`. Authoring
and operator sessions discover it through `instrukt --help`; `focused` roles
without `code-commit`, such as reviewers, do not see it in help and are refused
if they invoke it.

### Git-fact verification

Before recording or emitting anything, `instrukt repo submit` verifies only Git
and project facts from the caller's worktree:

| Fact | Required condition | Refusal |
| --- | --- | --- |
| Project | The worktree belongs to an adopted project on this computer. | Refused; names the missing project context. |
| Worktree placement | A linked worktree, not the repository's primary checkout. | Refused; names the primary checkout restriction (`general/policy/commits`). |
| Branch | Attached to a branch that is not the repository's canonical default branch. | Refused for the canonical branch or detached `HEAD`; names the branch requirement (`general/policy/commits`). |
| Cleanliness | No staged, unstaged, or untracked changes in the working tree. | Refused; names the dirty working tree and the door of committing or clearing uncommitted changes. |
| Head | The exact commit SHA at `HEAD`. | Refused if `HEAD` cannot be resolved as a commit. |

A refused invocation records no submission fact and emits no event.

### Submission fact and event

An admitted invocation captures and records one durable submission fact for the
caller's worktree:

| Field | Source |
| --- | --- |
| `project` | The adopted project's slug. |
| `branch` | The worktree's checked-out branch name. |
| `head` | The exact commit SHA at `HEAD`. |
| `worktree` | The worktree's path on this computer. |
| `session` | The calling session when the selected runtime resolves one; absent without guessing when unresolved (`project/instrukt/spec/domain/configuration`). |

The same invocation emits one `repo.submitted` event carrying those facts on
the runner's durable event bus (`project/instrukt/spec/feature/runner/event-envelope`).
The runner consumes the durable submission fact for mechanical reclamation
(`project/instrukt/spec/feature/runner/worktree-reclamation`), and the standing
integrator subscribes to `repo.submitted` to compose and verify the exact head
(`sdlc/procedure/lifecycle/integrate`).

### Neutrality

`instrukt repo submit` performs no workflow policing and no merge-readiness
gating (`general/principle/trust-and-guardrails`). It checks no review verdict,
no review exemption, no CI status, no pull-request state, and no owner
approval. Every admission decision belongs to the standing integrator and the
integration gate (`project/instrukt/spec/feature/workflow/integration-gate`).

## Use cases

### UC-WS1: Submit an ad-hoc worktree head for integration

```gherkin
Given a developer's agent has committed work on a non-canonical branch in a clean linked worktree of an adopted project
When the agent submits the worktree for integration
Then a durable submission is recorded for that project, branch, exact head commit, worktree and session
And the submission is emitted for integration without gating on review verdicts or checks
But when the caller stands in the primary checkout, on the canonical branch, on a detached head, or in a dirty worktree
Then the submission is refused and nothing is recorded or emitted
```

## Known caveats

- Submitting records the exact `HEAD` commit present at invocation time. Later
  commits made in the same worktree are not part of that submission until
  submitted again.
- Outside an agent session, or when the configured runtime cannot resolve the
  caller, `session` stays absent rather than being guessed.
- Candidate admission, review coverage, CI verification, and promotion remain
  governed by `project/instrukt/spec/feature/workflow/integration-gate` and
  `sdlc/procedure/lifecycle/integrate`.

## See Also

- [project/instrukt/spec/domain/repository](../../domain/repository.md)
- [project/instrukt/spec/feature/repository/attributed-commit](attributed-commit.md)
- [project/instrukt/spec/feature/runner/worktree-reclamation](../runner/worktree-reclamation.md)
- [project/instrukt/spec/feature/configuration/roles-and-capabilities](../configuration/roles-and-capabilities.md)
- [project/instrukt/spec/feature/runner/event-envelope](../runner/event-envelope.md)
- [general/policy/commits](../../../../general/policy/commits.md)
- [general/principle/trust-and-guardrails](../../../../general/principle/trust-and-guardrails.md)
