---
description: Company hosting architecture — uniform Host Box to per-company isolated Linux guest boundary, component ownership across instrukt contexts, network and filesystem isolation invariants, history-catalog scope, and architectural failure modes.
---

# Company Hosting — Design

## Required reads

- [project/instrukt/design/architecture/overview](overview.md)

## Purpose

Defines `instrukt`'s architectural boundary with host-box company isolation: how each hosted company runs unmodified single-company `instrukt` inside an independently isolated Linux guest, which responsibilities stay in `instrukt` versus the external host virtualization layer, and how existing `instrukt` contexts (`company`, `configuration`, `runner`, `runtime`) interact with isolated guests. Step-by-step backend selection, provisioning, verification, and migration mechanics live in `general/procedure/company/hosting` and `general/procedure/company/migration`.

## Inputs/Outputs

### Ownership boundary between host box and `instrukt`

| Concern | Owner | Contract |
| --- | --- | --- |
| Guest lifecycle, isolation boundary, resource quotas, egress policy, private overlay network | Host box virtualization and network layer (`general/procedure/company/hosting`) | One isolated Linux guest per company; zero host filesystem mounts into guests; egress blocked from host runtime ports and sibling guest endpoints; native container runtime verified before admitting software-building workloads. |
| Single-company runtime execution, connectors, knowledge proposals, local NATS, home backup | Unmodified `instrukt` inside the company guest | Standard single-host `instrukt` home (`~/.instrukt/`) holding that company's `instrukt.yaml`, `agents.yaml`, `secrets.env`, `state/instrukt.db`, optional `state/history.db`, and company home checkout (`project/instrukt/spec/feature/configuration/company-homes`, `project/instrukt/spec/feature/runner/home-backup`). |
| Operator visibility and optional technical company-owner access | Runtime adapter remote peer-linking (`project/instrukt/spec/feature/runtime/adapter`, `project/instrukt/spec/feature/runtime/t3`) | Per-guest authenticated runtime endpoint exposed only over host loopback or operator private overlay (`t3 environment link`); optional technical owner account linked directly to that guest alone (`t3 connect`). |
| Host-side cross-company history catalog (`UC-HI5`) | `company` host catalog + `runner` read-only history search (`project/instrukt/spec/domain/company`, `project/instrukt/spec/feature/runner/history`) | Enumerates only locally accessible confined company homes on the current host; independently hosted guests hold their own `state/history.db` inside each guest with no shared multi-tenant company search bus, and remote guests reached only over runtime peer links are searched inside each guest rather than via the host catalog. |
| Host-to-host company migration | Operator playbook (`general/procedure/company/migration`) composing `project/instrukt/spec/feature/runner/home-backup` | Single quiesced cutover transferring `~/.instrukt/`, runtime data, and provider CLI logins onto a freshly bootstrapped guest (or same-arch/same-backend quiesced clone) with zero dual-active connector overlap. |

## Invariants

- **One guest per company, one company per guest:** Two isolated companies never share a Linux guest, `state/instrukt.db`, `agents.yaml`, `secrets.env`, runtime server, Docker daemon, or provider login (`sdlc/policy/security-awareness`: isolate components so a compromise in one cannot reach others).
- **Host filesystem and kernel/namespace confinement:** Every admitted guest configuration must prohibit host filesystem mounts and host-agent forwarding into the guest. Dedicated-VM targets (Lima on Apple Silicon macOS with `mounts: []`, Incus VM on bare-metal/nested-KVM Linux) enforce separate kernel and filesystem boundaries; Incus unprivileged system containers on non-nested Linux VPSs enforce a consciously qualified user-namespace OS/filesystem boundary sharing the host kernel, and require verified host kernel support before admitting nested Docker workloads.
- **No multi-tenant container orchestrator in `instrukt`:** `instrukt` builds no guest manager, tool-sync daemon, or shared-SQLite single-company slicer. Every guest runs ordinary `instrukt` with its own `~/.instrukt/`.
- **Per-guest authentication and egress isolation:** Every published guest runtime port requires per-guest authentication, credentials never enter logs or diagnostics, and host egress policy blocks guest traffic to host-bound runtime ports and sibling guest endpoints.
- **Same operational shape on every host box:** An operator workstation, a multi-company owner's machine, and a cloud host box all host guests with the identical inside layout, so moving a company changes only the host box, never the company model.
- **Single quiesced cutover boundary:** Every host-to-host migration stops and disables the source guest's runner and runtime before taking its final snapshot or image export and before any destination service starts, preserving exact conversation/runtime consistency and preventing dual-active connector replies.
- **In-guest trust boundary:** Inside one company's guest, that company's agents share the guest's OS user and can read that company's own files; the guest boundary isolates companies from each other and from the host, and is not confinement for agents answering people outside the company.

## Primary flows

- **Provisioning a company guest:** The operator executes `general/procedure/company/hosting` on the target host box (selecting the verified backend for the host target, proving filesystem/egress isolation and native container execution, bootstrapping single-company `instrukt` + runtime + BYOS logins, and linking operator access), then runs `general/procedure/company/onboarding/overview` inside the guest.
- **Migrating or splitting off a company:** The operator executes `general/procedure/company/migration` to quiesce and disable the source guest, capture one consistent cut point across git remotes, `~/.instrukt/`, runtime data, and provider logins, restore and verify the destination guest, prove live operation, and only then retire the source guest.

## Failure modes

- **Host filesystem leak via default VM templates:** Provisioning a guest without disabling default host mounts (for example Lima's default home-directory mounts or host-integrated VM tools) exposes operator files inside a company guest. Enforce zero host mounts and verify from inside the guest before onboarding.
- **Unqualified non-nested VPS for software building:** Treating `/dev/kvm` absence as automatic eligibility for nested Docker fails when the host kernel lacks required modules (containers cannot load kernel modules). Require a live container-workload proof inside the guest before admitting software-building workloads, or host on bare-metal/nested-KVM Linux.
- **Dual-active connector split-brain or split cut points during migration:** Cloning or snapshotting a live source guest while connectors keep serving either discards acknowledged turns between snapshot and shutdown or starts two guests against the same workspace (especially because `instrukt install` starts/restarts managed runner services). Always quiesce and disable source services before final capture or clone export.
- **Cross-context history expectation mismatch:** Assuming host-side `instrukt history` searches remote isolated guests over a runtime peer link fails because the host catalog reads only locally accessible confined homes. Search isolated guests locally inside each guest unless the host explicitly holds local read-only visibility of that confined store.
- **Leaked environment credentials or private topology:** Recording hostnames, private IPs, Tailscale addresses, or runtime pairing tokens in logs or repositories breaches repository privacy (`sdlc/policy/security-awareness`). Keep all credentials in owner-only secret stores and private entry flows.

## See Also

- [project/instrukt/adr/0005-per-company-linux-guest-isolation](../../adr/0005-per-company-linux-guest-isolation.md)
- [general/procedure/company/hosting](../../../general/procedure/company/hosting.md)
- [general/procedure/company/migration](../../../general/procedure/company/migration.md)
- [project/instrukt/spec/domain/company](../../spec/domain/company.md)
- [project/instrukt/spec/feature/configuration/company-homes](../../spec/feature/configuration/company-homes.md)
- [project/instrukt/spec/feature/runner/home-backup](../../spec/feature/runner/home-backup.md)
- [project/instrukt/spec/feature/runner/history](../../spec/feature/runner/history.md)
- [project/instrukt/spec/feature/runtime/t3](../../spec/feature/runtime/t3.md)
