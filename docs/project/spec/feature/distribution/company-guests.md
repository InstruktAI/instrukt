---
description: The hosting scripts — set up a company's isolated Linux guest from one repeatable command, prove its isolation before any secret enters it, and alert the operator when a hosted guest stops working.
---
# Company Guests — Spec

## What it is

The scripts and profiles in this repository's `hosting/` folder. An operator
runs them from a checkout on a host box to set up one company's guest, to
prove that it is isolated, and to be told when a hosted guest stops working.
They are part of neither the `instrukt` binary nor a release. The boundary
they realize is `project/instrukt/design/architecture/company-hosting`'s. The
operator's steps around them are `ops/procedure/hosting`'s.

| File in `hosting/` | Runs on | Purpose |
| --- | --- | --- |
| `provision-guest.sh` | host box | Creates the guest when it is absent, inspects its configuration, sets it up and proves its isolation |
| `bootstrap-guest.sh` | guest | Installs what the guest lacks and runs the proof |
| `lima-*.yaml`, `incus-*.yaml` | host box | What every guest shares, and each profile's size |
| `fleet.schema.json`, `fleet.example.json` | host box | The fleet manifest's shape, with an example |
| `fleet-smoke.sh` and its systemd and launchd units | host box | The recurring check of the guests on one host box |
<!-- planned:company-guest-application-lifecycle -->
| `guest-app.sh`, `app-declaration.schema.json`, `app-package.schema.json` | guest | Operator-controlled deployment, unprivileged supervision, hybrid encrypted credential custody, backup/migration hooks, redacted alerts, and retirement for versioned external company applications (`project/instrukt/spec/feature/distribution/company-guest-applications`) |
<!-- /planned:company-guest-application-lifecycle -->

## Canonical fields

### Setting up a guest

- One command names the company's slug and a profile, and is the same for a new
  guest and a live one. It uses Lima on macOS and Incus on Linux. On Linux the
  guest is a virtual machine where the host offers KVM, and an unprivileged
  container where it does not.
- Set-up installs only what is missing. It leaves installed versions to each
  tool's own updates, and leaves configuration, secrets, sign-ins and running
  services as they are.
- It installs the operating system baseline with unattended security updates,
  the private-network client, `cloudflared`, `instrukt`, the T3 runtime and the
  chosen agent CLIs. It takes no secret, signs in to nothing and starts neither
  `instrukt` nor T3 nor a tunnel, so it also prepares the destination of a
  migration (`ops/procedure/migration`).
- It sets `installation.guest` in the guest's global configuration before the
  first install or sync
  (`project/instrukt/spec/feature/configuration/layered-configuration`), and
  the release channel chosen on the command line when it creates that
  configuration. A release that cannot hold the marker stops the set-up.

| Profile | For | Adds |
| --- | --- | --- |
| `assistant` | Company chat, connected services and webhooks | Nothing; no Docker daemon and no build tools |
| `builder` | Building software, or stranger-facing jailed procedures (`project/instrukt/spec/feature/runner/procedure-isolation`) | Its own Docker daemon, build tools and a larger size |

### Proving isolation

A guest cannot attest its own isolation, so the proof has two halves, and
either one failing fails the command:

- **The host inspects** the guest's effective configuration: its own disk, one
  isolated network, and no host folder, host socket or port forward.
- **The guest tries.** Every mounted filesystem is a kernel filesystem or the
  guest's own disk; what the proof does not recognize fails. No host socket or
  agent is forwarded. Every address the host box holds, at each port its
  runtime listens on, and every running sibling guest is unreachable. An address
  the guest holds itself leads to no one else and is reported as skipped. An
  `assistant` guest has no Docker daemon, and a `builder` guest runs a
  container on its own.

A check that could pass without showing anything is refused or fails: the
command needs a port that something on the host box answers, and the internet
has to answer from the guest before an unanswered address counts. The proof can
be repeated alone at any time.

### The fleet manifest

One file per operator lists the company guests the operator hosts. Its fields
are `hosting/fleet.schema.json`'s. A machine absent from it is not a company
guest, so no rollout, notice or check reaches it. It names where a guest's
backup key is escrowed and never holds the key. A guest marked suspended stays
listed and is skipped.

### Watching the guests

On a timer, a host box checks its own guests from the manifest: each guest is
running, host and guest have disk headroom, the guest's T3 answers over the
operator's link, and the guest's offsite backup is current as the guest's own
`instrukt status` reports it
(`project/instrukt/spec/feature/runner/home-backup`).

- What cannot be read counts as failed. A manifest that cannot be read, or that
  names no guest on this host box, is itself a failure.
- A stopped guest is reported as that alone.
- A failure is one operator alert for as long as it lasts, and a new alert when
  it returns after passing. Delivery is
  `project/instrukt/spec/feature/runner/anomaly-notification`'s.
- The check uses no model. It keeps only the moment each present failure was
  first seen.

<!-- planned:company-guest-application-lifecycle -->
- When a non-suspended guest entry in the fleet manifest declares optional
  expected `apps` (`name` and `maxAgeSeconds`), the check also inspects each
  expected application's system timer and redacted `standing.json` inside that
  running guest, alerting once per episode if the application is missing,
  disabled, unreadable, or stale past its freshness threshold
  (`project/instrukt/spec/feature/distribution/company-guest-applications`).
  Stopped guests still report stopped alone, and suspended guests remain
  skipped.
<!-- /planned:company-guest-application-lifecycle -->

## Use cases

### UC-CG1: An operator sets up a company's guest and can safely repeat it

```gherkin
Given an operator on a host box without a guest for the company
When they set up a guest for the company with the assistant profile
Then the guest holds instrukt, the runtime and the agent tools the company uses
And instrukt on the guest knows it is a company guest
And the operator is told that the guest's isolation is proven
Given the company has since changed its settings, stored a secret and signed in its agent tools
When the operator sets up the same guest again
Then the operator is told that the guest's isolation is proven
And the settings, the secret and the sign-ins are as the company left them
```

### UC-CG2: An operator is told not to trust a guest that is not isolated

```gherkin
Given a company's guest from which the host box's runtime can be reached
When the operator sets up the guest or repeats its isolation proof
Then the operator is told what the guest could reach
And that no company secret may be admitted
And the command fails
```

### UC-CG3: An operator is alerted once when a company's guest stops working

```gherkin
Given a host box whose guests are listed in the operator's fleet manifest
And one of the guests has stopped
And another is marked suspended
When the host box checks its guests repeatedly
Then the operator is alerted once that the stopped guest is not running
And nothing is reported about the suspended guest or the guests that work
When the guest has worked again and later stops again
Then the operator is alerted again
```

## Known caveats

- **On macOS the host carries the guest's traffic.** Lima on Apple's
  virtualization forwards a guest's connections through the host, so a guest
  reaches what the host box itself reaches, apart from the host's loopback
  addresses. A host runtime listening on every address is reachable and fails
  the proof. The host box's own private-network access is reachable too, and
  is limited where that network's access rules are kept
  (`ops/procedure/hosting`).
- **A proof describes one moment.** Joining a private network adds a route the
  earlier proof has not seen, and a sibling created later was not tried.
- **A host box that is down reports nothing.** The check runs on the machine it
  would have to report.

## See Also

- [project/instrukt/spec/domain/distribution](../../domain/distribution.md)
- [project/instrukt/design/architecture/company-hosting](../../../design/architecture/company-hosting.md)
- [project/instrukt/adr/0005-per-company-linux-guest-isolation](../../../adr/0005-per-company-linux-guest-isolation.md)
