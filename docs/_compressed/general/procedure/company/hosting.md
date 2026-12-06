---
source_sha256: e76ad99d1f37cb40ba6755bf0728e8db4493fae42cece59bff0ecfd46036b74c
model: gemini-4-neon
---
- Required reads = [general/policy/onboarding](../../policy/onboarding.md).
- goal = stand up one isolated Linux guest for a single company on a host box (standard Linux, systemd, native Docker, `instrukt`, local NATS, agent runtime, private remote access) ready for `general/procedure/company/onboarding/overview`; uniform `Host Box -> 1 Linux guest per company` across operator workstation, company owner box, and cloud host.
- preconditions = operator access on target host box (Apple Silicon macOS | bare-metal/nested-KVM Linux | non-nested Linux cloud VPS); unique company slug `<key>` (lowercase letters, digits, dashes); private overlay network (e.g. Tailscale) when remote or shared.
## Steps
1. MUST inspect host OS and Linux `/dev/kvm` availability and select guest backend:
- Apple Silicon macOS (e.g. Mac Mini) -> Linux VM on `Virtualization.framework` (`Lima` | `OrbStack`), native `arm64`, size 2-4 GB RAM/guest for 2-4 concurrent companies, keep bare macOS free of hosted company homes.
- bare-metal | nested-KVM Linux (`/dev/kvm` present) -> Incus VM, full kernel isolation, explicit CPU/memory/disk limits per guest.
- non-nested Linux cloud VPS (no `/dev/kvm`) -> Incus unprivileged system container (`security.nesting=true`), runs systemd + nested Docker without KVM; NEVER fall back to `--privileged` Docker or mounting host `/var/run/docker.sock`.
2. MUST prepare host box once: install/init backend (`limactl` | `orb` on macOS; `incus` with dedicated storage pool and isolated bridge on Linux); enforce guest egress isolation blocking host-bound runtime ports and sibling guest endpoints (`general/principle/trust-and-guardrails`); connect host to private overlay network without exposing unauthenticated runtime ports publicly.
3. MUST create fresh Debian | Ubuntu LTS guest named `<key>` with systemd, native Docker, and bounded CPU/memory/disk quotas (`general/policy/shared-machine-resources`); verify `systemctl` running and `docker run --rm hello-world` | `docker info` succeeds without host Docker socket access.
4. MUST bootstrap single-company stack inside guest: install `instrukt`, selected runtime (e.g. T3), and agent CLIs; run `instrukt config init --global`, `instrukt install`, `instrukt install --check`, adopt doctrine repos (`instrukt sync`); configure company `~/.instrukt/agents.yaml` and sign each agent CLI in once under company BYOS account via private secret entry only (`general/policy/onboarding`), NEVER log/echo credentials; configure offsite `instrukt backup` for `~/.instrukt/`.
5. MUST wire remote access: require per-guest auth on runtime port, expose only over host loopback | operator private overlay (e.g. Tailscale), link into operator runtime UI (e.g. `t3 environment link`), NEVER record pairing tokens or private addresses in repos/logs; optional technical company owner pairs own account directly inside own guest only (e.g. `t3 connect`) with zero host/sibling reach.
6. MUST verify inside guest `instrukt status --json` (`machine.configured: true`, no findings), `instrukt install --check`, and operator runtime UI reachability; then run `general/procedure/company/onboarding/overview` inside guest.
## Outputs
- running isolated Linux guest for `<key>` with verified native Docker, single-company `instrukt`/runtime linked, company BYOS sign-in complete, offsite backup configured, ready for company onboarding.
## Recovery
- no `/dev/kvm` on Linux cloud VPS -> use Incus unprivileged system container with `security.nesting=true` | move to bare-metal/nested-KVM host; NEVER privileged Docker or host socket mount.
- native Docker fails inside guest -> check `security.nesting=true` | guest Docker daemon permissions before software-building workloads.
- operator cannot reach guest runtime -> verify per-guest auth, host firewall allows private overlay interface only, and egress rules do not block inbound overlay interface.
- provider CLI expects local browser -> use headless device-code | copy-paste auth flow without exposing guest publicly.
