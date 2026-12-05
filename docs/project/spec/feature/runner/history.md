---
description: Runtime-neutral cold human–agent dialogue, company-local retention and isolated host or private-operator search.
---
# History — Spec

## What it is

History is a monorepo module controlled by `modules.history`, on by default.
When off, every history command reports the module is off before accessing its
data or source; `instrukt run` starts neither history extraction nor the history
query responder. Existing stored history and source positions survive disable.

instrukt makes past human–agent dialogue searchable through a store local to
each runtime environment.
History is a text-only mirror of what people and agents said: for each
conversation it retains the conversation's identity, title, parent, archive
aliases and the source's own record of the conversation, and the conversation's
messages with their roles, times and text. It retains no tool call, command
output, file change, reasoning trace, run or subagent record, no report a
runtime writes of a background command it ran, and none of the terminal lines,
diff lines or page HTML a message's attached context captured
(`project/instrukt/spec/feature/runtime/adapter` defines the source boundary); those stay with
the runtime that produced them. An extract-and-load step reads the selected
runtime's optional non-live cold text source into instrukt's own history. A
search across computers merges results from their local stores. History needs
no central service or Postgres deployment and does not replace the runtime's
live conversations.

## Canonical fields

| Surface | Contract |
| --- | --- |
| Runtime cold text source | The optional non-live source of dialogue and structured provenance; vendor discovery, storage and native record normalization belong to the runtime adapter. |
| Local history | A computer's own store of retained conversations and their messages, independently searchable by conversation title and message text. |
| Merged search | Searches participating computers' local stores and combines results while retaining their computer/source identity. |

Extraction and search are distinct from the session adapter's keyed startup,
recent-conversation recovery and native current-thread discovery. No central
archive is a prerequisite for those operations. The work record still reflects
artifacts and stamps to GitHub, not conversational back-and-forth. Moving work
between computers requires no conversation-transfer mechanism.

### Operations and adapter boundary

<!-- planned-change:retire-thread-retention-and-history-request-stores -->
History exposes explicit extraction requests and their outcomes, local or
merged search, and retained-document lookup by native identity or archive
<!-- change:retire-thread-retention-and-history-request-stores -->
History exposes synchronous explicit extraction, local or
merged search, and retained-document lookup by native identity or archive
<!-- /planned-change:retire-thread-retention-and-history-request-stores -->
alias. A retained document is the conversation's document as its source gave it, rebuilt from
what the store holds. A runtime conversation's document holds
the source's record of the conversation as `thread` and the conversation's
messages as `messages`, each the source's record of the message with its text
as `text`. An imported conversation, one an earlier build imported from
another archive, has the document that import retained, with every text back
in its place.

History consumes the runtime adapter's optional non-live `ColdTextSource`
capability, and no other read of runtime storage; its contract and what each
item carries are defined by `project/instrukt/spec/feature/runtime/adapter`.
History retains each item's conversation from that conversation's own record when the item
carries one, and each of the item's messages as the item gives it. It stores
the adapter's source position opaquely. A runtime without `ColdTextSource`
reports extraction as unsupported. History does not implement conversation
relay or runtime lifecycle.

The adapter owns source discovery, structured provenance, conversation change
accounting and opaque source positions. History commits each retained
conversation, its messages, index entry and corresponding loaded-source state
atomically. Failed or incomplete reads never establish capture of the latest
content. Source reads hold no source transaction across history writes.
Vendor table selection, filtering and fingerprint inputs belong exclusively
to the concrete runtime adapter's specification.

### Dialogue selection

History retains the human–agent layer of
`general/concept/conversation-search-layers`. On an operator environment a
thread qualifies when the runtime establishes at least one human-authored
message from direct human interaction. This includes a person coaching an
otherwise automated thread. A user-role message alone establishes no human
authorship.

In a company environment a thread qualifies through direct human coaching in
the runtime UI or through that company's recorded connected-conversation
binding. Company owns those bindings
(`project/instrukt/spec/domain/company`). Capture retains how the agent
handled the human request; it does not ingest surrounding business channels.

Pure A2A threads are excluded: untouched provider subagents, delegated-task
children, automated orchestrators, integrators and scheduled runs. A thread
coached by a human qualifies regardless of its automated origin. A label
or title does not decide authorship. Missing provenance is not affirmative
evidence that retained human history is pure A2A. Automated relay or delegation
notifications are not human–agent dialogue text, including inside an otherwise
qualifying thread; the dialogue and its agent replies remain. Tool traces,
reasoning, diffs and captured context payloads remain outside history.

### Durable capture

History answers whether a qualifying thread's latest retained content is
committed, using the runtime source's freshness evidence. A capture answer
identifies the source and native conversation and the content state it covers.
It survives restart and is available without inferring completion from a
worker being healthy or a batch having started. A changed source state makes an
earlier capture insufficient for that state. Absent, incomplete, failed and
stale capture remain distinguishable from current durable capture.

Retention consumes this answer under
`project/instrukt/spec/feature/runner/thread-retention`; history decides
capture, never deletion eligibility or runtime lifecycle.

Cold dialogue capture is separate from periodic extraction of compact runtime
behavioral facts. History stores neither those facts nor agent-to-agent
communication for evaluation. Behavioral extraction has its own retention
handoff and does not make background-only threads eligible for cold dialogue
storage.

### Extraction requests and outcomes

| Command | User-visible result |
| --- | --- |
<!-- planned-change:retire-thread-retention-and-history-request-stores -->
| `instrukt history extract [--json]` | Records or reuses an outstanding extraction request. Within the command's bounded wait it returns completion, failure, or a durable receipt for pending work. The result distinguishes request acceptance from completed capture. |
| `instrukt history extraction <receipt> [--json]` | Reads that request's pending, completed or failed outcome without starting maintenance or acquiring a writer lock. |
<!-- change:retire-thread-retention-and-history-request-stores -->
| `instrukt history extract [--json]` | Runs cold extraction directly under `state/history.lock` and returns the completed extraction outcome synchronously (loaded conversation count and committed source position), or fails with a sanitized refusal. |
<!-- /planned-change:retire-thread-retention-and-history-request-stores -->
| `instrukt history search <query> [--json]` | Searches compatible local retained dialogue without source reads or catch-up. |
| `instrukt history search <query> --computer <id> [--computer <id> ...] [--json]` | Adds explicitly selected operator nodes through their private transport. |
| `instrukt history search <query> --hosted-companies [--json]` | Searches the company's host catalog read-only with company attribution and individual failures. It is mutually exclusive with `--computer` and unavailable as a company-tenant cross-home query. |
| `instrukt history show <source> <conversation>` | Reads retained dialogue by native identity or legacy alias without requiring its source. |

<!-- planned-change:retire-thread-retention-and-history-request-stores -->
Help describes these scope and completion boundaries. JSON and text results
identify receipts and distinguish upgrade-required refusals (`instrukt install`)
and unavailable owner maintenance (`instrukt history extract`) from empty
search results; failed or partial operations return unsuccessful completion.

Explicit extraction records an idempotent request for the history maintenance
executor. The caller receives completion or failure within its wait, or a
durable receipt through which it can read the eventual outcome. Receipt
acceptance means the request is recorded, not that dialogue has been captured.
A pending, failed or incomplete request never counts as current capture.

The command can arrange execution when no long-lived runner exists. Neither
`instrukt history extract` nor `instrukt history extraction <receipt>` writes
retained history, runs schema migration, performs dialogue-selection pruning or
compaction, or acquires the history writer lock while waiting. Request
recording has separate write isolation from history maintenance; outcome reads
are read-only. Before recording a request or reading an outcome, an existing
history store (`state/history.db`) or extraction-request store
(`state/history-requests.db`) at an earlier schema version — or holding an
interrupted write's rollback journal on a snapshot read — is refused
immediately without waiting for its lock or writing a request, directing to
`instrukt install` (just as a newer or unsupported schema is refused). On a
current-schema store whose dialogue-selection pruning or post-pruning
reclamation is still pending, `instrukt history extract` records or reuses a
request so owner maintenance can finish that work, and `instrukt history
extraction <receipt>` stays readable while dialogue-selection pruning runs.
Request, receipt and outcome ownership and retirement are
`project/instrukt/spec/domain/runner`, Cold dialogue maintenance and Cold
maintenance state. The module-off check precedes request recording and access
to history data or its source.
<!-- change:retire-thread-retention-and-history-request-stores -->
Help describes these scope and completion boundaries. JSON and text results
distinguish upgrade-required refusals (`instrukt install`) and unavailable
owner maintenance (`instrukt history extract`) from empty search results;
failed or partial operations return unsuccessful completion.

Explicit extraction (`instrukt history extract`) executes the history
maintenance drain synchronously under `state/history.lock` without a durable
request queue or receipt protocol. Before taking `state/history.lock`, an
existing `state/history.db` at an earlier schema version (or a newer,
unsupported or symlinked store) is refused immediately directing to
`instrukt install`. On a current-schema store whose dialogue-selection pruning
or post-pruning reclamation is pending, `instrukt history extract` completes
that maintenance and drains current dialogue synchronously before returning.
The module-off check precedes lock acquisition and any access to history data
or its source. Maintenance ownership and opening boundaries are
`project/instrukt/spec/domain/runner`, Cold dialogue maintenance and Cold
maintenance state.
<!-- /planned-change:retire-thread-retention-and-history-request-stores -->

### Freshness and participation

Automatic extraction is a quiet periodic read-only batch pull from the
runtime's durable cold source. Live dispatch, input handling and runtime
<!-- planned-change:retire-thread-retention-and-history-request-stores -->
notifications neither trigger extraction nor wait for it. History establishes
no live database or WAL watch. Explicit requests reach the same maintenance
executor as periodic work. Bringing an existing `state/history.db` at an
earlier schema version forward (and immediately reclaiming the space that
schema migration freed) runs exclusively at the backup-first upgrade boundary
(`instrukt install` and live `instrukt backup restore`,
`project/instrukt/spec/feature/runner/module-installation`), never inside the
maintenance executor. The maintenance executor alone creates an absent
`state/history.db` at the current schema and writes ongoing retained dialogue,
source positions, capture confirmations, maintenance outcomes, bounded
resumable dialogue-selection pruning and post-pruning or resumed reclamation.
<!-- change:retire-thread-retention-and-history-request-stores -->
notifications neither trigger extraction nor wait for it. History establishes
no live database or WAL watch. Explicit `instrukt history extract` runs the
same maintenance drain synchronously under `state/history.lock`. Bringing an
existing `state/history.db` at an earlier schema version forward (and
immediately reclaiming the space that schema migration freed) runs exclusively
at the backup-first upgrade boundary (`instrukt install` and live
`instrukt backup restore`,
`project/instrukt/spec/feature/runner/module-installation`), never inside the
maintenance executor. The maintenance executor alone creates an absent
`state/history.db` at the current schema and writes ongoing retained dialogue,
source positions, capture confirmations, bounded resumable dialogue-selection
pruning and post-pruning or resumed reclamation.
<!-- /planned-change:retire-thread-retention-and-history-request-stores -->
Search and lookup can read compatible retained content when its source is
unavailable; their results describe cold history, not a live transcript.
Extraction failures remain visible separately from retained matches.
Automatic batch failures remain visible and are retried without stopping the
runner's other work. Periodic extraction and any bookkeeping use the history
owner's isolation, never the work-record writer lock
(`sdlc/policy/state-storage`).

Extraction and the query responder each retry inside themselves when their
source or transport fails after they started, and report their state in
`instrukt events status`; their failure ends neither the other nor the runner.
An adopted project whose configuration does not validate is not admitted when
deciding whether history is on (`project/instrukt/spec/feature/runner/work-dispatch`:
the runner works from its admitted configuration).

History extraction remains independently keyed by source identity and keeps its
retained archives. A company's recorded conversation bindings select its runtime
dialogue; raw business-chat archives are not a cold text source.

Local extraction, lookup and search require no NATS and never require
`modules.events`. Each always-on runtime environment owns its own history
store: the operator home and each hosted company's home are separate owners
and scopes. A company environment neither joins nor connects to a shared
multi-tenant history-search transport: its history starts no responder on the
cluster NATS endpoint, opens no connection to it and contributes no messaging
demand (`project/instrukt/spec/feature/runner/module-installation`).

Platform Admin searches hosted companies by opening their history stores
read-only from the host and keeps company identity on each result. Host search
never upgrades, migrates, compacts, catches up or otherwise writes a company's
store. Unavailable or incompatible company stores are reported individually
without mixing their identity into another company's results, keeping the two
refusal doors distinct: an existing store at an earlier schema version (or
holding an interrupted write's rollback journal on a snapshot read) directs to
owner-side `instrukt install`, whereas a current-schema store with unfinished
dialogue-selection pruning or pending post-pruning reclamation directs to the
owner-maintenance door (`instrukt history extract`).

An operator may optionally merge history across that operator's own nodes over
the cluster NATS endpoint they share. On an operator computer, installation
counts enabled history as demand for the local NATS server, whose cluster
endpoint merged search uses
(`project/instrukt/spec/feature/runner/module-installation`), without local
event consumers or receiver demand. This is history's kind of the runner's
fleet query (`project/instrukt/spec/domain/runner`), using explicitly named
operator computer identities rather than discovering companies or using the
fleet membership record. A remote answer requires a running, history-enabled
participant. The cluster endpoint carries bounded queries and answers and holds
no central durable archive. The store computer remains distinct from original
source-computer provenance.

Unavailable or incomplete stores and participants, and runner
wire-compatibility refusals
(`project/instrukt/spec/feature/runner/computer-fleet-compatibility`), remain
explicit in the result, naming the outdated side or missing required
capability when the runner's refusal identifies one. Successful retained
matches still return, with unsuccessful completion status
when any part is incomplete. Public errors provide safe operation diagnostics;
detailed internal errors remain in the responding computer's logs. Each committed
extraction batch emits a DEBUG operation summary identifying its source, loaded
count, committed position and duration, without conversation content.

### Dialogue-selection migration and compaction

Dialogue-selection pruning is distinct from SQLite schema migration: bringing
an existing `state/history.db` at an earlier schema version forward (and
immediately reclaiming space freed by that schema change) runs exclusively at
the backup-first upgrade boundary (`instrukt install` and live `instrukt backup
restore`, `project/instrukt/spec/feature/runner/module-installation`), whereas
dialogue-selection pruning and post-pruning reclamation run only in the history
maintenance executor on a current-schema store under `state/history.lock`, in
bounded resumable batches.

The owner-side pruning removes existing conversations positively established
as pure A2A (using retained structured evidence and, in a company environment,
that company's historical membership snapshot) and the rows and index entries
belonging to them, then records pending reclamation and reclaims the space
freed. It preserves legacy imported human sessions and every conversation
whose provenance is unknown or insufficient to establish pure A2A. Absence from
a source that has already deleted a thread is not evidence of A2A.
Surviving conversations keep their identities, aliases, human dialogue and
searchability. Pruning and post-pruning reclamation are resumable under the
<!-- planned-change:retire-thread-retention-and-history-request-stores -->
history store's write-isolation contract and use no live runtime mutation. They
do not run as a side effect of local reads, capture queries, receipt reads or
host-side company search. While dialogue-selection pruning is unfinished or
post-pruning reclamation is pending on a current-schema store, `search`, `show`
and host-side company search report the owner-maintenance door
(`instrukt history extract`) without migrating or compacting on read; explicit
`extract` records a request and `extraction <receipt>` stays readable while
pruning runs.
<!-- change:retire-thread-retention-and-history-request-stores -->
history store's write-isolation contract and use no live runtime mutation. They
do not run as a side effect of local reads, capture queries or host-side
company search. While dialogue-selection pruning is unfinished or post-pruning
reclamation is pending on a current-schema store, `search`, `show` and
host-side company search report the owner-maintenance door
(`instrukt history extract`) without migrating or compacting on read; explicit
`extract` completes that pruning and reclamation synchronously under
`state/history.lock`.
<!-- /planned-change:retire-thread-retention-and-history-request-stores -->

### History store

A runtime environment's history lives in its own store, `state/history.db` in the
canonical state directory: one SQLite database in WAL journal mode, readable
and writable by its owner only, with its own schema version and migrations. A
committed write survives a process crash and a power loss.

A store whose schema is newer than the running instrukt knows, an existing
store at an earlier schema version encountered outside the upgrade boundary, a
store holding an interrupted write's rollback journal on a snapshot read, and
a symbolic link at the store or at one of its sidecars are all refused. The
refusal a caller receives names its recovery — installing the current instrukt
for a newer schema, running `instrukt install` (owner-side `instrukt install`
for a hosted company) for an earlier schema version or an interrupted write's
rollback journal, or linking the instrukt home or its `state/` directory
instead for a symlink — and carries no path or version in the public refusal
text. The local command, this computer's failure in a merged search and a
hosted company's failure in host-side search carry the same sanitized recovery
text; the detailed error stays in the responding computer's log.

The history lock `state/history.lock` is the store's write-isolation unit
(`sdlc/policy/state-storage`). Every write to `state/history.db` runs while
its process holds it:

- **The backup-first upgrade boundary** (`instrukt install` and live
  `instrukt backup restore`,
  `project/instrukt/spec/feature/runner/module-installation`) is the sole
  writer that brings an existing `state/history.db` at an earlier schema
  version forward and immediately reclaims the space that schema migration
  freed, after writing an owner-only pre-migration backup.
<!-- planned-change:retire-thread-retention-and-history-request-stores -->
- **The history maintenance executor** is the sole ongoing writer: it creates
  an absent `state/history.db` at the current schema and writes retained
  dialogue, source positions, capture confirmations, maintenance outcomes,
  bounded resumable dialogue-selection pruning and post-pruning or resumed
  reclamation. It never migrates an existing store at an earlier schema
  version.

Two refusal doors stay distinct across local `search`, `show`, `extract`,
`extraction`, capture queries, maintenance, merged search and host-side company
search (`UC-HI5`):

1. **Earlier schema version or snapshot rollback journal:** every non-boundary
   reader and writer refuses immediately without waiting for
   `state/history.lock`, directing to `instrukt install` (owner-side
   `instrukt install` for a hosted company), with no path or version in the
   public refusal text. The same behind-schema and rollback-journal refusal
   applies to an existing `state/history-requests.db`.
2. **Current schema with unfinished dialogue-selection pruning or pending
   post-pruning reclamation:** `search`, `show` and host-side company search
   report the owner-maintenance recovery door (`instrukt history extract`)
   without migrating or compacting on read; explicit `extract` records a
   request and `extraction <receipt>` stays readable while dialogue-selection
   pruning runs.

Search, lookup, capture queries and receipt/outcome reads acquire no history
writer lock, create no history store or sidecars, and perform no migration or
reclamation, including on a copied image. The same read-only rule applies
locally and to host-side company search. Work's writes and foreground
extraction requests never wait on the history lock. No history read or write
opens the state database or takes its writer lock.
<!-- change:retire-thread-retention-and-history-request-stores -->
- **The history maintenance executor** (run periodically by the runner or
  synchronously by `instrukt history extract`) is the sole ongoing writer: it
  creates an absent `state/history.db` at the current schema and writes
  retained dialogue, source positions, capture confirmations, bounded resumable
  dialogue-selection pruning and post-pruning or resumed reclamation. It never
  migrates an existing store at an earlier schema version.

Two refusal doors stay distinct across local `search`, `show`, `extract`,
capture queries, maintenance, merged search and host-side company search
(`UC-HI5`):

1. **Earlier schema version or snapshot rollback journal:** every non-boundary
   reader and writer refuses immediately without waiting for
   `state/history.lock`, directing to `instrukt install` (owner-side
   `instrukt install` for a hosted company), with no path or version in the
   public refusal text.
2. **Current schema with unfinished dialogue-selection pruning or pending
   post-pruning reclamation:** `search`, `show` and host-side company search
   report the owner-maintenance recovery door (`instrukt history extract`)
   without migrating or compacting on read; explicit `extract` completes that
   maintenance synchronously under `state/history.lock`.

Search, lookup and capture queries acquire no history writer lock, create no
history store or sidecars, and perform no migration or reclamation, including
on a copied image. The same read-only rule applies locally and to host-side
company search. Work's writes never wait on the history lock. No history read
or write opens the state database or takes its writer lock.
<!-- /planned-change:retire-thread-retention-and-history-request-stores -->

| Table | Holds | Nature and loss cost |
| --- | --- | --- |
| `history_conversations` | one row per retained conversation: its source and native identity, the computer it came from, its title, parent, archive aliases and limitations, and its document without the texts its messages hold | authoritative; a conversation no source still holds cannot be extracted again |
| `history_messages` | one row per retained text of a conversation: its native id, role, text, creation and update times, its place in the conversation's document and, for a runtime message, the source's record of the message without that text | authoritative for the same reason |
| `history_fts` | the full-text index over each retained conversation's title and the text of its messages, one entry per conversation | derived from `history_conversations` and `history_messages` and written with them; rebuilt on this computer from the retained rows, without any source |
| `history_source_positions` | each runtime source's opaque committed position; history does not interpret adapter cursor fields | external bookkeeping; losing it reads the whole source again |
| `history_sources` | rows earlier builds wrote: the progress of each import they performed, and a position the runtime source kept here before `history_source_positions` held it. No history operation reads or writes them | external bookkeeping; losing it loses nothing a history operation reads |

Each retained text is stored once, in its row of `history_messages`: the
member of the conversation's document it was taken from no longer holds it,
and no other table repeats it. Another member of an imported document may
hold an equal value of its own, such as a mirror's archival text equal to its
transcript, and stays. The conversation's row repeats beside its document only
the identity, computer, title, parent and aliases it is looked up, listed and
attributed by, and a runtime message's record keeps the source's own fields,
which may repeat its row's id, role and times. The
full-text index stores terms and reads the text it shows from the retained
rows. A row already retained stays when a later read of its conversation no
longer returns it, so messages a source has dropped stay in history.

A conversation's messages are ordered by creation time and then by native id.
A runtime message's creation time is stored in one fixed form whose text order
is its time order. A text of an imported conversation has no creation time of
its own in its row and a native id that encodes its position in the import's
document, so its native id orders it; the time its source gave it stays in its
document.

A retained document is rebuilt by putting each text back at its place. A text
with a record is that record with the text as `text`, appended to the list at
its place; a text without a record is the string at its place; a text without
a place belongs to no document.

A conversation's row, its messages and its index entry commit in the
transaction that commits the source position that delivered them. A message
whose conversation the store has not retained and whose batch does not carry
that conversation's own record fails its batch, which commits nothing. The
store also records how far dialogue-selection pruning has progressed and
whether space freed by schema migration or dialogue-selection pruning is still
to be reclaimed.

A store at an earlier schema version is brought to the current one in place
exclusively by the backup-first upgrade boundary (`instrukt install` and live
`instrukt backup restore`,
`project/instrukt/spec/feature/runner/module-installation`), after writing the
pre-migration backup, in one transaction under `state/history.lock`, before
anything else is written; the maintenance executor never migrates an existing
store at an earlier schema version. Schema migration needs no runtime source or
company membership query. Every retained conversation keeps its key, its source
and native identity, its computer, title, parent, archive aliases and
limitations. Its document and its messages come from what the earlier store
held of it, by the kind of its source:

- **A conversation of a runtime source** is normalized through its owning
  runtime declaration's static legacy-history normalizer
  (`project/instrukt/spec/domain/runtime`). History does not interpret native
  vendor records. The retained document holds the conversation's own record
  and finished dialogue messages, with message texts stored once and excluded
  operational payloads removed. A malformed required record fails migration.
- **Any other conversation whose earlier document is a mirror document**, an
  object holding a mirror and its sources as an earlier build's import wrote
  it, keeps that document. Its texts are the texts it is searched by: the
  mirror's transcript text where the mirror has one, and otherwise each source's
  archival text and the text of each of that source's mirror messages, in the
  document's order, a message's text under that message's role. Each of these
  that is a non-empty string is taken out of the document and placed where
  the document held it, without a record. Nothing else leaves the document:
  every other member stays as it is, and every mirror message entry stays in
  its list at its position, an entry whose text is empty or absent unchanged.
- **Any other conversation** keeps its earlier document unchanged and its
  earlier searchable text, when it has any, as one text without role, record
  or place.

An earlier document or record that is not the JSON its writer produced fails
the migration. A failed migration changes nothing and leaves the store at its
earlier version.

The same transaction rebuilds the full-text index from the retained titles and
texts, leaves `history_source_positions` and `history_sources` as they
are, and records that the freed space is to be reclaimed. Every retained
conversation survives schema migration with its messages and, for an imported
conversation, its document and the texts it is searched by; schema migration
removes only the non-dialogue records the rules above take out of the store,
which history no longer retains. Reclaiming the space schema migration freed
follows the migration under the same hold of `state/history.lock` at the
upgrade boundary, and is recorded done once its rewrite has committed. It
rewrites the store without its free pages and then runs one checkpoint; it is
not a transaction. The rewrite commits to the write-ahead log: from then on the
store holds no free pages, while its file keeps its length until a checkpoint
has applied every committed change to it. The checkpoint that follows the
rewrite does that and shortens the file, unless another connection is then
reading a snapshot taken before the rewrite; it does not wait for that reader.
Where such a reader prevents it, the file shortens at the next checkpoint that
reaches the end of the log, which SQLite runs after a commit once the log
passes its automatic threshold and when the last connection to the store
closes. Reclaiming does not truncate the log file `-wal`, which keeps its
length and is reused by later writes.

Once the store is at the current schema, the history maintenance executor runs
dialogue-selection A2A pruning in bounded resumable batches under
`state/history.lock`, recording pending reclamation when conversations are
removed. If reclamation is still recorded pending on a current-schema store
(whether after dialogue-selection pruning or after an interrupted
upgrade-boundary reclaim), the maintenance executor resumes reclamation under
`state/history.lock` before anything else is written, while read-only `search`,
`show` and host-side company search report the owner-maintenance door
(`instrukt history extract`) rather than compacting on read.

Search and lookup read a compatible store without entering the writer path.
They read what the store holds of a conversation: its source
identity, native id, archive aliases, title, texts and document. Neither needs
the source that delivered it, so a conversation of a source instrukt no longer
reads, an imported conversation among them, stays searchable and readable.

## Use cases

### UC-HI1: Search retained human–agent dialogue in one environment

```gherkin
Given a developer has direct human–agent dialogue and pure automated work in their runtime
When periodic extraction retains their dialogue
Then they can search and read the human exchange and its agent replies in local history
And pure automated work and operational traces are absent from that history
And no central service or messaging server is required
But when the developer disables history
Then history data operations report the module is off without touching their data or source
And stored dialogue survives disabling and can be searched after re-enabling
```

### UC-HI2: Keep an earlier archive through one import (retired)

Retired: history imports no archive; this id is not reused.

### UC-HI3: Search an operator's history across their own computers

```gherkin
Given an operator's participating computers hold their local dialogue history
And the computers share the operator's cluster NATS endpoint
When the operator searches across those computers
Then the results combine retained matches with their source computer identified
And the search introduces no central archive or company-tenant participation
```

### UC-HI4: A developer's history follows a source that appears during operation

Retired: periodic source availability is a subfunction of dialogue retention.

### UC-HI5: Search hosted companies' dialogue from the host

```gherkin
Given a Platform Admin hosts separate company environments with local dialogue history
When they search the hosted companies' retained dialogue from the host
Then they receive matches attributed to each company from read-only access to its store
And a company's unavailable store is reported without preventing other stores from answering
And the search changes no company's store and needs no shared company search bus
```

## Known caveats

- A conversation physically deleted before durable capture cannot be recovered.
  Retained dialogue survives later source deletion and remains searchable
  without that source. History is not a resumable runtime archive.
- A retained conversation of unknown or legacy provenance stays retained unless
  positive evidence establishes it as pure A2A. This safety does not admit new
  pure-A2A extraction.
- History retains dialogue over years; runtime hot-window expiry does not expire
  that dialogue. It imports no new external archive and does not ingest business
  channels. Earlier imported human sessions remain searchable and readable.
- Runtime capability absence, incompatible source shape, malformed required
  records and oversized source records fail visibly; positions advance only
  with committed capture. No history operation writes or migrates runtime
  storage.
- Native provider transcript storage, retention settings and cleanup remain
  outside history. History consumes only the runtime's durable cold text
  source; it parses no provider's native transcript files.
- Bringing an existing `state/history.db` forward from an earlier schema
  version runs exclusively at the backup-first upgrade boundary
  (`instrukt install` and live `instrukt backup restore`), holding
  `state/history.lock` from start to end with reclamation of schema-freed space
  following in the same hold once the migration has committed. The history lock
  bounds only how long another process waits to acquire it; it bounds neither
  migration nor reclamation. While schema migration runs, the store is still at
<!-- planned-change:retire-thread-retention-and-history-request-stores -->
  its earlier version, so every non-boundary history operation — local
  `search`, `show`, `extract`, `extraction`, capture queries, maintenance,
  merged search and host-side company search (`UC-HI5`) — is refused
  immediately without waiting for the lock, directing to `instrukt install`
  (owner-side `instrukt install` for a hosted company), with no path or version
  in the public refusal text. The same `instrukt install` refusal applies when
  a snapshot read encounters an interrupted write's rollback journal, and to an
  existing `state/history-requests.db` at an earlier schema version.
- Dialogue-selection A2A pruning and post-pruning or resumed reclamation run
  only in the history maintenance executor on a current-schema store under
  `state/history.lock`. While dialogue-selection pruning is unfinished or
  reclamation is pending on a current-schema store, `search`, `show` and
  host-side company search report the owner-maintenance door
  (`instrukt history extract`) without migrating or compacting on read.
  Explicit `extract` records or reuses a durable receipt without taking the
  history lock (and can remain pending while maintenance is occupied), and
  `extraction <receipt>` stays readable while pruning runs. Compatible reads
  take no history writer lock. No history operation, periodic pull or purge
  bookkeeping opens the state database or uses work's writer lock
  (`sdlc/policy/state-storage`).
<!-- change:retire-thread-retention-and-history-request-stores -->
  its earlier version, so every non-boundary history operation — local
  `search`, `show`, `extract`, capture queries, maintenance, merged search and
  host-side company search (`UC-HI5`) — is refused immediately without waiting
  for the lock, directing to `instrukt install` (owner-side `instrukt install`
  for a hosted company), with no path or version in the public refusal text.
  The same `instrukt install` refusal applies when a snapshot read encounters
  an interrupted write's rollback journal.
- Dialogue-selection A2A pruning and post-pruning or resumed reclamation run
  only in the history maintenance executor on a current-schema store under
  `state/history.lock`. While dialogue-selection pruning is unfinished or
  reclamation is pending on a current-schema store, `search`, `show` and
  host-side company search report the owner-maintenance door
  (`instrukt history extract`) without migrating or compacting on read.
  Explicit `extract` runs that maintenance and extraction synchronously under
  `state/history.lock`. Compatible reads take no history writer lock. No
  history operation or periodic pull opens the state database or uses work's
  writer lock (`sdlc/policy/state-storage`).
<!-- /planned-change:retire-thread-retention-and-history-request-stores -->

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/domain/runtime](../../domain/runtime.md)
- [project/instrukt/spec/feature/runtime/adapter](../runtime/adapter.md)
- [project/instrukt/spec/feature/runner/session-continuity](session-continuity.md)
- [project/instrukt/spec/feature/work/github-record](../work/github-record.md)
