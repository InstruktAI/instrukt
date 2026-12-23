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

<!-- planned-change:retire-pre-merge-macos-verification -->
| Surface Class | Real Surface | Oracle & Tier |
| --- | --- | --- |
| Deterministic CLI commands, doc validation, rendering, specs, state migrations | Compiled candidate `instrukt` binary against isolated `TestEnv` | Tier 0 — compiler + real-binary `TestEnv` integration tests and `insta` snapshots (`project/instrukt/policy/testing`); skip separate live `verifier` |
| Daemon concurrency, SQLite locking, git hooks, release install, relocatable runtime publication | Built candidate binary (`./target/debug/instrukt`), real temp git repo hooks, live `instrukt tick` / `instrukt run`, and isolated relocatable runtime roots | Tier 1/2 — isolated-root live smoke executing the exact built candidate binary and inspecting filesystem, hook, lock, and rendered output effects |
| Inbound webhooks and company Slack connector | Local loopback webhook receiver and an ephemeral local NATS server as event transport | Tier 1/2 — isolated-root smoke with candidate binary + an ephemeral local NATS server and signed webhook payloads (or org sandbox Slack credential pool when exercising live Slack delivery) |
| CI macOS-runner-only behavior (defects or checks that reproduce only on the GitHub-hosted `macos-latest` runner, not locally or on Linux pull-request CI) | GitHub-hosted `macos-latest` runner executing `.github/workflows/macos.yml` at the pushed candidate commit | Tier 1 (localized surface with optional `test_filter` and `stt_timings`) or Tier 2 (full macOS suite sweep) — trusted default-branch `workflow_dispatch` of `.github/workflows/macos.yml` with `candidate_ref` and `candidate_sha` (`execution_host: ci`), audited from GitHub Actions run metadata and run logs |
<!-- change:retire-pre-merge-macos-verification -->
| Surface Class | Real Surface | Oracle & Tier |
| --- | --- | --- |
| Deterministic CLI commands, doc validation, rendering, specs, state migrations | Compiled candidate `instrukt` binary against isolated `TestEnv` | Tier 0 — compiler + real-binary `TestEnv` integration tests and `insta` snapshots (`project/instrukt/policy/testing`); skip separate live `verifier` |
| Daemon concurrency, SQLite locking, git hooks, release install, relocatable runtime publication | Built candidate binary (`./target/debug/instrukt`), real temp git repo hooks, live `instrukt tick` / `instrukt run`, and isolated relocatable runtime roots | Tier 1/2 — isolated-root live smoke executing the exact built candidate binary and inspecting filesystem, hook, lock, and rendered output effects |
| Inbound webhooks and company Slack connector | Local loopback webhook receiver and an ephemeral local NATS server as event transport | Tier 1/2 — isolated-root smoke with candidate binary + an ephemeral local NATS server and signed webhook payloads (or org sandbox Slack credential pool when exercising live Slack delivery) |
<!-- /planned-change:retire-pre-merge-macos-verification -->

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

Signed exchanges with a controlled Microsoft service double exercise the
client boundary. Keep production trust and endpoint checks intact. Record
where the candidate binary cannot reach the double. There is no declared
Teams sandbox. Local evidence cannot establish public routing, real consent,
file sharing or preservation of bot identity and card content in history.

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

### Execution host, isolation primitive, and concurrency

<!-- planned-change:retire-pre-merge-macos-verification -->
- **Execution host:** `local` by default for local CLI, daemon, hook,
  relocatable-runtime, and loopback webhook/NATS surfaces (Docker-free
  isolated-root execution on the verification host; runs cleanly on
  workstations and inside containerized company workspaces without container
  privileges). For the **CI macOS-runner-only surface class** above, the
  execution host is `ci`, executing through trusted default-branch
  `workflow_dispatch` of `.github/workflows/macos.yml` (`candidate_ref`,
  `candidate_sha`, optional `test_filter`, and optional `stt_timings`).
<!-- change:retire-pre-merge-macos-verification -->
- **Execution host:** `local` by default for local CLI, daemon, hook,
  relocatable-runtime, and loopback webhook/NATS surfaces (Docker-free
  isolated-root execution on the verification host; runs cleanly on
  workstations and inside containerized company workspaces without container
  privileges).
<!-- /planned-change:retire-pre-merge-macos-verification -->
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
<!-- planned-change:retire-pre-merge-macos-verification -->
- **CI macOS verification workflow (`.github/workflows/macos.yml`):**
  - **Trusted dispatch and checkout:** `verifier` dispatches
    `.github/workflows/macos.yml` against `--repo <owner>/<repo>` on the
    CI-host-verified `<default-branch>` with `candidate_ref` (the pushed
    `origin/<slug>/work` branch or ref) and exact 40-hex `candidate_sha`,
    plus optional `test_filter` (nextest `-E` expression; empty runs workspace
    clippy, the full nextest suite, and doctests) and optional `stt_timings`.
    The default-branch workflow stages its own trusted `scripts/ci-macos.sh`,
    checks out `candidate_sha` through `actions/checkout`, verifies
    `git rev-parse HEAD` and `origin`'s `candidate_ref` tip match
    `candidate_sha` before reading candidate files, emits a structured
    `CANDIDATE VERIFICATION IDENTITY` readout, and runs the pinned workspace
    nextest profile with all-test status and duration reporting
    (`scripts/ci-macos.sh`).
  - **Identity and evidence verification:** On a trusted default-branch run,
    `verifier` confirms repository, workflow path
    (`.github/workflows/macos.yml`), `<default-branch>`, and
    `<default-branch-sha>` through the GitHub Actions run API (`gh api`), and
    reads `checked_out_head` equality and per-test results and durations from
    the run log (`gh run view <run_id> --log`). Candidates that modify the
    workflow follow `sdlc/policy/live-verification` and
    `sdlc/procedure/lifecycle/work/verify` without exception.
<!-- change:retire-pre-merge-macos-verification -->
<!-- /planned-change:retire-pre-merge-macos-verification -->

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
<!-- planned:retire-pre-merge-macos-verification -->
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
<!-- /planned:retire-pre-merge-macos-verification -->

## See Also

- [project/instrukt/policy/reliability-checklist](../policy/reliability-checklist.md)
- [sdlc/procedure/lifecycle/work/verify](../../domain/sdlc/procedure/lifecycle/work/verify.md)
