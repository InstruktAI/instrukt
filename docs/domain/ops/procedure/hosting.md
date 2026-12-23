---
description: 'Provision a host box and isolated per-company Linux guest.'
activation_trigger: 'Preparing a host box or provisioning a company guest/VM.'
visibility: local
---

# Company Hosting — Procedure

## Required reads

- [general/policy/onboarding](../../general/policy/onboarding.md)

## Goal

<!-- planned-change:idempotent-guest-bootstrap -->
Stand up one isolated Linux guest for a single company on a host box — carrying standard Linux, systemd, native Docker, `instrukt`, local NATS, the selected agent runtime, and private remote access — with verified filesystem and network isolation, ready for company onboarding (`ops/procedure/onboarding`). Every host box follows the same `Host Box -> 1 Linux guest per company` model so a company runs identically on an operator's workstation, a company owner's machine, or a cloud host.
<!-- change:idempotent-guest-bootstrap -->
Stand up one isolated Linux guest for a single company on a host box — carrying standard Linux, systemd, `instrukt`, local NATS, the selected agent runtime, private remote access, and native Docker where the company's work needs it — with verified filesystem and network isolation, ready for company onboarding (`ops/procedure/onboarding`). Every host box follows the same `Host Box -> 1 Linux guest per company` model so a company runs identically on an operator's workstation, a company owner's machine, or a cloud host.
<!-- /planned-change:idempotent-guest-bootstrap -->

## Preconditions

- Operator access to the target host box (Apple Silicon macOS, bare-metal/nested-KVM Linux, or a Linux cloud VPS).
- The company's short slug `<key>` is chosen (lowercase letters, digits, dashes) and no guest with that name already exists on the host box.
- Private overlay networking (such as Tailscale) is available for operator remote access when the host box is remote or shared across machines.

## Steps

1. **Choose a qualified guest backend for the deployment target.** Inspect the host box OS and, on Linux, check `/dev/kvm` and host kernel support, then select the matching backend:

   | Host box target | Admitted guest backend | Isolation boundary | Native Docker eligibility | Required host configuration |
   | --- | --- | --- | --- | --- |
   | Apple Silicon macOS (e.g. Mac Mini) | Lima VM on Apple `Virtualization.framework` | Dedicated Linux kernel and filesystem per company | Yes (inside dedicated VM) | Configure `mounts: []` (zero host filesystem mounts; see https://lima-vm.io/docs/config/mount/) and disable host SSH/agent forwarding; keep bare macOS free of hosted company homes. Do not use shared-kernel or host-integrated macOS Linux machines (such as OrbStack machines, which share one VM kernel across machines; see https://docs.orbstack.dev/machines/isolated). |
   | Bare-metal or nested-KVM Linux (`/dev/kvm` present) | Incus VM | Dedicated Linux kernel and filesystem per company | Yes (inside dedicated VM) | Set explicit CPU, memory, and disk limits per guest. |
   | Non-nested Linux cloud VPS (no `/dev/kvm`) | Incus unprivileged system container (`security.nesting=true`) | Consciously qualified user-namespace OS/filesystem boundary (shared host kernel) | Conditional on host kernel modules and nesting support (containers cannot load kernel modules; see https://linuxcontainers.org/incus/docs/main/faq/#how-can-i-run-docker-inside-an-incus-container) | Verify host kernel support and prove a real container workload in Step 3 before admitting software-building workloads; if unsupported, move to a bare-metal or nested-KVM Linux host. Never fall back to `--privileged` Docker or mounting host `/var/run/docker.sock`. |

<!-- planned-change:idempotent-guest-bootstrap -->
2. **Prepare the host box layer (once per host).**
   - Install and initialize the chosen backend (`limactl` on macOS, or `incus` with a dedicated storage pool and isolated bridge network on Linux). Read the installed tool's `-h` / `--help` for current flags (`system/policy/context-retrieval`).
   - Enforce guest egress isolation on the host network boundary so a company guest cannot reach host-bound runtime ports or sibling guests' published endpoints (`general/principle/trust-and-guardrails`).
   - Connect the host box to the operator's private overlay network (such as Tailscale) without publishing unauthenticated runtime ports to the public internet.
<!-- change:idempotent-guest-bootstrap -->
2. **Prepare the host box layer (once per host).**
   - Install the chosen backend, `jq` and `nc`: `limactl` on macOS, or `incus` with a dedicated storage pool named `instrukt` on Linux. Read the installed tool's `-h` / `--help` for current flags (`system/policy/context-retrieval`).
   - Keep a checkout of `InstruktAI/instrukt` on the host box. Its `hosting/` folder holds the guest profiles and scripts the next steps run (`project/instrukt/spec/feature/distribution/company-guests`).
   - Bind the host box's own agent runtime to loopback only, and leave it running: the isolation proof tries to reach it from the guest.
   - Connect the host box to the operator's private overlay network (such as Tailscale) without publishing unauthenticated runtime ports to the public internet. On macOS a guest's traffic leaves through the host, so whatever the host box may open on that network its guests may open too. Give the host box its own identity there, with access rules that let the operator in and let the host box open nothing outward.
<!-- /planned-change:idempotent-guest-bootstrap -->

<!-- planned-change:idempotent-guest-bootstrap -->
3. **Create the company's Linux guest and prove its isolation boundary.**
   - Provision one fresh Debian or Ubuntu LTS guest named after `<key>` with systemd, zero host filesystem mounts, and bounded CPU, memory, and disk quotas so one company's builds cannot starve siblings (`general/policy/shared-machine-resources`).
   - Before admitting any company secrets or workloads, prove all three checks from inside the guest (`general/principle/grounding`):
     - **Filesystem boundary:** inspect mounted filesystems and confirm no operator host directory or sibling guest path is mounted or readable.
     - **Network egress boundary:** confirm host-bound runtime ports and any sibling guest's published runtime port are unreachable from inside the guest.
     - **Runtime & container readiness:** confirm `systemctl` is running, and for any host admitting software-building workloads, execute a real container run (such as `docker run --rm hello-world`) without host Docker socket access (`docker info` alone is not proof).
<!-- change:idempotent-guest-bootstrap -->
3. **Set up the company's Linux guest and prove its isolation boundary.**
   - Choose the profile. `assistant` serves company chat, connected services and webhooks, without a Docker daemon or build tools. `builder` serves a company whose agents build software or that runs stranger-facing jailed procedures (`project/instrukt/spec/feature/runner/procedure-isolation`), with the guest's own Docker daemon and a larger size. The profile files hold the CPU, memory and disk limits that keep one company from starving its siblings (`general/policy/shared-machine-resources`).
   - Run `hosting/provision-guest.sh` for `<key>` with that profile, reading the script's opening comment for its arguments. It creates the guest when it is absent, installs what the guest lacks, sets `installation.guest: true` in the guest's global configuration before any install or sync so host-only `ops` docs stay excluded there, and ends with the isolation proof. The same command repairs or repeats an interrupted set-up, and a live guest keeps its configuration, secrets and sign-ins.
   - Admit company secrets and workloads only once it reports the isolation proven (`general/principle/grounding`). It proves:
     - **Filesystem boundary:** nothing from the host box or a sibling guest is mounted.
     - **Network egress boundary:** the host box's runtime ports and every running sibling guest are unreachable from inside the guest.
     - **Runtime & container readiness:** systemd is running, an `assistant` guest has no Docker daemon, and a `builder` guest runs a real container on its own daemon.
   - Join the guest to the private overlay network when the operator needs it to reach the guest, then repeat the proof alone, because the overlay opens a route the first proof has not seen.
<!-- /planned-change:idempotent-guest-bootstrap -->

4. **Bootstrap the standard single-company stack inside the guest.**
   <!-- planned-change:idempotent-guest-bootstrap -->
   - Install `instrukt`, the selected agent runtime (such as T3), and the agent CLIs the company uses.
   - Read each `instrukt` subcommand's `-h` help (`system/policy/context-retrieval`), initialize global configuration (`instrukt config init`), set `installation.guest: true` in the guest's global `~/.instrukt/instrukt.yaml` via `instrukt config patch` before the first install/sync so host-only `ops` docs stay excluded across every `instrukt install`, `instrukt sync`, and self-update, then converge host services (`instrukt install`) and adopt and publish any local doctrine repositories (`instrukt sync`).
   <!-- change:idempotent-guest-bootstrap -->
   - Step 3 has installed `instrukt`, the T3 runtime, the agent CLIs and `cloudflared`, and marked the guest. Install and start the runtime as the guest's own service.
   - Read each `instrukt` subcommand's `-h` help (`system/policy/context-retrieval`), then converge host services (`instrukt install`) and adopt and publish any local doctrine repositories (`instrukt sync`).
   <!-- /planned-change:idempotent-guest-bootstrap -->
   - Configure the company's own model preferences in the guest's `~/.instrukt/agents.yaml` and sign each agent CLI in once under the company's own provider subscription (BYOS). Pass any token or credential only through private secret entry (`general/policy/onboarding`); never log or echo credentials.
   - Set each agent CLI's output limit in the guest so its agents receive documentation whole, as the instrukt skill's "Let agents receive whole documents" step gives it (`project/instrukt/spec/feature/distribution/agent-skill`).
   - When the company runs stranger-facing jailed procedures (`project/instrukt/spec/feature/runner/procedure-isolation`), pre-build the pinned jailed Pi container image on the guest with `instrukt jail build-image` (it also builds on first use of the default image from release-embedded pinned assets) and configure `jailed_runtime.candidates` in `company.yaml` strictly with **API keys** stored in the company's owner-only `secrets.env` via `instrukt secrets set --company <key>` (never subscription OAuth, never shared across companies). Enforce a no-training-by-default posture across providers:
     - **Google Gemini API (`google`):** Create the API key inside a **billing-enabled (Paid) Google Cloud project** — never unpaid free-tier quota — so Google does not train on or route visitor/customer prompts and tool results to human reviewers (Paid Services are also contractually required when serving users in the EEA, Switzerland, or the UK).
     - **OpenRouter (`openrouter`):** `jailed-runtime` automatically sends `provider.data_collection: "deny"` on every OpenRouter request; configure provider-side key spend caps in OpenRouter as needed.
     - **Anthropic API (`anthropic`) & OpenAI API (`openai`):** Commercial API keys are no-training by default; set provider-side spend limits per company account.
   <!-- planned-change:idempotent-guest-bootstrap -->
   - Configure offsite backup (`instrukt backup`) for the guest's `~/.instrukt/` so the company is recoverable and migration-ready from day one.
   <!-- change:idempotent-guest-bootstrap -->
   - Configure offsite backup for the guest's `~/.instrukt/` (`instrukt backup`, `project/instrukt/spec/feature/runner/home-backup`) before the company relies on the guest. It encrypts to a public `age` key. Generate the key pair off the guest and escrow the private half in the operator's vault, together with the guest's `~/.instrukt/state/machine-id`, which names its backups. The private half is never stored on the guest: losing the guest must not lose the key, and taking the guest over must not open its past backups. Run one backup and confirm the guest's `instrukt status` reports it current.
   <!-- /planned-change:idempotent-guest-bootstrap -->

5. **Wire remote access.** The link and account behaviour below is T3's, as its remote-access documentation describes it (https://github.com/pingdotgg/t3code/blob/main/docs/user/remote-access.md); with another runtime, establish the same facts from its documentation before wiring.
   - **Operator access:** Require per-guest authentication on the guest's runtime port and expose it only over host loopback or the operator's private overlay network (such as Tailscale). Link the operator's own runtime environment to the guest with a pairing code the guest issues (for example via `t3 environment link`). The link is the operator's own sign-in to the guest: it neither uses nor depends on the cloud account the guest's runtime is signed in to, so the operator keeps access whoever holds that account. Never record pairing codes, private IPs, or hostnames in repositories or logs.
   - **What the link grants and reaches:** At full access the operator's agents act as the guest's operating-system user, so the operator is a trusted administrator of that one guest; the isolation between guests protects the other companies (`system/principle/security-under-compromise`). The link runs one way, from the operator's environment into the guest, and does not chain: the guest gains no route back to the host box and none onward to another company's guest. The runtime offers to link back as well; leave the link one-way, because a link back lets the guest's agents work on the host. Link direction settles which environment's agents may work in the other; what the guest can reach over the network stays with the egress isolation of Steps 2 and 3.
   - **The company's own account (optional):** A guest's runtime is signed in to one cloud account at a time, and on a company's guest that account is the company's. When a technical company owner wants direct visibility and steering, they sign their company's guest in to their own account (for example via `t3 connect`), which reaches that guest alone, with zero reach to the host box or any sibling guest. Whoever holds unrestricted access to a guest's runtime is a trusted administrator of that guest and of the credentials stored in it.
   - **Ending operator access:** When the company appoints another administrator, end the operator's access in the guest's own list of authorized clients (for example via `t3 auth session`): revoke the operator's link, and every client and environment that was paired into the guest through it. Each of those holds a session of its own that outlives the link. The company or its new administrator then confirms the list holds only what they granted.

6. **Verify readiness and hand off to company onboarding.**
   - Confirm inside the guest that `instrukt status` reports configured global settings with no findings, `instrukt install` check passes, and the operator reaches the guest from their runtime UI.
   - Read `ops/procedure/onboarding` on the host and execute it against the linked company guest (over the one-way T3 link) to attach the company repository, knowledge, messaging connectors, and services.
   <!-- planned:idempotent-guest-bootstrap -->
   - Add the guest to the host fleet manifest, following `hosting/fleet.schema.json` and `hosting/fleet.example.json`: its slug, T3 environment id, ring, host box, profile and where its backup key is escrowed. The manifest is the operator's own private file, outside every repository, and is what `ops/procedure/fleet-operations` and `ops/procedure/suspend-and-offboard` act on.
   - Once per host box, install `hosting/fleet-smoke.sh` with its systemd timer or launchd agent, configure where operator alerts go (`project/instrukt/spec/feature/runner/anomaly-notification`), and run it once by hand. It alerts when a guest on this host box stops, runs short of disk, no longer answers over the operator's link or has no current offsite backup. The check runs on the host box, so the loss of the whole box shows only as silence.
   <!-- /planned:idempotent-guest-bootstrap -->

### Optional outbound public ingress

When a company guest requires public HTTPS reachability (push webhooks, MCP
sign-in returns, or embeddable public connectors), enable outbound-only
Cloudflare Tunnel ingress (`project/instrukt/spec/feature/runner/outbound-tunnel-ingress`)
without opening any inbound port on the host box or guest:

1. **Provision off-guest on the operator machine:** Using operator Cloudflare
   API credentials (`CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID`, kept
   strictly off the company guest), run `instrukt ingress provision --company
   <key> --zone <zone> --receiver-port <port> --token-out <staging-file>`
   (default hosted hostname `in-<key>.instrukt.ai`, default `--receiver-port`
   `8787`, or pass `--hostname <host>` for a graduated company domain; add
   `--route <prefix>=<port>` for declared public connector listeners). Verify
   the host zone enforces HTTPS, rate limits, and cache bypass on streaming
   paths (such as SSE).
2. **Deliver only the scoped tunnel token into the guest:** Transfer
   `<staging-file>` over the private operator channel, import it via
   `instrukt secrets set CLOUDFLARE_TUNNEL_TOKEN --from-file <path>`, and
   delete the staging file on both host and guest. Never print or log the token
   and never store Cloudflare account API credentials inside the guest.
3. **Install `cloudflared` and converge inside the guest:** Ensure the native
   `cloudflared` binary (`2025.4.0` or later for `--token-file` support) is on
   `PATH` inside the guest (no Docker daemon is required for public ingress).
   Set global `ingress.computer` (the guest's `machine-id`), `ingress.port`
   (matching the `--receiver-port` passed to `instrukt ingress provision`,
   default `8787`, so the loopback webhook receiver listens on the exact port
   the tunnel routes `/hooks/inbound/*` to), `ingress.url`
   (`https://<hostname>`), and `ingress.tunnel.token:
   ${CLOUDFLARE_TUNNEL_TOKEN}` via `instrukt config patch --global`, validate
   with `instrukt config validate --global`, run `instrukt install`, and
   confirm `instrukt install --check` and `instrukt events status` report both
   the loopback receiver and the native tunnel service running and ready
   (`ready: true`) while disclosing no credentials.
4. **Revocation and graduation:** Revoke a company's public ingress off-guest
   with `instrukt ingress revoke --company <key> --zone <zone>` (removes only
   that company's DNS record and tunnel). When a company graduates to its own
   domain and Cloudflare account, replace only `ingress.url` and
   `CLOUDFLARE_TUNNEL_TOKEN` and rerun `instrukt install`.

<!-- planned:idempotent-guest-bootstrap -->
### What a guest's backup holds, and rebuilding a lost guest

The offsite backup carries what cannot be made again. The rest is disposable and rebuilt in minutes.

| Part of the guest | Where it comes back from |
| --- | --- |
| Work, conversations and help-desk records (`state/instrukt.db`, `state/helpdesk.db`), configuration, `secrets.env`, living workspaces and company-home local state | The encrypted offsite backup of `~/.instrukt/` |
| The private `age` key that opens the backup | The operator's vault, off the guest |
| Operating system, `instrukt`, T3, agent CLIs, Docker | `hosting/provision-guest.sh` |
| Company and project repositories | Their git remotes; unpushed work is lost |
| Runtime threads (`~/.t3`) and provider sign-ins | Neither: they start anew. Only a planned, quiesced move copies them (`ops/procedure/migration`) |

To rebuild a guest that is lost:

1. Confirm the old guest is gone or cannot start, so two guests never serve one company.
2. Run Step 3 for the same `<key>` and profile, on this or another host box, and wait for the isolation proof.
3. With no `instrukt` service started, configure the same backup destination, enter the bucket credentials and the private `age` key through private secret entry, and restore the newest validated generation of the lost guest's escrowed machine id with `instrukt backup restore`.
4. Repeat Step 3. It sets the guest marker again when the restored configuration lacks it.
5. Clone the repositories without overwriting restored local files (`ops/procedure/migration`, Step 4), sign in the agent CLIs, start the runtime and run `instrukt install`.
6. Link the operator to the new guest (Step 5), and put its new environment id in the fleet manifest.
<!-- /planned:idempotent-guest-bootstrap -->

## Outputs

- One running, isolated Linux guest for `<key>` on the target host box with verified filesystem isolation, egress blocking, systemd, native container execution (when software building is admitted), single-company `instrukt` and runtime linked, per-company provider sign-in completed, offsite backup configured, and ready for company onboarding.

## Recovery

<!-- planned-change:idempotent-guest-bootstrap -->
- **Host directory visible inside a Lima guest:** Stop and destroy the guest, set `mounts: []` and disable host-agent forwarding in the Lima template per https://lima-vm.io/docs/config/mount/, recreate the guest, and repeat the Step 3 isolation proof before loading any company data.
<!-- change:idempotent-guest-bootstrap -->
- **The isolation proof fails:** Admit no secret. When the host box's runtime answers from the guest, bind that runtime to loopback and repeat the proof. When a sibling guest answers, or the guest's configuration is refused, compare the guest with its profile in `hosting/`. A guest that holds no company data yet is deleted and set up again; one that does is stopped first, and what it could reach is treated as exposed (`general/procedure/exposure-response`). When the internet does not answer, the proof shows nothing: repair the guest's network first.
<!-- /planned-change:idempotent-guest-bootstrap -->
- **No `/dev/kvm` or nested Docker fails on a Linux cloud VPS:** Check the Incus nested-Docker prerequisites (https://linuxcontainers.org/incus/docs/main/faq/#how-can-i-run-docker-inside-an-incus-container) for required host kernel modules and container settings. If the VPS host kernel cannot support nested Docker, host software-building workloads on a bare-metal or nested-KVM Linux host instead — never substitute a privileged Docker container or host socket mount.
- **Operator cannot reach the guest's runtime:** Confirm per-guest endpoint authentication is enabled, the host firewall allows only the private overlay interface, and guest egress rules do not block the inbound overlay interface. A link left unused long enough expires, and one revoked in the guest is gone; either way, link again with a fresh pairing code from the guest (Step 5).
- **Provider CLI sign-in expects a local browser:** Use the CLI's headless device-code or copy-paste authorization flow so the account holder approves sign-in on their own device without exposing the guest publicly.
