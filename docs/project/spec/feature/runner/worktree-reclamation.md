---
description: Disk held by todo worktrees is reclaimed by instrukt itself — a project's declared regenerable output from idle todo worktrees and on a working session's request, and a delivered todo's worktree — with no agent running a deletion command.
---
# Worktree Reclamation — Spec

## What it is

<!-- planned-change:ad-hoc-worktree-submission -->
Worktree reclamation returns the disk a todo's worktree holds once that disk
no longer serves work. The runner removes a project's declared regenerable
output from an idle todo worktree and has a delivered todo's worktree
released; a session working a todo reclaims its own worktree's regenerable
output with `instrukt repo reclaim`, which is how disk is returned while the
todo's work is still under way. Every removal is instrukt's own mechanical
work: no agent issues a deletion command and no agent runtime is asked to
approve one.
<!-- change:ad-hoc-worktree-submission -->
Worktree reclamation returns the disk todo worktrees and submitted ad-hoc
worktrees hold once that disk no longer serves work. The runner removes a
project's declared regenerable output from idle todo worktrees and waiting
submitted ad-hoc worktrees, has delivered todo worktrees released, and removes
merged submitted ad-hoc worktrees and their branches; a session working a todo
reclaims its own worktree's regenerable output with `instrukt repo reclaim`,
which is how disk is returned while the todo's work is still under way. Every
removal is instrukt's own mechanical work: no agent issues a deletion command
and no agent runtime is asked to approve one.
<!-- /planned-change:ad-hoc-worktree-submission -->

## Canonical fields

### Regenerable output

<!-- planned-change:ad-hoc-worktree-submission -->
Regenerable output is what a project declares under `regenerable` in the
project layer of its configuration, as rebuilt from its committed sources:
paths inside a checkout of that project
(`project/instrukt/spec/feature/configuration/layered-configuration`). The
runner knows no language, build tool or directory name: the declaration is
its only source for what may be removed. A project that declares nothing has
no regenerable output, and reclamation removes nothing from its worktrees
short of a delivered worktree as a whole.
<!-- change:ad-hoc-worktree-submission -->
Regenerable output is what a project declares under `regenerable` in the
project layer of its configuration, as rebuilt from its committed sources:
paths inside a checkout of that project
(`project/instrukt/spec/feature/configuration/layered-configuration`). The
runner knows no language, build tool or directory name: the declaration is
its only source for what may be removed. A project that declares nothing has
no regenerable output, and reclamation removes nothing from its worktrees
short of a delivered todo worktree or a merged submitted ad-hoc worktree as a
whole.
<!-- /planned-change:ad-hoc-worktree-submission -->

<!-- planned-change:ad-hoc-worktree-submission -->
The declaration reclamation acts on is the one admitted for the project on
that computer, from the project's own checkout. It applies alike to every
todo worktree of the project there, whatever that worktree's branch holds. A
declaration that reaches outside a checkout is a configuration finding at
each point where configuration enters, and removes nothing
(`sdlc/principle/design-fundamentals`, Fail Fast).
<!-- change:ad-hoc-worktree-submission -->
The declaration reclamation acts on is the one admitted for the project on
that computer, from the project's own checkout. It applies alike to every
todo worktree and submitted ad-hoc worktree of the project there, whatever
that worktree's branch holds. A declaration that reaches outside a checkout is
a configuration finding at each point where configuration enters, and removes
nothing (`sdlc/principle/design-fundamentals`, Fail Fast).
<!-- /planned-change:ad-hoc-worktree-submission -->

In a worktree, a declared path is removed only where it is reached through
that worktree's real directories and git ignores it there. A declared path
git tracks or reports as untracked, and one a symbolic link leads to, are
left as they are and named with that reason; a declared path that is itself
a symbolic link loses the link and nothing it points to. Reclaiming
regenerable output therefore leaves the worktree at the same commit, on the
same branch, with the same status git reported before.

### Idle worktrees

The runner reclaims the regenerable output of the idle todo worktrees on the
computer it runs on, for each project whose work tracking is admitted there.
A worktree is idle while its todo's candidate waits for integration, the todo
is parked or held, or its work has gone back to preparation. Workflow answers
each todo worktree's standing — delivered, idle or under way — and the runner
derives none of it (`project/instrukt/spec/domain/workflow`). A worktree whose
todo is under way — between a build and its review, between a review and its
fix — keeps its output for the role that works there next.

The runner reclaims nothing in a worktree where a role attempt is open
(`general/principle/trust-and-guardrails`). It moves the output out of the
worktree, to a staging location beside it, inside a section of the work
record in which no role attempt opens
(`project/instrukt/spec/domain/work`), and deletes it from there afterwards,
outside that section. An attempt that opens finds its worktree either still
holding its output or no longer holding it, never while it is being emptied.

Reclamation follows an invocation's dispatch and event work. No pickup, event
reaction or command waits on a deletion, and output a stopped invocation left
at a staging location is deleted by a later one.

### Delivered worktrees

After a todo is delivered, the runner has work release that todo's worktree
and work branch on the computer whose work record holds the todo
(`project/instrukt/spec/feature/work/todos`): the cleanup
`project/instrukt/spec/feature/workflow/delivery-cycle` requires of a
delivered todo. The worktree's regenerable output leaves with it. A worktree
that holds uncommitted changes, is locked or has a role attempt open stays,
and its cleanup stays owed until a later invocation finds it releasable. A
delivered worktree that stays is reclaimed as an idle one.

A withdrawn todo's worktree is released by the withdrawal itself
(`project/instrukt/spec/feature/work/todos`).

<!-- planned:ad-hoc-worktree-submission -->
### Submitted ad-hoc worktrees

The runner extends mechanical reclamation to ad-hoc worktrees recorded through
`project/instrukt/spec/feature/runner/worktree-submission` on the computer it
runs on, for each considered project. Todo-owned worktrees remain governed
exclusively by workflow standing and work's attempt-free and delivered-release
contracts (`project/instrukt/spec/domain/workflow`,
`project/instrukt/spec/feature/work/todos`) and never enter submitted ad-hoc
worktree reclamation or removal.

- **While waiting for integration (declared regenerable output only):** for a
  considered project whose `regenerable` declaration is admitted and non-empty
  (`project/instrukt/spec/feature/configuration/layered-configuration`), while
  an active submission's `head` is not yet contained in remote canonical main,
  the runner reclaims the project's declared regenerable output from the
  submitted worktree when the worktree still has the submitted branch checked
  out at the submitted `head`, the working tree is clean, and the runner
  observes no session with an active turn running in it — using the same
  real-directory, git-ignored, staging-and-delete discipline applied to idle
  todo worktrees. A waiting worktree whose branch or `HEAD` moved, that holds
  uncommitted changes, that has an active running turn, or whose active-turn
  state cannot be observed from the runtime keeps its output
  (`general/principle/trust-and-guardrails`).
- **After merge into canonical main (whole worktree, branches, and retirement):**
  for every considered project — regardless of whether `regenerable` is
  declared or admitted
  (`project/instrukt/spec/feature/configuration/layered-configuration`) — once
  remote canonical main contains the submitted `head`, the runner acts in
  strict worktree → local branch → `origin` remote branch order so a held or
  incomplete step changes nothing downstream:
  - **Worktree removal (gates all branch cleanup):** when the submitted
    worktree still exists at its recorded path and still has the submitted
    branch checked out at the merged `head`, the runner mechanically removes it
    only if the working tree is clean and unlocked and the runner observes no
    session with an active turn running in it (failing safe by leaving the
    worktree untouched when active-turn state cannot be observed). While the
    submitted worktree stays held (temporarily dirty, locked, active,
    runtime-unobservable, or after a transient removal failure), neither the
    local submitted branch nor any `origin` remote branch (or its tracking ref)
    is modified, and the whole post-merge cleanup stays active and owed for
    retry. A worktree that is already absent counts as removed; a worktree that
    has moved to newer commits, switched to another branch, or become detached
    is left untouched and settles the worktree step.
  - **Local branch deletion (runs only once the worktree step is settled; gates
    `origin` cleanup):** when the local submitted branch still exists, the
    runner deletes it only if it holds no commits beyond the submitted `head`
    and is not checked out in any worktree. A local branch already absent
    counts as removed. If deletion of an eligible local branch fails
    transiently, no `origin` remote branch (or its tracking ref) is modified
    and cleanup stays active and owed for retry. If the local submitted branch
    holds commits beyond the submitted `head` or is checked out in any
    worktree, both the local branch and any `origin` remote branch (and its
    tracking ref) stay untouched, and no branch cleanup remains owed.
  - **Remote branch deletion on `origin` (runs only once the worktree step is
    settled and the local submitted branch is deleted or already absent):**
    when a remote-tracking ref exists on `origin` for the submitted branch, the
    runner checks `origin`'s live tip for that branch and deletes the remote
    branch on `origin` (lease-safely against that verified tip) only where
    `origin`'s branch holds no commits beyond the submitted `head`. If the
    branch was never
    pushed to `origin` (no remote-tracking ref) or is already absent on
    `origin` (pruning any stale remote-tracking ref), remote cleanup counts as
    satisfied; if `origin`'s branch holds commits beyond the submitted `head`,
    it is left untouched and no remote cleanup remains owed.
  - **Submission retirement vs. owed retry:** the submission stays active and
    owed for retry on a later invocation whenever (a) the worktree step stays
    held (still on the submitted branch at the merged `head` and temporarily
    dirty, locked, active, runtime-unobservable, or transient removal failure),
    (b) deleting an eligible local branch fails transiently, or (c) once
    reached, a transient error prevents reading `origin` / fetching its tip,
    pruning a stale tracking ref, or lease-deleting an eligible remote branch
    on `origin`. In every other post-merge state — once no worktree,
    local-branch, or `origin`-branch cleanup remains owed (including when a
    moved, switched, or detached worktree, a kept advanced or
    checked-out-elsewhere local branch together with its untouched `origin`
    branch, or an advanced `origin` branch is left untouched, or when any
    resource is already absent) — the runner retires the merged submission
    record (`project/instrukt/spec/feature/runner/worktree-submission`).
<!-- /planned:ad-hoc-worktree-submission -->

### Reclaiming on request

`instrukt repo reclaim` reclaims the regenerable output of the worktree the
calling session's todo assignment records. It takes no location: neither an
argument nor the caller's working directory selects what it acts on. It
removes exactly what the runner removes from that worktree, and it answers
once that output is deleted, naming each path it removed and each declared
path it left with the reason, or stating that the project declares nothing.
Where the project's declaration is not admitted on that computer, it refuses
with that configuration finding and removes nothing.

It is a write to that worktree. Its action is the one a commit in the
assigned authoring workspace takes, and its object is the workspace the
caller's assignment records
(`project/instrukt/spec/feature/configuration/roles-and-capabilities`). The
worktree's own state decides who may write. A caller the assignment binds is
refused only while another session holds the worktree: a role attempt open
there that is not the caller's, or, with no role attempt open, an execution
claim the caller does not hold. The refusal names that holder. While nothing
holds the worktree, any caller the assignment binds reclaims it. A caller no
todo assignment binds to a worktree is refused, and the refusal names the
assignment that would bind it.

### Mechanical work

<!-- planned-change:ad-hoc-worktree-submission -->
Reclamation starts no agent session, sends no agent a message and emits no
event. It keeps no record of its own: what is owed is read again on every
runner invocation from the work record, git and the filesystem
(`sdlc/policy/state-storage`). A removal that cannot complete changes nothing
else and is retried on a later invocation.
<!-- change:ad-hoc-worktree-submission -->
Reclamation starts no agent session, sends no agent a message and emits no
event. It keeps no reclamation record of its own: what is owed is read again on
every runner invocation from the work record, active worktree submissions
(`project/instrukt/spec/feature/runner/worktree-submission`), git, the runtime
and the filesystem (`sdlc/policy/state-storage`). A removal that cannot
complete changes nothing else and is retried on a later invocation.
<!-- /planned-change:ad-hoc-worktree-submission -->

The runner's log names each worktree whose reclamation stays owed, with its
cause, when that cause appears or changes. A delivered todo's remaining
worktree and work branch show in that todo's own ledger
(`project/instrukt/spec/feature/work/todos`).

## Use cases

### UC-WR1: Idle todo worktrees stop holding build output

```gherkin
Given a developer's project declares its regenerable output
And one of its todos has an idle worktree holding that output
When the runner reclaims on that computer
Then the declared output is gone from that worktree
And the worktree is at the same commit on the same branch, as clean as before
And no agent session took part in the removal
But a worktree whose todo is between its rounds of building, reviewing and fixing keeps its output
And a worktree in which a role attempt is open keeps its output
```

### UC-WR2: Reclaim disk in one's own worktree during work

```gherkin
Given a developer's agent is working a todo in the worktree its assignment binds it to
And the project declares its regenerable output
When the agent asks instrukt to reclaim its worktree
Then the declared output is gone from that worktree and the answer names what was removed
And everything else in that worktree and every other location on the computer is as it was
But when no todo assignment binds the caller to a worktree
Then the request is refused and names the assignment that would bind it
```

<!-- planned:ad-hoc-worktree-submission -->
### UC-WR3: Submitted ad-hoc worktrees release build output while waiting for integration

```gherkin
Given a developer's project declares its regenerable output
And a clean ad-hoc worktree has been submitted for integration and remains on that branch at the submitted head with no active turn running in it
When the runner reclaims on that computer while the submitted commit awaits integration
Then the declared output is gone from that worktree
And the worktree remains at the same commit on the same branch, as clean as before
And no agent session took part in the removal
```

### UC-WR5: Waiting submitted ad-hoc worktrees modified since submission keep their build output

```gherkin
Scenario Outline: Preserve build output when a waiting submitted ad-hoc worktree changed locally
  Given a developer's project declares its regenerable output
  And a submitted ad-hoc worktree awaiting integration now has <local_change>
  When the runner reclaims on that computer while the submitted commit awaits integration
  Then the worktree keeps its declared output untouched
  And no agent session took part in the check

  Examples:
    | local_change                   |
    | uncommitted changes            |
    | newer commits on its head      |
    | a different branch checked out |
```

### UC-WR6: Waiting submitted ad-hoc worktrees with an active turn keep their build output

```gherkin
Given a developer's project declares its regenerable output
And a clean submitted ad-hoc worktree awaiting integration remains at its submitted branch and head
And a session has an active turn running in that worktree
When the runner reclaims on that computer
Then the worktree keeps its declared output untouched
And no agent session took part in the check
```

### UC-WR7: Waiting submitted ad-hoc worktrees fail safe during a runtime observation outage

```gherkin
Given a developer's project declares its regenerable output
And a clean idle submitted ad-hoc worktree awaiting integration remains at its submitted branch and head
And the runtime cannot report active-turn state
When the runner reclaims on that computer
Then the worktree keeps its declared output untouched
And once runtime observation recovers, a later reclamation removes the declared output
And no agent session took part in either pass
```

### UC-WR4: Merged submitted ad-hoc worktrees and branches are removed mechanically

```gherkin
Given a developer's submitted ad-hoc worktree head is now contained in remote canonical main
And the worktree still has the submitted branch checked out at that merged commit, is clean and unlocked, and has no active turn running in it
And the local submitted branch holds no commits beyond the merged commit and is not checked out in any remaining worktree
And the matching remote branch on origin holds no commits beyond the merged commit
When the runner reclaims on that computer
Then the ad-hoc worktree is removed, its local branch and matching remote branch on origin are deleted, and the submission record is retired
And no agent session took part in the removal
```

### UC-WR8: Temporarily held merged ad-hoc worktrees gate branch deletion and stay owed for retry

```gherkin
Scenario Outline: Hold merged ad-hoc cleanup while the worktree is temporarily unreleasable
  Given a developer's submitted ad-hoc worktree head is now contained in remote canonical main
  And the worktree still has the submitted branch checked out at that merged commit but is held by <hold_condition>
  When the runner reclaims on that computer
  Then the worktree, its local branch, and its remote branch on origin all remain untouched
  And the submission stays active and owed for retry
  And once the hold clears, a later reclamation removes the worktree, deletes its local and origin branches, and retires the submission

  Examples:
    | hold_condition             |
    | uncommitted changes        |
    | a worktree lock            |
    | an active running turn     |
    | unobservable runtime state |
```

### UC-WR9: Merged ad-hoc worktrees moved off the submitted branch stay untouched while their branch cleans up

```gherkin
Scenario Outline: Settle a merged worktree that left the submitted branch and clean its branch
  Given a developer's submitted ad-hoc worktree head is now contained in remote canonical main
  And the worktree is now <worktree_departure>
  And the local and origin submitted branches hold no commits beyond the merged commit and are not checked out in any worktree
  When the runner reclaims on that computer
  Then the worktree remains untouched
  And the local submitted branch and its remote branch on origin are deleted
  And the submission record is retired

  Examples:
    | worktree_departure         |
    | switched to another branch |
    | on a detached head         |
```

### UC-WR10: Merged submitted branches with newer local work or another checkout preserve local and origin branches

```gherkin
Scenario Outline: Preserve local and origin branches when the local submitted branch still carries work
  Given a developer's submitted ad-hoc worktree head is now contained in remote canonical main
  And the local submitted branch <local_branch_guard>
  When the runner reclaims on that computer
  Then neither the local submitted branch nor its remote branch on origin is deleted
  And the submission record is retired because no cleanup remains owed

  Examples:
    | local_branch_guard                           |
    | holds commits beyond the merged commit       |
    | is checked out in another remaining worktree |
```

### UC-WR11: Merged submissions whose origin branch holds newer commits preserve the origin branch

```gherkin
Given a developer's submitted ad-hoc worktree head is now contained in remote canonical main
And the worktree and local submitted branch are eligible for removal
And the remote branch on origin holds commits beyond the merged commit
When the runner reclaims on that computer
Then the ad-hoc worktree is removed and the local submitted branch is deleted
And the remote branch on origin remains untouched
And the submission record is retired
```

### UC-WR12: Transient origin outage during post-merge remote cleanup keeps the submission owed for retry

```gherkin
Given a developer's submitted ad-hoc worktree head is now contained in remote canonical main
And the worktree, local submitted branch, and matching remote branch on origin are eligible for removal
And the origin remote is temporarily unavailable
When the runner reclaims on that computer
Then the ad-hoc worktree is removed and the local submitted branch is deleted
And the submission stays active and owed for retry rather than retiring early
And once the origin remote returns, a later reclamation deletes the remote branch on origin and retires the submission
```
<!-- /planned:ad-hoc-worktree-submission -->

## Known caveats

<!-- planned-change:ad-hoc-worktree-submission -->
- Checkouts no todo assignment records — ad hoc worktrees, clones, review
  copies, temporary homes and scratch directories — are not reclaimed; their
  creator removes them (`general/policy/shared-machine-resources`).
<!-- change:ad-hoc-worktree-submission -->
- Checkouts neither a todo assignment nor a worktree submission records —
  unsubmitted ad hoc worktrees, clones, review copies, temporary homes and
  scratch directories — are not reclaimed; their creator removes them
  (`general/policy/shared-machine-resources`).
<!-- /planned-change:ad-hoc-worktree-submission -->
- Reclaimed output is rebuilt by the next build in that worktree, so work that
  returns to an idle worktree, or continues after a reclamation on request,
  pays a full build.
- A worktree whose todo's work is still under way holds its output for as long
  as that work runs; reclaiming on request is the only reclamation it sees.
  While a review role's attempt is open, no session is admitted to reclaim
  there: the review role holds no write in the worktree, and the session
  holding the claim is refused until that attempt is released.
- A structural holder has no lifecycle, so its worktree, where it had one
  before it became a holder, is neither idle nor delivered: it is not
  reclaimed and not removed.
- A declared path names one location. A project whose regenerable output sits
  at many locations declares each of them.
- A computer acts on what its own work record holds, and that record holds
  the delivery of each of its todos. A worktree or work branch of a todo
  another computer's record holds has no standing here and is never reclaimed
  or removed (`project/instrukt/spec/feature/work/github-record`).

## See Also

<!-- planned-change:ad-hoc-worktree-submission -->
- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [general/policy/shared-machine-resources](../../../../general/policy/shared-machine-resources.md)
<!-- change:ad-hoc-worktree-submission -->
- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/runner/worktree-submission](worktree-submission.md)
- [general/policy/shared-machine-resources](../../../../general/policy/shared-machine-resources.md)
<!-- /planned-change:ad-hoc-worktree-submission -->
