---
description: Company hosting architecture — uniform Host Box to per-company isolated Linux guest boundary, component ownership across instrukt contexts, network and filesystem isolation invariants, history-catalog scope, and architectural failure modes.
---

# Company Hosting — Design

## Required reads

- [project/instrukt/design/architecture/overview](overview.md)

## Purpose

Defines `instrukt`'s architectural boundary with host-box company isolation: how each hosted company runs unmodified single-company `instrukt` inside an independently isolated Linux guest, which responsibilities stay in `instrukt` versus the external host virtualization layer, and how existing `instrukt` contexts (`company`, `configuration`, `runner`, `runtime`) interact with isolated guests. Step-by-step backend selection, provisioning, verification, and migration mechanics live in `company/procedure/hosting` and `company/procedure/migration`.

## Inputs/Outputs

### Ownership boundary between host box and `instrukt`

| Concern | Owner | Contract |
| --- | --- | --- |
| Guest lifecycle, isolation boundary, resource quotas, egress policy, private overlay network | Host box virtualization and network layer (`company/procedure/hosting`) | One isolated Linux guest per company; zero host filesystem mounts into guests; egress blocked from host runtime ports and sibling guest endpoints; native container runtime verified before admitting software-building workloads. |
| Single-company runtime execution, connectors, knowledge proposals, local NATS, home backup | Unmodified `instrukt` inside the company guest | Standard single-host `instrukt` home (`~/.instrukt/`) holding that company's `instrukt.yaml`, `agents.yaml`, `secrets.env`, `state/instrukt.db`, optional `state/history.db`, and company home checkout (`project/instrukt/spec/feature/configuration/company-homes`, `project/instrukt/spec/feature/runner/home-backup`). |
| Operator visibility and optional technical company-owner access | Runtime adapter remote peer-linking (`project/instrukt/spec/feature/runtime/adapter`, `project/instrukt/spec/feature/runtime/t3`) | Per-guest authenticated runtime endpoint exposed only over host loopback or operator private overlay (`t3 environment link`); optional technical owner account linked directly to that guest alone (`t3 connect`). |
| Host-side cross-company history catalog (`UC-HI5`) | `company` host catalog + `runner` read-only history search (`project/instrukt/spec/domain/company`, `project/instrukt/spec/feature/runner/history`) | Enumerates only locally accessible confined company homes on the current host; independently hosted guests hold their own `state/history.db` inside each guest with no shared multi-tenant company search bus, and remote guests reached only over runtime peer links are searched inside each guest rather than via the host catalog. |
| Host-to-host company migration | Operator playbook (`company/procedure/migration`) composing `project/instrukt/spec/feature/runner/home-backup` | Single quiesced cutover transferring `~/.instrukt/`, runtime data, and provider CLI logins onto a freshly bootstrapped guest (or same-arch/same-backend quiesced clone) with zero dual-active connector overlap. |

<!-- planned-change:native-cloudflared-tunnel-service -->
For companies that require public HTTPS ingress (push webhooks, MCP sign-in
returns, or embeddable public connectors), public reachability is owned jointly
by the operator's Cloudflare account (`instrukt ingress provision` / `revoke`
run off-guest) and the guest's own outbound-only `cloudflared` Docker container
managed by `instrukt install` (`project/instrukt/spec/feature/runner/outbound-tunnel-ingress`).
Zero inbound ports are opened on the host box or inside the guest, zero host
sockets or host-agent tunnels are used, Cloudflare account API credentials
remain strictly off the guest, and each company guest holds only its own scoped
tunnel token routing exclusively to allowlisted guest loopback listeners with
all other paths closed as 404.
<!-- change:native-cloudflared-tunnel-service -->
For companies that require public HTTPS ingress (push webhooks, MCP sign-in
returns, or embeddable public connectors), public reachability is owned jointly
by the operator's Cloudflare account (`instrukt ingress provision` / `revoke`
run off-guest) and the guest's own native outbound-only `cloudflared` service
managed by `instrukt install` through `systemd --user` (Linux) or `launchd`
(macOS) (`project/instrukt/spec/feature/runner/outbound-tunnel-ingress`), so
lean non-Docker company guests and Docker-free hosts require no Docker daemon
for public ingress. Zero inbound ports are opened on the host box or inside the
guest, zero host sockets or host-agent tunnels are used, Cloudflare account API
credentials remain strictly off the guest, and each company guest holds only
its own scoped tunnel token routing exclusively to allowlisted guest loopback
listeners with all other paths closed as 404.
<!-- /planned-change:native-cloudflared-tunnel-service -->

## Invariants

- **One guest per company, one company per guest:** Two isolated companies never share a Linux guest, `state/instrukt.db`, `agents.yaml`, `secrets.env`, runtime server, Docker daemon, or provider login (`sdlc/policy/security-awareness`: isolate components so a compromise in one cannot reach others).
- **Host filesystem and kernel/namespace confinement:** Every admitted guest configuration prohibits host filesystem mounts and host-agent forwarding into the guest, and must prove that boundary before admitting company workloads. Dedicated-VM targets enforce separate kernel and filesystem boundaries; unprivileged system-container targets on non-nested Linux hosts enforce a consciously qualified user-namespace OS/filesystem boundary sharing the host kernel. Concrete backend selection, supplier configuration settings, and container-workload eligibility checks belong to `company/procedure/hosting`.
- **No multi-tenant container orchestrator in `instrukt`:** `instrukt` builds no guest manager, tool-sync daemon, or shared-SQLite single-company slicer. Every guest runs ordinary `instrukt` with its own `~/.instrukt/`.
- **Per-guest authentication and egress isolation:** Every published guest runtime port requires per-guest authentication, credentials never enter logs or diagnostics, and host egress policy blocks guest traffic to host-bound runtime ports and sibling guest endpoints.
- **Same operational shape on every host box:** An operator workstation, a multi-company owner's machine, and a cloud host box all host guests with the identical inside layout, so moving a company changes only the host box, never the company model.
- **Single quiesced cutover boundary:** Every host-to-host migration stops and disables the source guest's runner and runtime before taking its final snapshot or image export and before any destination service starts, preserving exact conversation/runtime consistency and preventing dual-active connector replies.
- **In-guest trust boundary:** Inside one company's guest, that company's agents share the guest's OS user and can read that company's own files; the guest boundary isolates companies from each other and from the host, and is not confinement for agents answering people outside the company.
- **Stranger-facing jailed confinement and no-training API-key posture:** Stranger-facing procedures inside a company guest run inside ephemeral per-turn networkless Docker containers (`docker run --rm`, zero mounts, `--log-driver none`; `project/instrukt/spec/feature/runner/procedure-isolation`) with raw API keys held strictly on the guest inside the Provider Gateway (never inside Docker, never subscription OAuth, never shared across guests) and stranger-facing transcripts isolated in `state/helpdesk.db`. Each company guest uses no-training-by-default API accounts: Paid billing-enabled Google Cloud projects for Gemini API keys (per `company/procedure/hosting`), commercial Anthropic/OpenAI API keys, and automatic `provider.data_collection: "deny"` enforcement in `jailed-runtime` for OpenRouter candidates.

## Primary flows

- **Provisioning a company guest:** The operator executes `company/procedure/hosting` on the target host box (selecting the verified backend for the host target, proving filesystem/egress isolation and native container execution, bootstrapping single-company `instrukt` + runtime + BYOS logins, and linking operator access), then runs `company/procedure/onboarding/overview` inside the guest.
- **Migrating or splitting off a company:** The operator executes `company/procedure/migration` to quiesce and disable the source guest, capture one consistent cut point across git remotes, `~/.instrukt/`, runtime data, and provider logins, restore and verify the destination guest, prove live operation, and only then retire the source guest.

## Failure modes

- **Host filesystem leak via default VM templates:** Provisioning a guest without disabling default host mounts or host-agent forwarding exposes operator files inside a company guest. Enforce zero host mounts and complete the isolation proof in `company/procedure/hosting` before onboarding.
- **Unqualified non-nested VPS for software building:** Assuming every non-nested Linux host can run nested containers fails when host prerequisites are unmet. Require the live container-workload proof in `company/procedure/hosting` before admitting software-building workloads, or host on a dedicated-VM-capable Linux host.
- **Dual-active connector split-brain or split cut points during migration:** Cloning or snapshotting a live source guest while connectors keep serving either discards acknowledged turns between snapshot and shutdown or starts two guests against the same workspace (especially because `instrukt install` starts/restarts managed runner services). Always quiesce and disable source services before final capture or clone export.
- **Cross-context history expectation mismatch:** Assuming host-side `instrukt history` searches remote isolated guests over a runtime peer link fails because the host catalog reads only locally accessible confined homes. Search isolated guests locally inside each guest unless the host explicitly holds local read-only visibility of that confined store.
- **Leaked environment credentials or private topology:** Recording hostnames, private IPs, Tailscale addresses, or runtime pairing tokens in logs (`sdlc/policy/security-awareness`) or repositories (`system/policy/public-surface-privacy`) breaches privacy and security posture. Keep all credentials in owner-only secret stores and private entry flows.

## See Also

- [project/instrukt/adr/0005-per-company-linux-guest-isolation](../../adr/0005-per-company-linux-guest-isolation.md)
- [company/procedure/hosting](../../../domain/company/procedure/hosting.md)
- [company/procedure/migration](../../../domain/company/procedure/migration.md)
- [project/instrukt/spec/domain/company](../../spec/domain/company.md)
- [project/instrukt/spec/feature/configuration/company-homes](../../spec/feature/configuration/company-homes.md)
- [project/instrukt/spec/feature/runner/home-backup](../../spec/feature/runner/home-backup.md)
- [project/instrukt/spec/feature/runner/history](../../spec/feature/runner/history.md)
- [project/instrukt/spec/feature/runtime/t3](../../spec/feature/runtime/t3.md)

- [project/instrukt/spec/feature/runner/outbound-tunnel-ingress](../../spec/feature/runner/outbound-tunnel-ingress.md)
