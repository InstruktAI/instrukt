---
description: Isolate each hosted company in its own full Linux guest on a uniform host box rather than orchestrating thin single-runtime Docker containers from a shared host runner.
number: 5
date: 2026-12-06
---

# Per-Company Linux Guest Isolation on Uniform Host Boxes — ADR

## Context

Hosting multiple companies on one machine requires hard OS, filesystem, credential, and model-subscription isolation between companies, while still letting an operator observe every company from one runtime UI and later move a company onto another host box (for example from an operator's trial box to a company owner's own machine or a cloud host).

The earlier company-hosting contract placed `instrukt-runner`, local NATS, company connectors, and a shared `state/instrukt.db` on the host while proposing one thin, long-running Docker container per company for the agent runtime alone. That thin-container design carried four structural costs:

- **Docker-in-Docker conflict:** A company with software building enabled needs a real container runtime inside its environment for local container builds and integration tests. Mounting the host Docker socket or running `--privileged` containers breaks the isolation boundary the container exists to enforce.
- **Multi-tenant orchestration inside `instrukt`:** Host-managed containers required bespoke Rust lifecycle management (image/tool syncing, per-container runtime endpoint routing, host-to-container sign-in proxies, and consistent single-company SQLite slicing for export/import out of the host's shared `state/instrukt.db`).
- **Host-coupled model configuration:** Sharing one host `~/.instrukt/agents.yaml` forced per-company `profiles` indirection across companies that use different providers, accounts, and model orders.
- **Asymmetric migration:** Trial hosting on a shared host differed in shape from a dedicated company host, turning company split-off into a cross-model migration rather than moving one self-contained unit.

## Decision

Adopt one uniform hosting model across every host box — operator workstations, company-owned machines, and cloud hosts alike: **a host box runs one full, isolated Linux guest per hosted company**, and each Linux guest runs a standard single-company `instrukt` installation (`instrukt`, local NATS, the selected agent runtime, agent programs, and native Docker).

1. **Uniform guest inside, verified virtualization backend outside:** Every company guest runs the same standard Linux environment (systemd, native Docker, `instrukt`, local NATS, agent runtime, and private overlay networking) with host filesystem access disabled and egress blocked from host runtime ports and sibling guests. Only the host box's virtualization backend varies by deployment target:
   - **Apple Silicon macOS host (e.g. Mac Mini):** Dedicated Linux VM per company via Lima on Apple `Virtualization.framework` with zero host filesystem mounts (`mounts: []`) and no host-agent forwarding, providing both separate kernel and host-filesystem isolation.
   - **Bare-metal or nested-KVM Linux host (`/dev/kvm` available):** Incus virtual machine per company (separate kernel and filesystem).
   - **Non-nested Linux cloud VPS (no `/dev/kvm`, qualified host kernel):** Incus unprivileged system container with nesting enabled (`security.nesting=true`), which provides a consciously qualified user-namespace OS/filesystem boundary (shared host kernel) and supports nested Docker only where the host kernel supplies the required modules and container nesting support; hosts lacking that support cannot host software-building workloads and require a bare-metal or nested-KVM Linux host.
2. **Zero multi-tenant container orchestration in `instrukt`:** Inside its guest, `instrukt` operates as an ordinary single-host installation with its own `~/.instrukt/` (`instrukt.yaml`, `agents.yaml`, `secrets.env`, `state/instrukt.db`, optional `state/history.db`, and company home), its own runtime data, and its own agent program logins. No multi-tenant container manager or per-company SQLite slicer is built into `instrukt`.
3. **Uniform remote access and quiesced host-to-host migration:** Operators link every company guest across any host box into one UI over private authenticated peer links (such as Tailscale with per-guest endpoint auth), and technical company owners may link directly to their own guest alone. Moving or splitting off a company to another host box quiesces the source guest first and transfers its self-contained state (`~/.instrukt/`, runtime data, and provider logins) onto a freshly bootstrapped guest of the same shape, working across CPU architectures.

## Alternatives Considered

- **Thin single-runtime Docker containers orchestrated by a shared host `instrukt-runner`:** Rejected because it blocks native Docker for software-building companies without privileged/socket escapes, duplicates host container orchestration in Rust, couples company model selection to a shared host `agents.yaml`, and requires slicing company rows out of a shared host `state/instrukt.db` on migration.
- **OrbStack Linux machines on macOS:** Rejected for multi-company isolation because OrbStack Linux machines share a single VM kernel across machines and integrate with host files by default, and even its isolated mode does not provide a separate VM kernel per company.
- **Docker with the `sysbox-runc` rootless runtime:** Rejected as the primary abstraction because it still leaves the shared host runner, shared `state/instrukt.db`, and Linux-kernel/distro packaging constraints in place, and does not generalize cleanly to Apple Silicon Mac Mini hosts.
- **Dedicated standalone cloud VPS per company with no host-box nesting:** Rejected as the sole model because operators and multi-company owners host small groups of companies on one Mac Mini or cloud host box before or instead of paying for separate hosts, and want the exact same operational model on every box.

## Consequences

- **Positive:** Native Docker works inside every qualified company guest without privileged host-socket escapes; every company owns its own `agents.yaml`, provider logins, `secrets.env`, and `state/instrukt.db`; migrating a company between any two host boxes keeps the exact same topology with zero SQLite slicing; retires bespoke Rust container-orchestration scope.
- **Positive:** Cross-architecture migration (for example Apple Silicon `arm64` Mac Mini to `x86_64` or `arm64` cloud host) works cleanly via quiesced state-bundle transfer onto the same Linux bootstrap.
- **Negative:** Running a full Linux guest (`instrukt`, local NATS, runtime, and OS services) per company uses more host memory and disk than a thin runtime-only container, fitting small-to-medium host density rather than high-density multi-tenant packing.
- **Negative:** Independently hosted guests hold their own `state/history.db` inside each guest rather than in host-mounted local folders; host-side cross-company history search applies only to local company homes whose confined folders are directly readable on that host, while remote isolated guests are searched locally inside each guest.
- **Negative:** Moving a complete company guest currently transfers three state roots (`~/.instrukt/`, runtime data, and provider CLI logins) and fleet updates of `instrukt`, runtimes, and OS packages happen per guest rather than once per host.
