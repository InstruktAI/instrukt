---
description: Conversations — a person addresses a company's agent in a connected channel; each conversation is bound to an agent session in the company's home, started from the procedure declaring the connector's role (default `company/procedure/assistance`), every addressed message is its own turn naming its sender, and the session's answer is posted back, never through event subscriptions.
binding_reservations:
  UC-CV21: thin-live-runtime-boundary
---
# Conversations — Spec

## What it is

A conversation is a person talking to a company's agent in a connected
channel. A connector acts as a thin protocol adapter translating each message
addressed to the agent onto the runner's NATS JetStream messaging spine, from
which the runner's keyed-concurrency consumer delivers it into the one agent
session bound to that conversation, while explicit replies post directly back
through the connector. Company conversation traffic stays strictly isolated
from general event procedure subscriptions, so no subscribed procedure
(including a wildcard `*` subscription) is activated by a conversation message
(`project/instrukt/spec/feature/runner/procedure-subscription-routing`).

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

### What a connector supplies

A connector translates one provider's messages. Within its declaring company
it supplies stable connector, conversation, message and sender identities, time,
text, direct-message flag, speaker name and available email, and the provider
facts used for member and administrator admission. Each kind defines how a
person addresses the agent and how it recognizes its own account
(`project/instrukt/spec/feature/company/slack-connector`).

The connector supplies earlier messages and its context limit. The conversation
core decides which messages accompany the request. It also supplies the fixed
refusals, unavailable notice and status text. The connector renders the
provider's mention of the waiting person, posts replies and shows status where
supported. A private platform message such as a sign-in link
(`project/instrukt/spec/feature/runner/mcp-access`) goes only to its recipient,
starts no turn and never enters context.

A connector also names the files an addressed message carried and fetches one
of them when asked; what reaches the agent of a voice message or another file
is `project/instrukt/spec/feature/company/message-attachments`.

A connector also reports an edit it receives of a person's message: when the
edit was made and whether the edited message addresses the agent. When asked,
it tells whether a message was the latest one a person had written in its
conversation at the time of its edit. It answers no when the provider or the
access already granted cannot establish that. Each kind states what it
receives and what it can establish.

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
- Company freezes the title into the generation's request. It is the label
  that tells the conversation apart within the company's project: the channel
  with a shortened preview of the opening message, or `DM` and the name of the
  direct-message counterpart. When neither is available it uses the
  connector's fallback label, and the shared session of a company-scoped
  connector carries the connector's name. The project already names the
  company, so the title does not. Optional display facts affect neither
  identity nor delivery.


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
  own publishes `company-agent`'s as `company/procedure/assistance`. The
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
  messages and channel threads of that `(company, connector)` serially. For a push
  connector both keys also distinguish its provider registration. The same
  connector name under another registration cannot acquire an existing
  binding or its admitted destinations (`sdlc/policy/security-awareness`). Every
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
  (`company/procedure/assistance`), the conversation's agent works
  through the company's declared MCP servers
  (`project/instrukt/spec/feature/runner/mcp-access`) and on the company's
  own documents in its home, which it may change and commit
  (`project/instrukt/spec/feature/publication/agent-entrypoints`), and
  when an authenticated workspace administrator addresses it in a direct
  message (`is_admin = true` and `is_direct = true`), may inspect, discover
  and manage that company's `mcp` service declarations under
  `company/procedure/assistance` and
  `company/procedure/onboarding/service-connection`;
  it declines anything else, as its procedure instructs. A connector declaring a
  role with its own published procedure follows that procedure's duties (for
  example, `technical-coordinator` opens `general/procedure/technical-coordinator`,
  which includes filing and coordinating project todos) while keeping the
  connector's admission, company, and speaker-envelope boundaries intact
  (`project/instrukt/policy/standing-agent-freedom`).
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
- Inbound delivery runs through the runner's keyed-concurrency NATS JetStream
  consumer (`project/instrukt/spec/feature/runner/event-consumers`), delivering
  distinct conversation bindings concurrently while serializing active turns
  one at a time per binding key among ready messages (per conversation under
  `session_scope: conversation`, or per `(company, connector)` under
  `session_scope: company`); failed messages awaiting retry backoff release the
  key's active slot so newer ready messages proceed ahead of the deferred retry.
  NATS JetStream owns inbound message buffering, bounded redelivery, retry
  backoff, and message-ID deduplication. Under `sdlc/policy/state-storage`, the
  primary state database keeps only durable conversation state that must
  survive a runner restart (such as conversation-to-session bindings, minimal
  per-connector reconnect watermarks, and any minimal restart-surviving
  active-turn/speaker binding required for fail-closed speaker resolution) and
  holds no feature-local inbound message queue, retry schedule, cross-message
  supersession ledger, durable send-reconciliation queue, refusal/outage-notice
  ledger, or per-message context-read receipt store
  (`project/instrukt/spec/feature/work/state-database`).

### One addressed message, one turn

For each fresh delivery, the conversation core considers only messages written
before the addressed message. Within that conversation it starts strictly
after the later of the previous addressed message and the last post written
by the session receiving this turn. Either boundary suffices. Addressing is
independent of admission. With neither boundary the most recent preceding
discussion is eligible. Surrounding discussion from outside this conversation
cannot close the window.

A question whose answer another session waits for (`--reply-to-me`, below)
stays eligible behind the receiving session's own later posts, up to the
previous addressed message. A reminder or a reply posted in between therefore
does not hide it. The core looks past those posts for such questions only, at
no more records than the connector's limit.

The core excludes posts identified as the receiving session's own, even in
surrounding discussion. Two sessions can post through the same account. A post
from another session remains eligible, including when a new session receives
its first request. A session with no prior output has no own-post boundary.
Only positive evidence tying a post to this session establishes authorship
(`project/instrukt/spec/domain/company`).

Provider notices, private platform messages, and platform voice transcript
echoes are absent before selection.
The core keeps the most recent eligible messages up to the connector's limit,
presents them oldest first and reports an omission only if another eligible
message was trimmed. A boundary, an excluded message or an exact fit alone
causes no omission note.

The core accepts a finite range of observations as well as paged history.
An empty available range is valid. A failed required read or inability to
identify the connector's account leaves the request waiting under the delivery
failure rules. Fresh attempts can repeat eligible context after a retry,
restart or out-of-order arrival. There is no record of which messages the
agent has read (`sdlc/policy/state-storage`).

Each delivery sends through the selected runtime adapter's idempotent send
boundary (`project/instrukt/spec/feature/runtime/adapter`) using a
deterministic command identity derived from the message and attempt so an
uncertain response or JetStream redelivery (including across a runner restart)
starts at most one turn without reading any runtime database. Uncertain sends
are bounded by JetStream redelivery attempts and runtime command-ID idempotency
without a separate durable reconciliation queue; an attempt unresolved when
bounded retries exhaust settles under the unrecovered-failure path below.
Presence and automatic native succession rules still apply.


- Each addressed message is delivered as its own input and starts its own
  turn. Messages of one conversation are delivered in the order they were
  written, as far as they have arrived; a later one waits until the session's
  current turn has finished.
- The input is platform-framed with the company conversation envelopes owned by
  `instrukt-company` (`system/policy/message-identity-headers`): a conversation
  context envelope (`[Instrukt Conversation Context (boundary)]`) carrying the
  selected messages as data with speaker, available canonical email, time and
  the connector's id of each message it has one for (`message=<id>`), and the
  omission note when applicable. A retained post from the connector's
  account is marked as an agent post without a member email, and with
  `answer=<session>` when that session waits for the answer. A member envelope
  (`[Member (... · boundary)]`) follows with the addressed message's text
  as the connector supplies it and what the message carried
  (`project/instrukt/spec/feature/company/message-attachments`), with
  connector, conversation, member, canonical email address when the provider
  supplies one, `admin`, `direct`, the connector's id of the message
  (`message=<id>`), and time in its opening. An id only names a message for a
  command that acts on one; it grants nothing.
  Both carry the delivery's boundary token, so a line inside them that looks
  like an opening or a closing stays content.
- The speaker of a turn is the person who wrote its addressed message. Their
  connector identity, name, email address, administrator status (`is_admin`),
  and conversation direct-message flag (`is_direct`), as the provider gave them
  when that message was admitted, are stored with the message and bound to the
  active addressed turn in instrukt-owned durable state (with its turn/run
  correlation) without reading any runtime database:
  - **Fail-closed point-of-use verification:** Every consumer reading active
    speaker (`project/instrukt/spec/feature/runner/mcp-access` and
    knowledge-proposal recording under `project/instrukt/spec/domain/company`)
    verifies against the runtime adapter's live state and turn correlation at
    the moment of the call, distinguishing three outcomes:
    1. **Verified active addressed turn:** when live state and turn correlation
       confirm the recorded addressed turn is currently running in that session,
       speaker lookup yields that turn's recorded member speaker.
    2. **Fail-closed refusal / lookup error:** when the session is
       `waiting`, `input-ready`, `failed`, or `gone`, when observing live
       runtime state or reading instrukt-owned durable state fails with an
       observation or lookup error, or when live turn correlation shows an
       unmatched addressed or adjacent turn (including an adjacent-turn mismatch
       under `session_scope: company`), speaker lookup fails closed with a
       refusal/lookup error — never falling through to no speaker or the
       company's service-account `login`, and preserving retry and
       `unestablished` audit recording when the runtime or state store does not
       answer (`project/instrukt/spec/domain/company`).
    3. **Confirmed running direct operator or technical company-owner turn:**
       when live state confirms a running turn in a bound conversation session
       started directly by an operator or technical company owner (with no
       addressed company-member turn), speaker lookup yields no addressed
       member speaker — never inheriting a prior member's identity,
       administrator status, or member credentials.
  - **Lifecycle across reply and turn exit:** Queuing an explicit reply via
    `instrukt company reply` does not clear the turn's active-speaker record,
    so subsequent tool calls, MCP requests, and knowledge commits within the
    same turn keep resolving that speaker. The active-speaker record clears
    when the addressed turn reaches a non-active state (`waiting`,
    `input-ready`, `failed`, or `gone`) or when a successor generation replaces
    the session.

### An edited message

An accepted instruction never changes. The agent works from the text it was
given, and no later edit replaces that text, adds to it or starts it again.

An edit can bring in a message the agent was never given. The message is
accepted when the edited text addresses the agent and nobody, its own writer
included, had written in its conversation between the message and the edit. A
reply in a thread is judged by that thread alone, whatever happens in the
channel or in other threads. A message at the top of a channel is judged by the
other messages at the top and by the replies under it, and not by other
threads. Posts by the agent or another app do not count. The sender is admitted
as for a new message, and the refusal for someone who is not answered is the
same. The edited text is then one addressed message with one turn. It carries
the time the message was written and takes its place in the conversation at the
time of the edit.

Every other edit that concerns the agent gets one fixed reply in the
conversation. No session starts or wakes for it.

| The edited message | The reply |
| --- | --- |
| The agent already received it | The original message was received; send corrections as a new message. |
| It newly addresses the agent, and it is not established as the latest | Mention the agent in a new message. |

An edit that does not address the agent, of a message the agent never
received, gets nothing. Neither does an edit under `admit: public_visitors`.

A message gets at most one such reply, however often it is edited and across
restarts of the runner. The reply waits for the turn that is running in the
conversation. It is one post. A post the provider makes wait is made when the
wait is over; one that fails otherwise is not repeated.

What the agent received is known from the recorded turns
(`project/instrukt/spec/feature/work/state-database`), so the rules above hold
as long as the message's turn is kept. When turns of the conversation's session
have been removed and the message could be one of them, it counts as not
established as the latest: the person is asked for a new mention and nothing
runs twice.

When a read needed to establish this fails, stops at its bound or does not find
the message, the operator log records it once, with the company, connector,
conversation, message and cause. It never records what was written.

### Who is answered

Under `admit: members` (the default), the agent answers the company's own
people, as the connector's provider knows them; nobody is listed for it. Under
`admit: admins_only`, the agent answers only authenticated workspace
administrators (`is_admin = true` on a full member of the company's workspace).
Under `admit: public_visitors`, the connector routes external visitors strictly
into the channel-neutral public visitor assistance flow
(`project/instrukt/spec/feature/company/visitor-assistance`) — never to an
unjailed `company-agent` session or `state/instrukt.db` conversation binding —
with optional per-connector `procedure` override and typed
`AnswerDisposition` (`ReplyWindowExpired`, `ChannelClosed`) on `AnswerError` so
late human replies can fall back cleanly to verified email when zero pieces
were delivered. Whether a sender is admitted is decided for each addressed
message, from what the provider says about the sender after that message was
written. An earlier answer about the same person admits nothing. A message is
delivered only once that is decided; while the provider cannot be asked, the
message waits, nothing is delivered and nothing is replied, and the cause shows
in `instrukt events status`. A message that was admitted is delivered, and a
turn that has started runs to its end.

The core selects the fixed refusal for the admission policy. Members-only
admission tells outsiders that the agent answers workspace members only.
Administrator-only admission tells non-administrators that it answers workspace
administrators only. A refusal starts or wakes no session and delivers no
turn. The runner attempts each refusal once per sender, conversation and
reason in its lifetime (`sdlc/policy/state-storage`). The same person's
other contributions can still appear as context.

### The answer back

For a provider requiring a verified destination, the selected conversation
also needs the reply reference under `project/instrukt/spec/domain/company`.
If verification fails, the answer stays unsent. Status, refusal and outage
handling preserve that same audience (`sdlc/policy/security-awareness`).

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
- **Thread link for an administrator (`--thread-link`):** With this flag,
  `instrukt company reply` also gives the person speaking in the running
  addressed turn the runtime's link to the agent's own thread. Only a speaker
  the provider reports as a workspace administrator is eligible, in a direct
  message and a channel alike. The link goes to that person in a private
  message, so it appears neither in a shared conversation nor in what later
  messages bring the agent; the reply text goes to the conversation as usual.
  The private message goes out first, so no reply announces a link that was
  not sent. When the turn has no eligible speaker, the runtime supplies no
  link, or the private message cannot be delivered, the command is refused and
  no reply is posted. Whether the person can open the thread is decided where
  the link leads.
- **Optional curated progress (`instrukt company status`):** Admitted under the
  same active-binding, scope, and capability checks as `instrukt company reply`
  while an addressed turn is active — failing closed with a refusal or lookup
  error when no addressed turn is active (including `waiting`, `input-ready`,
  `failed`, `gone`, direct-operator turns, or live observation/durable-state
  lookup errors). Under `session_scope: company`, `--conversation <id>` must
  match both an admitted conversation of that `(company, connector)` and the
  currently active addressed turn's conversation. Records a curated status line
  for the conversation's active turn in instrukt-owned durable state, which the
  connector displays in place of the default calm working line while the turn
  runs. Raw turn output, tool calls, and internal monologue never enter the
  status line.
- **Direct answer posting and post-effect settlement:** Outbound pieces execute
  directly through the connector (`sdlc/policy/state-storage`), passing native
  provider idempotency keys where the provider offers one and tolerating rare
  crash-window duplicates otherwise. A provider failure returns directly to the
  caller without persisting a pre-effect local outbox row. Strictly after all
  pieces of an explicit reply succeed, the active addressed turn is marked
  answered while keeping active-turn speaker correlation intact until the turn
  exits, clearing the turn's in-memory unavailable interval; success without a
  provider id also confirms acceptance. Answering a later message does not
  cancel an earlier failed message's independent retry lifecycle.
- **Turn completion, bounded failed-turn retry, and terminal error replies:**
  Turn lifecycle is observed strictly through the runtime adapter's live
  `read_state` and turn-activity correlation alongside post-effect reply
  settlement records in the state database — never by reading a runtime
  database.
  - **Answered turn:** When the active session posts an explicit reply via
    `instrukt company reply` for the addressed message, posting all pieces and
    committing post-effect settlement completes the message.
  - **Bounded failed-turn retry:** When an addressed turn ends in failure
    (`failed`) without having posted an explicit reply, NATS JetStream drives
    bounded redelivery with backoff, releasing the binding key's active slot
    during backoff so newer ready messages proceed normally, until an explicit
    reply is posted or bounded retries are exhausted. Each redelivery uses a
    fresh attempt boundary so stale acknowledgements are ignored. Each
    addressed message completes or exhausts its own bounded retries
    independently; a later completed answer from the same member does not
    cancel an earlier failed message's pending JetStream retry.
  - **Waiting sessions accept new delivery and settle cleanly:** A present
    session in `waiting` with no active turn accepts new conversation delivery
    just like `input-ready` or `failed`, and an answered or finished turn
    settles cleanly when the session returns to `waiting`.
  - **Pre-start vs. post-turn idle distinction:** After send acceptance, a poll
    that sees `input-ready` or `waiting` before the runtime has started the
    delivered turn keeps the message in flight rather than treating it as
    finished idle. Only once live turn correlation confirms the delivered turn
    started and reached a non-active `input-ready` or `waiting` state without
    posting an explicit reply does company treat the turn as finished idle
    without replying.
  - **Unrecovered failure or idle-without-reply:** Once bounded JetStream
    retries are exhausted without an explicit reply, or when a confirmed
    addressed turn finishes `input-ready` or `waiting` without posting an
    explicit reply, the keyed conversation consumer makes one best-effort
    direct post of a standard user-facing error reply through the connector
    (never exposing internal causes, stack traces, or runtime diagnostics),
    records the unresolved failure cause (including any error-reply posting
    failure) for operator status, raises operator anomaly alerting owned by
    `project/instrukt/spec/feature/runner/anomaly-notification`, clears any
    in-memory outage interval for that message, and settles the message
    (dead-lettering the JetStream message when retries are exhausted). A failed
    standard error reply post is not retried separately.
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
  live connection state (from `state/runner-hosts.json`), conversations with
  pending messages, and failures with their real cause, without conversation
  text or credentials. A connector no running runner hosts is shown as stopped.
  While the state database cannot be read, a connector a running runner hosts
  still reports its live connection state from `state/runner-hosts.json` (with
  its failure shown as unavailable when no live failure is present because
  database-backed watermark failures cannot be read), unhosted connectors stay
  stopped, and the pending conversations are shown as unavailable alongside the
  state database's finding
  (`project/instrukt/spec/feature/work/state-database`). Unresolved conditions — including
  an addressed turn whose retries exhausted or that finished idle without
  replying, a start that stays unresolved, a key conflict, an archived session,
  or a healthy wait behind a busy session persisting past the grace threshold
  (surfacing the session's neutral state and native status alongside a
  throttled structured warning without opening a member unavailable outage) —
  appear there, never disclosed to the member.


**A turn that ends on its quota.** When an addressed turn fails because the
session's account ran out of quota and its role has another choice left, the
handler continues that turn on it within the same delivery attempt
(`project/instrukt/spec/feature/runner/session-continuity`). It is still the
turn of the addressed message: the message is not delivered again, no retry is
spent, and the speaker stays the one the message is bound to. With no choice
left, or when the runtime does not continue the turn, it is a failed turn and
follows the bounded retry above.



### Administrative requests typed into the thread


A person who types into a conversation's thread in the runtime administers the
environment that runs it. The conversation's own agent answers them there. The
company conversation keeps its assignment and its members' logins throughout.

- **What a typed message changes.** Nothing in the turn it joins. The turn
  stays that of the input that began it, also when the message makes the
  runtime start the turn over and when a later run continues its work, so a
  member's work keeps that member's login. A turn that a typed message began
  has no member speaker, whatever envelope the message quotes.
- **Who sees the answer.** What the agent writes in the thread is raw turn
  output, which no connector posts. Members receive only what the agent sends
  with the `instrukt company` commands.
- **The administrator's access.** One operation of `instrukt mcp` can be asked
  to use it (`project/instrukt/spec/feature/runner/mcp-access`). Company
  admits that for a session bound to a conversation while the runtime's own
  record shows a message that a person typed in the running turn, or in an
  earlier one whose work it continues
  (`project/instrukt/spec/feature/runtime/adapter`). It takes no text, name or
  role from its caller. Nothing of the admission is kept: the next operation
  is served as the turn's own unless it asks again, and is then checked again.
- **What is refused.** A turn without a typed message and a turn that cannot
  be observed are refused before a secret is read or a server is contacted.
  Input of a schedule, another thread, a linked environment, a guest or the
  runtime itself is no typed message; its work keeps the authority it has.
- **A private conversation on request.** `instrukt company administer` sends
  every message a person typed in that work to the conversation's private
  administrative thread, one by one and word for word, under the same
  admission. The same message is handed over once, however often the command
  runs.
- **The private thread.** Each conversation thread has at most one, in the
  company's home and under a key of its own
  (`project/instrukt/spec/feature/runner/session-continuity`). Its title is
  the conversation's title followed by ` · administration`, so a flat list
  shows which conversation it belongs to. It opens with an assignment that
  names `company/procedure/administration`, the company and the thread the
  request came from, and carries no company role. It therefore reaches the
  servers any session outside a company reaches
  (`project/instrukt/spec/feature/runner/mcp-access`), under the login of
  whoever administers this environment and no other. After its deletion or
  archival, the next request opens a successor that repeats no earlier one.
- **What comes back.** The command answers with the private thread's address.
  Its work and results stay there: they reach neither the company
  conversation's context nor its connector.



### Direct outreach and target discovery

Alongside `instrukt company reply` and `instrukt company status` (which remain
strictly turn-bound to an active company conversation binding), workspace
member discovery, reachable channel discovery, direct outreach, and native
scheduled chat messages work directly through the target company connector with
no separate messaging queue or local outbox
(`project/instrukt/principle/one-home-per-concern`,
`project/instrukt/design/architecture/homes`, `sdlc/policy/state-storage`,
`project/instrukt/policy/standing-agent-freedom`):

- **Target resolution (`--company <company> --connector <connector>`):** When
  invoked from a bound company conversation session, all discovery, outreach,
  and scheduled-message commands default to that session's bound
  `(company, connector)` and refuse explicit selectors that conflict with the
  bound conversation (preserving the external tenant/connector boundary). When
  invoked from an unbound standing session or directly by a human operator
  outside a session, the caller passes both `--company <company>` and
  `--connector <connector>` to target a declared company connector explicitly
  (partial or missing selectors are refused before opening any connector).
  Focused worker roles holding `company-reply: own` remain confined to their
  assignment's company.
- **Workspace members (`instrukt company members [--company <company> --connector <connector>]`):**
  Lists on demand the company's full workspace members from the resolved
  `(company, connector)`, with each member's display name, canonical email
  address when supplied by the provider, and `is_admin` status.
- **Reachable channels (`instrukt company channels [--company <company> --connector <connector>]`):**
  Lists on demand the joined channels reachable by the resolved
  `(company, connector)`, with canonical `#channel` addresses, privacy, and
  provider identifiers.

<!-- planned-change:teams-outreach-parity -->

- **Direct outreach (`instrukt company message [--company <company> --connector <connector>] --to <email | #channel | conversation-id> --text <text>`):**
  Sends a verbatim outreach message (with `--text -` reading from stdin) within
  the resolved `(company, connector)` to a workspace member addressed by
  canonical email (resolved to a direct message with that member), a reachable
  channel addressed by `#channel` name (resolved to that channel), or an
  optional raw conversation identifier. Refused when unbound without both
  `--company` and `--connector`, when the text is empty, when a target email
  does not match a full workspace member of that connector, or when a `#channel`
  or conversation target is not reachable by that connector; a refused call
  posts nothing and names the unresolved target.

<!-- change:teams-outreach-parity -->

- **Direct outreach (`instrukt company message [--company <company> --connector <connector>] --to <email | #channel | conversation-id> --text <text>`):**
  Sends a verbatim outreach message (with `--text -` reading from stdin) within
  the resolved `(company, connector)` to a workspace member addressed by
  canonical email (resolved to a direct message with that member), a reachable
  channel addressed by `#channel` name (resolved to that channel), or an
  optional raw conversation identifier. Refused when unbound without both
  `--company` and `--connector`, when the text is empty, when a target email
  does not match a full workspace member of that connector, or when a `#channel`
  or conversation target is not reachable by that connector; a refused call
  posts nothing and names the unresolved target. When a message goes out in
  several parts and one is refused, the command fails and says how many were
  posted.

<!-- /planned-change:teams-outreach-parity -->

<!-- planned-change:teams-outreach-parity -->

- **Asking a person something (`instrukt company message --to <target> --text <text> --reply-to-me`):**
  The message also carries the address of the calling session. The person sees
  an ordinary message and answers it like any other, in their own conversation.
  The question accompanies their first addressed message after it, marked with
  the session that waits (`answer=<session>` on the agent post in the context
  envelope). The core shows a session as waiting only when the post's
  authorship marker was made for that same session. instrukt forwards nothing;
  what the agent there does with the mark is `company/procedure/assistance`.
  All of this lives in the conversation core and is the same on every
  connector: whoever can be messaged can be asked. Refused before anything is
  posted when there is no calling session or together with `--at`.

<!-- change:teams-outreach-parity -->

- **Asking a person something (`instrukt company message --to <target> --text <text> --reply-to-me`):**
  The message also carries the address of the calling session. The person sees
  an ordinary message and answers it like any other, in their own conversation.
  The question accompanies their first addressed message after it, marked with
  the session that waits (`answer=<session>` on the agent post in the context
  envelope). The core shows a session as waiting only when the post's
  authorship marker was made for that same session. instrukt forwards nothing;
  what the agent there does with the mark is `company/procedure/assistance`.
  All of this lives in the conversation core and is the same on every
  connector: whoever can be messaged can be asked, as long as the connector can
  read the question back when they answer. Refused before anything is posted
  when it cannot, when there is no calling session, or together with `--at`.

<!-- /planned-change:teams-outreach-parity -->

- **Only as the first message (`instrukt company message --to <target> --text <text> --first`):**
  The message is posted only when the direct conversation with that member holds
  nothing yet, whoever would have written it. The connector reads that from the
  provider before anything is posted. When the conversation has begun, the
  command is refused and says so. It is also refused when the target is a
  channel, when the connector cannot tell, and together with `--at`. A refused
  call posts nothing.


- **Native scheduled chat messages (`instrukt company message [--company <company> --connector <connector>] --to <target> --text <text> --at <ISO-8601>`, `instrukt company scheduled list [--company <company> --connector <connector>] [--to <target>]`, and `instrukt company scheduled cancel [--company <company> --connector <connector>] --id <id> [--conversation <conversation>]`):**
  When `--at <ISO-8601>` is supplied on `instrukt company message`, the command
  schedules a single verbatim message directly with the resolved connector's
  native scheduled-message API for delivery at that future timestamp — burning
  zero agent tokens at delivery time and persisting no local queue, outbox, or
  schedule row (`project/instrukt/principle/one-home-per-concern`,
  `sdlc/policy/state-storage`). The timestamp must carry an explicit UTC (`Z`)
  or numeric timezone offset and lie strictly in the future; ambiguous naive
  timestamps, past timestamps, empty text, and text exceeding the connector's
  single-message character limit are refused locally before any provider call.
  Connectors without native scheduled-message support refuse `--at`,
  `instrukt company scheduled list`, and `instrukt company scheduled cancel`
  before any target lookup or provider call with a clear unsupported refusal so
  company agents fall back cleanly to runtime scheduling.
  `instrukt company scheduled list` returns pending scheduled messages created
  on the resolved `(company, connector)` (optionally filtered to a resolved
  `--to` target), and `instrukt company scheduled cancel` deletes a pending
  scheduled message by its provider identifier (using `--conversation` directly
  when given, or locating the pending entry's conversation from the connector's
  scheduled list when omitted). All three commands follow the same
  `company-reply` target resolution rules above.

<!-- planned-change:teams-message-reactions -->

- **Reaction on a message (`instrukt company react [--company <company> --connector <connector>] (--message <message-id> [--conversation <conversation>] | --link <message-link>) [--reaction <name>]`):**
  Places one reaction on one existing message, as the connector's own account,
  because someone asked for it.
  - **Which message.** The caller names it in exactly one way: by the id a
    context or member envelope shows for it, within its conversation, or by the
    provider's link to it. Without `--conversation`, `--message` is a message
    of the conversation the calling session is bound to. A session that serves
    a whole connector and a caller without a binding name the conversation.
    The message itself is what receives the reaction, never the thread it is
    in or the message that thread started from. An address the connector cannot
    read as one message is refused before any provider call.
  - **Where.** The company, connector and reachability rules above hold for the
    message's conversation. An unreachable conversation is refused.
  - **Which reaction.** The connector's check mark, or the provider's reaction
    named with `--reaction`.
  - **What it answers.** The command succeeds only once the provider confirms
    the reaction, and also when the connector's account had already placed that
    same reaction on that message, which it reports as already present. A
    message that does not exist, a missing permission, a provider that cannot
    be reached and every other refusal fail the command with the reason, and no
    reaction is claimed.
  - **What it leaves alone.** An addressed message still needs its reply: a
    reaction settles no turn. Nothing is stored, repeated or read back. The
    command removes no reaction, and instrukt places none of its own accord.

  A connector without reactions refuses the command before any provider call.

<!-- change:teams-message-reactions -->

- **Reaction on a message (`instrukt company react [--company <company> --connector <connector>] (--message <message-id> [--conversation <conversation>] | --link <message-link>) [--reaction <name>]`):**
  Places one reaction on one existing message, as the connector's own account,
  because someone asked for it.
  - **Which message.** The caller names it in exactly one way: by the id a
    context or member envelope shows for it, within its conversation, or by the
    provider's link to it. Without `--conversation`, `--message` is a message
    of the conversation the calling session is bound to. A session that serves
    a whole connector and a caller without a binding name the conversation.
    The message itself is what receives the reaction, never the thread it is
    in or the message that thread started from. An address the connector cannot
    read as one message is refused before any provider call.
  - **Where.** The company, connector and reachability rules above hold for the
    message's conversation, however the message was named. An unreachable
    conversation is refused, and so is one that belongs to another registration
    of a push connector.
  - **Which reaction.** The connector's check mark, or the provider's reaction
    named with `--reaction`.
  - **What it answers.** The command succeeds only once the provider confirms
    the reaction, and also when the connector's account had already placed that
    same reaction on that message. It says whether the reaction was already
    present, or that the provider does not tell. A
    message that does not exist, a missing permission, a provider that cannot
    be reached and every other refusal fail the command with the reason, and no
    reaction is claimed. When the provider's answer leaves open whether the
    reaction was placed, the reason says so.
  - **What it leaves alone.** An addressed message still needs its reply: a
    reaction settles no turn. Nothing is stored, repeated or read back. The
    command removes no reaction, and instrukt places none of its own accord.

  A connector without reactions refuses the command before any provider call.

<!-- /planned-change:teams-message-reactions -->

- **Ordinary conversation continuity.** When a member addresses the agent
  in response to outreach from another session, the normal turn carries the
  outreach as context. The same selection rules apply when a single session
  serves both conversations.

### A person joins

A connector whose provider reports that a person joined hands the company
context that person's provider id, once the person counts as one of the
company's own. The company context records it as the event
`company.member_joined` and announces it at once
(`project/instrukt/spec/feature/runner/event-transport`, UC-ET8). The event's
origin is `company:<name>` and its data are the company, the connector and that
id. Names and addresses are not in the event:
`instrukt company members` gives them. The same person on the same connector is
one occurrence, however often the provider reports the joining.

Only a connector whose sessions take the default role `company-agent` records
joins, so a company with a further connector for another role has each person
met once. A join on another connector is accepted and starts nothing. What the
agent does for the person is `company/procedure/onboarding/person`.


### What a person experiences

A person in a conversation hears about their request and their own world, never
about instrukt's internals:

| Moment | What the person sees |
| --- | --- |
| Their message is admitted | The calm working status indication. |
| The agent works on it, however long | The calm working status indication, or a short curated progress update if the agent published one via `instrukt company status`. |
| A failure shows the agent cannot work on it | The indication that the assistant is temporarily unavailable and the message is saved, from the next status pass after its no-work interval opens. |
| The agent has been unable to work on it for one minute | The waiting person's mention followed by the fixed notice that the assistant is temporarily unavailable, the message is saved and no resend is needed. One best-effort attempt per person and conversation outage. |
| The agent answers | The agent's explicit reply; the person never repeats their message. |
| The turn exhausts retries on crash or finishes idle without replying | A standard user-facing error reply in the conversation with zero internal diagnostics. |
| A service of theirs is unreachable or refuses, inside a turn | The agent says so in its reply (`company/procedure/assistance`). |
| They are not one of the company's own | The fixed reply above. |
| They edit a message the agent already received | One fixed reply saying the original message was received and corrections need a new message. |
| They edit an earlier message to address the agent and it is not taken up | One fixed reply asking them to mention the agent in a new message. |

Nothing else is posted: no part names, no causes inside instrukt or the runtime,
no error codes.

**The minute** is measured per waiting person in process memory while the
runner runs (`sdlc/policy/state-storage`: transient outage timers stay
ephemeral). Each admitted message without a posted reply opens an in-memory
outage interval only on a confirmed failure that keeps the agent from the work
it waits on (refused or failed start, send, context read, or turn observation;
or a failed turn awaiting JetStream retry); admission and a wait that is merely
slow open nothing. It ends when the runtime accepts hand-over, its turn is
observed running again, its explicit reply posts, or the message settles as
unrecovered or idle-without-reply. A person's interval is the earliest among
their waiting messages. Each connector evaluates notice eligibility in memory
against the clock at least once per intake interval while an admitted message
is waiting.

**The one notice** is one best-effort attempt per person and conversation
outage within the running runner process, deduplicated in process memory.
Admission and a healthy wait create no outage. Confirmed work or answer
recovery clears the in-memory attempt marker so a later outage can earn a new
notice. A failed post or lost response does not schedule a second attempt in
the same outage, and notice ordering against an answer is best effort.

Outage intervals and notice markers reset on a runner process restart: after a
restart during a prolonged outage, a fresh one-minute observation window begins
and at most one additional best-effort unavailability notice can be posted in
the new runner lifetime.

The intake interval, read-back answering bound, and reconnect scan overlap are
code-owned constants declared with the company conversation core
(`project/instrukt/spec/domain/company`).

### After the agent was offline

A push connector has no socket to reconnect and runs no discovery scan.
Before acceptance it depends on provider redelivery. Reading a known
discussion for context cannot recover an unseen question. After acceptance
the local stream owns delivery (`project/instrukt/spec/feature/runner/event-transport`).

A connector with history reads back what was written while disconnected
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

When no prior reconnect scan has completed, the initial scan window starts one
answering bound back (with no earlier pre-first-scan lookback). Older missed
messages are surfaced through anomaly notification and are not retained in
`instrukt events status` after the scan completes and advances the watermark;
if a scan is interrupted before completing, an older missed message may be
notified again on the next reconnect pass. No per-channel gap-repair spans or
mid-scan provider page cursors are persisted.
### Company knowledge source-format admission

Knowledge-proposal admission uses the ordinary company project source model:
company-owned taxonomy snippets, `docs/project/index.yaml` and the optional
`docs/project/schema.yaml`. Publication supplies the knowledge-source
classification; the company context retains the recorded-speaker, proposal
and whole-head admission rules of `project/instrukt/spec/domain/company`,
including its separate admission of source records under `sources/`.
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

### UC-CV19: Get an answer while another conversation is still opening

```gherkin
Given the assistant is waiting for its new thread to be verified in one conversation
When a member asks a question in another conversation
Then the assistant starts there and answers while the first verification is still waiting
And the first conversation gets its own answer once verification resumes
And if replacement later times out waiting for the stopped thread's input, the operator sees the conversation key and the command to retry
And a recovery command for a session with shell metacharacters can be retried in a shell with the original output format
```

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

### UC-CV18: Keep asking questions after unsuccessful work

```gherkin
Given a member is still waiting after the assistant failed to answer an earlier question
When they ask another question while the earlier question waits in retry backoff
Then the later question is served and answered without waiting for the earlier question's retry backoff
And the earlier failed question finishes or exhausts its own bounded retries independently
```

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
Then the hosted connector's live connection state is reported from runner diagnostics while the pending conversations and unreadable database failures are shown as unavailable, with the state database's finding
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
When the agent lists workspace members for that connector
Then it sees the company's full workspace members with their canonical email addresses and administrator status
When the agent lists reachable channels for that connector
Then it sees the connector's reachable joined channels with canonical `#channel` addresses and privacy
And when an unbound standing or human session supplies explicit `--company` and `--connector` selectors
Then it lists that connector's workspace members and reachable channels
But when an unbound caller omits `--company` or `--connector`, or a bound session passes conflicting selectors
Then each command is refused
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

### UC-CV31: Schedule, list, and cancel native chat messages

```gherkin
Given an active company conversation session is bound to a company's connector supporting native scheduled messages
When the agent schedules a future message with an explicit-offset timestamp to a workspace member by canonical email or to a reachable channel
Then the message is scheduled directly on the provider with no local schedule store or outbox and returns its provider schedule identifier and destination conversation
When the agent lists pending scheduled messages for that connector or filters by target
Then it sees the pending scheduled messages with their identifiers, destination conversations, delivery times, and text
When the agent cancels a pending scheduled message by identifier
Then the provider deletes that scheduled message and it no longer appears in the pending list
But when the timestamp lacks an explicit timezone offset, lies in the past, or exceeds the provider's scheduling window, or the message exceeds the single-message limit
Then the command is refused without scheduling a message
And when an active company conversation session is bound to a connector without native scheduled-message support
Then scheduling, listing, and cancelling scheduled messages are refused locally without calling the provider
And when an unbound standing or human session invokes scheduled-message commands with explicit `--company` and `--connector`
Then it schedules, lists, and cancels messages on that connector
But when an unbound caller omits `--company` or `--connector`
Then each command is refused
```

### UC-CV32: Deliver and settle conversation messages while a bound session is waiting

```gherkin
Given a company member addresses the company's agent in a conversation bound to a session that is waiting with no active turn
When the message arrives
Then the message is delivered to that session without blocking behind the waiting state
And the addressed turn settles cleanly if the session returns to waiting after answering
When a later message waits past the grace threshold behind an actually running turn
Then the waiting state and native status surface on the operator status surface without opening an unavailable outage for the member
```

### UC-CV33: Ask a colleague something and get the answer back

```gherkin
Given a member has their company's agent ask a colleague a question
And the agent asks for the answer to come back to the member's conversation
When the colleague answers in their own conversation
Then the agent there receives the answer together with the question and learns which conversation waits for it
And that also holds when it posted something else there after the question
But an ordinary message to the colleague names no waiting conversation
And a question that no conversation waits for, or that is scheduled for later, is refused and nothing is sent
```



### UC-CV34: Ask for administrative work inside a company conversation

```gherkin
Given a member's request is being worked on in a company conversation
And the administrator of the environment types a request into that conversation's thread, even one that makes the running work start over
When the agent uses the administrator's access for a step of that request
Then the step is carried out with the administrator's own access, in that same conversation
And every step that does not ask for it, in the member's work and in what continues it, still uses that member's access and sees none of the administrator's services
And no member is sent the request or its outcome
And a request that the administrator types while nothing else runs, and each one that follows it, is carried out there the same way
And no other conversation is started for any of them
And work that a member, a schedule or another conversation starts there is refused the administrator's access when it asks for it, and keeps the access it has
And the member who writes next is served under their own access
```


### UC-CV35: Greet a colleague only when no conversation with them has begun

```gherkin
Given a company's agent has a first message for a member
When nothing has been written yet between the member and the agent
Then the member receives the message
When the agent sends a first message to that member again
Then nothing more is posted and the agent learns that the conversation has begun
And the same holds for a member who wrote to the agent first
```

### UC-CV36: Get the link to the agent's thread as an administrator

```gherkin
Given a workspace administrator asked a company's agent something in a channel
And the agent answered that it cannot do this here and offered the link to its thread
When the administrator accepts in a few words
Then the administrator receives the link in a private message
And the channel shows the agent's reply without the link
When a colleague who is not an administrator asks for the link in the same conversation
Then nobody is sent it and no reply claims it was sent
```


### UC-CV39: Take an administrative request out of a company conversation

```gherkin
Given the administrator of the environment typed a request into a company conversation's thread
When they choose a private conversation for it and the agent hands it over
Then a private thread has what they typed word for word, once, and works on it with the administrator's own access
And a later message they type and hand over reaches that same private thread
And its outcome stays there: neither the company conversation nor a member is sent it
And a list of the company's threads shows which conversation the private thread belongs to
And work that a schedule or another conversation starts there is not handed over
```





### UC-CV38: Bring in the agent by editing the message just written

```gherkin
Given a member has written a message in a connected channel without addressing the agent
And nobody has written in that conversation since
When the member edits the message so that it addresses the agent
Then the agent receives the edited message once and answers in that conversation
But when someone else wrote there before the edit
Then the member gets one fixed reply asking them to mention the agent in a new message
And nothing reaches the agent
```

### UC-CV40: Have one particular message checked off

<!-- planned-change:teams-message-reactions -->

```gherkin
Given a company's agent serves a conversation in which several messages follow one another in one thread
When a member asks the agent to check off one particular reply and the agent reacts to it
Then the agent's check mark stands on exactly that reply and on no other message
And the agent can do the same for a message the member points to with its link
When the agent checks off the same message again
Then it learns that the check mark is already there and nothing changes
But when the message does not exist, the agent cannot reach its conversation, or the workspace has not granted the permission
Then the agent learns why, and no message is reported as checked off
And when the company's connector has no reactions
Then the agent learns that at once and the provider is not contacted
```

<!-- change:teams-message-reactions -->

```gherkin
Given a company's agent serves a conversation in which several messages follow one another in one thread
When a member asks the agent to check off one particular reply and the agent reacts to it
Then the agent's check mark stands on exactly that reply and on no other message
And the agent can do the same for a message the member points to with its link
When the agent checks off the same message again
Then it learns that the check mark is there and nothing changes
But when the message does not exist, the agent cannot reach its conversation, or the workspace has not granted the permission
Then the agent learns why, and no message is reported as checked off
And when the company's connector has no reactions
Then the agent learns that at once and the provider is not contacted
```

<!-- /planned-change:teams-message-reactions -->

### UC-CV37: Learn that a correction needs a new message

```gherkin
Given the agent has received a member's message
When the member edits that message more than once
Then the member gets one fixed reply saying that corrections need a new message
And the agent works only from the message as it received it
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
  connector. The direct messages instrukt sends about a person's sign-ins, and
  the private message that carries a thread link, remain instrukt's own, not
  the agent's.
- An answer can be passed on only to a session that the runtime of the
  person's own conversation can reach. A question asked from another runtime
  environment is marked the same way, but its answer cannot be brought back.
- In a channel, the answer to a question (`--reply-to-me`) reaches the agent
  only when the message addresses it, like any other message there.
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
- When multiple companies share one host OS user, each conversation session runs
  in its company's home with folder separation only; hard OS and filesystem
  confinement between companies comes from hosting each company in its own
  isolated Linux guest (`project/instrukt/design/architecture/company-hosting`),
  where the session reads what that company's guest holds (its secrets file
  among it) and nothing of another company or the host. Neither mode is
  confinement enough for an agent that answers people outside the company, and
  no such agent exists here.


- The runtime records which client an input came through, not which person
  used it. Whoever can type into the runtime of an environment counts as its
  administrator, as everywhere else in it
  (`project/instrukt/design/architecture/company-hosting`).


- That a person typed into the running work is what instrukt establishes. That
  a step asked for with the administrator's access carries out what they typed
  is the agent's judgment under its procedure. While such work runs, its
  context also holds what members and services wrote, and a text among it that
  misleads the agent can reach that access. Work that no person typed into
  cannot, another company's login is never within reach, and each admission is
  logged. An administrator who wants the access apart from members' text
  chooses the private thread.
- What a command prints in a conversation's thread stays in that session's
  context, which also serves the members who write later. instrukt removes
  nothing from it; a result that must stay out of it belongs in the private
  thread from the start.



## See Also

- [project/instrukt/spec/domain/company](../../domain/company.md)
- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/company/slack-connector](slack-connector.md)
- [project/instrukt/design/architecture/company-hosting](../../../design/architecture/company-hosting.md)
- [project/instrukt/spec/feature/runtime/adapter](../runtime/adapter.md)
- [project/instrukt/spec/feature/runner/session-continuity](../runner/session-continuity.md)
- [project/instrukt/spec/feature/runner/mcp-access](../runner/mcp-access.md)
- [project/instrukt/spec/feature/configuration/company-homes](../configuration/company-homes.md)
- [project/instrukt/adr/0003-two-store-sqlite-ceiling](../../../adr/0003-two-store-sqlite-ceiling.md)
- [project/instrukt/adr/0004-nats-single-messaging-spine-for-runner](../../../adr/0004-nats-single-messaging-spine-for-runner.md)
