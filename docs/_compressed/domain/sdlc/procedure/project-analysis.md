---
source_sha256: 4d15c3340061dce9a9c55ce6540eac29d126f48e1c4cedbfd0e9918620e2d5a9
model: gpt-6.3-astra
---
- goal = systematic codebase analysis -> durable repository-specific snippets legible to AI from first session; every snippet grounded in concrete findings, not templates.
- prerequisites = nonempty source tree, adoption via `instrukt init` (`instrukt.yaml` with `project` slug, `docs/project`, hook sections), snippet-authoring (`general/procedure/doc-snippet-authoring` transitively bringing value contract, doc discipline, agent-facing text and referencing; read `general/spec/snippet-authoring-schema` and `general/procedure/index-curation` on demand for `docs/project/index.yaml`, specialized frontmatter or route to existing procedure, `instrukt docs schema` for folder sections) and agent-artifact governance reads, project-root session with full filesystem read access.
- MUST on rerun read existing `docs/project` and compare git history; NEVER track analysis with markers/metadata files.
### 1. Orientation
- MUST inspect `package.json`, `pyproject.toml`, `Cargo.toml`, `go.mod`, `Gemfile`, `pom.xml`, `build.gradle` or equivalent for language/package manager; list root for structure; check `instrukt.yaml`, `docs/project/`, `AGENTS.md` for integration state.
### 2. Language and Framework Detection
- MUST identify all languages/frameworks: Python `pyproject.toml`, `setup.py`, `requirements.txt` (web/CLI/test frameworks, async patterns); TypeScript/JavaScript `package.json` dependencies/devDependencies (UI/server, bundlers, runners); Go `go.mod` (web/CLI); Rust `Cargo.toml` (application frameworks, async runtimes); others extensions/build files.
### 3. Entry Points and Route/Handler Mapping
- MUST locate executables, CLI entries, server bootstrap; routes, API handler registrations, middleware chains; event handlers, consumers, webhook receivers; scheduled jobs/cron registrations.
### 4. Architecture Pattern Recognition
- MUST identify layers (MVC, hexagonal, clean, monolith/microservice), module organization (feature/layer/domain), state (global/DI/actor), communication (REST/GraphQL/gRPC/WebSocket/queues), DB access (ORM/raw SQL/repository).
- MUST classify before authoring any snippet, not post-write cleanup.
- MUST discover bounded contexts from service/module boundaries, state ownership, domain vocabulary, entries, emitted/consumed events, persistence; package/directory/class earns context only if coherent domain model owned.
- MUST author/refresh `project/<slug>/spec/domain/<context>` only for evidenced bounded context; name ubiquitous language, aggregates, domain events, use cases, context-map position in domain terms; NEVER substitute flat `project/<slug>/concept/domain-model`.
- MUST author/refresh `project/<slug>/spec/feature/<context>/<concept>` for behavioral capabilities under `sdlc/principle/documentation-first-development`; apply `sdlc/procedure/feature-spec-authoring` separately before Gherkin; implementation branches do not establish stakeholder goals; concept durable product/domain noun, never onboarding slug/tool label.
- MUST route service contracts, CLI, generated-doc behavior, conventions/scaffolding to relevant domain/tool spec, policy, procedure or design; NEVER feature spec solely from implementation inventory; actor label irrelevant, classify by behavioral contract/user goal per `sdlc/procedure/feature-spec-authoring`.
- MUST describe current code-grounded behavior without `delivered_by`; future design-delivery snippets carry `delivered_by: [<owning-slug>]`, NEVER invent during brownfield analysis.
- NEVER author source restatements, global policy repetition, or taxonomy filler not changing future-agent behavior.
### 5. Test Pattern and Coverage Model
- MUST characterize test framework/runner config, directories/naming, categories (unit/integration/e2e/contract/snapshot), fixtures/mocks, coverage config if present.
### 6. Dependency Inventory and Role Classification
- MUST catalog roles: core framework/runtime/language; data drivers/ORM/cache; infrastructure logging/monitoring/config; development tests/linters/formatters/build; integration API clients/SDK wrappers/protocols.
### 7. Build and Deploy Model
- MUST document build commands/scripts (`Makefile`, `package.json` scripts, CI config), container builds/orchestration, CI/CD workflows, environment config/secrets management.
### 8. Configuration Structure
- MUST map formats/locations (YAML/JSON/TOML/env), env patterns, flags/conditional config, dev/staging/production setup.
### 9. Git History Patterns
- MUST sample recent history for commit style (conventional/free-form/tickets), branching (trunk/gitflow/feature), review (PR/direct push/approvals), release tags.
### 10. Existing Documentation Inventory
- MUST catalog preserved `.instrukt/adopted/AGENTS.md` (created by `instrukt init` adopting existing root `AGENTS.md`), README coverage, API docs/OpenAPI/generated, ADRs, inline density/style, `docs/` and other docs formats/locations.
- MUST if `modules.todos` enabled (default on adopted repository too) and `instrukt docs validate` reports legacy TeleClaude unknown pending slugs (`pending-slug-unknown`), assess each real remaining need before migrating into `instrukt` todo or removing stale markers/companions; NEVER blindly carry dead slugs.
### 11. Sampling Strategy for Large Codebases
- MUST when analysis exceeds comfortable context: file count > 500 -> focus structure/entries/config, deeply sample 2-3 representative modules not shallow full scan; monorepo -> root manifest/shared infrastructure first then largest/most active package; prioritize `src/`, `lib/`, `app/`, `cmd/` before `vendor/`, `node_modules/`, `dist/`, `build/`; tight context -> fewer higher-quality snippets vs shallow coverage.
### 12. Convention Inference Rules
- MUST infer from evidence: sample function/variable/file naming across modules, report dominant camelCase/snake_case/PascalCase/kebab-case; errors returned/thrown/Result/custom hierarchy; logging library/structured vs unstructured; imports grouping (stdlib/third-party/local) and absolute/relative preference.
### 13. Decision Boundaries
- MUST infer when evidence unambiguous; mixed/insufficient -> preserve ambiguity ("observed X in some files, Y in others"); unknowable intent -> mark `<!-- human-review: reason -->` for human follow-up.
### 14. Snippet Output
- MUST conform to `general/spec/snippet-authoring-schema`; qualified project IDs `project/<slug>/...` from `project` slug in `instrukt.yaml`; flat IDs such as `project/<slug>/design/architecture` valid; nested spec IDs only earned domain/classified feature specs.
- MUST reference actual package names, file paths, observed patterns, never generic placeholders; cover only applicable categories.
- MUST apply `general/policy/snippet-value-contract` to each candidate; skip generic structure/conventions already implied by stdlib/framework/global policy; signal not coverage.
- PREFER reverse pointer (`See also: <global policy ID>`) when implementing global policy, not restatement.
- candidate spec `project/<slug>/spec/domain/<context>` = coherent bounded context with vocabulary, state ownership, events, entries, invariants.
- candidate spec `project/<slug>/spec/feature/<context>/<concept>` = durable behavioral contract under `sdlc/principle/documentation-first-development`, Gherkin only admitted goals per `sdlc/procedure/feature-spec-authoring`.
- candidate design `project/<slug>/design/architecture` = durable intent code cannot express, non-obvious layering/constraint/topology.
- candidate policy `project/<slug>/policy/conventions` = divergence from global language policy agents must respect; global answers rest.
- candidate spec `project/<slug>/spec/dependencies` = constraints invisible in manifest (pin/choice rationale); else manifest authority.
- candidate spec `project/<slug>/spec/entry-points` = non-obvious wiring (conditional registration/side-effect imports); else quick source read.
- candidate design `project/<slug>/design/test-strategy` = nonstandard testing agents must follow (fixtures/coverage philosophy/specific frameworks), not generic runner.
- candidate spec `project/<slug>/spec/build-deploy` = constraints invisible in CI YAML (step reason/failure prevented); else YAML authority.
- candidate spec `project/<slug>/spec/configuration` = project-specific semantics; implementing global policy -> MUST write reverse pointer (`See also: <global policy ID>`) and stop, never duplicate.
- candidate spec `project/<slug>/spec/verification-substrate` = via `sdlc/procedure/verification-bootstrap`: archetypes, execution host, live surfaces, isolation primitive, seeders, blind spots (`sdlc/policy/live-verification`).
- candidate policy `project/<slug>/policy/reliability-checklist` = paired with `verification-substrate` via `sdlc/procedure/verification-bootstrap`, diff-triggered live checks from real escapes (`sdlc/policy/live-verification`).
- candidate spec `project/<slug>/spec/codebase-sweep-focus` = optional fill for `sdlc/procedure/codebase-sweep` when repo has recurring cross-cutting invariants, low-churn drift patterns, or custom Tier 2 partition boundaries beyond domain specs (list under `listed:` in `docs/project/index.yaml`); else omit and let `codebase-sweep` walk fixed governing-contract entry points alone; refresh on reruns if present and stale.
- MUST if either verification fill absent/stale for runtime surfaces execute `sdlc/procedure/verification-bootstrap` to establish/refresh both and earned stack.
### 15. Agent Bootstrap Content (project index decision)
- MUST apply matching case, not improvise.
- ambient set = `expanded` rules every repo session acts on; `listed` only extension-point fills and rare pointers every session needs before task names them; reference specs/feature specs/designs/ADRs outside `index.yaml`, retrieved via `instrukt docs index`.
- Case 1: `.instrukt/adopted/AGENTS.md` exists (preserved by `instrukt init`) -> MUST review with human; purpose snippet first in `expanded` of `docs/project/index.yaml`; migrate every durable instruction to appropriate `docs/project/` snippet; select only ambient set; remove preserved file once nothing unplaced; commit overwrites root `AGENTS.md` with rendering.
- Case 2: `docs/project/index.yaml` already selects snippets, no `.instrukt/adopted/AGENTS.md` -> MUST respect selection/purpose, place knowledge under `docs/project/`, add index entries only earned ambient placement.
- Case 3: substantive standalone runtime-specific instruction file, no `.instrukt/adopted/AGENTS.md` -> MUST respect by default; NEVER auto-migrate/delete; migration to `docs/project/` requires explicit human decision.
- Case 4 (greenfield): empty selection/no prior files -> MUST write purpose snippet first in `expanded`, select only ambient set in `docs/project/index.yaml` -> lean rendered `AGENTS.md`, reference snippets on demand.
- Case 5: former `AGENTS.master.md` at root/subfolder source of adjacent `AGENTS.md` -> no rendering/agent reach; MUST move `## Purpose` to purpose snippet first in `expanded`, remaining content to appropriate `docs/project/` snippets, select only ambient set in `docs/project/index.yaml`, delete master; document under `docs/` selected by index stays regardless of name.
- anomaly: both `.instrukt/adopted/AGENTS.md` (or hand-authored `AGENTS.md`) and substantive runtime-specific file loaded into same session by configured runtime -> MUST halt automatic migration, flag competing sources for human authority decision before proceeding.
- outputs = schema-valid snippets under `docs/project/`, concise created/updated summary.
- MUST on mid-run failure report completed/remaining; MAY keep valid snippets; rerun safe -- merge preserves human edits/prevents duplication.
