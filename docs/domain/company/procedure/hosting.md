---
description: 'Provision a host box and isolated per-company Linux guest.'
activation_trigger: 'Preparing a host box or provisioning a company guest/VM.'
visibility: public
---

# Company Hosting — Procedure

## Required reads

- [general/policy/onboarding](../../../general/policy/onboarding.md)

## Goal

Stand up one isolated Linux guest for a single company on a host box — carrying standard Linux, systemd, native Docker, `instrukt`, local NATS, the selected agent runtime, and private remote access — with verified filesystem and network isolation, ready for company onboarding (`company/procedure/onboarding/overview`). Every host box follows the same `Host Box -> 1 Linux guest per company` model so a company runs identically on an operator's workstation, a company owner's machine, or a cloud host.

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

2. **Prepare the host box layer (once per host).**
<!-- planned-change:system-bootstrap-and-on-demand-general -->
   - Install and initialize the chosen backend (`limactl` on macOS, or `incus` with a dedicated storage pool and isolated bridge network on Linux). Read the installed tool's `-h` / `--help` for current flags (`general/policy/context-retrieval`).
<!-- change:system-bootstrap-and-on-demand-general -->
   - Install and initialize the chosen backend (`limactl` on macOS, or `incus` with a dedicated storage pool and isolated bridge network on Linux). Read the installed tool's `-h` / `--help` for current flags (`system/policy/context-retrieval`).
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
   - Enforce guest egress isolation on the host network boundary so a company guest cannot reach host-bound runtime ports or sibling guests' published endpoints (`general/principle/trust-and-guardrails`).
   - Connect the host box to the operator's private overlay network (such as Tailscale) without publishing unauthenticated runtime ports to the public internet.

3. **Create the company's Linux guest and prove its isolation boundary.**
   - Provision one fresh Debian or Ubuntu LTS guest named after `<key>` with systemd, zero host filesystem mounts, and bounded CPU, memory, and disk quotas so one company's builds cannot starve siblings (`general/policy/shared-machine-resources`).
   - Before admitting any company secrets or workloads, prove all three checks from inside the guest (`general/principle/grounding`):
     - **Filesystem boundary:** inspect mounted filesystems and confirm no operator host directory or sibling guest path is mounted or readable.
     - **Network egress boundary:** confirm host-bound runtime ports and any sibling guest's published runtime port are unreachable from inside the guest.
     - **Runtime & container readiness:** confirm `systemctl` is running, and for any host admitting software-building workloads, execute a real container run (such as `docker run --rm hello-world`) without host Docker socket access (`docker info` alone is not proof).

4. **Bootstrap the standard single-company stack inside the guest.**
   - Install `instrukt`, the selected agent runtime (such as T3), and the agent CLIs the company uses.
<!-- planned-change:system-bootstrap-and-on-demand-general -->
   - Read each `instrukt` subcommand's `-h` help (`general/policy/context-retrieval`), initialize global configuration (`instrukt config init`), converge host services (`instrukt install`), and adopt and publish the doctrine repositories (`instrukt sync`).
<!-- change:system-bootstrap-and-on-demand-general -->
   - Read each `instrukt` subcommand's `-h` help (`system/policy/context-retrieval`), initialize global configuration (`instrukt config init`), converge host services (`instrukt install`), and adopt and publish the doctrine repositories (`instrukt sync`).
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
   - Configure the company's own model preferences in the guest's `~/.instrukt/agents.yaml` and sign each agent CLI in once under the company's own provider subscription (BYOS). Pass any token or credential only through private secret entry (`general/policy/onboarding`); never log or echo credentials.
   - Configure offsite backup (`instrukt backup`) for the guest's `~/.instrukt/` so the company is recoverable and migration-ready from day one.

5. **Wire remote access.**
   - **Operator access:** Require per-guest authentication on the guest's runtime port, expose it only over host loopback or the operator's private overlay network (such as Tailscale), and link it into the operator's runtime UI (for example via `t3 environment link`). Never record pairing tokens, private IPs, or hostnames in repositories or logs.
   - **Optional technical company-owner access:** When a technical company owner wants direct visibility and steering, pair their personal account directly inside their company's guest alone (for example via `t3 connect`), granting zero reach to the host box or any sibling guest.

6. **Verify readiness and hand off to company onboarding.**
   - Confirm inside the guest that `instrukt status` reports configured global settings with no findings, `instrukt install` check passes, and the operator reaches the guest from their runtime UI.
   - Read `company/procedure/onboarding/overview` and execute it inside the guest to attach the company repository, knowledge, messaging connectors, and services.

## Outputs

- One running, isolated Linux guest for `<key>` on the target host box with verified filesystem isolation, egress blocking, systemd, native container execution (when software building is admitted), single-company `instrukt` and runtime linked, per-company provider sign-in completed, offsite backup configured, and ready for company onboarding.

## Recovery

- **Host directory visible inside a Lima guest:** Stop and destroy the guest, set `mounts: []` and disable host-agent forwarding in the Lima template per https://lima-vm.io/docs/config/mount/, recreate the guest, and repeat the Step 3 isolation proof before loading any company data.
- **No `/dev/kvm` or nested Docker fails on a Linux cloud VPS:** Check the Incus nested-Docker prerequisites (https://linuxcontainers.org/incus/docs/main/faq/#how-can-i-run-docker-inside-an-incus-container) for required host kernel modules and container settings. If the VPS host kernel cannot support nested Docker, host software-building workloads on a bare-metal or nested-KVM Linux host instead — never substitute a privileged Docker container or host socket mount.
- **Operator cannot reach the guest's runtime:** Confirm per-guest endpoint authentication is enabled, the host firewall allows only the private overlay interface, and guest egress rules do not block the inbound overlay interface.
- **Provider CLI sign-in expects a local browser:** Use the CLI's headless device-code or copy-paste authorization flow so the account holder approves sign-in on their own device without exposing the guest publicly.
