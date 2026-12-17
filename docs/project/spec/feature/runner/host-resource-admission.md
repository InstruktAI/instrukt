---
description: Synchronous, zero-LLM host-resource admission in the runner that reclaims owned disk, throttles unattended work-phase pickup, alerts the operator directly, and auto-resumes on recovery.
delivered_by: [disk-headroom-guard]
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

Disk headroom is the concrete ceiling active under this contract. CPU and RAM
throttling are not performed.

## Canonical fields

### Host-resource admission seam

- The runner evaluates host-resource ceilings synchronously before admitting
  new unattended `work`-phase autostart dispatches, alongside model and quota
  admission (`project/instrukt/spec/feature/runner/work-dispatch`).
- The critical path — measuring headroom, running owned mechanical
  reclamation, pausing or resuming unattended `work`-phase pickup, recording
  maintenance transitions, and sending direct operator alerts — runs entirely
  in deterministic code with zero LLM sessions spawned, so protection and
  alerting remain operational under provider quota exhaustion or tight disk
  (`general/policy/shared-machine-resources`).
- Future host ceilings attach to this same admission seam rather than adding
  separate guards (`project/instrukt/principle/one-home-per-concern`).

### Disk headroom measurement and threshold

- The disk headroom floor is configured globally through
  `runner.disk_headroom_floor`, never hard-coded to a single value, and
  defaults to 30 GiB with a +5 GiB recovery hysteresis band (recovery mark
  equal to floor + 5 GiB) to prevent flapping
  (`project/instrukt/spec/feature/configuration/layered-configuration`).
- The runner measures unprivileged available space synchronously across the
  instrukt home and every registered project volume, deduplicated by
  filesystem device so shared volumes are checked once per round.
- A monitored volume breaches the floor when its available space is strictly
  below the configured floor; it recovers once its available space reaches or
  exceeds the recovery mark.

### Mechanical self-reclamation before escalation

- When any monitored volume is below the configured floor, the runner runs
  owned mechanical reclamation first — idle todo worktrees, waiting submitted
  ad-hoc worktrees, and any admitted owned cleanup — and re-measures
  synchronously (`project/instrukt/spec/feature/runner/worktree-reclamation`,
  `general/policy/shared-machine-resources`).
- If self-reclamation brings every monitored volume to at least the configured
  floor, admission proceeds silently with no throttling, no maintenance
  obstruction event, and no operator alert.

### Admission backpressure and auto-resume

- When any monitored volume remains below the configured floor after owned
  self-reclamation, the runner pauses picking up new unattended `work`-phase
  autostart dispatches (`project/instrukt/spec/feature/runner/work-dispatch`).
- In-flight builds and running sessions are never killed or frozen; stopping
  a live build mid-flight frees no disk and risks corrupting active work
  (`general/policy/shared-machine-resources`).
- Standing agents, runner maintenance upkeep, and preparation (`prep`)
  continue unaffected while unattended `work`-phase pickup is paused.
- Once every monitored volume reaches or exceeds the recovery mark, the runner
  automatically resumes unattended `work`-phase autostart pickup. While
  throttled and between the floor and the recovery mark, unattended
  `work`-phase pickup stays paused to prevent flapping.

### Lifecycle transitions and direct operator alerting

- On a persistent breach after self-reclamation, the runner emits a
  deduplicated maintenance stalled transition once per breach episode
  (`project/instrukt/spec/feature/runner/maintenance-attention`) and routes a
  direct operator alert through the pure-code operator-alert consumer
  (`project/instrukt/spec/feature/runner/anomaly-notification`).
- The alert reports the affected volume, available GiB, configured floor GiB,
  and a bounded summary of the largest owned and project directories, carrying
  no secrets, credentials, or raw file contents
  (`sdlc/policy/security-awareness`).
- Repeated ticks while the breach persists publish no duplicate stalled
  transitions or duplicate alerts.
- When headroom crosses the recovery mark, the runner emits a deduplicated
  maintenance recovered transition once and clears the active breach state so
  a later breach is reported as a new episode.

## Use cases

### UC-HRA1: Recover disk headroom silently through owned reclamation

```gherkin
Given a computer's runner has disk headroom admission active with a configured floor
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

## Known caveats

- Only disk headroom is enforced under this contract; future host ceilings
  (such as RAM pressure) plug into the same admission seam when warranted.
- Because in-flight builds are neither killed nor frozen, an already-running
  build can continue consuming disk until it finishes.

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/runner/work-dispatch](work-dispatch.md)
- [project/instrukt/spec/feature/runner/worktree-reclamation](worktree-reclamation.md)
- [project/instrukt/spec/feature/runner/maintenance-attention](maintenance-attention.md)
- [project/instrukt/spec/feature/runner/anomaly-notification](anomaly-notification.md)
- [project/instrukt/spec/feature/configuration/layered-configuration](../configuration/layered-configuration.md)
- [project/instrukt/design/architecture/homes](../../../design/architecture/homes.md)
