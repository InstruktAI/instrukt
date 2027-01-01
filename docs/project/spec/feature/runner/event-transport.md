---
description: "Scoped NATS publication and bounded replay, with retryable local publication and the event log as the one local record."
---
# Event Transport — Spec

## What it is

The runner publishes domain facts to the messaging endpoint of their scope. The
local event log in the state database is the one local record of a fact; the
NATS JetStream stream of the endpoint owns acceptance, ordering, duplicate
dropping, pending deliveries and each reader's progress. Publication does not
complete a reaction.

## Canonical fields

### Scope selection and endpoints

Scope is producer transport policy, outside event facts. Shipped declarations
have one code-owned scope classification: local by default; cluster when a
cross-computer consumer requires it. The five retained runner/workflow source
facts are local. Relayed native/GitHub events always use cluster, even when
their names resemble a local platform type. Operator alert facts emitted on a
designated build computer without its own `runner.notify` route use cluster so
the home computer's retained `operator-alert` consumer delivers them
(`project/instrukt/spec/feature/runner/anomaly-notification`). Retired platform
names remain local; undeclared external names are relayed types.

A home reaches two messaging endpoints
(`project/instrukt/spec/feature/runner/module-installation`, Local NATS
server): the local endpoint is this computer's NATS server; the cluster
endpoint is the server `nats.cluster.url` names, which several computers share
by naming the same server. A local event uses the local endpoint. Only absence
of a cluster endpoint makes cluster events use the local server, visibly
reported when that fallback is first taken. A configured endpoint that becomes
unreachable keeps its stream and reader positions; it never causes silent
rerouting. Each endpoint is reached on its own: one that cannot be reached
leaves the other's readers, publication and unrelated local work running.

When the cluster endpoint is configured for explicit TLS-first transport (for
example, to reach a remote cluster server behind a TCP edge that terminates
TLS), the client negotiates TLS immediately on connection before any NATS
protocol exchange, verifies the server's certificate chain and hostname, and
then authenticates using this computer's own signing key (never a shared seed).
A TLS-first cluster endpoint never downgrades to plaintext and never silently
falls back to the local server when verification or connection fails; the
failure is reported visibly without disclosing secret material, while the local
endpoint continues serving local work unaffected. Existing plain cluster
configurations and single-computer setups without a cluster endpoint remain
supported unchanged. Every cluster-scoped runner consumer — cluster event
streams, fleet membership and queries, and MCP sign-in returns — shares this
single cluster transport contract without alternate routing.

Each endpoint carries its own domain event stream: `INSTRUKT_LOCAL`
(`instrukt.local.events`) on the local endpoint and `INSTRUKT_EVENTS`
(`instrukt.cluster.events`) on the cluster endpoint. Both live on one server
when the endpoints share it; each stream is still read once per logical
consumer. When any company home declares a connector, the local endpoint also
carries a dedicated conversation stream, `INSTRUKT_CONVERSATIONS`
(`instrukt.local.conversations`), structurally isolated from the domain event
streams so company conversation traffic never enters `INSTRUKT_LOCAL`,
`INSTRUKT_EVENTS`, or the SQLite `events` table, and never shares retention
capacity with domain events.

### Coordinates, order and reader lifetime

Transport coordinates identify the endpoint's server, the stream and the
message's stream sequence. A SQLite local `seq`, an occurrence `id` and a
stream sequence are three different identities. Positions in different streams
are never compared. Each consumer keeps separate progress per stream, held by
the server as that consumer's acknowledged position; its handler is serialized
across its streams, with no total arrival order invented between scopes.

Each event stream keeps at most 10,000 messages, discarding the oldest.
Retained replay depends on remaining messages, not elapsed days. A new reader
starts at the present; a resumed reader keeps its own pending and new
positions. Readers are prepared before admitting relevant local producers. An
endpoint unavailable at startup is prepared when it returns: an existing
reader resumes; a new one starts then, omitting prior messages. No local log
backfills a new reader. Retrying a still-unconfirmed local publication is
source emission, not replay of published history.

Long-lived `instrukt run` hosts independent consumer readers. A scheduled
`instrukt tick` performs bounded pending-then-new drains and exits, retaining
readers on the server. Scheduled-only computers react on their next wake within
retention; no consumer daemon or runtime-owned task scheduler is introduced.

A reader's position lives on the server of its stream. When the cluster
endpoint names another server, a reader on the former server keeps its pending
messages and position there; configured again, it resumes from its own
position. One process at a time reads one stream for one consumer; another
process that finds that reader busy leaves it for its next opportunity.

Dead-letter announcements are recorded facts published like any other local
fact, as `project/instrukt/spec/feature/runner/event-consumers` owns.

### Local committed facts and publication recovery

A finalize-ready stamp and its local event row commit in one SQLite transaction.
A subsequent publication is separate: the command that recorded the fact
publishes this computer's unconfirmed facts right after its commit, while the
admitted configuration has event transport admitted (runner configured with
`nats` provisioned), so a fact reaches its readers without waiting for a wake.
The existing event row retains its stable occurrence ID, target scope,
publication state and confirmed coordinate. Each publication carries the
occurrence ID as the message's identity, so the stream drops a repeat of it
(Retention contracts) and names the message it already holds. An unconfirmed
local publication remains retryable and visibly pending or failed; a later
tick/run republishes the same occurrence the same way, records acceptance and
does not fabricate a rollback of the source fact.

`runner.worktree_submitted` is local-scoped (`runner.*`), transported over
the local NATS JetStream endpoint (`INSTRUKT_LOCAL`) and never rerouted to the
cluster endpoint. `instrukt repo submit` records the active submission row in
`state/instrukt.db`'s `worktree_submissions` table and appends the
`runner.worktree_submitted` row to `events` in one SQLite transaction under
`state/writer.lock` (`project/instrukt/design/architecture/homes`), then
announces this computer's unconfirmed local facts immediately after commit
outside `state/writer.lock` while the admitted configuration has event
transport admitted (UC-ET8). If the local NATS server cannot be reached, the
command still succeeds and the unconfirmed row stays pending for the runner's
next round under the same occurrence ID; on a plain non-runner CLI machine
without `runner.runtime` configured, both rows still commit locally while
consumer activation remains inert.

The local event log also materializes received envelopes with their coordinates
idempotently, preserving opaque data and nullable/typed origin. Locally produced
pending publications are distinguished from received records: observing an event
does not publish it again. No network operation or reaction holds the SQLite
writer lock.

### Retention contracts

<!-- planned-change:webhook-verification-at-consumer -->

The local event log is retained as operational state. Replay ends when the
bounded stream discards a message. A repeat of an occurrence ID is dropped by
the stream for seven days, and while the server keeps running also after the
message was discarded; after a server restart only IDs of messages the stream
still holds are remembered. A retained local row extends neither window. A
message discarded before a reader reached it is a recorded loss, never a
successful effect (`project/instrukt/spec/feature/runner/event-consumers`).
Ingress claims share the cluster stream's duplicate window.

<!-- change:webhook-verification-at-consumer -->

The local event log is retained as operational state. Replay ends when the
bounded stream discards a message. A repeat of an occurrence ID is dropped by
the stream for seven days, and while the server keeps running also after the
message was discarded; after a server restart only IDs of messages the stream
still holds are remembered. A retained local row extends neither window. A
message discarded before a reader reached it is a recorded loss, never a
successful effect (`project/instrukt/spec/feature/runner/event-consumers`).
Webhook claims share the cluster stream's duplicate window.

<!-- /planned-change:webhook-verification-at-consumer -->

<!-- planned:webhook-verification-at-consumer -->

### Webhook intake queue (`INSTRUKT_INBOUND`)

The cluster endpoint carries a file-backed work queue for webhook deliveries
that the ingress has stored and the reacting computer has not settled. Without a
cluster endpoint the local server carries it, by the same rule as cluster
events (Scope selection and endpoints).

- **Isolation:** Its subject is disjoint from every event subject. Only the
  reacting computer's `webhook-intake` reader attaches to it, so an unverified
  delivery reaches neither an event consumer nor the SQLite `events` table.
- **Bounds:** The stream limits the number of entries, their total size, the
  size of one entry and their age. At a limit of number or size it refuses a new
  entry and keeps the older ones. The age bound removes an entry that never
  settled; it is long enough for the reacting computer to be away for days. The
  stream's declaration in code owns the values. An entry is no larger than what
  a NATS server accepts in one message by default, and installation reports a
  cluster server set to accept less.
- **Settlement:** An entry is removed when it is settled and is offered again
  until then, without a limit on attempts. It never moves to a dead-letter
  stream.
- **Confidentiality:** Entries hold a request's headers and body. Status,
  diagnostics and logs carry counts, ages and addresses, never their content.

<!-- /planned:webhook-verification-at-consumer -->

### Local conversation stream (`INSTRUKT_CONVERSATIONS`)

A remote conversation request and its acknowledgement use live, paired
subjects outside every stream on the TLS-first cluster endpoint
(`project/instrukt/spec/domain/runner`). Local delivery skips that exchange.
In both placements only the destination retains the addressed message.

Company inbound messages use a dedicated file-backed JetStream stream
`INSTRUKT_CONVERSATIONS` on the local NATS endpoint alone (never on the cluster
endpoint). Whenever any company home declares a connector — even when
`modules.events` is off — local NATS provisioning prepares
`INSTRUKT_CONVERSATIONS`, `INSTRUKT_LOCAL_DLQ`, `INSTRUKT_ADVISORIES`, and the
`company-conversations` consumer:

- **Subject and isolation:** Single subject `instrukt.local.conversations`,
  disjoint from `instrukt.local.events` and `instrukt.cluster.events`. Event
  consumers (`procedure-activation`, `review-delivery`, `operator-alert`,
  `change-notices`) attach only to domain event streams and structurally never
  receive conversation messages.
- **Retention and deduplication:** Limits retention capped at 10,000 messages
  with `allow_direct: true` and a seven-day `duplicate_window` (matching
  `INSTRUKT_LOCAL` and exceeding the connector reconnect scan's answering
  window). Thin connectors publish each raw addressed provider message before
  acknowledging the provider, setting `Nats-Msg-Id` deterministically from
  `(company, connector, conversation, message)` as a NUL-separated SHA-256
  digest (`conv:<sha256>`), so live deliveries and reconnect scans deduplicate
  natively at the stream boundary without a SQLite inbox or context-receipt
  table.
- **Consumption and dead letters:** Only long-lived `instrukt run` attaches the
  durable keyed-concurrency pull consumer `company-conversations` to
  `INSTRUKT_CONVERSATIONS` (`instrukt tick` never reads it). Bounded retries
  and delayed negative acknowledgements live on JetStream
  (`project/instrukt/spec/feature/runner/event-consumers`). When retries
  exhaust, `company-conversations` parks the exhausted entry onto the
  local-only `INSTRUKT_LOCAL_DLQ` under the standard dead-letter record
  contract of `project/instrukt/spec/feature/runner/event-consumers` (retaining
  the original stream payload inside the host-local dead-letter stream, with
  `$JS.EVENT.ADVISORY.CONSUMER.MAX_DELIVERIES.>` captured by
  `INSTRUKT_ADVISORIES` for crash recovery). Operator inspection summaries
  (`instrukt events dead-letters`, `instrukt events status`), anomaly
  notifications (`runner.notify`), and the `instrukt.system.event.dead_lettered`
  announcement in `events` carry only stream coordinates, consumer identity,
  attempt counts, and sanitized failure causes — never conversation message
  text or credentials.
- **Status inspection:** `instrukt events status` inspects the local NATS
  endpoint and the `company-conversations` consumer whenever any company home
  declares a connector, even when `modules.events` is off.

## Use cases

### UC-ET1: Keep a computer-local occurrence local

```gherkin
Given a developer has working separate local and cluster messaging endpoints
When a local runner fact is produced and consumed on that computer
Then it is transported only through the local endpoint
```

<!-- planned-change:webhook-verification-at-consumer -->

### UC-ET2: Make an external occurrence available across the cluster

```gherkin
Given a developer receives a signed native event named runner.upstream_changed
When ingress publishes it
Then it uses the cluster endpoint despite resembling a local type
```

<!-- change:webhook-verification-at-consumer -->

### UC-ET2: Make an external occurrence available across the cluster

```gherkin
Given a developer receives a signed native event named runner.upstream_changed
When its verified delivery is published
Then it uses the cluster endpoint despite resembling a local type
```

<!-- /planned-change:webhook-verification-at-consumer -->

### UC-ET3: Use visible fallback only when one endpoint is unconfigured

```gherkin
Given a developer configures runner.runtime without a cluster endpoint configured
When event readers start
Then cluster events use the local server and the fallback is reported
But a configured endpoint's outage does not move its positions to the other endpoint
```

### UC-ET4: Avoid duplicate reads when both scopes name one server

```gherkin
Given a developer uses one server for both endpoints
When a consumer selects both local and cluster types
Then it reads each stream once and handles one occurrence once
```

### UC-ET5: Recover publication of a committed local fact

```gherkin
Given a developer finalizes a todo and the stamp and local event commit
When publication fails or its response is lost and instrukt restarts
Then the committed work remains intact and the unconfirmed event is retried with the same ID
And confirmed stream acceptance is recorded separately from reaction completion
```

### UC-ET6: Keep unrelated local work moving during a cluster outage

```gherkin
Given a developer has local readers and a cluster reader on separate endpoints
When the cluster endpoint stops answering
Then local reactions and unrelated work continue
And cluster readers retain their positions and resume pending work after its return
```

### UC-ET7: Recover each scope from its own progress

```gherkin
Given a developer consumes events from independent local and cluster streams
When readers resume after interruption
Then each uses its own stream's coordinates and position
And no local sequence or stream sequence from the other scope advances it
```

### UC-ET8: Announce a committed local fact at once

```gherkin
Given a runner-enabled host has its event transport provisioned and an instrukt command records a fact
When the command finishes
Then the stream has accepted the fact under its occurrence ID
But when the stream cannot be reached
Then the command still succeeds and the fact stays pending for the next tick or run
```

### UC-ET9: Connect securely to a remote cluster messaging endpoint through TLS termination

```gherkin
Given an operator configures this computer with a local messaging server and an explicit TLS-first remote cluster endpoint behind TLS termination
And this computer's own signing key is authorized on the cluster server
When an authenticated client on this computer connects to the cluster endpoint to read a shared sign-in return
Then TLS is negotiated before NATS protocol exchange with certificate and hostname verification
And the client authenticates with this computer's own signing key and reads the shared sign-in return
And the computer's local messaging server continues serving local work independently
But when the remote endpoint presents an untrusted certificate, a hostname mismatch, or refuses TLS in favor of plaintext
Then the connection is rejected without downgrading to plaintext or silently falling back to the local server
And the failure is reported visibly while unrelated local messaging work continues
```

### UC-ET10: Retain and deliver an early conversation message received during runner startup

```gherkin
Given an operator starts the runner on a computer with a declared company connector against a fresh local messaging server
When an addressed conversation message arrives immediately after the connector connects
Then the message is retained in the local conversation stream, acknowledged by the connector, and delivered through the durable conversation reader
```

## Known caveats

- The stream and SQLite share no transaction. A side effect before an acknowledgement can be repeated after a crash, and requires owner idempotency.
- The local publication handover covers committed local facts only. Ingress cannot accept a failed cluster publication into a local outage buffer.
- Stream discarding, a new or lost reader, or a repeat after the duplicate window prevents a permanent exactly-once guarantee.
- Each computer authenticates to both endpoints with its own signing key; shared seeds across computers, mutual TLS client certificates, decentralized operator/JWT accounts, and hub/leaf NATS topologies are outside this contract.
- This contract creates no live UI consumer. Live delivery, where an actual owner admits it, captures a current position, uses bounded memory and source recovery rather than readers or historical replay.
- While a messaging endpoint cannot be reached, a command that records a fact waits up to the connect timeout before it returns.

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/work/state-database](../work/state-database.md)
- [project/instrukt/spec/feature/runner/event-envelope](event-envelope.md)
- [project/instrukt/spec/feature/runner/event-consumers](event-consumers.md)
