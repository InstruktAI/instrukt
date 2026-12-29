---
description: Live verification substrate for instrukt — archetype classification (Rust CLI/daemon/orchestrator), real surfaces, Docker-free isolated-root primitive, concurrency cap, and declared blind spots.
---

# Verification Substrate — Spec

## Required reads

- [sdlc/policy/live-verification](../../domain/sdlc/policy/live-verification.md)
- [project/instrukt/policy/testing](../policy/testing.md)
- [project/instrukt/spec/feature/publication/agent-entrypoints](feature/publication/agent-entrypoints.md)

## What it is

Project fill for the `project/<project>/spec/verification-substrate` extension
point declared by `sdlc/procedure/lifecycle/work/verify`, defining `instrukt`'s
archetypes, real observable surfaces, execution host, isolation primitive,
concurrency cap, and declared blind spots (`sdlc/policy/live-verification`).

## Canonical fields

### System archetypes and cheapest honest oracles

| Surface Class | Real Surface | Oracle & Tier |
| --- | --- | --- |
| Deterministic CLI commands, doc validation, rendering, specs, state migrations | Compiled candidate `instrukt` binary against isolated `TestEnv` | Tier 0 — compiler + real-binary `TestEnv` integration tests and `insta` snapshots (`project/instrukt/policy/testing`); skip separate live `verifier` |
| Daemon concurrency, SQLite locking, git hooks, release install, relocatable runtime publication | Built candidate binary (`./target/debug/instrukt`), real temp git repo hooks, live `instrukt tick` / `instrukt run`, and isolated relocatable runtime roots | Tier 1/2 — isolated-root live smoke executing the exact built candidate binary and inspecting filesystem, hook, lock, and rendered output effects |
| Inbound webhooks and company Slack connector | Local loopback webhook receiver and an ephemeral local NATS server as event transport | Tier 1/2 — isolated-root smoke with candidate binary + an ephemeral local NATS server and signed webhook payloads (or org sandbox Slack credential pool when exercising live Slack delivery) |

### Local self-update

Use the isolated runner slot with an explicit private install directory,
an adopted temporary checkout and a separate bare Git repository. Route
the canonical remote at the Git process boundary and serve release,
Linux CI and ancestry responses over loopback. A small locked workspace
with a development executable and a failing test demonstrates that local
updates compile without testing. Supply the native toolchain and linker from
`project/instrukt/spec/domain/runner`. Keep the machine's disk floor intact
(`general/policy/shared-machine-resources`).

Keep the slot alive beyond the launching tick. Hold host work at a
controlled barrier so a second wake can advance while the first update
is running. Observe the worker's terminal effect and reap the slot's
processes before teardown. For a systemd user timer, isolate `systemd-run`
alongside the other scheduler commands. A recording substitute can show
the requested handoff. Only a disposable native manager can establish
survival after the wake job exits.

Loopback Git HTTP and sparse registry fixtures expose request counts
inside tool operations for comparison with the caller totals in
`instrukt status` (`project/instrukt/design/architecture/outside-gate`).
Keep traffic and credentials out of the evidence.

This surface shows replacement, assessment and standing across wakes.
It cannot establish live release authority, a production service restart,
hosted schedule delivery or the peak cost of compiling the full product.

### GitHub issue types and relationships

The isolated tick and loopback GitHub API expose issue types, labels,
descriptions, parent membership and blockers across invocations sharing
one local work record. The API's request count distinguishes an idle
pass from a sweep or a write. Synthetic repositories can exercise missing
targets and refused or silently ignored changes. Hosted organization
settings, permission enforcement and GitHub's presentation require a
disposable repository under the sandbox installation.
### Conversation links in GitHub reflection

In an isolated local slot, run the candidate tick with a disposable runtime
and a loopback GitHub API. Observe the issue description and comments at
that API across claim changes. Use synthetic identities. The loopback
surface proves what leaves instrukt. It cannot establish how GitHub renders
the link or what a connected or unconnected reader sees in a hosted client.
Those checks need a disposable conversation and separate access contexts.

### Machine MCP sign-in

The local CLI and loopback ingress surfaces meet across separate command
processes. In an isolated slot, use a synthetic host client and a loopback
OAuth and MCP service with the candidate receiver and ephemeral NATS.
Follow the command’s link through the receiver and check the identity
observed by the service on a subsequent invocation. Keep the same isolated
home across invocations so that only persisted credentials can bridge them.
This covers the local boundary in `project/instrukt/spec/feature/runner/mcp-access`.
It cannot establish vendor registration, real browser consent or the reach
of revocation at a remote provider.

### Teams conversation intake

Use the local webhook and daemon slots with synthetic company declarations,
temporary credentials and isolated NATS. Exercise the receiver on loopback.
For split placement use separate roots, a TLS-first cluster endpoint and
distinct local stores. Observe acceptance at the destination stream and
delivery at the runtime boundary. A separate reply process uses that same
destination home. Keep private keys and message bodies inside the slot
(`sdlc/policy/security-awareness`).

<!-- planned-change:teams-outreach-parity -->

Signed exchanges with a controlled Microsoft service double exercise the
client boundary. Keep production trust and endpoint checks intact. Record
where the candidate binary cannot reach the double. There is no declared
Teams sandbox. Local evidence cannot establish public routing, real consent,
file sharing or preservation of bot identity and card content in history.

<!-- change:teams-outreach-parity -->

Signed exchanges with a controlled Microsoft service double exercise the
client boundary. Keep production trust and endpoint checks intact. Record
where the candidate binary cannot reach the double. There is no declared
Teams sandbox. Local evidence cannot establish public routing, real consent,
file sharing or preservation of bot identity and card content in history.

Outreach is exercised by separate command processes against the same double,
which keeps what they posted. The double has to keep apart what Microsoft keeps
apart: the two names of a personal chat, a bot's metadata that history omits,
and a missing consent as distinct from an empty chat. It cannot establish that
the real services behave so, or where the app is installed.

<!-- /planned-change:teams-outreach-parity -->

### Product feedback

The local CLI, webhook and daemon surfaces cover
`project/instrukt/spec/feature/runner/product-feedback`. Use separate
isolated sender, ingress and reacting roots, a loopback HTTPS collector,
ephemeral TLS-first cluster NATS with machine credentials and separate
local stores. A controlled screening endpoint, disposable runtime and
local notification command expose the handoff and link without sending
real observations. Keep trust checks enabled and use synthetic text
and credentials only (`sdlc/policy/security-awareness`).

The slot cannot establish public routing, edge abuse limits, hosted
collector readiness, model judgment, private access in a hosted client
or receipt by an external administrator. No live collector or paid model
account is assumed.

### Website chat widget connector

In an isolated local slot, run the candidate `instrukt run` hosting a synthetic
company home declaring a `website` connector (`allowed_origins`, loopback
`listen_port`) alongside an ephemeral local NATS server and optional loopback
TLS SMTP sink. Exercise `GET /chat/<key>/widget.js`, CORS preflight and
unlisted-origin refusal, `POST /chat/<key>/messages` lazy session creation,
`GET /chat/<key>/stream` SSE framing/keepalives/`Last-Event-ID` catch-up,
`GET`/`POST /chat/<key>/verify/<token>` SafeLinks-safe handoff, and
disconnected late-reply delivery over loopback.

Local verification cannot establish live Cloudflare Tunnel edge caching,
edge rate limiting, or cross-browser Shadow DOM rendering across third-party
host sites; those remain declared blind spots unless exercised in a real
browser against the loopback slot.

### Company guests on a hypervisor

`project/instrukt/spec/feature/distribution/company-guests` is observed on real
disposable guests. Run `hosting/provision-guest.sh` against a Lima of its own,
selected with `LIMA_HOME`. Keep that path short, because a guest's control
socket has to fit the operating system's limit. The Linux half runs on Incus
inside such a guest, which gives the script a disposable Linux host box with
its own bridge, access rules and siblings.

A development binary for the guest's architecture stands in for a release that
does not hold the change yet. It refuses the default home inside a guest as it
does anywhere, so it is given another one there. A listener opened on every
address of the host box is the control that has to make the proof fail. The
fleet check runs against the same guests with a recording substitute for
`instrukt events alert`, so no operator is alerted.

Guests are large. Keep the disk floor (`general/policy/shared-machine-resources`),
use at most one Lima guest per slot, and delete the guests and their
`LIMA_HOME` at teardown.

### Company guest applications

`project/instrukt/spec/feature/distribution/company-guest-applications` is
verified at two complementary boundaries using a synthetic one-shot executable
and synthetic Python wheelhouse package (no production credentials, no agent
session, no live tenant):

1. **Isolated real-binary integration suite** (`crates/instrukt-cli/tests/cases/company-guest-applications.rs`)
   executing `hosting/guest-app.sh` and `hosting/fleet-smoke.sh` against real
   `age` (when installed, else deterministic multi-recipient fallback), `flock`,
   `sha256sum`, `tar`, `jq`, `python3 -m venv`, and the built candidate `instrukt`
   binary (`instrukt events alert`, `instrukt tick` delivering through configured
   `runner.notify`, `instrukt backup run`, and `instrukt backup restore`) across
   two isolated synthetic companies. System-level host mutators (`systemctl`,
   `systemd-creds`, `id`/`useradd`/`userdel`/`chown`/`setpriv`/`getent`, and
   `limactl`) are isolated behind fixture stubs so tests never mutate host
   accounts or services; the `systemctl` stub parses and executes the generated
   unit's `Environment=` and `ExecStart=` on `start` while leaving kernel UID
   enforcement and PID-1 timer scheduling to the Linux proof and declared blind
   spots below.
2. **Real Linux (Debian 13) container/guest proof** exercising real Linux
   kernel and systemd primitives without account or credential stubs across two
   isolated synthetic companies (`alpha` and `beta`): real
   `systemd-creds --with-key=host`, `systemd-analyze timespan`/`calendar`,
   dual-recipient `age` encryption/recovery onto a fresh host credential
   identity, dedicated unprivileged system OS user confinement (`useradd`,
   `setpriv --no-new-privs`, and `0750`/`0440`/`a-w` kernel permissions denying
   reads of company `secrets.env`, `state/instrukt.db`, cross-company and
   sibling app configs/state, and writes to deployed releases), `flock -w`, GNU
   `timeout -k`, offline `python3 -m venv` + `--require-hashes` wheelhouse
   deployment, and real `userdel` on retirement (`systemctl` remains stubbed
   inside PID-1-less containers).

Live verification on macOS hosts without `limactl`/Incus (or inside PID-1-less
Linux containers) cannot exercise live PID-1 `systemd` `.timer` activation of
`.service` units or live remote OAuth provider consent/revocation; those remain
declared blind spots alongside bare-metal KVM and real private overlay networks.


### Todos on several computers

Give each computer an isolated root of its own with the candidate binary, a
machine id and a local messaging server. Between them run one more server whose
keys hold exactly the rights `project/instrukt/spec/domain/runner` describes. The
clones share a disposable bare repository. On one host the roots stand for two
computers. Whether each uses the other's files by mistake shows only on two.

On two hosts of one owner the runtime is their real one, linked by its owner,
and the server and repository are reached through a tunnel. The runtime starts
agents with the host's own environment, so the practice project's instructions
have to name the candidate binary; otherwise its agents use the installed one.
Keep the practice project small, and remove its runtime projects, threads,
checkouts and installed tools afterwards.

Observe the home record, where the session runs, the commits that arrive, and
what is left on both sides after delivery. Try the opposite as well: a key with
a company's rights, a build computer that names another linked one, a cut
connection. An absence of 90 minutes needs the real time, since the runner of
the other side keeps its own clock.

This surface cannot establish the owner's live server configuration, the
installed service of a computer, or how the runtime behaves while a laptop
sleeps.


### Execution host, isolation primitive, and concurrency

- **Execution host:** `local` by default for local CLI, daemon, hook,
  relocatable-runtime, and loopback webhook/NATS surfaces (Docker-free
  isolated-root execution on the verification host; runs cleanly on
  workstations and inside containerized company workspaces without container
  privileges).
- **Candidate binary:** Build `cargo build -p instrukt-cli` once per candidate
  HEAD and invoke the built candidate executable explicitly
  (`./target/debug/instrukt`), never a `PATH`-resolved installed binary.
- **Isolation primitive:** Follow `project/instrukt/policy/testing` on
  inheriting the home and isolating application roots, and
  `project/instrukt/spec/feature/publication/agent-entrypoints`:
  - Isolate `INSTRUKT_HOME`, `INSTRUKT_LOG_DIR`, T3 root, scheduler roots
    (`SYSTEMD_UNIT_PATH`, `INSTRUKT_LAUNCH_AGENTS_DIR`,
    `INSTRUKT_CRONTAB_FILE`), and only the six relocatable native runtime homes
    (`CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `OPENCODE_CONFIG_DIR`, `FX_HOME`,
    `KIRO_HOME`, `PI_CODING_AGENT_DIR`) inside per-slot temporary directories
    paired with a temporary git repository.
  - Inherit `HOME`, broad XDG base directories, and `TMPDIR` unchanged
    (`sdlc/policy/testing`).
  - Hold each slot under `scripts/with-runtime-homes.py`, which creates one
    Python `tempfile.TemporaryDirectory`, points every isolated root above into
    it, puts scheduler-command stubs first on `PATH`, runs the command it is
    given, and removes the directory when that command ends, including when it
    is stopped with `SIGTERM`. The slot's holder is one long-lived command
    under it: initialize a temporary git repository inside the slot with the
    candidate binary (`init`), print the slot's environment for the Driver, and
    wait for a bounded time. The Driver runs the candidate binary with that
    environment and keeps its raw evidence inside the slot directory, where
    the Checker reads it.
  - Teardown ends the holder: stop the process group of any daemon or NATS server
    started for the slot, then send `SIGTERM` to the holder, which removes the
    slot and its raw evidence with it (`general/policy/shared-machine-resources`).
    No command deletes the slot directory.
- **Max parallel concurrency:** 4 isolated slots per host.
- **Container stack:** None (`verification/Dockerfile.verify` omitted).

### External sandbox credential-pool references

- Org-level sandbox Slack workspace and GitHub App test installation secrets
  (referenced by secret name via `instrukt secrets` or CI secrets, omitting
  secret values from repository files).

## Known caveats

- **Non-relocatable default-only runtime homes:** Antigravity, Cursor, and Grok
  have no selected home-relocation environment variable
  (`project/instrukt/spec/feature/publication/agent-entrypoints`) and are never
  exercised as live filesystem deliveries against a real user home
  (`project/instrukt/policy/testing`). Their rendered output format and
  byte/token budgets are verified through pure rendering checks and isolated
  test fixtures; relocated Claude/fx filesystem checks do not by themselves
  prove runtime context receipt.
- **Remote external delivery:** Real remote GitHub webhook delivery and live
  Slack API round-trips require org-level sandbox credentials; absent those
  credentials on the execution host, live verification covers up to the signed
  loopback webhook boundary and reports the remote-delivery blind spot.
- **Hosted macOS timing and environment:** A failure that appears only on
  GitHub-hosted `macos-latest` runners, such as a serial test exceeding its
  nextest deadline on a slower shared runner, is a declared blind spot of
  live verification before merge, because pull requests stay independent of
  hosted macOS capacity (`project/instrukt/policy/testing`). After merge,
  nightly `edge-release` and tagged `release` run the full hosted macOS suite.
  A failure there is reported as a bug and fixed forward. The escape
  assessment of such a bug (`sdlc/policy/live-verification`) records
  `escape-unmodelable` naming this caveat, or `regression-graduated` with a
  test that fails without a hosted macOS runner.
  `project/instrukt/policy/reliability-checklist` carries no check that needs
  a hosted macOS runner.

- **Hosting beyond disposable guests:** Joining a real private network, its
  access rules, provider sign-ins, a bare-metal Linux host box with KVM and an
  operator's own launchd session are declared blind spots of the company-guest
  surface.

## See Also

- [project/instrukt/policy/reliability-checklist](../policy/reliability-checklist.md)
- [sdlc/procedure/lifecycle/work/verify](../../domain/sdlc/procedure/lifecycle/work/verify.md)
