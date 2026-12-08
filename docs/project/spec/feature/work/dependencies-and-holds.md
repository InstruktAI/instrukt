---
description: Project prerequisites, structural group holders, item-level execution claims and auditable dispatch holds.
visibility: internal
---
# Dependencies and Holds — Spec

## What it is

A developer arranges work into groups, orders it by prerequisites and pauses
individual todos with an inspectable reason. Group structure, prerequisite
readiness, an item-level execution claim and a dispatch hold remain separate facts.

## Canonical fields

### Prerequisites

Dependencies form a project-local directed acyclic graph. A dependency says
the dependent waits for evidence from its prerequisite. Unknown prerequisites,
self-dependencies and cycles are refused before any edge changes; a cycle
refusal identifies the cycle. An accepted change of edges or groups, across
however many todos it touches, commits in one transaction of the state
database. A todo cannot depend on its own structural
holder or an ancestor holder, including through a simultaneous group change.

`instrukt todo create` accepts prerequisites at creation.
`instrukt todo update <slug> --after <dependencies>` replaces the whole set.
An empty set clears prerequisites; omitting the option leaves them unchanged.

| Dependent's next lane | Prerequisite needed |
| --- | --- |
| Preparation, with a repository-work prerequisite | Current prepared evidence or delivery. |
| Preparation, with a task prerequisite | Delivery of the task's result. |
| Implementation or task execution | Delivery of every prerequisite. |

The workflow consumes these readiness facts both on initial pickup and on
later selection. A blocked todo does not prevent selection of other ready
work. Prepared evidence whose plan review has been invalidated no longer
satisfies preparation readiness. Changing dependency edges changes ordering;
it does not by itself rewrite prepared artifacts or establish drift.

An active todo may depend on iceboxed work. The mutation succeeds with a
warning identifying the parked prerequisite. It remains blocked until the
prerequisite satisfies its milestone or the edge is removed.

### Structural holders

Grouping through `instrukt todo create --group <parent>` or
`instrukt todo update <slug> --group <parent>` relates a child to its parent's
durable identity. The child retains its own kind, lifecycle, artifacts and
prerequisites.

A parent receiving its first child becomes a structural holder. Only a parent
still before prepared, or an existing holder, is eligible. Conversion removes
the parent's lifecycle state, claim and dispatch hold; its artifacts and
version history remain frozen evidence of the split. Pending documentation
ownership transfers to the first child through the documentation capability.
A holder remains a holder when its last child leaves; it has no independent
build, approval or delivery.

A prerequisite on a holder is satisfied when every direct child satisfies the
required milestone, recursively through nested holders. An empty holder does
not become satisfied merely by having no children. Group membership supplies
context in listings and in retained delivery history; dependencies do not
move a child to another group. A holder with no visible children contributes
no displayed group.

### Session bindings, claims and holds

The record retains each started session by todo and role, including its
runtime and id. The runner writes the binding after starting a session and
looks it up for reuse through the runtime’s alive capability. Workflow reads
these bindings and records role-associated execution evidence through work’s
mutation surface. A binding is distinct from a claim; different roles can
have different sessions without transferring execution ownership.

The runner records the todo's item-level execution claim before starting any
session. `claim.held` exposes that claim. Session identities are retained only
in per-todo, per-role bindings. A dispatch hold pauses automatic pickup without
establishing or transferring the claim.

The retained driver binding identifies the session, runtime, worktree and
branch used by `instrukt todo work <slug>`. A caller with matching coordinates
can reopen that binding and take up a local unassigned claim. New placement
requires native placement evidence. A claim held by a different session or
computer refuses entry.

<!-- planned-change:hold-records-who-it-waits-on -->
`instrukt todo update <slug> --hold --reason <reason>` sets a hold with its
source, causal reason, time and recording session. A missing or blank reason
is refused. Placing a second hold on an already-held todo is refused without
pointing callers at release and leaves the recorded hold intact (hold reasons
stay immutable under `sdlc/policy/todo-creation-discipline`).
An automatic hold records the cause that produced it, such as a
failed task, unresolved diagnosis, or completed preparation with
`runner.autostart.work` disabled for the todo's kind (`project/instrukt/spec/feature/runner/work-dispatch`).
An automatic build-entry hold is placed only when required human preparation
approvals (PRD approval and, when enabled and classified irreversible,
irreversibility sign-off) are already satisfied, so a todo waiting on a human
approval gate is not prematurely placed on `on-hold`. When a todo already
ready for build (approved `implementation-plan` or current
`irreversibility_wait`, with PRD approval satisfied and not yet in active build
or previously build-entry released) receives its irreversibility sign-off
through any door or clears its irreversible classification while
`runner.autostart.work` is disabled for its kind, the same transaction places
the automatic build-entry hold (`work_gate_held` + `on-hold`) and releases the
execution claim. An automatic build-entry
hold also records a build-entry hold stamp bound to the current preparation and
releases the todo's active execution claim so work stops cleanly; releasing that
hold (via `--release` or removing the GitHub `on-hold` label) records release
evidence for that preparation so build may proceed. `instrukt todo show` exposes
the hold's reason and source.
<!-- change:hold-records-who-it-waits-on -->
`instrukt todo update <slug> --hold --reason <reason> --needs-human <true|false>`
sets a hold with its source, causal reason, whether it waits on a person, time
and recording session. A missing or blank reason is refused, and so is a hold
that does not state whether it waits on a person; the refusal names what is
missing and records nothing. Placing a second hold on an already-held todo is
refused without pointing callers at release and leaves the recorded hold intact
(hold reasons stay immutable under `sdlc/policy/todo-creation-discipline`).
An automatic hold records the cause that produced it, such as a
failed task, unresolved diagnosis, or completed preparation with
`runner.autostart.work` disabled for the todo's kind (`project/instrukt/spec/feature/runner/work-dispatch`).
An automatic build-entry hold is placed only when required human preparation
approvals (PRD approval and, when enabled and classified irreversible,
irreversibility sign-off) are already satisfied, so a todo waiting on a human
approval gate is not prematurely placed on `on-hold`. When a todo already
ready for build (approved `implementation-plan` or current
`irreversibility_wait`, with PRD approval satisfied and not yet in active build
or previously build-entry released) receives its irreversibility sign-off
through any door or clears its irreversible classification while
`runner.autostart.work` is disabled for its kind, the same transaction places
the automatic build-entry hold (`work_gate_held` + `on-hold`) and releases the
execution claim. An automatic build-entry
hold also records a build-entry hold stamp bound to the current preparation and
releases the todo's active execution claim so work stops cleanly; releasing that
hold (via `--release` or removing the GitHub `on-hold` label) records release
evidence for that preparation so build may proceed. `instrukt todo show` exposes
the hold's reason, its source and whether it waits on a person.

Whether a hold waits on a person is a fact of the hold, separate from its
reason. The session that places a manual hold states it
(`sdlc/policy/todo-creation-discipline`). A hold from GitHub waits on a person.
An automatic hold takes it from its cause: the build-entry hold and a failed
task's hold wait on a person, and an unresolved diagnosis's hold does not.

`instrukt todo update <slug> --needs-human <true|false>` on a held todo changes
that fact alone. The hold, its source, its reason and its time stay as
recorded, and the record keeps who stated the current value and when. It is
refused on a todo that is not held, and stating the value the hold already
carries records nothing. It places and releases no hold.
<!-- /planned-change:hold-records-who-it-waits-on -->

<!-- planned-change:hold-records-who-it-waits-on -->
`instrukt todo create <slug> <content> --kind <kind> --hold --reason <reason>`
places the same manual hold as the todo is created, in the creation's one
transaction: the first revision of the record already carries the hold, so no
reader of the record, the runner included, ever finds the todo unheld. The
hold carries its source, reason, time and recording session and raises the
attention any placed hold raises
(`project/instrukt/spec/feature/runner/fleet-attention`). `--hold` and
`--reason` require each other, a blank reason is refused, and a hold is
refused together with `--icebox`; a refused creation records nothing.
<!-- change:hold-records-who-it-waits-on -->
`instrukt todo create <slug> <content> --kind <kind> --hold --reason <reason> --needs-human <true|false>`
places the same manual hold as the todo is created, in the creation's one
transaction: the first revision of the record already carries the hold, so no
reader of the record, the runner included, ever finds the todo unheld. The
hold carries its source, reason, whether it waits on a person, time and
recording session and raises the attention any placed hold raises
(`project/instrukt/spec/feature/runner/fleet-attention`). `--hold`, `--reason`
and `--needs-human` require one another, a blank reason is refused, and a hold
is refused together with `--icebox`; a refused creation records nothing.
<!-- /planned-change:hold-records-who-it-waits-on -->

Prerequisites block automatic pickup until they deliver. Iceboxed status and
a dispatch hold each exclude a todo from automatic pickup.

`instrukt todo update <slug> --release` releases the dispatch hold while
preserving the todo's intent, artifacts, dependencies and execution-claim
record. Release makes the todo eligible for the other workflow gates; it does
not approve evidence or satisfy prerequisites. A hold is a brake on future
automatic dispatch, not a command to terminate work already running. Structural
holders carry no dispatch hold; each child carries its own.

### Holds from GitHub

<!-- planned-change:hold-records-who-it-waits-on -->
An attributable `on-hold` label addition by a collaborator with write access
sets the dispatch hold with source `github`, reason `held from GitHub by <login>`,
GitHub actor and time when the todo is not already held. An authorized removal
of `on-hold` releases the current hold (including an automatic build-entry hold,
recording build-entry release evidence) and retains the releasing GitHub login.
Both arrive and take effect when the runner's reflection pass reads the todo's
issue, using the same item-level hold and release semantics as the CLI,
including preservation of work, claims and running sessions. There is one
current hold per todo, with its audit retained. Inbound action authorization,
bot-action filtering, replay accounting and output-label reflection belong to
`project/instrukt/spec/feature/work/github-record` (UC-GR9).
<!-- change:hold-records-who-it-waits-on -->
An attributable `on-hold` label addition by a collaborator with write access
sets the dispatch hold with source `github`, reason `held from GitHub by <login>`,
waiting on a person, with its GitHub actor and time, when the todo is not
already held. An authorized removal
of `on-hold` releases the current hold (including an automatic build-entry hold,
recording build-entry release evidence) and retains the releasing GitHub login.
Both arrive and take effect when the runner's reflection pass reads the todo's
issue, using the same item-level hold and release semantics as the CLI,
including preservation of work, claims and running sessions. There is one
current hold per todo, with its audit retained. Inbound action authorization,
bot-action filtering, replay accounting and output-label reflection belong to
`project/instrukt/spec/feature/work/github-record` (UC-GR9).
<!-- /planned-change:hold-records-who-it-waits-on -->

## Use cases

### UC-DH1: Sequence a dependent delivery

```gherkin
  Given a developer has a todo that needs other project work to be delivered first
  When they record those prerequisites
  Then the record retains every prerequisite needed for that delivery
  But when a prerequisite or a grouping would make the todo wait on itself, directly or indirectly
  Then the change is refused, names the cycle, and leaves the todo's prerequisites and group as they were
```

### UC-DH2: Pause work with a reason others can inspect

```gherkin
  Given a developer has active work they need to pause
  When they place it on hold with the reason it must wait
  Then the reason remains visible with the todo
  And the recorded work remains available with its dispatch hold
```

### UC-DH3: Grouping work under a todo keeps its pending documentation

```gherkin
  Given a developer has a todo whose planned documentation is not yet delivered
  When they file the first piece of work under that todo
  Then that documentation now belongs to the new piece of work
  And they are told which documentation files to commit
  But when filing the work under that todo is refused
  Then the documentation still belongs to the original todo
```

### UC-DH4: Reopen a recorded workspace binding

```gherkin
Given a session has a retained driver binding for a todo on this computer
When that session enters from the recorded worktree and branch
Then its recorded binding is reopened with its original assignment identity
```

### UC-DH5: Assign a local unassigned claim

```gherkin
Given the runner holds a local claim with no session assigned
When the session with the matching recorded placement enters
Then the claim records that session
```

### UC-DH6: Refuse conflicting workspace entry

```gherkin
Given a todo's execution claim is held by one session
When a different session attempts workspace entry
Then the existing claim and binding remain unchanged
```

### UC-DH7: File converged work that waits on something outside the project's todos

```gherkin
  Given a developer has converged work that must wait for a condition outside the project's todos
  When they file it on hold with the reason it must wait
  Then the todo is on hold from its first recorded revision
  And the reason is visible with the todo in the project's work listing and in its record
  But when the reason is blank, or the work is also parked in the icebox
  Then the filing is refused, names why, and records nothing
```

## Known caveats

- Readiness does not grant a session a claim. A claim does not satisfy an
  approval, prerequisite or integration gate.

## See Also
- [project/instrukt/spec/domain/work](../../domain/work.md)
