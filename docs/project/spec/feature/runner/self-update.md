---
description: Channel-gated automatic binary self-update, service convergence, post-install health assessment, breaking-release hold with local platform-event handoff, and local update standing.
---

# Self-Update — Spec

## What it is

Self-update closes the automatic release loop on every installed computer
(development workstations, Raspberry Pi, and other hosts) so each machine
independently detects, applies, converges, assesses, or hands off `instrukt`
releases according to its configured global channel (`edge` or `stable`,
defaulting to `stable`; no third `nightly` channel) without requiring inbound
webhook ingress, an `events` listener, or a local `instrukt` development git
checkout.

Compatible updates apply automatically and atomically through the verified
binary release contract, converge services through the upgrade boundary, and
complete post-install health assessment without operator action. Breaking
`stable` releases never auto-install: the machine holds the release, keeps the
active release running, and emits a local platform event to activate its
standing `installation-inspector` agent on that machine.

## Canonical fields

### Direct release polling and decoupling

- On each runner wake (`instrukt tick` or `instrukt run`), the runner checks
  GitHub Releases directly for the machine's configured release channel
  (`project/instrukt/spec/feature/configuration/layered-configuration`),
  requiring no inbound webhook ingress, no `events` listener, and no local
  `instrukt` git checkout (`project/instrukt/design/architecture/homes`).
- Updating the installed binary is decoupled from any local development git
  checkout: updates always move through verified atomic binary installation for
  the computer's supported release target
  (`project/instrukt/spec/feature/distribution/release-installer`) without
  requiring a Rust toolchain on the host and without touching any local working
  tree.
- Self-update honors the deployment authority boundary
  (`project/instrukt/policy/deployment-authority`): development builds and
  isolated homes never overwrite the live machine installation or live home.

### Channel-gated admission and breaking-release hold

- **`edge` channel:** every newer green `main` rolling `edge` build whose
  verified build identity differs from the active release is admitted and
  applied automatically without operator action.
- **`stable` channel (default):** every published SemVer release strictly newer
  than the active release within the active release's compatibility series —
  patch releases within `0.x.*` while the active release is below `1.0`, and
  same-major releases from `1.0` onward, with no manual series pinning
  (`sdlc/policy/backward-compatibility-hygiene`) — is admitted and applied
  automatically without operator action.
- **Breaking `stable` release:** any published `stable` release that crosses
  the active release's compatibility series (a minor increase below `1.0`, or a
  major increase from `1.0` onward) is never auto-installed. The runner records
  the release as held, keeps the active release running, and emits a local
  platform event activating the machine's standing `installation-inspector`
  agent on that computer, including on hosts without a local `instrukt` git
  checkout (`project/instrukt/spec/feature/runner/procedure-standing-agent`).
  The hold clears once the held release (or a newer release) becomes active.

### Convergence, post-install assessment, idempotency, and failure preservation

- After replacing the installed binary atomically
  (`project/instrukt/spec/feature/distribution/release-installer`), automatic
  self-update converges services and any pending home migrations through the
  upgrade boundary (`project/instrukt/spec/feature/runner/module-installation`)
  and runs post-install health assessment automatically, recording the outcome
  in local update bookkeeping.
- Duplicate or replayed release signals for the active release or any older
  release are absorbed idempotently without re-installing or reversing
  convergence (`sdlc/policy/backward-compatibility-hygiene`).
- Any download refusal, checksum or runnable verification failure, or binary
  installation failure leaves the previously active binary intact and running
  and surfaces the failure visibly in local update standing (and through
  `project/instrukt/spec/feature/runner/anomaly-notification` when unattended).
- A post-replacement convergence or migration failure in `instrukt install`
  follows the upgrade boundary contract
  (`project/instrukt/spec/feature/runner/module-installation`,
  `project/instrukt/policy/deployment-authority`): it surfaces the failure
  visibly in local update standing (and unattended anomaly reporting) with any
  pre-migrate backup and the `instrukt install` repair boundary intact, without
  automatic binary or home-migration rollback.

<!-- planned:route-automation-anomalies-to-standing-owners -->
- A recorded failed stage stands only while that stage remains obstructed: a
  `poll` failure ends at the next answered poll; an `install` failure ends at an
  up-to-date poll or a later install assessed healthy; a `converge` or
  `assessment` failure ends only at a healthy local assessment re-run against
  the active release at each due pass while it stands, never at an up-to-date
  poll (`project/instrukt/spec/domain/runner`, Self-update). Local update
  standing and `instrukt events status` reflect this lifecycle, and persistent
  failed standing also wakes this computer's standing `installation-inspector`
  through `project/instrukt/spec/feature/runner/maintenance-attention` alongside
  `project/instrukt/spec/feature/runner/anomaly-notification`.
<!-- /planned:route-automation-anomalies-to-standing-owners -->

### Local update standing query (`runner → publication`)

- Runner owns the local-only, lock-free self-update standing query consumed
  verbatim by `project/instrukt/spec/feature/publication/instrukt-status`.
- Evaluating global channel configuration, active release identity, and local
  update bookkeeping without contacting GitHub Releases, the query reports the
  configured channel, active release, held breaking release (if any), and
  update/assessment standing, or a structured unreadable-state error if local
  bookkeeping cannot be read.
- Fleet membership channel advertisement uses the machine's configured release
  channel under `project/instrukt/spec/feature/runner/computer-fleet-compatibility`.

## Use cases

### UC-SU1: Automatically apply a compatible update on the configured channel

```gherkin
Scenario Outline: A computer detects a newer compatible release for its channel
  Given an operator's supported computer runs <active> on the <channel> channel with no webhook ingress, no events listener, and no local instrukt git checkout or Rust toolchain
  When periodic release polling observes <candidate> published for that channel
  Then the computer downloads and verifies the release for its platform and atomically replaces the installed binary without touching any local git working tree
  And services and home state converge through the upgrade boundary
  And post-install health assessment completes automatically and records the active release and healthy standing locally without operator action

  Examples:
    | channel | active                     | candidate                  |
    | edge    | 0.4.0+edge.aaaaaaaaaaaa    | 0.4.0+edge.bbbbbbbbbbbb    |
    | stable  | 0.4.1                      | 0.4.2                      |
    | stable  | 1.2.0                      | 1.3.0                      |
```

### UC-SU2: Absorb duplicate and older release signals idempotently

```gherkin
Given an operator's computer runs an active release on its configured channel
When periodic release polling observes the same active release again or an older release
Then no reinstall or downgrade occurs
And the active binary and converged services remain unchanged
```

### UC-SU3: Preserve the active binary and surface failure when an automatic update fails

```gherkin
Given an operator's computer on its configured channel detects a newer compatible release whose download, verification, or installation fails
When automatic self-update attempts to apply that release
Then the previously active binary remains intact and running
And the failure is surfaced visibly in local update standing
```

### UC-SU4: Hold a breaking stable release and hand it off to the local installation inspector

```gherkin
Scenario Outline: A stable computer detects a release crossing its compatibility series
  Given an operator's computer runs <active> on the stable channel with no webhook ingress and no local instrukt git checkout
  When periodic release polling observes published stable release <candidate>
  Then the computer does not install <candidate> automatically and keeps running <active>
  And local update standing records <candidate> as the held breaking release
  And a local platform event is emitted on that computer to activate its standing installation inspector

  Examples:
    | active | candidate |
    | 0.4.2  | 0.5.0     |
    | 1.3.0  | 2.0.0     |
```

## Known caveats

- The standing `installation-inspector` procedure's step-by-step upgrade
  choreography (reading release notes and `UPGRADING.md`, executing breaking
  steps in order, and asking a person only for human-only inputs) belongs to
  its published `sdlc` maintenance procedure rather than this software contract
  (`general/principle/intelligence-boundaries`).
- Deliberate downgrades across channels or older releases are never performed
  automatically; forward-migrated homes do not roll back automatically
  (`sdlc/policy/backward-compatibility-hygiene`).

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/configuration/layered-configuration](../configuration/layered-configuration.md)
- [project/instrukt/spec/feature/distribution/release-installer](../distribution/release-installer.md)
- [project/instrukt/spec/feature/runner/module-installation](module-installation.md)
- [project/instrukt/spec/feature/runner/procedure-standing-agent](procedure-standing-agent.md)
- [project/instrukt/spec/feature/runner/computer-fleet-compatibility](computer-fleet-compatibility.md)
- [project/instrukt/spec/feature/runner/anomaly-notification](anomaly-notification.md)
- [project/instrukt/spec/feature/publication/instrukt-status](../publication/instrukt-status.md)
- [project/instrukt/policy/deployment-authority](../../../policy/deployment-authority.md)
- [sdlc/policy/backward-compatibility-hygiene](../../../../domain/sdlc/policy/backward-compatibility-hygiene.md)
