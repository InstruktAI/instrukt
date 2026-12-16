---
description: 'Project extension-point fill for sdlc/procedure/codebase-sweep: instrukt-specific cross-cutting invariants, low-churn census targets, and crate-level Tier 2 partition hints.'
visibility: local
---

# Codebase Sweep Focus — Spec

## What it is

Project-owned fill for the `project/<slug>/spec/codebase-sweep-focus` extension point declared by `sdlc/procedure/codebase-sweep` (listed under `listed:` in `docs/project/index.yaml` per `general/procedure/index-curation`). It names the `instrukt`-specific cross-cutting checks, low-churn pattern census targets, and crate-level Tier 2 partition boundaries that complement the fixed governing-contract entry points.

## Canonical fields

### Tier 1 — Global cross-cutting focus points

* **Workspace crate DAG (`project/instrukt/design/architecture/overview`):** Verify strictly one-way dependencies in root and member `Cargo.toml` files. Only `instrukt-cli` may import concrete runtime adapter crates (`instrukt-runtime-t3`), `instrukt-company`, or connector crates (`instrukt-connector-slack`); `instrukt-outside` carries zero `instrukt-*` dependencies.
* **Composition-root purity (`crates/instrukt-cli/src/`):** Check `authorization.rs`, `wiring/`, and `commands/*.rs` for domain policy, retry loops, or demand predicates that belong in `instrukt-core` or `instrukt-runner`.
* **One home per concern & storage ceiling (`project/instrukt/principle/one-home-per-concern`, `project/instrukt/design/architecture/homes`, `sdlc/policy/state-storage`):** Verify the 3-SQLite-database cap (`state/instrukt.db`, `state/history.db`, `state/activity.db`), NATS JetStream as single reactive spine, absence of pre-effect local outboxes, and that any divergence from `project/instrukt/design/architecture/homes` is either listed under *Known divergences* or surfaced as drift.
* **Standing-agent freedom (`project/instrukt/policy/standing-agent-freedom`):** Audit CLI and runner refusal paths outside the three code-enforced boundaries (focused worker grants, object-integrity invariants, external/tenant identity boundaries) for unrecorded spec exceptions.
* **Zero live runtime-database reads (`project/instrukt/spec/domain/runtime`):** Verify no live runner, company, or CLI path reads a runtime's private database directly.
* **Forward-migration & upgrade boundary (`sdlc/policy/backward-compatibility-hygiene`, `crates/instrukt-runner/src/installation/_upgrade.rs`):** Check for version-tolerance branches leaking into live domain code, cross-context schema coupling in `_upgrade.rs`, and retired satellite migrations eligible for baseline pruning.

### Low-churn pattern census targets

* Hardcoded stale `schema_version` literals in non-migration test fixtures instead of `GLOBAL_SCHEMA_VERSION` / `PROJECT_SCHEMA_VERSION`.
* Duplicated CLI test harness helpers (`shown()`, `stdout()`, `stderr()`, ad-hoc `Run` wrappers) across `crates/instrukt-cli/tests/cases/`.
* Cross-crate `#[path = "../..."]` test imports or test harness helpers querying internal SQLite tables / shelling out to `ps` or `grep` instead of using public boundaries.
* Remaining `TQ-07` substring/prefix/pattern string assertions (`.contains(`, `.starts_with(`) in acceptance tests.

### Tier 2 — Partition hints

Partition deep `principles`, `errors`/`logging`, `security`, and `tests` sweeps by workspace crate:
1. `instrukt-cli` (commands, wiring, authorization, integration test harness)
2. `instrukt-runner` (installation, mcp, consumers, history, standing, backup, self_update)
3. `instrukt-company` + `instrukt-connector` + `instrukt-connector-slack` (shared connector traits/host, conversations, speaker resolution, Slack connector, transcription)
4. `instrukt-todos` (work record, GitHub reflection, workflow engine, eval/activity)
5. `instrukt-core` (config, docs, publication, repository, workspace, state_db)
6. `instrukt-runtime` + `instrukt-runtime-t3` + `instrukt-screening` + `instrukt-outside` + `instrukt-blueprint`

## Known caveats

* This snippet supplements — never replaces — walking `project/instrukt/spec/domain/context-map`, the project's domain specs, and the project's policies.
* Keep this fill concise: remove resolved low-churn census targets once mechanical lints or refactors eliminate the class permanently.

## See Also

* [project/instrukt/design/architecture/overview](../design/architecture/overview.md)
* [project/instrukt/design/architecture/homes](../design/architecture/homes.md)
* [project/instrukt/policy/standing-agent-freedom](../policy/standing-agent-freedom.md)
* [project/instrukt/policy/testing](../policy/testing.md)
* [sdlc/procedure/codebase-sweep](../../domain/sdlc/procedure/codebase-sweep.md)
