---
source_sha256: 427aa481f1c658015d590fddff7dc433c603621ebea8dfe497e12a23d62fade9
model: gemini-4-neon
---
- fill = `project/<project>/spec/verification-substrate` extension point declared by `sdlc/procedure/lifecycle/work/verify` (`sdlc/policy/live-verification`); defines `instrukt` archetypes, real observable surfaces, execution host, isolation primitive, concurrency cap and declared blind spots.
### System archetypes and cheapest honest oracles
- deterministic CLI commands, doc validation, rendering, specs, state migrations -> compiled candidate `instrukt` binary against isolated `TestEnv` -> Tier 0 (compiler + real-binary `TestEnv` integration tests + `insta` snapshots, `project/instrukt/policy/testing`; skip separate live `verifier`).
- daemon concurrency, SQLite locking, git hooks, release install, relocatable runtime publication -> built candidate binary (`./target/debug/instrukt`), real temp git repo hooks, live `instrukt tick` / `instrukt run`, isolated relocatable runtime roots -> Tier 1/2 (isolated-root live smoke executing exact built candidate binary, inspecting filesystem/hook/lock/rendered output effects).
- inbound webhooks and company Slack connector -> local loopback webhook receiver + ephemeral local NATS server as event transport -> Tier 1/2 (isolated-root smoke with candidate binary + ephemeral local NATS server + signed webhook payloads, or org sandbox Slack credential pool for live Slack delivery).
### Execution host, isolation primitive, and concurrency
- execution host = `local` (Docker-free isolated-root execution on verification host; runs on workstations and containerized company workspaces without container privileges; no dedicated live-verification workflow in `.github/workflows/`).
- MUST build `cargo build -p instrukt-cli` once per candidate HEAD and invoke `./target/debug/instrukt` explicitly, NEVER `PATH`-resolved installed binary.
- MUST isolate `INSTRUKT_HOME`, `INSTRUKT_LOG_DIR`, T3 root, scheduler roots (`SYSTEMD_UNIT_PATH`, `INSTRUKT_LAUNCH_AGENTS_DIR`, `INSTRUKT_CRONTAB_FILE`), and only the six relocatable native runtime homes (`CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `OPENCODE_CONFIG_DIR`, `FX_HOME`, `KIRO_HOME`, `PI_CODING_AGENT_DIR`) inside per-slot temp directories paired with a temp git repository (`project/instrukt/policy/testing`, `project/instrukt/spec/feature/publication/agent-entrypoints`).
- MUST inherit `HOME`, broad XDG base directories, and `TMPDIR` unchanged (`sdlc/policy/testing`).
- MUST hold each slot under `scripts/with-runtime-homes.py` (creates one Python `tempfile.TemporaryDirectory`, points every isolated root into it, puts scheduler-command stubs first on `PATH`, runs command, removes directory when command ends including `SIGTERM`); holder = one long-lived command initializing temp git repo with candidate binary (`init`), printing slot env for Driver, waiting bounded time; Driver runs candidate binary with that env and keeps raw evidence in slot directory for Checker.
- MUST tear down by stopping process group of any daemon or NATS server started for slot, then sending `SIGTERM` to holder (removes slot and raw evidence, `general/policy/shared-machine-resources`); NEVER manually delete slot directory.
- max parallel concurrency = 4 isolated slots per host; container stack = none (`verification/Dockerfile.verify` omitted).
### External sandbox credential-pool references
- org-level sandbox Slack workspace and GitHub App test installation secrets referenced by secret name via `instrukt secrets` or CI secrets; NEVER put secret values in repo files.
### Known caveats
- non-relocatable default-only runtime homes (`Antigravity`, `Cursor`, `Grok`) have no home-relocation env var (`project/instrukt/spec/feature/publication/agent-entrypoints`) and are NEVER exercised as live filesystem deliveries against a real user home (`project/instrukt/policy/testing`); verify rendered format and byte/token budgets via pure rendering checks and isolated test fixtures; relocated Claude/fx filesystem checks do not by themselves prove runtime context receipt.
- remote external delivery (real GitHub webhook delivery, live Slack API round-trips) requires org-level sandbox credentials; absent those credentials on execution host, live verification covers up to signed loopback webhook boundary and reports remote-delivery blind spot.
