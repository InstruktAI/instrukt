---
description: Authorized task due times, missed-run policy and OS-supplied runner wake-ups.
visibility: internal
---
# Task Timing — Spec

## What it is

A developer can have a prepared task run once as soon as it is eligible,
at a specified time or on a recurring schedule. The runner decides which
occurrence is due at a wake-up.

## Canonical fields

### Task and schedule

An absent schedule means one run at the first eligible pickup. Approval
may precede or follow delivery of the last prerequisite. Neither waiting
for the other nor missing a wake-up expires that opportunity. There is no
missed instant to skip. The recorded schedule stays absent.

An explicit schedule adds the following timing constraints. All three
forms use the same pickup and continuation path
(`project/instrukt/spec/feature/runner/work-dispatch`).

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

A run can end before its wake was sent, as when the preparing session acts
on the approval itself. Such a wake, and one whose todo ended or is no longer
recorded, is settled once: it keeps the reason it was not delivered and holds
back no later input of that session. A wake stays pending while its run is
outstanding, and while the todo is recorded on another computer.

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

### Scheduled intake

For nightly product feedback, the shared wake-up selects the latest
nightly occurrence since the preceding wake, catching up once. Without
a preceding wake only the current minute is eligible. Both scheduled ticks
and the running service use that decision. The due work is a bounded
mechanical intake pass on the reacting computer. It has no prepared task
or preparer to wake. The broker owns pending work across interruptions
(`project/instrukt/principle/one-home-per-concern`,
`project/instrukt/spec/domain/runner`).

### Scheduled procedures

On each runner wake (`instrukt tick` and `instrukt run`'s periodic wake),
whenever `runner.runtime` is configured, the runner evaluates every enabled
(`enabled: true` or omitted) entry that declares a `schedule` in each admitted
company home's committed `company.yaml` `procedures` map
(`project/instrukt/spec/feature/configuration/company-homes`), independently of
`modules.todos` and `runner.autostart`. Entries with `enabled: false` and
subscription-only entries without `schedule` are skipped without firing.
Advisory `default_schedule` frontmatter on procedure snippets never triggers
evaluation on its own; only explicit committed entries in `company.yaml` run.

- **Home and timezone resolution.** Each entry executes in its declaring
  company home `company:<name>` (`~/.instrukt/companies/<name>/`) and evaluates
  its five-field cron `schedule` in that company's committed `company.yaml`
  `timezone` (falling back to the host computer's local timezone when omitted),
  with that timezone's daylight-saving rules.
- **Due-time, catch-up, and event emission.** Scheduled company procedures
  share the same five-field cron evaluator, 60-second on-time window, 366-day
  lookback, `catch_up: once | skip` (default `once`), and `INSTRUKT_NOW` clock
  override as task timing, selecting the latest due occurrence since the
  preceding wake-up row in `state/instrukt.db` — or only the current on-time
  minute when no preceding wake exists — matching Scheduled intake so newly
  enabled or resumed procedures never backfill past occurrences and no
  per-procedure occurrence table is introduced. In the wake transaction, the
  runner appends one declared `state` event
  (`project/instrukt/spec/feature/runner/event-envelope`) per due scheduled
  entry (`runner.company_procedure_due`, subject `job:<company>/<entry_key>`)
  with origin `company:<name>` and deterministic occurrence identity over
  `(entry key, canonical procedure ID, company:<name>, scheduled UTC occurrence)`,
  carrying the company slug, entry key, canonical procedure ID, optional role
  override, scheduled UTC occurrence, resolved timezone, local wall-clock time,
  and catch-up status. Keying subject by `job:<company>/<entry_key>` scopes
  state-event supersession per entry so two entries targeting the same
  procedure never cancel each other on the same wake. Routing to the matching
  procedure's standing responsibility and superseding any older still-undelivered
  state event belong to
  `project/instrukt/spec/feature/runner/procedure-subscription-routing`,
  `project/instrukt/spec/feature/runner/procedure-standing-agent`, and
  `project/instrukt/spec/feature/runner/procedure-event-delivery`
  (`project/instrukt/principle/one-home-per-concern`).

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

### UC-TT6: Follow the computer's timezone

```gherkin
Given a developer's authorized recurring task has a cron schedule
When the computer's timezone changes
Then later recurring occurrences follow that computer's new local timezone and daylight-saving rules
And the task supplies no timezone override
```

### UC-TT7: Run an ordinary task on approval

```gherkin
Given a developer has a task with no schedule or dependencies and automatic pickup enabled
And the conversation that prepared the plan has settled
When the developer approves that plan
Then the first eligible pickup wakes that conversation to run the task
And after success further wake-ups leave the task delivered without another run
```

### UC-TT8: Evaluate configured company scheduled procedures in the company timezone independently of todos

```gherkin
Scenario Outline: Evaluate a company's configured scheduled procedure in its timezone
  Given a company home with todos disabled declares a scheduled procedure in committed company settings with <state> and <policy> missed-run policy
  And the company's committed settings declare a valid IANA timezone different from the host timezone
  And runner.runtime is configured
  When a runner wake arrives <timing>
  Then <outcome>

  Examples:
    | state    | policy | timing                                                           | outcome                                                                              |
    | enabled  | once   | at the scheduled minute in the company timezone                  | one scheduled due state event is emitted for that procedure and company home         |
    | enabled  | once   | after several occurrences passed in the company timezone         | one catch-up scheduled due state event is emitted for that procedure and company home |
    | enabled  | skip   | after several occurrences passed in the company timezone         | no scheduled due event is emitted for the missed runs                                |
    | disabled | once   | at the scheduled minute in the company timezone                  | no scheduled due event is emitted while paused                                       |
```

### UC-TT9: Run an authorized scheduled task prepared by a delivered todo's former owner and surface a refused reservation

```gherkin
Given a developer's conversation previously owned a todo that has since been delivered
And that same conversation directly wrote and recorded human approval for a recurring task
When the task's occurrence becomes due
Then the runner reserves and wakes that conversation without conflicting with the delivered todo's retained binding
And the conversation records the task outcome and continues on subsequent due occurrences
But when a due task's reservation is refused because its preparer still holds a live conflicting assignment on another active todo
Then the runner surfaces the obstruction through runner attention rather than failing silently in logs
```

## Known caveats

- A delivery receipt establishes no external effect. Reconcile an
  uncertain effect at its destination before continuing. A runtime and an
  outside service share no atomic completion guarantee.

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/runtime/adapter](../runtime/adapter.md)
- [project/instrukt/spec/feature/runner/session-continuity](session-continuity.md)
- [project/instrukt/spec/feature/work/state-database](../work/state-database.md)
- [project/instrukt/spec/feature/runner/module-installation](module-installation.md)
