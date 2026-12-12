---
description: The one SQLite database holding a computer's work record, runner state and conversations — its tables, its migrations, and instrukt as its single, transactional writer.
visibility: internal
---
# State Database — Spec

## What it is

A computer keeps instrukt's operational state in one SQLite database: the
work record, of which it holds the only copy and which reflection shows one way
on GitHub, the runner's state and the company context's conversations. instrukt is its only
writer and its only interface: agents work with the record through instrukt's commands. A write interrupted
part-way leaves the state as the last completed change left it.

The schema below describes instrukt's internal implementation, versioned by its migrations. It is not a reader API and promises no stable columns to external readers. Agents use instrukt commands; instrukt owns changes to these internal tables. The work context owns the file,
its migrations, the writer rules and the work tables; the runner context owns
the meaning and the writes of the runner tables; the company context owns the
meaning and the writes of the conversation tables.

## Canonical fields

### Database file

- **Path:** `~/.instrukt/state/instrukt.db`, one per home, in WAL journal
  mode; SQLite keeps `instrukt.db-wal` and `instrukt.db-shm` beside it.
  instrukt creates it, at the current schema version, on the first command
  that needs it.
- **Holds:** the work tables, the runner tables and the conversation tables
  below. Nothing else is stored in it.
- **Protection:** the database and the files SQLite keeps beside it are
  readable and writable by their owner only.
- **Stays outside it:** the blueprint graph store (one complete graph per
  revision, as files under `~/.instrukt/state/blueprint/`), the history store
  (`state/history.db`), work's activity store (`state/activity.db`,
  `project/instrukt/spec/domain/work`, Activity store), publication state, the
  global index, eval fingerprints, hook outcomes and the machine id. Their
  owners' contracts place them. Recording a governed action, including a
  documentation read's, never opens this database for writing or takes its
  writer lock.
- **Review evidence lives inside it:** head verdicts (`review_settlements`,
  `review_versions`), exemptions (`review_exemptions`), and derived approvals
  (`review_derived_approvals`) are Work-owned tables in `state/instrukt.db`
  under `state/writer.lock` in short WAL transactions, and review observation /
  publication conditional ETag validators use Runner-owned `request_validators`
  through Runner's published validator contract
  (`project/instrukt/spec/feature/work/github-apps`,
  `project/instrukt/spec/feature/runner/pull-request-review`).

- **Pull-request co-review state lives inside it:** Work-owned `review_gates`,
  `review_owner_approvals`, `review_pull_heads`, and `review_input_cursors`
  live in `state/instrukt.db` under `state/writer.lock` in short WAL
  transactions (no satellite SQLite store, no extra lock file, and no local
  pre-effect outbox; `project/instrukt/adr/0003-two-store-sqlite-ceiling`,
  `sdlc/policy/state-storage`). None carries a foreign key to `todos` or
  `reflections`, keeping todo and automatic pull-request co-review
  forge-agnostic and decoupled from optional GitHub reflection. Conditional
  ETag validators for co-review surface reads reuse Runner-owned
  `request_validators` under the disjoint `coreview:` prefix
  (`coreview:<pull_request>:<surface_kind>`) via `RequestValidators`.



- **Runner background worker failures and wake-loop state stay outside it:**
  per-worker failure files live under `state/runner-workers/` (beside
  `state/computer-fleet.json`) and wake-loop state files live in
  `state/runner-skipped-wake.json` and `state/runner-admission.json`, each
  isolated from `state/writer.lock`
  (`project/instrukt/spec/domain/runner`, Runner background state).


- **Company curated turn status and ephemeral runtime tracking stay outside it:**
  curated active-turn status files written by `instrukt company status` live
  under `state/company-turn-status/`, isolated from `state/writer.lock`
  (`project/instrukt/spec/domain/company`). Inbound message queuing,
  deduplication, and failed-turn retries live on local NATS JetStream
  (`INSTRUKT_CONVERSATIONS`), refusal dedupe and outage-notice tracking live
  ephemerally in runner process memory, outbound replies execute directly
  through the connector without a separate outbox database, and no
  `state/connector-read-back.sqlite` store exists (`sdlc/policy/state-storage`).



- **No legacy file stores:** directories left by earlier builds
  (`state/work/`, `state/runner/`) are neither read nor migrated.


### Writing

- Only instrukt writes, and it validates every change before committing it.
  Writing the database with any other tool is outside this contract.
- Every write transaction runs while its process holds the per-computer
  writer lock `~/.instrukt/state/writer.lock` for its local transaction.
  Network waits and reaction execution run outside that section, so a blocked
  consumer holds no unrelated local write hostage. SQLite's own locking is not
  the serialization contract.
- The state directory is resolved to its canonical location once, and the database,
  its sidecars and every lock — writer, reflection, withdrawal, runner,
  runtime-dispatch, history and conversation locks — derive from it, so a home or a state directory reached
  through a symbolic link keeps one authority. A symbolic link at the database file
  or one of its sidecars is refused, naming the door (link the home or `state/`
  instead): it alone would put one database under two lock domains
  (`general/principle/trust-and-guardrails`: interference is a harm restoring state
  cannot repair).
- A separate per-computer reflection lock
  `~/.instrukt/state/reflection.lock` serializes GitHub reflection. Only the
  runner's reflection pass acquires it, waiting for a bounded time and holding
  it across GitHub requests while taking the writer lock only briefly for each
  local transaction that records what reflection learned; a tick whose wait
  runs out reflects nothing that run, and the next tick tries again. Commands
  that write the record take only the writer lock, mark reflection pending and
  return without touching GitHub or the reflection lock. Lock order is always
  reflection → writer. Local readers take neither lock and never
  migrate.
- A withdrawal holds the per-computer withdrawal lock
  `~/.instrukt/state/withdrawal.lock` from before it records its intent
  (`withdrawal_intents`) until it has committed or abandoned it, or returned
  with the intent kept by a refusal. The lock tells a withdrawal in progress
  from a recorded intent no command is acting on; it is never requested
  while the writer lock is held, and it is released once the withdrawal ends;
  the runner's next reflection pass reflects the withdrawal to GitHub. A
  withdrawal's git and filesystem work runs under it and outside the writer
  lock.
- Background merged ad-hoc worktree release holds the non-blocking
  per-computer lock `~/.instrukt/state/ad-hoc-release.lock` (parallel to
  `state/delivered-release.lock`) across its git, runtime, and remote steps
  outside the writer lock, taking the writer lock only briefly to delete a
  settled `worktree_submissions` row by `(project, worktree, submission_id)`.
  Interactive commands never acquire it; lock order is always
  `ad-hoc-release` → `writer`.
- A change to a todo is computed from the record its command read and is
  written only while that record is unchanged. When another command changed it
  in between, the later write is refused whole, naming the todo and its door:
  run the command again, which acts on the current record
  (`general/principle/trust-and-guardrails`, interference).
- A change that spans several records commits in one transaction or not at
  all: a todo with its new stamp and revision, a finalize-ready stamp with
  its `workflow.finalized` event, a worktree submission with its
  `runner.worktree_submitted` event, a todo's status, hold or attempt change
  with the fleet-attention events it leads to, a dependency or group change across several
  todos, a reaction's keyed activations.
- A committed transaction survives a process crash and a power loss
  (`synchronous = FULL`). An interrupted transaction leaves nothing of itself
  behind.
- Foreign keys are enforced. Removing a todo's row removes every row that
  belongs to it.
- The runner lock `~/.instrukt/state/runner.lock` serializes runner
  lifetimes. Runtime dispatches also take `state/runtime-dispatch.lock` for
  admission to an invocation or runner wake. They release it before calling
  the runtime and use an OS lock per exact runtime key for ownership.
  The machine locks own no stored data.

### Keeping the work record

The work tables are authoritative: they are the work record's only copy, work
is their one writer, and losing them loses intent — the todos, their evidence
and the decisions recorded on them. GitHub shows each todo to people and holds
no copy of it; nothing read from GitHub rebuilds or replaces a row. A
committed change therefore survives a process crash, a power loss, a restart
and an install, as every write here does, and every migration carries each
work-record row forward: none is discarded, expired or rebuilt from another
source. Reflection bookkeeping is external bookkeeping about GitHub: losing it
costs reflecting the todos again and one complete read of their issues, and
the retained inbound identities keep that read from applying a person's
control twice. A copy of the database kept elsewhere is taken with SQLite's
online backup, never by copying the file while instrukt writes it.


### Scope of what is stored

The database holds this computer's todos and nothing of todos held on
other computers. A workflow phase
is derived, never stored: `instrukt todo list` and `instrukt todo show` give
it.

Values are stored as follows: timestamps as RFC 3339 text in UTC; booleans as
`0` or `1`; a session as `<runtime>:<id>` with native endpoint/incarnation encoded by its
adapter; an actor as JSON text, one of
`{"session": "<runtime>:<id>"}`, `{"github": "<login>"}` or
`{"person": "<name>"}`; other structured values as JSON text. An empty optional value is `NULL`.

### Schema version and migrations

- `PRAGMA user_version` is the schema version. instrukt ships an ordered
  sequence of migrations and owns every one of them.
- The schema starts from a baseline version, owned by the state database's
  schema declaration: a database not created yet is created at the baseline
  and brought to the current version in one open for writing, under the
  writer lock. Version numbers continue from the baseline; each later version
  is one migration.
- A database below the baseline is refused for reading and writing; the
  refusal names the file and its version.
- A database at or above the baseline and older than the current version is
  refused for reading and writing, before a writer waits for the writer lock,
  except for the caller resolution below; nothing in it or beside it changes,
  and the refusal names both versions and directs to `instrukt install`.
  When such a database also holds the rollback journal of an interrupted
  write, its version is read only after SQLite has rolled the journal back
  to the last committed state: a writer takes the writer lock and opens it
  through SQLite, a live reader opens it through SQLite without the lock,
  and the database is refused after that.
  Readers take no lock, permit queries only and never migrate, on disk or in
  memory.
- Migrating such a database belongs to the upgrade boundary alone:
  `instrukt install`, and `instrukt backup restore` into the live home
  (`project/instrukt/spec/feature/runner/module-installation`, which owns the
  backup taken first). Each pending migration runs in its own transaction
  under the writer lock and sets `user_version` in that same transaction.
- Every command resolves its caller's recorded assignment from such a
  database as found, before it does anything else
  (`project/instrukt/spec/feature/configuration/roles-and-capabilities`):
  with the store access its command reads stores with, permitting queries
  only, taking no lock and migrating nothing, on disk or in memory.
  Assignment resolution reads only what every version from the baseline on
  holds unchanged.
- A database whose version is newer than the running instrukt knows is
  refused for reading and writing; the refusal names both versions and prints
  the command that installs the current instrukt.
- `instrukt status`, `instrukt events status` and `instrukt install --check`
  report an older database with the `instrukt install` door, a newer one with
  the installer command, and one below the baseline naming its file and
  version, while still reporting the sections other stores answer. None of
  them takes the writer lock or changes the database, WAL or shared-memory
  files. `instrukt ticks status`, a diagnostic read of the machine's
  configuration (`project/instrukt/spec/feature/configuration/owned-files`),
  reports no store: it refuses an older database as every other read does.
- Documentation reads — `instrukt docs validate`, `docs get`, `docs index`
  and `docs schema`, with their caller's admission, the todo-existence lookup
  and a `--target` lookup — take no writer lock and leave the database and its
  sidecars as found; an older database is refused for them as for every read.
- A reader that must learn a store's version, or take an image of it, without
  opening the store through SQLite reads the store's files itself within this
  subset of SQLite's file format (<https://www.sqlite.org/fileformat2.html>)
  and refuses everything outside it:
  - **Database file.** Empty, which is an empty store, or beginning with a
    100-byte header whose first 16 bytes are `SQLite format 3\0`. The schema
    version is the big-endian `user_version` at offset 60 of page 1.
  - **Write-ahead log.** Absent or empty, or a 32-byte header with magic
    `0x377f0682` or `0x377f0683`, format version `3007000`, a power-of-two page
    size from 512 to 65536 and a valid header checksum. Frames count in order
    while their salts match the header's and their checksums chain; the first
    frame that does not ends the log. Only the frames up to the last commit
    frame are committed, and the last committed image of page 1 carries the
    version.
  - **Rollback journal.** Absent or all zero. Any other journal is waited for
    while its writer holds the database's lock. A journal an interrupted write
    left is refused, naming the store and the `instrukt install` door: only
    an open through SQLite rolls it back, and `instrukt install`, a writer and
    a live read each open the store that way.
  - **Shared memory.** Never read; only probed for a writer's lock.

  A file that changes while it is read is read again, for a bounded time. A
  header or frame outside the subset, a read error other than the end of a
  file, or files that do not settle within that time refuse the read, naming
  the store and the retry door. Everything beyond the version is read
  by SQLite itself, from the image in memory.
- A process that has opened the database through SQLite, such as the runner,
  reads it through SQLite from then on, also where another reader takes an
  image of the store.

### Work tables

Owned and written by work through its command contract. Reflection to
GitHub reads from these tables; the runner writes the rows it is entitled to
(claims, reflection flushes, inbound controls, last-fired stamps,
automatic holds, the purge of expired retained records and per-role session
bindings) only through work's command contract.

**`todos`** — one row per local item. Key: `id`. Unique while live:
`(project, slug)` among `active`, `iceboxed` and `structural_holder` rows.


| Column | Meaning |
| --- | --- |
| `id` | Durable identity: 32 lowercase hex characters. |
| `project` | The project's slug. |
| `slug` | Project-local address. |
| `kind` | `feature`, `change`, `bug` or `task`. |
| `status` | Record status: `active`, `iceboxed`, `structural_holder`, `delivered` or `removed`. Never a workflow phase. |
| `created_at`, `created_by` | Creation time and actor. |
| `human_involved` | The audit-only creation declaration, or `NULL`. |
| `refreshed_at` | Latest successful read of this todo's issue on GitHub (including a not-modified response); `NULL` before a read. |
| `revision` | Incremented by every accepted change; the revision reflection writes. |
| `group_id` | The structural holder this todo is grouped under (`todos.id`), or `NULL`. |
| `group_slug` | The holder's last-known slug, for a holder not stored on this computer, or `NULL`. |
| `schedule` | A task's schedule: an ISO-8601 instant with offset, or `cron:<five fields>`; `NULL` for none. |
| `catch_up` | `once` or `skip`. |
| `retired_agent`, `retired_tier` | Historical task preference preserved on upgrade. New records leave both empty and work commands never select from them. |
| `claim_machine`, `claim_session`, `claim_at` | The execution claim: holding computer, claiming session, time; `NULL` when unclaimed. `claim.held` is `claim_machine IS NOT NULL`. |
| `branch` | The work branch recorded at build start. |
| `delivered_commit`, `delivered_at`, `delivered_by` | Completion evidence. |
| `removed_at`, `removed_from` | Withdrawal time, starting the recovery window, and the status restoration returns to. |
| `removal` | Released working resources kept as recovery evidence (branch and head, worktrees). |
| `sequence` | The last record-order number given to a version or stamp. |


**`prerequisites`** — the dependency edges. Key: `(todo_id, prerequisite_id)`,
both `todos.id`; `prerequisite_id` may name a retained delivered todo.
Columns: `todo_id`, `prerequisite_id`, `slug` (the prerequisite's last-known
slug, for showing it and finding it by slug when it is not stored on this
computer).

**`artifacts`** — one row per named artifact. Key: `(todo_id, name)`.
Columns: `todo_id`, `name`, `address` (the provider address once
reflected; the artifact's identity on GitHub).

**`artifact_versions`** — retained versions, never rewritten. Key:
`(todo_id, sequence)`; `(todo_id, name)` references `artifacts`.

| Column | Meaning |
| --- | --- |
| `todo_id`, `name` | The artifact. |
| `sequence` | Place in the todo's record order, shared with stamps. |
| `digest` | `sha256:<hex>` of the content. |
| `writer`, `created_at` | Writing actor and time. |
| `content` | The content, where this computer holds it; else `NULL`. |
| `derived_from`, `grounding` | Upstream digests and grounding at write time. |
| `remote` | The provider's version number once uploaded. |

**`stamps`** — the stamp ledger, oldest first. Key: `(todo_id, sequence)`.
Approvals and intent checks are stamps: `fact = 'approval'` and
`fact = 'intent_checked'`.


| Column | Meaning |
| --- | --- |
| `todo_id`, `sequence` | The todo and record order. |
| `fact` | The fact kind, in snake case (`preparation_verdict`, `build_verdict`, `approval`, `intent_checked`, `irreversibility`, `irreversibility_wait`, `kickback`, `build_started`, `build_complete`, `role_complete`, `verification_disposition`, `finalize_ready`, `task_firing_started`, `task_outcome`, …). |
| `at`, `actor` | Time and acting session, GitHub account or person. |
| `source_comment_key` | Canonical GitHub decision comment identity (`issue-comment:<id>`, `pr-review:<id>`, or `pr-review-comment:<id>`), or `NULL` for non-GitHub stamps and comment-less GitHub label-action sign-offs. Unique per todo when present (`stamps_decision_source_key`), so citing the same comment again records no second decision. Schema migration v49 converts existing non-null `source_comment` values forward into `'issue-comment:' \|\| source_comment`, drops the retired `stamps_decision_source` index and `source_comment` column, and normalizes `evidence` JSON forward (`sdlc/policy/backward-compatibility-hygiene`). |
| `role` | The role the acting session played, or `NULL`. |
| `model`, `model_version`, `model_provenance` | Model identity, or `NULL` with `outside_session` or `unknown`. |
| `eval_fingerprint` | The published fingerprint copied at write time. |
| `human_involved` | The audit-only declaration, or `NULL`. |
| `evidence` | The fact's bound evidence (digests, commit, phase, round, reason, occurrence, carried-from stamp, disposition, follow-up todo, irreversibility boolean + reason, `irreversibility_wait` preparation digest, `gate: "irreversibility"` on irreversibility sign-off `approval` stamps, `source_action` `{ issue, action_id, label, event }` on comment-less GitHub label-action sign-offs, and for GitHub comment decisions: `decision_words`, `source_comment_url`, and `writers` — with `Option<...>` solely for domain-optional fields and zero backward-compatibility serde defaults for retired shapes; schema migration v49 normalizes existing `approval` and `changes_requested` JSON forward and schema migration v52 normalizes pre-v52 `approval` JSON forward with `"source_action": null`). |


<!-- planned-change:hold-records-who-it-waits-on -->
**`holds`** — the current dispatch hold and the ordered hold audit. Row order
retains distinct actions even when source timestamps tie. Columns: `todo_id`, `source` (`manual`, `automatic` or `github`),
`reason`, `set_by`, `set_at`, `released_at`, `released_by`. The current hold
is the row with `released_at IS NULL`; at most one per todo.
<!-- change:hold-records-who-it-waits-on -->
**`holds`** — the current dispatch hold and the ordered hold audit. Row order
retains distinct actions even when source timestamps tie. Columns: `todo_id`, `source` (`manual`, `automatic` or `github`),
`reason`, `needs_human` (whether the hold waits on a person), `needs_human_by`
and `needs_human_at` (who stated that value and when), `set_by`, `set_at`,
`released_at`, `released_by`. The current hold
is the row with `released_at IS NULL`; at most one per todo. The migration
that adds the three columns records every existing row, current and released,
as waiting on a person, stated by the row's `set_by` at its `set_at`.
<!-- /planned-change:hold-records-who-it-waits-on -->

**`session_bindings`** — retained sessions per todo, role and attempt. Key:
`(todo_id, role, attempt)`; unique `(runtime, semantic_key)`.

| Column | Meaning |
| --- | --- |
| `todo_id`, `role`, `attempt` | Assignment and monotonic positive attempt, reserved before native delegation and reused on retry. |
| `runtime`, `semantic_key`, `display_title` | Selected runtime, stable assignment identity and independently mutable display title. Native child keys are assignment facts, not adapter lookup entries. |
| `session` | Scoped native identity from `todo bind`, or `NULL` while unresolved. |
| `worktree`, `branch`, `base_head` | The todo's single shared `<slug>/work` worktree, branch, and captured starting head (`NULL` for worktree-less `kind: task` assignments; legacy prepare rows remain readable for history). Retained after release. |
| `completion_sequence`, `completed_head` | Releasing stamp and its exact workspace head, where applicable. `NULL` until completion. |
| `failure_reason`, `failure_head`, `failure_workspace`, `failed_at` | Failure evidence and current shared head, not a recovery source branch. |
| `released_at` | Completion, verdict, disposition or confirmed failure release time; `NULL` while outstanding. |
| `evidence` | Rendered assignment, native task identity, matching placement and any no-start proof; deliberate driver entry retains its supplied native placement/source evidence; runner-owned task acceptance retains its own claim and task-start stamp transaction. |

A repository todo has one recorded work-phase workspace and at most one open
workspace or child attempt. The claim holder reserves and binds the attempt.
Reservation captures the workspace's current head. An unresolved reservation
occupies the same slot as a bound attempt.

An attempt's completion stamp, release, new todo revision and reflection
obligation commit in one transaction. The stamp resolves to the caller's own
bound attempt. A workspace attempt requires a clean worktree on its recorded
branch. A matching retry returns the retained outcome. Failure stores its own
release evidence from the matching stopped session. Both paths retain the
attempt's starting coordinates and the original build base. Git refs already
point to the commits recorded by the attempt.

**`reflections`** — what this computer knows of each item's GitHub
reflection. Key: `todo_id`.


| Column | Meaning |
| --- | --- |
| `todo_id` | The item. |
| `issue_number` | The reflected issue. |
| `remote_revision` | The confirmed reflected revision: the latest record revision whose reflection GitHub accepted. |
| `pending` | Local changes not yet reflected: the pending revision is `todos.revision`. |
| `failure` | The last failure that left reflection pending. |
| `refusals` | Requests GitHub refused as invalid, as JSON, at most one per reflected target: the issue, the pull request's creation, one build verdict's review (by its stamp's record order) or one artifact version (by its record order). Each holds the identity of the request sent — what it sent and the branch head it concerned — and GitHub's validation detail. A request to that target with the same identity is not sent again; one with another identity is sent, and the target's refusal is dropped once GitHub accepts it. A refused artifact version or verdict review never changes, so its refusal stays while the todo is kept. |
| `pull_number` | The linked pull request. |
| `published_head` | The work-branch commit the last publication left on the remote; `NULL` before the first. |
| `publication_outstanding` | Why the work branch's local head is not on the remote — the remote branch moved where the local one cannot fast-forward it, or no remote is tracked — as the last publication found it; `NULL` once a publication leaves the local head there or none is owed. |
| `etag` | The issue's `ETag` at its last read, for conditional `/issues/{number}` metadata and `/issues/{number}/events` label-action reads only (never gating comment or pull-request reads). Schema migration v49 drops the retired `comments_since` column; per-surface comment and review conditional validators (`issue_comments`, `pr_issue_comments`, `pr_reviews`, `pr_review_comments`) live in runner's `request_validators` table (`mentions:<todo_id>:<surface_kind>:<target_number>`) via `RequestValidators`, and their monotonic polling watermarks live in `github_mention_cursors` in this database. |
| `events_page`, `events_last` | The page of the issue's events holding the last event read before the first bidirectional-label action still outstanding (the last event read when none is), and that event's identity: the next read starts at that page. When that page no longer holds that event the events are read once in full. |
| `reviews` | The build verdicts whose review is on the pull request, by their stamps' record order, as JSON. Each verdict is reflected on its own: one not yet reflected, or refused, holds back no other. |
| `sign_off_reflected` | Whether the last accepted issue update reflected an active irreversibility sign-off wait (`0` or `1`, added with default `0` by schema migration v52), so mid-flight `workflow.irreversible_sign_off` changes flush the issue body and `needs-sign-off` label independently of board state and without bypassing `If-None-Match` conditional reads. |
| `issue_id`, `pull_outstanding`, `pull_closed`, `board`, `board_item`, `board_status`, `board_failure` | Reflection bookkeeping. |


**`inbound_commands`** is dropped by schema migration v49 (retiring `/instrukt`
command tracking completely under `sdlc/policy/backward-compatibility-hygiene`,
preserving `schema-v45.sql` baseline and shipped migrations v46–v48).

GitHub mention observation keeps a single compact `work`-owned cursor table in
`state/instrukt.db` added by schema migration v49 (`sdlc/policy/state-storage`,
Persistence is earned, not default; `project/instrukt/adr/0003-two-store-sqlite-ceiling`),
with no satellite database, no extra lock file, no per-comment receipt table,
no notice dedupe table, and no pre-effect intent table or local outbox.
Conditional HTTP `ETag` validators reuse runner's existing `request_validators`
table through runner's published `RequestValidators` contract (`mentions:%`
namespace isolated from CI polling), and waking mention delivery deduplication
and earlier-cited handover admission reuse runner's existing `runtime_inputs`
table (`kind = 'github_mention'`, indexed by `runtime_inputs_github_mention_id`).
Every reflection read runs lock-free via WAL snapshot, and every write runs in
a short local transaction under `state/writer.lock` that never spans GitHub
REST/GraphQL or LLM screening network I/O (`reflection.lock` → `writer.lock`):

- **`github_mention_cursors`** — Nature: `External bookkeeping` (compact
  correlation bookmark); Owner: `work`; Loss cost: `a conditional cold re-read`
  (re-scans comments once; thread context falls back to the bounded recent
  window on the next mention). Key: `(todo_id, scope_key)` where `todo_id`
  references `todos (id) ON DELETE CASCADE` and `scope_key` belongs to one of
  two disjoint families:
  - Per-surface monotonic polling watermarks: `surface:issue_comments`,
    `surface:pr_issue_comments`, `surface:pr_reviews`, or
    `surface:pr_review_comments`.
  - Per-thread waking context boundaries: `thread:issue:<number>`,
    `thread:pr:<number>`, or `thread:pr-thread:<number>:<top_level_comment_id>`.
  Columns: `todo_id`, `scope_key`, `target_number`, `last_comment_key`,
  `last_comment_at` (zero non-essential metadata columns). Scope: per home
  (`INSTRUKT_HOME`); bounded to at most 4 `surface:*` rows plus active
  `thread:*` rows per live reflected todo, pruned atomically on todo delivery
  and withdrawal completion, and cascaded on todo deletion. Project-App replies
  and notices post directly through the GitHub SDK (`octocrab`) outside
  `state/writer.lock` without local receipt or dedupe tables (relying on
  authenticated project-App comment checks on GitHub for once-per-person
  collaborators-only refusals under
  `project/instrukt/spec/feature/work/github-record` `UC-GR17` and
  once-per-flagged-comment safety-screening escalation notices under
  `project/instrukt/spec/feature/work/github-record` `UC-GR18`, and tolerating
  rare crash-window duplicates per `sdlc/policy/state-storage`).

Pull-request co-review keeps four forge-agnostic `work`-owned tables in
`state/instrukt.db` (with zero foreign keys to `todos` or `reflections`, no
satellite database, no extra lock file, and no local pre-effect outbox;
`sdlc/policy/state-storage`, `project/instrukt/adr/0003-two-store-sqlite-ceiling`):

- **`review_gates`** — Nature: `Authoritative` (owner involvement and
  reviewer-asked owner questions that engage the pull-request owner gate under
  `project/instrukt/spec/feature/work/review-conversation`); Owner: `work`;
  Loss cost: loses recorded owner-gate holds on active pull requests until
  re-observed or imported; Scope: per home (`INSTRUKT_HOME`), exported and
  imported with review evidence; Bound and retirement: one row per owner-gated
  `(project, pull_request)`, retired once the pull request's head reaches the
  canonical branch or passes review-evidence retention. Key: `(project,
  pull_request)`. Columns: `cause` (`'owner_asked'` | `'owner_involved'`),
  `asked_by` (nullable `<runtime>:<id>` session), `owner_actor` (nullable actor
  JSON), `source_ref` (canonical review/comment reference), `head_commit`,
  `involved_at`, `todo_id` (nullable correlation id, no FK).
- **`review_owner_approvals`** — Nature: `Authoritative` (owner approvals of
  exact pull-request heads, whether native approving review, verbal approval on
  an owner's own pull request, or reviewer-carried approval); Owner: `work`;
  Loss cost: loses recorded owner approvals, causing heads to wait again until
  re-observed or re-recorded; Scope: per home (`INSTRUKT_HOME`), exported and
  imported with review evidence; Bound and retirement: at most one row per
  `(project, pull_request, head_commit)`, retired with commit review history.
  Key: `id` + `UNIQUE (project, pull_request, head_commit)`. Columns:
  `owner_actor` (original owner actor JSON), `source_kind` (`'native_review'` |
  `'comment_words'` | `'carried'`), `source_ref`, `source_url`, `writers` (JSON
  array), `decision_words`, `carried_from_head` (nullable), `carried_by_session`
  (nullable), `recorded_at`.
- **`review_pull_heads`** — Nature: `Authoritative` (pull-request-to-head
  association required for local owner-gate enforcement across historical,
  force-pushed, or closed pull-request heads and serving-computer transfers, so
  `workflow`'s integration-gate derivation resolves pull-request commit
  ancestry without network I/O); Owner: `work`; Loss cost: losing historical or
  force-pushed head associations would allow an owner-gated commit to bypass
  the integration gate because GitHub's open-PR listing returns only open PRs'
  current heads; Scope: per home (`INSTRUKT_HOME`), exported and imported with
  review evidence for every head not yet contained in the canonical branch;
  Bound and retirement: bounded by observed pull-request heads not yet on the
  canonical branch per project, pruned once commits reach the canonical branch.
  Key: `(project, pull_request, head_commit)`. Columns: `todo_id` (nullable
  correlation id, no FK), `observed_at`.
- **`review_input_cursors`** — Nature: `External bookkeeping` (per-pull-request
  monotonic surface watermarks for co-review observation across both todo and
  automatic pull requests, decoupled from `github_mention_cursors`'s `todos.id`
  FK); Owner: `work`; Loss cost: `a conditional cold re-read` (duplicate wake
  events are deduplicated by deterministic occurrence ID in `events` and NATS
  JetStream); Scope: per home (`INSTRUKT_HOME`); Bound and retirement: at most
  3 `surface:*` rows (`surface:pr_issue_comments`, `surface:pr_reviews`,
  `surface:pr_review_comments`) per observed active pull request, pruned when
  the pull request closes or its head reaches the canonical branch. Key:
  `(project, pull_request, scope_key)`. Columns: `last_comment_key`,
  `last_comment_at`.

Every co-review write commits in a short local WAL transaction under
`state/writer.lock` strictly outside GitHub, Git, screening, and runtime I/O.
Reviewer bot replies post directly through the forge boundary outside
`state/writer.lock` with no local outbox or receipt table.

**`github_label_actions`** — applied inbound bidirectional-label actions
(`on-hold` and `needs-sign-off`). Key: `(project, issue_number, action_id)`.
Retains todo ID, label-qualified action (`labeled`/`unlabeled` for `on-hold`,
`needs-sign-off:labeled`/`needs-sign-off:unlabeled` for `needs-sign-off`),
acting GitHub login, verified authorization, source time and accepted/ignored
outcome. Its application and resulting hold audit or sign-off stamp commit
together in one transaction under `state/writer.lock`. Reflection-originated output changes
are recognized separately and do not become inbound commands. A snapshot alone
supplies no new action identity or attribution.

**`provider_deferrals`** — per project, the time until which GitHub deferred
requests (rate limiting). Key: `project`.

**`project_boards`** — per project, the GitHub project board
(`<owner>/<number>`) reflection set up or found when the project layer names
none, or the named board once its setup has succeeded
(`project/instrukt/spec/feature/work/github-record`). Key: `project`.


**`withdrawal_intents`** — a withdrawal of a local item whose working
resources are being released (`project/instrukt/spec/feature/work/todos`,
"Parking, withdrawal and delivery"). Key: `todo_id`. Local-only operational
intent: it is never reflected to GitHub and never copied to another computer.

| Column | Meaning |
| --- | --- |
| `todo_id` | The withdrawn todo (`todos.id`); removed with it. |
| `branch` | The work branch the withdrawal releases, or `NULL` when there is none. |
| `branch_head` | The commit that branch pointed at when the withdrawal last read it, or `NULL`. It is recorded before the branch is deleted, against that commit, and kept as the deleted branch's recovery commit. |
| `worktrees` | The worktrees the withdrawal releases, as JSON: each with why it belongs to the todo (`bound`, named by a session binding, or `on_branch`, with the work branch checked out), the checkout it had when the withdrawal checked it (its branch, or the commit it was detached at), whether it is released yet, its git directory (its administrative directory in the repository, which a move keeps), and its stage: how far the withdrawal's own moves of it have come, each recorded before the `git worktree move` it names — not moved by the withdrawal (left out of the JSON), `moving_to` its staging location, `staged` at the place that move put it, or `restoring_from` that place back to its path. The staging location is a sibling of its path in the same directory, of bounded length whatever the worktree is called and distinct for each worktree; the place a move put it is its destination or, when a directory took that destination meanwhile, the worktree's directory name inside it. |
| `workspace_path` | Where the todo's workspace is in the checkout the withdrawal was admitted from (`<checkout>/.instrukt/workspace/<slug>`): the one workspace the withdrawal checks and releases, whichever checkout of the project runs it again. |
| `workspace` | The workspace at `workspace_path`: `absent` when there was none to release when the withdrawal checked, `present` while it is there, empty, to release, `released` once removed or found gone. |
| `branch_state` | How far the work branch's release has come: `pending` while it is not deleted; `partial_marker` once a failed deletion is known to have left only the withdrawal's marker beside the branch it did not delete; `deleted` once it is deleted by this withdrawal, or found gone or recreated at a commit that does not descend from `branch_head`. |
| `started_at` | When the withdrawal began. |

The row is written, after the todo's record and its working resources were
checked, before any resource is released. While it exists the todo stays live,
with its claim as it was, or unclaimed when it had none. A change of the todo's
record committed while the row exists is refused, naming its doors:
`instrukt todo remove <slug>`, which completes the withdrawal, or the command
run again once it has ended. What reflection learns of its own receipts is
still kept while the row exists. A runner reflection read of the issue or pull
request while the row exists hands over no GitHub mention, posts no fixed reply
or escalation notice, and applies no label action it finds there: each stays
outstanding. Because `todos`, `withdrawal_intents`, `github_label_actions`,
`runtime_inputs`, `request_validators`, and `github_mention_cursors` all live
in `state/instrukt.db`, each reflection boundary enforces the guard matching
its effect: state-mutating label-action commits under `state/writer.lock`
verify atomically that the todo's live record is still the one it was decided
on and that no `withdrawal_intents` row exists (one decided on a record that
changed meanwhile, such as an active record the withdrawal committed over, is
not applied and stays outstanding); waking-handover eligibility checks verify
live non-retired todo status and absence of a `withdrawal_intents` row before
handing a mention to `runtime_inputs`; surface validator updates in
`request_validators` (via runner's `RequestValidators`) verify atomically that
the owning `todos` row exists and has no `withdrawal_intents` row; and
monotonic cursor advances in `github_mention_cursors` (`surface:*` after
completed non-waking or confirmed waking items, and `thread:*` strictly after
confirmed waking handovers) check only live `todos` row existence (surviving
unrelated concurrent `todos.revision` changes so already-processed comments
and confirmed handovers are not processed again).
Read positions (`events_page`/`events_last` in `reflections` and `surface:*`
rows in `github_mention_cursors`) never move past a mention or label action
left outstanding. Whenever one is left outstanding this way, and when the
`withdrawal_intents` row is removed or a withdrawn todo is reactivated,
`reflections.etag` and the todo's `mentions:<todo_id>:%` entries in
`request_validators` (via `RequestValidators::delete_prefix_in_tx`) are cleared
together in the same `state/instrukt.db` transaction. Once the withdrawal
commits, the todo is withdrawn and the runner stops reading its issue and pull
request (`project/instrukt/spec/feature/work/github-record`, Reading GitHub),
so actions or mentions that arrived meanwhile do not change the withdrawn
record; if a refusal removes the row and leaves the todo live, or if the todo
is later reactivated, the cleared `reflections.etag` and
`request_validators` (`mentions:<todo_id>:%`) entries ensure the runner's next
reflection read finds every outstanding label action and mention rather than
receiving `304 Not Modified`, even when the issue or pull request has not
changed again since. Delivery, withdrawal completion, and withdrawal purge
likewise prune the todo's `mentions:<todo_id>:%` rows from `request_validators`
(via `RequestValidators::delete_prefix_in_tx`) and its rows from
`github_mention_cursors` (and `ON DELETE CASCADE` on purge) in the same
`state/instrukt.db` transaction.
Dispatch admission refuses while the row exists, in the same read that
confirms the reservation, claim and status. The row is updated as each step
whose outcome must be recognized
afterwards happens: the branch's commit before the branch is deleted, a
worktree's stage before each move of it, and each worktree, the
workspace and the branch once released; recording a partial marker is
attempted before the marker is taken back, which goes ahead whether or not
that write succeeded (see the marker-only outcome below). It is removed in the
transaction that commits the withdrawn record, with `removal` naming exactly
what was released, or on its own only when a refusal rests on what git or the
filesystem positively shows — a resource that must be kept, or an attempted
release proven to have changed nothing or taken back — while the command
attempted no other release and the row records nothing released and nothing
under way: no worktree the withdrawal is moving, has moved or is moving back,
and no `partial_marker`. Then the
todo is left as it was.
Otherwise a refusal keeps the row with everything it records, `branch_head`,
worktree stages and `partial_marker` included, whatever refused the command,
such as files that appeared in the workspace before a partial marker was taken
back. The refusal names what the row records as released and what it records
under way; one that rests on an observation git or the filesystem could not
make, or on a release that returned a failure without its outcome proven, says
that the rest could not be established, claiming nothing beyond it.

The work branch is deleted by one `git update-ref --stdin` call, against the
commit the row holds, that first creates the withdrawal's marker ref
`refs/instrukt/withdrawals/<todo_id>` in the project's repository at that commit
and then deletes the branch. The call ends in one of four ways:

- **Confirmed deletion.** The call succeeds. The row records the branch deleted
  at that commit, then the marker is removed. A marker found while the row
  records the branch `pending` shows the branch was deleted at the marker's
  commit by a call whose success was not recorded.
- **Attempt proven ineffective.** The call returns a failure, and the refs read
  back show no marker and the branch still at that commit, or moved on from it:
  nothing changed, and the attempt does not count as one.
- **Marker only.** The call returns a failure, and the refs read back show the
  marker and the branch both still at that commit. Recording `partial_marker`
  in the row is attempted before the marker is removed, and the marker is
  removed whether or not that write succeeded: once it is gone there is nothing
  to misread. Once it is removed the row records `pending` again. A marker
  removal that fails leaves `partial_marker` recorded, written again with the
  refusal when the first write failed. While the row records `partial_marker`
  the marker shows nothing: the withdrawal run again removes it, records
  `pending`, and only then looks at the branch and deletes it.
- **Unsettled failure.** The call returns a failure and the refs read back show
  anything else; the marker is left.

The branch is never recorded deleted on a returned failure: the command
refuses with git's failure. An attempt proven ineffective counts as no attempt:
when the command attempted no other release and the row records nothing
released and nothing under way, the row is removed and the todo left as it
was. After any other returned failure — a marker left, an unsettled outcome, or
an ineffective attempt following another release — the row keeps what it
records, for the withdrawal run again to recognize what happened.

A withdrawal interrupted while the row exists is completed by running
`instrukt todo remove <slug>` again, which continues from the row without
touching GitHub: any action that arrived on the issue meanwhile, such as a hold
label, does not block or change the withdrawal; once the withdrawal commits the
runner stops reading the withdrawn todo's issue, and if a refusal leaves the
todo live or the todo is later reactivated, the runner's next reflection read
picks up what stayed outstanding. It first records
what the interrupted command did without recording it, and what became of the
resources since: while the row records the branch `pending`, a marker records
the branch deleted at the marker's commit, and whatever branch carries its name
now is left as it is; each worktree is recognized by its git directory, never
at the project's primary checkout nor where git reports it prunable, and acted
on only at its path or where its stage says the withdrawal's own moves can have
put it: being moved, its staging location or inside a directory that took that
location; staged, where it was staged; being moved back, where it was staged or
inside a directory that took its path. Found at its path, its stage records it
not moved, even when it was staged and someone moved it back there, and it is
read and checked there as a worktree the withdrawal has not moved; found
anywhere else there, its stage records it staged at that place, and it is never
taken for released. Until the withdrawal tries to remove a worktree, that is in
every stage but staged, git keeps its git directory for it alone, so the
withdrawal also reads every other worktree git lists: one listed elsewhere with
its git directory was moved there by someone else, even while the withdrawal was
moving it or moving it back, and is left where it is, never moved back, and
leaves the withdrawal. One not staged that git lists nowhere is released only
once git no longer keeps its git directory; a staged one is released once git
lists it neither where it was staged nor at its path and nothing is where it
was staged, whatever git lists elsewhere. Removing a worktree lets git give its
git directory, which git names after the worktree's directory name, to the next
worktree added under that name, wherever it is, so a checkout git lists with
that git directory anywhere but its path or where it was staged, even of the
same commit, is never taken for a staged worktree. The workspace at `workspace_path` is released when
the row records it present and it is gone. A workspace at `workspace_path` holding
files refuses the withdrawal and is named, whatever the row records of it. Without a marker, a branch absent, or recreated at a commit that does
not descend from `branch_head`, is recorded as deleted with the commit the row
holds and a recreated branch is left as it is; a branch that moved on to a
descendant of `branch_head` is recorded at, and deleted against, the commit it
moved to. What the row names as released stays released.

Each worktree is released through git's own worktree commands. It is read
again and checked at its path; a clean worktree still the todo's is moved with
`git worktree move` to its staging location, its stage recording that move
first, and read and checked again where the move put it. Still the todo's and
clean, it is removed there with `git worktree remove`; otherwise it is moved
back to its path, its stage recording that move first. One that holds
uncommitted changes or is locked by then refuses the withdrawal, naming its
path. One whose checkout is no longer the one the row records, or that has the
work branch checked out once that branch is recorded deleted, is no longer the
todo's: it is left at its path and leaves the withdrawal.
Whatever a move returns, git's worktree list is read back and the worktree
recognized by its git directory where that move can have put it, as when a
withdrawal is run again. Listed at its path, the move did not happen: its stage
records it not moved, and a move that returned a failure refuses the
withdrawal with git's reason, having changed nothing. Listed at its staging
location, or inside a directory that appeared there meanwhile, its stage
records it staged at that place before anything else is done there, and it is
released from there, even when the move returned a failure. Otherwise the row
keeps the move recorded and the refusal says where it is could not be
established. A worktree git lists where it is looked for whose git directory
cannot be read, when none listed there is recognized as this one, establishes
nothing: the refusal names where git lists it and git's diagnostic, and the
row keeps what it records. So does a worktree not staged that no worktree git
lists, apart from those it reports prunable, holds while git still keeps its
git directory: its directory is gone, or was moved without git recording
where, and the refusal names
`git worktree repair` and `git worktree prune` as its doors; and a staged one
git no longer lists where it was staged while something is still there, whose
refusal names that place.
A worktree is moved back only to a path nothing occupies: when git lists
another worktree there, or any file or directory is there, such as a checkout
created at the vacated path meanwhile, it is not moved back — git would move it
inside that directory. It stays staged where it is, and the refusal names that
place and says its path is taken; when that place is inside its path, the
refusal names moving it out with `git worktree move` before its path is freed,
rather than freeing the path. After a move back, the worktree is recognized by
its git directory in the same way: listed at its path, it is back and no
longer moved; listed where it was staged, the move back did not happen and it
stays staged there; listed inside a directory that took its path between the
look and the move, its stage records it staged there and the refusal names it;
listed anywhere else with its git directory, someone else moved it there: the
refusal names that place, and the withdrawal run again leaves it there;
when where it is cannot be established, the move back stays recorded and the
refusal says so, with git's diagnostic. A
`git worktree remove` that returns a failure keeps the row, and the refusal
says only what git's list and the filesystem show afterwards: git still listing
it where it was staged, or no longer listing it with the directory still
there or gone, or that this could not be established.
Once a worktree is moved, a git command started afterwards and addressed to its
path, such as `git -C <path> switch`, does not reach it: while the path is
vacant, it finds no worktree there and changes nothing; once a replacement
checkout occupies the path, it acts on that checkout and leaves the moved
worktree untouched. A process whose working directory was already inside it
is not stopped by the move (see Known caveats). A
withdrawal interrupted while it is moving a worktree, has staged it or is
moving it back continues from where it finds it when run again, removing it or
moving it back, with nothing to clean up
by hand unless its path is taken or git stopped inside its own move (see Known
caveats). This holds whatever ref storage the repository uses. A git
observation that fails decides nothing, and neither does a negative answer git
gives together with a diagnostic, such as for an object store it could not
read: the command refuses and the row keeps what it recorded, for the
withdrawal to be run again.

**Review evidence tables** (added in version 50, logically owned by Work,
written in short WAL transactions under `state/writer.lock` with no Git/GitHub
I/O inside transactions):

- **`review_settlements`** — one head-verdict settlement per `(project,
  commit_id)` (`id`, `project`, `commit_id`, `standing` in `stands`,
  `handed_off`, `set_aside`, `cause`, `changed_at`; unique partial index on
  `(project, commit_id) WHERE standing = 'stands'`).
- **`review_versions`** — ordered versions of a settlement (`settlement_id` FK
  with `ON DELETE CASCADE`, `number`, `verdict`, `name` digest, `report`,
  `reviewer`, `entered_by`, `base`, `base_on_canonical`, `request`,
  `unattributed`, `moment`, `recorded_at`, `recorded_on`; primary key
  `(settlement_id, number)`, indexed on `name`).
- **`review_exemptions`** — per-commit no-review exemptions (`project`,
  `commit_id`, `basis`, `declared_by`, `names_session`, `recorded_at`,
  `recorded_on`; primary key `(project, commit_id)`).
- **`review_derived_approvals`** — integration-candidate derived approvals and
  withdrawals, unifying local tick derivations and imported derived approvals
  (`project`, `candidate`, `canonical`, `coverage`, `name`, `moment`,
  `recorded_at`, `withdrawn_at`, `uncovered`, `imported`; primary key
  `(project, candidate)`).
- **`review_publications`** — external bookkeeping of what this computer last
  wrote of a verdict or gate-hold commit status at each GitHub destination
  (`project`, `commit_id`, `destination_kind` in `status` or `pull_review`,
  `pull_request` — `0` for commit status, pull-request number for pull review,
  `verdict`, `name` digest or gate-hold cause, `moment`, `status_state`,
  `status_description`, `review_url`, `written_at`; primary key
  `(project, commit_id, destination_kind, pull_request)`, added in schema
  migration 55). Written only after GitHub accepts or confirms a destination
  (never a pre-effect mirror, `sdlc/policy/state-storage`), deleted for that
  destination when a write failure leaves the outcome unknown (and preserved on
  known-refused or pre-wire failures), read to decide owed writes without
  reading GitHub first (`project/instrukt/spec/feature/work/github-apps`,
  Verdict publication — an absent row triggers a conditional read before
  writing), and retired once its commit or pull request leaves active
  eligibility.

### Runner tables

Owned by the runner and written through its interface, in the same
transactions as the reactions they record. Work invokes that interface for
finalized publication and approval attention committed with their stamps, and
calls the runner's fleet-attention contract inside every change it makes on
this computer to a todo's status, hold or attempts
(`project/instrukt/spec/feature/runner/fleet-attention`).

**History** — retained history is not stored in this database. It lives in the
history store owned by `project/instrukt/spec/feature/runner/history`, which
survives source removal and is never reflected to GitHub or stored centrally.

**`events`** — the local event log, oldest first, and the one local record of
an event. `seq` is a monotone local position, never a transport or occurrence
identity. Rows hold the stable event `id`, `type`, full canonical envelope
including opaque `data`, `logged_at` and optional project association derived
from explicit origin. Platform and unknown origins require no project value.
Locally emitted rows, dead-letter announcements and recorded losses among them,
additionally hold their producer occurrence key, target publication scope,
pending/confirmed publication state and last failure; each round publishes
every pending row again with its occurrence ID as the message identity.
Observed records are distinct from local publication obligations and are not
republished. Confirmed publication records acceptance only, not reaction
completion.

**`event_coordinates`** — the transport coordinates of a logged event: the
endpoint's server, the stream and the stream sequence. One occurrence can have
several.

**Delivery bookkeeping** — `consumer_sources`, `consumer_cursors`,
`handled_events`, `consumer_outcomes`, `event_attempts` and `event_parking` are
dropped by version 47: the stream holds each reader's position, attempts and
repeat protection, and dead letters are held by the dead-letter streams
(`project/instrukt/spec/feature/runner/event-consumers`). The migration refuses
while `event_attempts` or `event_parking` hold rows, naming each count: those are
retries and parkings still in progress, drained by the build that wrote them
before the switch.

**Worker failures and the reachability record** — retired from this database in
version 41: worker failures moved to `state/runner-workers/` outside
`state/writer.lock`, and no reachability record is kept
(`project/instrukt/spec/domain/runner`, Runner background state).


**Wake-loop skipped wake and admission** — retired from this database in version
43 once moved to `state/runner-skipped-wake.json` and
`state/runner-admission.json` outside `state/writer.lock`
(`project/instrukt/spec/domain/runner`, Runner background state).



A `review-presence:<project>` row names the sessions the runtime could not say
about in that project's latest held-candidate derivation
(`project/instrukt/spec/feature/runner/pull-request-review`, Asking a held
candidate's authors). The tick's review pass writes it and removes it on the
first derivation that leaves no session unanswered or finds no held candidate.

The event streams own message payloads, readers' pending messages and
positions, ingress claims and dead letters
(`project/instrukt/spec/feature/runner/event-transport`). These are not
alternate work records or database tables. The streams and SQLite have no
shared transaction.

**`procedure_activations`** — durable acceptance keyed by `(event_id, procedure,
exact_home)`, where home includes kind and slug or platform. Retains immutable
event, accepted identity/attendance/delivery declaration, procedure-read references,
acceptance state and visible failure/outcome. A duplicate key returns its existing
acceptance. Submission failures leave the message unacknowledged; accepted rows precede its acknowledgement. Later runtime handover and entry consumption are separate boundaries under
`project/instrukt/spec/feature/runner/procedure-event-delivery`.

**`procedure_responsibilities`** — continuing procedure/home[/subject] assignments.
Key: `(procedure, exact_home, subject_or_none)`, with typed home and subject
identity, next enqueue position and current session generation. One per-procedure/
home resolution guard covers all its subjects. Generation history retains the
runtime key, native session, execution checkout, system-origin assignment evidence,
initialized role, attendance and interruptibility, and confirmed
terminal/continuation disposition. Human settling does not retire a runtime
standing assignment; later input retains its initialized settings;
a successor adopts current publication. This is assignment bookkeeping, not a
runtime session, transcript or lifecycle store. Conflicting semantic-key evidence or uncertain
observation cannot advance the generation.

**`procedure_generations`** — retired standing assignment evidence keyed by
responsibility and generation, retaining native identity, key, initialized
declaration, immutable start request and confirmed closure observation. Retirement
and successor admission commit together. A successor's pre-creation marker proves
that no creation had begun before that decision. The current responsibility
retains its last observed activation position, so close alone suspends old work;
a later activation can admit a home successor.

**`standing_deliveries`** — one durable procedure-event record per activation.
Key: `(event_id, procedure, exact_home)`, referencing `procedure_activations`.
Retains responsibility key, ordered enqueue position, immutable envelope,
accepted declaration, pending/selected/delivered/failed state, selected boundary,
target generation/session, input identity, handover outcome/time, entry-consumption evidence and visible failure evidence.
Uniqueness is by activation, never `(consumer, seq)`; local sequence and transport
coordinates are accounting references only. The initial row exists before
runtime startup. Selection records one oldest pending event or an ordered
snapshot, leaving unselected rows pending. Runtime acceptance of selected data
records handover; queued entry consumption remains separate. A content-free
wake alone marks no event handed over. Retryable pre-handover
failures retain pending work; terminal failure remains distinct and visible.

Commit the runtime target before dispatch. Failed or interrupted send retries
that same target without a replacement. Confirmed session closure is a separate
continuation decision: under the responsibility guard, retain undelivered work
through suspension and transfer it only to an eligible resumed session or
confirmed successor. Retain delivered activation identities to suppress repeats;
a crash after external handoff but before commit can still repeat data. No
second SQLite-cursor scheduler independently executes these rows.

Manual standing-entry reservations live with their guarded responsibility and
generation. They retain the reserving caller, token, initialized assignment,
key, native session when bound and any no-start proof/confirmation. Event-driven
activation waits on an unresolved manual reservation; it never adopts its unknown
session or initiates a competing generation. These record-only reservations
are distinct from instrukt-owned `runtime_starts`.

**`runtime_inputs`** — durable inputs to a native target session, shared across
procedure events (including NATS-delivered `runner.review_decision_needed`
events), approvals, GitHub todo mentions (`kind = 'github_mention'`), and
runner-owned recovery inputs. Key: `(runtime, session, input_id)`. Retains
intent (`asap` or `entry`), entry kind (`event`, `approval`, `github_mention`,
or `recovery`), source and arrival timestamps, ordered item references and
immutable selected content, pending/selected/accepted/entered/failed outcome,
`dispatch_command_id` (indexed nullable column added by schema migration v49
and populated for `github_mention` deliveries: reused across uncertain-send
retries for runtime receipt deduplication, freshly minted and persisted
alongside a rotated envelope boundary token in `selected_content` on
interrupted-turn replays and on runtime-reported previously-rejected command
identities so the runtime accepts the new turn and observation never
false-matches the prior interrupted run, correlating 1-to-1 with the runtime's
observed active-turn input identity for turn-provenance checks, while
`input_id` = `github-mention:<todo_id>:<comment_key>` and `assignment` carry
immutable mention provenance metadata; partial index
`runtime_inputs_github_mention_id` on `(input_id) WHERE kind = 'github_mention'`
added by v49 supports lock-free cross-session waking deduplication
(`state != 'failed' OR accepted_at IS NOT NULL OR entered_run IS NOT NULL`) and
lock-free earlier-cited mention admission
(`state IN ('accepted', 'entered') OR accepted_at IS NOT NULL OR entered_run IS NOT NULL`)
without any separate per-comment receipt table), native message identity when
available, acceptance and entry evidence with its runtime source and
observation time, and last failure. Each item retains its own source identity;
event entries are always supplied as a bounded ordered batch (while each
`github_mention` entry is delivered alone as a single-entry turn). One waiting
accepted message per target is permitted. A selected or uncertain send reserves
that slot too, so concurrent senders cannot exceed it. New items stay pending;
verified consumption normally clears the slot. Evidence retains the runtime
capability, native reference, source and observation time; unknown/unsupported
evidence leaves the slot occupied, rather than fabricating a transcript or run
id, until `INPUT_WAIT_BOUND`: then the input is `unconfirmed` (outcome unknown,
never sent again) and the slot is released. An item larger than the delivery
limit on its own is `set_aside` and later items proceed. Session-addressed
`event` inputs with no standing responsibility (`NOT EXISTS` in
`standing_deliveries`) are batched separately from standing/approval inputs:
when their target session is confirmed `gone` or succeeded by a new generation,
waiting (`selected` or `accepted`) batches close as `unconfirmed` (`waiting=0`)
and ungrouped `pending` rows close as `set_aside` (with digest compaction),
surfacing under `set_aside` / `input_findings` in `instrukt events status`. The
runner compacts set-aside payloads and mirrored standing envelopes to a digest
as soon as it records that disposition. Identity and failure metadata suppress
replay for seven days (`SET_ASIDE_RETENTION`) from the input's arrival or the
activation's acceptance. On a wake after the bound, the runner settles any
dependent standing or approval record before retiring the input and its
set-aside mirrors in the same transaction. An input with an unsettled reference
is retained. Status reports the retained count and up to
`SET_ASIDE_STATUS_LIMIT` recent set-aside findings. Wake requests coalesce per
target.
Only-at-entry selection rechecks idleness before handover. Runtime calls run
outside transactions; the fixed target and selected input commit before send.
A lost acknowledgement can repeat input and remains distinguishable from
confirmed acceptance. Domain completion is not an input state.

Native children have no observation/parent-wake table. `session_bindings`
retains reservation, native child identity, role/workspace facts and release
history. Their native parent link, status delivery and ending belong to the
runtime. The reservation records any proof/confirmation permitting a retry of
an unstarted native attempt; no `runtime_starts` marker or project-list absence
resolves that native attempt.

**`approval_attention`** — attention retained with an applied decision. Key:
`(todo_id, decision_sequence)`. Retains the decision's source identity, gate,
attribution and evidence, target claim/session when live, referenced input item
and pending/accepted/no-live-claim outcome. Creation commits with the decision;
retry revalidates the claim and never revives or starts an orchestrator. A known
absent claimant records `no-live-claim`; observation failure stays pending.
Replayed decision intake reuses the decision and its attention record. These
rows are local runtime delivery bookkeeping, not reflected approval evidence.

**`review_asks`** — dropped by version 50; author asks travel through the event
log and NATS JetStream as `runner.review_decision_needed`
(`project/instrukt/spec/feature/runner/pull-request-review`). Before deleting
retired `review_ask` and `verdict` rows from `runtime_inputs`, version 50
migrates any pre-v50 mixed delivery group whose leader (`input_id = group_id`)
is a retired row so its earliest surviving member (`event`, `approval`,
`github_mention`, or `recovery`) inherits the group's `selected_content`,
`waiting` slot, `retry_blocked` flag, acceptance/entry evidence, and `group_id`
without violating `runtime_input_waiting` or stranding surviving active inputs.
<!-- planned-change:platform-mcp-sign-in -->
**MCP sign-in tables** — what signing in to a company's MCP servers keeps,
under `project/instrukt/spec/feature/runner/mcp-access`. A person is their
email address in lower case. These tables hold credentials; they are written
to no file other than this database, and their values appear in no log,
status or recorded cause. Every stored credential column in this database —
`mcp_logins.access_token`, `mcp_logins.refresh_token`,
`mcp_registrations.client_secret`, and `mcp_sign_ins.code_verifier` — is
encrypted at rest before SQLite writes it using authenticated encryption
(`AES-256-GCM`, fresh 96-bit random nonce per write, encoded as
`enc:v1:<base64url-no-pad(nonce || ciphertext || tag)>`) with length-prefixed
Associated Authenticated Data binding the table name, column name, and
canonical row primary key. The 256-bit key (`INSTRUKT_STATE_KEY`, 64 hex
characters) lives outside this database in machine-local
`<selected INSTRUKT_HOME>/secrets.env`
(`project/instrukt/spec/feature/configuration/owned-files`), never in SQLite
or any company home. Key loading/provisioning and encryption run outside
`state/writer.lock` (or in memory using a pre-loaded key during migration and
compare-and-swap renewal) so runtime credential encryption adds zero SQLite
lock waits or busy timeouts. On schema 56 or newer, any non-`NULL` value in an
encrypted column lacking the `enc:v1:` envelope, failing AEAD or AAD
verification, or read without a valid 256-bit `INSTRUKT_STATE_KEY` fails
closed without disclosing ciphertext or key material.
<!-- change:platform-mcp-sign-in -->

**MCP sign-in tables** — The login owner in
`project/instrukt/spec/domain/runner` supplies the same `(company, person)`
pair for generations, logins and pending sign-ins. Both fields are empty
strings for the machine operator. For a company speaker they hold the
company slug and the lower-case email address. Token encryption authenticates
that pair together with the server. Sharing a client registration never
merges those keys.

These tables hold credentials. They are written to no file other than this
database, and their values appear in no log, status or recorded cause.
Every stored credential column in this database —
`mcp_logins.access_token`, `mcp_logins.refresh_token`,
`mcp_registrations.client_secret`, and `mcp_sign_ins.code_verifier` — is
encrypted at rest before SQLite writes it using authenticated encryption
(`AES-256-GCM`, fresh 96-bit random nonce per write, encoded as
`enc:v1:<base64url-no-pad(nonce || ciphertext || tag)>`) with length-prefixed
Associated Authenticated Data binding the table name, column name, and
canonical row primary key. The 256-bit key (`INSTRUKT_STATE_KEY`, 64 hex
characters) lives outside this database in machine-local
`<selected INSTRUKT_HOME>/secrets.env`
(`project/instrukt/spec/feature/configuration/owned-files`), never in SQLite
or any company home. Key loading/provisioning and encryption run outside
`state/writer.lock` (or in memory using a pre-loaded key during migration and
compare-and-swap renewal) so runtime credential encryption adds zero SQLite
lock waits or busy timeouts. On schema 56 or newer, any non-`NULL` value in an
encrypted column lacking the `enc:v1:` envelope, failing AEAD or AAD
verification, or read without a valid 256-bit `INSTRUKT_STATE_KEY` fails
closed without disclosing ciphertext or key material.
<!-- /planned-change:platform-mcp-sign-in -->

**`mcp_registrations`** — one registration of a client. Key: `return_id`.

<!-- planned-change:platform-mcp-sign-in -->
| Column | Meaning |
| --- | --- |
| `company`, `server`, `issuer` | The company home, the server and the authorization server it was made for; `company` and `server` are `NULL` for a host-level shared OAuth client (`mcp_clients.<name>`), which shares one `return_id` across every company referencing it. |
| `host_client` | The global `mcp_clients.<name>` key for a shared host client registration; `NULL` for a company-scoped registration. |
| `declared` | `1` for a client declared under `sign_in.client` or global `mcp_clients.<name>`, whose secret is read from its owning secrets file; `0` for a client instrukt registered dynamically. |
| `client_id` | The client's identifier, for a declared client as it was declared when the registration was made. |
| `client_secret`, `secret_digest` | A dynamically registered confidential client's secret encrypted at rest (`enc:v1:...`, AAD bound to `return_id`), `NULL` for a public client and for a declared one; for a declared client the SHA-256 digest of its secret, `NULL` when it has none. |
| `return_address` | The return address the client was registered with. |
| `signed_return` | For a dynamic registration, whether it permits the signed return: `1` when it asked for the `code id_token` response type and the answer granted it, `0` when it asked and the answer did not, `NULL` when it did not ask. `NULL` for a declared client, whose declaration states it (`project/instrukt/spec/feature/runner/mcp-access`, Declaration). |
| `registered_at`, `retired_at` | When it was made, and when a newer registration replaced it; `NULL` while current. |
<!-- change:platform-mcp-sign-in -->
| Column | Meaning |
| --- | --- |
| `company`, `server`, `issuer` | The company and server for a local registration and the authorization server it belongs to. A host registration has `NULL` company and server and one `return_id` shared by all machine and company declarations referencing that client. |
| `host_client` | The global `mcp_clients.<name>` key for a shared host client registration; `NULL` for a company-scoped registration. |
| `declared` | `1` for a client declared under `sign_in.client` or global `mcp_clients.<name>`, whose secret is read from its owning secrets file; `0` for a client instrukt registered dynamically. |
| `client_id` | The client's identifier, for a declared client as it was declared when the registration was made. |
| `client_secret`, `secret_digest` | A dynamically registered confidential client's secret encrypted at rest (`enc:v1:...`, AAD bound to `return_id`), `NULL` for a public client and for a declared one; for a declared client the SHA-256 digest of its secret, `NULL` when it has none. |
| `return_address` | The return address the client was registered with. |
| `signed_return` | For a dynamic registration, whether it permits the signed return: `1` when it asked for the `code id_token` response type and the answer granted it, `0` when it asked and the answer did not, `NULL` when it did not ask. `NULL` for a declared client, whose declaration states it (`project/instrukt/spec/feature/runner/mcp-access`, Declaration). |
| `registered_at`, `retired_at` | When it was made, and when a newer registration replaced it; `NULL` while current. |
<!-- /planned-change:platform-mcp-sign-in -->

**`company_issuers`** — dropped by version 46.

<!-- planned-change:platform-mcp-sign-in -->
**`mcp_generations`** — Key: `(company, person, server)`. Column:
`generation`, raised by every removal of that person's login or open sign-ins
for that server.
<!-- change:platform-mcp-sign-in -->
**`mcp_generations`** — The `generation` watermark for `(company, person, server)`
advances on removal and survives deletion of the login.
<!-- /planned-change:platform-mcp-sign-in -->

**`mcp_logins`** — one signed-in login. Key: `(company, person, server)`.

<!-- planned-change:platform-mcp-sign-in -->
| Column | Meaning |
| --- | --- |
| `resource` | The server's `url` the login was issued for. |
| `subject` | The OpenID Connect `sub` recorded at sign-in; `NULL` with a declared identity request. |
| `return_id` | The registration it was issued to (`mcp_registrations.return_id`, naming its authorization server and client). |
| `access_token`, `expires_at` | The access token encrypted at rest (`enc:v1:...`, AAD bound to `(company, person, server)`) and when it runs out; `expires_at` is `NULL` when the server gave no lifetime, which means unknown. |
| `checked` | `1` once who the access token identifies as has been confirmed; `0` while a renewed access token waits for that check, during which it is not used. |
| `refresh_token` | The refresh token encrypted at rest (`enc:v1:...`, AAD bound to `(company, person, server)`); `NULL` when the server issued none. |
| `scopes` | The scopes granted, as the server gave them. |
| `signed_in_at`, `renewed_at` | When the person signed in, and when instrukt last renewed it. |
| `renewing_until` | While a renewal runs, when its claim lapses; `NULL` otherwise. |
<!-- change:platform-mcp-sign-in -->
| Column | Meaning |
| --- | --- |
| `resource` | The server's `url` the login was issued for. |
| `subject` | The verified OpenID Connect `sub` when available, otherwise `NULL`. It identifies the provider account independently of the local login key. |
| `return_id` | The registration it was issued to (`mcp_registrations.return_id`, naming its authorization server and client). |
| `access_token`, `expires_at` | The access token encrypted at rest (`enc:v1:...`, AAD bound to `(company, person, server)`) and when it runs out; `expires_at` is `NULL` when the server gave no lifetime, which means unknown. |
| `checked` | `1` when the token has passed the checks for its login owner under `project/instrukt/spec/feature/runner/mcp-access`. An accepted machine token has this value on storage. `0` keeps a renewed company token unusable pending its identity check. |
| `refresh_token` | The refresh token encrypted at rest (`enc:v1:...`, AAD bound to `(company, person, server)`); `NULL` when the server issued none. |
| `scopes` | The scopes granted, as the server gave them. |
| `signed_in_at`, `renewed_at` | When the person signed in, and when instrukt last renewed it. |
| `renewing_until` | While a renewal runs, when its claim lapses; `NULL` otherwise. |
<!-- /planned-change:platform-mcp-sign-in -->

**`mcp_sign_ins`** — one sign-in. Key: `state_digest`, the SHA-256 digest of
the state. At most one row per company, person and server is `open` or
`exchanging`.

<!-- planned-change:platform-mcp-sign-in -->
| Column | Meaning |
| --- | --- |
| `company`, `person`, `server` | Whose sign-in it is, and to which server. |
| `return_id`, `resource`, `scopes` | The registration it uses, and what the link asked for. |
| `generation` | The generation of that company, person and server when it was made. |
| `connector`, `conversation`, `message`, `recipient` | The addressed message whose call started it, and the person's identity on that connector, to whom its direct messages go. |
| `issuer_proof`, `issuer` | How a return of the sign-in must show the authorization server that issued its code, decided when it started (`project/instrukt/spec/feature/runner/mcp-access`, The return path and the issuer): `named_return` (`iss` on the return, the query), `accepted` (the operator's acceptance, the query) or `signed_return` (the signed return, the fragment); and that authorization server's issuer. Set on every sign-in that is open or being exchanged. |
| `key_set`, `id_token_algorithms` | For a sign-in that takes a signed return, the address of the key set its issuer's metadata named when it started and the space-separated algorithms that metadata listed for ID tokens that qualify under `project/instrukt/spec/feature/runner/mcp-access` (The signed return); `NULL` otherwise. |
| `code_verifier`, `nonce` | The PKCE verifier encrypted at rest (`enc:v1:...`, AAD bound to `state_digest`) and, for an OpenID Connect sign-in or one that takes a signed return, the nonce; `NULL` once it is closed. |
| `link` | The link while the connector has not accepted it; `NULL` afterwards. |
| `created_at`, `expires_at` | When it was made, and ten minutes after. |
| `state` | `open`; `exchanging`, its return claimed; or closed: `completed`, `declined`, `refused`, `failed`, `undelivered`, `expired` or `cancelled`. |
| `link_sent_at`, `told_at` | When the connector accepted the link, and the closing direct message; `NULL` while outstanding. |
| `closed_at` | When it closed; `NULL` while `open` or `exchanging`. |
| `failure` | The cause of its last failed step, without any value of the sign-in; `NULL` once that step succeeds. |
<!-- change:platform-mcp-sign-in -->
| Column | Meaning |
| --- | --- |
| `company`, `person`, `server` | Whose sign-in it is, and to which server. |
| `return_id`, `resource`, `scopes` | The registration it uses, and what the link asked for. |
| `generation` | The generation of that company, person and server when it was made. |
| `connector`, `conversation`, `message`, `recipient` | The originating company message and the speaker's connector identity. All four are empty strings for the machine operator. |
| `issuer_proof`, `issuer` | How a return of the sign-in must show the authorization server that issued its code, decided when it started (`project/instrukt/spec/feature/runner/mcp-access`, The return path and the issuer): `named_return` (`iss` on the return, the query), `accepted` (the operator's acceptance, the query) or `signed_return` (the signed return, the fragment); and that authorization server's issuer. Set on every sign-in that is open or being exchanged. |
| `key_set`, `id_token_algorithms` | For a sign-in that takes a signed return, the address of the key set its issuer's metadata named when it started and the space-separated algorithms that metadata listed for ID tokens that qualify under `project/instrukt/spec/feature/runner/mcp-access` (The signed return); `NULL` otherwise. |
| `code_verifier`, `nonce` | The PKCE verifier encrypted at rest (`enc:v1:...`, AAD bound to `state_digest`) and, for an OpenID Connect sign-in or one that takes a signed return, the nonce; `NULL` once it is closed. |
| `link` | The company link until the connector accepts it. Always `NULL` for the machine operator. |
| `created_at`, `expires_at` | When it was made, and ten minutes after. |
| `state` | `open`; `exchanging`, its return claimed; or closed: `completed`, `declined`, `refused`, `failed`, `undelivered`, `expired` or `cancelled`. |
| `link_sent_at`, `told_at` | When the connector accepted the link and closing message respectively. `NULL` while outstanding and for all machine sign-ins. |
| `closed_at` | When it closed; `NULL` while `open` or `exchanging`. |
| `failure` | The cause of its last failed step, without any value of the sign-in; `NULL` once that step succeeds. |
<!-- /planned-change:platform-mcp-sign-in -->

<!-- planned-change:platform-mcp-sign-in -->
**`mcp_sign_in_waiters`** — the calls waiting on a sign-in. Key:
`(state_digest, waiter)`. Column: `waiting_until`, the end of that call's own
wait. A call removes only its own row when it stops waiting.

A sign-in and the call that starts it, with its waiter row, are written in one
transaction, only when the generation the start captured is still current. Claiming a return moves the sign-in from `open` to `exchanging`
in one transaction before anything is sent to the authorization server. A
sign-in's `completed` state and its login are written in one transaction,
only when its generation is still current; it reads the waiter rows to decide
whether waiting calls take the login or the person is told to ask again. A
renewal writes its new access token, lifetime and refresh token in one
transaction, only when the generation is unchanged. A removal raises the
generation, deletes the login and cancels the sign-ins that are open or being
exchanged in one transaction.
<!-- change:platform-mcp-sign-in -->
**`mcp_sign_in_waiters`** — Only company calls wait. Each owns one
`(state_digest, waiter)` row with its deadline in `waiting_until` and
removes only its own row when it stops waiting.

A start checks the captured generation and current registration and writes
the sign-in and any initial waiter in one transaction. A change to a host
registration's return address cancels its pending machine sign-ins in the
same transaction. Claiming a return moves an unexpired `open` row to
`exchanging` before code exchange. Completion installs the login and
closes that row atomically while it is still exchanging under the same
generation and active registration. Only company completion consults the
waiters to decide whether to tell the speaker to ask again.

A renewal replaces the tokens and lifetime together while it still holds
the claim on the same login and generation. Removal advances the generation,
deletes the login and cancels open and exchanging sign-ins for the selected
key in one transaction.
<!-- /planned-change:platform-mcp-sign-in -->

**`request_validators`** — runner-owned conditional-request validators. Key:
`(project, request)`, `etag`, `body` (the cached answer an unchanged `304`
reuses for CI polling and review observation/recognition reads — and that
review recognition reuses on any non-sweep round for eligible heads that no
GitHub change names, without issuing a GitHub request — or `''` for ETag-only
GitHub-mention and co-review surface reads). GitHub-mention surface validators use the `mentions:` key prefix
(`MENTIONS_PREFIX`, `mentions:<todo_id>:<surface_kind>:<target_number>`),
co-review surface validators use the `coreview:` key prefix (`COREVIEW_PREFIX`,
`coreview:<pull_request>:<surface_kind>`), and review observation/recognition
validators use the `review:` key prefix (`REVIEW_PREFIX`), all accessed
exclusively through runner's unified `RequestValidators` contract, while CI
polling excludes `mentions:`, `coreview:`, and `review:` prefixes via literal
prefix checks. Mention validator entries are pruned transactionally with todo
delivery, withdrawal completion, purge, `forget_etag`, reactivation, and
target-number changes; co-review and review validator entries are pruned by
prefix as active pull requests and heads change.

**`poll_deferrals`** — per project, the earliest time the next poll of a
source may run, from `X-Poll-Interval` or an App-issuance retry boundary. Key:
`project`. Nullable `cause` retains an issuance failure independently of cached
CI responses; successful observation clears it. Credential failure never selects
an anonymous observation path. Database migration 14 adds this column while
preserving existing validator bodies and retry deadlines.

**`watched_refs`** — the last observation of each watched ref. Key:
`(project, remote, ref)`. Columns: `project`, `remote`, `ref`, `revision`,
`observed_at`.

**`input_waits`** — the runner's record of each claim-holding session's waits
for input on a todo. Key: `(project, todo_id, session)`. Columns: `project`,
`todo_id`, `session`, `wait` (the number of the latest wait, counted from one)
and `waiting`. A newly observed wait increments `wait`; observing the session
not waiting clears `waiting`. The row outlives the release of the execution
claim, so a retained session that takes the todo up again continues its
count; it is removed with the todo's other rows.

**`attention_episodes`** — each project's open attention episode. Key:
`project`. Columns: `project` and `opened_by`, the occurrence identity of the
condition that opened it. A row exists only while the episode is open and is
removed when its end is appended.

The migration that adds both tables starts them empty.

**`executions`** — the runner-owned orchestrator or task execution currently
watched for each todo. Key: `(project, todo_id, role)`. Columns are `project`,
`todo_id`, `role`, `session`, `workflow_state`, `recovery_sent` and
`anomaly_raised`. Work's session bindings retain the authoritative attempt,
key and occurrence. Native child attempts are retained only by work; they
are not runner-observed executions.

Runtime observations retain each available activity timestamp with its meaning
and native provenance. Missing native activity time is `NULL`; local observation
time is separate and never substitutes for last activity. Acceptance, consumption
and initialized-assignment evidence are explicit adapter capabilities, with
unknown/unsupported outcomes instead of synthesized conversations or run ids.
The adapter is always selected by `runner.runtime`.

**`runtime_bindings`** — runner-owned authoritative current object identity,
scoped to computer/runtime/endpoint and keyed by `(runtime, semantic_key)`.
The row retains generation, fixed native start key/thread ID, native project,
captured request (including resolved model/modes and resolution source), checkout,
worktree/branch/base, display title and acceptance. Identity/request are durable
before native mutation. Retry replays them; acceptance commits with owner-local
work facts and opening receipt. Titles neither establish identity nor rebuild rows. A legacy binding whose
original request is unknown keeps that request unknown and stores its observed
native mode pair in nullable `legacy_modes`; known requests carry the pair only
in their request. Retired history preserves either form.

**`runtime_generations`** — runner-owned append-only retired-generation evidence,
including native identities, immutable request/selection/placement, acceptance and
replacement lineage. One current binding stays separate from history. Historical
assignment lookup joins the retired native ID to its retained owner role-attempt
or conversation facts; it never selects that ID as a current worker. This
reference does not recreate owner facts after their own retention removes them. Migration
preserves legacy bindings and external effects; joins missing IDs only from
existing company, standing and work owner records, refusing contradictory IDs.
A legacy unresolved start without a recoverable native ID refuses the entire
migration atomically. Release preparation inventories an authorized copy and
settles those starts using the old version. Explicitly proven unstarted legacy
requests can receive their first fixed-key reservation. Only after every old row
is accounted for is the active `runtime_starts` table removed; resolution-only
information remains inert audit evidence. No continuing retry-permission state
or operator start-resolution subsystem remains.



**`manual_standing_reservations`** — runner-owned reservation keyed by standing
responsibility. The request can retain one native ID observed for the reserved
key, even before binding succeeds. Confirmation of no start clears that
observation after native verification. Binding clears it when the session is
recorded. Explicit replacement retires the reservation in the same transaction
that stages the successor.

**`runtime_key_locks`** — one starter/deliverer per runtime and exact key.
Key: `(runtime, semantic_key)`.

| Column | Meaning |
| --- | --- |
| `runtime`, `semantic_key`, `project` | Adapter, semantic key and execution scope; project is nullable for platform, whose registered checkout is retained with the standing assignment. |
| `owner` | Owning invocation token, including operational start resolution; `NULL` when released. |
| `acquired_at` | Acquisition time for diagnosis; elapsed time permits no new start. |

Acquisition writes the row under the writer lock after acquiring an OS lock
for this exact runtime and key. Only that owner performs the list/start/send
sequence and releases the row. No transaction spans a runtime command. A
successor holding the same key's OS lock can recover its ownership row while
preserving captured current-generation identity and request. Every instrukt-owned start and wake,
including lane orchestrators and task occurrences, uses this table. Native
worker attempts do not enter this keyed-discovery table.

The old active start journal is removed after migration 29 accounts for its effect
evidence in current bindings and immutable generation history.

**`task_failures`** — tasks held after a firing recorded `error`, and whether
the developer was notified. Key: `(project, todo_id)`. Columns: `project`,
`todo_id`, `session`, `notified`, `occurrence` (the failed run the hold was
set for).

**`wakeups`** — one row: `last_at`, the last wake-up, and `last_sweep_at`
(added in schema migration 55; nullable RFC 3339 UTC timestamp of this
computer's last completed GitHub source sweep, `NULL` before any sweep
completes; `project/instrukt/spec/domain/runner`, Change notices and the
sweep).

**`outside_call_counts`** — runner-owned authoritative per-home outside-call
counts (`project/instrukt/spec/domain/runner`, Outside call count;
`project/instrukt/design/architecture/outside-gate`, Counting calls; added in
schema migration 55). Key: `(hour_utc, service, scope, resource, caller,
charged)`.

| Column | Meaning |
| --- | --- |
| `hour_utc` | Hour bucket as RFC 3339 UTC truncated to the hour (`YYYY-MM-DDTHH:00:00Z`). |
| `service` | Outside service name (e.g. `github`, `github-app`, `slack`, `s3`, `llm`, `mcp`, `self-update`). |
| `scope` | Allowance scope key (such as API origin or account/bucket scope). |
| `resource` | Rate-limit resource reported by the service (e.g. `core`, `graphql`), or empty string when unnamed. |
| `caller` | Stable caller identity (runner loop/pass name or CLI command path). |
| `charged` | `1` when charged against the service's allowance, `0` when free under the service's documented rule (e.g. GitHub `304 Not Modified`). |
| `count` | Positive integer request count accumulated for that bucket and tuple. |

Rows are added in one short transaction under `state/writer.lock` per hand-over
(at the end of each runner pass and when a one-shot command exits, never
spanning network I/O). Hours older than seven days are pruned in the same
hand-over transaction.

**`outside_allowance_marks`** — runner-owned authoritative nearing-end marks
for outside-service allowances (`project/instrukt/spec/domain/runner`, Outside
call count; `project/instrukt/spec/feature/runner/anomaly-notification`; added
in schema migration 55). Key: `(service, scope, resource, reset_at)`.

| Column | Meaning |
| --- | --- |
| `service`, `scope`, `resource` | Allowance coordinates matching `outside_call_counts`. |
| `reset_at` | RFC 3339 UTC timestamp when the service's allowance window resets. |
| `limit_total` | Service-reported allowance limit for the window. |
| `remaining` | Lowest service-reported remaining count observed in the window. |
| `trigger_caller` | Caller whose request received the nearing-end answer (`remaining * 5 <= limit_total`). |
| `marked_at` | RFC 3339 UTC timestamp when the mark was recorded or updated. |
| `notified_at` | RFC 3339 UTC timestamp when `runner.notify` was sent for this window; `NULL` until notified (at most once per allowance and window). |

Marks for ended windows past the seven-day retention horizon are pruned during
count hand-over.

**`read_heads`** — runner-owned external bookkeeping of the Git head last read
on GitHub (or, for a company knowledge proposal, opened or checked as unmet)
per project and Git-observed subject (`project/instrukt/spec/domain/runner`,
Change notices and the sweep; added in schema migration 55). Key:
`(project, subject_kind, subject_key)`.

| Column | Meaning |
| --- | --- |
| `project` | Project slug. |
| `subject_kind` | Closed subject kind: `candidate`, `canonical`, `dependency`, or `proposal`. |
| `subject_key` | Empty string for `candidate` and `canonical`; branch name for `dependency` and `proposal`. |
| `head` | Full 40-character commit SHA whose GitHub read (or proposal opening or unmet readiness check) last finished. |
| `observed_at` | RFC 3339 UTC timestamp when that read, opening, or readiness check finished. |

Rows are written in one short transaction under `state/writer.lock` after the
GitHub read (or proposal opening or unmet readiness check) finishes, never
spanning network I/O. One row exists per subject Git observation currently
finds; rows for subjects Git observation no longer finds (candidate promoted or
replaced, dependency branch deleted, proposal merged or closed) are removed.

**`worktree_submissions`** — runner-owned active ad-hoc worktree submissions
on this computer (`project/instrukt/spec/feature/runner/worktree-submission`,
added by schema migration 48). Key: `(project, worktree)`, where `worktree` is
the canonicalized linked worktree path.

| Column | Meaning |
| --- | --- |
| `project`, `worktree` | Registered project slug and canonicalized linked worktree path. |
| `submission_id` | Fresh 32-character lowercase hex identity generated per admitted `instrukt repo submit`. |
| `branch` | Checked-out non-canonical local branch name at submission time. |
| `head` | Exact submitted commit SHA. |
| `session` | Submitting `<runtime>:<id>` session reference when resolved; `NULL` when unresolved. |
| `submitted_at` | RFC 3339 UTC timestamp when `instrukt repo submit` committed. |

`instrukt repo submit` upserts `(project, worktree)` (superseding any prior
active row in place with a fresh `submission_id`) and appends the corresponding
`runner.worktree_submitted` row into `events` in the same SQLite transaction
under `state/writer.lock` (`project/instrukt/design/architecture/homes`).
Background worktree reclamation reads active rows lock-free, executes all git,
runtime, filesystem, and remote operations outside `state/writer.lock` under
`state/ad-hoc-release.lock`, and retires a settled post-merge submission via a
single conditional `DELETE` matching `(project, worktree, submission_id)` so a
concurrent newer re-submission is never clobbered.

### Conversation tables

Owned by the company context and written only through its code in short
transactions under `state/writer.lock` strictly outside external network I/O;
no other context reads them, and other contexts obtain conversation facts
through that context's published contracts
(`project/instrukt/spec/domain/company`). Inbound queuing, deduplication, and
failed-turn retry timing live on the local NATS JetStream conversation stream
(`INSTRUKT_CONVERSATIONS`,
`project/instrukt/spec/feature/runner/event-transport`), and refusal dedupe and
outage-notice intervals live ephemerally in runner process memory. Only the
four minimal restart-surviving tables below remain in `state/instrukt.db`
(`sdlc/policy/state-storage`). A conversation's address is
`(company, connector, conversation)`.

**`connected_conversations`** — authoritative conversation-to-session bindings
(nature: authoritative operational state; loss cost: orphans active bindings;
scope: per-home, bounded by active company conversations). Key: the address
(`(company, connector, conversation)`, with `conversation = ''` for the shared
standing session of a `session_scope: company` connector).

| Column | Meaning |
| --- | --- |
| `semantic_key` | The key its one session is started and woken by (`instrukt:conversation:<company>:<connector>:<conversation>` for `conversation` scope; `instrukt:conversation:<company>:<connector>` for `company` scope). |
| `role` | The role recorded from the connector declaration when the binding was created (default `'company-agent'`); caller assignment lookup reads this column to grant the connector's role. |
| `session_scope` | `'conversation'` (default) or `'company'`. |
| `needs_explicit_rollover` | Boolean (`0` or `1`, default `0`). Set to `1` by migration 45 for live pre-upgrade `turn_output` bindings; cleared to `0` atomically once a successor generation carrying the freshly rendered explicit-frontstage opening brief is adopted (either via present-idle rollover or via terminal-presence `Absent`/`Archived` succession). |
| `turns_pruned` | Boolean (`0` or `1`, default `0`, added by schema migration 51). Set to `1` once retention prunes any settled `conversation_turns` row for this binding so `ColdMembership` returns `Unavailable` rather than falsely returning `NotMember` for a pruned earlier turn. |
| `opening`, `opening_conversation`, `request` | The addressed message (and its originating conversation when `session_scope = 'company'`) whose delivery starts the session, and the captured opening `RuntimeStart` request (which embeds the framed opening brief/message for idempotent keyed start replay and opening-turn `ColdMembership` attribution). |
| `session` | The bound session; `NULL` until a start is bound. |
| `display_title` | Readable title captured for the session. |
| `failure` | Cause of a live observation failure or a blocked bound session, with its recovery door where applicable. Cleared when work can resume. |

**`conversation_turns`** — minimal restart-surviving active-turn speaker
correlation, retry/attempt disambiguation, post-effect reply settlement, and
cold-history input membership (added by schema migration 51; nature:
authoritative operational state for unsettled turns (`settled_at IS NULL`) and
bounded history attribution for settled turns (`settled_at IS NOT NULL`); loss
cost: breaks cross-process active-speaker resolution, restart turn
re-attachment, and company cold-history membership; scope: per-home, carrying
zero raw message body text or credentials; bound & retirement: active unsettled
rows are bounded by consumer `max_ack_pending` and never pruned by retention;
settled rows are bounded to 30 days after `settled_at` — exceeding the 7-day
status failure window — and at most 1,000 settled rows per binding, pruned in
bounded batches of up to 100 rows per periodic runner maintenance pass oldest
`settled_at` first while setting `connected_conversations.turns_pruned = 1`,
and pruned when a connector or company is removed). Key: `(company, connector,
conversation, message)`.

| Column | Meaning |
| --- | --- |
| `dispatch_command_id` | Deterministic runtime input command identity persisted immediately before runtime dispatch (reused on `attempt_status = 'dispatched'` crash/restart redelivery; rotated to a fresh identity on `attempt_status = 'retry_pending'` confirmed failed-turn retry). Matched lock-free by `instrukt mcp`, `post-commit` proposals, `instrukt company reply`, and `instrukt company status` against `RuntimeAdapter::read_state`'s `active_turn.input_id`. |
| `attempt_status` | Lifecycle state of the current attempt: `'dispatched'` (written before `send_input`; redelivery after restart reuses `dispatch_command_id` and re-attaches via `read_state`), `'retry_pending'` (written only once `read_state` confirms the prior turn failed without an explicit reply while retries remain, right before returning delayed `AckKind::Nak`; next JetStream delivery mints a fresh `dispatch_command_id` and `boundary`), or `'settled'` (terminal settlement completed; any duplicate delivery acknowledges immediately). |
| `retry_count` | Non-negative integer (`DEFAULT 0`) incremented each time a confirmed failed turn transitions to `'retry_pending'` (backfilled from `conversation_messages.failed_turns` by migration 51). Preserves `ColdMembership`'s `complete: input.is_some() && retry_count == 0` check so retried turns whose earlier attempt input was overwritten never misclassify attempt 1 as `NotMember`. |
| `boundary` | Framing boundary token for the current dispatched attempt, used for stale-acknowledgement rejection and `ColdMembership` verification. |
| `packet_ref` | Optional compact structural envelope digest (masking out member message text) recorded at dispatch so `ColdMembership` (`history`) verifies addressed human requests without persisting raw message or prompt text in `conversation_turns`. |
| `sender`, `sender_name`, `sender_email`, `sender_is_admin`, `is_direct` | Admitted speaker identity and channel-type flag (`0` or `1`) read lock-free by separate CLI processes during the active turn. |
| `observed_run_id` | Live runtime run identity observed via `read_state` once the turn enters execution; `NULL` before execution starts. |
| `replied_at`, `provider_post_id` | Post-effect explicit reply settlement timestamp and optional provider post id committed by `instrukt company reply` strictly after all pieces succeed directly through the connector. Never cleared by subsequent status reads; keeps active-turn speaker correlation intact until the turn exits. |
| `settled_at` | Timestamp when the keyed conversation consumer settled the message (`attempt_status = 'settled'`: explicit reply confirmed, idle-without-reply settled, or bounded retries exhausted); `NULL` while in flight. |
| `failure` | Real cause of an unresolved active or terminal failure surfaced on `instrukt events status` (shown while unsettled or within seven days of `settled_at`); `NULL` when settled cleanly. |
| `updated_at` | Last modification timestamp on the operator clock. |

**`connector_watermarks`** — minimal per-connector reconnect watermark (added
by schema migration 51; nature: operational watermark; loss cost: medium —
falls back to the bounded answering-window scan relying on JetStream's
seven-day `duplicate_window`; scope: per-home, strictly one row per declared
`(company, connector)`, pruned when a connector is removed). Key:
`(company, connector)`.

| Column | Meaning |
| --- | --- |
| `watermark_us` | Nullable microsecond timestamp (`INTEGER`) up to which a completed reconnect scan has published addressed messages to `INSTRUKT_CONVERSATIONS`. Left absent (no row) or `NULL` for a brand-new connector until its first reconnect scan completes so its initial scan starts one answering bound back (`UC-CV11`, `UC-CV13`); seeded atomically during upgrade migration 51 for existing upgraded homes. |
| `failure` | Optional cause of the connector's most recent failed reconnect scan, surfaced on `instrukt events status` and cleared once a scan succeeds. |
| `updated_at` | Last update timestamp on the operator clock. |

**`connector_states`** — cross-process connector connection status projection
(nature: operational status projection; loss cost: low — rewritten by the live
runner on connect/transition; scope: per-home, strictly one row per declared
`(company, connector)`, pruned when a connector is removed). Key:
`(company, connector)`. Columns: `state` (`connecting`, `connected`, `failed`,
or `stopped`), `failure`, and `updated_at`. Read by `instrukt events status`
alongside live `state/runner-hosts.json` so hosted connectors report
`unavailable` with the state-database finding when `state/instrukt.db` is
unreadable while unhosted connectors remain `stopped`.

**Schema migration 51 (retirement of SQLite inbound queue and read-back store):**
At the backup-first upgrade boundary
(`project/instrukt/spec/feature/runner/module-installation`), after the
pre-migration backup succeeds and strictly **before** running schema migration
51 on `state/instrukt.db`, `instrukt install` reads `MAX(retained_until)` per
`(company, connector)` read-only from legacy `state/connector-read-back.sqlite`
(`scans` table, refusing symlinks; empty map when absent) and passes that
pre-read map into migration 51. Migration 51 then brings the schema from
version 50 to version 51 in one atomic transaction under `state/writer.lock`:

1. Adds `turns_pruned INTEGER NOT NULL DEFAULT 0` to `connected_conversations`
   and creates `conversation_turns` and `connector_watermarks`.
2. Backfills already-dispatched rows (`state IN ('sent', 'answered', 'failed')`
   carrying `dispatch_command_id` or `boundary`) from `conversation_messages`
   (joining confirmed `posted_at` / `provider_post_id` from
   `conversation_answers` where present, computing compact `packet_ref` from
   `content` + `boundary` before discarding raw text, mapping `state = 'answered'`
   to `attempt_status = 'settled'`, `state = 'failed'` to
   `attempt_status = 'retry_pending'`, `state = 'sent'` to
   `attempt_status = 'dispatched'`, and preserving `failed_turns` as
   `retry_count`) into `conversation_turns` so historical `ColdMembership`
   (`history`) and any in-flight turns at upgrade time survive cleanly.
3. Reconciles and seeds `connector_watermarks` while `conversation_messages` is
   still intact inside the same transaction: for each `(company, connector)`
   present in `conversation_messages`, `connector_read_back_seed`, or the
   pre-read legacy `scans.retained_until` map:
   - If any unsettled `conversation_messages` row exists
     (`state IN ('received', 'pending', 'sent', 'failed')` with
     `superseded_at IS NULL AND send_unknown_at IS NULL`), sets
     `watermark_us = min(unsettled.written_us)` and **never** advances past it
     with `scans.retained_until`, so unsettled pre-upgrade messages are
     recovered on the first post-upgrade scan rather than silently skipped.
   - Otherwise, if any settled `conversation_messages`, `connector_read_back_seed`,
     or pre-read `scans.retained_until` value exists, sets
     `watermark_us = max(max(settled.written_us), coalesce(first_seen, 0), coalesce(retained_until, 0))`,
     preventing duplicate re-publication of already-answered messages into the
     fresh `INSTRUKT_CONVERSATIONS` stream.
   - Otherwise (no prior history), inserts no row so a brand-new connector
     starts one answering bound back on its first scan.
4. Drops the seven retired tables: `conversation_messages`,
   `conversation_context_receipts`, `conversation_answers`,
   `conversation_refusals`, `conversation_missed_identities`,
   `connector_read_back_seed`, and `conversation_relay`.

Only after migration 51 commits does `instrukt install` delete legacy
`state/connector-read-back.sqlite` and its sidecars (refusing symlinks); if a
crash occurs between commit and deletion, a rerun finds `state/instrukt.db`
already at version 51, does not touch `connector_watermarks`, and finishes
unlinking the retired file. Private connector notices (such as MCP sign-in DMs)
are excluded via the connector's native private message metadata
(`instrukt_private`) without a SQLite table. No conversation table holds any
credential; `conversation_turns`, `connector_watermarks`, and `connector_states`
hold zero raw conversation message text (only `connected_conversations.request`
retains the captured opening `RuntimeStart` brief for keyed start replay and
opening-turn `ColdMembership`).

**Schema migration 56 (at-rest encryption of stored credentials):** At the
backup-first upgrade boundary (`project/instrukt/spec/feature/runner/module-installation`,
which replaces plaintext stored credentials with encrypted values in both the
new pre-migration backup copy and any earlier pre-migrate backup copies),
upgrading a pre-v56 `state/instrukt.db`:

1. Inspects the live database read-only before acquiring `state/writer.lock`,
   classifying non-`NULL` values in `mcp_logins.{access_token,refresh_token}`,
   `mcp_registrations.client_secret`, and `mcp_sign_ins.code_verifier` as
   either `enc:v1:` envelopes or plaintext:
   - When the live database holds any `enc:v1:` envelope (such as a restored
     encrypted pre-v56 backup), the upgrade boundary loads the existing
     `INSTRUKT_STATE_KEY` read-only from
     `<selected INSTRUKT_HOME>/secrets.env` (failing closed without generating
     a new key if absent) and passes it into migration 56.
   - Otherwise, when the live database or any earlier pre-migration backup copy
     holds plaintext credentials, the upgrade boundary loads or atomically
     generates `INSTRUKT_STATE_KEY` in `<selected INSTRUKT_HOME>/secrets.env`
     under `secrets.lock` (reusing any valid pre-provisioned key) and passes it
     into migration 56.
   - Homes with zero credential rows in the live store and zero plaintext
     earlier pre-migration backups advance to version 56 without creating or
     modifying `secrets.env`.
2. In one transaction under `state/writer.lock`, processes every non-`NULL`
   value in `mcp_logins.{access_token,refresh_token}`,
   `mcp_registrations.client_secret`, and `mcp_sign_ins.code_verifier`
   (refusing if any credential row exists without a supplied key): values
   lacking the `enc:v1:` prefix are encrypted in place with `AES-256-GCM`
   (`enc:v1:...`) and their row/column AAD; values already carrying the
   `enc:v1:` prefix are authenticated under `INSTRUKT_STATE_KEY` and that AAD —
   valid envelopes are kept untouched (so restoring an encrypted pre-v56 backup
   onto a schema-56 or newer build never double-encrypts), and any `enc:v1:`
   value that fails verification (such as a foreign key or tampered envelope)
   is never re-encrypted and fails closed naming the database path, credential
   field, and `INSTRUKT_STATE_KEY`.
3. Immediately after migration 56 commits (only when plaintext credential rows
   were encrypted in the live store), runs `VACUUM` and
   `PRAGMA wal_checkpoint(TRUNCATE)` under `state/writer.lock` (bounded by
   `BUSY_TIMEOUT`) so zero pre-v56 plaintext bytes remain in SQLite freelist
   pages, unallocated cell space, or `state/instrukt.db-wal`. If
   `PRAGMA wal_checkpoint(TRUNCATE)` cannot empty the WAL because another
   process holds a pre-v56 reader past `BUSY_TIMEOUT`, the upgrade fails closed
   naming `state/instrukt.db-wal` and the recovery command rather than
   succeeding with plaintext WAL frames on disk. Subsequent
   `instrukt backup run` archives carry encrypted `state/instrukt.db` alongside
   `secrets.env` inside the `age`-encrypted archive with zero plaintext tokens.

### Retention

A removed todo's rows are purged with it when its recovery window expires.
An execution's row goes when its todo is released; a runtime start's when it
is completely bound. Explicit no-thread resolution retains the request for retry.
Pending runtime input, unresolved waiting slots and approval attention
remain until acceptance/consumption or a visible terminal disposition accounts
for them. Native child result retention belongs to the runtime, independently
of work-record attempt release.
Input identity remains while needed for source replay suppression. GitHub label
action identities remain with the todo's retained inbound evidence.
Standing deliveries retain pending work until eligible handoff or visible
terminal failure, and retain terminal activation identity while the local event
and activation records are retained. Session close deletes no responsibility
work. Responsibility generation evidence remains while needed by pending work,
start recovery or retained delivery identities. Runtime record retention is
separate and may limit resumption. A task failure's row is kept after its hold is
released, so the same failed run never sets the hold again, and is replaced by
the task's next failed run. Validators, deferrals and watched-ref
observations are replaced in place. A kept refusal goes when GitHub accepts
another request to its target, and otherwise with its todo's rows. Key-lock rows are reused with
ownership cleared on release; they are not event history. Runtime bindings
remain as identity caches, including completed occurrences and standalone runs.
Local events are retained as operational accounting. Stream retention
separately bounds replay (`project/instrukt/spec/feature/runner/event-transport`).
Local history does not backfill a newly created reader.
Conversation bindings (`connected_conversations`) remain while their sessions
are bound. `conversation_turns` separates active unsettled turns
(`settled_at IS NULL`, bounded by consumer `max_ack_pending`, never pruned by
retention) from settled history (`settled_at IS NOT NULL`, carrying zero raw
message body text): settled rows are retained for 30 days after `settled_at`
(covering the seven-day terminal failure visibility window on
`instrukt events status` and periodic `history` extraction) and capped at 1,000
settled rows per binding; the runner's periodic maintenance pass prunes
eligible settled rows older than that horizon or exceeding that cap in batches
of at most 100 rows oldest `settled_at` first, setting
`connected_conversations.turns_pruned = 1` on affected bindings so
`ColdMembership` stays fail-safe (`Unavailable`, never false `NotMember`).
Removing a connector or company retires its settled `conversation_turns`,
`connector_watermarks`, and `connector_states` rows. `connector_watermarks` and
`connector_states` are replaced in place per declared connector. A `failure`
cause is cleared when its operation recovers. A signed-in login is kept until
it is signed out, removed by the operator, refused at renewal or unusable. A
closed sign-in loses its code verifier, nonce and link at once and its row a
day after `closed_at`. A retired registration is kept while a login or a
sign-in uses it.
An active `worktree_submissions` row stays only while that ad-hoc worktree
awaits integration or post-merge reclamation, is replaced in place on
re-submission, and is deleted once post-merge cleanup settles; historical
submissions remain in `events` as operational accounting.

### Agent capacity

The internal `todo_aliases` table retains prior slugs by immutable todo id for renamed pending-document lenses; aliases are kept with the todo in this computer's record. The internal `agent_availability` table holds profile/model subjects, typed
available/unavailable/degraded status, optional absolute expiry and reason.
Absence of capacity marks means available;
expired marks lapse at the command clock. These are internal storage details;
agents use `instrukt agents availability|status`, never direct database queries.

The upgrade retires the task preference on every retained todo without
changing its schedule, approvals, bindings or history. Previous preference
values remain historical evidence only. Retained runtime requests and
manual reservations preserve captured selections, options, start keys,
session observations and retry state. Their former preference lists have
no selection effect under
`project/instrukt/spec/feature/runner/session-continuity`.

## Use cases

### UC-SD2: A write interrupted part-way leaves the last completed state

```gherkin
  Given a developer's computer is recording a change that spans several records, such as a stamp and the todo it advances
  When instrukt stops part-way through that write
  Then the next command finds the work as the last completed change left it
  And nothing of the interrupted change is present
```

### UC-SD3: Use a linked state directory without splitting write ownership

```gherkin
Given the operator reaches the state directory through a linked home or linked state directory
Then writes and status work through the link
And writes from different homes that share the state directory wait for the same writer
But a link to an individual database file or sidecar is refused with the directory-link recovery
```

### UC-SD4: Inspect the computer when its database schema differs

```gherkin
Given the computer has a state database from another release
When the operator inspects status while the state database is one an earlier release left behind
Then it is reported with the instrukt install door and nothing on disk changes
And the sections other sources answer are still shown
When an ordinary command reads or writes the work record
Then it is refused naming instrukt install, without waiting for the writer lock or changing the database
When the operator runs instrukt install
Then the state database is at the current schema with every retained record
But when the state database is from a newer release
Then status reports it with the installer command while configuration is still shown
And a write against it is refused with the installer command
```

### UC-SD5: Local work and runner writes proceed while GitHub reflection is in flight

```gherkin
Given a developer has a project reflecting work to GitHub
And a GitHub reflection request for one of its todos is in flight on their computer
When other commands on the same computer list the local work, read that todo and its artifacts, and record a local change to it
Then the local change completes without waiting for the in-flight GitHub request
And listing the work and reading an artifact complete without waiting for that request or for a local write that is still open
And the reflected change and the concurrent local change both reach GitHub intact, with no conflict between them
```


### UC-SD6: A process that holds the database open keeps it intact while it inspects it

```gherkin
Given an instrukt process holds the state database open, as the runner does
When that process reads the database for inspection, as the runner's workers do
Then another process still finds that process's lock on the database file in place
And another instrukt command can write the database and exit
And the holding process goes on reading and writing the database, seeing that command's write
And the database passes its integrity check
```

### UC-SD7: Upgrading a state database encrypts existing stored credentials in place without leaving plaintext on disk

```gherkin
Given a computer has a pre-v56 state database holding plaintext MCP login tokens, a confidential dynamic client secret, and an active sign-in verifier alongside retained work records
And an earlier pre-migration backup directory under `backups/pre-migrate-*` also holds a pre-v56 state database copy with plaintext MCP login tokens
When the operator inspects pending upgrades with `instrukt install --check`
Then both the older state database and the earlier pre-migration backup holding plaintext credentials are reported without modifying disk
When the operator runs `instrukt install`
Then the state database advances to the current schema version with every retained work record intact and every stored credential column encrypted in place under `INSTRUKT_STATE_KEY` in machine-local `secrets.env`
And no plaintext credential bytes remain in `state/instrukt.db`, its WAL file, the new pre-migration backup copy, or the earlier pre-migration backup copy
And both the new and earlier pre-migration backup copies retain their original schema versions, non-credential records, and validly encrypted credentials that survive restoration onto a schema-56 build without double-encryption
And a subsequent home backup archive contains no plaintext credential inside its snapshotted state database
```


## Known caveats

- UC-SD1 is retired: reading the database directly is not a feature; agents use instrukt's commands. Its id is not reused.

- The local event log grows with activity; retaining it does not extend stream replay or repeat dropping.
- Stored MCP credentials (`mcp_logins.access_token`,
  `mcp_logins.refresh_token`, `mcp_registrations.client_secret`, and
  `mcp_sign_ins.code_verifier`) are encrypted at rest in this database under
  `INSTRUKT_STATE_KEY` in machine-local `secrets.env`; losing or replacing that
  key without a backup makes existing encrypted rows unreadable until cleared
  with `instrukt mcp sign-out` and re-signed in. Any process of the same
  operating-system user that can read both `secrets.env` and `state/instrukt.db`
  shares that OS-user trust boundary; company isolation uses separate Linux
  guests (`project/instrukt/design/architecture/company-hosting`).
- Conversation text is kept without a limit: addressed messages, what
  accompanied them, their framed input and the answers stay in the database,
  with the names and email addresses of the people who addressed an agent.
- Work recorded only in an earlier build's file store is not read, and
  nothing brings it into the database.
- Deleting or losing the database loses the work record: GitHub still shows
  the todos' issues, artifacts and pull requests, and nothing rebuilds the
  record from them. The runner's state starts
  empty, so watched refs are observed afresh. Before any new
  start, the adapter discovers its semantic key through the adapter selected by `runner.runtime`; existing keyed
  threads are rebound rather than duplicated. A lost ambiguous start marker
  cannot be reconstructed when the runtime has no discoverable matching thread.
- A git process stopped between creating a withdrawal's marker and deleting
  the work branch leaves both. The withdrawal run again records the branch
  deleted at the marker's commit and leaves the branch, which still points
  there, as it is: nothing is lost, but the branch outlives the withdrawal.
- Without a marker, a work branch deleted and recreated at a descendant of the
  commit the withdrawal recorded is indistinguishable from the branch moving
  on; the withdrawal deletes it against the commit it points at.
- Moving a worktree to its staging location changes where it is addressed,
  not what a process already inside it can do. A process whose working
  directory was inside the worktree before the move, such as an open shell,
  still reaches it at the staging location and can change its checkout between
  the withdrawal's last look and its removal. Uncommitted work it leaves there
  is kept, because `git worktree remove` refuses a worktree holding it; a
  branch it switched to keeps its commits.
- A staged worktree that someone else moves away from where it was staged,
  to anywhere but its path, before the withdrawal runs again is recorded
  released, as a removal whose receipt was lost would be, and is left where
  they put it, once git lists nothing where it was staged and nothing is
  there. Anything still at the place where it was staged, listed or not,
  keeps the row open and the refusal names that place; one moved back to its
  path is read and checked there as one the withdrawal has not moved: still
  the todo's, it refuses the withdrawal naming its path when it holds
  uncommitted changes, and one no longer the todo's is left there and leaves
  the withdrawal.
- A worktree the withdrawal has not moved, removed by someone else, whose git
  directory git gave to a new checkout added elsewhere under the same name, is
  taken for one moved by someone else: the new checkout is left as it is and
  the worktree leaves the withdrawal without being recorded released.
- A git process stopped inside its own `git worktree move`, after renaming the
  directory and before recording its new location, leaves git listing the
  worktree where it was, as prunable, while the directory is at its
  destination. The withdrawal run again
  refuses, naming the worktree and its git directory, until
  `git worktree repair <where it is>` records where it is.
- A failed branch deletion that left only its marker, where recording the
  partial marker fails both before the marker removal and again with the
  refusal, and removing the marker fails too, leaves the row `pending` with the
  marker present. The withdrawal run again then reads the
  marker as the deletion and leaves the branch, which still points at the
  marker's commit, as it is: nothing is lost, but the branch outlives the
  withdrawal.

## See Also

- [project/instrukt/spec/domain/work](../../domain/work.md)
- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/work/github-record](github-record.md) — reflection of the work tables to GitHub
- [project/instrukt/spec/feature/runner/procedure-standing-agent](../runner/procedure-standing-agent.md)
- [project/instrukt/spec/feature/runner/procedure-event-delivery](../runner/procedure-event-delivery.md)
- [project/instrukt/spec/feature/runner/event-activation](../runner/event-activation.md) — the event log's events and consumers
- [sdlc/policy/state-storage](../../../../domain/sdlc/policy/state-storage.md)

- [project/instrukt/adr/0009-application-level-aead-for-state-db-credentials](../../../adr/0009-application-level-aead-for-state-db-credentials.md)
