---
description: How instrukt is built — one CLI in modules with one-way dependencies, scoped events and opt-in ingress, a home of publication and state, and the flows that publish, read, map and integrate.
---

# Architecture Overview — Design

## Purpose

instrukt is a context-engineering module: a single
CLI that makes documentation the way agents are instructed and, when switched
on, runs the work those docs describe. It has no consumer daemon beside its runner; with a company's connector declared, an owned service keeps the runner running. Core operations are commands; enabled events also
have a narrow standalone loopback webhook receiver on the designated ingress.
Commands, independent event readers and the keyed company conversation consumer
work against files, git, GitHub, scoped NATS and the chosen runtime's public
interfaces. Later work is triggered by git hooks, the OS scheduler or retained
NATS JetStream messages.
Doctrine comes from adopted docs repositories. Publication also supplies the
narrow company-base release source defined by
`project/instrukt/spec/domain/publication`.

The modules and their bounded contexts are listed in
`project/instrukt/spec/domain/context-map`; each context's model is its
domain spec. This design holds what spans them: the shape of the binary, the
home, and the flows.

## Inputs/Outputs

### Root separation

The inherited machine home supplies documented native defaults; explicit
INSTRUKT_HOME owns configuration, publication, state and secrets without copying
or falling back to normal machine secrets. Logs follow the separate native
INSTRUKT_LOG_DIR/shared logging contract. Scheduler artifacts use one runner-owned
SchedulerLocations value under the installation contract, never an artificial
application user directory. Native instruction variables are resolved by the
runtime adapter and consumed as facts by publication.


### Modules and crates

| Module | Contexts | Switch | Needs |
| --- | --- | --- | --- |
| `core` | docs, configuration, publication, repository, specs, workspace | always on | files, git; compiled runtime declarations wired by CLI |
| `blueprint` | blueprint | implicit under `modules.todos` (project-only) | a graph engine adapter (shipped `graphify` converged with todos demand, or configured `blueprint.engine`) |
| `todos` | work, workflow; runner dispatching todos; runtime | `modules.todos` (project-only, default on for adopted repos); `runner.autostart` | GitHub, a runtime adapter, global `llm.screening` |
| `history` | runner history extraction, retained search and merged queries; runtime cold text source | `modules.history` (global-only, default on) | runtime non-live `ColdTextSource` for extraction; the cluster NATS endpoint for merged search only |
| `events` | runner sources, scoped transport, independent consumers and procedure activation; runtime | always active when `runner.runtime` is configured (or receive-only ingress) | the local NATS server and the cluster messaging endpoint; selected runtime adapter for agent reactions; opt-in ingress for declared webhooks |
| `conversations` | company: connectors, conversation sessions, explicit replies, curated working status and company hosting; runtime | a company home's declared connector | selected runtime adapter; the long-lived runner, kept running by an owned service |
| `screening` | screening: internal capability-free calls and stateless `instrukt is-safe` screening | global `llm.screening` settings | an OpenAI-compatible model endpoint |

Evaluation evidence has no module or switch. Every home records its governed
actions whatever `modules.todos`, `modules.history` or `runner.runtime`; the
runner adds session attribution and runtime-activity capture wherever it runs
with a selected runtime, capture only where that runtime offers behavioral
activity; `instrukt eval query` and `instrukt eval report` read wherever
instrukt runs (`project/instrukt/design/architecture/evaluation-evidence`).

One Cargo workspace, one binary `instrukt`. Crates: `instrukt-cli`,
`instrukt-core`, `instrukt-blueprint`, `instrukt-runtime` (the runtime
context's vendor-neutral `RuntimeAdapter` trait, structured active/recent turn
and state types, capability catalog, and `RuntimeError`), one crate per
concrete runtime adapter, `instrukt-runtime-t3` first (holding the T3 adapter,
`t3.version`, shipped T3 instructions, and provider-free contract test wiring),
`instrukt-runner` (the runner context, shared by `todos`, `events` and
`history`, owning keyed start/rollover orchestration and `SessionsError`),
`instrukt-todos`, `instrukt-company` (the company context's conversation core,
direct outbound replies and outreach, curated status, and connector host;
per-company OS isolation lives at the host-box virtualization layer under
`project/instrukt/design/architecture/company-hosting`),
`instrukt-screening` (the screening context), `instrukt-connector` (the
connector interface and each kind's declaration data), one crate per connector, `instrukt-connector-slack` first, and
`instrukt-outside`, the outside gate
(`project/instrukt/design/architecture/outside-gate`). Dependencies point
strictly one way:

- `instrukt-cli` → all workspace crates (the **sole** crate importing
  `instrukt-runtime-t3`, `instrukt-company`, or any connector crate)
- `instrukt-todos` → `instrukt-runner`, `instrukt-runtime`, `instrukt-core`,
  `instrukt-outside`, `instrukt-screening`
- `instrukt-company` → `instrukt-runner`, `instrukt-runtime`, `instrukt-core`,
  `instrukt-connector`, `instrukt-outside`
- `instrukt-screening` → `instrukt-core`, `instrukt-outside`
- `instrukt-runner` → `instrukt-runtime`, `instrukt-core`, `instrukt-blueprint`,
  `instrukt-outside`
- `instrukt-runtime-t3` → `instrukt-runtime`, `instrukt-core`, `instrukt-outside`
- `instrukt-runtime` → `instrukt-core`
- `instrukt-blueprint` → `instrukt-core`
- `instrukt-core` → `instrukt-connector` (for connector declaration data)
- `instrukt-connector-slack` → `instrukt-connector`, `instrukt-outside`
- `instrukt-connector` → `instrukt-outside`
- `instrukt-outside` → nothing of instrukt

No domain crate (`instrukt-core`, `instrukt-blueprint`, `instrukt-runner`,
`instrukt-todos`, `instrukt-company`) ever depends on `instrukt-runtime-t3` or
any other concrete runtime adapter crate; this compile-time boundary enforces
zero vendor leakage. `instrukt-core` defines the data-only `RuntimeDeclaration`
carrier type (runtime name, native/workflow/feature capabilities, archive
support, shipped instruction data, and pure static legacy-history normalizer
hook), while each concrete runtime adapter crate owns its declaration values
and shipped instruction file; `instrukt-cli` installs all compiled runtime
declarations into `instrukt-core` once at startup alongside connector
declarations. `instrukt-cli` likewise injects the concrete `RuntimeAdapter`
factory into `instrukt-runner`, `instrukt-company`, `instrukt-todos`, and
`instrukt-core`'s caller-identity and configured-agent-runtimes hooks.
`RuntimeAdapter` exposes only runtime-owned primitives and `RuntimeError`,
keeping keyed orchestration, `SessionsError`, and runner delivery-log framing
inside `instrukt-runner`. Legacy history migrations invoke each runtime's
static normalizer hook through `RuntimeDeclaration` without requiring a live
`ColdTextSource` instance.

Where core needs an answer only an optional module has (whether a todo slug
named by a pending doc exists), core declares the interface and the CLI wires
the module's implementation in only when that module is on. Eval is not a
module: stamps always carry model, version and eval fingerprint, and reporting
is `instrukt eval report`, which builds an HTML report from the record,
together with the flavor's activatable report procedure that tells an agent
when and how to run it and what to say about it.

The runner declares interfaces for reading and mutating work items through
work’s command contract: recording claims, flushing pending reflection and
reading people's controls on ticks, recording last-fired stamps, setting
automatic holds, purging expired retained records, and reading and writing
per-role session bindings. It also declares an interface for reading workflow
state. The todos crate implements these contracts; the CLI wires them into the
runner. Todo dispatch is realized in the runner against those interfaces,
preserving todos → runner → runtime → core. The runner likewise declares
conversation hosting in `instrukt run` and the conversation assignment lookup;
`instrukt-company` implements them (along with direct explicit replies for
`instrukt company reply`, direct outreach for `instrukt company message`,
target discovery for `instrukt company targets`, and curated status updates for
`instrukt company status`) and the CLI wires them, preserving
company → runner → runtime → core. Blueprint supplies its release-owned tool
lifecycle to runner's module installation; runner consumes that API rather than
defining tool policy. Core likewise declares the hook-generation interface;
the CLI wires blueprint into it when enabled. Core declares the todo-existence
and flavor-role lookup interfaces, wired by the CLI to todos only when enabled
(`docs validate --no-todo-lookup` leaves todo-existence unwired for
service-free structural checks, and work's todo-existence lookup reads local
state without taking the writer lock or creating state files).

Core declares a caller-identity lookup interface for configuration interpolation
and commit composition, and a configured-agent-runtimes interface for
publication. The CLI wires the selected concrete runtime adapter into both; the
caller-identity lookup reads caller context without runtime I/O. Core never
imports `instrukt-runner` or any concrete runtime adapter crate. The CLI also
wires owner-supplied work/standing assignment lookup into command admission.
The native caller identifies the recorded assignment whose role, todo, home and
workspace determine scoped grants; configuration supplies class, bundles and
model/App selection from the single `roles` map. The code-owned catalog maps
instrukt operations to actions and objects. Focused roles are enforced,
standing/agent roles use awareness help and briefing, and all callers pass
object checks under
`project/instrukt/spec/feature/configuration/roles-and-capabilities`.
Recognising a caller does not select a runtime. Missing known assignment
provenance is not a roleless bypass. A bot-role commit resolves its author from
the verified App actor even without native provider-agent identity; other
unverified agent identity remains unresolved.

Core likewise declares the local-only, lock-free home backup standing query
interface (`HomeBackupStanding`) consumed by publication's `instrukt status`,
carrying runner's standing answer and structured `(path, reason)`
unreadable-state errors so publication never reads runner's private state path;
`instrukt-runner` implements it and `instrukt-cli` wires it, preserving one-way
`instrukt-runner` → `instrukt-core`. Core's `state_db` infrastructure layer
also exposes a reusable SQLite online-backup and consistency-verification
primitive consumed by runner's home backup
(`project/instrukt/spec/feature/runner/home-backup`), which also carries
`~/.instrukt/` when moving a single-company guest between host boxes
(`project/instrukt/design/architecture/company-hosting`).

Core likewise declares the local-only, lock-free self-update standing query
interface (`SelfUpdateStanding`) consumed by publication's `instrukt status`
(parallel to `HomeBackupStanding`), carrying runner's standing answer and
structured `(path, reason)` unreadable-state errors so publication never reads
runner's private update bookkeeping file; `instrukt-runner` implements it and
`instrukt-cli` wires it, preserving one-way `instrukt-runner` → `instrukt-core`.
Core's build script (`crates/instrukt-core/build.rs`) compiles both release
build identity (`BUILD: BuildIdentity` from `INSTRUKT_RELEASE_BUILD=1`) and the
canonical compiled release identity (`BUILD_VERSION` from `CARGO_PKG_VERSION`
and optional validated 40-hex `INSTRUKT_EDGE_SHA` as `<version>+edge.<sha12>`),
giving `instrukt --version`, `instrukt status`, runner self-update, and fleet
membership advertisement one shared source of truth
(`sdlc/principle/design-fundamentals`, DRY;
`project/instrukt/spec/domain/distribution`).

Core's `git` infrastructure layer (`instrukt-core::git`) also exposes shared
mechanical worktree-and-branch release primitives — porcelain worktree listing
with canonicalized path matching (checking both the recorded worktree path and
the caller's deterministic move-aside staging path for crash recovery) and
attribute checks (non-primary index-0 check, lock state, branch and `HEAD`
inspection, cleanliness check), deterministic move-aside / recheck / remove /
restore-on-failure worktree release, atomic compare-and-swap local branch
deletion (`git update-ref -d refs/heads/<branch> <tip>`), and non-interactive
remote operations via `git::run_remote` (`GIT_TERMINAL_PROMPT=0`) for live-tip
ancestry verification, `--force-with-lease=refs/heads/<branch>:<tip>` `origin`
branch deletion (`--delete refs/heads/<branch>`), and stale tracking-ref
pruning — consumed by both `instrukt-todos` (delivered todo release) and
`instrukt-runner` (merged ad-hoc submission release) without reversing
`instrukt-todos` → `instrukt-runner` → `instrukt-runtime` → `instrukt-core`.
Runner declares a read-only `TodoWorkspaceOwnership` interface
(`owns_worktree`, `owns_branch`) implemented by `instrukt-todos` and wired
unconditionally by `instrukt-cli` so `instrukt repo submit` and ad-hoc
reclamation exclude todo-owned worktrees and branches across every project
without importing `instrukt-todos`. Active-turn observation for a linked
worktree crosses the `runtime` context's optional `worktree_activity`
capability (`Capability::WorktreeActivity` on `RuntimeAdapter` in
`instrukt-runtime`, realized by `instrukt-runtime-t3` over T3's authenticated
live surfaces with zero `statev2.sqlite` reads).

The shared GitHub boundary uses configured project/author/reviewer Apps and
issues installation credentials from protected key references under
`project/instrukt/spec/feature/work/github-apps`. CLI wiring supplies its
credential and verified-actor interfaces to consumers without reversing crate
dependencies. Repository composes the selected bot's noreply author. Neither
introduces person/company identity bands.

### The home

`~/.instrukt` is the normal machine home and is not a git repository. The
development wrapper for instrukt itself uses an isolated home per development
worktree; installed instrukt keeps shared machine state in ordinary project
worktrees under `project/instrukt/spec/feature/configuration/owned-files`.
Committed sources recreate publication. User-owned configuration and secrets, local
history and the work record need preservation: the state database holds the
work record's only copy, and GitHub shows it to people without holding it.
Deleting the home is not a lossless reset.

**Two-heuristic locality rule** governs where instrukt places every artifact:

1. **Git-tracked authored source** (code, `instrukt.yaml`, `docs/system/`,
   `docs/domain/<x>/`, `docs/project/`, `docs/_compressed/`,
   root `AGENTS.md`) lives in the project repository.
2. **Checkout-local tooling glue** (gitignored `.instrukt/schemas/`, generated
   `.instrukt/eval/index.html`, and `work`'s checkout-local `kind: task` folder
   `<project>/.instrukt/workspace/<slug>/`) lives in `<project>/.instrukt/`.
3. **Durable or cross-project/worktree state** (living workspaces under
   `~/.instrukt/workspaces/`, published docs, SQLite stores, caches under
   `~/.instrukt/cache/git/`, locks, configuration, secrets) lives in
   `~/.instrukt/`.

Living workspaces (`~/.instrukt/workspaces/`, plural, owned by the `workspace`
context) are distinct from `<project>/.instrukt/workspace/<slug>/` (singular,
checkout-local, owned by `work` for `kind: task` todos).




<!-- planned-change:explicit-role-models -->
| Path | Holds | Re-created from |
| --- | --- | --- |
| `instrukt.yaml` | the global configuration layer (runtime choice, App public profiles and fallback identity, non-bot git authors, module switches, runner settings, global `llm` model endpoints) | the user |
| `agents.yaml` | the user's overrides of the shipped role map (class, scoped `can` bundles, model order/tier, App references) and provider-instance tier chains; optional | the user; the defaults are in the program (`project/instrukt/spec/feature/configuration/agent-selection`) |
| `secrets.env` | one owner-only machine-local source for all instrukt secrets, read by every path | protected secrets commands; agent runtimes' model-provider keys remain with the selected runtime, and API keys for configured capability-free model endpoints (`llm.*`) are instrukt secrets (`project/instrukt/spec/feature/configuration/owned-files`) |
| `companies/<name>/company.yaml`, `companies/<name>/secrets.env` | a company home: the company's committed settings document in its repository checkout (alongside committed `instrukt.yaml`) and its owner-only machine-local `secrets.env` (`project/instrukt/spec/feature/configuration/company-homes`) | the company's repository checkout (`company.yaml`); protected secrets commands or home backup (`secrets.env`) |
| `docs/general/`, `docs/<x>/`, `docs/project/<slug>/` | the published positions: snippets, `index.yaml` and `schema.yaml` when present, a domain's `workflow/` flavor files, and under `_compressed/` the compressed units the position's sources have, at each source's path relative to the position | the owning project's committed main, by `sync` |
| `state/index.yaml` | the global index at schema version 3, every entry carrying its owning project, published-file location and source checkout provenance, and its lineage facts (`project/instrukt/spec/domain/publication`); project entries resolve to the committed project store; every loader brings a version 2 index forward without dropping an entry, each delivered entry's source digest computed from its published file, an entry whose file cannot be read kept without one and named; the next sync persists version 3 | each project's `sync` |
| `state/publication/` | the ownership record (the one owner of each published position); per project, the commit last published and its checkout path; no record of the files a sync wrote outside the home | `sync` |
| `state/hook-runs/<repository>/` | each hook section's last run outcome for one repository, shared by all its worktrees: the folder is named by a digest of the repository's git common directory, and each record names the repository's path; shown by `instrukt hooks status` | the next hook run |
| `state/instrukt.db` | the state database (SQLite, WAL; `-wal` and `-shm` beside it): the local work record — todos and their status, artifacts and their reflection state, approvals, stamps, session bindings, pending and confirmed GitHub revisions, last known copies of the todos held elsewhere — and the runner's state — the event log, conditional-request validators, watched-ref observations, dispatched executions, authoritative object bindings and generation history, pending delivery targets and per-key locks, held task failures and the last wake-up; schema in `project/instrukt/spec/feature/work/state-database` | nothing for the work record (no other copy exists; must be preserved); operational runner state, authoritative object bindings and generation history must be preserved |
| `state/writer.lock` | the per-computer writer lock (the database's write-isolation unit), held for each local state-database write transaction, including the upgrade boundary's migrations; readers, network waits and reactions run outside it | taken again by the next writer |
| `state/reflection.lock` | the per-computer lock serializing the runner's GitHub reflection passes; it briefly takes the writer lock for each local commit of what reflection learned, always in reflection → writer order; todo commands and local readers never acquire it | taken again by the next reflection |
| `state/withdrawal.lock` | the per-computer lock a withdrawal command holds from before it records or resumes its intent (`withdrawal_intents`) until it closes it or returns, across its git and filesystem release and outside the writer lock, so a recorded intent no command holds is told apart from one in progress; an intent a refusal keeps stays recorded after the command releases the lock; taken before the writer lock and released when the withdrawal finishes | taken again by the next withdrawal |
| `state/delivered-release.lock` | the per-computer lock work holds while it releases a delivered todo's worktree and work branch; taken without waiting and by no command (`project/instrukt/spec/feature/work/todos`) | taken again by the next release |
| `state/company-generation/<key>/` | a company home adoption under way: the creation intent naming the owning organisation, the repository, the company's name and its GitHub administrator, written once its prerequisites are checked and before anything on GitHub is changed; the staging checkouts holding the new repository's root commit and the home's clone before it moves into place (`project/instrukt/spec/domain/repository`) | must be preserved while it exists: the next `instrukt init --company <key>` resumes it, and removes it once the home is in place |
| `state/company-generation.lock` | the lock under which company home adoptions take turns, held for one run of `instrukt init --company` across its GitHub calls and git transfers | taken again by the next adoption |
| `state/history.db` | the history store (SQLite, WAL; `-wal` and `-shm` beside it): retained conversations with their documents, their messages and the full-text index over titles and message text, and each source's extraction position and capture confirmations; schema in `project/instrukt/spec/feature/runner/history` | must be preserved: only conversations still held by a source can be extracted again |
| `state/history.lock` | the history store's write-isolation unit, held for each history write — schema migration and schema-freed reclamation at the upgrade boundary (`instrukt install` and live `instrukt backup restore`), and ongoing dialogue extraction, capture, dialogue-selection pruning and post-pruning/resumed reclamation by the history maintenance writer; readers and non-boundary writers refuse an older schema version directing to `instrukt install` before waiting for the lock, and readers never acquire it. No history read or write takes the writer lock | taken again by the next history write |
| `state/activity.db` | the activity store (SQLite, WAL; `-wal` and `-shm` beside it): evaluation evidence — governed actions, session attributions, compact runtime acts — and the capture bookkeeping that answers thread retention, owned by work; written in short transactions under `state/activity.lock` by each invoking process and the runner's capture, never under `state/writer.lock`; schema in `project/instrukt/spec/domain/work`, composition in `project/instrukt/design/architecture/evaluation-evidence` | nothing: evidence and examined revisions are kept nowhere else; must be preserved |
| `state/activity.lock` | the activity store's write-isolation unit, held for each activity write — schema migration at the upgrade boundary (`instrukt install` and live `instrukt backup restore`), each governed action's entry, session attribution and capture batch — and waited for within a bound; readers never acquire it, and no activity write takes the writer lock | taken again by the next activity write |
| `state/runner.lock` | the lock serializing runner invocations | taken again by the next runner |
| `state/runtime-dispatch.lock` | serializes runtime dispatch owners for one command or wake; released between long-lived runner wakes so agent-issued commands remain available | taken again by the next runtime invocation |
| `state/computer-fleet.json` | the computer fleet's current failure on this computer, `{failure, since}`, written whole beside its previous version and renamed over it by `instrukt run`'s evaluation responder or `instrukt tick`'s fleet step while a failure lasts, removed on the next success or when no cluster connection is configured; readers take no lock; shown by `instrukt events status` as the worker `computer-fleet` (`project/instrukt/spec/domain/runner`) | nothing: the next attempt records the failure again |
| `state/runner-workers/<id>.json` | per-worker current failure records shown by `instrukt events status` (`project/instrukt/spec/domain/runner`, Runner background state) | nothing: the next failing pass records the failure again |
| `state/runner-skipped-wake.json` | the run loop's last skipped wake (`{at, cause}`), written whole atomically on dispatch-lock skip and removed on the next non-skipped wake; shown by `instrukt events status` (`project/instrukt/spec/domain/runner`, Runner background state) | nothing: the next skipped wake records it again, and the next non-skipped wake clears it |
| `state/runner-admission.json` | the run loop's last configuration admission outcome (`{at, outcome}`), written whole atomically on startup and each wake; shown by `instrukt events status` (`project/instrukt/spec/domain/runner`, Runner background state) | nothing: the next wake overwrites it |
| `state/eval-fingerprint/current.yaml` | the current eval fingerprint with its prose digest and units digest (`project/instrukt/spec/feature/publication/eval-fingerprint`) | the next `sync` |
| `state/eval-fingerprint/<commit>.yaml` | one record per published commit: the fingerprint it was published under and its prose and units digests; history that stamps' evaluation windows are attributed against, kept as written, a record that holds no digests holding its fingerprint alone | nothing: a lost record loses that commit's attribution; must be preserved |
| `rendered/<runtime>.uncompressed.md` | per runtime with a global agent file, that file's rendering with every source in its prose, under a name no agent runtime loads | the `docs/general/` owner's `sync` |
| `state/blueprint/<project>/<sha>/` | the latest complete graph and the one before it, per remote-main revision | the next push or pull |
| `workspaces/` | durable living workspaces across explicit global and project scopes (`project/instrukt/spec/domain/workspace`, declared below) | nothing locally (preserved by home backup) |
| `state/workspace.lock` | per-home advisory lock serializing mutating workspace commands (`project/instrukt/spec/domain/workspace`, declared below) | taken again by the next mutating workspace command |
| `cache/git/<host>/<owner>/<repo>/` | regenerable external git repository clones (`general/procedure/git-repo-ingestion`, declared below) | a fresh clone |
| `state/machine-id` | this computer's id, created once; the holder of its claims | re-created on first use (deleting it orphans this computer's live claims until they are released) |
<!-- change:explicit-role-models -->
| Path | Holds | Re-created from |
| --- | --- | --- |
| `instrukt.yaml` | the global configuration layer (runtime choice, App public profiles and fallback identity, non-bot git authors, module switches, runner settings, global `llm` model endpoints) | the user |
| `agents.yaml` | the user's overrides of the shipped role map (class, scoped `can` bundles, ordered model candidates, App references) and provider-instance profiles; optional | the user; the defaults are in the program (`project/instrukt/spec/feature/configuration/agent-selection`) |
| `secrets.env` | one owner-only machine-local source for all instrukt secrets, read by every path | protected secrets commands; agent runtimes' model-provider keys remain with the selected runtime, and API keys for configured capability-free model endpoints (`llm.*`) are instrukt secrets (`project/instrukt/spec/feature/configuration/owned-files`) |
| `companies/<name>/company.yaml`, `companies/<name>/secrets.env` | a company home: the company's committed settings document in its repository checkout (alongside committed `instrukt.yaml`) and its owner-only machine-local `secrets.env` (`project/instrukt/spec/feature/configuration/company-homes`) | the company's repository checkout (`company.yaml`); protected secrets commands or home backup (`secrets.env`) |
| `docs/general/`, `docs/<x>/`, `docs/project/<slug>/` | the published positions: snippets, `index.yaml` and `schema.yaml` when present, a domain's `workflow/` flavor files, and under `_compressed/` the compressed units the position's sources have, at each source's path relative to the position | the owning project's committed main, by `sync` |
| `state/index.yaml` | the global index at schema version 3, every entry carrying its owning project, published-file location and source checkout provenance, and its lineage facts (`project/instrukt/spec/domain/publication`); project entries resolve to the committed project store; every loader brings a version 2 index forward without dropping an entry, each delivered entry's source digest computed from its published file, an entry whose file cannot be read kept without one and named; the next sync persists version 3 | each project's `sync` |
| `state/publication/` | the ownership record (the one owner of each published position); per project, the commit last published and its checkout path; no record of the files a sync wrote outside the home | `sync` |
| `state/hook-runs/<repository>/` | each hook section's last run outcome for one repository, shared by all its worktrees: the folder is named by a digest of the repository's git common directory, and each record names the repository's path; shown by `instrukt hooks status` | the next hook run |
| `state/instrukt.db` | the state database (SQLite, WAL; `-wal` and `-shm` beside it): the local work record — todos and their status, artifacts and their reflection state, approvals, stamps, session bindings, pending and confirmed GitHub revisions, last known copies of the todos held elsewhere — and the runner's state — the event log, conditional-request validators, watched-ref observations, dispatched executions, authoritative object bindings and generation history, pending delivery targets and per-key locks, held task failures and the last wake-up; schema in `project/instrukt/spec/feature/work/state-database` | nothing for the work record (no other copy exists; must be preserved); operational runner state, authoritative object bindings and generation history must be preserved |
| `state/writer.lock` | the per-computer writer lock (the database's write-isolation unit), held for each local state-database write transaction, including the upgrade boundary's migrations; readers, network waits and reactions run outside it | taken again by the next writer |
| `state/reflection.lock` | the per-computer lock serializing the runner's GitHub reflection passes; it briefly takes the writer lock for each local commit of what reflection learned, always in reflection → writer order; todo commands and local readers never acquire it | taken again by the next reflection |
| `state/withdrawal.lock` | the per-computer lock a withdrawal command holds from before it records or resumes its intent (`withdrawal_intents`) until it closes it or returns, across its git and filesystem release and outside the writer lock, so a recorded intent no command holds is told apart from one in progress; an intent a refusal keeps stays recorded after the command releases the lock; taken before the writer lock and released when the withdrawal finishes | taken again by the next withdrawal |
| `state/delivered-release.lock` | the per-computer lock work holds while it releases a delivered todo's worktree and work branch; taken without waiting and by no command (`project/instrukt/spec/feature/work/todos`) | taken again by the next release |
| `state/company-generation/<key>/` | a company home adoption under way: the creation intent naming the owning organisation, the repository, the company's name and its GitHub administrator, written once its prerequisites are checked and before anything on GitHub is changed; the staging checkouts holding the new repository's root commit and the home's clone before it moves into place (`project/instrukt/spec/domain/repository`) | must be preserved while it exists: the next `instrukt init --company <key>` resumes it, and removes it once the home is in place |
| `state/company-generation.lock` | the lock under which company home adoptions take turns, held for one run of `instrukt init --company` across its GitHub calls and git transfers | taken again by the next adoption |
| `state/history.db` | the history store (SQLite, WAL; `-wal` and `-shm` beside it): retained conversations with their documents, their messages and the full-text index over titles and message text, and each source's extraction position and capture confirmations; schema in `project/instrukt/spec/feature/runner/history` | must be preserved: only conversations still held by a source can be extracted again |
| `state/history.lock` | the history store's write-isolation unit, held for each history write — schema migration and schema-freed reclamation at the upgrade boundary (`instrukt install` and live `instrukt backup restore`), and ongoing dialogue extraction, capture, dialogue-selection pruning and post-pruning/resumed reclamation by the history maintenance writer; readers and non-boundary writers refuse an older schema version directing to `instrukt install` before waiting for the lock, and readers never acquire it. No history read or write takes the writer lock | taken again by the next history write |
| `state/activity.db` | the activity store (SQLite, WAL; `-wal` and `-shm` beside it): evaluation evidence — governed actions, session attributions, compact runtime acts — and the capture bookkeeping that answers thread retention, owned by work; written in short transactions under `state/activity.lock` by each invoking process and the runner's capture, never under `state/writer.lock`; schema in `project/instrukt/spec/domain/work`, composition in `project/instrukt/design/architecture/evaluation-evidence` | nothing: evidence and examined revisions are kept nowhere else; must be preserved |
| `state/activity.lock` | the activity store's write-isolation unit, held for each activity write — schema migration at the upgrade boundary (`instrukt install` and live `instrukt backup restore`), each governed action's entry, session attribution and capture batch — and waited for within a bound; readers never acquire it, and no activity write takes the writer lock | taken again by the next activity write |
| `state/runner.lock` | the lock serializing runner invocations | taken again by the next runner |
| `state/runtime-dispatch.lock` | serializes runtime dispatch owners for one command or wake; released between long-lived runner wakes so agent-issued commands remain available | taken again by the next runtime invocation |
| `state/computer-fleet.json` | the computer fleet's current failure on this computer, `{failure, since}`, written whole beside its previous version and renamed over it by `instrukt run`'s evaluation responder or `instrukt tick`'s fleet step while a failure lasts, removed on the next success or when no cluster connection is configured; readers take no lock; shown by `instrukt events status` as the worker `computer-fleet` (`project/instrukt/spec/domain/runner`) | nothing: the next attempt records the failure again |
| `state/runner-workers/<id>.json` | per-worker current failure records shown by `instrukt events status` (`project/instrukt/spec/domain/runner`, Runner background state) | nothing: the next failing pass records the failure again |
| `state/runner-skipped-wake.json` | the run loop's last skipped wake (`{at, cause}`), written whole atomically on dispatch-lock skip and removed on the next non-skipped wake; shown by `instrukt events status` (`project/instrukt/spec/domain/runner`, Runner background state) | nothing: the next skipped wake records it again, and the next non-skipped wake clears it |
| `state/runner-admission.json` | the run loop's last configuration admission outcome (`{at, outcome}`), written whole atomically on startup and each wake; shown by `instrukt events status` (`project/instrukt/spec/domain/runner`, Runner background state) | nothing: the next wake overwrites it |
| `state/eval-fingerprint/current.yaml` | the current eval fingerprint with its prose digest and units digest (`project/instrukt/spec/feature/publication/eval-fingerprint`) | the next `sync` |
| `state/eval-fingerprint/<commit>.yaml` | one record per published commit: the fingerprint it was published under and its prose and units digests; history that stamps' evaluation windows are attributed against, kept as written, a record that holds no digests holding its fingerprint alone | nothing: a lost record loses that commit's attribution; must be preserved |
| `rendered/<runtime>.uncompressed.md` | per runtime with a global agent file, that file's rendering with every source in its prose, under a name no agent runtime loads | the `docs/general/` owner's `sync` |
| `state/blueprint/<project>/<sha>/` | the latest complete graph and the one before it, per remote-main revision | the next push or pull |
| `workspaces/` | durable living workspaces across explicit global and project scopes (`project/instrukt/spec/domain/workspace`, declared below) | nothing locally (preserved by home backup) |
| `state/workspace.lock` | per-home advisory lock serializing mutating workspace commands (`project/instrukt/spec/domain/workspace`, declared below) | taken again by the next mutating workspace command |
| `cache/git/<host>/<owner>/<repo>/` | regenerable external git repository clones (`general/procedure/git-repo-ingestion`, declared below) | a fresh clone |
| `state/machine-id` | this computer's id, created once; the holder of its claims | re-created on first use (deleting it orphans this computer's live claims until they are released) |
<!-- /planned-change:explicit-role-models -->

`backups/pre-migrate-<time>/` holds the copies the upgrade boundary writes
before it migrates anything, kept until the operator removes them
(`project/instrukt/spec/feature/runner/module-installation`).





Active ad-hoc worktree submissions live in `state/instrukt.db`'s runner-owned
`worktree_submissions` table so `instrukt repo submit` records each submission
and appends `runner.worktree_submitted` to `events` in one atomic transaction
under `state/writer.lock` (`project/instrukt/design/architecture/homes`,
`project/instrukt/spec/feature/work/state-database`), automatically inheriting
the backup-first upgrade boundary and home backup without a private SQLite
store. Background post-merge release of submitted ad-hoc worktrees and branches
runs outside `state/writer.lock` and `state/runner.lock`, serialized by one
non-blocking lock registered in live-home restore's fixed lock set beside
`state/delivered-release.lock`:

| Path | Holds | Re-created from |
| --- | --- | --- |
| `state/ad-hoc-release.lock` | non-blocking per-computer lock serializing background merged ad-hoc worktree and branch release (parallel to `state/delivered-release.lock` for delivered todos); taken by no interactive command, ordered strictly `ad-hoc-release` → `writer` when retiring a settled submission | taken again by the next ad-hoc release |

Company outbound replies (`instrukt company reply`, `instrukt company message`,
and terminal error replies) execute directly through the connector without a
pre-effect local outbox database (`sdlc/policy/state-storage`), with
`instrukt company reply` committing only a short post-effect settlement write
in `state/instrukt.db` after connector acceptance (never holding
`state/writer.lock` across external network I/O). Synchronous read-only or
single-file company commands (`instrukt company targets`,
`instrukt company message`, `instrukt company status`, `instrukt mcp`, and
`post-commit` knowledge proposals) never acquire `state/writer.lock`. Legacy
`state/company-turn-status/*.json` currently remains on disk as a fenced
divergence tracked in `project/instrukt/design/architecture/homes` (not a
pattern for new features under `project/instrukt/adr/0003-two-store-sqlite-ceiling`
and `project/instrukt/adr/0004-nats-single-messaging-spine-for-runner`):

| Path | Nature & owner | Loss cost | Medium, write-isolation unit, scope & bound |
| --- | --- | --- | --- |
| `state/company-turn-status/<binding-digest>.json` | Authoritative latest curated working status for one active addressed turn (`company` context); single writer is `instrukt company status` (`project/instrukt/spec/domain/company`) | Low: working indicator degrades to the default calm line | Bounded single-record atomic JSON file written whole with symlink refusal and zero database or writer lock. The connector host's status loop reads lock-free without mutating or unlinking the file and ignores entries whose session or turn input identity does not match the active turn. Scope: per-home, excluded from home backup (`project/instrukt/spec/feature/runner/home-backup`); at most one small file per conversation binding |

Home backup adds two bounded single-writer state files under `state/`, kept
outside `state/instrukt.db` and `state/writer.lock` (`sdlc/policy/state-storage`),
plus one serialization lock for backup runs:

| Path | Nature & owner | Loss cost | Medium, write-isolation unit, scope & bound |
| --- | --- | --- | --- |
| `state/backup-state.json` | External bookkeeping; single writer `instrukt backup run` (`runner` context). Holds `schema_version`, `first_attempt_at`, `last_attempt_at`, `last_outcome` (`ok` \| `failed`), `last_generation`, `last_success_at`, and redacted `last_error` (preserving `first_attempt_at`, `last_success_at`, and `last_generation` across subsequent failed runs, and advancing `last_success_at`/`last_generation` once `_validated/<key>` is published) | Standing degrades to `never_run` until the next `instrukt backup run`; remote generations stay intact and discoverable via `instrukt backup list` (no remote rebuild on local reads) | Bounded single-record JSON file (`< 4 KiB`), written whole and atomically (`0600`). Write-isolation unit: `state/backup.lock` (readers such as `instrukt status` and `instrukt events status` read lock-free via atomic rename). Scope: per-home (`INSTRUKT_HOME`); overwritten in place, never grows, excluded from backup archives |
| `state/backup.lock` | Lock file; taken exclusively by `instrukt backup run` (and non-blocking by live-home `instrukt backup restore`) | Taken again by the next backup run | Advisory lock file serializing concurrent `instrukt backup run` invocations and writes to `state/backup-state.json`; never shared with `state/writer.lock` or `state/runner.lock`. Scope: per-home |
| `state/backup-staleness-notified.json` | External bookkeeping; single writer `instrukt tick` / `instrukt run` (`runner` context). Holds `schema_version`, `episode_anchor` (`last_success_at`, or `first_attempt_at` when no backup has succeeded yet), and `notified_at` so staleness invokes `runner.notify` once per episode | At most one duplicate staleness notification on the next runner wake if lost while still stale; no data loss or network transfer | Bounded single-record JSON file (`< 1 KiB`), written whole and atomically (`0600`) before invoking `runner.notify` for a stale episode and removed when a newer `last_success_at` is observed. Write-isolation unit: `state/runner.lock` (never shared with `state/backup.lock` or `state/writer.lock`). Scope: per-home; overwritten/removed in place, never grows, excluded from backup archives |

Channel-gated self-update and checkout-free platform standing execution add
bounded single-writer state files, one serialization lock, and the
machine-local platform execution root under `INSTRUKT_HOME`, kept outside
`state/instrukt.db` and `state/writer.lock` (`sdlc/policy/state-storage`):

| Path | Nature & owner | Loss cost | Medium, write-isolation unit, scope & bound |
| --- | --- | --- | --- |
| `state/self-update.json` | External bookkeeping (GitHub Releases ETag, `(channel, api_url)` ETag scope, `next_poll_at`, bounded recent `applied_edge_identities`, `last_applied_asset_updated_at`, `held_release`, `held_event_emitted_for`, `notified_failure_episode`) and authoritative local operational state for the latest self-update, convergence, and health-assessment pass (`runner` context) | Resets conditional-request ETag and poll cooldown (one unconditional poll on next wake), hides prior standing until the next wake, and may repeat at most one `instrukt.installation.release_held` emission (deduplicated by deterministic occurrence ID) or one failure anomaly notification; no binary, work record, or config is lost | Bounded single-record JSON file (retaining `MAX_APPLIED_EDGE_IDENTITIES` recent edge identities per `crates/instrukt-runner/src/self_update/_state.rs`), written whole and atomically (`0600`) with leaf-inclusive symlink refusal. Write-isolation unit: `state/self-update.lock` (readers such as `instrukt status` and `instrukt events status` read lock-free via atomic rename). Scope: per-home; overwritten in place, never grows, excluded from backup archives |
| `state/self-update.lock` | Advisory lock file serializing self-update poll, install, convergence, and assessment passes and writes to `state/self-update.json` (`runner` context) | Taken again by the next self-update pass | Non-blocking exclusive advisory lock; never shared with `state/writer.lock`, `state/runner.lock`, or `state/backup.lock`; registered in live-home `instrukt backup restore`'s fixed lock set. Scope: per-home, excluded from backup archives |
| `state/.self-update-staging-*` | Transient private staging directory holding downloaded `SHA256SUMS`, `.tar.gz` archive, and unpacked binary during verification (`runner` context) | Nothing; removed unconditionally on attempt exit | Private `0700` temp directory under `state/`, cleaned on drop, excluded from backup archives. Scope: per-home |
| `platform/` | Authoritative machine-local execution root for platform-home standing agents (`SubscriptionHome::Platform`, `runner` context) | Re-created empty on next platform standing activation or `instrukt install`; runtime project re-converges on install or launch | Plain `0700` directory confined under `INSTRUKT_HOME` (symlink-refused), outside backup archives, independent of any local `instrukt` git checkout (`project/instrukt/spec/feature/runner/procedure-standing-agent`). Scope: per-home |



Living workspaces, the external git clone cache and the speech-to-text cache
live outside `state/instrukt.db` and `state/writer.lock`
(`sdlc/policy/state-storage`):

| Path | Nature & owner | Loss cost | Medium, write-isolation unit, scope & bound |
| --- | --- | --- | --- |
| `workspaces/` | Authoritative durable living workspaces owned by the `workspace` context (`project/instrukt/spec/domain/workspace`). Included in `home-backup` archives | Unrecoverable locally once lost unless restored from `home-backup` | Plain filesystem directories with bounded atomic `.meta.yaml` metadata files and leaf-inclusive confinement under the home root; write-isolation unit `state/workspace.lock` (read-only `show` and `list` take no lock and write nothing); per-home scope (`INSTRUKT_HOME`); retention and soft-removal lifecycle owned by `project/instrukt/spec/domain/workspace` |
| `state/workspace.lock` | Advisory lock file owned by `workspace`, also acquired non-blocking by live-home `instrukt backup restore` | Taken again by the next mutating workspace command | Advisory file lock serializing mutating workspace commands; never shared with `state/writer.lock`, `locks/docs.lock`, `state/runner.lock`, or `state/backup.lock`. Scope: per-home |
| `cache/git/<host>/<owner>/<repo>/` | Derived external git clones governed by `general/procedure/git-repo-ingestion`; source of truth is the upstream repository and fetched revision; plain git owns writes, with no instrukt registry | Re-cloning requires network transfer; irreplaceable notes belong in living workspaces | Standard persistent git working trees, outside backup; no instrukt lock or rows; per-home, retained for reuse until operator removal |
| `cache/transcription/` | Derived, owned by installation (`runner` context): the one speech-to-text model file at the pin installation owns, source of truth the pinned upstream revision; and `work/`, the local speech-to-text server's working directory, holding its transient audio conversions while a request runs (`project/instrukt/spec/feature/runner/module-installation`, Local speech-to-text server) | Re-downloading the model (about 574 MB); nothing for `work/` | Plain files under the home, outside backup; the model file is written once through a staging file renamed into place after its checksum matches, and placing it removes any other model file there, so it holds one copy; `work/` is `0700` and its files are removed by the server after each request. Scope: per-home, machine-local, never transferred: a restored or moved home re-creates it on the next `instrukt install` |

The state directory is resolved to its canonical location once, and every path and
lock above derives from it, so a home reached through a link keeps one authority;
a link at the database file itself is refused
(`project/instrukt/spec/feature/work/state-database`). The state database holds
only the minimal restart-surviving conversation state (`connected_conversations`,
`conversation_turns`, `connector_watermarks`, and `connector_states`); refusal
dedupe and no-work outage intervals live ephemerally in runner process memory,
and no `state/connector-read-back.sqlite` store exists. Runner background worker
failures live under
`state/runner-workers/` beside `state/computer-fleet.json`, and wake-loop admission
and skipped-wake state live in `state/runner-admission.json` and
`state/runner-skipped-wake.json`, outside
the state database and `state/writer.lock`
(`project/instrukt/spec/domain/runner`, Runner background state). Installation
keeps no record of the units it wrote and the runner service publishes no
identity: both converge by name
(`project/instrukt/spec/feature/runner/module-installation`).



A project carries `instrukt.yaml` (the project layer) and documentation in
three positions:

```
docs/system/        always on: rendered into every agent CLI's user-scope instruction file   ids system/<type>/…
docs/domain/<x>/    on demand: one line in the global file; rendered by `instrukt docs get --domain <x>`   ids <x>/<type>/…
docs/project/       the project: rendered into its root AGENTS.md   ids project/<slug>/<type>/…
docs/_compressed/   no position: one compressed unit per in-scope source selected by each position's `index.yaml` compression scope, at the source's path relative to docs/
```

Holding `docs/system/` or a `docs/domain/<x>/` is what makes a project
publish it; one project owns each on a computer, and `system` and `project` are never a domain's name. Each position may carry an `index.yaml` selecting
what is rendered and a `schema.yaml` adding sections
(`project/instrukt/spec/domain/docs`). The project also carries its one
committed `AGENTS.md`, at its root, rendered at each commit from
`docs/project/index.yaml` and the repository's own content, the generated and
git-ignored `.instrukt/schemas/` its YAML files' modelines name, and
instrukt's marked sections in its git hooks. No generated index lives in a
repository, and no git filter rewrites its files: references are snippet ids
the CLI resolves when read.

### Common CLI surface

Every public command accepts `-h` and prints its own command and flag
contract without executing its operation: what the command, each flag and
each setting it touches is for, and when to choose it. `instrukt -h` lists the
commands. Docs name `-h`.

`instrukt --version` prints `instrukt <version>`; a binary built for the `edge`
release prints its edge build identity instead
(`project/instrukt/spec/domain/distribution`). The build receives that commit
from the release workflow, and a malformed commit fails the build.

A command that fails ends with one readable line on stderr, `instrukt: `
and then what failed, where, and what to run when there is a door; it is
printed once and the exit status is non-zero. An error's causes follow it
on that line, each once; findings that read as a list are joined with `; `.
A command that meant to act and could not — a writing `docs render` left with findings, a converging `install` left incomplete, `docs get` with a
configured value it could not resolve, `docs schema` with findings, a
`history search` that could not reach every computer — ends the same way,
after its output, exit status 1; its line points at what that output holds
in the mode it was asked for, text or JSON.

A command whose job is to report findings keeps its report as its output
and adds no line: its exit status says there are findings. `config
validate`, `docs validate`, `docs render --check`, `docs units`, `docs budget`,
`install --check`, `specs coverage --check` and `fleet check-removal` exit 1
with findings (for
`fleet check-removal`, whenever removal is unsafe, including an unconfigured,
unusable, unreachable or refusing cluster store); `docs units` exits 3 when it
names only stale, missing or orphaned compressed units, and 0 when there is
nothing to compress; `docs budget` is read-only, repository-local, untraced,
and mapped to `docs-read`, exiting 0 when every checked capped runtime
entrypoint fits within its declared cap (or none apply) and no finding is
reported, and 1 when any finding or cap overrun is reported; `status` exits 0
whatever its
report says once every part was read, and 1 when a part could not be read
(`project/instrukt/spec/feature/publication/instrukt-status`); `fleet members`
exits 0 once the membership record is read (including per-member degraded or
unidentified entries) and fails with one `instrukt:` stderr line and exit
status 1 when the cluster store cannot be used or read
(`project/instrukt/spec/domain/runner`); `specs reserve`
exits 3, 4 or 5 for a reserved, unknown or ambiguous use case; `todo work`
exits 1 when the todo cannot be claimed or its factual ledger cannot be
rendered, and its output says why.
Nothing on the terminal is a program's debug rendering of a value: durations
are whole seconds, kinds and verdicts their plain names. Usage errors keep
the command-line parser's own text and exit status 2.

### External surfaces

| Surface | Used by | How |
| --- | --- | --- |
| git | publication, repository, blueprint, work, workflow, runner, company | the `git` CLI; hooks; work publishes a todo's work branch to the remote the default branch tracks |
| GitHub | work, workflow, runner; configuration and repository through work's GitHub boundary | its API (address configurable, `github.api_url`) through one writer per computer; for adding a company, whether a login names an organisation, and the company repository's creation, administrator and default branch under the project identity; for a company's knowledge proposals, the readiness of the proposal pull-request credential, whether any pull request has a commit as its head and opening the proposal's pull request as the identity the `company-agent` role selects (`project/instrukt/spec/feature/work/github-apps`) |
| Configured agent runtimes | publication (via runtime) | rendered global files in each configured runtime's home, written whole on every sync and never removed, and the entrypoint-loading settings each requires; the configured runtimes are read through the selected runtime's adapter (`project/instrukt/spec/domain/runtime`) |
| Configured runtime | runtime (consumed by runner, company, publication, configuration, work, workflow) | vendor-neutral `RuntimeAdapter` trait in `instrukt-runtime` with concrete adapter crates wired solely by `instrukt-cli`; `instrukt-runtime-t3` implements all live start, send, state, turn-correlation, and start/send/input/assignment observation over authenticated T3 RPC (`orchestration.launchThread`, `orchestration.dispatchCommand`, `orchestration.getThreadProjection`) and supported T3 CLI/HTTP surfaces with **zero live reads of T3's `statev2.sqlite`**; internal projection-database reads stay isolated inside `instrukt-runtime-t3` strictly for non-live `ColdTextSource` (`history`) and guarded purge/reconciliation (`thread-retention`); `runner.runtime` selects among compiled declarations, never detected |
| Configured graph engine | blueprint | an adapter emitting the node-link contract |
| Declared MCP servers | runner | `instrukt mcp`: a connection per call over the network, carrying the login `project/instrukt/spec/feature/runner/mcp-access` selects |
| Configured model endpoint | screening | one OpenAI-compatible `POST {url}/chat/completions` request per capability-free call (omitting `tools`, no redirects, 1 MiB body cap) over `reqwest` through the host-supplied `instrukt-outside::Gate`, to the admitted global `llm.screening` endpoint (`https` or loopback `http`, optional `${NAME}` key) |
| Configured transcription endpoint | company | one OpenAI-compatible `POST {url}/audio/transcriptions` `multipart/form-data` request per voice message (no redirects, code-owned upload and response body caps) over `reqwest` through the host-supplied `instrukt-outside::Gate`, to the admitted global `llm.transcription` endpoint (`https` or loopback `http`, optional `${NAME}` key) |
| OS scheduler | runner | `instrukt tick` each minute; when global `backup` is validly configured, one owned daily timer invoking `instrukt backup run` at the configured local time (`project/instrukt/spec/feature/runner/module-installation`) |
| S3-compatible object storage | runner | one-shot CLI commands (`instrukt backup run\|list\|restore`) speaking provider-neutral S3 APIs directly through the S3 client with plain upload framing (without `aws-chunked` streaming-trailer checksums), built-in bounded retries, and single-object and multipart upload and server-side copy over credential-free `https` (or loopback `http` for local verification); never wrapped through `instrukt-outside` (`project/instrukt/design/architecture/outside-gate`, `project/instrukt/spec/feature/runner/home-backup`) |
| OS service manager | runner | the ingress receiver's socket and service, with a company's connector declared the owned service that keeps `instrukt run` running, and on macOS with a company's connector declared the owned local speech-to-text server (`project/instrukt/spec/feature/runner/module-installation`) |
| Homebrew | runner | on macOS, `brew install whisper-cpp ffmpeg` when the speech-to-text server program (`whisper-server`) or the audio converter (`ffmpeg`) is missing from `PATH`; a computer without `brew` has an unmet prerequisite naming it; the installed program keeps Homebrew's version and upgrades (`project/instrukt/spec/feature/runner/module-installation`) |
| Hugging Face | runner | on macOS, one `https` download of the speech-to-text model at the revision installation pins, refused unless its sha256 matches the pinned checksum (`project/instrukt/spec/feature/runner/module-installation`) |
| Slack | company, through its Slack connector | one Socket Mode connection opened outward per declared Slack connector (`connectors.<name>` with `kind: slack`, or `connectors.slack`), hosted in `instrukt run` by the runner with `(company, connector)`-isolated bot identity and rate limits; its history, curated working status, and explicit-reply posting calls with the bot token (`project/instrukt/spec/feature/company/slack-connector`) |
| GitHub Releases | distribution, runner | distribution publishes per-`stable`-tag releases and the rolling `edge` prerelease (never latest) with per-target archives, `SHA256SUMS` and `install.sh` (`project/instrukt/spec/domain/distribution`); runner self-update polls `{github.api_url}/repos/InstruktAI/instrukt/releases` (`?per_page=30` for `stable`, `/tags/edge` for `edge`) directly with conditional `ETag` requests, minimum poll cadence (`MIN_POLL_CADENCE`), and `instrukt-outside::Gate` cooldowns in `instrukt run`, downloading `SHA256SUMS` and target archives over `https` (or loopback `http` only when `github.api_url` targets loopback) (`project/instrukt/spec/domain/runner`) |
| Agent Skills and the `skills` command (`skills.sh`) | distribution | the cockpit skill `skills/instrukt/SKILL.md`, installed into every agent CLI on the computer |
| Claude's plugin, skill and plugin catalog formats | publication | files written in those formats into a company's repository: the company's skill under `skills/<key>/` and its plugin's entry, which is the plugin's manifest, in `.claude-plugin/marketplace.json`, created where the repository holds none (`project/instrukt/spec/feature/publication/company-plugin`); no Claude program is run |


## Invariants

- **Explicit execution lifetimes.** `run` hosts long-lived independent readers
  and the company conversation relay (driven by connector intake and bounded
  live `read_state` polling while addressed turns are in flight); scheduled
  `tick` drains pending then new instrukt-event
  entries within a bounded invocation. The separately installed ingress
  receiver outlives runner downtime. There is no additional consumer daemon;
  scheduled-only reactions wait for the next wake.
- **Zero live runtime-database reads.** No live runner, company, or CLI command
  reads a runtime's private database. All live session and turn state crosses
  `RuntimeAdapter`'s authenticated live interfaces, and compile-time crate
  boundaries isolate every concrete runtime adapter behind `instrukt-cli`.
- **Each project publishes only its own part.** Publication never reads
  another project's repository; the global index is patched by owner, never
  rebuilt from all sources. `docs get` reads project snippets from
  `~/.instrukt/docs/project/<slug>/…`, including another project's ids;
  source paths identify where to author, not where to read live content.
- **Committed state is the source.** Publication reads a project's committed
  main, never its working tree; the blueprint is generated for a pushed
  revision.
- **The record is the state.** The workflow engine stores no phase; it derives
  state from the record on every call.
- **Main is green by construction.** Only the integrator moves main, and only
  to a commit whose checks passed.
- **Git hooks belong to everyone.** instrukt touches only its marked section,
  never uses `exec`, and never blocks git after the fact.
- **A cloned repository does not decide what runs on a machine.** The runtime
  choice lives only in the global layer, and so does the command form of
  `blueprint.engine`; a project layer may only name a shipped adapter.
- **Owned child commands leave no descendants.** instrukt cleans each own
  child-command process group on success, failure, timeout and interruption;
  the runtime retains ownership of its agent lifecycle.
- **Agents read; instrukt computes.** Freshness, ownership and state are
  instrukt's to compute; agents consume answers that name what they reflect
  (a SHA, a version).
- **One home per concern.** The map of homes is
  `project/instrukt/design/architecture/homes`: for each cross-cutting concern
  the one place that owns it, the concerns with no home yet, and the known
  divergences (`project/instrukt/principle/one-home-per-concern`).

## Primary flows

### Install

```mermaid
flowchart LR
  A["install instrukt (stable | edge | --version)"] --> B["install.sh: allowlist, platform, SHA256SUMS, layout, --version identity check"]
  B --> C["atomic rename to instrukt in install directory"]
  C -- "stable / pinned" --> D["npx skills add InstruktAI/instrukt@vX.Y.Z --skill instrukt -g"]
  D --> E["next session, any agent CLI: cockpit skill"]
  E --> F["cockpit: instrukt status, then the interview"]
```

The release installer is the one way the binary is installed or updated, from
either channel, from any agent or none: it writes only `instrukt` into the
install directory and touches no profile, home or agent setting, and an `edge`
install's next steps name no SemVer skill release
(`project/instrukt/spec/feature/distribution/release-installer`). The skill
carries no binary and upgrades none on its own; a `stable` skill and binary of
the same release share one version. Everything set up afterwards goes through
the CLI into the configuration layers, never into the skill
(`project/instrukt/spec/domain/distribution`).

The CLI wires one set of migration participants for installation and live
restore. Runner inspects the home at the point of use, after the swap for a
live restore. Each owner supplies its findings, backup targets and conversion
through runner's `MigrationParticipant` interface
(`sdlc/policy/domain-ownership`). A participant keeps the inspected work for
that invocation. The read-only check ends with findings.

Runner owns the order across participants and the shared backup barrier
(`project/instrukt/spec/feature/runner/module-installation`). A participant
can require a copy of an unchanged resource when another owner migrates.
Work decides which company inputs its state migration needs and how to
protect credentials in copies. A failure stops the sequence and preserves
the record of completed steps. Cleanup that depends on successful migration
runs last.

### Publish

```mermaid
flowchart LR
  A[commit / merge / rebase on main] --> B[hook section]
  B --> C[instrukt sync, detached, under lock]
  R[commit] --> S[pre-commit section: render AGENTS.md from the commit's content and units, stage]
  K[checkout] --> Q{primary checkout?}
  Q -- yes --> C
  Q -- no --> P[return to git]
  C --> M[refused while the machine's configuration is older]
  M --> F[validate and render main, units checked; claim and compare system, domain and project positions with their units]
  F --> G[patch global index by owner, with lineage facts]
  G --> H[global agent files, each source as its current unit or its prose, and their uncompressed copies, if owner of system]
  H --> J[refresh editor schemas and modelines]
  J --> I[fingerprint: prose and units digests; write only what is missing or different; record published commit]
```
### Knowledge output composition

CI standalone skills compose admitted ordinary sources and explicit release
data; local company entrypoints select only company-owned ordinary project
knowledge. Both use committed identity and common generic framing through
`project/instrukt/design/architecture/knowledge-publication`.
CI skill publication is separate from local entrypoint rendering and home sync;
candidate reproduction consumes only the entrypoint operation.

### Compress

```mermaid
flowchart LR
  A["prose change merged to main"] --> B["renderings hold that source in prose"]
  A --> C["post-merge automation of the repository"]
  C --> D["instrukt docs units --json in a fresh clone"]
  D -- exit 0 --> BGT["instrukt docs budget in checkout"]
  D -- exit 3 or 1 --> E["author writes lossless units, removes orphans; independent side-by-side fidelity review until clean"]
  E --> F["instrukt docs units, then instrukt docs render"]
  F --> G["commit lossless units and AGENTS.md to main"]
  G --> H["sync publishes units; entrypoints and domain reads hold in-scope baseline sources compressed"]
  G --> BGT
  BGT -- exit 0 --> Z["within declared runtime caps"]
  BGT -- exit 1 --> R["red check: trim index.yaml selection or prose; never squeeze units"]
```

instrukt is the mechanical half of this loop and the repository's automation
the intelligent half. instrukt decides each position's in-scope sources from
its `index.yaml` `compression` scope, decides each unit's state and structural
admissibility from the checkout alone, renders entrypoints and domain reads
through one unified unit-substitution contract with per-source prose fallback
for each source held in full, and tells the automation, with a distinct no-op
outcome, exactly which units to write. Budget enforcement runs strictly after
lossless units are committed, via the separate read-only offline `instrukt docs
budget` command — sharing the same global-file rendering and framing pipeline
over the checkout tree with configuration's offline defaults-only project-layer
view and docs' offline read-pipeline mode, accumulating every finding and
measuring every valid capped runtime entrypoint — so runtime-cap overruns mark
the pipeline red without blocking lossless unit publication or incentivizing
lossy squeezing. instrukt never starts the
automation, calls a model or holds a model credential; the automation is
composed from the repository's shared workflows
(`project/instrukt/policy/shared-workflows`), and an authoring agent may renew
a unit in its own change the same way
(`project/instrukt/spec/feature/publication/compressed-units`). Units live with
their sources in each repository, so every view a rendering reads — the commit
sync publishes, the staged index of the `pre-commit` section, the working tree
of `instrukt docs render`, `instrukt docs units`, and `instrukt docs budget` —
decides currency from the same committed bytes on every computer.

### Company source and release boundary

Configuration supplies the committed company identity. Docs supplies the
ordinary project/domain source model and typed index; publication supplies
the company-base release value for CI company-skill publication. Its consumers
take company-owned project sources from the selected repository view. The
ordinary publication/rendering flow consumes the admitted ordinary source
inventory under `project/instrukt/spec/domain/publication`; the release base
enters through its explicit company-skill input. Runtime company composition and
generation belong to the publication consumer's company-output contracts;
the source interface supplies data, not a second renderer. The release value
is not another home's publication and adds no cross-repository filesystem read.

Distribution builds the binary with publication's authored source data and
packages it through the existing release path. The binary exposes that data
through publication's source interface; no runtime distribution service or
new crate dependency participates. Repository adoption requests publication's
agent material through the same consumer operation it uses for the company
skeleton (`project/instrukt/spec/domain/repository`).
Configuration's prepared new-home overview is separate release source data
under `project/instrukt/spec/domain/configuration`; company-home generation
consumes it without changing existing company-owned facts.

### Read

`instrukt docs index` shows everything published plus the `docs/project/` docs
of the project the caller stands in, and `--domain <x>` narrows it to one
domain; `instrukt docs get <id>` reads a snippet in authoritative full prose
naming its required reads, `--closure` adds them transitively in full prose,
each once, and `--domain <x>` renders that domain's `index.yaml`, applying
publication's per-position compression scope and per-source unit substitution
rules to its baseline while resolving read-time `@config` directives on held
bodies (`project/instrukt/spec/feature/docs/progressive-retrieval`,
`project/instrukt/spec/feature/publication/compressed-units`). Every
reference is a snippet id (or a bare domain name in a required read) that the
CLI resolves; `get` resolves `@config` directives in-process at read time for
configured values. Agent operations render native instructions from the
selected runtime entry; the agent carries them out in its own conversation. The
compiled adapter acts for instrukt without an agent, or for an explicitly
missing native capability. No snippet runs a command. Authoring reads and edits
the source file; `docs get` is for knowledge.

### Push and map

A graph exists for every remote-main revision a machine gets: the pre-push
section sees its own push to `main`, and a pull that moves main (post-merge,
post-rewrite) brings another; each records the SHA and starts generation
detached, so git never waits. How generations are serialized, stored and chosen is the blueprint context's
(`project/instrukt/spec/domain/blueprint`); answers always name the SHA
they reflect.

### Integrate

```mermaid
sequenceDiagram
  participant I as integrator (agent)
  participant G as GitHub
  participant R as runner
  I->>G: push candidate to integrate
  R->>G: each tick: candidate's CI status (conditional request)
  R-->>I: runner.ci_completed
  alt green
    I->>G: fast-forward main to that commit
  else red
    I->>I: judge: back to todo / fix / find culprit
  end
```

Branch protection with required checks refuses any push of main to a commit
without a green result. A project without CI gets the same gate locally: the
integrator runs the project's documented test command on the candidate, and only a
passing candidate is fast-forwarded onto main.

### Run

The runner (`instrukt run`, or `instrukt tick` from the OS scheduler) does what
the switched-on modules need: it dispatches todos (when `runner.autostart`), and
starts or wakes standing agents on events. It reaches a runtime only through
the `runtime` context's neutral adapter trait for unattended operations. Its
operational sessions surface is `instrukt sessions list`; agents discover and
operate conversations through configured native instructions, recording
attempts and native child ids through work commands. Start-or-wake holds exact
object-key ownership across native operations and short database transactions.
The binding is authoritative: each generation captures its native
command/thread IDs and launch request before creation. Lost replies replay that
fixed native identity; unknown observations and sends leave work pending.
Outstanding work after confirmed native archive or deletion starts a successor
generation through the same owner. instrukt derives the single repository todo
branch `<slug>/work`; the selected runtime creates the corresponding worktree
from `origin/main` and refuses an existing local `<slug>/work` branch. Work on another
computer creates its local `<slug>/work` branch from `origin/<slug>/work`.
Native shared children (both preparation and build roles) use that recorded
workspace serially and commit directly on `<slug>/work`; completion stamps
release attempts atomically. `kind: task` creates no git worktree. Pending docs
fold at work delivery, and after confirmed delivery the runner has work release
the clean `<slug>/work` worktree and delete `<slug>/work` locally and on
origin, on each computer that holds them. On each invocation the runner also
removes a project's declared regenerable output from the todo worktrees
workflow reports idle, and a session working a todo reclaims its own worktree
with `instrukt repo reclaim`; no agent issues a deletion command for either
(`project/instrukt/spec/feature/runner/worktree-reclamation`). Ad hoc work uses
its own reviewed one-off worktree; main is integrator-only while `modules.todos`
is enabled in an adopted project. Before dispatch
each tick, the runner fetches canonical remote main and fast-forwards a clean
canonical checkout when it lags. Post-merge publication and blueprint
maintenance run on each computer; dirty, misplaced or diverged checkouts are
preserved untouched, and persistent upkeep obstructions wake their standing
owner once per stuck state through
`project/instrukt/spec/feature/runner/maintenance-attention`. No routine
integrator local sync or main-ahead event is needed. New
phase branches use freshly fetched origin/main. Session ending remains the
runtime's responsibility. A step is done when the record carries its artifact
and stamp, never when a session's reply says so. Whatever needs the human is a
session asking in its thread; only anomalies are sent through `runner.notify`.

An ad-hoc linked worktree is handed off with `instrukt repo submit`, which
records the active submission in `state/instrukt.db`'s `worktree_submissions`
table and appends `runner.worktree_submitted` to `events` in the same
transaction under `state/writer.lock`, then announces unconfirmed local facts
to the local NATS JetStream endpoint (`INSTRUKT_LOCAL`) right after commit so
the project's standing integrator wakes without waiting for a runner round
(`project/instrukt/spec/feature/runner/worktree-submission`,
`project/instrukt/spec/feature/runner/event-transport`). For every considered
project (`todos` or `events` switched on, including `events`-only projects),
the runner's reclamation pass reads active submissions lock-free: while waiting
for merge it stages and deletes admitted declared regenerable output when the
worktree is still on the submitted branch at the submitted `head`, clean, and
observed `Idle` through `runtime`'s optional `worktree_activity` capability;
once remote canonical main contains the submitted `head`, deferred reclamation
(outside `state/runner.lock` and `state/writer.lock`, serialized by
non-blocking `state/ad-hoc-release.lock`, using shared `instrukt-core::git`
primitives) sweeps staged output (holding back release and retirement while
any staged output remains undeleted or its existing parent directory cannot be
read in full), releases the worktree, local branch, and `origin` remote branch
in strict order, and retires each settled submission via a single conditional
delete on `(project, worktree, submission_id)` in `state/instrukt.db`
(`project/instrukt/spec/feature/runner/worktree-reclamation`).

Cold dialogue maintenance and retention compose the owner contracts in
`project/instrukt/spec/domain/runner` and
`project/instrukt/spec/domain/runtime`. The CLI wires company membership and
hosted-home catalog lookups from company and protected-session snapshots from
work. It wires work's behavioral extraction, whose capture runs in the
runner's maintenance and whose completion answer retention reads
(`project/instrukt/design/architecture/evaluation-evidence`); a runtime
without behavioral activity reaches retention as a deferral.

Periodic pulls, synchronous explicit `instrukt history extract`,
dialogue-selection pruning and post-pruning or resumed reclamation run through
the history maintenance writer under `state/history.lock`. Schema migration of
an existing older `state/history.db` — together with immediate reclamation of
space freed by a history schema migration, conversion of older machine-owned
global configuration, migration of legacy per-company `knowledge-proposals.db`
rows into lock-free `<company>/.instrukt/proposals/<commit_sha>.json` files,
and removal of retired satellite store files — belongs exclusively to the
backup-first upgrade boundary (`instrukt install` and live
`instrukt backup restore`,
`project/instrukt/spec/feature/runner/module-installation`). Every non-boundary
reader or writer refuses an older `state/history.db` or machine configuration
with the `instrukt install` door before waiting for its lock. Retention
obtains current capture/extraction answers on every pass, keeps pass outcomes
ephemeral in memory during a runner session and in structured logs without a
persisted database or lock file, and delegates native deletion, under the
command identity runtime derives from the observed loss set, and its
reconciliation from the runtime's own command record to runtime; it records no
intent of its own before the external effect. Periodic maintenance runs outside
live dispatch and company input handling; no work, history or company database
transaction crosses an external runtime operation.

Each isolated company environment's persistent home contains its own history
and maintenance stores. For company homes whose confined folders are locally
accessible on the current host, company's host catalog supplies their confined
locations opened read-only (`Opening::Quiet`) and runner supplies read-only,
company-attributed host search (`UC-HI5`). Independently hosted Linux guests
(`project/instrukt/design/architecture/company-hosting`) hold their own
`state/history.db` inside each guest and are searched locally inside each guest
rather than over remote runtime peer links. Companies use no shared multi-tenant
history transport. Optional operator-node merged search retains its private
transport under `project/instrukt/spec/feature/runner/history`. Host search adds
no central archive, source extraction or owner-side upgrade: an older company
store is reported individually with the owner-side `instrukt install` door, and
a current-schema store with unfinished dialogue-selection pruning or pending
reclamation is reported with the owner-side history-maintenance door.

The module-installation contract supplies periodic history demand; the
retention setting itself creates no independent daemon or native scheduler.
Cold source reads and native purge checks stay in the concrete runtime
adapter, while all runner contracts remain vendor-neutral.

Procedure activation is durably accepted before runtime execution. The adapter
supplies procedure-first assignment and untrusted event data through bounded
logs with one session-wide waiting slot. The selected runtime realizes ASAP
according to its declared delivery realization
(`project/instrukt/spec/feature/runtime/adapter`); only-at-entry delivery waits
for observed idleness. Runner automation never settles a standing runtime
thread. A standing procedure may self-settle when parked dormant
(`general/procedure/event-handling/overview`,
`project/instrukt/spec/feature/runner/procedure-standing-agent`); a settled
standing thread, by itself or by a human, stays reachable and wakes on its next
activation or message.

Fleet attention composes three owners without a watcher. Work calls the
runner's fleet-attention contract with the facts of each change it makes to a
todo's status, hold or attempts, inside that change's own transaction; the
runner decides which facts are conditions and appends them, together with the
conditions it observes in executions and an agent's raise through
`instrukt events raise`. The project's subscribed coordinator answers them, and
the end of an attention episode wakes it once so it can rest
(`project/instrukt/spec/feature/runner/fleet-attention`).

### Event platform

```mermaid
flowchart LR
  W[Signed domain-source request] --> I[One loopback ingress receiver]
  I --> C[Cluster endpoint: claim as message identity]
  P[Local source fact + SQLite event row] --> H[Retry publication with stable ID]
  H --> R[Endpoint stream selected by scope]
  C --> Q[Independent durable readers]
  R --> Q
  Q --> A[One procedure matcher per computer: its own facts, and external facts on the reacting computer]
  X[Published index: declarations and reach] --> A
  A --> D[SQLite keyed activation acceptance]
  D --> T[A3 runtime handoff: bounded queued input]
```

Ingress addresses `/hooks/inbound/project/<slug>/<domain>` and
`/hooks/inbound/company/<name>/<domain>`. The declaring home's
`webhooks.<domain>` declaration selects secret references, verification
(native, GitHub or generic HMAC-SHA256) and exactly one event-name source:
native `{name, payload}`, `name_from`, fixed `name` or GitHub normalization.
The event type is `<domain>.<name>` and its subject identifies that domain and
home; `inbound_verify` retains protocol provenance. Undeclared domains have
no endpoint. Person intake remains unavailable.

Local commit and stream acceptance are separate. Existing event rows supply a
retryable publication handover; ingress accepts only after cluster append or a
recognized source-scoped duplicate. NATS JetStream owns delivery bookkeeping:
reader positions, bounded replay, attempts, seven-day duplicate dropping and the
dead-letter streams. SQLite retains the event log and keyed activations.
Activations are accepted before the acknowledgement; neither is a
business-effect completion. Ordered retries park persistently failing events
with evidence in the dead-letter stream, announced as a recorded fact,
independently of other consumers.

Subscription validation belongs to docs, registration/index replacement to
publication, selection and acceptance to runner. A computer's own events
activate only where they are emitted; external facts activate only on the
reacting computer, the ingress unless `ingress.reactions` names another, and
unavailable homes fail there.
Runtime delivery retains procedure-first briefing, untrusted event provenance and
session-fixed timing through A3's bounded batch log.

Company inbound messages share the same local NATS JetStream infrastructure on
a structurally separate stream (`INSTRUKT_CONVERSATIONS`, subject
`instrukt.local.conversations`) without entering `INSTRUKT_LOCAL`,
`INSTRUKT_EVENTS`, or the SQLite `events` table:

```mermaid
flowchart LR
  S[Slack Socket Mode / reconnect watermark scan] --> P["Thin connector host: publish with deterministic Nats-Msg-Id"]
  P --> CS["Local JetStream: INSTRUKT_CONVERSATIONS (7d dedupe)"]
  CS --> KC["Runner keyed consumer: company-conversations (max_ack_pending > 1)"]
  KC --> AD[Admit sender + in-memory refusal dedupe]
  AD --> CT[Fresh context capture + conversation_turns correlation]
  CT --> RT[RuntimeAdapter start/send + read_state with AckKind::Progress]
  RT -->|failed turn| NAK["AckKind::Nak(backoff), release key slot"]
  RT -->|exhausted| DLQ["Best-effort error reply + INSTRUKT_LOCAL_DLQ + anomaly"]
```

Independent conversation bindings run concurrently across keys while active
work for one binding key is serialized in memory using `AckKind::Progress`
heartbeats (never consuming `max_deliver` via busy-key `Nak`). A failed turn
returns `AckKind::Nak(Some(delay))` and releases its key slot so newer ready
messages for that binding proceed ahead of the deferred retry
(`project/instrukt/spec/feature/runner/event-consumers`,
`project/instrukt/spec/feature/company/conversations`). In per-company Linux
guest isolation (`project/instrukt/design/architecture/company-hosting`), each
company guest runs its own `instrukt-runner` and local NATS server.

### Review gate

On a project that opts in, every commit GitHub checks before the canonical
branch advances carries the reviewer bot's review status, obtained without
anyone asking: an eligible pull request's current head and the integrator's
candidate.

Whether a commit owes independent review is its author's decision, made when
committing and kept as review evidence (`general/policy/commits`); instrukt
asks for a review on its own initiative only where no author of ours can
decide (`project/instrukt/spec/feature/workflow/integration-gate`, Review
coverage of a candidate).
The picture below shows who decides and what follows at each stage, by kind of
author. A trusted author is a session of ours, which decides for its own
commits (todo, one-off worktree), or a trusted account or configured App bot
with no session of ours behind its pull request, for which instrukt decides; an
outside author's work is not reviewed.

| Author kind | Who decides review | The review | A revised head | Where the verdict reaches | The human gate |
| --- | --- | --- | --- | --- | --- |
| Todo (a session of ours in a todo's lifecycle) | The lifecycle: every delivery is build-reviewed, and each commit carries its author's choice from the commit (`project/instrukt/spec/feature/repository/attributed-commit`) | Build review of the finalized head (`project/instrukt/spec/feature/workflow/delivery-cycle`), plus co-review and pre-delivery revision on the todo's pull request (`project/instrukt/spec/feature/work/review-conversation`) | The lifecycle's fix and re-review loop (`sdlc/procedure/lifecycle/fix-review-findings`); a revised `changes_requested` clears finalize readiness and returns work to `todo-orchestrator` | The todo's record, reflected on its pull request (`project/instrukt/spec/feature/work/github-record`); the finalized head's approval covers it in the candidate unless held by revision or owner gate | Workflow's approval gates, plus the pull-request owner gate when an owner is involved or `review.owner_approval` is on |
| One-off worktree (a session of ours outside a todo) | Its author, per commit, when committing: it delegates an independent `commit-reviewer` child sub-thread for a head that contains the commit, or records the exemption with its basis (`general/procedure/repository-authoring`) | A natively delegated `commit-reviewer` child sub-thread with shared workspace isolation running `sdlc/procedure/lifecycle/work/review-commits` | The authoring session continues the same child reviewer with coordinates only (falling back to a fresh `commit-reviewer` child on re-review only if the prior child is unavailable) | Work's head verdict in `state/instrukt.db` (`project/instrukt/spec/feature/work/github-apps`) and native runtime completion delivery to the delegating session | None of its own (outside a pull request) |
| Trusted pull request no session of ours authored | instrukt: the runner asks for every eligible head (`project/instrukt/spec/feature/runner/pull-request-review`) | A standing reviewer answering `runner.review_needed`, plus co-review and pre-delivery revision (`project/instrukt/spec/feature/work/review-conversation`) | A new push is a new head, reviewed in its own right; co-review can revise the current head's verdict until it reaches the canonical branch | The reviewer bot's pull-request review and commit status (`project/instrukt/spec/feature/work/github-apps`; `pending` status while owner-gated without owner approval) | Branch protection requiring the review status, plus the pull-request owner gate when an owner is involved or `review.owner_approval` is on |
| Outside pull request | Nobody: it is not reviewed (`project/instrukt/spec/feature/runner/pull-request-review`, Which heads are reviewed) | None | None | None | None |
| Integration gate (the candidate) | The record: each commit the candidate adds is checked against revised-change-request and pull-request owner-gate holds first, then covered by evidence or returned to its author; instrukt decides only for uncovered commits no author of ours can decide (`project/instrukt/spec/feature/workflow/integration-gate`) | A review of the exact candidate, asked only when no commit is gate-held and no uncovered commit has an author of ours who can decide | A changed candidate is a new commit, derived afresh; a post-green revision or owner-gate hold withdraws an already-published derived approval and notifies the integrator | The derived approval, or the candidate's own verdict, as its review status (`project/instrukt/spec/feature/work/github-apps`), replaced by `failure` or `pending` when gate-held | Branch protection's required checks and review status |

Five contexts take part in the gate and each keeps its own decision; the
review itself belongs to the procedure that answers the request.

| Context | Decides | Contract |
| --- | --- | --- |
| repository | The routing choice the commit command takes from the author, and handing a no-review choice to work as the commit's exemption | `project/instrukt/spec/feature/repository/attributed-commit` |
| runner | Which pull-request heads are owed a review; one `runner.review_needed` per owed commit (with NATS JetStream retry/DLQ); whether the runtime holds a named session (including released todo reviewer bindings); routing coordinates-only co-review wakes (`runner.review_input_received` / `runner.review_successor_needed`); running local candidate gate-hold checks regardless of `review.automatic`; asking a held candidate's authors and telling the integrator | `project/instrukt/spec/feature/runner/pull-request-review` |
| work | Review evidence, authoritative forge-agnostic co-review state (`review_gates`, `review_owner_approvals`, `review_pull_heads`) and `review_input_cursors`, live co-review reading/replying/owner-approval recording with reviewer-App role and independence admission, revision admission, publication (including idempotent `pending` owner-gate status and gate-held derived-approval withdrawal), transfer, protected reviewer sessions, and aligned App readiness (`ReviewObserve`/`ReviewPublish`/`ReviewReply`/`ReviewRead`) | `project/instrukt/spec/feature/work/github-apps`, `project/instrukt/spec/feature/work/review-conversation` |
| workflow | Whether a candidate is held by a revised change request or pull-request owner gate (via local PR ancestry on every project regardless of `review.automatic`), whether its remaining content is covered commit by commit, `--finalize-ready` owner-gate refusal, `waiting_for_human_approval` for owner-gated todos awaiting owner approval, and what follows an uncovered commit | `project/instrukt/spec/feature/workflow/integration-gate`, `project/instrukt/spec/feature/workflow/delivery-cycle` |
| configuration | Per-project `review.automatic` opt-in (with its prerequisites) and forge-agnostic `review.owner_approval` | `project/instrukt/spec/feature/configuration/layered-configuration` |

```mermaid
sequenceDiagram
  participant A as author (agent)
  participant G as GitHub
  participant R as runner (tick)
  participant V as reviewer (agent)
  participant W as work
  participant F as workflow
  participant I as integrator (agent)
  A->>W: instrukt repo commit with a no-review choice: the commit's exemption, with its basis
  R->>G: open pull requests and heads (conditional requests)
  R->>W: does this head carry a verdict?
  W->>G: for a head with no evidence here, the reviewer bot's status on it, the review that status links and its latest review on each pull request observed at that head
  R-->>V: runner.review_needed for an owed commit with no live request (head, pinned base, request number)
  V->>W: instrukt review show (head), then instrukt review record (head, base, verdict, report)
  W->>R: this commit's requests with their standing and pinned base
  R->>W: publish what is outstanding to the pull requests observed at each head
  W->>G: a review on each such pull request and the review status on the commit, linking one of those reviews, as the reviewer bot, until the newest of each shows the current verdict
  R->>F: active candidate: is its content covered?
  F->>W: current evidence of each commit the candidate adds
  F->>R: for each uncovered commit's named session: does the runtime hold it?
  alt every commit covered
    R->>W: record the derived approval
    W->>G: review status on the candidate commit, by a tick that found it covered
  else a commit is not covered: the candidate is held
    R-->>I: once per candidate: runner.candidate_held (commits and whose decisions)
    alt an uncovered commit has an author of ours who can decide
      R-->>A: once per commit and session: decide — ask for review, or record why none is owed
      A->>W: instrukt review exempt, or a review of a head that contains the commit
    else no uncovered commit has an author of ours who can decide
      R-->>V: runner.review_needed for the exact candidate
    end
  end
  R-->>I: runner.ci_completed once the candidate's result is complete
```

A review is one judgment of one commit from the pinned base its request
carries, which the runner selects
(`project/instrukt/spec/feature/runner/pull-request-review`).
A verdict covers the canonical branch only when that base lies on it, and
earns candidate coverage only then. Requests are counted per commit: one is live
at a time, and a request delivery selected for handover keeps the commit until
its outcome is known, whichever pull requests point at it meanwhile. The
outcome is delivered to every eligible pull request at that commit. The runner
reads GitHub and decides what is owed; it decides nothing about a verdict.
Work admits the first verdict for a commit; only the settling session revises
it, consulting no runtime conversation or live turn input. A candidate's result
follows work's current verdict of it before the status does: needs work is a
failed result from its admission. A derived approval is derived again until
GitHub shows it as the status, and is withdrawn when a commit is no longer
covered (`project/instrukt/spec/feature/workflow/integration-gate`).

instrukt owns the review state and GitHub reflects and enforces it. Evidence
is recorded locally before anything is published, and GitHub receives two
publications and no evidence: the review status and the pull-request reviews.
Each follows the commit's current verdict by what the reviewer bot published
last, so a revision replaces what an earlier version left there, also when it
returns to an earlier outcome, and a publication is retried from the evidence
without another review (`sdlc/policy/state-storage`). The status links the
review that carries the same verdict, so the review of a commit is found from
the commit itself.

Authoritative local review state lives inside `state/instrukt.db` under
`state/writer.lock` in short WAL transactions (`review_settlements`,
`review_versions`, `review_exemptions`, and `review_derived_approvals`), with
conditional GitHub ETag validators kept in `request_validators`
(`project/instrukt/spec/feature/work/state-database`,
`project/instrukt/spec/feature/work/github-apps`). No satellite review SQLite
databases or `.lock` files exist.

One computer serves a project's automatic review: the one the project is
admitted on. It alone observes and publishes directly through `octocrab` using
conditional requests (`If-None-Match`) backed by `request_validators`, writing
PR reviews and commit statuses directly without a local pre-effect publication
mirror (`sdlc/policy/state-storage`). Serving moves to another computer with
the evidence that stands in `state/instrukt.db`, through `instrukt review
export` and `instrukt review import`. A computer that serves without an import
recognises, among the verdicts the reviewer bot published for a head, the one
decided last from conditional GitHub reads and brings lagging destinations up
to it. Observation rides the tick's existing conditional GitHub pass, automatic
review requests and held-candidate notices travel through the runner's NATS
JetStream event spine (`runner.review_needed`, `runner.review_decision_needed`,
`runner.candidate_held`), and the gate adds no separate store, webhook, queue or
process.

A held candidate adds no store or attempt table either: each uncovered commit's
authoring session receives `runner.review_decision_needed` (deduplicated once
per project, commit and session through the event log and NATS JetStream), and
the integrator receives `runner.candidate_held` once per candidate
(`project/instrukt/spec/feature/runner/pull-request-review`, Asking a held
candidate's authors).

Pull-request co-review, owner gates and pre-delivery verdict revision compose
over these same homes (`project/instrukt/design/architecture/homes`,
`project/instrukt/spec/feature/work/review-conversation`): forge-agnostic
co-review state (`review_gates`, `review_owner_approvals`, `review_pull_heads`,
`review_input_cursors`) lives in `state/instrukt.db` decoupled from `todos.id`
and `reflections`; co-review inputs wake the live reviewer via coordinates-only
`runner.review_input_received` (`review-delivery`) or a keyed `review-commits`
successor via `runner.review_successor_needed` (which reads prior transcripts
through `@config: runtime.read_thread` without vendor-specific transcript code);
reviewers read admitted input via `instrukt review read`, reply in-thread as
the reviewer bot via `instrukt review reply`, and record verbal or carried
owner approvals via `instrukt review owner-approve` (never using user-credential
runtime PR tools for bot writes or untrusted-text screening).

### Home backup and restore

```mermaid
flowchart LR
  C[configuration: global backup + current company documents] --> R[runner: instrukt backup run under backup.lock]
  R --> S["instrukt-core::state_db online backup + quick_check"]
  S --> P["stream tar -> zstd -> age X25519 -> 0700 staging"]
  P --> U["S3 client (plain framing): PutObject/Multipart -> _staging/<key>"]
  U --> V["HEAD exact size -> CopyObject / UploadPartCopy -> <key> + _validated/<key>"]
  V --> K[prune this machine-id + clean stale _staging/multiparts]
  K --> B["atomic state/backup-state.json (0600)"]
  B -. lock-free HomeBackupStanding .-> ST["publication: instrukt status"]
  B -. runner.lock wake check .-> AN["runner: backup-staleness-notified.json + runner.notify"]
```

Home backup composes four bounded contexts without crossing write-isolation
units (`project/instrukt/spec/domain/context-map`). Configuration supplies
admitted global `backup` settings (withholding only home backup when
invalid); workspace supplies the
durable `~/.instrukt/workspaces/` tree and `state/workspace.lock`
(`project/instrukt/spec/domain/workspace`); runner executes one-shot CLI
backup, listing, and guarded restore directly against provider-neutral
S3-compatible object storage (outside `instrukt-outside`), records local
bookkeeping in `state/backup-state.json` under `state/backup.lock`, tracks
wake-time staleness notifications in `state/backup-staleness-notified.json`
under `state/runner.lock`, and converges the owned daily OS timer via
unfiltered `instrukt install`; publication renders runner's local-only,
lock-free `HomeBackupStanding` answer verbatim in `instrukt status` without
reading runner's files or contacting remote storage.
## Failure modes

- **The program panics:** the terminal shows only `instrukt stopped
  unexpectedly; the details are in <log path>`; the panic's message and
  location go to that log, and the exit status is 101. A panic before the
  command's log is open names the log folder and records nothing.

- **A hook did not fire** (a reset): the next `sync` from any trigger catches
  up, because every sync converges on main; `docs get` warns when
  publication is behind main, and `instrukt sync` republishes on demand.
- **Committed docs fail validation:** `sync` publishes nothing for that commit;
  the previous publication stays, and `instrukt hooks status` shows the
  refusal.
- **Two projects claim one domain, or `docs/system/`:** the second `sync` is
  refused and names the owner; the published tree is unchanged.
- **The selected runtime cannot be asked:** the `system` owner's `sync`
  writes no global agent file, publishes the rest and names the runtime and
  the cause; the next sync of that project writes them.
- **A hook manager regenerated a hook file** and dropped instrukt's section:
  `instrukt hooks status` reports it and prints the line to add to that tool.
- **Graph generation fails or is interrupted:** the previous complete graph
  stays; answers keep naming its SHA.
- **GitHub unreachable:** work continues against the local record; reflection
  resumes when GitHub is reachable.
- **Main turns red anyway:** the integrator reverts the culprit first and
  repairs it in its own todo.
- **`runner.runtime` names no compiled adapter:** runtime-dependent module
  enablement refuses and names it. Unset, it is the compiled adapter; code never
  detects one. A missing caller context makes
  `runtime.session_id` fail and omits a commit's `Session:` trailer.
- **Runtime identity or delivery is uncertain:** preserve the event and captured native launch request/IDs; recover through
  native fixed-key receipt replay. A failed
  observation or send never requests a replacement session.
- **Keyed conversation consumer or addressed turn fails:** the keyed
  `company-conversations` consumer extends `ack_wait` via `AckKind::Progress`
  while observing active turns, uses delayed JetStream negative
  acknowledgements (`AckKind::Nak(Some(delay))`) to schedule bounded failed-turn
  retries while releasing the binding key's active slot for newer ready
  messages, re-attaches via `conversation_turns` and `RuntimeAdapter::read_state`
  across runner restarts without duplicating an in-flight or settled turn, and
  upon retry exhaustion or confirmed idle-without-reply posts one best-effort
  standard member-facing error reply directly through the connector, records the
  real cause for `instrukt events status`, raises one per-message operator
  anomaly, and settles the message (parking onto host-local `INSTRUKT_LOCAL_DLQ`
  under the standard dead-letter contract when retries exhaust)
  (`project/instrukt/spec/domain/company`,
  `project/instrukt/spec/feature/company/conversations`,
  `project/instrukt/spec/feature/runner/event-consumers`,
  `project/instrukt/spec/feature/runner/anomaly-notification`).
- **A checkout has no runtime project of its own:** launch adds one at exactly
  that checkout and starts there; it never runs in a project rooted at an
  ancestor, such as the person's home folder, where it would read that folder's
  agent instructions. A runtime that cannot be reached or refuses the addition
  leaves the work pending with the checkout named, retried on later passes.
  `instrukt install` creates the runtime project of every demanded execution
  root ahead of work. An instrukt-owned bound thread whose project is rooted
  elsewhere is sent nothing: once idle it is rolled over to a new generation in
  the checkout's own project and left as history; while busy it is left alone
  and reported
  (`project/instrukt/spec/feature/runner/session-continuity`).
- **A deleted orchestrator left its todo branch checked out:** native keyed launch
  attaches the verified retained worktree to the new object generation. A
  settled retained orchestrator wakes in its existing shared workspace.
- **Document validation runs in an isolated or unprovisioned home with `modules.todos` on:**
  an isolated temporary `INSTRUKT_HOME` or CI runner holds neither a work state
  database nor `github.project_app`, so live todo-slug existence lookup cannot
  resolve pending markers and fails explicitly with the GitHub App repair door
  while leaving the home unwritten. Service-free checks and CI run
  `instrukt docs validate --no-todo-lookup` to omit the live existence lookup
  while keeping slug-form, pending-marker, workflow-role and all other
  structural checks (`project/instrukt/spec/feature/docs/snippet-validation`).
- **Concurrent reflection is slow or busy:** `state/reflection.lock` serializes
  the runner's GitHub reflection without holding `state/writer.lock`; todo
  commands never touch GitHub or acquire that lock, so local state-database
  reads and writes proceed immediately and return with reflection pending for
  the next runner tick. The runner tick's reflection pass waits for the lock
  for a bounded time and reflects what is pending, and a tick whose wait runs
  out leaves it to the next tick
  (`project/instrukt/spec/feature/work/github-record`).
- **A reflection is interrupted after GitHub accepted a write:** the retry
  reconciles against what GitHub shows — the issue, an artifact version, the
  pull request, a review — before writing again, and nothing GitHub shows
  changes the record (`project/instrukt/spec/feature/work/github-record`).
- **GitHub refuses reflected content as invalid:** the refusal is kept with
  GitHub's validation detail and reported with the todo; the same content is
  not sent again, and the todo's other reflection and every other todo
  continue.
- **The work branch cannot be published:** an unreachable remote leaves the
  publication pending for the next flush; a remote branch that moved where
  the local one cannot fast-forward it is reported with the todo and never
  forced. The work continues either way.
- **The state database is lost:** the work record is lost with it. GitHub
  still shows the todos' issues, artifacts and pull requests to people, but
  no command rebuilds the record from them
  (`project/instrukt/spec/feature/work/state-database`).
- **A runtime provider's dynamic option descriptor or effort vocabulary diverges from instrukt's offline per-kind mapping:** offline configuration validation (`project/instrukt/spec/feature/configuration/agent-selection`) and pure adapter effort translation (`project/instrukt/spec/feature/runtime/t3`) do not query live provider option descriptors. When an ACP or SDK provider advertises a different option identifier or a wider effort set than the static per-kind mapping carries, native delegation receives an invalid-request option rejection or configuration rejects the effort value until the per-kind mapping is updated; provider-free T3 contract checks (`project/instrukt/spec/feature/runtime/t3-contract`) do not exercise live provider option descriptors.
- **A cold history commit becomes readable after an extraction notification:**
  history extraction reads again on its doubling retry schedule while
  `instrukt run` watches the source, and catches up on history search or
  explicit extraction (`project/instrukt/spec/feature/runner/history`); live
  company conversations never depend on native database change notifications
  and observe turn progress directly through `runtime`'s live `read_state`.

- **A reviewer's turn ends without a verdict for a head it was handed:** the
  head stays owed and carries no review status (where the status is required,
  it cannot merge); delivery retries and dead-letter parking belong to NATS
  JetStream and `instrukt events status`, with no per-commit re-emit schedule
  in the review pass (`project/instrukt/spec/feature/runner/pull-request-review`).
- **A review request is accepted by the runtime and never seen entering a
  turn:** the request ends as unconfirmed and the commit is asked for again.
  If the first handover enters after the commit was settled, its procedure
  reads the commit's evidence first and reviews nothing.
- **A request selected for handover belongs to a commit that stopped being
  owed:** it is handed over as selected and stays live; no other request is
  emitted for that commit until its outcome is known.
- **A commit stops being a head while its request is live and becomes one
  again, on the same or another pull request:** no second request is emitted;
  the live review is that commit's and its verdict reaches the pull requests
  then at that head.
- **A head is replaced before its request reaches a reviewer and later becomes
  current again:** it is asked for under a new request; the replaced request's
  record does not stand in its way.
- **GitHub is unavailable while a verdict waits for publication:** the
  evidence stays recorded with its publication outstanding and its cause; a
  later tick publishes it. The review is not repeated.
- **GitHub shows an earlier version of a commit's verdict, or lost its
  status:** the status and the reviews are written again from the current
  verdict; a reversed verdict replaces the earlier one, and a verdict that
  returns to an earlier outcome is written as a new review.
- **A pull request is closed before its review was written and reopened at the
  same head:** the review is owed again and written from the existing
  evidence.
- **A session records a verdict while a request of that commit is selected and
  no session holds it yet:** the verdict is refused; the review is that
  request's.
- **A needs-work version of a candidate's verdict is admitted while GitHub
  still shows the earlier approving status:** the candidate's result is a
  failure from that tick on, whatever the status shows, and the failure status
  follows when it is published.
- **A covering head's approval is replaced by needs work before the
  candidate's derived approval reached GitHub:** the derivation that precedes
  publication finds the commit uncovered, the derived approval is withdrawn
  and the exact candidate is reviewed. A derived approval reaches GitHub
  status first, so nothing of a withdrawn one was published.
- **A candidate adds a commit that is neither an approved head, reproducible
  nor exempted by its author:** it receives no derived approval; the exact
  candidate is reviewed, and promotion waits for that verdict.
- **A recovery candidate removes more than the red head's own promotion
  added:** it is not covered as a revert; the exact candidate is reviewed.
- **A verdict is recorded while its project's evidence is being exported:**
  the recording falls wholly before the snapshot or wholly after it; a later
  version of a handed-off verdict is refused on the exporting computer and
  names the export and its door.
- **An import brings another verdict of a commit than the one that stands
  here:** the import is refused whole and names the commit; nothing changes
  until the operator states which verdict stands, and the other one is kept
  as set aside.
- **An export file is imported again:** with the same statement it changes
  nothing further. A file whose content does not match the digest it declares
  is refused whole.
- **An export file is lost before it is imported:** its verdicts stay handed
  off on the computer that wrote it and stand nowhere. The computer that
  serves next recognises what was published of them and has every other owed
  head reviewed again.
- **An earlier file is imported on a computer that has since handed the
  commit's verdict on:** the file's version stands there again. Work keeps no
  account of where a verdict went; the two are met as two verdicts of one
  commit when a file of one computer reaches the other, and the operator
  states which stands.
- **A head with no evidence here already carries the reviewer bot's status,
  and another eligible pull request has it as its head:** the review that
  status links is read, also from a pull request that was closed unmerged, and
  written to that pull request too; no review is asked for. A status that no
  review accompanies is recognised as well: no review is asked for and none is
  written.
- **A publication stopped between a review and its status, and a computer
  without the evidence serves next:** the verdict decided last among those the
  reviewer bot published is recognised from the reviews on the observed pull
  requests as well as from the status, the status is brought up to it, and a
  verdict decided earlier is never written over a later one.
- **A computer without the evidence repeated an approval on a further pull
  request while the pull request carrying a later change request was a draft,
  and that pull request is ready again:** the repeated approval carries the
  moment of the approval it repeats, so the change request is the verdict
  decided last although GitHub received it earlier. The status and the other
  pull request are brought up to the change request with its findings, and the
  head is not reviewed again.
- **An import chose a change request over a verdict whose approval was
  recorded later and is on GitHub, the publication stopped between the review
  and the status, and a computer without the evidence serves next:** the
  import gave the chosen change request a moment later than the approval's, so
  the review on the pull request is the verdict decided last although its
  review was judged first. The status is brought up to it, the approval that
  was set aside is written nowhere again, and the head is not reviewed again.
- **A derived approval is withdrawn on a tick:** its withdrawal and the
  uncovered commit are recorded in `review_derived_approvals` in
  `state/instrukt.db` and preserved with the primary state database (covered by
  home backup). Until GitHub shows the approval's commit status, each candidate
  pass checks GitHub conditionally and re-derives coverage before publishing.
- **A computer is lost, or loses its home, without an export:** what it had
  not published is gone. The computer that serves next recognises what the
  reviewer bot published, has every other owed head reviewed again, and shows
  whatever approval GitHub last received.
- **A home backup fails consistency, headroom, symlink-confinement, or remote
  staged verification:** nothing is published to the computer's namespace,
  existing validated generations stay intact, best-effort remote staging and
  multipart abort cleanup runs, local staging is deleted,
  `state/backup-state.json` records the failure while preserving the last
  successful generation, and `instrukt backup run` invokes `runner.notify`
  directly. If a post-validation step (staging deletion, retention pruning, or
  orphan cleanup) fails after `_validated/<key>` is published,
  `state/backup-state.json` still advances `last_success_at` and
  `last_generation` while recording the failure, invoking `runner.notify`, and
  exiting non-zero. A failure writing `state/backup-state.json` never
  suppresses `runner.notify` and surfaces alongside the primary error.
- **Global `backup` configuration carries validation findings:** only home
  backup admission is withheld; backup commands refuse naming the finding and
  configuration door, `instrukt install --check` reports unmet demand without
  withdrawing an existing owned backup timer, and all other admitted modules
  and runner work continue unchanged.
- **A home restore fails before or during destination swap:** insufficient
  headroom on any written volume, decryption error, unsafe tar entry, failed
  SQLite integrity check, busy home lock, lock-path or destination symlink
  escape (including leaf symlinks), or declined/non-interactive confirmation
  leaves the destination untouched, releases acquired locks, removes staging,
  and refuses naming the cause and recovery door. During swap, pre-existing
  SQLite sidecars are moved into same-filesystem rollback staging after each
  main database's atomic rename succeeds rather than unlinked mid-swap, and
  deleted only once the entire swap commits; a mid-swap failure rolls back
  moved entries and matching sidecars from same-filesystem rollback staging
  and, if rollback fails, reports the partial state with the repeat-restore
  recovery door.
- **No home backup succeeds within runner's staleness threshold
  (`project/instrukt/spec/domain/runner`) while global `backup` is configured
  (whether admitted or withheld, and regardless of the latest attempt's
  outcome):** `instrukt status` and `instrukt events status` surface active
  staleness (alongside any active failure) from local bookkeeping on every
  host; hosts running `instrukt tick` or `instrukt run` record
  `state/backup-staleness-notified.json` under `state/runner.lock` before
  invoking `runner.notify` once per episode until a subsequent backup succeeds.
- **Backup bookkeeping or staleness mark is unreadable, unwritable, or carries
  a newer schema:** `instrukt status` and `instrukt events status` report
  unreadable `state/backup-state.json` with `(path, reason)` without hiding
  unrelated sections; `instrukt tick` and `instrukt run` log a warning without
  aborting unrelated runner work or fabricating staleness notifications, and
  skip `runner.notify` rather than looping when
  `state/backup-staleness-notified.json` cannot be read or written.

- **A workspace operation cannot complete:** its envelope and recovery-state
  failure contract belongs to `project/instrukt/spec/domain/workspace`;
  inspection and admission remain side-effect-free under
  `project/instrukt/spec/domain/configuration`. Runner consumes these contracts
  without interpreting workspace metadata.

- **The configured `llm.screening` endpoint is temporarily unavailable:** a
  capability-free call or `instrukt is-safe` waits and retries through the
  host-supplied outside gate without producing an `answered`, `safe` or
  `unsafe` outcome (unbounded callers wait until the endpoint answers;
  bounded-wait callers receive the gate's wait when their bound expires); the
  outside gate reports the wait once per episode to the command's log and, for
  foreground `instrukt is-safe`, standard error
  (`project/instrukt/spec/domain/screening`,
  `project/instrukt/design/architecture/outside-gate`). Non-temporary endpoint
  defects fail at once without retrying.
