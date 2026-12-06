---
description: 'Provision a host box and isolated per-company Linux guest.'
activation_trigger: 'Preparing a host box or provisioning a company guest/VM.'
visibility: public
---

# Company Hosting — Procedure

## Required reads

- [general/policy/onboarding](../../policy/onboarding.md)

## Goal

Stand up one isolated Linux guest for a single company on a host box — carrying standard Linux, systemd, native Docker, `instrukt`, local NATS, the selected agent runtime, and private remote access — ready for company onboarding (`general/procedure/company/onboarding/overview`). Every host box follows the same `Host Box -> 1 Linux guest per company` model so a company runs identically on an operator's workstation, a company owner's machine, or a cloud host.

## Preconditions

- Operator access to the target host box (macOS Apple Silicon, bare-metal/nested-KVM Linux, or non-nested Linux cloud VPS).
- The company's short slug `<key>` is chosen (lowercase letters, digits, dashes) and no guest with that name already exists on the host box.
- Private overlay networking (such as Tailscale) is available for operator remote access when the host box is remote or shared across machines.

## Steps

1. **Choose the guest backend for the deployment target.** Inspect the host box OS and virtualization capability (on Linux, check whether `/dev/kvm` exists) and pick the matching backend:

   | Host box target | Guest backend | Native Docker inside guest | Keep in mind |
   | --- | --- | --- | --- |
   | Apple Silicon macOS (e.g. Mac Mini) | Linux VM on `Virtualization.framework` (`Lima` or `OrbStack`) | Yes | Native `arm64`; size 2–4 GB RAM per guest for 2–4 concurrent companies; keep bare macOS free of hosted company homes. |
   | Bare-metal or nested-KVM Linux (`/dev/kvm` present) | Incus VM | Yes | Full kernel isolation; set explicit CPU, memory, and disk limits per guest. |
   | Non-nested Linux cloud VPS (no `/dev/kvm`) | Incus unprivileged system container (`security.nesting=true`) | Yes | Runs full systemd and nested Docker without KVM; never fall back to `--privileged` Docker or mounting host `/var/run/docker.sock`. |

2. **Prepare the host box layer (once per host).**
   - Install and initialize the chosen backend (`limactl` / `orb` on macOS, or `incus` with a dedicated storage pool and isolated bridge network on Linux).
   - Enforce guest egress isolation on the host network boundary so a company guest cannot reach host-bound runtime ports or sibling guests' published endpoints (`general/principle/trust-and-guardrails`).
   - Connect the host box to the operator's private overlay network (such as Tailscale) without publishing unauthenticated runtime ports to the public internet.

3. **Create the company's Linux guest.**
   - Provision one fresh Debian or Ubuntu LTS guest named after `<key>` with systemd, native Docker support, and bounded CPU, memory, and disk quotas so one company's builds cannot starve siblings (`general/policy/shared-machine-resources`).
   - Verify inside the guest that `systemctl` is running and `docker run --rm hello-world` (or `docker info`) succeeds without host Docker socket access.

4. **Bootstrap the standard single-company stack inside the guest.**
   - Install `instrukt`, the selected agent runtime (such as T3), and the agent CLIs the company uses.
   - Run platform onboarding inside the guest (`instrukt config init --global`, `instrukt install`, `instrukt install --check`) and adopt the doctrine repositories the guest publishes (`instrukt sync`).
   - Configure the company's own `agents.yaml` preferences inside the guest's `~/.instrukt/agents.yaml` and sign each agent CLI in once under the company's own provider subscription (BYOS). Pass any token or credential only through private secret entry (`general/policy/onboarding`); never log or echo credentials.
   - Configure offsite `instrukt backup` for the guest's `~/.instrukt/` so the company is recoverable and migration-ready from day one.

5. **Wire remote access.**
   - **Operator access:** Require per-guest authentication on the guest's runtime port, expose it only over host loopback or the operator's private overlay network (such as Tailscale), and link it into the operator's runtime UI (for example via `t3 environment link`). Never record pairing tokens or private addresses in repositories or logs.
   - **Optional technical company-owner access:** When a technical company owner wants direct visibility and steering, pair their personal account directly inside their company's guest alone (for example via `t3 connect`), granting zero reach to the host box or any sibling guest.

6. **Hand off to company onboarding.**
   - Verify `instrukt status --json` inside the guest reports `machine.configured: true` with no findings, `instrukt install --check` passes, and the operator can reach the guest from their runtime UI.
   - Run `general/procedure/company/onboarding/overview` inside the guest to attach the company repository, knowledge, messaging connectors, and services.

## Outputs

- One running, isolated Linux guest for `<key>` on the target host box, with native Docker verified, single-company `instrukt` and runtime installed and linked, per-company provider sign-in completed, offsite backup configured, and ready for company onboarding.

## Recovery

- **No `/dev/kvm` on a Linux cloud VPS:** Switch from an Incus VM to an Incus unprivileged system container with `security.nesting=true`, or move to a bare-metal/nested-KVM host. Never substitute a privileged Docker container or host socket mount.
- **Native Docker fails inside the guest:** Check `security.nesting=true` (Incus system container) or guest Docker daemon permissions before continuing; fix it before onboarding software-building workloads.
- **Operator cannot reach the guest's runtime:** Confirm per-guest endpoint authentication is enabled, the host firewall allows only the private overlay interface, and guest egress rules do not block the inbound overlay interface.
- **Provider CLI sign-in expects a local browser:** Use the CLI's headless device-code or copy-paste authorization flow so the account holder approves sign-in on their own device without exposing the guest publicly.
