---
description: The conditions under which a computer's mechanical upkeep of its repositories and installation cannot proceed, made events once per distinct stuck state so the standing procedure subscribed to them is woken without anyone reading logs.
---
# Maintenance Attention — Spec

## What it is

The runner keeps repositories and the installation current mechanically.
Maintenance attention records an obstruction where it occurs and reports
its resolution. Subscribed procedures handle obstructions that need an
agent. Disk pressure reaches the operator directly. Healthy upkeep and
temporary outside outages require no turn.

## Canonical fields

### Maintenance obstructions

Maintenance attention decides which facts about upkeep are obstructions, and
the point at which a fact counts as one. Each underlying fact is established by
its owner; maintenance attention reads it through that owner's contract and
decides none of it again (`sdlc/policy/domain-ownership`).

| Obstruction | Underlying facts and their owner | Origin |
| --- | --- | --- |
| A canonical checkout cannot be brought to observed remote main: it holds blocking local changes, is not on its canonical branch, holds local commits remote main does not contain, or the fast-forward itself fails. | The runner's canonical checkout maintenance (`project/instrukt/spec/domain/runner`). | The checkout's project, a company home's repository included. |
| Publication of a project's committed main fails, or the published commit stays behind the revision its canonical checkout holds; or handing that revision to graph generation fails. | Publication's record of what it published and the outcome of the sync a hook run started (`project/instrukt/spec/domain/publication`, `project/instrukt/spec/feature/repository/hook-sections`); blueprint's generation outcome (`project/instrukt/spec/feature/blueprint/graph-generation`). | The project. |
| Worktree or branch reclamation owed for a worktree cannot be carried out. | The runner's reclamation (`project/instrukt/spec/feature/runner/worktree-reclamation`) and work's release of todo worktrees (`project/instrukt/spec/feature/work/todos`). | The project. |
| A company home's knowledge proposals cannot be opened as pull requests or handed to integration, including because the proposal identity's readiness is unmet. | The runner's review pass, the company's admission of proposals (`project/instrukt/spec/domain/company`) and work's readiness answer (`project/instrukt/spec/feature/work/github-apps`). | The company home's project. |
| On a project opted in to automatic review, review readiness is unmet. | Work's readiness answer (`project/instrukt/spec/feature/work/github-apps`). | The project. |
| A home backup fails or becomes stale. | The runner's home backup standing (`project/instrukt/spec/feature/runner/home-backup`). | None: this computer's installation. |
| An automatic self-update stage fails. | The runner's self-update standing (`project/instrukt/spec/feature/runner/self-update`). | None: this computer's installation. |
| This computer's processor or memory stays severely overloaded past the sustained threshold. | Host-resource admission's observation of the runtime's pressure grades (`project/instrukt/spec/feature/runner/host-resource-admission`). | None: this computer's installation. |

Sustained processor or memory pressure is an installation obstruction once
`project/instrukt/spec/feature/runner/host-resource-admission` observes the
runtime's `severe` grade continuously past the sustained threshold. One episode
spans processor and memory together: shifts between them or drops to `elevated`
leave the open obstruction unchanged, and recovery closes it once when both
return to `none`. Unlike disk pressure, both transitions route through
procedure subscriptions to the local standing installation inspector and carry
no direct code-level operator alert.

Disk pressure is an installation obstruction when
`project/instrukt/spec/feature/runner/host-resource-admission` confirms a
shortage after reclamation. One episode spans all affected devices; changes
in readings or the limiting device leave the open obstruction unchanged, and
recovery closes it once. Procedure routing excludes both transitions
(`project/instrukt/spec/feature/runner/procedure-subscription-routing`), and
only the open stall notifies the operator
(`project/instrukt/spec/feature/runner/anomaly-notification`).

An outside system's temporary unavailability (a Git remote, a release channel
or GitHub that cannot be reached) is waited out under the outside gate
(`project/instrukt/design/architecture/outside-gate`) and is never an
obstruction, however long it lasts. Only a defect or a refusal counts, when it
is observed (`sdlc/concept/defect-evidence`, external-substrate boundary).

### One wake per distinct stuck state

- An obstruction is identified by the thing obstructed, its kind and the
  observed state that keeps it stuck. Observing the same obstruction again
  publishes nothing: not on a later round, not after the runner restarts.
- A change in what keeps it stuck is a new obstruction, published once. A
  change elsewhere that leaves the obstruction and whether it can be cleared
  without loss as they were is no new obstruction.
- When upkeep proceeds again, its resolution is published once with the same
  subject and origin, and a later recurrence is a new obstruction.
- Upkeep keeps retrying mechanically whether or not an obstruction was
  published; once its owner clears it, the next round proceeds.

These guarantees are carried by the event's occurrence identity and its
delivery as state (`project/instrukt/spec/feature/runner/event-envelope`);
payloads and occurrence identities are declared in
`project/instrukt/spec/domain/runner`.

### What a maintenance event carries

- Its subject is the thing obstructed. Installation obstructions have no
  project or company origin (`project/instrukt/spec/domain/runner`).
- It carries the observed facts the owner needs to judge the obstruction (the
  heads involved, the kind of refusal, the redacted failure) and never file
  contents, secrets or credentials (`sdlc/policy/security-awareness`).
- It names upkeep to reconsider and authorizes nothing by itself. The
  obstruction can have cleared before it is answered; the owner reads current
  state before acting.

### What produces no maintenance event

- Upkeep that proceeds, and an outside system's temporary unavailability.
- An obstruction already published whose state has not changed.
- A condition another contract already makes an event: a red canonical branch,
  a held candidate, a held breaking release, and a dead letter or loss on the
  event spine (`project/instrukt/spec/feature/runner/event-consumers`).

### Boundaries

- Upkeep changes a canonical checkout's tracked files only by fast-forwarding
  it to observed remote main. Conversion of committed configuration documents
  follows `project/instrukt/spec/feature/configuration/layered-configuration`.
- Routing an obstruction to a subscribed procedure, and the one continuing
  agent that answers it per exact home on the emitting computer, follow
  `project/instrukt/spec/feature/runner/procedure-subscription-routing` and
  `project/instrukt/spec/feature/runner/procedure-standing-agent`.
- Telling the operator of an anomaly follows
  `project/instrukt/spec/feature/runner/anomaly-notification`.
- The runner records disk transitions locally on each change of standing,
  even without event transport. Other areas require configured
  `runner.runtime`. Publication follows
  `project/instrukt/spec/feature/runner/event-transport`.

## Use cases

### UC-MA1: A developer's stuck upkeep reaches its standing owner once

```gherkin
Given a developer's computer has runner.runtime configured
And a standing procedure subscribes to maintenance obstructions in the affected origin
When mechanical upkeep meets an obstruction that retrying will not clear
Then that procedure's standing agent receives the obstruction once, with the thing obstructed and the state that keeps it stuck
But while the obstruction stays unchanged across later rounds and runner restarts
Then nothing further is published for it
```

### UC-MA2: A resolved obstruction is told, and its return is told again

```gherkin
Given a developer's standing agent has received a maintenance obstruction
When upkeep proceeds again
Then the agent receives the resolution once for the same thing
And a later recurrence of that obstruction reaches the agent as a new obstruction
```

### UC-MA3: An outside outage wakes nobody

```gherkin
Given a developer's computer has runner.runtime configured
When an outside system is temporarily unavailable to upkeep, however long that lasts
Then no maintenance event is produced and no agent is started or woken for it
```

### UC-MA4: A developer learns why a clean checkout cannot advance

```gherkin
Given the runner is keeping a developer's published project current and its standing owner subscribes to checkout obstructions
And Git stops recognising the clean canonical checkout as a working tree
When the runner observes a newer remote main that the checkout could otherwise fast-forward to
Then the standing owner receives one checkout obstruction identifying the project and the failed working-tree check
And further attempts while that refusal persists leave the checkout unchanged and send no repeat
```

## Known caveats

- A project kept on more than one computer has its upkeep obstructions answered
  on the computer where the checkout is; no agent sees another computer's
  checkouts.

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/runner/fleet-attention](fleet-attention.md)
- [project/instrukt/spec/feature/runner/anomaly-notification](anomaly-notification.md)
- [project/instrukt/spec/feature/runner/event-envelope](event-envelope.md)
