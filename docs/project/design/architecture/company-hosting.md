---
description: Company hosting architecture — uniform Host Box to per-company isolated Linux guest topology, variable virtualization targets, network and egress isolation, remote operator and owner access, and portable three-part guest state.
---

# Company Hosting — Design

## Required reads

- [project/instrukt/design/architecture/overview](overview.md)

## Purpose

Defines how hosted companies are isolated on a host box, reached by operators and technical company owners, and moved between host boxes without changing the company's operational model. Every host box — an operator workstation, a company owner's own machine, or a cloud server — runs one full, isolated Linux guest per hosted company, and every guest runs an ordinary single-company `instrukt` installation.

## Inputs/Outputs

### Deployment-target matrix

The guest environment inside is fixed (standard Debian/Ubuntu Linux with systemd, native Docker, `instrukt`, local NATS, the selected runtime, agent programs, and private overlay networking). Only the host box's virtualization backend varies by deployment target:

| Host box target | Guest backend | Isolation boundary | Native Docker inside guest | Notes |
| --- | --- | --- | --- | --- |
| Apple Silicon macOS host (e.g. Mac Mini) | Linux VM on Apple `Virtualization.framework` (`Lima` or `OrbStack`) | Separate Linux kernel and filesystem per company | Yes | Native arm64 speed; ideal for 2–4 concurrent companies per machine. |
| Bare-metal or nested-KVM Linux host | Incus VM (KVM) | Separate Linux kernel and filesystem per company | Yes | Full hardware virtualization; identical operational shape to macOS VMs. |
| Non-nested Linux cloud VPS | Incus unprivileged system container (`security.nesting=true`) | User-namespace OS/filesystem confinement per company | Yes | Runs full systemd and nested Docker without requiring nested KVM. |

### Guest state boundary

A company guest holds all irreplaceable company state inside itself, partitioned into three portable roots plus git-governed and regenerable directories:

| Root inside guest | Contents | Portability mechanism |
| --- | --- | --- |
| `~/.instrukt/` | `instrukt.yaml`, `agents.yaml`, `secrets.env`, `state/instrukt.db`, optional `state/history.db`, and company home local state under `companies/<slug>/` | `instrukt backup run` / `instrukt backup restore` (`project/instrukt/spec/feature/runner/home-backup`). |
| Runtime data directory (e.g. `~/.t3/userdata`) | Runtime projects, threads, server keys, and local runtime database | Consistent archive copy taken while the runtime service is stopped (or snapshotted cleanly). |
| Provider CLI login directories (e.g. `~/.claude`, `~/.codex`) | Per-company BYOS OAuth sessions and agent-program settings | Archive copy preserving owner-only permissions (`0700`/`0600`). |
| Git repositories (`~/.instrukt/companies/<slug>/`, `projects/`) and installed binaries | Committed company knowledge, project checkouts, Docker, `instrukt`, runtime, agent CLIs | Re-cloned from git remotes and reinstalled by the guest bootstrap; never copied in state archives. |

### Access surfaces

- **Company members:** Reach the company's agents solely through the company's declared business chat connectors (such as Slack Socket Mode) and cloud company skills.
- **Operator:** Links every company guest across any host box into one runtime UI over a private authenticated network (such as Tailscale with per-guest runtime endpoint authentication).
- **Optional technical company owner:** Links their own personal client account (such as `t3 connect`) directly into their own company guest alone; that link exposes neither the host box nor any sibling company guest.

## Invariants

- **One guest per company, one company per guest:** Two isolated companies never share a Linux guest, `state/instrukt.db`, `agents.yaml`, `secrets.env`, runtime server, Docker daemon, or provider login (`sdlc/policy/security-awareness`: isolate components so a compromise in one cannot reach others).
- **No multi-tenant container orchestrator in `instrukt`:** Inside a guest, `instrukt` runs unmodified as a single-host installation. Guest provisioning, resource limits, and egress policy belong to the host box's virtualization and network layer.
- **Per-guest authentication and egress isolation:** Every published guest runtime port requires per-guest authentication, and credentials never enter logs or diagnostics. Guest egress policy blocks reaching host-bound runtime ports and sibling guests' published endpoints.
- **Same operational shape on every host box:** A trial company on an operator's Mac Mini, a multi-company owner's Mac Mini, and a cloud host box all run the identical guest layout, so migrating a company changes only the host box, never the company model.
- **Architecture-independent migration via state bundle:** Restoring the three portable roots onto a freshly bootstrapped guest works across CPU architectures (`arm64` <-> `x86_64`); raw VM disk cloning is valid only between matching host backends and architectures.
- **In-guest trust boundary:** Inside one company's guest, that company's agents share the guest's OS user and can read that company's own files; the guest boundary isolates companies from each other and from the host, and is not confinement for agents answering people outside the company.

## Primary flows

### Provisioning a company guest on a host box

1. Select the host box backend from the deployment-target matrix and allocate bounded CPU, memory, and disk limits for the guest.
2. Create a fresh Debian/Ubuntu guest with systemd and native Docker enabled, and configure host egress rules blocking host runtime ports and sibling guest endpoints.
3. Bootstrap the guest with `instrukt`, local NATS, the selected runtime, agent CLIs, and private overlay networking, and register the guest's authenticated runtime link for the operator.
4. Sign the company's agent programs in once under the company's own model accounts, adopt and onboard the company home inside the guest (`general/procedure/company/onboarding/overview`), and configure offsite `instrukt backup`.

### Migrating or splitting off a company to another host box

1. Verify every git checkout inside the source guest has committed and pushed its work, and prepare a fresh bootstrapped guest on the destination host box.
2. Snapshot `~/.instrukt/` with `instrukt backup run`, stop the source guest's runner and runtime cleanly to prevent concurrent writes or duplicate connector replies, and transfer the runtime data directory and provider CLI login directories with preserved owner-only permissions.
3. Restore `~/.instrukt/` with `instrukt backup restore`, place the runtime data and provider logins in the destination guest, re-clone the company home and project repositories, and run `instrukt install` + `instrukt install --check`.
4. Start the destination guest, verify connectors reconnect, update the operator's remote runtime link, prove one live company interaction, and only then retire the source guest.

## Failure modes

- **Dual-active connector split-brain:** Starting the destination guest while the source guest's connectors are still running causes both guests to answer the same company workspace. Always stop the source guest's runner before starting the destination guest.
- **Non-nested cloud VPS attempting KVM VM:** Creating an Incus VM on a cloud VPS without `/dev/kvm` fails at launch. Use an Incus unprivileged system container with `security.nesting=true`, or move to a bare-metal/nested-KVM host.
- **Raw VM image moved across architectures:** Exporting an `arm64` Mac Mini VM disk to an `x86_64` cloud host fails to boot. Use the state-bundle migration flow across architectures.
- **Uncommitted git work left in source guest:** State-bundle migration omits git working trees and re-clones from remotes, losing unpushed local branches or dirty files unless verified and pushed before cutover.
- **Missing egress isolation on shared host:** Leaving host-loopback or sibling-guest runtime ports reachable from inside a guest allows a compromised process in one company guest to probe another guest's runtime endpoint; enforce egress blocks alongside per-guest endpoint authentication.
- **Leaked environment credentials or private topology:** Committing hostnames, private IPs, Tailscale addresses, or runtime pairing tokens into logs or repositories breaks repository privacy (`sdlc/policy/security-awareness`). Keep all credentials in owner-only secret stores and private entry flows.

## See Also

- [project/instrukt/adr/0005-per-company-linux-guest-isolation](../../adr/0005-per-company-linux-guest-isolation.md)
- [project/instrukt/spec/domain/company](../../spec/domain/company.md)
- [project/instrukt/spec/feature/configuration/company-homes](../../spec/feature/configuration/company-homes.md)
- [project/instrukt/spec/feature/runner/home-backup](../../spec/feature/runner/home-backup.md)
- [project/instrukt/spec/feature/runtime/t3](../../spec/feature/runtime/t3.md)
