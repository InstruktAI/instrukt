---
description: Enabled adopted projects and company homes determine the shared wake-up, local NATS server, ingress receiver and runner service infrastructure installed, checked and repaired on each computer.
visibility: internal
---
# Module Installation — Spec

## What it is

Enabling a module authorizes its configuration agent to install that module's
required infrastructure on the appropriate computer. `instrukt install`
converges the infrastructure demanded by all adopted projects' effective module
settings. Core adoption installs none. Configuration writes and publication
record desired settings; installation is a separate explicit act followed by
checks. The runtime-neutral configuration skill consumes these commands; its
remote routing and user interview are outside this contract.

## Canonical fields

### Demand across adopted projects and company homes

Publication's adopted-project identities and registered checkout paths supply
the project set. Evaluate project-over-global module settings for each. Whenever
`runner.runtime` is configured in the global layer (or the computer is a
dedicated receive-only ingress), event transport and standing procedure
activation are active across every adopted project (including `modules.todos:
false` repositories), every company home, and the checkout-free platform root
(`~/.instrukt/platform/`) without a separate `modules.events` toggle. On plain
non-runner CLI machines without `runner.runtime` configured (and not acting as a
receive-only ingress), a global default without an adopted enabled project
creates no infrastructure demand, except through a company home (where a
declared connector demands the runner service and an MCP server declared with
sign-in demands the cluster NATS endpoint and a set `ingress.url` on the
computer that holds that home) and through a global `backup` declaration, which
demands one owned daily home backup timer independently of adopted projects and
module switches (`project/instrukt/spec/feature/runner/home-backup`). The
ingress computer serves the sign-in return whenever `runner.runtime` is
configured or the computer is a receive-only ingress and `ingress.url` is set,
whichever homes it holds.
Writing installation reads the registered checkouts and retains their validated
project settings and resolved repository identities in this computer's own
installation state. Inspection reads the current repository and those retained
facts for other projects; it does not traverse other working checkouts. Missing
retained facts are findings with the `instrukt install` door. An unreadable or
invalid project's desired state is never proof that its shared resources are
unused; withdrawal waits for a complete demand read.

<!-- planned-change:upstream-feedback-loop -->
| Effective demand | Infrastructure and prerequisites |
| --- | --- |
| Core, without `runner.runtime` configured (and not a receive-only ingress), with global `modules.history: false` and no project with `modules.todos` enabled | No periodic wake-up, NATS server, Graphify, or receiver installation. Documentation/configuration remain usable without a runtime. |
| Global `backup` declared (`project/instrukt/spec/feature/runner/home-backup`) | One owned daily OS timer invoking `instrukt backup run` at the configured local time, with admitted global `backup` configuration (`project/instrukt/spec/feature/configuration/layered-configuration`). No minute wake-up, NATS server, receiver, or runtime solely for backup. |
| History on an operator computer, a configured `runner.runtime` (or receive-only ingress), or a company home's MCP server declared with sign-in | One owned local NATS server with its executable, configuration and key, its `nats` entry written by installation (Local NATS server below). No minute wake-up, receiver, or runtime solely for history or sign-in. |
| History enabled globally (default) | Shared wake-up unless ticks are off, serving bounded periodic history maintenance under `project/instrukt/spec/domain/runner`. On an operator computer, the local NATS server; optional merged search travels over the cluster NATS endpoint (Local NATS server below). In a company environment, history demands no NATS server, shared search connection or history responder. Local capture, requests, lookup and host-side company search require no NATS. Without `runner.runtime` configured, no event streams, event consumers or receiver solely for history. |
| A company home's declared connector | A selected capable runtime and the owned runner service that keeps the long-lived `instrukt run` running. No receiver solely for conversations; once `nats` is written, the runner service keeps the local NATS server (Local NATS server below). |
| Todos enabled in an adopted project (default; implicitly enables blueprint) | One shared minute wake-up unless `ticks: off`; release-pinned Graphify in the instrukt home via `uv tool install graphifyy==<pin>` (`uv` is an unmet prerequisite when installation is needed and `uv` is absent; non-blocking graceful fallback on plain CLI machines without `graphifyy`); selected capable runtime and existing GitHub repository/access/reflection prerequisites. No receiver solely for todos; on a runner-enabled host (`runner.runtime` configured), the local NATS server and event streams/readers converge alongside it. Repositories with `modules.todos: false` demand no `graphifyy`. |
| `runner.runtime` configured (or receive-only ingress), no sources | Shared wake-up unless `ticks: off`; the local NATS server (Local NATS server below) with its event streams and readers prepared before producers on both messaging endpoints; `Feature::StandingAgents` and runtime projects for adopted projects (including `modules.todos: false` repositories), company homes, and `~/.instrukt/platform/` when this computer activates standing procedures (excluding receive-only ingress computers). No receiver. |
| `runner.runtime` configured (or receive-only ingress) with nonempty valid `webhooks:` in a project or a company home | The events dependencies, plus receiver/socket service on the designated ingress computer only. Other computers, the reacting computer included, retain consumers without listeners. |
| A company home's MCP server declared with sign-in (`project/instrukt/spec/feature/runner/mcp-access`) | On the computer that holds the home: the cluster NATS endpoint reachable and `ingress.url` set. Without them it is an unmet finding naming the company and the server, with its door: set the missing settings, then `instrukt install`. No receiver on that computer solely for sign-in. |
| The ingress computer with `runner.runtime` configured (or receive-only ingress) and `ingress.url` set | The events dependencies and the receiver/socket service, which serves the sign-in return whether or not a source is declared. |
<!-- change:upstream-feedback-loop -->
| Effective demand | Infrastructure and prerequisites |
| --- | --- |
| Core, without `runner.runtime` configured (and not a receive-only ingress), with global `modules.history: false` and no project with `modules.todos` enabled | No periodic wake-up, NATS server, Graphify, or receiver installation. Documentation/configuration remain usable without a runtime. |
| Global `backup` declared (`project/instrukt/spec/feature/runner/home-backup`) | One owned daily OS timer invoking `instrukt backup run` at the configured local time, with admitted global `backup` configuration (`project/instrukt/spec/feature/configuration/layered-configuration`). No minute wake-up, NATS server, receiver, or runtime solely for backup. |
| History on an operator computer, a configured `runner.runtime` (or receive-only ingress), or a company home's MCP server declared with sign-in | One owned local NATS server with its executable, configuration and key, its `nats` entry written by installation (Local NATS server below). No minute wake-up, receiver, or runtime solely for history or sign-in. |
| History enabled globally (default) | Shared wake-up unless ticks are off, serving bounded periodic history maintenance under `project/instrukt/spec/domain/runner`. On an operator computer, the local NATS server; optional merged search travels over the cluster NATS endpoint (Local NATS server below). In a company environment, history demands no NATS server, shared search connection or history responder. Local capture, requests, lookup and host-side company search require no NATS. Without `runner.runtime` configured, no event streams, event consumers or receiver solely for history. |
| A company home's declared connector | A selected capable runtime and the owned runner service that keeps the long-lived `instrukt run` running. No receiver solely for conversations; once `nats` is written, the runner service keeps the local NATS server (Local NATS server below). |
| Todos enabled in an adopted project (default; implicitly enables blueprint) | One shared minute wake-up unless `ticks: off`; release-pinned Graphify in the instrukt home via `uv tool install graphifyy==<pin>` (`uv` is an unmet prerequisite when installation is needed and `uv` is absent; non-blocking graceful fallback on plain CLI machines without `graphifyy`); selected capable runtime and existing GitHub repository/access/reflection prerequisites. No receiver solely for todos; on a runner-enabled host (`runner.runtime` configured), the local NATS server and event streams/readers converge alongside it. Repositories with `modules.todos: false` demand no `graphifyy`. |
| `runner.runtime` configured (or receive-only ingress), no receiver demand | Shared wake-up unless `ticks: off`; the local NATS server (Local NATS server below) with its event streams and readers prepared before producers on both messaging endpoints; `Feature::StandingAgents` and runtime projects for adopted projects (including `modules.todos: false` repositories), company homes, and `~/.instrukt/platform/` when this computer activates standing procedures (excluding receive-only ingress computers). No receiver. |
| `runner.runtime` configured (or receive-only ingress) with nonempty valid `webhooks:` in a project or a company home | The events dependencies, plus receiver/socket service on the designated ingress computer only. Other computers, the reacting computer included, retain consumers without listeners. |
| A company home's MCP server declared with sign-in (`project/instrukt/spec/feature/runner/mcp-access`) | On the computer that holds the home: the cluster NATS endpoint reachable and `ingress.url` set. Without them it is an unmet finding naming the company and the server, with its door: set the missing settings, then `instrukt install`. No receiver on that computer solely for sign-in. |
| The ingress computer with `runner.runtime` configured (or receive-only ingress) and `ingress.url` set | The events dependencies and the receiver/socket service, which serves the sign-in return whether or not a source is declared. |
| Feedback receiver enabled on ingress | Events dependencies, the shared loopback receiver even without sources or sign-in, and the bounded cluster stream and durable reader described under Ingress receiver and coverage. |
| Feedback curation enabled on the distinct reacting computer | Shared wake-up and cluster reader, with the screening, runtime and notification prerequisites of `project/instrukt/spec/feature/configuration/layered-configuration`. No receiver for curation. |
<!-- /planned-change:upstream-feedback-loop -->

A brand-new local database is created on commands that need it under its own
contract; an existing older one is upgraded only at the upgrade boundary
(below). History readers do not perform owner maintenance
(`project/instrukt/spec/feature/runner/history`).
Commands on a non-runner CLI machine without `runner.runtime` configured may
still record local event rows in `state/instrukt.db` without creating a NATS
dependency or event activation. Blueprint's hook behavior adds no
wake-up/NATS/receiver demand.

Empty `webhooks: {}` creates no endpoint or receiver demand, and `webhooks:` on
a non-runner CLI machine without `runner.runtime` (and not acting as a
receive-only ingress) creates no NATS or receiver demand.
`runner.autostart.enabled: false` leaves the enabled module's demand intact:
deliberate todo pickup still has reflection and timing responsibilities.

### Upgrading a home an earlier release left behind

`instrukt install` is the upgrade boundary of an existing home, and
`instrukt backup restore` into the live home is the same boundary for what it
restored. Every other command refuses older owned state and directs to
`instrukt install`, except the diagnostic reads those owners name, which read
older configuration converted in memory and report an older store with the
`instrukt install` door (`project/instrukt/spec/feature/work/state-database`,
`project/instrukt/spec/feature/configuration/owned-files`).

- **Inspection.** `instrukt install --check` reports each SQLite store the
  home owns, each machine-owned configuration document and each workspace
  envelope, live or retained after removal, that is older than this build as
  an unmet finding naming `instrukt install`, and exits nonzero while any is
  pending. It reads schema versions without copying a store and writes
  nothing.
- **Backup first.** When anything is pending, the boundary first writes an
  owner-only backup of the home as found: the state database and every store
  about to migrate, each a verified SQLite copy, the machine-owned
  configuration documents, and the workspace envelopes about to convert. When
  upgrading `state/instrukt.db` from before schema 56, or when any earlier
  `<home>/backups/pre-migrate-*/state/instrukt.db` copy holds plaintext stored
  credentials, the upgrade boundary replaces plaintext stored credentials
  (`mcp_logins.{access_token,refresh_token}`, `mcp_registrations.client_secret`,
  and `mcp_sign_ins.code_verifier`) in the new pre-migration backup copy and in
  every such earlier copy in place with their `INSTRUKT_STATE_KEY`-encrypted
  values (`project/instrukt/spec/feature/work/state-database`), preserving each
  copy's schema version and all non-credential records, followed by `VACUUM`
  and `quick_check` with mode `0600` on each modified copy so zero plaintext
  credentials remain on disk. A backup copy restored onto a schema-56 or newer
  binary keeps its encrypted credentials intact across upgrade; restored onto a
  pre-schema-56 binary, all non-credential records remain intact while
  encrypted tokens cannot be used and those people sign in again.
  `instrukt install --check` reports any earlier
  `backups/pre-migrate-*/state/instrukt.db` holding plaintext credentials as a
  pending upgrade finding without modifying disk (refusing symlinks). Each
  context that owns a store or a document declares it, and the boundary backs
  up and migrates what those declarations name. If the backup cannot be
  written or verified, nothing migrates and the boundary reports why.
- **Migration.** Each store then migrates under its own lock, configuration
  converts the machine-owned documents
  (`project/instrukt/spec/domain/configuration`), and workspace converts its
  older envelopes, live and retained, under its own lock
  (`project/instrukt/spec/domain/workspace`). The notices name the backup
  and each completed migration. A migration that fails reports the backup's
  location and the migrations that completed before it.
- **Restart.** Only once every migration has completed is a registered owned
  runner service restarted onto the migrated home, whichever module the
  install names.
- **Caller.** The boundary admits or refuses its caller as on a current home
  (`project/instrukt/spec/feature/configuration/roles-and-capabilities`),
  before anything is backed up or migrated.
- **Recovery copies.** The upgrade boundary owns this home's private
  `backups/pre-migrate-<time>/` directories, including numbered copies made
  in the same second. Each is the authoritative local record of the stores,
  machine configuration and workspace envelopes it saved. Retirement loses
  that exact earlier state without changing the live home. Home backup
  excludes these directories
  (`project/instrukt/spec/feature/runner/home-backup`). An operator who needs
  a particular copy beyond the next upgrade keeps it separately.
- **Retirement.** A writing install keeps the new recovery copy and retires
  superseded copies only once migration and convergence succeed without
  findings and inspection confirms the upgraded stores and configuration
  are current and readable. During automatic update this also requires
  recorded healthy post-install assessment, including across a service
  restart (`project/instrukt/spec/feature/runner/self-update`). Copies whose
  credentials the upgrade repairs stay available through that upgrade.
  Inspection alone, live restore, repair without a new snapshot and failed
  upgrades retire nothing.
- **Safe removal.** Only unambiguously older, installer-owned snapshot
  directories qualify. Other files, lookalike names and links are never
  removal targets. If the inventory, the new copy or the upgrade outcome
  cannot be established, all copies stay. The boundary withdraws each
  retired directory in one rename before reclaiming its contents. A cleanup
  failure is reported separately from the healthy upgrade and can leave
  extra copies or detached contents on disk.

Runner declares `state/history.db` alongside `state/instrukt.db` to this
upgrade boundary for lock-free `instrukt install --check` inspection,
backup-first schema migration and behind-schema refusal
(`project/instrukt/spec/domain/runner`). When upgrading a home left by an
earlier release that holds retired `state/thread-retention.db`,
`state/history-requests.db`, per-company `.instrukt/knowledge-proposals.db`, or
their sidecars and lock files, `instrukt install --check` reports them as
pending upgrades naming `instrukt install` without modifying disk, and
`instrukt install` (and live `instrukt backup restore`) backs up each existing
SQLite database first, migrates any pending per-company proposal rows into
lock-free `<company>/.instrukt/proposals/<commit_sha>.json` files, and removes
the retired database, sidecar and lock files after refusing symlinks.

Work declares its activity store `state/activity.db` to this upgrade boundary
in the same way: `instrukt install --check` reports an older or newer store
without changing it, and `instrukt install` and live `instrukt backup restore`
back it up with the other stores before migrating it under its own lock,
`state/activity.lock` (`project/instrukt/spec/domain/work`, Activity store).
A home without the
store has nothing to migrate.

- **Retired company satellite files.** Legacy `state/company-replies.db` and
  `state/connector-read-back.sqlite` (along with any `-wal`, `-shm`, or
  `-journal` sidecars) and `state/company-replies.lock` files left by an earlier
  release are ignored at runtime and report no pending finding under
  `instrukt install --check`. During `instrukt install` and live-home
  `instrukt backup restore`, the upgrade boundary removes any regular files at
  those retired paths (refusing symlinks without following them) once any
  pending backup and migrations have completed.

The upgrade boundary also detects legacy satellite review stores left by an
earlier release (`state/review.db`, `state/review-publication.db`,
`state/review-observation.db`, `state/requested-review.db`, and their `.lock`
files): `instrukt install --check` reports them as pending migration findings,
and `instrukt install` (or `instrukt backup restore`) backs them up into
`<home>/backups/pre-migrate-<time>/`, migrates `state/instrukt.db` to its
current schema, imports authoritative verdicts, exemptions, and derived
approvals (including withdrawals) from `state/review.db` and
`state/review-publication.db` into `state/instrukt.db` in one atomic
transaction, and deletes the four retired database files, sidecars, and `.lock`
files.

### Runtime projects of execution roots

A session starts in its execution root only where the selected runtime holds a
project rooted exactly at that root
(`project/instrukt/spec/feature/runtime/adapter`, `execution_root`).
Every execution root whose sessions start on this computer demands one, under
one rule whatever the root is:

| Sessions start in | Dependency set holding the runtime project |
| --- | --- |
| A company home with a declared connector | `conversations` |
| A company home where this computer activates standing procedures: `runner.runtime` configured, and not a computer that only receives | `events` |
| An adopted project's registered checkout with todos effective | `todos` |
| An adopted project's registered checkout on a runner-enabled host (`runner.runtime` configured), where this computer activates standing procedures | `events` |
| The machine-local platform execution root (`~/.instrukt/platform/`) where `runner.runtime` is configured and this computer activates standing procedures (not a computer that only receives) | `events` |

- `instrukt install` reuses each demanded root's runtime project and creates a
  missing one, once per canonical root however many rows demand it.
  `install --check` reports a missing one as unmet, naming the root and the
  door `instrukt install`, and creates nothing. An unreachable runtime leaves
  the resource unmet with its cause, and the next `install` completes it.
- A runtime project is never withdrawn, whatever the demand: the sessions it
  holds stay with it.
- Unfiltered installation and its check cover every row; a module filter
  converges or checks only the rows of its module.
- Installing ahead is not a precondition for work: a launch that finds its root
  without a runtime project adds it itself
  (`project/instrukt/spec/feature/runtime/adapter`).

### Installation and inspection commands

<!-- planned-change:upstream-feedback-loop -->
| Command | Result |
| --- | --- |
| `instrukt config init [--global]` | Initialize the addressed configuration without installing infrastructure. |
| `instrukt config get [<path>] [--global] [--json]` and `instrukt config get --revision [--global]` | Read settings and revision with credentials redacted or references preserved. |
| `instrukt config patch --revision <rev> [--global] --from-file <file>` | Validate and atomically record desired configuration; standard input and `--yaml` retain their existing alternatives. Installs nothing. |
| `instrukt config validate [--global]` | Validate layer, effective module/runtime prerequisites and source references; names findings without exposing secret values. |
| `instrukt install [--module todos\|events\|history\|conversations]` | Upgrade a home an earlier release left behind (above), read machine-wide demand, install/reuse/repair its resources and withdraw unneeded instrukt-owned units; report per-resource results, migration notices and remaining findings. `--module todos` converges todos work, wake-up, and blueprint's pinned `graphifyy`; `--module events` narrows convergence to the event infrastructure dependency set (NATS streams/readers, receiver, event runtime projects, wake-up). |
| `instrukt install --check [--module todos\|events\|history\|conversations]` | Read-only comparison of desired and actual infrastructure, pending upgrades, capabilities, ownership and retained-reader readiness; nonzero for unmet demand, a pending upgrade or unsafe drift. Older configuration is inspected in memory. Creates no file, including logs, SQLite sidecars, locks or defaults; takes no lock and mutates no package, service, configuration, reader position or data. |
| `instrukt ticks status` | Show registration mode, last wake and stale/missing wake findings. |
| `instrukt events status` | Show this computer's machine ID and its `ingress.computer` and `ingress.reactions` as it reads them, enabled projects, each messaging endpoint's reachability, per-consumer stream positions/lag/pending and dead-letter counts, activation/delivery failures, set-aside inputs (including undeliverable session-addressed review events), receiver placement/health, the runner service's state, the last skipped wake with its time and cause until a wake that is not skipped, `github_sweep_only_projects` naming any GitHub-backed project relying solely on `runner.sweep`, and each connector's connection; masks credentials. |
| `instrukt events dead-letters` | Inspect each dead-letter stream's records: dead-letter identity, original transport coordinate and failure facts. |
| `instrukt webhooks serve` | Internal receiver entry point for owned service definitions; refuse before binding on non-ingress, or with neither a valid declared source nor `ingress.url` set on a runner-enabled or receive-only ingress computer. |
<!-- change:upstream-feedback-loop -->
| Command | Result |
| --- | --- |
| `instrukt config init [--global]` | Initialize the addressed configuration without installing infrastructure. |
| `instrukt config get [<path>] [--global] [--json]` and `instrukt config get --revision [--global]` | Read settings and revision with credentials redacted or references preserved. |
| `instrukt config patch --revision <rev> [--global] --from-file <file>` | Validate and atomically record desired configuration; standard input and `--yaml` retain their existing alternatives. Installs nothing. |
| `instrukt config validate [--global]` | Validate layer, effective module/runtime prerequisites and source references; names findings without exposing secret values. |
| `instrukt install [--module todos\|events\|history\|conversations]` | Upgrade a home an earlier release left behind (above), read machine-wide demand, install/reuse/repair its resources and withdraw unneeded instrukt-owned units; report per-resource results, migration notices and remaining findings. `--module todos` converges todos work, wake-up, and blueprint's pinned `graphifyy`; `--module events` narrows convergence to the event infrastructure dependency set (NATS streams/readers, receiver, event runtime projects, wake-up). |
| `instrukt install --check [--module todos\|events\|history\|conversations]` | Read-only comparison of desired and actual infrastructure, pending upgrades, capabilities, ownership and retained-reader readiness; nonzero for unmet demand, a pending upgrade or unsafe drift. Older configuration is inspected in memory. Creates no file, including logs, SQLite sidecars, locks or defaults; takes no lock and mutates no package, service, configuration, reader position or data. |
| `instrukt ticks status` | Show registration mode, last wake and stale/missing wake findings. |
| `instrukt events status` | Show this computer's machine ID and its `ingress.computer` and `ingress.reactions` as it reads them, enabled projects, each messaging endpoint's reachability, per-consumer stream positions/lag/pending and dead-letter counts, activation/delivery failures, set-aside inputs (including undeliverable session-addressed review events), receiver placement/health, the runner service's state, the last skipped wake with its time and cause until a wake that is not skipped, `github_sweep_only_projects` naming any GitHub-backed project relying solely on `runner.sweep`, and each connector's connection; masks credentials. |
| `instrukt events dead-letters` | Inspect each dead-letter stream's records: dead-letter identity, original transport coordinate and failure facts. |
| `instrukt webhooks serve` | Internal receiver entry point for owned service definitions; refuse before binding on non-ingress, or on a computer without receiver demand (Ingress receiver and coverage). |
<!-- /planned-change:upstream-feedback-loop -->

In both output formats of `instrukt events status`, `disk_headroom`
identifies the latest local stall by occurrence, even after recovery.
For a matching alert it resolves the volume and ranked references against
this computer's home and registered checkouts, including the current
repository. A changed, missing, ambiguous or unreadable match remains
unresolved. Only local registrations and home information supply paths
(`system/policy/information-boundaries`). This read needs no running
service or transport, remains available on configuration failure and
reports its own errors separately. It performs no sizing or reclamation
(`project/instrukt/spec/domain/runner`).

The optional module filter limits which dependency set is converged or checked;
it never overrides disabled configuration, ingress placement or other projects'
demand. Home backup is not a project module switch: unfiltered `install` and
`install --check` converge, check, and withdraw the owned daily home backup
timer alongside all modules, while `--module <name>` converges or checks only
that module's dependency set and leaves the backup timer untouched. Full demand
is always read before withdrawing a shared resource. Without a filter, obsolete
owned resources are included even when all modules are off. `install` and
`install --check` remain available with modules off. Event inspection can report
retained infrastructure/failures after disable and creates no event workload.
Commands' `-h` describes these boundaries and the repair door.

The configuration agent records enablement with revision-checked configuration
commands, calls `instrukt install`, then `instrukt install --check` and relevant
`ticks status`/`events status`. Repair uses the same `install` command after a
finding's named prerequisite is resolved. No separate repair installer exists.
Successful configuration is distinct from successful installation. An interrupted
or partially failed install reports its completed and remaining resources;
rerunning reconciles observed state rather than assuming the prior run completed.
An interrupted install is completed by the next one: every definition is written
again whole under its name without checking proof of earlier writes.
Reports name installed, reused, repaired, withdrawn, externally supplied or
unmet resources, their paths/units and demanding project identities, without
expanded credentials. A failed prerequisite never produces an overall success.
Installation and `install --check` also report the configuration findings that
withhold a responsibility on this computer: `modules.todos` effectively on
without a valid global `llm.screening` declaration under
`project/instrukt/spec/feature/configuration/layered-configuration`, event
responses switched on without a `nats` declaration, and a company connector
without its published procedure, its secret values or its provider permissions
(`project/instrukt/spec/feature/configuration/company-homes`).

They report in the same way a project whose declaration of regenerable output
is not admitted: reclaiming that output from its idle worktrees is withheld
for that project on this computer, while a delivered todo's worktree is still
released (`project/instrukt/spec/feature/configuration/layered-configuration`).

They report withheld retention using configuration's admission findings
(`project/instrukt/spec/feature/configuration/layered-configuration`). Retention
adds no wake-up demand. Installed purge compatibility is runtime's decision
(`project/instrukt/spec/feature/runtime/t3`); installation does not exercise
destructive operations to establish it.

They report in the same way a global `backup` declaration that configuration
withholds due to validation or secret-resolution findings
(`project/instrukt/spec/feature/configuration/layered-configuration`): home
backup is withheld as unmet demand on this computer while the runner's other
work runs, and an existing owned backup timer is not withdrawn while `backup`
remains present in the global layer.

### Graphify installation

For blueprint demand, use the lifecycle and pin owned by
`project/instrukt/spec/feature/blueprint/graph-engine`. Installation reuses a
matching tool, installs a missing one and repairs a different or broken version;
it verifies the installed version before reporting success. uv's tool and binary
directories both remain inside the instrukt home. A missing uv or failed install
is an unmet prerequisite with its repair door, never a successful installation.
`install --check` detects a missing, broken or differently versioned home-owned
binary without installing, repairing, creating bytecode or changing files.
Disabling blueprint installs nothing and retains its existing tool; it creates
no background infrastructure demand.

### GitHub reflection readiness

For enabled todos, inspection consumes work's CLI-composed GitHub readiness
port and surfaces unmet findings with their configuration repair door and any
available retry boundary. Readiness follows the owning contract in
`project/instrukt/spec/feature/work/github-apps`.
Inspection writes no local state and reflects no pending work. Other projects
use only this machine's retained repository and board settings; their checkouts
are not read.

### Shared minute wake-up

One registration calls `instrukt tick` each minute for all enabled work. Use the
existing launchd, systemd-user timer or cron fallback appropriate to the computer;
there is no registration per task or project. `ticks: off` means the operator
provides scheduling and installation removes an unneeded owned registration.
It creates no replacement scheduler. Tick and explicit long-lived run retain
the same due-time and pending/new event-drain contracts.

`ticks status` distinguishes no module demand, installed native/fallback
registration, missing/broken registration and operator scheduling with ticks
off. It reports last invocation independently, including none ever recorded.
An enabled scheduled computer with no wake for five minutes is stale; no-demand
mode reports inactivity without treating it as broken required infrastructure.
One wake proves neither delivered activation nor completed task.

### Daily home backup timer

While the global layer carries an admitted `backup` declaration
(`project/instrukt/spec/feature/configuration/layered-configuration`),
installation demands one owned daily OS timer that invokes `instrukt backup run`
at the configured local time (`project/instrukt/spec/feature/runner/home-backup`),
independently of adopted projects and module switches and without starting an
agent session.

- On macOS, installation converges a launchd user agent; on Linux, a systemd
  user timer and service pair (subject to the same boot-without-login linger
  prerequisite as every other owned systemd user unit); where neither service
  manager is available, a crontab entry marked with this home's name.
- Unit names, files, and crontab markers follow the home-isolation rules of
  Withdrawal and ownership below, carrying a path-derived suffix for homes
  other than `~/.instrukt` and re-writing instrukt's own definition whole on
  every install without checking proof of earlier writes.
- `instrukt install --check` reports a missing, drifted, or unloaded backup
  timer as unmet demand (and an obsolete owned timer when `backup` is absent)
  without creating or mutating files or units.
- Removing `backup` from the global layer ends the timer demand; the next
  unfiltered `instrukt install` withdraws the owned timer without deleting
  local state, credentials, or remote backups.

### Runner service

A connector is served only by a running `instrukt run`
(`project/instrukt/spec/feature/company/conversations`). While a company home
on the computer declares a valid connector, installation keeps one owned
service that runs
`instrukt run`: a launchd job on macOS, a systemd user service on Linux. The
service manager starts it at login or boot and restarts it when it exits. The
unit executes the installed instrukt binary with its configuration scope. Cron
cannot keep a process running; a computer with no supported service manager
has an unmet prerequisite naming it. On Linux it needs the user's service
manager to start at boot, as every owned unit does (Owned units without a
login, below).

The service's run is an ordinary `instrukt run`: it performs every enabled
module's work, and the runner lock still admits one runner per machine. While
it runs, the minute tick exits at once and a second `instrukt run` is refused
naming the service. While a run started by hand holds the lock, the service's
process waits for the lock for at most `RUN_LOCK_WAIT`, measured in
monotonic elapsed time. If the wait expires, it exits nonzero naming the
holder when known, and its manager starts it again. An acquired lock is kept
even when the wait bound has elapsed. Installation writes the service's
definition and restarts the service every time it runs, so the installed
executable and configuration are the ones running; it keeps no record of what the
running process executes, rewriting instrukt's own unit whole without consulting
any prior write record. `install --check` reports
a missing, stopped or unloaded service as unmet demand without changing it.

`instrukt events status` reports the service as `runner_service` in one of
four states, with the cause where there is one:

| State | Meaning |
| --- | --- |
| `running` | The service is loaded and its process is alive. It may be waiting for the runner lock. |
| `unmet` | There is demand, and its service is missing, stopped, unloaded or cannot be inspected. |
| `obsolete` | An owned service remains and there is no demand. |
| `no_demand` | There is no demand and no owned service. |

A company home that cannot be read leaves the demand unresolved. Nothing is
withdrawn on the strength of it, and where the state would otherwise be
`obsolete` or `no_demand` it is `unmet`, with that home as the cause.
Companies whose homes can be read are served as before.

Removing the last declared connector ends the demand; the next `instrukt install` withdraws the owned service under the
withdrawal and ownership rules below. A run started by hand is never the
service and is never stopped by withdrawal.

### Local NATS server

While a runner-enabled host (`runner.runtime` configured), a receive-only
ingress host, history on an operator computer, a company home's declared
connector, or a company home's MCP server declared with sign-in needs
messaging, installation demands one local NATS server on this computer and
writes the global layer's `nats` entry for it itself
(`project/instrukt/spec/feature/configuration/layered-configuration`); no one
declares it by hand. Plain non-runner CLI machines without `runner.runtime`
configured (and without operator history, declared company connectors, or
sign-in demand) write no entry and place no NATS server. History in a company
environment needs no messaging: it starts no history responder, opens no shared
history-search connection and contributes no NATS demand
(`project/instrukt/spec/feature/runner/history`), so a wake-up that serves only
its maintenance writes no entry and keeps no server; a company home's declared
connector and the host's other demand keep their own. Once the entry is
written, the minute wake-up or the runner service keeps the server as well:
their runner keeps this computer in the computer fleet, whose cluster endpoint
is this server unless `nats.cluster.url` names another. An unfiltered `install`
or `install --check`, or one filtered to a scope with that demand (including
`--module conversations`), converges or checks it. Until installation has
written the entry, a command that needs the messaging endpoints names
`instrukt install` as the fix. Event transport uses it, on both messaging
endpoints (`project/instrukt/spec/feature/runner/event-transport`): whenever
`runner.runtime` is configured (or on a receive-only ingress), each install
provisions the event streams, the dead-letter streams, the advisory stream and
this computer's readers on each endpoint before producers, and while a company
connector is declared, each install prepares the keyed conversation consumer
(and its backing stream) on the local endpoint before producers;
`install --check` reports a missing one as unmet. The fleet query (history's
merged search and the evaluation report's answers), the fleet membership record
and the MCP sign-in return use its cluster endpoint. Without that demand
installation writes no entry and places no server; plain non-runner CLI
operations remain NATS-free.

- **Ownership.** The server is installation's own when installation chose its
  address: an entry without `nats.local.url`, or none at all, has installation write that
  address together with `nats.local.owned: true`, and that mark, kept in the
  global layer, makes the server its own on every later install, a home
  restored from backup included. When `nats.local.url` names a server without
  that mark, the server is operator-supplied and reused unchanged:
  installation looks up no executable, writes
  no server configuration, places no unit, and only checks that the server
  answers this computer's key with JetStream on, reporting it as
  operator-owned; one that does not answer is an unmet prerequisite with its
  door. The executable, configuration, supervision and health clauses below
  are the owned server's.
- **Executable.** A `nats-server` on `PATH` that reports a version at or above
  the release pin installation owns is used as it is. Otherwise installation
  downloads that pinned release for this platform (macOS or Linux, arm64 or
  amd64) from the vendor, refuses it unless its sha256 matches the checksum
  pinned for that asset, and installs it under `state/nats/bin/<pin>/`. An
  unsupported platform, a failed download or a mismatched checksum is an unmet
  prerequisite with its door; `install --check` downloads nothing and reports a
  missing executable as unmet.
- **Configuration.** On first install a free loopback port is chosen for the
  client listener and written as `nats.local.url` in the global layer; later
  installs reuse it. The server listens on the loopback address only, with no
  other listener. JetStream is on, with its store under `state/nats/js` capped
  at a size installation owns. Access is granted to exactly one key pair, this
  computer's: its seed is kept in the machine's `~/.instrukt/secrets.env` and
  referenced by `nats.seed`, generated when missing and reused when present,
  and the server admits only its public key. The server's configuration is
  written whole under `state/nats/` on every install from those settings, and
  the service is restarted when it changes.
- **Endpoints.** A home reaches two messaging endpoints: the local endpoint is
  this server, at `nats.local.url`;
  the cluster endpoint is the server named by `nats.cluster.url`, which several
  computers share by naming the same server. With only the local endpoint
  configured, the cluster endpoint is the local server, and a client reports
  that fallback once, when it first takes it. Each endpoint is reached on its
  own: one that cannot be reached leaves the other serving. Both endpoints
  authenticate with this computer's own signing key (never shared seeds). The
  local endpoint always uses a plain loopback connection; the cluster endpoint
  supports either a plain connection or an explicit TLS-first connection with
  certificate and hostname verification and no downgrade
  (`project/instrukt/spec/feature/runner/event-transport`). When installation
  or `install --check` cannot verify TLS, reach, or authenticate against the
  configured cluster endpoint, it reports an observable unmet finding naming
  the cause without downgrading or silently substituting the local server.
- **Supervision.** The server runs as an owned native unit under instrukt's own
  name for this home — the same kind of unit as the runner service — and
  survives runner exit. Cron cannot keep it running: a computer with only cron
  is an unmet prerequisite.
- **Health.** Installation checks the server it started or restarted only once
  it accepts a connection authenticated with the key, reports JetStream on for
  that account and answers under the server name its configuration gives it,
  one name per home, waiting a bounded time; `install --check` asks once. A
  server answering at `nats.local.url` under another name is not the owned one:
  that is an unmet finding with its door, stop the server holding that port or
  remove `nats.local.url` to have installation choose another, then
  `instrukt install`.
- **Withdrawal.** Without any of that demand, read completely, the next unfiltered
  `install` withdraws the owned unit; the `nats` entry, the store, the
  executable, the configuration and the seed stay.

Where `nats` is declared and the computer has fleet-query demand — history on
an operator computer, events, an MCP server with sign-in, the minute wake-up of
todos or events, or the runner service —
installation also checks that the cluster endpoint serves the fleet query for
this computer's key (`project/instrukt/spec/domain/runner`): it provisions the
fleet query's request stream and the fleet membership record's bucket there,
one probe each. `install --check` changes nothing on the cluster endpoint and
checks only that it answers JetStream for the key. A computer whose only runner
is the minute `instrukt tick` is checked like one that runs `instrukt run`. A
refusal is an unmet finding with its door: let this computer's key provision
and use them on the cluster endpoint, then `instrukt install`. A computer
without the declaration is not checked: it keeps no membership entry and
answers no fleet request. History in a company environment, and a wake-up that
serves only history maintenance, create no fleet-query demand; independently
enabled modules keep their own. A module filter checks this when it covers one
of those demands.

### Local speech-to-text server

On macOS, while a company home on the computer declares a connector, installation
demands one local speech-to-text server, so that members' voice messages are
transcribed on the computer
(`project/instrukt/spec/feature/company/message-attachments`), and writes the
global layer's `llm.transcription` entry naming it. Linux computers, company
guests included, place none. An unfiltered `install` or `install --check`, or one
filtered to `--module conversations`, converges or checks it, as for the local
NATS server above.

- **Executable.** The server program and the audio converter it uses are taken
  from the computer when present at a supported version and installed otherwise;
  one that cannot be placed is an unmet prerequisite with its door.
  `install --check` installs nothing and reports a missing one as unmet.
- **Model.** Installation owns which model the server runs and its checksum. It
  downloads the model once, refuses one whose checksum does not match, and keeps
  one copy. `install --check` downloads nothing and reports a missing or
  mismatched model as unmet.
- **Service.** The server listens on the loopback address only, needs no
  credential, answers OpenAI-compatible audio transcription requests, detects the
  spoken language itself and accepts the compressed `audio/mp4` voice messages
  chat providers record.
- **Supervision.** The server runs as an owned native unit under instrukt's own
  name for this home, the same kind of unit as the local NATS server, with a
  working directory instrukt owns and can write.
- **Health.** Installation counts the server as met only once it answers a
  transcription request, waiting a bounded time; `install --check` asks once.
- **Withdrawal.** Without the demand, the next unfiltered `install` withdraws the
  owned unit; the `llm.transcription` entry, the model and the executable stay.

### Ingress receiver and coverage

<!-- planned-change:upstream-feedback-loop -->
Receiver demand exists only on the configured `ingress.computer`, identified
by instrukt's stable machine ID, when `runner.runtime` is configured or the
computer acts as a receive-only ingress, and only while an adopted project's or
company home's nonempty valid `webhooks:` source map exists there or
`ingress.url` is set. The sign-in return needs no company
home on the ingress computer: the receiver knows no company, checks only the
return's form and path, and writes its short-lived entry
(`project/instrukt/spec/feature/runner/mcp-access`). Missing
declaring homes or signing values fail with the home/reference named. Signing
material resolves only on the ingress computer, from its owner-only
`~/.instrukt/secrets.env` for a project source and from the company home's own
secrets file for a company source; other computers need no signing values. Ticks and interactive paths use that same
file for their required signing, NATS key and other instrukt secrets.
All participants agree on ingress ID, reacting computer ID and the cluster NATS
server; the local server, runtime and tick policy remain local.
Configuration management distributes those facts; instrukt has no shared
configuration layer. The reacting computer, when it is not the ingress,
installs no receiver and needs no signing values; procedures for external facts
need the homes they run in and the chosen runtime there, and the ingress needs
neither (`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`).
<!-- change:upstream-feedback-loop -->
Receiver demand exists only on the configured `ingress.computer`, identified
by instrukt's stable machine ID, when `runner.runtime` is configured or the
computer acts as a receive-only ingress, and at least one of these applies.

- An adopted project or company home declares a nonempty valid `webhooks:` map.
- `ingress.url` is set.
- The computer has admitted the feedback receiver under
  `project/instrukt/spec/feature/runner/single-ingress-webhook-termination`.

The sign-in return needs no company
home on the ingress computer: the receiver knows no company, checks only the
return's form and path, and writes its short-lived entry
(`project/instrukt/spec/feature/runner/mcp-access`). Missing
declaring homes or signing values fail with the home/reference named. Signing
material resolves only on the ingress computer, from its owner-only
`~/.instrukt/secrets.env` for a project source and from the company home's own
secrets file for a company source; other computers need no signing values. Ticks and interactive paths use that same
file for their required signing, NATS key and other instrukt secrets.
All participants agree on ingress ID, reacting computer ID and the cluster NATS
server; the local server, runtime and tick policy remain local.
Configuration management distributes those facts; instrukt has no shared
configuration layer. The reacting computer, when it is not the ingress,
installs no receiver and needs no signing values; procedures for external facts
need the homes they run in and the chosen runtime there, and the ingress needs
neither (`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`).
<!-- /planned-change:upstream-feedback-loop -->

Conversation routes use the receiver demanded by the public ingress
address. A remote route also needs the destination's running service to
answer the handoff (`project/instrukt/spec/domain/runner`). The destination
installs no extra listener.

On Linux use a systemd socket/service pair; on macOS use a launchd job with its
named listening socket. Both retain the loopback socket across receiver process
restarts and pass it to `instrukt webhooks serve`. Units execute the installed
instrukt binary with its configuration scope; there is no release pointer or
daemon fallback. Cron can supply ticks but cannot meet receiver socket custody.
Unsupported managers refuse receiver installation with the missing prerequisite.
Non-ingress installations skip receiver creation; direct serving there refuses.

<!-- planned-change:upstream-feedback-loop -->
The socket and receiver agree on loopback and configured port. A receiver exits
before serving after loss of ingress designation; a later convergence removes
only its obsolete owned units. Valid source edits are read per request without
restart. Invalid changes do not replace a working validated listener config.
The receiver's invocation is written on every install and the receiver is
restarted; the receiver validates the invocation it reads at its boundary.
Same-port restarts retain the registered listening socket; health establishes
that the receiver rejects an unsigned request. See the
[receiver activation implementation](../../../../../crates/instrukt-runner/src/installation/_launch.rs)
for the concrete mechanism. A port change
registers and checks the replacement listener before withdrawing the prior owned
units, and reports the edge-route change for operator alignment without waiting
for the operator. An interrupted replacement is completed by the next
installation run.
<!-- change:upstream-feedback-loop -->
The socket and receiver agree on loopback and configured port. A receiver exits
before serving after loss of ingress designation; a later convergence removes
only its obsolete owned units. Valid source edits are read per request without
restart. Invalid changes do not replace a working validated listener config.
The receiver's invocation is written on every install and the receiver is
restarted; the receiver validates the invocation it reads at its boundary.
Same-port restarts retain the registered listening socket; health establishes
the handler's own refusal of a request that cannot publish. See the
[receiver activation implementation](../../../../../crates/instrukt-runner/src/installation/_launch.rs)
for the concrete mechanism. A port change
registers and checks the replacement listener before withdrawing the prior owned
units, and reports the edge-route change for operator alignment without waiting
for the operator. An interrupted replacement is completed by the next
installation run.
<!-- /planned-change:upstream-feedback-loop -->

Prepare all new retained readers at the present before admitting relevant
producers or enabling intake. Existing readers keep their own progress; startup
never resets them. Installation verifies the local activation/relay consumers'
coverage before starting a new receiver. A receiver remains independent of
`run`/`tick` lifetime. Its health check establishes ownership, loopback, the
cluster endpoint's publication capability and prepared readers. Protocol verification also
exercises invalid-signature rejection and a valid diagnostic delivery through
the ordinary claim/append and downstream observation path in a disposable
environment with a test procedure; production checking does not fabricate a
business event or claim end-to-end activation from a socket check.

The operator owns TLS, edge filtering/abuse protection and provider registration.
Socket custody is bounded by the provider timeout; it is not a durable HTTP queue.
While the cluster NATS endpoint cannot publish, requests fail rather than being accepted
into a new local store-and-forward service.

<!-- planned:upstream-feedback-loop -->
Feedback uses the events installation scope. Convergence prepares the
bounded stream and its durable reader before accepting submissions.
The receiving service verifies readiness without resetting progress.
On feedback-only ingress the health probe uses a disallowed method and
checks the route's distinct refusal. Neither health nor inspection
submits an observation. Disabling intake removes only its demand. Pending
observations remain subject to `project/instrukt/spec/domain/runner`
(`sdlc/policy/state-storage`).
<!-- /planned:upstream-feedback-loop -->

### Owned units without a login

On Linux every owned unit is a systemd user unit that has to run without a
login: the runner service, the receiver's socket and service, the local NATS
server, the minute timer and the daily home
backup timer and service pair. They need the user's service manager to start at boot. Where it does not,
installation and `install --check` report one unmet prerequisite naming
`loginctl enable-linger` and the owned units that need it, and installation does
not change it. A wake-up or daily backup timer registered with cron needs no
such setting.

### Withdrawal and ownership

Disabling a module stops admission of its work on the next effective-config
evaluation; config edits themselves remove no units. A subsequent explicit
`instrukt install` withdraws only instrukt-owned resources with no remaining
enabled project demand. Shared dependency users are counted across modules and
projects.
Removing the last source withdraws the receiver while retaining event transport
for a runner-enabled host. Removing `runner.runtime` retains the wake-up if
todos or history still need it.

A unit, definition file, crontab line or owned NATS server file under instrukt's own
name for this home is instrukt's: it is written, reloaded or withdrawn by that
name, under whichever service manager present on the computer holds it. A home
other than `~/.instrukt` carries a suffix in those names, from its canonical path;
the default home keeps today's names. An earlier unit without the suffix that names
this non-default home in its environment is withdrawn by this home's install; the
default home never touches a unit naming another home. Anything under another name
is never read or touched; an incomplete demand still withdraws nothing
(instrukt writes and withdraws only its own named places without consulting
earlier write records). Cron withdrawal replaces or removes only the line marked with this home's name.
Withdrawal stops/unregisters owned units only; it never
deletes the database, the NATS store, streams, pending delivery
records, credentials or foreign services, and never uninstalls a shared NATS
executable. Re-enable
reuses retained resources and progress within transport retention. Pending
delivery is suspended while disabled, not silently settled.

### Scheduler locations and generated environments

One runner-owned `SchedulerLocations` resolves all scheduler writes, reads,
inspection and withdrawal. Systemd unit files use the first explicitly supplied
absolute entry of native `SYSTEMD_UNIT_PATH`; remaining entries and trailing
colon retain native search semantics. Malformed explicit paths fail rather than
falling back. Without an override, use normal XDG user configuration. Before
registration, the running manager's decoded `UnitPath` must include the selected
directory; installer environment alone does not reconfigure the manager.
`INSTRUKT_LAUNCH_AGENTS_DIR` selects an absolute plist directory, defaulting to
inherited HOME's `Library/LaunchAgents`. Alternate files are loaded explicitly
and are not automatically scanned at login.
`INSTRUKT_CRONTAB_FILE` selects an absolute, atomically written table file;
missing means empty, other errors fail. File mode preserves unrelated lines,
never invokes crontab and reports `file_only`, not active scheduling. Unset uses
the native executing-account table through crontab, never a guessed spool path.
Generated tick/runner/receiver/backup environments retain inherited HOME and
propagate INSTRUKT_HOME, T3CODE_HOME, selected native runtime variables and all
three scheduler-location inputs when present. Optional values stay absent when
unset.

## Use cases

### UC-MI1: Adopt core without background infrastructure

```gherkin
Given a developer adopts instrukt without runner.runtime configured and with todos and history off
When the configuration agent converges installation
Then no wake-up, local NATS server or webhook receiver is installed for that project
And documentation and configuration remain usable without a runtime
```

### UC-MI2: Install only the dependencies of enabled todos

```gherkin
Given a developer enables todos in a GitHub-backed project with a capable configured runner.runtime and no webhook sources
When its configuration agent runs installation
Then one shared minute wake-up is registered unless ticks are off and event transport is converged for the runner
And no webhook receiver is installed solely for todos
```

### UC-MI3: Enable background maintenance without an inbound listener

```gherkin
Given a developer configures runner.runtime with no webhook sources or an empty source map
When installation converges
Then both messaging endpoints are checked, the cluster one or its visible fallback to the local server, with retained readers prepared
And the shared wake-up follows tick policy
And no receiver is installed
But when only history is enabled without runner.runtime configured
Then installation supplies its shared periodic wake-up unless ticks are off
And on an operator computer it converges the local NATS server for optional merged search without preparing event streams or consumers
And in a company environment history demands no NATS server, shared search connection or history responder
And no event consumer or receiver is installed solely for history
```

### UC-MI4: Receive project webhooks only on the designated ingress

```gherkin
Given a developer configures a runner-enabled or receive-only ingress computer and declares a valid project webhook source
When the configuration agent installs its dependencies on participating computers
Then only ingress receives a loopback socket and receiver service with its declaring-project signing material
And other computers, the reacting computer included, receive no listener
```

### UC-MI5: Reuse a working setup and repair only drift

```gherkin
Given a developer has working instrukt infrastructure and an operator-supplied local NATS server
When the configuration agent repeats installation
Then working units, credentials, data and consumer positions are reused
And the operator-supplied server is unchanged
But when an instrukt-owned definition is missing or stale
Then installation repairs that difference and a subsequent check passes
```

### UC-MI6: Understand an unavailable local NATS server

```gherkin
Given the local NATS server cannot be placed, or another server answers at its address
When installation checks event dependencies
Then it names the cause and repair door
But when an established local messaging endpoint fails
Then its pending progress is retained and never silently rerouted
```

### UC-MI7: Keep infrastructure still needed by another project

```gherkin
Given two enabled projects share a wake-up or receiver
When one project disables the module and installation converges
Then resources still required by the other project remain available
And an unreadable project's demand prevents unsafe shared withdrawal
```

### UC-MI8: Keep intake available across receiver and runner restarts

```gherkin
Given an enabled ingress has its service-manager-owned loopback socket
When the receiver restarts while the runner is stopped
Then arriving connections wait on that socket within provider timeout
And the receiver resumes verified cluster publication independently of the runner
And existing consumer positions are not reset
```

### UC-MI9: See receiver placement and manager limits before binding

```gherkin
Given a computer is not ingress or lacks a supported socket-holding service manager
When receiver serving or required receiver installation is requested
Then it refuses the unsupported operation before binding and names the placement or manager prerequisite
And cron scheduling is not reported as receiver socket support
But when a Linux computer's user service manager does not start at boot
Then installation and its check report that prerequisite naming loginctl enable-linger for each owned unit that needs it
And installation does not change it
```

### UC-MI10: Supply wake-ups through an operator scheduler

```gherkin
Given a developer enables work and sets ticks off
When installation converges and the operator calls instrukt tick each minute
Then instrukt installs no periodic registration and status identifies operator scheduling
And normal task timing and event draining still run on those wake-ups
```

### UC-MI11: Withdraw unused units without losing retained work

```gherkin
Given a developer disables the last enabled user of instrukt-owned infrastructure
When installation converges the complete demand set
Then only unneeded instrukt-owned units are stopped and unregistered
And durable work, Redis data, credentials and pending activations remain
And foreign services and shared executables are unchanged
```

### UC-MI12: Converge the release-pinned blueprint engine without host dependence

```gherkin
Given an adopted project has modules.todos enabled (so blueprint is implicitly active)
When the developer runs installation (bare or --module todos) with uv available
Then the pinned Graphify is installed with uv's tool and binary directories inside the instrukt home
And repeating installation reuses a matching version and repairs a missing, broken or drifted version
When installation is checked with a missing, broken or drifted Graphify
Then it reports unmet demand and changes no files
When Graphify needs installation and uv is absent or fails
Then installation reports the unmet prerequisite and its repair door
But when every adopted project sets modules.todos to false
Then Graphify is neither installed nor required and an existing tool is retained
```

### UC-MI14: Serve sign-in returns without a webhook source

```gherkin
Given a developer declares a company's MCP server with sign-in and no webhook source anywhere
And the ingress computer has runner.runtime configured or acts as a receive-only ingress with the ingress address set, and holds no company home
When the configuration agent installs the demanded infrastructure on the ingress computer and the company's computer
Then the ingress computer runs the receiver that takes sign-in returns
But when the company's computer has no ingress address or cannot reach the cluster NATS endpoint
Then installation reports the company and the server with the setting to supply, and claims no success
```

### UC-MI13: Keep the runner and local messaging server running for a company's conversations

```gherkin
Given a developer has a company home that declares a connector
When they install the demanded infrastructure and the computer later restarts
Then installation converges the local NATS server with its conversation consumer prepared and an owned service keeps the runner running again without anyone starting it
But when the computer has no service manager that can keep a process running or the local NATS server cannot be placed
Then installation reports that prerequisite and claims no success
When a run started by hand keeps the runner lock past the service's wait bound
Then the service invocation exits nonzero naming that holder
But if the service acquires the lock when it next checks, it runs even when the wait bound has elapsed
```

### UC-MI15: Install over definitions instrukt wrote without its records

```gherkin
Given instrukt's runner service definition exists from an earlier install, has been changed, and instrukt's records of it are gone
When the developer installs
Then the service is written again, restarted and running
And a definition under another name is left as it was
And a second instrukt home on the computer installs under its own names without touching the first
```

### UC-MI16: Converge and withdraw the owned daily home backup timer

```gherkin
Given an operator configures home backup in the machine's global configuration with required credentials stored in the machine's protected secrets file
When the operator runs installation
Then one owned daily OS timer for home backup is converged for that home, with isolated unit naming for non-default homes and without starting any agent session
And checking installation reports the timer as met without modifying files or units
But when the timer is missing or drifted, or a required backup credential is missing or blank
Then checking installation reports unmet demand naming the repair door without mutating anything or disclosing secret values
When the operator removes home backup from the global configuration and runs installation again
Then the owned backup timer is withdrawn while local state, credentials and remote backups remain untouched
```

### UC-MI17: Upgrade a home an earlier release left behind

```gherkin
Given an earlier install registered the runner service and an earlier release left the home's state and machine configuration behind
When the operator checks the installation
Then each pending migration is reported naming instrukt install, the check exits nonzero, and nothing changes
When the operator installs, whichever module the install names
Then an owner-only backup of the state and machine configuration as found is written before anything migrates
And the state and the machine configuration are at the current schema
And the runner service is restarted onto the home only once every migration has completed
And after successful convergence the new backup remains, superseded backups are gone and the operator's other files are untouched
But when that backup cannot be written
Then nothing migrates and installation reports why
```

### UC-MI19: Verify receiver health on a sign-in-only ingress without issuing a sign-in

```gherkin
Given a designated ingress computer has events active and a public ingress address configured with no declared webhook source
When the operator runs writing installation against the active loopback receiver
Then installation converges the receiver, passes receiver health without issuing a sign-in or publishing an event, and a subsequent check succeeds
And the installed receiver serves sign-in returns on GET
But when another listener at the configured ingress port answers the sign-in probe without the sign-in handler's own refusal
Then installation reports receiver health unmet and claims no success
```

### UC-MI20: Have a company's voice messages transcribed on the macOS computer

```gherkin
Given a developer's macOS computer holds a company home that declares a connector
When they install the demanded infrastructure and the computer later restarts
Then a local speech-to-text server answers transcription requests on the loopback address, the computer's transcription setting names it, and it is running again without anyone starting it
But when its program or its model cannot be placed
Then installation reports that prerequisite and claims no success
When the server has stopped or its model is missing
Then checking the installation reports it unmet without changing anything, and installing repairs it
```

## Known caveats

- Outside conversation demand this contract keeps no process running:
  scheduled-only readers react on their next wake within stream retention. It
  supplies no runtime scheduling, remote installer, configuration-sharing
  service or configuration skill.
- Native socket activation and the NATS server's supervision under launchd
  and systemd need disposable macOS and Linux proof. A tick registrar or rendered template alone is not evidence
  that required infrastructure is installed and working.
- Runtime feasibility remains the procedure-event-delivery gate. Infrastructure
  health never proves agent hook delivery, revival or business completion.
- Package/privilege and unsupported service-manager prerequisites can block
  convergence; successful parts are reported separately and reruns reuse them.
- There is no release-pointer, fleet update or legacy Redis config migration
  (a global layer still declaring `redis` is refused at that key),
  and no daemon lifecycle beyond the owned units this contract installs and
  withdraws.
- Installation and `install --check` judge this computer's own settings
  only: computers that disagree on the ingress or the reacting computer each
  pass, and what follows is the owner's caveat
  (`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`).

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/runtime/adapter](../runtime/adapter.md)
- [project/instrukt/spec/feature/runner/task-timing](task-timing.md)
- [project/instrukt/spec/feature/runner/work-dispatch](work-dispatch.md)
- [project/instrukt/spec/feature/runner/event-transport](event-transport.md)
- [project/instrukt/spec/feature/runner/single-ingress-webhook-termination](single-ingress-webhook-termination.md)
- [project/instrukt/spec/feature/runner/procedure-event-delivery](procedure-event-delivery.md)
- [project/instrukt/spec/feature/configuration/layered-configuration](../configuration/layered-configuration.md)
- [project/instrukt/spec/feature/configuration/configuration-editing](../configuration/configuration-editing.md)
