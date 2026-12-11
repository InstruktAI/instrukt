---
source_sha256: c1aeb7d60185b2084e0a0c560b130141877ee000bf0f8ffba26475a28a415879
model: gemini-4-neon
---
- role = project-owned fill for `project/<slug>/spec/codebase-sweep-focus` extension point of `sdlc/procedure/codebase-sweep`, listed under `listed:` in `docs/project/index.yaml` per `general/procedure/index-curation`; supplements, never replaces, walking `project/instrukt/spec/domain/context-map`, the project's domain specs, and the project's policies.
### Tier 1 -- Global cross-cutting focus points
- MUST verify strictly one-way workspace crate DAG in root/member `Cargo.toml` (`project/instrukt/design/architecture/overview`): only `instrukt-cli` may import concrete runtime adapter crates (`instrukt-runtime-t3`), `instrukt-company`, or connector crates (`instrukt-connector-slack`); `instrukt-outside` carries zero `instrukt-*` dependencies.
- MUST check `crates/instrukt-cli/src/` (`authorization.rs`, `wiring/`, `commands/*.rs`) for domain policy, retry loops, or demand predicates belonging in `instrukt-core` or `instrukt-runner`.
- MUST verify one home per concern and storage ceiling (`project/instrukt/principle/one-home-per-concern`, `project/instrukt/design/architecture/homes`, `sdlc/policy/state-storage`): 3-SQLite-database cap (`state/instrukt.db`, `state/history.db`, `state/activity.db`), NATS JetStream as single reactive spine, no pre-effect local outboxes, and every divergence from `project/instrukt/design/architecture/homes` listed under Known divergences or surfaced as drift.
- MUST audit CLI and runner refusal paths outside the three code-enforced boundaries (focused worker grants, object-integrity invariants, external/tenant identity boundaries) for unrecorded spec exceptions (`project/instrukt/policy/standing-agent-freedom`).
- MUST verify zero live runner, company, or CLI paths read a runtime's private database directly (`project/instrukt/spec/domain/runtime`).
- MUST check `sdlc/policy/backward-compatibility-hygiene` and `crates/instrukt-runner/src/installation/_upgrade.rs` for version-tolerance branches leaking into live domain code, cross-context schema coupling in `_upgrade.rs`, and retired satellite migrations eligible for baseline pruning.
### Low-churn pattern census targets
- MUST scan for hardcoded stale `schema_version` literals in non-migration test fixtures instead of `GLOBAL_SCHEMA_VERSION` / `PROJECT_SCHEMA_VERSION`.
- MUST scan for duplicated CLI test harness helpers (`shown()`, `stdout()`, `stderr()`, ad-hoc `Run` wrappers) across `crates/instrukt-cli/tests/cases/`.
- MUST scan for cross-crate `#[path = "../..."]` test imports or test harness helpers querying internal SQLite tables or shelling out to `ps` or `grep` instead of using public boundaries.
- MUST scan for remaining `TQ-07` substring/prefix/pattern string assertions (`.contains(`, `.starts_with(`) in acceptance tests.
### Tier 2 -- Partition hints
- MUST partition deep `principles`, `errors`/`logging`, `security`, and `tests` sweeps by workspace crate: (1) `instrukt-cli` (commands, wiring, authorization, integration test harness); (2) `instrukt-runner` (installation, mcp, consumers, history, standing, backup, self_update); (3) `instrukt-company` + `instrukt-connector` + `instrukt-connector-slack` (shared connector traits/host, conversations, speaker resolution, Slack connector, transcription); (4) `instrukt-todos` (work record, GitHub reflection, workflow engine, eval/activity); (5) `instrukt-core` (config, docs, publication, repository, workspace, state_db); (6) `instrukt-runtime` + `instrukt-runtime-t3` + `instrukt-screening` + `instrukt-outside` + `instrukt-blueprint`.
### Maintenance
- MUST keep this fill concise: remove resolved low-churn census targets once mechanical lints or refactors eliminate the class permanently.
