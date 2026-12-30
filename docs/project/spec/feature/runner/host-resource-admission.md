---
description: Synchronous, zero-LLM host-resource admission in the runner that reclaims owned disk, throttles unattended work-phase pickup, alerts the operator directly, and auto-resumes on recovery.
---

# Host Resource Admission — Spec

## What it is

Host resource admission protects the computer's shared resources from silent
exhaustion during unattended background work without spending agent turns on
the critical path (`general/policy/shared-machine-resources`). It provides one
synchronous host-resource ceiling seam in the runner alongside existing
model and quota admission so future host ceilings (such as RAM pressure) plug
into the same home without introducing a second mechanism
(`project/instrukt/principle/one-home-per-concern`).


Two ceilings are active under this contract: disk headroom, which the runner
measures and restores itself, and the pressure the runtime reports on the
computer.


## Canonical fields

### Host-resource admission seam

- The runner evaluates host-resource ceilings synchronously before admitting
  new unattended `work`-phase autostart dispatches, alongside model and quota
  admission (`project/instrukt/spec/feature/runner/work-dispatch`).
- The decision, cleanup, maintenance transitions and operator delivery run
  without an agent turn, including when provider quota is exhausted.


### Pressure reported by the runtime

- Before the runner starts a todo it has not claimed yet, in any phase, it
  reads the room the runtime reports for the computer
  (`project/instrukt/spec/feature/runtime/adapter`). While that names pressure
  on processor, memory or disk (`elevated` or `severe`), or cannot be read,
  the todo waits unclaimed and is considered again on a later wake.
- The reading is made only when such a todo has a free place, and serves the
  whole wake.
- For admission it decides about new todos alone: claimed todos, running
  sessions, task runs, standing agents and maintenance go on.
- Separately from admission, the runner watches the runtime's processor and
  memory pressure grades for sustained overload over the runtime's standing
  pressure report while `instrukt run` is active (demanded by `instrukt install`
  for every computer running todos on a configured runtime,
  `project/instrukt/spec/feature/runner/module-installation`, so the standing
  watch stays connected whether or not another runtime client is subscribed),
  and via the wake's reading when running standalone `instrukt tick`:
  - Only the runtime's `severe` grade on processor or memory opens an overload
    episode — `elevated` blocks new todo pickup without waking an agent, and
    disk pressure keeps its dedicated `disk_headroom` route directly to the
    operator.
  - When processor or memory stays `severe` continuously for at least 3
    minutes, the runner records one deduplicated stalled maintenance transition
    (`instrukt.upkeep.host_pressure.stalled`,
    `project/instrukt/spec/feature/runner/maintenance-attention`) routed to the
    standing installation inspector on this computer, independent of the
    dispatch lock.
  - While the episode stays open — including across shifts between processor
    and memory, brief `elevated` periods, repeated wakes, and runner restarts —
    nothing further is emitted.
  - Once both processor and memory return to `none`, the runner closes the
    episode once (`instrukt.upkeep.host_pressure.recovered`). An unreadable or
    disconnected runtime neither opens nor closes an episode.
- A build computer applies both ceilings to itself before it takes a todo
  (`project/instrukt/spec/feature/runner/build-computers`).


### Disk headroom measurement and threshold

- The runner takes the floor and higher recovery mark from
  `project/instrukt/spec/feature/configuration/layered-configuration`.
- Each wake samples unprivileged available bytes on the home and every
  registered checkout present as a directory, once per device per sample.
  A confirmed missing checkout or non-directory is reported locally and
  skipped until it returns, regardless of project enablement.
- Incomplete measurements defer fresh unattended work-phase pickup.
  A confirmed low device still warrants reclamation. Uncertainty alone
  cannot open or clear an episode
  (`project/instrukt/spec/domain/runner`).

### Mechanical self-reclamation before escalation

- When any monitored volume is below the configured floor, the runner runs
  owned mechanical reclamation first — idle todo worktrees, waiting submitted
  ad-hoc worktrees, and any admitted owned cleanup — and re-measures
  synchronously (`project/instrukt/spec/feature/runner/worktree-reclamation`,
  `general/policy/shared-machine-resources`).
- With no episode open, a complete second sample at or above the floor
  on every device permits pickup without a disk transition or alert.
  During an episode the recovery mark applies even after cleanup.

### Admission backpressure and auto-resume

- When any monitored volume remains below the configured floor after owned
  self-reclamation, the runner pauses picking up new unattended `work`-phase
  autostart dispatches (`project/instrukt/spec/feature/runner/work-dispatch`).
- In-flight builds and running sessions are never killed or frozen.
- Standing agents, runner maintenance upkeep, and preparation (`prep`)
  continue unaffected while unattended `work`-phase pickup is paused.
- Once every monitored volume reaches or exceeds the recovery mark, the runner
  automatically resumes unattended `work`-phase autostart pickup. While
  throttled and between the floor and the recovery mark, unattended
  `work`-phase pickup stays paused to prevent flapping.

### Lifecycle transitions and direct operator alerting

- On a persistent breach after self-reclamation, the runner records one
  deduplicated stalled maintenance transition
  (`project/instrukt/spec/feature/runner/maintenance-attention`) and routes a
  direct pure-code operator alert
  (`project/instrukt/spec/feature/runner/anomaly-notification`) whose opaque
  references resolve locally through `instrukt events status`
  (`project/instrukt/spec/feature/runner/module-installation`).
- Repeated ticks while the breach persists publish no duplicate stalled
  transitions or duplicate alerts.
- When all devices reach or exceed the recovery mark, the runner records
  one recovered transition. A later breach starts a new episode.

## Use cases

### UC-HRA1: Recover disk headroom silently through owned reclamation

```gherkin
Given a computer's runner has disk headroom admission active with a configured floor
And no disk pressure episode is open
And a monitored volume's available space is below that floor
And owned mechanical reclamation can free enough space to restore available space to at least the floor
When the runner evaluates host-resource admission before unattended work-phase pickup
Then the runner reclaims owned regenerable storage and re-measures synchronously
And unattended work-phase pickup proceeds without pausing, emitting a maintenance obstruction, or alerting the operator
```

### UC-HRA2: Throttle unattended work pickup and alert the operator on persistent disk shortage

```gherkin
Given a computer's runner has disk headroom admission active with a configured floor
And a monitored volume's available space remains below that floor after owned mechanical reclamation
When the runner evaluates host-resource admission
Then in-flight builds and sessions continue undisturbed
And new unattended work-phase autostart dispatches pause while standing agents, maintenance, and preparation continue
And the runner records one deduplicated stalled maintenance transition for the breach episode
And the runner routes a direct pure-code operator alert naming the affected volume, available GiB, floor GiB, and a bounded summary of the largest owned and project directories without spawning an LLM
```

### UC-HRA3: Resume unattended work pickup automatically once disk headroom recovers

```gherkin
Given unattended work-phase autostart pickup is paused for a disk headroom breach
When the affected volume's available space stays between the floor and the recovery mark
Then unattended work-phase pickup remains paused and no duplicate breach event or alert is emitted
When every monitored volume's available space reaches or exceeds the recovery mark
Then unattended work-phase autostart pickup resumes automatically
And the runner records one deduplicated recovered maintenance transition for the episode
```

<!-- planned:wake-inspector-when-a-computer-stays-overloaded -->
### UC-HRA4: Wake the standing installation inspector once on sustained overload and once on recovery

```gherkin
Given a developer's computer runs with a runtime reporting host pressure and a standing installation inspector subscribed to overload obstructions
When processor or memory pressure reaches the severe grade briefly and returns to normal before the sustained threshold passes
Then no overload obstruction is recorded and the inspector is not woken
When processor or memory pressure stays at the severe grade continuously past the sustained threshold
Then one overload obstruction is recorded and the standing installation inspector is woken once
And while processor or memory remains under pressure — including across grade shifts and runner restarts — no further obstruction is recorded and the inspector is not woken again
When both processor and memory return to normal pressure
Then one recovery is recorded and the standing installation inspector is woken once
```
<!-- /planned:wake-inspector-when-a-computer-stays-overloaded -->

## Known caveats

- Because in-flight builds are neither killed nor frozen, an already-running
  build can continue consuming disk, processor, or memory until it finishes.
- On one-shot `instrukt tick` without a standing runner service, sustained
  overload detection relies on the runtime reporting when the severe grade
  began; if the runtime omits that timestamp, the standing remains unchanged.
- A failed local write defers fresh unattended work-phase pickup until a
  later wake can establish standing. Publication needs event transport.
  Notification also needs a working route. A full store can delay the alert
  (`project/instrukt/spec/feature/runner/event-transport`).

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/runner/work-dispatch](work-dispatch.md)
- [project/instrukt/spec/feature/runner/worktree-reclamation](worktree-reclamation.md)
- [project/instrukt/spec/feature/runner/maintenance-attention](maintenance-attention.md)
- [project/instrukt/spec/feature/runner/anomaly-notification](anomaly-notification.md)
- [project/instrukt/spec/feature/configuration/layered-configuration](../configuration/layered-configuration.md)
- [project/instrukt/design/architecture/homes](../../../design/architecture/homes.md)
