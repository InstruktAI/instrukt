---
description: Company hosting architecture — uniform Host Box to per-company isolated Linux guest boundary, component ownership across instrukt contexts, network and filesystem isolation invariants, history-catalog scope, and architectural failure modes.
---

# Company Hosting — Design

## Required reads

- [project/instrukt/design/architecture/overview](overview.md)

## Purpose

Defines `instrukt`'s architectural boundary with host-box company isolation: how each hosted company runs unmodified single-company `instrukt` inside an independently isolated Linux guest, which responsibilities stay in `instrukt` versus the external host virtualization layer, and how existing `instrukt` contexts (`company`, `configuration`, `runner`, `runtime`) interact with isolated guests. Step-by-step backend selection, provisioning, verification, and migration mechanics live in `ops/procedure/hosting` and `ops/procedure/migration`.

## Inputs/Outputs

### Ownership boundary between host box and `instrukt`

| Concern | Owner | Contract |
| --- | --- | --- |
| Guest lifecycle, isolation boundary, resource quotas, egress policy, private overlay network | Host box virtualization and network layer (`ops/procedure/hosting`), set up and proven by the hosting scripts (`project/instrukt/spec/feature/distribution/company-guests`) | One isolated Linux guest per company; zero host filesystem mounts into guests; egress blocked from host runtime ports and sibling guest endpoints; native container runtime verified before admitting software-building workloads. |
| Single-company runtime execution, connectors, knowledge proposals, local NATS, home backup | Unmodified `instrukt` inside the company guest | Standard single-host `instrukt` home (`~/.instrukt/`) holding that company's `instrukt.yaml` (with `installation.guest: true` so `publish: host` domains such as `ops` stay excluded across installs, syncs, and self-updates), `agents.yaml`, `secrets.env`, `state/instrukt.db`, optional `state/history.db`, and company home checkout (`project/instrukt/spec/feature/configuration/company-homes`, `project/instrukt/spec/feature/runner/home-backup`). |
| Operator visibility and optional technical company-owner access | Runtime adapter remote peer-linking (`project/instrukt/spec/feature/runtime/adapter`, `project/instrukt/spec/feature/runtime/t3`) | Per-guest authenticated runtime endpoint exposed only over host loopback or operator private overlay (`t3 environment link`); optional technical owner account linked directly to that guest alone (`t3 connect`). |
| Which guests exist, and noticing one that stopped working | Host box: the operator's fleet manifest and the timed fleet check (`project/instrukt/spec/feature/distribution/company-guests`) | The manifest separates company guests from the operator's own and test machines for rollouts, notices, offboarding and the check. A dead guest cannot report itself, so the check runs on the host box; a condition a guest can see for itself stays that guest's own runner maintenance attention. |
| Host-side cross-company history catalog (`UC-HI5`) | `company` host catalog + `runner` read-only history search (`project/instrukt/spec/domain/company`, `project/instrukt/spec/feature/runner/history`) | Enumerates only locally accessible confined company homes on the current host; independently hosted guests hold their own `state/history.db` inside each guest with no shared multi-tenant company search bus, and remote guests reached only over runtime peer links are searched inside each guest rather than via the host catalog. |
| Host-to-host company migration | Operator playbook (`ops/procedure/migration`) composing `project/instrukt/spec/feature/runner/home-backup` | Single quiesced cutover transferring `~/.instrukt/`, runtime data, and provider CLI logins onto a freshly bootstrapped guest (or same-arch/same-backend quiesced clone) with zero dual-active connector overlap. |
<!-- planned:company-guest-application-lifecycle -->
| Versioned external company applications | Hosting-layer lifecycle (`hosting/guest-app.sh`, `project/instrukt/spec/feature/distribution/company-guest-applications`, `ops/procedure/guest-applications`) + existing guest homes | Operator-admitted immutable releases run outside `instrukt` under a dedicated unprivileged system OS user per `(company, app)` supervised by system `systemd` oneshot+timer units; scoped state and dual-recipient `age` credentials live under `companies/<name>/.instrukt/apps/<app>/` (backed up by `instrukt backup`), local decryption keys stay off-backup in host-key `systemd-creds`, exclusive `flock` lives at `companies/<name>/.instrukt/app-<app>.lock`, and redacted failure/stale alerts use `instrukt events alert` and `hosting/fleet-smoke.sh`. |
<!-- /planned:company-guest-application-lifecycle -->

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

## Invariants

- **One guest per company, one company per guest:** Two isolated companies never share a Linux guest, `state/instrukt.db`, `agents.yaml`, `secrets.env`, runtime server, Docker daemon, or provider login (`sdlc/policy/security-awareness`: isolate components so a compromise in one cannot reach others).
- **Host filesystem and kernel/namespace confinement:** Every admitted guest configuration prohibits host filesystem mounts and host-agent forwarding into the guest, and must prove that boundary before admitting company workloads. Dedicated-VM targets enforce separate kernel and filesystem boundaries; unprivileged system-container targets on non-nested Linux hosts enforce a consciously qualified user-namespace OS/filesystem boundary sharing the host kernel. Concrete backend selection, supplier configuration settings, and container-workload eligibility checks belong to `ops/procedure/hosting`.
- **No multi-tenant container orchestrator in `instrukt`:** `instrukt` builds no guest manager, tool-sync daemon, or shared-SQLite single-company slicer. Every guest runs ordinary `instrukt` with its own `~/.instrukt/`.
- **Per-guest authentication and egress isolation:** Every published guest runtime port requires per-guest authentication, credentials never enter logs or diagnostics, and host egress policy blocks guest traffic to host-bound runtime ports and sibling guest endpoints.
- **Same operational shape on every host box:** An operator workstation, a multi-company owner's machine, and a cloud host box all host guests with the identical inside layout, so moving a company changes only the host box, never the company model.
- **Single quiesced cutover boundary:** Every host-to-host migration stops and disables the source guest's runner and runtime before taking its final snapshot or image export and before any destination service starts, preserving exact conversation/runtime consistency and preventing dual-active connector replies.
- **In-guest trust boundary:** Inside one company's guest, that company's agents share the guest's OS user and can read that company's own files; the guest boundary isolates companies from each other and from the host, and is not confinement for agents answering people outside the company.
<!-- planned:company-guest-application-lifecycle -->
- **Unprivileged external application confinement:** External applications deployed under `project/instrukt/spec/feature/distribution/company-guest-applications` never execute as the `company` OS user. Each `(company, app)` runs under a dedicated unprivileged system OS user (`--no-new-privs`, scrubbed environment) receiving only its own decrypted credential slots and scoped state through the trusted hosting adapter, with zero access to `~/.instrukt/secrets.env`, company `secrets.env`, `state/instrukt.db`, `state/helpdesk.db`, agent CLI logins, MCP tokens, sudo, Docker, or sibling applications.
<!-- /planned:company-guest-application-lifecycle -->
- **Stranger-facing jailed confinement and no-training API-key posture:** Stranger-facing procedures inside a company guest run inside ephemeral per-turn networkless Docker containers (`docker run --rm`, zero mounts, `--log-driver none`; `project/instrukt/spec/feature/runner/procedure-isolation`) with raw API keys held strictly on the guest inside the Provider Gateway (never inside Docker, never subscription OAuth, never shared across guests) and stranger-facing transcripts isolated in `state/helpdesk.db`. Each company guest uses no-training-by-default API accounts: Paid billing-enabled Google Cloud projects for Gemini API keys (per `ops/procedure/hosting`), commercial Anthropic/OpenAI API keys, and automatic `provider.data_collection: "deny"` enforcement in `jailed-runtime` for OpenRouter candidates.

## Primary flows

- **Provisioning a company guest:** The operator executes `ops/procedure/hosting` on the target host box: one repeatable command creates the guest from the `assistant` or `builder` profile, installs its stack with `installation.guest: true` and proves its isolation from both sides (`project/instrukt/spec/feature/distribution/company-guests`). Only then do secrets, BYOS logins and operator access follow. The operator then runs `ops/procedure/onboarding` from the host against the linked guest.
- **Migrating or splitting off a company:** The operator executes `ops/procedure/migration` to quiesce and disable the source guest, capture one consistent cut point across git remotes, `~/.instrukt/`, runtime data, and provider logins, restore and verify the destination guest, prove live operation, and only then retire the source guest.
- **Rebuilding a lost guest:** A guest is disposable apart from its essential state. The encrypted offsite backup of `~/.instrukt/`, with every state database and `secrets.env`, and the `age` key escrowed off the guest are enough to bring the company back on a freshly provisioned guest (`ops/procedure/hosting`). Operating system, binaries and agent CLIs are installed again, never backed up. Runtime threads and provider sign-ins move only in a planned, quiesced migration.

## Failure modes

- **Host filesystem leak via default VM templates:** Provisioning a guest without disabling default host mounts or host-agent forwarding exposes operator files inside a company guest. Enforce zero host mounts and complete the isolation proof in `ops/procedure/hosting` before onboarding.
- **Unqualified non-nested VPS for software building:** Assuming every non-nested Linux host can run nested containers fails when host prerequisites are unmet. Require the live container-workload proof in `ops/procedure/hosting` before admitting software-building workloads, or host on a dedicated-VM-capable Linux host.
- **Host reachability through a forwarded network:** On macOS a guest's connections are made by the host, so the guest reaches what the host box reaches, apart from host loopback. A host runtime on every address, or a host box with outbound rights on the operator's private network, opens those to every guest. Keep the host runtime on loopback and the host box without outbound rights, and let the isolation proof try the host's addresses.
- **Lost key, unreadable backup:** An `age` private key kept only on the guest is lost with the guest, and every backup with it. Escrow it off the guest before the company relies on it.
- **Dual-active connector split-brain or split cut points during migration:** Cloning or snapshotting a live source guest while connectors keep serving either discards acknowledged turns between snapshot and shutdown or starts two guests against the same workspace (especially because `instrukt install` starts/restarts managed runner services). Always quiesce and disable source services before final capture or clone export.
<!-- planned:company-guest-application-lifecycle -->
- **Dual-active external application writes or unrecoverable machine-bound grants on rebuild:** Leaving an external application's system timer active during migration causes concurrent writes from source and destination guests, and machine-bound credential wrapping alone becomes unreadable on a rebuilt guest with a new OS identity. Quiesce and disable application units before capture, encrypt authoritative grants to both the guest-local and off-guest escrowed recovery `age` recipients, and run `recover-credentials` on the destination guest before enabling its timer (`ops/procedure/guest-applications`).
<!-- /planned:company-guest-application-lifecycle -->
- **Cross-context history expectation mismatch:** Assuming host-side `instrukt history` searches remote isolated guests over a runtime peer link fails because the host catalog reads only locally accessible confined homes. Search isolated guests locally inside each guest unless the host explicitly holds local read-only visibility of that confined store.
- **Leaked environment credentials or private topology:** Recording hostnames, private IPs, Tailscale addresses, or runtime pairing tokens in logs (`sdlc/policy/security-awareness`) or repositories (`system/policy/public-surface-privacy`) breaches privacy and security posture. Keep all credentials in owner-only secret stores and private entry flows.

## See Also

- [project/instrukt/adr/0005-per-company-linux-guest-isolation](../../adr/0005-per-company-linux-guest-isolation.md)
- [ops/procedure/hosting](../../../domain/ops/procedure/hosting.md)
- [project/instrukt/spec/feature/distribution/company-guests](../../spec/feature/distribution/company-guests.md)
- [ops/procedure/migration](../../../domain/ops/procedure/migration.md)
- [ops/procedure/onboarding](../../../domain/ops/procedure/onboarding.md)
- [ops/procedure/fleet-operations](../../../domain/ops/procedure/fleet-operations.md)
- [ops/procedure/suspend-and-offboard](../../../domain/ops/procedure/suspend-and-offboard.md)
- [project/instrukt/spec/domain/company](../../spec/domain/company.md)
- [project/instrukt/spec/feature/configuration/company-homes](../../spec/feature/configuration/company-homes.md)
- [project/instrukt/spec/feature/runner/home-backup](../../spec/feature/runner/home-backup.md)
- [project/instrukt/spec/feature/runner/history](../../spec/feature/runner/history.md)
- [project/instrukt/spec/feature/runtime/t3](../../spec/feature/runtime/t3.md)

- [project/instrukt/spec/feature/runner/outbound-tunnel-ingress](../../spec/feature/runner/outbound-tunnel-ingress.md)
<!-- planned:company-guest-application-lifecycle -->
- [project/instrukt/spec/feature/distribution/company-guest-applications](../../spec/feature/distribution/company-guest-applications.md)
- [ops/procedure/guest-applications](../../../domain/ops/procedure/guest-applications.md)
<!-- /planned:company-guest-application-lifecycle -->
