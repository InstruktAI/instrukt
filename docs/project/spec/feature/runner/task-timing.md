---
description: Authorized task due times, missed-run policy and OS-supplied runner wake-ups.
visibility: internal
---
# Task Timing — Spec

## What it is

<!-- planned-change:restore-task-continuity -->
Task timing lets a developer arrange prepared work for a future time or a
recurring schedule. Instrukt decides what is due and how to handle missed
occurrences; the operating system supplies a generic wake-up.
<!-- change:restore-task-continuity -->
A developer can have a prepared task run once as soon as it is eligible,
at a specified time or on a recurring schedule. The runner decides which
occurrence is due at a wake-up.
<!-- /planned-change:restore-task-continuity -->

## Canonical fields

### Task and schedule

<!-- planned-change:restore-task-continuity -->
A task is a prepared one-off or recurring instruction, routed through the
prepare flow as a task. Once authorized and due, the runner dispatches the
procedure that declares the `task-runner` role in the selected flavor (the
sdlc flavor's `run-task`), found as it finds the lane orchestrators, under the
todo pickup policy. A claim covers one occurrence's run: it is released when
that run's completion or failure is recorded, and the next occurrence claims
afresh. The run's opening message carries `occurrence: <RFC 3339>`, and its
started and outcome stamps pass that value as `--occurrence`; an outcome whose
occurrence is not the current one is refused as stale. A task does not introduce a
workflow engine of its own. The work context owns task
records, artifacts and stamps; workflow owns preparation and authorization; this feature owns time
eligibility and missed-run decisions.
<!-- change:restore-task-continuity -->
An absent schedule means one run at the first eligible pickup. Approval
may precede or follow delivery of the last prerequisite. Neither waiting
for the other nor missing a wake-up expires that opportunity. There is no
missed instant to skip. The recorded schedule stays absent.

An explicit schedule adds the following timing constraints. All three
forms use the same pickup and continuation path
(`project/instrukt/spec/feature/runner/work-dispatch`).
<!-- /planned-change:restore-task-continuity -->

| Task-record field | Meaning |
| --- | --- |
| `at: <ISO-8601>` | One-off scheduled time. |
| `cron: "<expr>"` | Recurring schedule. |
| `catch_up: once` | Default: missed occurrences result in one catch-up run rather than a replay of every missed occurrence. |
| `catch_up: skip` | Missed occurrences are skipped. |

The task record holds its schedule. Instrukt applies the same due-time and
missed-run logic on every machine; the external scheduler's own missed-run
behavior does not select task occurrences. A dependency such as "after todo
X is delivered" is an event, not a clock schedule.

<!-- planned-change:restore-task-continuity -->
Cron uses five fields in the machine's local time zone with the OS's
daylight-saving rules. Changing the computer's timezone moves recurring
schedules with it; no task declares a timezone. `at` is ISO-8601 with an offset.
An occurrence is missed when it fell before this wake-up and after the last one and did not
fire. Last-fired accounting is a stamp on the task record. The runner lock
serializes wake-ups; an in-flight task is not fired again, and a failed
dispatch proven rejected before creation counts as not fired. An ambiguous
start remains in flight until reconciled, even without a task-started stamp.

### Occurrence identity and interrupted dispatch

Each occurrence has one immutable object key:
`instrukt:task:<encoded-project>/<todo-id>:<encoded-occurrence>` under
`project/instrukt/spec/feature/runner/session-continuity`. Persist the selected
scheduled UTC instant before dispatch. A retry retains that occurrence and its
captured native launch IDs, project, model, modes and request. Native receipt
replay recovers a lost reply without another actor. Outstanding work after
confirmed native terminal presence uses the common generation succession rule;
completed occurrences never run again. Acceptance binds last-fired evidence to
that occurrence; completion/error still requires the matching outcome stamp.
<!-- change:restore-task-continuity -->
Cron uses five fields in the machine's local time zone with the OS's
daylight-saving rules. Changing the computer's timezone moves recurring
schedules with it; no task declares a timezone. `at` is ISO-8601 with an offset.
An explicit occurrence missed between wake-ups follows the recorded
catch-up policy. The runner serializes wake-ups and consults work's last
firing and outstanding reservation before selecting any new occurrence.

### Occurrence identity and interrupted dispatch

The first eligible pickup fixes the UTC instant for an unscheduled run.
For scheduled work this is the selected scheduled instant. Persist it with
the immutable task identity, approved version and preparer's native address
before delivery. Keep that occurrence across delay, retry and restart,
even when another instant becomes due. A claim covers one run.

A proven rejection before delivery leaves the occurrence unfired. A lost
reply requires reconciliation of the same input in the same conversation
(`project/instrukt/spec/feature/runner/procedure-event-delivery`). Confirmed
acceptance accounts for the start once. Only a matching outcome closes
the run. Preserve outstanding or ambiguous starts across upgrades, including
earlier native launches. Never launch or replay another executor to recover
one. Completed occurrences stay consumed.
<!-- /planned-change:restore-task-continuity -->

### Wake-up installation and visibility

`instrukt install` converges a single shared minute wake-up only when a
configured `runner.runtime`, an adopted project's effective todos or history
module, or a receive-only ingress needs it and `ticks: on`. Core-only adoption
without `runner.runtime` installs none. The native scheduler or tick-only cron
fallback calls `instrukt tick` every minute; no task has its own external
registration. Installation, checks, repair and shared-resource withdrawal follow
`project/instrukt/spec/feature/runner/module-installation`.

`ticks: off` leaves scheduling to the operator calling `instrukt tick` each
minute and withdraws an unneeded owned registration on explicit convergence.
Task selection and catch-up remain instrukt's, with the configured runtime
supplying execution. An event receiver's socket service is independent of ticks.

`instrukt ticks status` identifies no module demand, native/fallback registration,
missing or broken registration, or operator scheduling. It independently reports
the last wake-up, including "no wake-up ever recorded"; enabled scheduled work
with no wake-up for five minutes gets a stale warning. Inactivity with no enabled
work is not missing required infrastructure. Last wake is a state-database row.
A wake proves invocation, not event delivery or task completion; completion
follows `project/instrukt/spec/feature/runner/session-continuity`.

Task execution records its result with
`instrukt todo stamp <slug> --task-outcome success|error [--reason <text>]`,
bound to the particular task execution; the reason records failure evidence.

### Scheduler locations and active wake-up

Wake-up files, registration and generated environments follow the single
scheduler-location contract in
`project/instrukt/spec/feature/runner/module-installation`.
A file-only crontab table remains an unmet wake-up: materializing text does not
schedule a tick. A native manager must establish the active registration before
scheduled-work availability is reported. Alternate LaunchAgents directories
are explicitly loaded, without a promise that login scans them.

## Use cases

### UC-TT1: Arrange a prepared task for a future time

```gherkin
Scenario: Execute an authorized instruction when its time arrives
  Given a developer has prepared and authorized a task for a future time
  And the project permits automatic pickup
  When a scheduled wake-up arrives at that time
  Then the task is dispatched for execution
```

### UC-TT2: Recover recurring work according to its missed-run policy

```gherkin
Scenario Outline: Resume after several scheduled occurrences were missed
  Given a developer has an authorized recurring task with <policy> missed-run behavior
  And the project permits automatic pickup
  And several occurrences passed while the computer was unavailable
  When the next wake-up arrives between scheduled occurrences
  Then <outcome>

  Examples:
    | policy        | outcome                                           |
    | one catch-up  | one catch-up execution is dispatched              |
    | skip          | no execution is dispatched for missed occurrences |
```



### UC-TT3: A developer enables unattended scheduled work

```gherkin
Given a developer has enabled todos and authorized scheduled work for their project
When the developer installs the periodic wake-up
Then due work can run without an interactive runner
And missed-run decisions remain governed by each task’s policy
```

<!-- planned-change:restore-task-continuity -->
### UC-TT4: Recurring work continues after each run

```gherkin
Given a developer has an authorized recurring task
And the project permits automatic pickup
When an occurrence's run succeeds and its outcome is recorded
Then the next occurrence is dispatched when its time arrives
But when a run reports an error that needs the developer's judgment
Then the task is held with that reason and the developer is notified
And no further occurrence runs until the developer resolves it
```

### UC-TT5: Recover scheduled work after an interrupted start

```gherkin
Given a developer's scheduled task was started but instrukt lost the reply
When a later wake-up finds that occurrence's keyed thread
Then the task continues in that thread without firing the occurrence again
But when listing finds no matching thread
Then the occurrence remains pending and retries its captured native launch identity
And later occurrences wait until the interrupted occurrence is resolved
```
<!-- change:restore-task-continuity -->
### UC-TT4: Recurring work continues after each run

```gherkin
Given a developer has an authorized recurring task
And the project permits automatic pickup
When an occurrence's run succeeds and its outcome is recorded
Then the next due occurrence wakes the same conversation that prepared the plan
But when a run reports an error that needs the developer's judgment
Then the task is held with that reason and the developer is notified
And no further occurrence runs until the developer resolves it
```

### UC-TT5: Recover scheduled work after an interrupted start

```gherkin
Given a developer's scheduled task reached the preparing conversation
And the runner lost the delivery reply
When the runner restarts with a later occurrence due
Then it recovers the original run in that conversation without a second execution
And the later occurrence waits for the first run's outcome
```
<!-- /planned-change:restore-task-continuity -->

### UC-TT6: Follow the computer's timezone

```gherkin
Given a developer's authorized recurring task has a cron schedule
When the computer's timezone changes
Then later recurring occurrences follow that computer's new local timezone and daylight-saving rules
And the task supplies no timezone override
```

<!-- planned:restore-task-continuity -->
### UC-TT7: Run an ordinary task on approval

```gherkin
Given a developer has a task with no schedule or dependencies and automatic pickup enabled
And the conversation that prepared the plan has settled
When the developer approves that plan
Then the first eligible pickup wakes that conversation to run the task
And after success further wake-ups leave the task delivered without another run
```
<!-- /planned:restore-task-continuity -->

## Known caveats

<!-- planned-change:restore-task-continuity -->
- A keyed thread prevents duplicate starts during recovery, but unconfirmed
  input can be delivered again. Task operations reconcile their external result;
  this is not an exactly-once side-effect guarantee.
<!-- change:restore-task-continuity -->
- A delivery receipt establishes no external effect. Reconcile an
  uncertain effect at its destination before continuing. A runtime and an
  outside service share no atomic completion guarantee.
<!-- /planned-change:restore-task-continuity -->

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/runtime/adapter](../runtime/adapter.md)
- [project/instrukt/spec/feature/runner/session-continuity](session-continuity.md)
- [project/instrukt/spec/feature/work/state-database](../work/state-database.md)
- [project/instrukt/spec/feature/runner/module-installation](module-installation.md)
