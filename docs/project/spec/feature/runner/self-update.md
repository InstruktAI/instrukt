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
webhook ingress or an `events` listener. Published releases are the baseline
for every computer and the sole path for hosts without a local `instrukt`
checkout or Rust toolchain; on `edge` machines with an adopted local checkout
and toolchain, canonical `main` commits ahead of published `edge` are built
and installed locally after Linux CI succeeds for that commit.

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
- Published releases remain the baseline and fallback: hosts without a local
  `instrukt` git checkout or Rust toolchain, and all hosts on the `stable`
  channel, update exclusively through verified atomic binary installation
  (`project/instrukt/spec/feature/distribution/release-installer`) without
  touching any local working tree.
- On an `edge` host with an adopted local `instrukt` git checkout and a Rust
  toolchain, when canonical `main` advances ahead of both the active binary
  and the latest published `edge` release, the runner waits for green Linux CI
  on that exact commit. Missing, pending, failed or unavailable results defer
  local compilation and leave published fallback eligible. A malformed CI
  response shows as an obstruction in local update standing when no published
  update applies. The runner builds the verified revision locally without
  running tests (never a pull request, feature branch, or uncommitted tree)
  and installs it through the same
  `instrukt install` convergence and post-install assessment boundary.
- Self-update honors the deployment authority boundary
  (`project/instrukt/policy/deployment-authority`): ad-hoc development builds and
  isolated homes never overwrite the live machine installation or live home;
  only CI releases and runner-built canonical `main` installs converged through
  `instrukt install` are admitted.

### Channel-gated admission and breaking-release hold

- **`edge` channel:** every newer green `main` rolling `edge` build whose
  verified build identity differs from the active release is admitted and
  applied automatically without operator action.
- **`edge` local checkout ordering and fallback:** a locally built binary from
  canonical `main` carries a build identity that distinguishes it from published
  `edge` builds and orders it against them along canonical `main` history. A
  machine running a local build ahead of the latest published `edge` build is
  never downgraded to that older published build; once a published `edge` build
  reaches or supersedes the active local build's `main` commit, the machine
  adopts the published `edge` build normally. When a local checkout build
  fails, the previously active binary remains intact and
  running, the failure is surfaced in local update standing, and newer
  published `edge` releases (not older than the active binary) remain eligible
  as fallback.
- **Present checkout with ineligible hooks:** on an `edge` host with a Rust
  toolchain and a present registered local `instrukt` checkout that fails
  local-build eligibility solely because one or more required hook sections
  are absent, outdated, damaged, or non-executable, self-update does not
  silently treat the host as checkout-less. It makes no canonical Git fetch,
  leaves the checkout working tree untouched, surfaces the condition as a
  local `install` obstruction in local update standing (naming the affected
  hooks, their state, and the repair remedy including `instrukt hooks install`),
  and keeps newer published `edge` releases eligible as fallback. Hosts without
  a Rust toolchain or without a present matching checkout remain cleanly
  published-only. Once the hooks are current and executable again, a later due
  pass admits the checkout normally and clears the obstruction.
<!-- planned-change:numbered-release-per-platform -->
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
<!-- change:numbered-release-per-platform -->
- **`stable` channel (default):** only published non-draft, non-prerelease
  SemVer releases carrying both `SHA256SUMS` and an uploaded archive for this
  computer's target are eligible. Among eligible releases strictly newer than
  the active release within the active release's compatibility series — patch
  releases within `0.x.*` while the active release is below `1.0`, and
  same-major releases from `1.0` onward, with no manual series pinning
  (`sdlc/policy/backward-compatibility-hygiene`) — the highest release is
  admitted and applied automatically without operator action. A newer release
  published for other platforms only (such as Linux before macOS joins) is
  skipped without error until this computer's target joins it.
- **Breaking `stable` release:** any eligible published `stable` release
  carrying this computer's target that crosses the active release's
  compatibility series (a minor increase below `1.0`, or a major increase from
  `1.0` onward) is never auto-installed. The runner records the release as
  held, keeps the active release running, and emits a local platform event
  activating the machine's standing `installation-inspector` agent on that
  computer, including on hosts without a local `instrukt` git checkout
  (`project/instrukt/spec/feature/runner/procedure-standing-agent`). A breaking
  release lacking this computer's target is not held until that target joins.
  The hold clears once the held release (or a newer release) becomes active.
<!-- /planned-change:numbered-release-per-platform -->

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
- On macOS, every live binary replacement — both locally built canonical `main`
  candidates and downloaded published `edge` or `stable` releases — satisfies
  the stable code-identity signing and verification contract in
  `project/instrukt/spec/feature/distribution/release-installer` before atomic
  swap. A signing readiness failure on an existing live signing store blocks a
  local checkout build during cheap host preflight (retried automatically once
  repaired) and any signing or signature-verification failure preserves the
  previously active binary and surfaces the installation obstruction in local
  update standing without suppressing the commit as a build failure.
  Isolated test destinations and development builds never access or mutate the
  live signing store.
- A post-replacement convergence or migration failure in `instrukt install`
  follows the upgrade boundary contract
  (`project/instrukt/spec/feature/runner/module-installation`,
  `project/instrukt/policy/deployment-authority`): it surfaces the failure
  visibly in local update standing (and unattended anomaly reporting) with any
  pre-migrate backup and the `instrukt install` repair boundary intact, without
  automatic binary or home-migration rollback.

- A recorded failure remains visible until its stage recovers. An answered
  poll clears a poll failure. An install failure clears when a pass finds
  no update due from either applicable source or a replacement assesses
  healthy. An unchanged release alone cannot clear a local build failure.
  Convergence and assessment failures require a healthy local reassessment,
  attempted each due pass. Local standing and `instrukt events status`
  reflect recovery. Persistent failure also reaches the standing installation
  inspector through `project/instrukt/spec/feature/runner/maintenance-attention`.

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

### UC-SU5: Build and install Linux-verified canonical main from a local checkout on edge

```gherkin
Given an operator's computer on the edge channel holds an adopted local instrukt checkout and a Rust toolchain
And canonical main has a commit newer than both the active binary and the latest published edge release
When periodic self-update confirms successful Linux CI for that exact commit
Then the computer builds that revision locally without running tests or modifying any working tree or branch
And installs it atomically and converges services and home state through the upgrade boundary
And post-install health assessment completes automatically and records the active local build and healthy standing
```

### UC-SU6: Preserve a newer local build against older published edge and rejoin edge when it catches up

```gherkin
Given an operator's computer on the edge channel runs a local build from a canonical main commit ahead of the latest published edge release
When periodic release polling observes that older published edge release
Then no downgrade occurs and the active local build remains running
When a later published edge release reaches or supersedes the active local build's canonical main commit
Then the computer installs that published edge release and converges through the upgrade boundary
```

### UC-SU7: Fall back to published edge when a local checkout build fails

```gherkin
Given an operator's computer on the edge channel detects a newer canonical main commit whose local build fails
When self-update attempts the local checkout build
Then the previously active binary remains intact and running
And the local build failure is surfaced visibly in local update standing
And newer published edge releases remain eligible as fallback
```

### UC-SU8: Surface local-build hook ineligibility without silently staying published-only

```gherkin
Given an operator's computer on the edge channel has a Rust toolchain and a present registered local instrukt checkout whose required instrukt hook section is absent
And canonical main is ahead of the active binary
When periodic self-update evaluates local-build eligibility
Then no canonical git fetch or local build runs and the checkout working tree remains unchanged
And local update standing records a local install obstruction naming the missing hook section and the `instrukt hooks install` remedy
And newer published edge releases remain eligible as fallback
When the missing hook section is restored and a later due pass runs
Then the checkout regains local-build eligibility and the obstruction clears
```

<!-- planned:numbered-release-per-platform -->
### UC-SU9: Skip stable releases lacking this platform's build and adopt them once they join

```gherkin
Given an operator's supported computer runs a stable release
And a newer compatible stable release carries a verified build for this computer's platform while an even newer compatible or breaking stable release carries only other platforms' builds
When periodic release polling evaluates published stable releases
Then the computer installs the newest compatible release carrying its platform without recording a failure or holding an unavailable breaking release
When the newer release later gains a verified build for this computer's platform and the next due poll runs
Then the computer applies or holds that release according to its compatibility series
```
<!-- /planned:numbered-release-per-platform -->

## Known caveats

- The standing `installation-inspector` procedure's step-by-step upgrade
  choreography (reading release notes and `UPGRADING.md`, executing breaking
  steps in order, and asking a person only for human-only inputs) belongs to
  its published `general` maintenance procedure rather than this software
  contract (`general/principle/intelligence-boundaries`).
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
