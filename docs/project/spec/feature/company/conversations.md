---
description: Conversations — a person addresses a company's agent in a connected channel; each conversation is bound to an agent session in the company's home, started from the procedure declaring the connector's role (default `company-assistance`), every addressed message is its own turn naming its sender, and the session's answer is posted back, never through event subscriptions.
binding_reservations:
  UC-CV21: thin-live-runtime-boundary
---
# Conversations — Spec

## What it is

<!-- planned-change:route-company-inbound-via-nats -->
A conversation is a person talking to a company's agent in a connected
channel. A connector carries each message addressed to the agent into the one
agent session bound to that conversation, and that session's answer back to
where it was asked. Conversations are a path of their own: no event is
emitted for a message and no subscribed procedure is activated by one. Events
stay the path for facts
(`project/instrukt/spec/feature/runner/procedure-subscription-routing`).
<!-- change:route-company-inbound-via-nats -->
A conversation is a person talking to a company's agent in a connected
channel. A connector acts as a thin protocol adapter translating each message
addressed to the agent onto the runner's NATS JetStream messaging spine
(`project/instrukt/adr/0004-nats-single-messaging-spine-for-runner`), from
which the runner's keyed-concurrency consumer delivers it into the one agent
session bound to that conversation, while explicit replies post directly back
through the connector. Company conversation traffic stays strictly isolated
from general event procedure subscriptions, so no subscribed procedure
(including a wildcard `*` subscription) is activated by a conversation message
(`project/instrukt/spec/feature/runner/procedure-subscription-routing`).
<!-- /planned-change:route-company-inbound-via-nats -->

## Canonical fields

### Enablement and hosting

A company home declares its named connectors under `connectors.<name>`
(`project/instrukt/spec/feature/configuration/layered-configuration`, which
validates the `connectors:` map and declares the common-field schema for
`kind`, `role`, `admit`, and `session_scope`). Multiple named connectors of the
same provider kind may be declared in one company home.

Every company connector uses **explicit frontstage**: replies are posted
exclusively via `instrukt company reply`, paired with one calm status line and
optional curated progress updates via `instrukt company status`. Raw turn
output is never scraped from a runtime's internal database or posted to a
channel.

<!-- planned-change:route-company-inbound-via-nats -->
Declaring a connector is what gives a company conversations. The long-lived
`instrukt run` hosts every declared connector of every company home on the
computer; a scheduled tick hosts none. While a connector is declared,
`instrukt install` keeps that run running through an owned service
(`project/instrukt/spec/feature/runner/module-installation`). Conversations
require a selected runtime implementing keyed `start` in a company home,
`send` with idempotent command keys, live `read_state` (including live
turn-activity correlation), and `caller_identity`
(`project/instrukt/spec/feature/runtime/adapter`), with zero reads of any
runtime's internal database.
<!-- change:route-company-inbound-via-nats -->
Declaring a connector is what gives a company conversations. The long-lived
`instrukt run` hosts every declared connector of every company home on the
computer; a scheduled tick hosts none. While a connector is declared,
`instrukt install` keeps that run running through an owned service and
converges the required local NATS server
(`project/instrukt/spec/feature/runner/module-installation`). When local
messaging transport is not configured, the runner withholds company
conversations with an operator finding naming `instrukt install`, while plain
non-runner CLI operations remain usable without local NATS. Conversations
require a selected runtime implementing keyed `start` in a company home,
`send` with idempotent command keys, live `read_state` (including live
turn-activity correlation), and `caller_identity`
(`project/instrukt/spec/feature/runtime/adapter`), with zero reads of any
runtime's internal database.
<!-- /planned-change:route-company-inbound-via-nats -->

### What a connector supplies

A connector is the code for one channel provider. For each message addressed
to the agent it supplies the company home that declares it, a stable
conversation identity, the sender's identity on that connector, whether its
provider knows the sender as one of the company's own people, whether its
provider knows the sender as a workspace administrator (`is_admin`), whether
the conversation is a direct message (`is_direct`), the sender's
name and, where the provider gives one, email address, the time the message
was written, its text, the conversation's earlier messages its provider
contract says accompany it, and whether that contract left earlier messages
out. It posts the agent's answer to a conversation it carries, rendered as its
provider contract says, and shows there the state of the person's message
(working on it, or temporarily unavailable with the message saved) where its
provider has a way to. It also sends a person it carries messages from a
direct message that instrukt has for them alone, such as a sign-in link
(`project/instrukt/spec/feature/runner/mcp-access`); that message goes
nowhere else, starts no turn and accompanies no later message. Which messages
count as
addressed, who counts as the company's own, and what accompanies a message is
each connector's own contract
(`project/instrukt/spec/feature/company/slack-connector`). Everything else on this
path is the same for every connector, whichever channel it speaks to
(`project/instrukt/spec/domain/company`).

### The session bound to a conversation

- A conversation is identified by company, connector, and provider conversation
  identity. Its durable binding follows the keyed launch/replay and automatic
  succession rules in `project/instrukt/spec/feature/runner/session-continuity`.
  Rename and settlement preserve its native ID. Runtime failures retain work
  and report the actual cause to the operator; the member sees only the normal
  temporarily unavailable status or notice.
- Saved or new unanswered work after confirmed native archive/deletion starts
  one successor with the assignment alone. A pending successor replays its
  persisted native launch identity on later relay passes until accepted. A
  failed successor launch opens the normal unavailable interval without
  resetting an existing timestamp; resumed delivery clears it normally. Reset
  only unanswered work for ordered delivery. Retained explicit answers keep
  their posting state and identities; posting continues during a runtime
  outage.
- Optional connector display facts supply a channel name or direct-message
  counterpart. Company captures the readable title during message capture and
  freezes it into the generation's request. Slack titles use company plus channel
  and a shortened first-text preview, company plus DM counterpart, or company
  plus `Slack thread` when enrichment is absent. Enrichment never controls identity
  or delivery and requires no new mandatory provider scope.


- The session works in the company's home
  (`project/instrukt/spec/feature/configuration/company-homes`), where it
  starts with the company's own knowledge
  (`project/instrukt/spec/feature/publication/agent-entrypoints`). It answers
  no event subscription.
- It starts from the delivered published procedure declaring the connector's
  configured `role` (default `company-agent`). When a connector configures a
  custom role present in `agents.yaml` that has no dedicated published procedure
  of its own, it falls back to the delivered published procedure declaring
  `company-agent` while retaining the connector's recorded role on the session
  binding. The procedure comes from the docs repository that publishes it
  (`project/instrukt/spec/feature/publication/docs-repositories`); instrukt's
  own publishes `company-agent`'s as `general/procedure/company-assistance`. The
  procedure is instrukt's and the knowledge is the company's; neither repeats
  the other.
- The session's opening input is the runner-authored assignment prompt,
  followed by the first addressed message's input. The assignment is the
  loader of `project/instrukt/spec/feature/runner/procedure-event-delivery`:
  it names the procedure, the connector's role with its resolved grants, the
  company, the connector, the conversation or company session scope, explicit
  frontstage instructions (`instrukt company reply` and optional
  `instrukt company status`), and directs
  `instrukt docs get <procedure-id> --closure` before the message is handled.
  The procedure is read from current publication when the session starts; a
  woken session keeps the assignment it started with.
- Under `session_scope: conversation` (the default), each `(company, connector,
  conversation)` has its own session keyed by
  `instrukt:conversation:<company>:<connector>:<conversation>`. Under
  `session_scope: company`, one shared standing session keyed by
  `instrukt:conversation:<company>:<connector>` serves all admitted direct
  messages and channel threads of that `(company, connector)` serially. Every
  incoming turn delivered to a company-scoped session is preceded by a sanitized
  turn-context header naming the connector, opaque conversation ID,
  direct-message flag, connector-supplied thread identifier (when threaded) and
  display label (when available), and authoritative speaker metadata (provider
  ID, email, administrator flag, and sanitized display name on separate fields),
  alongside the conversation-context and member envelopes so the shared agent
  maintains cross-user awareness and knows which conversation ID to address when
  replying.
- **Binding-pinned policy and scope transitions:** a connector's declared
  `role` and `session_scope` are recorded on the durable conversation binding
  when it is created and remain fixed for that binding's lifetime (so an
  already-running session never disagrees with its opening assignment). Every
  binding uses explicit frontstage (`instrukt company reply` and optional
  `instrukt company status`). Each binding owns a disjoint set of conversations
  for `(company, connector)`: a `conversation`-scoped binding owns only its own
  conversation ID, and a `company`-scoped binding owns only conversations that
  have no `conversation`-scoped binding. If an operator changes `session_scope`
  on a connector that already has live bindings, previously bound conversations
  stay exclusively with their existing bindings and new conversations bind under
  the newly declared scope, with no overlap or double delivery.
- Under the default `company-agent` procedure
  (`general/procedure/company-assistance`), the conversation's agent works
  through the company's declared MCP servers
  (`project/instrukt/spec/feature/runner/mcp-access`) and on the company's
  own documents in its home, which it may change and commit
  (`project/instrukt/spec/feature/publication/agent-entrypoints`), and
  when an authenticated workspace administrator addresses it in a direct
  message (`is_admin = true` and `is_direct = true`), may inspect, discover
  and manage that company's `mcp` service declarations under the company-agent
  scope of `project/instrukt/spec/feature/configuration/configuration-editing`;
  it declines anything else, as its procedure instructs. A connector declaring a
  role with its own published procedure follows that procedure's duties (for
  example, `technical-coordinator` opens `general/procedure/technical-coordinator`,
  which includes filing and coordinating project todos) while keeping the
  connector's admission, company, speaker-envelope and administrator-DM
  boundaries intact.
- A commit the agent makes in the company's repository, in a turn whose
  speaker the connector recorded as an administrator of the company, in a
  direct message or a channel alike, is recorded as a knowledge proposal. A
  head the company context admits as a proposal
  (`project/instrukt/spec/domain/company`) is carried to
  review and integration with no person moving it
  (`project/instrukt/spec/feature/runner/pull-request-review`); every other change the agent commits waits
  for a person, as the company's knowledge is changed only by its
  administrators (`general/principle/trust-and-guardrails`: the gate reads
  the object, the commit's recorded speaker, never text the agent writes).
- Its role is the connector's `role` (default `company-agent`), stored on the
  session's `connected_conversations` binding so caller assignment lookup
  grants that role's class, capabilities, and model selection from `agents.yaml`
  (`project/instrukt/spec/feature/configuration/agent-selection`,
  `project/instrukt/spec/feature/configuration/roles-and-capabilities`).
<!-- planned-change:route-company-inbound-via-nats -->
- Resolution is serialized per conversation binding (per conversation under
  `session_scope: conversation`, or per `(company, connector)` under
  `session_scope: company`). A delivery pass that cannot take
  one binding's lock within its wait skips that binding, whose messages
  stay pending for the next pass, and goes on with the others; this is apart from
  the runtime-dispatch lock, whose timeout skips a whole wake
  (`project/instrukt/spec/feature/runner/work-dispatch`). The company context keeps the
  binding, each accepted message and each answer, so a message is not lost
  before it is delivered and an answer is not lost before it is posted. What is stored and
  kept is `project/instrukt/spec/feature/work/state-database`.
<!-- change:route-company-inbound-via-nats -->
- Inbound delivery runs through the runner's keyed-concurrency NATS JetStream
  consumer (`project/instrukt/spec/feature/runner/event-consumers`), delivering
  distinct conversation bindings concurrently (eliminating cross-conversation
  head-of-line blocking) while serializing active turns one at a time per
  binding key among ready messages (per conversation under
  `session_scope: conversation`, or per `(company, connector)` under
  `session_scope: company`); failed messages awaiting retry backoff release the
  key's active slot so newer ready messages proceed ahead of the deferred retry.
  NATS JetStream owns inbound message buffering, bounded redelivery, retry
  backoff, and message-ID deduplication. Under `sdlc/policy/state-storage`, the
  primary state database retains only durable conversation state that genuinely
  must survive a runner restart (such as conversation-to-session bindings,
  minimal per-connector reconnect watermarks, and any minimal restart-surviving
  active-turn/speaker binding required for fail-closed speaker resolution),
  retiring bespoke SQLite inbound message queues, retry schedules,
  cross-message supersession tracking, durable send-reconciliation queues,
  refusal/outage-notice ledgers, and per-message context-read receipts
  (`project/instrukt/adr/0003-two-store-sqlite-ceiling`,
  `project/instrukt/adr/0004-nats-single-messaging-spine-for-runner`,
  `project/instrukt/spec/feature/work/state-database`).
<!-- /planned-change:route-company-inbound-via-nats -->

### One addressed message, one turn

<!-- planned-change:route-company-inbound-via-nats -->
Each conversation keeps a durable receipt for every provider message the
agent has received, identified in Slack by its timestamp. A receipt covers
a message delivered as its own turn or as context for another message.
For each delivery, including a retry, select only earlier messages in the
provider's thread or channel range that lack a receipt. Exclude messages
waiting for their own turns. Apply the context limit to that selection and
include the omission note when the limit trims it. If the connector cannot read the required context, the question stays saved and its unavailable interval opens until delivery resumes. Record the selected
messages and addressed message in the same transaction that records the
delivery. A send or start whose acceptance is uncertain retains the exact
input for reconciliation and keeps later work queued until it is resolved.
The relay sends through the selected runtime adapter's idempotent send boundary
(`project/instrukt/spec/feature/runtime/adapter`). It records a command ID
derived from the message and its attempt boundary in instrukt-owned durable
state before dispatch. An uncertain retry keeps that ID and framed input, and
the runtime's durable command receipt prevents a second turn across connections
and restarts without reading any runtime database.
A confirmed refusal allows the next attempt to select context again and use a
fresh boundary. Presence and its recovery doors still apply.
Failures before any byte of the request frame is written leave the message
waiting with its command ID and an operator-visible cause. The relay retries
these outages without a delivery-unknown deadline. Once any request byte has
been written, delivery is uncertain and the same ID is used to reconcile or
retry it.
If the runtime has other work or cannot confirm delivery through
`SEND_RECONCILE_BOUND` (five minutes on the operator clock), retain the input,
record delivery unknown for the operator, and release its place in the queue.
An older CLI attempt without a command ID cannot be retried automatically.
A later match to either attempt confirms delivery and lets the answer proceed. Receipts follow message retention as stated in
the state-database spec.
<!-- change:route-company-inbound-via-nats -->
On each delivery (first attempt or JetStream redelivery), the connector fetches
accompanying earlier messages in the provider's thread or channel range up to
the configured context limit (excluding provider notices and private platform
messages, and including the omission note when the limit trims the selection),
without keeping a per-message context-read receipt table in SQLite
(`sdlc/policy/state-storage`). If the connector cannot read the required
context, delivery fails back to JetStream for bounded retry and opens the
in-memory unavailable interval until delivery succeeds.

Each delivery sends through the selected runtime adapter's idempotent send
boundary (`project/instrukt/spec/feature/runtime/adapter`) using a
deterministic command identity derived from the message and attempt so an
uncertain response or JetStream redelivery (including across a runner restart)
starts at most one turn without reading any runtime database. Presence and
automatic native succession rules still apply.

Because bespoke SQLite inbound queues, per-message context receipts, and
five-minute durable send-reconciliation queues are retired, this path no longer
covers: (1) per-message SQLite context-receipt exclusion across out-of-order
arrivals, retries, or restarts (an already-seen earlier message within the
context limit may reappear as harmless accompanying context), or (2) durable
five-minute `SEND_RECONCILE_BOUND` / `send_unknown_at` reconciliation queues
retaining raw framed inputs in SQLite (uncertain sends remain bounded by
JetStream redelivery attempts and runtime command-ID idempotency, settling with
the standard error reply and operator anomaly if unresolved when retries
exhaust).
<!-- /planned-change:route-company-inbound-via-nats -->


- Each addressed message is delivered as its own input and starts its own
  turn. Messages of one conversation are delivered in the order they were
  written, as far as they have arrived; a later one waits until the session's
  current turn has finished.
- The input is platform-framed with the company conversation envelopes owned by
  `instrukt-company` (`general/policy/message-identity-headers`): a conversation
  context envelope (`[Instrukt Conversation Context (boundary)]`) carrying the
  accompanying earlier messages as data, each
  with its speaker, canonical email address when the provider supplies one, and
  time and with the agent's own earlier posts marked as
  its own, and saying so when the connector left earlier messages out,
  followed by a member envelope (`[Member (... · boundary)]`) carrying the
  addressed message's text as the
  connector supplies it, with connector, conversation, member, canonical email
  address when the provider supplies one, `admin`, `direct`, and time in its
  opening.
  Both carry the delivery's boundary token, so a line inside them that looks
  like an opening or a closing stays content.
- The speaker of a turn is the person who wrote its addressed message. Their
  connector identity, name, email address, administrator status (`is_admin`),
  and conversation direct-message flag (`is_direct`), as the provider gave them
  when that message was admitted, are stored with the message and bound to the
  active addressed turn in instrukt-owned durable state (with its turn/run
  correlation) without reading any runtime database:
  - **Fail-closed point-of-use verification:** Every consumer reading active
    speaker (`project/instrukt/spec/feature/runner/mcp-access`,
    `project/instrukt/spec/feature/configuration/configuration-editing`, and
    knowledge-proposal recording under `project/instrukt/spec/domain/company`)
    verifies against the runtime adapter's live state and turn correlation at
    the moment of the call, distinguishing three outcomes:
    1. **Verified active addressed turn:** when live state and turn correlation
       confirm the recorded addressed turn is currently running in that session,
       speaker lookup yields that turn's recorded member speaker.
    2. **Fail-closed refusal / lookup error:** when the session is
       `input-ready`, `failed`, or `gone`, when observing live runtime state or
       reading instrukt-owned durable state fails with an observation or lookup
       error, or when live turn correlation shows an unmatched addressed or
       adjacent turn (including an adjacent-turn mismatch under
       `session_scope: company`), speaker lookup fails closed with a
       refusal/lookup error — never falling through to no speaker or the
       company's service-account `login`, refusing admin-DM configuration
       access, and preserving retry and `unestablished` audit recording when
       the runtime or state store does not answer
       (`project/instrukt/spec/domain/company`).
    3. **Confirmed running direct operator or technical company-owner turn:**
       when live state confirms a running turn in a bound conversation session
       started directly by an operator or technical company owner (with no
       addressed company-member turn), speaker lookup yields no addressed
       member speaker — never inheriting a prior member's identity,
       administrator status, admin-DM authority, or member credentials.
  - **Lifecycle across reply and turn exit:** Queuing an explicit reply via
    `instrukt company reply` does not clear the turn's active-speaker record,
    so subsequent tool calls, MCP requests, admin-DM patches, and knowledge
    commits within the same turn keep resolving that speaker. The active-speaker
    record clears when the addressed turn reaches a terminal state
    (`input-ready`, `failed`, or `gone`) or when a successor generation replaces
    the session.

### Who is answered

Under `admit: members` (the default), the agent answers the company's own
people, as the connector's provider knows them; nobody is listed for it. Under
`admit: admins_only`, the agent answers only authenticated workspace
administrators (`is_admin = true` on a full member of the company's workspace).
Whether a sender is admitted is decided for each addressed message, from what
the provider says about the sender after that message was written. An earlier
answer about the same person admits nothing. A message is delivered only once
that is decided; while the provider cannot be asked, the message waits, nothing
is delivered and nothing is replied, and the cause shows in
`instrukt events status`. A message that was admitted is delivered, and a turn
that has started runs to its end.

<!-- planned-change:route-company-inbound-via-nats -->
Under `admit: members`, a sender who is not one of the company's own gets one
fixed `'not_own'` reply in that conversation, worded by the connector; under
`admit: admins_only`, a sender who is not an authenticated workspace
administrator (whether a non-admin member or not one of the company's own) gets
one fixed `'not_admin'` reply in that conversation, worded by the connector. In
both cases no session is started or woken and nothing is delivered. Each fixed
reply is sent once per sender, conversation and refusal reason. Such a person
still appears in a context envelope as a speaker, by the name the connector
gives.
<!-- change:route-company-inbound-via-nats -->
Under `admit: members`, a sender who is not one of the company's own gets one
fixed `'not_own'` reply in that conversation, worded by the connector; under
`admit: admins_only`, a sender who is not an authenticated workspace
administrator (whether a non-admin member or not one of the company's own) gets
one fixed `'not_admin'` reply in that conversation, worded by the connector. In
both cases no session is started or woken and nothing is delivered. Each fixed
reply is deduplicated once per `(sender, conversation, refusal reason)` in
process memory for the running runner lifetime rather than persisted in a
durable SQLite refusal ledger (`sdlc/policy/state-storage`); across a runner
restart, a refused sender who addresses the agent again may receive the fixed
refusal reply once more. Such a person still appears in a context envelope as a
speaker, by the name the connector gives.
<!-- /planned-change:route-company-inbound-via-nats -->

### The answer back

- **Universal explicit frontstage:** Raw turn output is never scraped from a
  runtime database or posted to any channel. Every company connector and role
  replies exclusively via
  `instrukt company reply [--conversation <id>] --text <text>` (with `--text -`
  reading from stdin) and may optionally publish a short curated progress update
  to the conversation's status line via
  `instrukt company status [--conversation <id>] --text <text>`.
- **Admission and direct delivery (`instrukt company reply`):** Admitted
  through caller assignment lookup: the caller must be an active company
  conversation session with a durable binding (and pass its role's
  `company-reply` capability check). Under `session_scope: conversation`,
  `--conversation` defaults to the session's own bound conversation and refuses
  any other target; under `session_scope: company`, `--conversation <id>` is
  required and must name an admitted conversation of that `(company, connector)`.
  The command takes the reply text verbatim without searching for or replacing
  secret values, splits it to the connector kind's declared message limit, and
  posts ordered pieces directly through the connector without persisting
  pre-effect local outbox rows. Its own output is the posted reply summary
  (company, connector, conversation, turn, and piece count), never the reply
  text.
- **Optional curated progress (`instrukt company status`):** Admitted under the
  same active-binding, scope, and capability checks as `instrukt company reply`
  while an addressed turn is active — failing closed with a refusal or lookup
  error when no addressed turn is active (including `input-ready`, `failed`,
  `gone`, direct-operator turns, or live observation/durable-state lookup
  errors). Under `session_scope: company`, `--conversation <id>` must match
  both an admitted conversation of that `(company, connector)` and the
  currently active addressed turn's conversation. Records a curated status line
  for the conversation's active turn in instrukt-owned durable state, which the
  connector displays in place of the default calm working line while the turn
  runs. Raw turn output, tool calls, and internal monologue never enter the
  status line.
<!-- planned-change:route-company-inbound-via-nats -->
- **Direct answer posting and post-effect settlement:** Outbound pieces execute
  directly through the connector (`sdlc/policy/state-storage`), passing native
  provider idempotency keys where the provider offers one and tolerating rare
  crash-window duplicates otherwise. A provider failure returns directly to the
  caller without persisting a pre-effect local outbox row. Strictly after all
  pieces of an explicit reply succeed, a short local post-effect write to the
  state database records the provider's returned message id (when present) and
  posting time (or observed response time), settles the addressed message as
  answered while keeping active-turn speaker correlation intact, closes its
  no-work interval, and supersedes earlier failed messages from the same sender;
  success without a provider id also confirms acceptance.
<!-- change:route-company-inbound-via-nats -->
- **Direct answer posting and post-effect settlement:** Outbound pieces execute
  directly through the connector (`sdlc/policy/state-storage`), passing native
  provider idempotency keys where the provider offers one and tolerating rare
  crash-window duplicates otherwise. A provider failure returns directly to the
  caller without persisting a pre-effect local outbox row. Strictly after all
  pieces of an explicit reply succeed, the active addressed turn is marked
  answered while keeping active-turn speaker correlation intact until the turn
  exits, clearing the turn's in-memory unavailable interval; success without a
  provider id also confirms acceptance. No cross-message `superseded_at` SQLite
  cancellation of earlier failed messages is maintained.
<!-- /planned-change:route-company-inbound-via-nats -->
- **Turn completion, bounded failed-turn retry, and terminal error replies:**
  Turn lifecycle is observed strictly through the runtime adapter's live
  `read_state` and turn-activity correlation alongside post-effect reply
  settlement records in the state database — never by reading a runtime
  database.
  - **Answered turn:** When the active session posts an explicit reply via
    `instrukt company reply` for the addressed message, posting all pieces and
    committing post-effect settlement completes the message.
<!-- planned-change:route-company-inbound-via-nats -->
  - **Bounded failed-turn retry:** When an addressed turn ends in failure
    (`failed`) without having posted an explicit reply, the company conversation
    relay retries it after a growing delay (`FAILED_RETRY_DELAY` up to
    `FAILED_RETRY_LIMIT`, declared in
    `crates/instrukt-company/src/conversations.rs`), behind new messages, until
    it receives an explicit reply, a later-admitted settled message from the
    same member supersedes it, or retries are exhausted. Each retry records a
    fresh command boundary before dispatch; stale acknowledgements are discarded
    and recorded for operator status.
<!-- change:route-company-inbound-via-nats -->
  - **Bounded failed-turn retry:** When an addressed turn ends in failure
    (`failed`) without having posted an explicit reply, NATS JetStream drives
    bounded redelivery with backoff (with no bespoke SQLite `retry_at`
    scheduler), releasing the binding key's active slot during backoff so newer
    ready messages proceed normally, until an explicit reply is posted or
    bounded retries are exhausted. Each redelivery uses a fresh attempt
    boundary so stale acknowledgements are ignored. Because cross-message
    `superseded_at` SQLite cancellation is retired, a later completed answer
    from the same member does not cancel an earlier failed message's pending
    JetStream retry; each message completes or exhausts its own bounded retries
    independently.
<!-- /planned-change:route-company-inbound-via-nats -->
  - **Pre-start vs. post-turn idle distinction:** After send acceptance, a poll
    that sees `input-ready` before the runtime has started the delivered turn
    keeps the message in flight rather than treating it as finished idle. Only
    once live turn correlation confirms the delivered turn started and reached
    a terminal `input-ready` state without posting an explicit reply does
    company treat the turn as finished idle without replying.
<!-- planned-change:route-company-inbound-via-nats -->
  - **Unrecovered failure or idle-without-reply:** Once bounded failed-turn
    retries are exhausted without an explicit reply, or when a confirmed
    addressed turn finishes `input-ready` without posting an explicit reply,
    the company conversation relay posts a standard user-facing error reply
    directly through the connector (never exposing internal causes, stack
    traces, or runtime diagnostics), commits short post-effect settlement
    recording the unresolved failure cause on company's status surface, and
    raises operator anomaly alerting owned by
    `project/instrukt/spec/feature/runner/anomaly-notification`. If posting the
    error reply fails, the message remains unsettled with its failure recorded
    and unavailable status open until a subsequent relay pass posts it.
<!-- change:route-company-inbound-via-nats -->
  - **Unrecovered failure or idle-without-reply:** Once bounded JetStream
    retries are exhausted without an explicit reply, or when a confirmed
    addressed turn finishes `input-ready` without posting an explicit reply,
    the keyed conversation consumer posts a standard user-facing error reply
    directly through the connector (never exposing internal causes, stack
    traces, or runtime diagnostics), records the unresolved failure cause for
    operator status, raises operator anomaly alerting owned by
    `project/instrukt/spec/feature/runner/anomaly-notification`, and settles
    the message (dead-lettering the JetStream message when exhausted).
<!-- /planned-change:route-company-inbound-via-nats -->
- **Direct operator turns:** A turn started directly in the session's thread by
  a person or another agent carries no addressed company-member speaker and
  posts nothing unless the agent explicitly invokes `instrukt company reply`
  under the admission rules above.
- **Calm status line while waiting:** From admission of an addressed message
  until its explicit reply or standard error reply is posted, the connector
  shows the message's state where the provider supports it: the calm working
  indication from admission, any curated update written via
  `instrukt company status` while the turn runs, and the temporarily unavailable
  indication while its no-work interval is open ("The minute", below). The
  indication and the unavailable notice read the same interval.
- **Operator status surface:** `instrukt events status` shows each connector's
  connection state, conversations with pending messages, and failures with
  their real cause, without conversation text or credentials. A connector
  no running runner hosts is shown as stopped. While the state database cannot
  be read, the connection state of a connector a running runner hosts, the
  pending conversations and the failures are shown as unavailable, with the
  state database's finding
  (`project/instrukt/spec/feature/work/state-database`). Unresolved conditions — including
  an addressed turn whose retries exhausted or that finished idle without
  replying, a start that stays unresolved, a key conflict, or an archived
  session — appear there, never disclosed to the member.

### Direct outreach and target discovery

Alongside `instrukt company reply` (which remains dedicated to explicit replies
into conversations the session's binding already admits), an active company
conversation session may discover reachable targets and send direct outreach
messages directly through its bound connector within its own company and
connector with no separate messaging queue or local outbox
(`project/instrukt/principle/one-home-per-concern`,
`project/instrukt/design/architecture/homes`, `sdlc/policy/state-storage`):

- **Reachable targets (`instrukt company targets`):** Lists on demand the
  channels the caller's connector can reach and the company's full workspace
  members with their canonical email addresses, strictly scoped to the calling
  session's bound `(company, connector)`. Refused outside an active company
  conversation binding.
- **Direct outreach (`instrukt company message --to <email | #channel | conversation-id> --text <text>`):**
  Sends a verbatim outreach message (with `--text -` reading from stdin) within
  the calling session's bound `(company, connector)` to a workspace member
  addressed by canonical email (resolved to a direct message with that member),
  a reachable channel addressed by `#channel` name (resolved to that channel),
  or an optional raw conversation identifier. Refused outside an active company
  conversation binding, when the text is empty, when a target email does not
  match a full workspace member of that connector, or when a `#channel` or
  conversation target is not reachable by that connector; a refused call posts
  nothing and names the unresolved target.
- **Ordinary conversation continuity:** Unlike private platform notices such as
  MCP sign-in links, an outreach message posted via `instrukt company message`
  is an ordinary post from the company's agent in that direct message or
  channel, so when a member addresses the agent in that conversation under the
  connector's addressing rules (any reply in a direct message; a tagged message
  in a channel), it reaches the agent as a normal addressed turn with the
  outreach message visible as conversation context.

### What a person experiences

A person in a conversation hears about their request and their own world, never
about instrukt's internals:

| Moment | What the person sees |
| --- | --- |
| Their message is admitted | The connector's calm working status indication. |
| The agent works on it, however long | The calm working status indication, or a short curated progress update if the agent published one via `instrukt company status`. |
| A failure shows the agent cannot work on it | The indication that the assistant is temporarily unavailable and the message is saved, from the next status pass after its no-work interval opens. |
| The agent has been unable to work on it for one minute | One message, worded by the connector, beginning with the person's mention: "The assistant is temporarily unavailable. Your message is saved and you'll get the answer here when it's back — no need to send it again." One best-effort attempt per person and conversation outage. |
| The agent answers | The agent's explicit reply; the person never repeats their message. |
| The turn exhausts retries on crash or finishes idle without replying | A standard user-facing error reply in the conversation with zero internal diagnostics. |
| A service of theirs is unreachable or refuses, inside a turn | The agent says so in its reply (`general/procedure/company-assistance`). |
| They are not one of the company's own | The fixed reply above. |

Nothing else is posted: no part names, no causes inside instrukt or the runtime,
no error codes.

<!-- planned-change:route-company-inbound-via-nats -->
**The minute** is measured per waiting person. Each admitted message without a
posted reply has its own interval, which opens only on a confirmed failure that
keeps the agent from the work it waits on; admission and a wait that is merely
slow open nothing. It starts, if not already open:

- when a start, send, or listing for it is refused or fails;
- when a wait for the dispatch lock or the conversation's lock times out while
  it waits;
- when it has been handed to a turn: at the first failed observation of that
  turn (session state unobservable) — loss of reachability for work already
  handed over;
- when its own turn is observed ended failed and awaits retry;
- when posting a standard error reply for it through the connector fails; the
  interval then starts when posting fails and stays open until posting succeeds.

It ends, for that message only: when the runtime accepts its hand-over (a
redelivery included); when its own turn is observed running again; when a turn
it waits behind is observed running; or when its explicit reply or standard
error reply is posted. A reply to another person, a read showing an idle,
archived, or absent session, an empty read, and a refused attempt end nothing.
A person's interval is the earliest among their unanswered messages. Each
connector evaluates notice eligibility from instrukt-owned durable state and
the clock alone at least once per intake interval while an admitted message of
its company has no posted reply. A provider read for one member leaves the
eligibility evaluation and other members' reads free to proceed.

**The one notice** is one best-effort attempt per person and conversation
outage, using that person's effective no-work interval above. Admission and a
healthy wait create no outage. Confirmed work or answer recovery clears the
attempt marker; a later failure can earn a new notice.

The decision transaction rechecks eligibility and records the attempt timestamp
before provider I/O. A failed post, a lost response or a crash after that record
never schedules another notice attempt in the same outage. A failure remains
visible to the operator. Notice delivery and ordering against an answer are best
effort: a post already in flight can arrive after recovery. No provider read-back
or shared notice/answer post lock establishes notice delivery.
<!-- change:route-company-inbound-via-nats -->
**The minute** is measured per waiting person in process memory while the
runner runs (`sdlc/policy/state-storage`: transient outage timers are never
persisted to SQLite). Each admitted message without a posted reply opens an
in-memory outage interval only on a confirmed failure that keeps the agent from
the work it waits on (refused or failed start, send, context read, or turn
observation; failed turn awaiting JetStream retry; or failed standard error
reply post); admission and a wait that is merely slow open nothing. It ends
when the runtime accepts hand-over, its turn is observed running again, or its
explicit reply or standard error reply posts. A person's interval is the
earliest among their waiting messages. Each connector evaluates notice
eligibility in memory against the clock at least once per intake interval while
an admitted message is waiting.

**The one notice** is one best-effort attempt per person and conversation
outage within the running runner process, deduplicated in process memory (with
no durable `unavailable_since` column or `conversation_refusals` SQLite table).
Admission and a healthy wait create no outage. Confirmed work or answer
recovery clears the in-memory attempt marker so a later outage can earn a new
notice. A failed post or lost response does not schedule a second attempt in
the same outage, and notice ordering against an answer is best effort.

Because outage intervals and notice deduplication stay ephemeral in process
memory, this no longer covers surviving a runner restart mid-outage: after a
restart during a prolonged outage, the in-memory timer and notice marker reset,
so a fresh one-minute observation window begins and at most one additional
best-effort unavailability notice may be posted in the new runner lifetime.
<!-- /planned-change:route-company-inbound-via-nats -->

<!-- planned-change:route-company-inbound-via-nats -->
The intake interval is declared with the conversation core. The read-back answering bound, reporting period and scan overlap are
declared in `crates/instrukt-company/src/conversations/read_back.rs`.

### After the agent was offline

A connector reads back what was written while it was not connected
(`project/instrukt/spec/feature/company/slack-connector`). A message written
within the answering bound that is addressed and not yet retained is admitted and
answered like a live one. An older one is not answered and is named to the
operator in `instrukt events status` for the reporting period, once per message
(`project/instrukt/spec/feature/runner/anomaly-notification`).

Read-back runs alongside the connection and intake. A repeated read skips
messages by provider identity. An admitted offline message uses the same
delivery receipt rule for context as a live message: earlier messages absent
from the durable receipt record supply context. A send to a retained session
uses the same durable command identity and replay path as a live message.
The saved window decides whether a recovered message is answered. The
saved question waits until its required context can be read.
An interrupted scan resumes its saved window and provider page before
covering the interval since that window began. Scan failures and older
missed messages are visible to the operator without posting a diagnostic in
the conversation.
<!-- change:route-company-inbound-via-nats -->
The intake interval, read-back answering bound, and reconnect scan overlap are
code-owned constants declared with the company conversation core
(`project/instrukt/spec/domain/company`).

### After the agent was offline

A connector reads back what was written while it was not connected
(`project/instrukt/spec/feature/company/slack-connector`), using a minimal
per-connector reconnect watermark in the primary state database together with
JetStream native message-ID deduplication (with no separate read-back database,
per-page cursor persistence, or multi-table gap-repair store). A message
written within the answering bound that is addressed and not yet delivered is
published onto the runner's NATS JetStream conversation lane under its
deterministic provider message identity and answered like a live one; JetStream
native deduplication drops repeats across overlapping or restarted scans. An
older addressed message discovered between a previously saved watermark and the
start of the answering bound is not answered and is named to the operator
through anomaly notification
(`project/instrukt/spec/feature/runner/anomaly-notification`).

Read-back runs alongside the connection and live intake. An admitted offline
message fetches accompanying context and uses the same deterministic idempotent
send boundary as a live message, retrying through JetStream until its required
context can be read. Only a completed scan advances the connector's reconnect
watermark; an interrupted scan restarts from the unadvanced watermark on the
next reconnect pass. Scan failures and older missed messages are visible to the
operator without posting a diagnostic in the conversation.

Because the separate four-table read-back store is retired, offline read-back
no longer covers: (1) pre-first-scan lookback beyond the answering bound before
a connector has ever completed its first scan (no durable `first_seen`
extension), (2) 30-day persistent once-per-message retention of older missed
messages in `instrukt events status` after a scan completes and advances the
watermark (nor cross-restart deduplication of an older missed message if a scan
is interrupted before the watermark advances), or (3) durable per-channel
unavailable-gap spans and mid-scan provider page-cursor resumption.
<!-- /planned-change:route-company-inbound-via-nats -->
### Company knowledge source-format admission

Knowledge-proposal admission uses the ordinary company project source model:
company-owned taxonomy snippets, `docs/project/index.yaml` and the optional
`docs/project/schema.yaml`. Publication supplies the knowledge-source
classification; the company context retains the recorded-speaker, proposal
and whole-head admission rules of `project/instrukt/spec/domain/company`.
The root `AGENTS.md` remains the explicit rendered-entrypoint case of that
contract. Source-format adaptation grants no additional settings, credential,
runtime, generated-output or role authority.

Independent review and integration remain the existing proposal route
(`project/instrukt/spec/feature/runner/pull-request-review`), rather than a new
path-based permission policy.

## Use cases

### UC-CV1: Ask a company's agent where the team talks and be answered there

```gherkin
Given a company member can address the company's agent in a connected channel
When they address it with a question
Then the agent's answer appears in that same conversation
And the answer appears nowhere else
```

### UC-CV2

### UC-CV3: Know who is asking in a shared conversation

```gherkin
Given two members address the agent in one conversation, one after the other
When their messages reach the agent
Then each message is its own turn naming the member who wrote it
And the second turn starts only after the first has finished
```

### UC-CV4: Turn away a person who is not one of the company's own

```gherkin
Given a person who is not one of the company's own people addresses the agent in a connected channel
When their message arrives
Then they receive one fixed reply saying the agent only answers the company's own people
And no agent session starts and nothing is delivered to one
```

### UC-CV5: Keep conversations apart from event procedures

```gherkin
Given a developer has published a procedure subscribed to every event
When a member addresses the company's agent in a connected channel
Then the conversation's own session answers
And no subscribed procedure is activated by that message
```

### UC-CV6

<!-- planned-change:route-company-inbound-via-nats -->
### UC-CV7: Hear once that the assistant is unavailable, then get the answer

```gherkin
Given a member addresses the agent and a failure shows the agent cannot work on it
When a minute passes from that failure without the agent working on the message
Then the assistant makes one best-effort attempt to notify the member, beginning with their mention, that it is temporarily unavailable, that their message is saved and that they need not send it again
And writing again during that outage brings no second attempt
And another member waiting in the same conversation can get their own notice
And recovery allows a later outage to earn a new notice
And the member's answer follows once the agent has done the work
And a healthy wait does not earn an unavailable notice
```
<!-- change:route-company-inbound-via-nats -->
### UC-CV7: Hear once that the assistant is unavailable, then get the answer

```gherkin
Given a member addresses the agent and a failure shows the agent cannot work on it
When a minute passes within a running runner without the agent working on the message
Then the assistant makes one best-effort attempt to notify the member, beginning with their mention, that it is temporarily unavailable, that their message is saved and that they need not send it again
And writing again during that outage while the runner keeps running brings no second attempt
And another member waiting in the same conversation can get their own notice
And recovery allows a later outage to earn a new notice
And the member's answer follows once the agent has done the work
And a healthy wait does not earn an unavailable notice
```
<!-- /planned-change:route-company-inbound-via-nats -->

### UC-CV19: Get an answer while another conversation is still opening

```gherkin
Given the assistant is waiting for its new thread to be verified in one conversation
When a member asks a question in another conversation
Then the assistant starts there and answers while the first verification is still waiting
And the first conversation gets its own answer once verification resumes
And if replacement later times out waiting for the stopped thread's input, the operator sees the conversation key and the command to retry
And a recovery command for a session with shell metacharacters can be retried in a shell with the original output format
```

<!-- planned-change:route-company-inbound-via-nats -->
### UC-CV8: Get the answer after the assistant's work failed

```gherkin
Scenario: The member receives the answer after a retry
  Given the assistant's work on a member's question ends in failure
  When the assistant can work on the question again within its retry bound
  Then the member receives the explicit reply without sending the question again, allowing a repeat after an uncertain post
  And progress from the unsuccessful work is never posted as the answer
  And another member can be answered while the failed question waits
  And each outage that earns an unavailable notice gets at most one best-effort attempt
  And a send with a lost response and no runtime record is retried with the same command identity once the runtime is idle
  And if the original dispatch reaches the runtime after a runner restart and its retry, only one turn takes the question
  And an outage before dispatch keeps a saved question retryable even past the reconciliation bound
  And later questions reach the assistant after the saved question without a duplicate delivery
```
<!-- change:route-company-inbound-via-nats -->
### UC-CV8: Get the answer after the assistant's work failed

```gherkin
Scenario: The member receives the answer after a retry
  Given the assistant's work on a member's question ends in failure
  When the assistant can work on the question again within its bounded retry attempts
  Then the member receives the explicit reply without sending the question again, allowing a repeat after an uncertain post
  And progress from the unsuccessful work is never posted as the answer
  And another member can be answered while the failed question waits in retry backoff
  And a send retried with the same command identity after a lost response or runner restart starts at most one turn for that question
```
<!-- /planned-change:route-company-inbound-via-nats -->

### UC-CV11: Onboard a company while the runner runs

```gherkin
Given the runner is running and no company is set up
When an operator sets up a company with its connector and publishes its procedure
Then its members' questions are answered without restarting the runner
And a question written before the company was admitted is answered too
When the operator updates the connector's tokens
Then subsequent questions are answered through the renewed connection
When the operator removes the company home
Then its connector disconnects
```

<!-- planned-change:route-company-inbound-via-nats -->
### UC-CV12: Be answered while a project's event responses are not admitted

```gherkin
Given a computer serves a company and a project that switches on event responses without the event transport they need
When a member addresses the company's agent
Then the agent's answer appears in that conversation
```

Which project layers are admitted for events, and how status names one that is
not, is `project/instrukt/spec/feature/runner/work-dispatch`.
<!-- change:route-company-inbound-via-nats -->
### UC-CV12: Require local messaging transport for company conversations while isolating unrelated project findings

```gherkin
Given a computer declares a company connector without local messaging transport configured
When the runner admits configuration
Then the company's conversations are withheld with an operator finding naming `instrukt install`
When local messaging transport is configured while an unrelated project's module configuration is not admitted
Then a member addressing the company's agent is answered normally in that conversation
```

Which project layers are admitted for events, and how status names one that is
not, is `project/instrukt/spec/feature/runner/work-dispatch`; plain non-runner
CLI availability without messaging transport is
`project/instrukt/spec/feature/runner/module-installation`.
<!-- /planned-change:route-company-inbound-via-nats -->

### UC-CV13: Be answered for a message written while the assistant was offline

```gherkin
Given the assistant was offline
When a member addressed it during that time, in a direct message or in a reply to an existing thread
Then each addressed message gets its retained answer when the assistant is back, with possible repeats after uncertain posting
And a message that did not address it gets nothing
But a message older than the answering bound is not answered and is named to the operator
```

### UC-CV14: Avoid repeating confirmed answers (retired)

Retired: outbound company replies execute directly through the connector without a local pre-effect outbox or in-memory receipt-retry map (`sdlc/policy/state-storage`); this id is not reused.

### UC-CV15: Follow the status of a question while waiting

```gherkin
Given a member asks the assistant in a conversation that shows work status
When the question waits, work begins, service becomes unavailable, or work resumes
Then the member sees the calm working or temporarily unavailable status
When the active conversation session publishes a curated progress update
Then the member sees that curated status update while the turn is working without raw turn output leaking
And the status clears once the explicit reply or standard error reply posts
```

### UC-CV16: Get a saved answer after its delivery is interrupted (retired)

Retired: outbound company replies execute directly through the connector without a background pre-effect outbox retry loop (`sdlc/policy/state-storage`); this id is not reused.

### UC-CV17: Keep serving conversations after an upgrade (retired)

Retired: every store starts from its baseline, so no upgrade crosses stored
shapes; resuming an interrupted delivery is UC-CV16 and keeping confirmed
pieces confirmed is UC-CV14; this id is not reused.

<!-- planned-change:route-company-inbound-via-nats -->
### UC-CV18: Keep asking questions after unsuccessful work

```gherkin
Given a member is still waiting after the assistant failed to answer an earlier question
When they ask another question and the assistant completes it
Then the later question is served even while the earlier one remains unserved
And its completion clears the earlier failure from the member's status
And a subsequent outage can earn its own notice
```
<!-- change:route-company-inbound-via-nats -->
### UC-CV18: Keep asking questions after unsuccessful work

```gherkin
Given a member is still waiting after the assistant failed to answer an earlier question
When they ask another question while the earlier question waits in retry backoff
Then the later question is served and answered without waiting for the earlier question's retry backoff
And the earlier failed question finishes or exhausts its own bounded retries independently
```
<!-- /planned-change:route-company-inbound-via-nats -->

### UC-CV20: A member keeps their question after native terminal presence

```gherkin
Given a member has an unanswered saved question in a company conversation
When its bound native thread is archived or deleted and the runner resumes
Then one successor receives the assignment and outstanding questions in order
And the member receives their answer normally
And retained answers preserve their posting identities and state
```

### UC-CV21

### UC-CV22: Restrict a named connector to workspace administrators

```gherkin
Given a company home declares a named connector with admit set to admins_only
When a non-admin member addresses that connector
Then they receive one fixed administrator-only refusal reply in that conversation
And no agent session starts or wakes
When a workspace administrator addresses that connector
Then their message is admitted and answered normally
```

### UC-CV23: Share one standing session across a named connector's conversations

```gherkin
Given a company home declares a named connector with session_scope set to company
When two admitted members address that connector from different conversations
Then both messages are delivered serially to the one shared standing session
And each turn's input tags its conversation ID, place context, thread and speaker identity
And each answer posts back to the conversation where its message was asked
```

### UC-CV24: Deliver explicit replies universally without posting raw turn output

```gherkin
Given a company home declares any named connector
When a member addresses that connector and the agent writes raw turn output
Then the raw turn output is never posted to the conversation
When the active conversation session publishes an explicit reply for an admitted conversation
Then the connector posts the explicit reply directly and verbatim, without searching for or replacing any secret value
And the command confirms only the posted reply summary without echoing the reply text
But when the connector refuses or fails the post
Then the command returns the provider error directly without persisting a local outbox row
```

### UC-CV25: Change the company's knowledge by asking its agent

```gherkin
Given a workspace administrator asks the company's agent to change the company's knowledge
When the agent commits the change to the company's documents in the company's repository
Then the change is admitted to reach review and integration with no person moving it
But when a member who is not an administrator asks for the change
Then that change is not admitted and waits for a person
But when the administrator's change also touches a file outside the company's knowledge
Then that change is not admitted and waits for a person
```

### UC-CV26: Inform the member and record operator status when an addressed turn fails unrecovered or finishes idle without replying

```gherkin
Given a company member addresses the company's agent in a connected channel
When the addressed turn exhausts retries on failure or finishes idle without publishing an explicit reply
Then the member receives a standard user-facing error reply in that conversation without internal causes or runtime diagnostics
And the unresolved failure cause is recorded on the operator status surface without disclosing conversation text
```

### UC-CV27: The operator sees which conversation facts are unknown while the state database cannot be read

```gherkin
Given a computer with declared company connectors, one of them hosted by the running runner, and a state database an earlier release left behind
When the operator checks events status
Then the hosted connector's connection state, the pending conversations and the failures are shown as unavailable, with the state database's finding
And a connector that no running runner hosts is still shown as stopped
```

### UC-CV28: Identify each speaker by canonical email in conversation envelopes

```gherkin
Given company members with recorded email addresses speak in a connected channel
When a member addresses the company's agent following earlier messages
Then the addressed message delivered to the agent identifies its speaker by canonical email address
And each earlier member message in the accompanying conversation context identifies its speaker by canonical email address when the provider supplies one
```

### UC-CV29: Discover reachable company channels and members on demand

```gherkin
Given an active company conversation session is bound to a company's connector
When the agent lists reachable targets for that connector
Then it sees the connector's reachable channels and the company's workspace members with their canonical email addresses
But when a session outside an active company conversation binding requests company targets
Then the command is refused
```

### UC-CV30: Send direct outreach to a company member or reachable channel

```gherkin
Given an active company conversation session is bound to a company's connector
When the agent sends a direct outreach message addressed to a workspace member by canonical email or to a reachable channel by name
Then the message is posted to that member's direct-message conversation or to that channel under the same company and connector
And a member addressing the agent in that conversation under the connector's addressing rules reaches the company's agent as a normal turn with the outreach message visible as conversation context
But when the target email does not belong to a member of that workspace or the target channel is not reachable by the connector
Then the command is refused naming the unresolved target and nothing is posted
```

## Known caveats

- If a session is deleted after the relay checks readiness and before it
  revalidates dispatch under lock, the runtime can refuse the send, and the
  saved question remains saved for automatic native succession on the next
  pass.
- Read-back reads what the provider still serves; its retention, the app's
  access and rate limits are its only limits.
- A turn that failed may already have acted; its message is delivered again
  within the retry bound and the agent checks before acting again.
- `instrukt company reply` posts only explicit replies into a conversation its
  binding already admits; direct outreach to another member or reachable channel
  uses `instrukt company message` strictly within the session's own company and
  connector. The direct messages instrukt sends about a person's sign-ins remain
  instrukt's own, not the agent's.
- A conversation session loads its procedure, and its agent program reads
  the company's knowledge from the home's committed `AGENTS.md`, when the
  session starts. A later change to either
  reaches a session already running only as far as its agent program reads
  its instructions again.
- That the agent acts on the addressed message for its writer, reads the
  context as context and works only through the company's declared servers
  is an instruction to the agent in its procedure, not confinement, which
  this contract does not provide.
- Everyone the connector's provider knows as one of the company's own is
  served alike.
- On Tier 1 (shared host), a conversation session runs in its company's home
  with per-company BYOS profiles; on Tier 2 (isolated container), it runs in
  its company's container and reads what that container holds, the home's
  secrets file among it, and nothing of another company or the host
  (`project/instrukt/spec/feature/company/company-containers`). Neither tier is
  confinement enough for an agent that answers people outside the company, and
  no such agent exists here.

## See Also

- [project/instrukt/spec/domain/company](../../domain/company.md)
- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/company/slack-connector](slack-connector.md)
- [project/instrukt/spec/feature/company/company-containers](company-containers.md)
- [project/instrukt/spec/feature/runtime/adapter](../runtime/adapter.md)
- [project/instrukt/spec/feature/runner/session-continuity](../runner/session-continuity.md)
- [project/instrukt/spec/feature/runner/mcp-access](../runner/mcp-access.md)
- [project/instrukt/spec/feature/configuration/company-homes](../configuration/company-homes.md)
