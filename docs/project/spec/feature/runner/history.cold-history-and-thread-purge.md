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

History exposes explicit extraction requests and their outcomes, local or
merged search, and retained-document lookup by native identity or archive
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
| `instrukt history extract [--json]` | Records or reuses an outstanding extraction request. Within the command's bounded wait it returns completion, failure, or a durable receipt for pending work. The result distinguishes request acceptance from completed capture. |
| `instrukt history extraction <receipt> [--json]` | Reads that request's pending, completed or failed outcome without starting maintenance or acquiring a writer lock. |
| `instrukt history search <query> [--json]` | Searches compatible local retained dialogue without source reads or catch-up. |
| `instrukt history search <query> --computer <id> [--computer <id> ...] [--json]` | Adds explicitly selected operator nodes through their private transport. |
| `instrukt history search <query> --hosted-companies [--json]` | Searches the company's host catalog read-only with company attribution and individual failures. It is mutually exclusive with `--computer` and unavailable as a company-tenant cross-home query. |
| `instrukt history show <source> <conversation>` | Reads retained dialogue by native identity or legacy alias without requiring its source. |

Help describes these scope and completion boundaries. JSON and text results
identify receipts and distinguish unavailable owner maintenance from empty
search results; failed or partial operations return unsuccessful completion.

Explicit extraction records an idempotent request for the history maintenance
executor. The caller receives completion or failure within its wait, or a
durable receipt through which it can read the eventual outcome. Receipt
acceptance means the request is recorded, not that dialogue has been captured.
A pending, failed or incomplete request never counts as current capture.

The command can arrange execution when no long-lived runner exists. It does
not write retained history, perform migration or compaction, or acquire the
history writer lock while waiting. Request recording has separate write
isolation from history maintenance; outcome reads are read-only. Request,
receipt and outcome ownership and retirement are
`project/instrukt/spec/domain/runner`, Cold dialogue maintenance and Cold
maintenance state. The module-off check precedes request recording and access
to history data or its source.

### Freshness and participation

Automatic extraction is a quiet periodic read-only batch pull from the
runtime's durable cold source. Live dispatch, input handling and runtime
notifications neither trigger extraction nor wait for it. History establishes
no live database or WAL watch. Explicit requests reach the same maintenance
executor as periodic work. The executor alone writes retained dialogue, source
positions, capture confirmations, migration and reclamation progress. Search
and lookup can read compatible retained content when its source is unavailable;
their results describe cold history, not a live transcript. Extraction failures remain
visible separately from retained matches.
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

Local extraction, lookup and search require no Redis and never require
`modules.events`. Each always-on runtime environment owns its own history
store: the operator home and each hosted company's home are separate owners
and scopes. A company environment neither joins nor connects to a shared
multi-tenant Redis history-search bus.

Platform Admin searches hosted companies by opening their history stores
read-only from the host and keeps company identity on each result. Host search
never migrates, compacts, catches up or otherwise writes a company's store.
Unavailable or incompatible company stores are reported individually without
mixing their identity into another company's results.

An operator may optionally merge history across that operator's own nodes over
private operator Redis. This is history's kind of the runner's fleet query
(`project/instrukt/spec/domain/runner`), using explicitly named operator
computer identities rather than discovering companies or using the fleet
membership record. A remote answer requires a running, history-enabled
participant. Redis carries bounded queries and answers, not a central archive.
The store computer remains distinct from original source-computer provenance.

Unavailable or incomplete stores and participants remain explicit in the result.
Successful retained matches still return, with unsuccessful completion status
when any part is incomplete. Public errors provide safe operation diagnostics;
detailed internal errors remain in the responding computer's logs. Each committed
extraction batch emits a DEBUG operation summary identifying its source, loaded
count, committed position and duration, without conversation content.

### Dialogue-selection migration and compaction

The owner-side migration removes existing conversations positively established
as pure A2A and the rows and index entries belonging to them, then reclaims the
space freed. It preserves legacy imported human sessions and every conversation
whose provenance is unknown or insufficient to establish pure A2A. Absence from
a source that has already deleted a thread is not evidence of A2A.
Surviving conversations keep their identities, aliases, human dialogue and
searchability. The migration and reclamation are resumable under the history
store's migration contract and use no live runtime mutation. They do not run
as a side effect of host-side company search.

### History store

A runtime environment's history lives in its own store, `state/history.db` in the
canonical state directory: one SQLite database in WAL journal mode, readable
and writable by its owner only, with its own schema version and migrations. A
committed write survives a process crash and a power loss.

A store whose schema is newer than the running instrukt knows is refused, and
so is a symbolic link at the store or at one of its sidecars. The refusal a
caller receives names its recovery — the command that installs the current
instrukt, or linking the instrukt home or its `state/` directory instead — and
carries no path or version. The local command and this computer's failure in a
merged search carry the same text; the detailed error stays in this computer's
log.

The history lock `state/history.lock` is the store's write-isolation unit
(`sdlc/policy/state-storage`). Every history write runs while its process holds
it: a catch-up section, bringing a store of an earlier schema version
forward, reclaiming the space that freed, or moving earlier
history in. Only the history maintenance executor holds that lock and writes
this store. Search, lookup, capture queries and receipt/outcome reads acquire
no history writer lock, create no history store or sidecars, and perform no
migration, reclamation or legacy move, including on a copied image. A store
that needs migration or an unfinished move is reported with its owner-maintenance
recovery door. The same read-only rule applies locally and to host-side company
search. Work's writes and foreground extraction requests never wait on the
history lock. Once
the store records that earlier history has been moved in, no history read or
write opens the state database or takes its writer lock. Moving earlier
history in is the only history operation that does, as described below.

| Table | Holds | Nature and loss cost |
| --- | --- | --- |
| `history_conversations` | one row per retained conversation: its source and native identity, the computer it came from, its title, parent, archive aliases and limitations, and its document without the texts its messages hold | authoritative; a conversation no source still holds cannot be extracted again |
| `history_messages` | one row per retained text of a conversation: its native id, role, text, creation and update times, its place in the conversation's document and, for a runtime message, the source's record of the message without that text | authoritative for the same reason |
| `history_fts` | the full-text index over each retained conversation's title and the text of its messages, one entry per conversation | derived from `history_conversations` and `history_messages` and written with them; rebuilt on this computer from the retained rows, without any source |
| `history_source_positions` | each runtime source's opaque committed position; history does not interpret adapter cursor fields | external bookkeeping; losing it reads the whole source again |
| `history_sources` | rows earlier builds wrote: the progress of each import they performed, and a position the runtime source kept here before `history_source_positions` held it. Apart from moving them in from the state database, no history operation reads or writes them | external bookkeeping; losing it loses nothing a history operation reads |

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
store also records how far moving earlier history in has progressed and whether
space a migration freed is still to be reclaimed.

A store at an earlier schema version is brought to the current one in place
by the maintenance executor before it writes, in one transaction under the
history lock, before anything else is written. Every conversation retained by the
dialogue-selection migration keeps its key,
its source and native identity, its computer, title, parent, archive aliases
and limitations. Its document and its messages come from what the earlier
store held of it, by the kind of its source:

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
are, and records that the freed space is to be reclaimed. Every conversation
selected to remain survives with its messages and, for an imported conversation,
its document and the texts it is searched by; the migration removes only what
the rules above take out of the store, which history no longer retains.
Reclaiming follows the
migration under the same hold of the history lock: the rewrite and checkpoint
`project/instrukt/spec/feature/work/state-database` describes for the state
database, applied to this store, and recorded done once the rewrite has
committed. A store opened for writing while reclaiming is still recorded
pending reclaims before anything else is written.

Earlier builds kept history in the state database. The maintenance executor
completes the move of that history before anything else is written. A reader
that finds the move incomplete reports the required owner maintenance instead
of performing it. The move holds the history lock throughout and proceeds by
what the state database holds:

- **No state database exists.** It is created at its current schema, which
  holds no history tables and which earlier builds refuse to open, and the move
  is recorded complete.
- **The state database is at its current schema and holds no history tables.**
  The move is recorded complete without taking the writer lock.
- **The state database holds history tables.** An older database is first
  brought to its current schema under the writer lock, which earlier builds
  then refuse to open. The retained rows are copied and then removed.

Copying reads the state database without the writer lock. Each retained
conversation is written with its key in the store's current shape, by the rule
the store's own migration applies to a conversation of an earlier schema
version, in batches bounded in conversations and in retained text, each
committed with its progress; a copy that stops continues after its last
committed batch. Run, subagent and turn-item records are not copied. Rows of
`history_source_positions` and `history_sources` are written unchanged in the
transaction that records the copy finished and the removal pending. The
full-text index is not copied: each batch writes the index entries of its
conversations. A store whose copy an earlier schema version left unfinished
starts the copy again from the first conversation: its migration removes the
conversations copied so far, every one of which the state database still
holds.

Rows of `history_sources` moved from the state database keep the values they
held there; no history operation reads them.

Removal starts only after that record is committed. In one hold of the writer
lock, one state-database transaction drops the history tables still present
and the state database then reclaims the freed space
(`project/instrukt/spec/feature/work/state-database`). The move is recorded
complete once that database has been rewritten without the freed pages. A move
that stops after the copy finished continues with removal and reclamation
whether or not the tables are already gone, so space freed by a drop is
reclaimed even when the process stopped between the two. Every conversation
the selection rules preserve reaches the store with its messages and, for an
imported conversation, its document and the texts it is searched by; the move
leaves behind only what the store's migration rules take out, which history
no longer retains. While history
is off nothing moves, and the rows stay in the state database until history is
switched on.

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
And no central service or Redis is required
But when the developer disables history
Then history data operations report the module is off without touching their data or source
And stored dialogue survives disabling and can be searched after re-enabling
```

### UC-HI2: Keep an earlier archive through one import (retired)

Retired: history imports no archive; this id is not reused.

### UC-HI3: Search an operator's history across their own computers

```gherkin
Given an operator's participating computers hold their local dialogue history
And the computers use the operator's private search transport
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
- Migration, legacy-history moves and reclamation run only in history
  maintenance. A reader encountering incompatible state or an unfinished move
  reports the owner-maintenance door without upgrading any image. Explicit
  requests can remain pending while maintenance is occupied; their callers
  receive durable receipts without taking the history lock. Compatible reads
  take no history writer lock. The legacy move alone takes work's writer lock
  for its existing state-database steps; periodic pulls and purge bookkeeping
  never use that lock (`sdlc/policy/state-storage`).

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/domain/runtime](../../domain/runtime.md)
- [project/instrukt/spec/feature/runtime/adapter](../runtime/adapter.md)
- [project/instrukt/spec/feature/runner/session-continuity](session-continuity.md)
- [project/instrukt/spec/feature/work/github-record](../work/github-record.md)
