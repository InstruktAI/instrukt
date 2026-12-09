---
description: Instrukt's bounded contexts, their module placement and directed relationships.
---
# Context Map — Spec

## What it is

The semantic map of instrukt: fourteen bounded contexts with separate ownership,
thirteen assembled into modules with downward dependencies and one, distribution,
outside the binary. Contexts own behavior;
modules determine which capabilities are enabled. The map indexes their domain
contracts and the designs governing their relationships.

## Ownership boundary

This map indexes the bounded contexts and their relationships; each context's
domain spec owns its behavior. The map is not an additional bounded context.

## Canonical fields

### Bounded contexts


| Context | Owns | Domain spec |
| --- | --- | --- |
| docs | Snippet model, validation, index reading and retrieval | `project/instrukt/spec/domain/docs` |
| configuration | Layered settings (including global-only machine release channel), company homes with their own settings and secrets, role classes/scoped bundles/model selection, App declarations, secrets, validation, migration and interpolation | `project/instrukt/spec/domain/configuration` |
| publication | Committed-state publication, index patching, rendering of the global agent files, of committed `AGENTS.md` files and of a company's plugin with its catalog entry, agent settings, adoption claims, editor schemas and the `instrukt status` report | `project/instrukt/spec/domain/publication` |
| repository | Repository initialization, git hooks and commit composition | `project/instrukt/spec/domain/repository` |
| specs | Use-case inventory, test bindings and reservation | `project/instrukt/spec/domain/specs` |
| runtime | Vendor-neutral runtime adapter boundary, universal live spine, structured turn correlation, progressive optional capabilities, runtime declarations, and concrete runtime adapters (starting with T3) | `project/instrukt/spec/domain/runtime` |
| workspace | Living-workspace envelopes, scoped discovery and recoverable lifecycle | `project/instrukt/spec/domain/workspace` |
| blueprint | Revision-keyed structural graphs, graph queries and use-case trace joins | `project/instrukt/spec/domain/blueprint` |
| work | Local work record as its only copy, one-way GitHub reflection with people's controls read back once, App credential/actor boundary, artifacts and stamps; evaluation evidence in the activity store, its lenses and report | `project/instrukt/spec/domain/work` |
| workflow | Configured state derivation, transitions and integration gate | `project/instrukt/spec/domain/workflow` |
| runner | Runtime dispatch, standing agents (including checkout-free platform execution), event sources, scheduled ticks, agents' MCP access, per-computer searchable history, encrypted home backup with guarded restore, and channel-gated self-update with breaking-release hold | `project/instrukt/spec/domain/runner` |
| company | Connectors, the conversations they carry bound to agent sessions, who is answered, explicit replies and curated working status posted back, the active speaker of each turn, and knowledge proposals | `project/instrukt/spec/domain/company` |
| screening | Internal capability-free calls to the configured OpenAI-compatible model endpoint (`llm.screening`) and stateless untrusted-text safety screening (`instrukt is-safe`) | `project/instrukt/spec/domain/screening` |
| distribution | The release, the release installer and the instrukt cockpit skill | `project/instrukt/spec/domain/distribution` |


### Modules

| Module | Contexts | Availability and dependencies |
| --- | --- | --- |
| core | docs, configuration, publication, repository, specs, workspace | Always on; independent of optional modules; receives compiled runtime declarations and environment-only caller identity from `runtime` via CLI wiring |
| blueprint | blueprint | Implicit whenever project-only `modules.todos` is active (no separate `modules.blueprint` toggle); uses core repository information and a graph engine |
| todos | work, workflow, runner, runtime | Project-only switchable work record and workflow (`modules.todos`, default on for adopted repos; implicitly enables blueprint); GitHub and runtime adapter required; runner autostart or manual concerns todos only |
| history | runner's extraction, retained conversations and merged search; runtime cold text source | Global-only (`modules.history`, default on); local operations need no NATS; uses runtime's non-live `ColdTextSource` for extraction; merged search travels over the cluster NATS endpoint, without requiring `runner.runtime` |
| events | runner's event sources, NATS spine, and standing-agent dispatch; runtime | Always active whenever `runner.runtime` is configured (and intake/publication on a receive-only ingress); no module switch; shares the single runner process |
| conversations | company, runtime | Given by a company home's declared connector; runtime adapter required; served by the long-lived `instrukt run` |
| screening | screening | Given by global `llm.screening` settings; an OpenAI-compatible model endpoint required |

Distribution is in no module: it is release tooling and the skill beside
the binary, reaching it only through its command surface.

Events are part of the runner's semantic boundary, not a separate bounded
context or switchable module: whenever `runner.runtime` is configured on a
computer, event transport and standing procedure activation run automatically
independently of `modules.todos` and todo autostart. A flavor declares its
switchable module requirements through `requires`. Eval has no module or
switch: stamps carry model, version and eval fingerprint, and work's
evaluation evidence is kept on every home whatever `modules.todos` —
governed actions by every invocation, session attribution and runtime-activity
capture wherever the runner runs with a selected runtime, capture only where
that runtime offers behavioral activity. `instrukt eval query`, `instrukt eval
report` and the flavor's report procedure read it. Delivery outcomes exist
only where work passes through the record; behavior measures exist wherever
agents act.

A report covering other computers reaches them through the runner's fleet query
over the cluster connection each computer already has, whether or not history
is on there; it adds no module, switch or connection.

### Context relationships

Cold dialogue and retention extend the existing relationships. Runtime supplies
neutral cold-source evidence and guarded purge/reconciliation to runner;
company supplies dialogue membership and a hosted-home catalog through
runner-declared, CLI-wired interfaces; work supplies protected native-session
identities; configuration supplies destructive-retention admission. Runner
owns history capture in `state/history.db`, declared to runner's backup-first
upgrade boundary (`project/instrukt/spec/feature/runner/module-installation`),
through which configuration's machine-owned global retention conversion also
runs; explicit history extraction executes synchronously without a request
store, thread retention keeps pass outcomes ephemeral in memory and structured
logs without a persisted store, and runtime's own command record is the
durable evidence of each retention deletion. Their composition is
`project/instrukt/design/architecture/overview`; each participant's decisions
remain in its domain spec under `sdlc/policy/domain-ownership`.

Work's runtime activity is the behavioral extractor. Through the
runner-declared behavioral-extraction interface, which work implements and
the CLI wires, the runner's maintenance asks work to capture and retention
reads work's completion answer. The runner reads no activity store, gains no
bounded context and takes no crate dependency on work; capture and evaluation
stay outside the retention implementation
(`project/instrukt/design/architecture/evaluation-evidence`).

Customer / Supplier rows name the supplier first and the customer second.
The labels follow `sdlc/spec/domain-spec`; direction describes contract use,
not permission for an upstream module to depend on its consumer.

<!-- planned-change:restore-company-analysis -->
| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| configuration → docs | Customer / Supplier | Read-time configuration interpolation through the CLI |
| configuration → publication | Customer / Supplier | Project slug, runtime choice and configuration migration operation |
| configuration → repository | Customer / Supplier | Project slug, runtime choice, project-only `modules.todos` switch, role/App references and non-bot author settings |
| blueprint → runner | Customer / Supplier | Blueprint-owned release pin and tool lifecycle consumed by module installation |
| configuration → blueprint | Customer / Supplier | Project-only `modules.todos` enablement (implicit blueprint activation) and `blueprint.engine` selection |
| configuration → work, workflow, runner | Customer / Supplier | Board, approval gates, runtime choice, role classes/scoped grants/model selection, App configuration, runner settings and company homes |
| configuration → company | Customer / Supplier | Company homes with their settings, members, resolved secrets and declared connectors, plus admitted global `llm.transcription` settings (withheld alone when invalid so screening, `modules.todos`, and company conversations run unchanged) and optional `api_key` resolution from `~/.instrukt/secrets.env` (`project/instrukt/spec/feature/configuration/layered-configuration`) |
| company → configuration | Published language | Each connector kind's declaration, which configuration validates a company home's `connectors:` against (`project/instrukt/spec/domain/configuration`) |
| runtime → configuration | Published language | Each compiled runtime's declaration (`RuntimeDeclaration` values, capability flags, shipped instruction catalog, and static legacy-history normalizer hook) and environment-only caller-identity lookup, installed once at CLI startup (`project/instrukt/spec/domain/runtime`, `project/instrukt/spec/domain/configuration`) |
| runtime → publication | Customer / Supplier | Optional configured agent runtimes and their instruction homes reported by the selected runtime's adapter for global agent files; core-declared interface wired by the CLI |
| runtime → runner | Customer / Supplier | Universal live adapter spine (`start`/`start_or_wake` primitives, `send`, `read_state`, `caller_identity`, `execution_root`, `list`), structured active/recent turn observations with zero live runtime-database reads, and declared optional progressive capabilities (`project/instrukt/spec/domain/runtime`, `project/instrukt/spec/feature/runtime/adapter`) |
| runtime → company | Customer / Supplier | Live `read_state` with structured active/recent turn correlation and neutral opening-input data for fail-closed active-speaker resolution and live turn tracking, plus idempotent start and send primitives |
| runtime → work | Customer / Supplier | Runtime session references stored on todos and review evidence without translating native runtime mechanics |
| runtime → workflow | Customer / Supplier | Runtime capability vocabulary declared in `workflow.yaml` `requires` (`project/instrukt/spec/feature/runtime/adapter`) |
| runner → company | Customer / Supplier | Local NATS JetStream conversation publication handle (`INSTRUKT_CONVERSATIONS`), shared keyed-concurrency consumer runtime (`company-conversations`), keyed start and present-idle rollover orchestration, identity envelopes and the state database handle |
| company → runner | Customer / Supplier | Thin connector hosting (publishing raw addressed provider messages to `INSTRUKT_CONVERSATIONS` and running watermark-based reconnect scans), keyed conversation message handler supplied to runner's shared consumer runtime in `instrukt run`, conversation assignment lookup, upgrade-boundary watermark seeding, and a connector's direct message to one person for MCP sign-in — declared by runner, implemented by company and wired by the CLI |
| work → company | Customer / Supplier | The state database's file, writer lock and migrations, holding the minimal restart-surviving conversation tables (`connected_conversations`, `conversation_turns`, `connector_watermarks`, `connector_states`) |
| work, runner, company → CLI admission | Published language | Owner-supplied todo attempts, standing/scheduled assignment facts and conversation assignments for the recognized caller; core-declared lookup wired by the CLI |
| work GitHub boundary → runner, repository | Customer / Supplier | Installation credential and verified bot-actor interfaces, composed by CLI wiring without reversing crate dependencies |
| docs → publication | Customer / Supplier | Snippet identity, validation, `index.yaml` and `schema.yaml` model, and reference model |
| publication → docs | Customer / Supplier | Published corpus/index/commit for ordinary retrieval; explicit immutable release-base values only for CI skill-target validation |
| publication → work | Customer / Supplier | Eval fingerprint recorded per published commit, copied into stamps |
| publication → repository | Customer / Supplier | Sync and committed-entrypoint rendering invoked by repository hook sections |
| blueprint → repository | Customer / Supplier | Graph generation invoked by hooks for a push or pull advancing main; CLI wires the core-declared interface |
| docs → specs | Customer / Supplier | Feature-spec use-case inventory and pending markers |
| specs → blueprint | Customer / Supplier | Use-case inventory and test bindings joined to the graph for traces (trace is blueprint's) |
| configuration → specs | Customer / Supplier | Project slug identifying the repository inventory |
| workflow → docs | Customer / Supplier | Declared flavor roles validated through a core interface when todos is enabled |
| work → docs | Customer / Supplier | Existence of todo slugs named by pending docs, only with todos enabled |
| work → repository | Customer / Supplier | Todo existence through a core-declared interface wired by the CLI when todos is enabled |
| work → workflow | Customer / Supplier | Artifacts, stamps and facts from which state is derived |
| workflow → runner | Customer / Supplier; Published language | Computed state, transitions and finalize-ready event used for dispatch |
| work → runner | Customer / Supplier | Work reads and command-contract writes: claims and reflection flushes, last-fired stamps, automatic holds, expired-record purge and per-role session bindings |
| runner → work | Customer / Supplier | Event-log append used when the finalize-ready stamp records `workflow.finalized` |
| docs → runner | Customer / Supplier | Procedures and their event subscriptions |
| publication → workflow | Customer / Supplier | Published flavor manifest (`workflow.yaml`: orchestrator, requires, roles) from the selected domain's `docs/domain/<x>/workflow/` |
| publication → runner | Customer / Supplier | Project checkout paths recorded in publication state |
| repository → workflow | Customer / Supplier | Candidate integration branch and exact-commit main advancement |
| runner → workflow | Published language | `runner.ci_completed` wakes the integrator to assess candidates; `runner.main_failing` and `runner.dependency_failing` supply their respective failed-check evidence |
| repository → publication | Customer / Supplier | Hook-section state read by `instrukt status` |
| publication → distribution | Published language | `instrukt status`, the state the cockpit skill reads |
| configuration, repository, runner → distribution | Published language | `instrukt config`, `instrukt init` and `instrukt install`, the commands the cockpit runs |
<!-- change:restore-company-analysis -->
| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| configuration → docs | Customer / Supplier | Read-time configuration interpolation through the CLI |
| configuration → publication | Customer / Supplier | Project slug, runtime choice and configuration migration operation |
| configuration → repository | Customer / Supplier | Project slug, runtime choice, project-only `modules.todos` switch, role/App references and non-bot author settings |
| blueprint → runner | Customer / Supplier | Blueprint-owned release pin and tool lifecycle consumed by module installation |
| configuration → blueprint | Customer / Supplier | Project-only `modules.todos` enablement (implicit blueprint activation) and `blueprint.engine` selection |
| configuration → work, workflow, runner | Customer / Supplier | Board, approval gates, runtime choice, role classes/scoped grants/model selection, App configuration, runner settings and company homes |
| configuration → company | Customer / Supplier | Company homes with their settings, members, resolved secrets and declared connectors, plus admitted global `llm.transcription` settings (withheld alone when invalid so screening, `modules.todos`, and company conversations run unchanged) and optional `api_key` resolution from `~/.instrukt/secrets.env` (`project/instrukt/spec/feature/configuration/layered-configuration`) |
| company → configuration | Published language | Each connector kind's declaration, which configuration validates a company home's `connectors:` against (`project/instrukt/spec/domain/configuration`) |
| runtime → configuration | Published language | Each compiled runtime's declaration (`RuntimeDeclaration` values, capability flags, shipped instruction catalog, and static legacy-history normalizer hook) and environment-only caller-identity lookup, installed once at CLI startup (`project/instrukt/spec/domain/runtime`, `project/instrukt/spec/domain/configuration`) |
| runtime → publication | Customer / Supplier | Optional configured agent runtimes and their instruction homes reported by the selected runtime's adapter for global agent files; core-declared interface wired by the CLI |
| runtime → runner | Customer / Supplier | Universal live adapter spine (`start`/`start_or_wake` primitives, the start taking a keyed start's in-memory turn files beside the captured request, `send`, `read_state`, `caller_identity`, `execution_root`, `list`), structured active/recent turn observations with zero live runtime-database reads, declared optional progressive capabilities, and each runtime's declared turn-file limits (`project/instrukt/spec/domain/runtime`, `project/instrukt/spec/feature/runtime/adapter`) |
| runtime → company | Customer / Supplier | Live `read_state` with structured active/recent turn correlation and neutral opening-input data for fail-closed active-speaker resolution and live turn tracking, idempotent start and send primitives (a follow-up send carrying its turn's files; an opening's files reach the start through runner's keyed start), and the selected runtime's declared turn-file limits |
| runtime → work | Customer / Supplier | Runtime session references stored on todos and review evidence without translating native runtime mechanics |
| runtime → workflow | Customer / Supplier | Runtime capability vocabulary declared in `workflow.yaml` `requires` (`project/instrukt/spec/feature/runtime/adapter`) |
| runner → company | Customer / Supplier | Local NATS JetStream conversation publication handle (`INSTRUKT_CONVERSATIONS`), shared keyed-concurrency consumer runtime (`company-conversations`), keyed start (which hands an opening turn's in-memory files to the runtime start on its first try and its replay, never persisting them) and present-idle rollover orchestration, identity envelopes and the state database handle |
| company → runner | Customer / Supplier | Thin connector hosting (publishing raw addressed provider messages to `INSTRUKT_CONVERSATIONS` and running watermark-based reconnect scans), keyed conversation message handler supplied to runner's shared consumer runtime in `instrukt run`, conversation assignment lookup, upgrade-boundary watermark seeding, and a connector's direct message to one person for MCP sign-in — declared by runner, implemented by company and wired by the CLI |
| work → company | Customer / Supplier | The state database's file, writer lock and migrations, holding the minimal restart-surviving conversation tables (`connected_conversations`, `conversation_turns`, `connector_watermarks`, `connector_states`) |
| work, runner, company → CLI admission | Published language | Owner-supplied todo attempts, standing/scheduled assignment facts and conversation assignments for the recognized caller; core-declared lookup wired by the CLI |
| work GitHub boundary → runner, repository | Customer / Supplier | Installation credential and verified bot-actor interfaces, composed by CLI wiring without reversing crate dependencies |
| docs → publication | Customer / Supplier | Snippet identity, validation, `index.yaml` and `schema.yaml` model, and reference model |
| publication → docs | Customer / Supplier | Published corpus/index/commit for ordinary retrieval; explicit immutable release-base values only for CI skill-target validation |
| publication → work | Customer / Supplier | Eval fingerprint recorded per published commit, copied into stamps |
| publication → repository | Customer / Supplier | Sync and committed-entrypoint rendering invoked by repository hook sections |
| blueprint → repository | Customer / Supplier | Graph generation invoked by hooks for a push or pull advancing main; CLI wires the core-declared interface |
| docs → specs | Customer / Supplier | Feature-spec use-case inventory and pending markers |
| specs → blueprint | Customer / Supplier | Use-case inventory and test bindings joined to the graph for traces (trace is blueprint's) |
| configuration → specs | Customer / Supplier | Project slug identifying the repository inventory |
| workflow → docs | Customer / Supplier | Declared flavor roles validated through a core interface when todos is enabled |
| work → docs | Customer / Supplier | Existence of todo slugs named by pending docs, only with todos enabled |
| work → repository | Customer / Supplier | Todo existence through a core-declared interface wired by the CLI when todos is enabled |
| work → workflow | Customer / Supplier | Artifacts, stamps and facts from which state is derived |
| workflow → runner | Customer / Supplier; Published language | Computed state, transitions and finalize-ready event used for dispatch |
| work → runner | Customer / Supplier | Work reads and command-contract writes: claims and reflection flushes, last-fired stamps, automatic holds, expired-record purge and per-role session bindings |
| runner → work | Customer / Supplier | Event-log append used when the finalize-ready stamp records `workflow.finalized` |
| docs → runner | Customer / Supplier | Procedures and their event subscriptions |
| publication → workflow | Customer / Supplier | Published flavor manifest (`workflow.yaml`: orchestrator, requires, roles) from the selected domain's `docs/domain/<x>/workflow/` |
| publication → runner | Customer / Supplier | Project checkout paths recorded in publication state |
| repository → workflow | Customer / Supplier | Candidate integration branch and exact-commit main advancement |
| runner → workflow | Published language | `runner.ci_completed` wakes the integrator to assess candidates; `runner.main_failing` and `runner.dependency_failing` supply their respective failed-check evidence |
| repository → publication | Customer / Supplier | Hook-section state read by `instrukt status` |
| publication → distribution | Published language | `instrukt status`, the state the cockpit skill reads |
| configuration, repository, runner → distribution | Published language | `instrukt config`, `instrukt init` and `instrukt install`, the commands the cockpit runs |
<!-- /planned-change:restore-company-analysis -->

Two-channel release distribution adds one crossing from the CLI composition root
(`project/instrukt/spec/domain/distribution`):

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| CLI binary (`instrukt-cli`) → distribution | Published language | `instrukt --version`, the version or edge build identity the installer compares with the release |

Automatic review adds these crossings; their composition is the review gate in
`project/instrukt/design/architecture/overview`.

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| configuration → runner, work, workflow | Customer / Supplier | The per-project automatic-review opt-in |
| work → configuration, runner | Customer / Supplier | The readiness of the project identity to observe and of the reviewer identity to publish, consulted where the opt-in is admitted and by installation inspection |
| work → runner | Customer / Supplier | Whether a pull request is a todo's, whether a commit carries a verdict and which review evidence is current for it; recording or withdrawing a derived approval and publishing outstanding verdicts through work's command contract |
| runner → work | Customer / Supplier | A commit's review requests, each with its number, its standing (queued, selected, handed over to a named session, or ended with its disposition), the session it reached and its pinned base, consulted when a head verdict is admitted |
| work → workflow | Customer / Supplier | Which review evidence is current for a commit and whether a candidate's derived approval is one GitHub does not show yet: the only source of a non-todo head's approval and of exemptions in coverage, and with the review status the source of a candidate's result |
| workflow → runner | Customer / Supplier | An active candidate's review coverage, derived from the repository, work's answer, the runner's red observation of the canonical head and the runner's answer on each uncovered commit's named session; for a held candidate, which uncovered commits wait on which session's decision, and whether the candidate owes its own review |
| runner → workflow | Customer / Supplier | Whether the selected runtime holds a named session (composed by runner over runtime's `read_state` and project-verification checks with runner's delivery-eligibility rules), consulted for each uncovered commit's authoring session when coverage is derived |
| runner → workflow | Published language | `runner.candidate_held` tells the integrator which candidate is held and for whose decisions |

The commit-time review-routing choice adds one crossing, whether or not the
project opted in to automatic review
(`project/instrukt/spec/feature/repository/attributed-commit`, Review routing).

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| work → repository | Customer / Supplier | Admission and recording of the exemption a commit's author chooses when committing, through a core-declared interface the CLI wires; consulted by `instrukt repo commit` once the commit exists |

Fleet attention adds these crossings
(`project/instrukt/spec/feature/runner/fleet-attention`):

<!-- planned-change:hold-records-who-it-waits-on -->
| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| runner → work | Customer / Supplier | The fleet-attention contract, called inside work's transaction for each change it makes on this computer to a todo's status, hold or attempts, with that change's facts; the runner decides the conditions and appends their events |
| work → runner | Customer / Supplier | A project's active todos with their status and holds, read when a raise is admitted and when a runner-observed condition opens an attention episode |
| workflow → runner | Customer / Supplier | Whether a claimed todo waits on a person, carried by the existing assignment and read when a claimed session's input wait is observed |
<!-- change:hold-records-who-it-waits-on -->
| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| runner → work | Customer / Supplier | The fleet-attention contract, called inside work's transaction for each change it makes on this computer to a todo's status, hold or attempts, with that change's facts; the runner decides the conditions and appends their events |
| work → runner | Customer / Supplier | A project's active todos with their status and holds, read when a raise is admitted and when a runner-observed condition opens an attention episode |
| workflow → runner | Customer / Supplier | Whether a claimed todo is held and whether it waits on a person, carried by the existing assignment and read when a claimed session's input wait is observed |
<!-- /planned-change:hold-records-who-it-waits-on -->

Maintenance attention adds these crossings
(`project/instrukt/spec/feature/runner/maintenance-attention`):

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| publication → runner | Customer / Supplier | A project's published commit, read from publication state beside its checkout path |
| repository → runner | Customer / Supplier | Each hook's last run in a repository — the outcome of the sync it started and of its graph handoff — through the hook-status query behind `instrukt hooks status` |
| work → runner | Customer / Supplier | Through its GitHub boundary, the proposal pull-request lookup and opening answer that GitHub cannot be asked apart from a refusal, as the proposal credential's readiness does |
| runner → workflow | Published language | The project `instrukt.upkeep.*` families wake the project's integrator, a company home's included; they authorize nothing by themselves |

The evaluation report across computers adds these crossings
(`project/instrukt/spec/feature/work/eval-report`). The runner owns the fleet
query and the fleet membership record (`project/instrukt/spec/domain/runner`);
work owns what a computer answers, which computers a report covers and how
their answers pool.

<!-- planned-change:restore-company-analysis -->
| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| runner → work | Customer / Supplier | The fleet query, carrying the evaluation report's request to the computers it covers and returning each answer or why there is none, and the fleet membership record, read by the report on the asking computer |
| work → runner | Customer / Supplier | This computer's answer to an evaluation request, through the evaluation-answer interface the runner declares, work implements and the CLI wires; the runner's responder returns it unread |
| publication → work | Customer / Supplier | The projects a home publishes and their checkout paths, read by the evaluation report on the asking computer and on each answering one |
| runner → work | Customer / Supplier | Session attribution at the runner's start or wake of a session for a role, and the maintenance pass asking work to capture runtime activity, through interfaces the runner declares, work implements and the CLI wires |
| work → runner | Customer / Supplier | The behavioral-extraction completion answer thread retention reads for the exact execution revisions of a loss set |
| runtime → work | Customer / Supplier | Optional non-live behavioral activity: compact acts per session with the checkout it belongs to and the execution revision examined (`project/instrukt/spec/feature/runtime/adapter`) |
| workspace → work | Customer / Supplier | Each living workspace's recorded extractions and storage location through workspace's typed listing, read by the `workspaces` lens |
| publication → work | Customer / Supplier | The snippets currently published, read by the `docs` lens |
| configuration → work | Customer / Supplier | Admission of `eval query` and `eval report`, keeping a company-assigned caller to its own company's evidence |
| company → runner | Customer / Supplier | The home's scope, operator or a company's, through the interface history's fleet search already reads; in a company environment the runner neither answers evaluation requests nor keeps the computer on the fleet membership record |
| company → work | Customer / Supplier | The same home scope, supplied by the CLI to the evaluation report and lenses; in a company environment they ask no other computer |
<!-- change:restore-company-analysis -->
| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| runner → work | Customer / Supplier | The fleet query, carrying the evaluation report's request to the computers it covers and returning each answer or why there is none, and the fleet membership record, read by the report on the asking computer |
| work → runner | Customer / Supplier | This computer's answer to an evaluation request, through the evaluation-answer interface the runner declares, work implements and the CLI wires; the runner's responder returns it unread |
| publication → work | Customer / Supplier | The projects a home publishes and their checkout paths, read by the evaluation report on the asking computer and on each answering one |
| runner → work | Customer / Supplier | Session attribution at the runner's start or wake of a session for a role, and the maintenance pass asking work to capture runtime activity, through interfaces the runner declares, work implements and the CLI wires |
| work → runner | Customer / Supplier | The behavioral-extraction completion answer thread retention reads for the exact execution revisions of a loss set |
| runtime → work | Customer / Supplier | Optional non-live behavioral activity: compact acts per session with the checkout it belongs to and the execution revision examined (`project/instrukt/spec/feature/runtime/adapter`) |
| workspace → work | Customer / Supplier | Each living workspace's extraction entries and storage location through workspace's typed listing, read by the `workspaces` lens |
| publication → work | Customer / Supplier | The snippets currently published, read by the `docs` lens |
| configuration → work | Customer / Supplier | Admission of `eval query` and `eval report`, keeping a company-assigned caller to its own company's evidence |
| company → runner | Customer / Supplier | The home's scope, operator or a company's, through the interface history's fleet search already reads; in a company environment the runner neither answers evaluation requests nor keeps the computer on the fleet membership record |
| company → work | Customer / Supplier | The same home scope, supplied by the CLI to the evaluation report and lenses; in a company environment they ask no other computer |
<!-- /planned-change:restore-company-analysis -->

Automatic review publication and held-candidate author asks
(`project/instrukt/spec/feature/runner/pull-request-review`) add these
crossings:

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| runner → work | Customer / Supplier | Runner's published `RequestValidators` contract (used by review publication/recognition to read, save, and prune conditional HTTP ETag validators in Runner-owned `request_validators`) |
| runner → authoring session | Published language | `runner.review_decision_needed` notifies authoring sessions of held candidate commits through NATS (`review-delivery` consumer) |


Worktree reclamation adds these crossings; its contract is
`project/instrukt/spec/feature/runner/worktree-reclamation`.

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| configuration → runner | Customer / Supplier | The project's admitted declaration of regenerable output |
| workflow → runner | Customer / Supplier | Each todo worktree's standing on the computer (delivered, idle or under way) and what a delivered todo still owes of its worktree and work branch |
| work → runner | Customer / Supplier | Through work's command contract: the section of the work record in which no role attempt opens on a todo's worktree, and the release of a delivered todo's worktree and work branch |

Ad-hoc worktree submission and reclamation add these crossings; their contracts
are `project/instrukt/spec/feature/runner/worktree-submission` and
`project/instrukt/spec/feature/runner/worktree-reclamation`.

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| work → runner | Customer / Supplier | Read-only, lock-free local todo-workspace ownership query (`owns_worktree` and `owns_branch` under `project/instrukt/spec/domain/work`), declared by runner, implemented by `instrukt-todos`, and wired unconditionally by the CLI |
| runtime → runner | Customer / Supplier | Live optional `worktree_activity` capability (`Capability::WorktreeActivity` on `RuntimeAdapter`) for linked-worktree active-turn observation (`project/instrukt/spec/domain/runtime`, `project/instrukt/spec/feature/runtime/adapter`, zero live internal runtime-database reads) |
| runner → workflow | Published language | `runner.worktree_submitted` wakes an ordinary project's standing `integrator` with the submitted branch, exact head, worktree path, optional submitting session, and submission identity (company homes keep `runner.proposal_approved` under `project/instrukt/spec/domain/company`) |

Adding a company adds these crossings; its contract is
`project/instrukt/spec/feature/configuration/company-homes` (Generation), and
repository's company home adoption carries it out.

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| work GitHub boundary → configuration | Customer / Supplier | Whether a login names an organisation, a personal account or nothing, through an interface configuration declares and the CLI wires |
| work GitHub boundary → repository | Customer / Supplier | Creating the company's private repository in the owning organisation, making its GitHub administrator an administrator and setting its default branch, through an interface core declares and the CLI wires |
| configuration → repository | Customer / Supplier | Generation decision, skeleton project layer, committed initial `company.yaml`, local-only ignore lines, prepared authored overview source and settings-document conversion/init operation |
| publication → repository | Customer / Supplier | The skeleton's entrypoint-only rendering, modeline and sync; CI separately owns skill/catalog output |
| publication → docs | Customer / Supplier | Company release-source values; ordinary project validation uses the same docs-owned source model |

Carrying a company's knowledge to its default branch adds these crossings;
their contracts are `project/instrukt/spec/feature/runner/pull-request-review`
and `project/instrukt/spec/feature/workflow/integration-gate` (A company
home's candidate).

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| company → repository | Customer / Supplier | The proposal recording the `post-commit` hook run invokes, through an interface core declares and the CLI wires |
| company → runner | Customer / Supplier | The proposal lookups runner declares and company implements: whether a head is an admitted proposal, the unestablished entries on remote-tracking branches, the store's condition, and upgrade-boundary discovery and migration of legacy `knowledge-proposals.db` stores into per-commit JSON files |
| work GitHub boundary → runner | Customer / Supplier | The readiness of the proposal pull-request credential, whether any pull request has a commit as its head, and opening a pull request for a branch under the proposal pull-request credential |
| configuration → runner | Customer / Supplier | A company repository's company identity, whose finding withholds the home's event responses |
| runner → workflow | Published language | `runner.proposal_approved` wakes the company's integrator to integrate an approved admitted proposal's exact head |
| configuration → publication | Customer / Supplier | The company identity a company repository's committed project layer declares and the offline non-secret capability projection of its committed `company.yaml`, each with its findings |
| publication → workflow | Customer / Supplier | Publication's one operation rendering a tree's agent material, from which candidate coverage reproduces a rendering commit |

Operator alerting through a configured company connector and standing-agent
human waits (`project/instrukt/spec/feature/runner/anomaly-notification`) add
these crossings:

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| company → runner | Customer / Supplier | Operator alert delivery through `CompanyPorts::send_operator_alert` (reusing the target company home's declared connector credentials, `TargetSpec` resolution, and `direct_message` / `answer` posting), wired by the CLI without reversing the `instrukt-company → instrukt-runner` dependency |
| runtime → runner | Customer / Supplier | Best-effort optional `RuntimeAdapter::thread_link` returning a clickable runtime deep link for a session reference when the runtime supplies one |

Thread retention adds these crossings; its contract is
`project/instrukt/spec/feature/runner/thread-retention`.

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| configuration → runner | Customer / Supplier | The computer's admitted retention window, refused where configuration enters when the selected runtime cannot archive threads |
| work → runner | Customer / Supplier | The native sessions bound to, or holding the execution claim of, a project's todos that have not reached a terminal outcome, delivered or withdrawn, read from work's local record |

Home backup adds these crossings; its contract is
`project/instrukt/spec/feature/runner/home-backup`.

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| configuration → runner | Customer / Supplier | Admitted global `backup` settings (withheld alone when invalid so other capabilities run unchanged) (`project/instrukt/spec/feature/configuration/layered-configuration`) |
| runner → publication | Customer / Supplier | Local-only, lock-free home backup standing query (standing, last backup timestamp, last published generation, or unreadable-state `path` and `reason`), declared by core and wired by the CLI (`project/instrukt/spec/feature/publication/instrukt-status`) |

Living workspaces add these crossings; their contract is
`project/instrukt/spec/feature/workspace/living-workspaces`.

<!-- planned-change:restore-company-analysis -->
| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| configuration → workspace | Customer / Supplier | Project slug for default project scope resolution inside a repository, plus `workspace-read`/`workspace-write` capability admission and company-assigned session refusal (`project/instrukt/spec/feature/configuration/roles-and-capabilities`) |
| workspace → runner | Customer / Supplier | Storage-root and mutation-lock contracts for home backup collection and live-home restore exclusion (`project/instrukt/spec/domain/workspace`, `project/instrukt/spec/feature/runner/home-backup`) |
<!-- change:restore-company-analysis -->
| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| configuration → workspace | Customer / Supplier | Project slug for default project scope resolution inside a repository, plus `workspace-read`/`workspace-write` capability admission and company-assigned session refusal (`project/instrukt/spec/feature/configuration/roles-and-capabilities`) |
| workspace → runner | Customer / Supplier | Storage-root and mutation-lock contracts for home backup collection and live-home restore exclusion, and the pending-conversion inspection and conversion of older envelopes for the upgrade boundary (`project/instrukt/spec/domain/workspace`, `project/instrukt/spec/feature/runner/home-backup`, `project/instrukt/spec/feature/runner/module-installation`) |
<!-- /planned-change:restore-company-analysis -->

Per-position compression scope, domain-baseline unit rendering, and the offline
runtime entrypoint budget check add these crossings; their contracts are
`project/instrukt/spec/feature/publication/compressed-units` and
`project/instrukt/spec/feature/docs/position-index`.

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| publication → docs | Published language | Ordered compression-scope vocabulary and default owned by publication, hosted as the optional `compression` key on each documentation position's `index.yaml` and validated by docs (`project/instrukt/spec/domain/publication`, `project/instrukt/spec/domain/docs`) |
| publication → docs | Customer / Supplier | Home-side compressed-unit resolution across global and project positions (owning-position in-scope enforcement, symlink-confined unit read, digest and content checks, unit framing, legend, and structured non-fatal home unit findings) consumed by `instrukt docs get --domain <x>` and `instrukt docs get <id> --closure` (`project/instrukt/spec/domain/publication`) |
| docs, publication → repository | Customer / Supplier | In-process staged documentation validation (`docs::validate`), target-aware compressed-unit inspection (`publication::inspect_units_in_view`), and target-aware runtime entrypoint budget check (`publication::check_budget_in_view`) invoked by `instrukt repo commit` whenever staged changes in an adopted project touch `docs/` (`project/instrukt/spec/feature/repository/attributed-commit`) |
| docs → publication | Customer / Supplier | Compressed-unit body rendering and offline evaluation consumed by publication (`project/instrukt/spec/domain/docs`) |
| configuration → publication | Customer / Supplier | Offline project-layer configuration view consumed by `instrukt docs budget` (`project/instrukt/spec/domain/configuration`) |

Screening adds one crossing; its contract is
`project/instrukt/spec/domain/screening`. Its anti-corruption layer translates
the configured OpenAI-compatible chat-completions endpoint (`llm.screening`)
and brings every try through the host-supplied outside gate
(`project/instrukt/design/architecture/outside-gate`).

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| configuration → screening | Customer / Supplier | Admitted global `llm.screening` settings (withheld alone when invalid so other capabilities run unchanged) and optional `api_key` resolution from `~/.instrukt/secrets.env` (`project/instrukt/spec/feature/configuration/layered-configuration`, `project/instrukt/spec/feature/configuration/owned-files`) |

Machine channel-gated self-update adds these crossings; their contracts are
`project/instrukt/spec/feature/runner/self-update`,
`project/instrukt/spec/feature/configuration/layered-configuration`,
`project/instrukt/spec/feature/runner/computer-fleet-compatibility`, and
`project/instrukt/spec/feature/publication/instrukt-status`.

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| configuration → runner | Customer / Supplier | Admitted global-only `channel` (`edge` \| `stable`, defaulting to `stable`), global `github.api_url`, and the shipped `installation-inspector` standing role (`project/instrukt/spec/domain/configuration`) |
| distribution → runner | Published language | Two-channel GitHub Releases asset contract (`stable` immutable SemVer tags and rolling `edge` prerelease with per-target archives and `SHA256SUMS`) and verified binary identity (`instrukt --version`) (`project/instrukt/spec/domain/distribution`, `project/instrukt/spec/feature/distribution/release-installer`) |
| runner → publication | Customer / Supplier | Local-only, lock-free self-update standing query (`SelfUpdateStanding`: channel, active release, held breaking release, update and assessment standing, or unreadable-state `path` and `reason`), declared by core and wired by the CLI (`project/instrukt/spec/feature/publication/instrukt-status`) |

Workflow and runner coordinate integration without making the workflow engine
event-driven: it computes state and emits few events; the runner receives
external events and wakes agents. GitHub checks guard main; the integrator
interprets their results. Core does not require blueprint or todos: trace joins
belong to blueprint. Core declares the todo-existence, flavor-role lookup and
hook-generation interfaces; the CLI wires work, workflow, and blueprint when
project-only `modules.todos` is enabled.

GitHub mention routing and safety-screened thread context add these crossings;
their contracts are `project/instrukt/spec/feature/work/github-record`,
`project/instrukt/spec/feature/work/approvals`,
`project/instrukt/spec/feature/configuration/layered-configuration`,
`project/instrukt/spec/domain/screening`,
`project/instrukt/spec/feature/runner/work-dispatch`, and
`project/instrukt/spec/feature/runner/procedure-event-delivery`.

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| configuration → work, runner | Customer / Supplier | Cross-setting validation requiring valid global `llm.screening` (including resolved optional `api_key` secret) whenever `modules.todos` is effectively on, withholding `todos` admission while invalid or absent |
| screening → work | Customer / Supplier | Internal stateless per-comment safety screening (`instrukt-screening::is_safe` with `CallerWait::Within(Duration::ZERO)` via the host-supplied outside gate, invoked outside every lock) for outside GitHub thread context comments |
| workflow → runner, work | Customer / Supplier | Local mention-standing query (`WorkflowMentionStanding`: prerequisite readiness, `waiting_for_human_approval`, approved scheduled task execution, `finalize_handoff_pending`, and autostart phase/gate) consulted without network I/O when deciding whether a mention wakes the orchestrator or receives a fixed status reply |
| runner → work | Customer / Supplier | Local `runner.autostart` and live-orchestrator standing supplied into reflection's mention routing; published conditional-request validator contract (`RequestValidators` over `request_validators`, `mentions:%` namespace isolated from `ci.rs`) for GitHub-mention surface ETags and lifecycle pruning; active-turn provenance query (`read_state_within` + `active_turn.input_id` against `runtime_inputs`) and lock-free handover-existence check (`is_mention_handed_over` over `runtime_inputs`, `kind = 'github_mention' AND (state IN ('accepted', 'entered') OR accepted_at IS NOT NULL OR entered_run IS NOT NULL)`) consulted by `instrukt todo stamp` to admit owner-only `Human action on GitHub` decisions (including earlier-cited mentions without a separate receipt table) and block `Human statement in a session` / `--carry-from` during GitHub-mention turns |
| work → runner | Customer / Supplier | Admitted, HTML-stripped and context-screened GitHub mentions handed over during the tick into the runner's `runtime_inputs` input log (and waking or rolling over a bound orchestrator waiting at `waiting_for_human_approval`), with work advancing its single compact cursor table (`github_mention_cursors`: per-surface monotonic high-water marks and per-thread context boundaries) and runner-owned ETag validators (`request_validators` via `RequestValidators`) atomically in `state/instrukt.db` |

Pull-request co-review, owner gates and pre-delivery verdict revision add these
crossings; their contracts are
`project/instrukt/spec/feature/work/review-conversation`,
`project/instrukt/spec/feature/work/github-apps`,
`project/instrukt/spec/feature/work/stamps`,
`project/instrukt/spec/feature/configuration/layered-configuration`,
`project/instrukt/spec/feature/workflow/delivery-cycle`,
`project/instrukt/spec/feature/workflow/integration-gate`,
`project/instrukt/spec/feature/runner/pull-request-review` and
`project/instrukt/spec/feature/runner/thread-retention`:

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| configuration → work, workflow, runner | Customer / Supplier | Project-only forge-agnostic `review.owner_approval` setting (default `false`, independent of `review.automatic` and `modules.todos`) |
| runner → work | Customer / Supplier | `SessionPresence` (`RuntimePresence`) consulted fail-closed on head-verdict and todo `build_review` revision admission and co-review wake routing, plus `RequestValidators` under the disjoint `coreview:` prefix (`coreview:<pull_request>:<surface_kind>`) |
| work → workflow | Customer / Supplier | Forge-agnostic owner-gate holds (`review_gates`, `review_owner_approvals`, `review_pull_heads`) and revised change-requesting verdicts consulted locally without network I/O by integration-gate coverage, candidate CI/review classification, `--finalize-ready` admission and `waiting_for_human_approval` |
| work → runner | Customer / Supplier | Shared co-review observation and admission across todo and automatic pull requests, owner-gate satisfaction in company-home `approved_head` handoff, and protected recording reviewer sessions (`review_versions.reviewer` of unmerged standing head verdicts) added to `open_work_sessions` for thread retention |
| runner → reviewer, workflow | Published language | Coordinates-only `runner.review_input_received` (delivered via `review-delivery` to a live reviewer), `runner.review_successor_needed` (activating `review-commits` keyed by `pull_request:<project>/<number>` when the prior reviewer is `NotHeld`), and extended `runner.candidate_held` reporting revised-change-request and owner-gate holds |

Learning GitHub's changes as events and counting outside calls add these
crossings; their contracts are
`project/instrukt/spec/feature/runner/event-activation`,
`project/instrukt/design/architecture/outside-gate` and
`project/instrukt/spec/domain/runner`:

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| configuration → runner | Customer / Supplier | Admitted global-only `runner.sweep` (a duration of at least one minute, default `30m`), read through Configuration's typed read (`project/instrukt/spec/domain/configuration`) |
| runner → work | Customer / Supplier | Reflection's inbound pass opened for a sweep or with the issue and pull-request numbers GitHub change notices named since the last round, work mapping them to its todos (`project/instrukt/spec/feature/runner/event-activation`) |
| runner → work, company, screening | Customer / Supplier | The runner's published outside-call count contract, through which every process hands the counts of its call meter to the runner's record at the end of each pass and when a one-shot command ends (`project/instrukt/design/architecture/outside-gate`, Counting calls) |
| runner → publication | Customer / Supplier | Local-only, lock-free outside-call count standing query (per service and scope, the calls of the last hour and day charged and uncharged apart, every caller that spent a service's allowance, most spent first, and any allowance nearing its end, or unreadable-state `path` and `reason`), declared by core and wired by the CLI (`project/instrukt/spec/feature/publication/instrukt-status`) |

External models are translated through **Anti-corruption layer (ACL)**
relationships: work's GitHub boundary translates the record one way into
issues, artifacts, the work branch, its pull request and reviews, and people's
controls back into attributed record changes; blueprint's engine adapter translates the engine graph into its
node-link contract; runtime's concrete adapter crates translate session
operations, authenticated live state and turn observations, non-live cold text
extraction, and thread archiving into `instrukt-runtime`'s neutral types;
runner's event-source boundary translates external notifications; runner's
S3-compatible object-storage adapter translates home backup publication, listing,
retention, and restore operations into provider-neutral S3 API calls; the
company context's connectors translate a channel provider's messages into
conversation turns and explicit answers, at the connector interface company
defines.
Company's audio transcription adapter translates the configured OpenAI-compatible
`POST {url}/audio/transcriptions` endpoint (`llm.transcription`) behind its
internal `Transcriber` port through the host-supplied outside gate
(`project/instrukt/design/architecture/outside-gate`).

Distribution is **Conformist** to the Agent Skills format,
the `skills` command and GitHub's release assets.

Publication is **Conformist** to Claude's plugin, skill and plugin catalog
formats, for the company plugin it renders into a company's repository
(`project/instrukt/spec/domain/publication`).

### Company-base release source

The docs-to-publication source contract also carries the ordinary source
values used by the company-base release interface for CI company-skill
publication. Publication supplies its
authored base inventory to distribution's release build, which compiles it
into the binary. This is a build-data relationship, not a runtime service or
module dependency (`project/instrukt/spec/domain/publication`,
`project/instrukt/spec/domain/distribution`). Runtime composition remains a
publication-consumer responsibility under
`project/instrukt/design/architecture/overview`.
Publication owns the company-only source admission boundary; the docs source
model and validation do not add the base to ordinary publication or baselines.
Configuration supplies the prepared new-home overview through this same
release-data boundary (`project/instrukt/spec/domain/configuration`);
repository consumes it only through company-home generation.

### Standalone knowledge publication crossings

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| configuration → docs | Customer / Supplier | Read-only shipped skill values for declared-key validation/substitution |
| configuration → publication | Customer / Supplier | Committed identity/catalog metadata and offline non-secret `company.yaml` capability projection without local configuration |
| docs → publication | Customer / Supplier | Ordinary source model and standalone admitted selection/structured slots |
| publication → company | Customer / Supplier | Ordinary knowledge-source classification; company owns admission |
| publication → repository, workflow | Customer / Supplier | Entrypoint-only operation for generation and parent-tree reproduction |
| publication → external skill clients | Conformist | Agent Skills main/references and Claude root catalog entry |

The relationships compose through
`project/instrukt/design/architecture/knowledge-publication`.
Release sources are read-only values within publication, not another domain's
store or a new project publication. Standalone export creates no subscription
or event.
## Governing designs and decisions

- `project/instrukt/design/architecture/overview` — module crates, home layout, publication and retrieval flows, push-triggered graphs and CI-gated integration; no consumer daemon beside the runner.
- `project/instrukt/policy/testing` — repository test authorship and validation ruling.
- `project/instrukt/design/architecture/outside-gate` — internal daemon utility through which long-lived retrying loops (connectors, keyed conversation consumer, background pollers) share cooldowns, wait, and report outages once per episode.
- `project/instrukt/design/architecture/homes` — the map of homes: for each cross-cutting concern the one place that owns it, the concerns with no home yet, and the known divergences.

- `project/instrukt/design/architecture/evaluation-evidence` — where evaluation evidence enters work's activity store and who reads it, across the CLI, runner, runtime, workspace, publication and configuration.
- `project/instrukt/adr/0007-separate-activity-store-for-evaluation-evidence` — evaluation evidence in `state/activity.db`, beside `state/instrukt.db` and optional `state/history.db`.

- `project/instrukt/design/architecture/knowledge-publication` — ordinary
  documentation, release-source and output-consumer composition.
- `project/instrukt/adr/0003-two-store-sqlite-ceiling` — two-store SQLite ceiling (`state/instrukt.db` + optional `state/history.db`), enforcing single-writer ownership logically inside `state/instrukt.db` rather than per-concern SQLite files.
- `project/instrukt/adr/0004-nats-single-messaging-spine-for-runner` — NATS JetStream as the single messaging spine for reactive `instrukt-runner` features, with external connectors as thin protocol adapters.
## Ubiquitous language

Context and module identities and relationship labels are defined in
Canonical fields and in the domain specs indexed there.

## Event subjects and origins

The context map emits no events.

## Use cases

Each bounded context's domain spec indexes its feature use cases.

## Context map position

This map records the relationships across all bounded contexts.

## Known caveats

- One build run covers every module in order — core, todos (with implicit blueprint), and history — alongside runner-spine events, each with its own acceptance.
- Runner-enabled events use tick-read sources and opt-in signed webhook ingress
  under the runner event contracts. Reactions activate agents, never script-run
  event actions or event-bound maintenance.
