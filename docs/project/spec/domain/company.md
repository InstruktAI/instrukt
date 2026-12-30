---
description: The company bounded context — a company's people talk to its agent in the channels they already use; connectors, the conversations they carry, who is answered, the answers posted back, and the speaker of each turn.
---

# Company — Spec

## What it is

<!-- planned-change:company-mail-arrival-events -->
The company context lets a company's people talk to the company's agent where
they already talk. It owns the
connectors that carry addressed messages in and explicit replies and direct
outreach out, canonical speaker email framing in conversation envelopes,
workspace member and reachable channel discovery (`instrukt company members`,
`instrukt company channels`), direct outreach and native scheduled chat
messages (`instrukt company message [--at]`,
`instrukt company scheduled list|cancel`),
curated working status (`instrukt company status`),
the conversations those messages belong to (each bound to one agent session in
the company's home), the decision of who is answered, and fail-closed active-turn
speaker resolution and live turn reconciliation over the runtime adapter's
`read_state`. Per-company OS and filesystem isolation is provided at the host-box
virtualization layer by running one isolated Linux guest per company
(`project/instrukt/design/architecture/company-hosting`), each running an ordinary
single-company `instrukt` installation. Its connectors act as thin protocol
adapters translating addressed provider messages onto the local NATS JetStream
conversation stream (`INSTRUKT_CONVERSATIONS`) for delivery through the
runner's shared keyed-concurrency consumer (`company-conversations`), while
executing outbound replies and direct outreach directly through the connector
without a pre-effect local outbox (`sdlc/policy/state-storage`). It keeps only
minimal restart-surviving state in `state/instrukt.db`
(`connected_conversations`, `conversation_turns`, and
`connector_watermarks`), its live connector diagnostics in
`state/runner-hosts.json`, its curated active-turn status under
`state/company-turn-status/`, and ephemeral in-memory refusal dedupe and
outage-notice tracking in the runner process. It does not own the company home
and its settings (configuration), the runtime adapter boundary (runtime), local
NATS JetStream transport, keyed consumer hosting, keyed start orchestration and
`instrukt run` process hosting (runner), or the state database's file and
migrations (work).
<!-- change:company-mail-arrival-events -->
The company context lets a company's people talk to the company's agent where
they already talk. It owns the
connectors that carry addressed messages in and explicit replies and direct
outreach out, canonical speaker email framing in conversation envelopes,
workspace member and reachable channel discovery (`instrukt company members`,
`instrukt company channels`), direct outreach and native scheduled chat
messages (`instrukt company message [--at]`,
`instrukt company scheduled list|cancel`),
curated working status (`instrukt company status`),
push-driven company shared-mailbox intake (`instrukt company mail`),
the conversations those messages belong to (each bound to one agent session in
the company's home), the decision of who is answered, and fail-closed active-turn
speaker resolution and live turn reconciliation over the runtime adapter's
`read_state`. Per-company OS and filesystem isolation is provided at the host-box
virtualization layer by running one isolated Linux guest per company
(`project/instrukt/design/architecture/company-hosting`), each running an ordinary
single-company `instrukt` installation. Its connectors act as thin protocol
adapters translating addressed provider messages onto the local NATS JetStream
conversation stream (`INSTRUKT_CONVERSATIONS`) for delivery through the
runner's shared keyed-concurrency consumer (`company-conversations`), while
executing outbound replies and direct outreach directly through the connector
without a pre-effect local outbox (`sdlc/policy/state-storage`). It keeps only
minimal restart-surviving state in `state/instrukt.db`
(`connected_conversations`, `conversation_turns`, `connector_watermarks`, and
`company_inbox_cursors`), its live connector diagnostics in
`state/runner-hosts.json`, its curated active-turn status under
`state/company-turn-status/`, and ephemeral in-memory refusal dedupe and
outage-notice tracking in the runner process. It does not own the company home
and its settings (configuration), the runtime adapter boundary (runtime), local
NATS JetStream transport, keyed consumer hosting, keyed start orchestration and
`instrukt run` process hosting (runner), or the state database's file and
migrations (work).
<!-- /planned-change:company-mail-arrival-events -->

It also records each knowledge proposal: a commit a conversation session
makes in its company's repository, in a turn whose speaker the connector
recorded as an administrator of the company. From those records, the
repository, and the caller's declared admission source it answers whether a
head is an admitted proposal, so both a recorded local administrator change
and a caller-classified trusted human pull request
(`project/instrukt/spec/feature/runner/pull-request-review`) are carried to
integration with no person merging them, while every other change waits for
a person.

## Canonical fields

### Cold-dialogue membership and hosted stores

Company publishes a read-only cold-dialogue membership snapshot through a
runner-declared interface implemented here and wired by the CLI. It identifies
the exact company home and native session/input identities bound to addressed
human requests, including retained conversation generations, with a membership
revision. It distinguishes confirmed membership, confirmed non-membership and
unavailable evidence. A retired generation does not lose its membership merely
because the current binding moved. The answer carries no surrounding channel
history or authority to interpret runtime message provenance.

The host catalog publishes locally accessible hosted company identities and
their confined Instrukt home locations on the current host, opened read-only
(`Opening::Quiet`) through the same composition boundary. It uses the
company-home contract, not filesystem searches for arbitrary database files.
Independently hosted Linux guests
(`project/instrukt/design/architecture/company-hosting`) hold their own
`state/history.db` inside each guest and are searched locally inside that guest;
the host catalog does not traverse remote runtime peer links to read unmounted
guests. Runner
owns the history files within that location and the read-only attributed host
search under `project/instrukt/spec/feature/runner/history`; the catalog grants
no host-side upgrade, migration or mutation, reading a valid older committed
company settings document converted in memory without writing to disk and
refusing behind stores or unsupported, newer or invalid company documents.

Company membership selects which bound runtime dialogue history can admit;
it neither selects a retention inventory nor redefines native project
discovery. Company consumers obtain these facts through this published
snapshot, rather than opening conversation tables. This boundary follows
`sdlc/policy/domain-ownership`.

### Aggregates

#### Conversation binding

- **Root entity:** One conversation's or company-scoped connector's binding to
  its agent session.
- **Contains:** Company, connector name and conversation binding key (the
  connector's conversation identity under `session_scope: conversation`, or the
  shared company binding under `session_scope: company`); the connector's
  assigned role and session scope; the session's runtime identity; any pending
  one-time rollover flag; minimal active-turn speaker correlation and
  post-effect reply settlement (`conversation_turns`); and optional curated
  working status for the active addressed turn. Inbound queuing, deduplication,
  and failed-turn retry timing belong to NATS JetStream rather than this
  aggregate's SQLite state.
- **Invariants:**
  - Under `session_scope: conversation`, one conversation has one session and
    one session serves one conversation; under `session_scope: company`, one
    shared standing session serves all admitted conversations of
    `(company, connector)` serially, tagging each incoming turn with its
    conversation identity, place context, thread and speaker.
  - Explicit frontstage is the sole outbound contract: raw model output and
    runtime transcripts are never scraped or posted; only explicit replies sent
    directly via `instrukt company reply`, direct outreach sent directly via
    `instrukt company message`, and curated working status set via
    `instrukt company status` reach members. `instrukt company reply` stays
    dedicated to conversations the session's binding already admits and never
    starts a conversation; `instrukt company message` sends ordinary agent
    posts directly through the connector to verified reachable targets within
    the calling session's own `(company, connector)` without creating phantom
    `connected_conversations` bindings or persisting local outbox rows.
  - Both opening launches and follow-up sends persist their deterministic input
    command identity before runtime execution so every turn, Turn 1 included,
    correlates identically against live runtime observations without clearing
    active-turn correlation when an explicit reply is posted mid-turn.

  - No state this context writes holds a file's bytes. The captured opening
    request persists the start without its turn files, as runner's keyed
    start persists it. A turn's files travel in memory with the turn's text on
    every path that delivers it: an opening hands them to runner's keyed
    start beside the request, which passes them to the runtime start on its
    first try and its replay, and a follow-up send and its replay carry them
    to the runtime send. One delivery holds the fetched files across its
    tries; a redelivery fetches them again. A successor or rollover opening
    is the conversation assignment alone and carries no turn files. Turn
    correlation keys on the addressed message's identity, never on file
    bytes.

  - Active-turn speaker resolution is fail-closed with three outcomes over
    `runtime`'s `read_state` (active turn identity plus neutral closed opening
    input) and a lock-free WAL snapshot of the state database
    (`project/instrukt/spec/feature/company/conversations`,
    `project/instrukt/spec/feature/runner/mcp-access`):
    1. *Verified active addressed turn:* present, active session (`running` or
       `needs-input`) whose live turn input identity matches an in-flight
       addressed message on this active binding returns that message's recorded
       member speaker, surviving restarts and remaining intact after explicit
       replies.
    2. *Fail-closed refusal:* any observation or store error, any non-present
       or non-active state (`waiting`, `input-ready`, `failed`, or `gone`),
       absent active turn or input identity, unavailable opening input,
       mismatched addressed turn, unknown input whose opening text carries a
       company member envelope, or any retired conversation generation
       (`runtime_generations`) refuses with a company-owned `SpeakerError`
       rather than falling back to a service login.
    3. *Confirmed direct operator / technical-owner turn:* confirmed active
       turn (`running` or `needs-input`) on the active generation whose input
       identity matches no company-delivered message and whose available opening
       text carries no company member envelope yields no addressed member
       speaker (never inheriting any prior member's identity, admin privilege,
       or credentials, and refused by `instrukt company status`).
  - On each delivery (first attempt or JetStream redelivery), the handler
    checks `conversation_turns` first: an `attempt_status = 'settled'` row
    acknowledges immediately; an `attempt_status = 'dispatched'` row indicates
    a runner restart or uncertain send and reuses its persisted
    `dispatch_command_id` to re-attach via `runtime`'s `read_state` without
    starting a second turn — including when `replied_at IS NOT NULL`, in which
    case member-facing working, curated, and unavailable status clears while
    the binding key remains held and active-turn speaker correlation stays
    intact under `AckKind::Progress` until `read_state` confirms the active
    turn has exited before settling and acknowledging; an
    `attempt_status = 'retry_pending'` row indicates a confirmed failed prior
    turn returning from delayed JetStream backoff and mints a fresh
    `dispatch_command_id`, `boundary`, and `packet_ref` after capturing fresh
    accompanying context up to `context_messages` (without a durable
    context-receipt ledger). While a turn runs, the handler observes live
    completion and failure through `runtime`'s `read_state` (including bounded
    recent turn history and pre-start grace) while extending JetStream's
    `ack_wait` via `AckKind::Progress`.
  - When live `read_state` confirms a turn failed without an explicit reply
    while retries remain, the handler transitions `conversation_turns` to
    `attempt_status = 'retry_pending'` and increments `retry_count` (preserving
    `ColdMembership`'s `Confirmed` / `NotMember` / `Unavailable` distinction
    across retried messages), then returns a delayed negative acknowledgement
    (`AckKind::Nak(Some(delay))`) so JetStream schedules bounded exponential
    backoff while releasing the binding key's active slot for newer ready
    messages; each addressed message completes or exhausts retries
    independently without cross-message supersession. Upon retry exhaustion or
    confirmed idle-without-reply completion, the handler makes one best-effort
    direct post of the standard member-facing error reply, records the real
    failure cause on company's status surface, raises one per-message operator
    anomaly through `project/instrukt/spec/feature/runner/anomaly-notification`,
    clears the in-memory outage interval, and settles the JetStream message
    (parking onto host-local `INSTRUKT_LOCAL_DLQ` under the standard consumer
    parking contract when retries exhaust)
    (`project/instrukt/spec/feature/company/conversations`,
    `project/instrukt/spec/feature/runner/event-consumers`).
  - `instrukt company status` is admitted under the `company-reply` capability
    action (`project/instrukt/spec/feature/configuration/roles-and-capabilities`),
    requires Outcome 1 (refusing Outcome 2 and Outcome 3), defaults to and
    restricts to the bound conversation under `session_scope: conversation`,
    and under `session_scope: company` requires an admitted `--conversation`
    matching the currently active addressed turn's conversation.
  - Pre-upgrade bindings flagged for explicit-frontstage rollover adopt a fresh
    generation carrying the freshly rendered explicit-frontstage opening brief —
    either on demand when unanswered or newly arrived work is present via
    runner's present-idle rollover contract once no turn is actively running, or
    on terminal-presence (`Absent`/`Archived`) succession — clearing the
    rollover flag atomically once the successor generation is adopted and
    leaving the prior thread as history
    (`project/instrukt/spec/feature/work/state-database`).


- What the environment's administrator types into a conversation's thread is
    answered in that thread. It admits single operations under the
    administrator's access and, on request, a private thread that holds no
    company assignment (`project/instrukt/spec/feature/company/conversations`).
    Company decides both from `runtime`'s typed inputs of the active turn alone
    and keeps no record of its own: an admission ends with its operation,
    runner's keyed start holds the private thread's binding, and the idempotent
    send of each input is keyed by that input's own identity.



- **Identifier:** Company, connector name and conversation identity (or shared
  company binding).
- **Lifecycle:** The first addressed message from an admitted sender starts the
  session by key; later ones wake it. The binding outlives a settled thread and
  ends with nothing instrukt does. Its contract is
  `project/instrukt/spec/feature/company/conversations`.

#### Connector

- **Root entity:** One company's named connector declaration of a registered
  kind.
- **Contains:** Its declared name, its required non-blank channel `handle`, its
  optional non-blank plain-language `purpose`, its registered kind (defaulting
  to the name when omitted), its role (default `company-agent`), its admission
  policy (`members`, `admins_only`, or `public_visitors`), its session scope
  (`conversation` or `company`), its optional jailed `procedure` override
  (permitted only when `admit: public_visitors`), its kind-specific settings,
  and its connection state.
- **Invariants:** A connector carries messages for the one company home that
  declares it; one company home may declare multiple named connectors of the
  same kind with isolated identities and provider rate limits. Explicit
  frontstage is unconditional across all internal connectors; connectors
  configured with `admit: public_visitors` route through the deterministic
  public visitor assistance pipeline (`project/instrukt/spec/feature/company/visitor-assistance`),
  keeping all stranger-facing state strictly in `state/helpdesk.db`, verifying
  email before spending any AI tokens, and serving operators through
  `instrukt helpdesk list|reply|resume|export|erase`. What it supplies for each
  addressed message, and what it does with an answer or curated working status,
  is the connector contract of
  `project/instrukt/spec/feature/company/conversations`; which messages count
  as addressed, who counts as the company's own and how an answer is rendered
  are its kind's own contract.
- **Identifier:** Company and declared connector name.
- **Lifecycle:** Declared in the company home under `connectors.<name>`; hosted
  while `instrukt run` runs; ends when the declaration is removed.

#### Incoming conversation requests

A push connector supplies a verifier for the public identity in a route and
a translator for the corresponding home declaration. The verifier needs no
posting credential. Only the matching home accepts its addressed result,
under the local company and connector names. Acceptance and subsequent use
require the same provider identity. Changing a registration cannot transfer
pending messages, reply destinations or session authority to its replacement
(`sdlc/policy/security-awareness`). Runner owns the handoff
(`project/instrukt/spec/domain/runner`).


The Teams adapter binds the tenant and bot to the admitted route. It carries
the verified conversation reference with the message, including the service
destination and the containing chat or channel and thread as applicable.
The stable conversation identity excludes the changeable service address.
Company records an optional credential-free reply reference with the
addressed turn at dispatch. A separate posting process reads that reference
for the active turn or, outside that turn, the latest admitted destination
of the selected conversation. A missing or ambiguous required reference
precludes posting. The reference retires with its turn
(`project/instrukt/spec/feature/work/state-database`).
Reply operations use only the verified destination under the matching declaration.
Outreach has no turn to take a destination from. The adapter confirms one with
the provider when it resolves the target and returns it in the same form, bound
to the current registration. The company passes it on to the post that follows
and keeps nothing. For a raw conversation id it first hands the adapter the
reference it holds, if any.
It translates directory evidence, message history and file references into
the shared connector vocabulary under
`project/instrukt/spec/feature/company/teams-conversations`.


The adapter verifies a channel file's effective grants against the current
audience. For a site-local group it resolves membership only on the verified
site of that channel, using a separate read credential scoped to selected
sites. It counts only identified principals with proven coverage. Neither
the folder location nor a group name establishes permission
(`sdlc/policy/security-awareness`).

An admitted message can require its provider record to complete its file
list. The connector supplies that ordered list before attachment preparation,
even when the notification named no files. The core distinguishes an
unavailable record from a complete empty list. File references remain
credential-free and only the fetch operation takes file content
(`project/instrukt/spec/feature/company/message-attachments`).

Push kinds that authenticate webhook handshakes or payloads with company-held
secrets (such as WhatsApp Business Cloud API) declare their verification-secret
field names on `Transport::Push`; ingress verification resolves only that
narrow verification subset from the declaring company's secrets on guest-local
routes (never the posting `access_token`) and refuses remote cross-host routes
for such kinds. Multi-message provider payloads validate and encode every
message before publishing any, retaining them in order. The WhatsApp adapter
binds each 1:1 customer chat (`wa_id`) to the route's `phone_number_id` in its
`ReplyReferenceEnvelope`, ignores non-message statuses and group deliveries,
returns `Admission::NotOwn` unconditionally under internal admission so
customer chats route through `admit: public_visitors`
(`project/instrukt/spec/feature/company/visitor-assistance`), and maps Meta's
24-hour customer-service window expiry (`131047`) to
`AnswerDisposition::ReplyWindowExpired`
(`project/instrukt/spec/feature/company/whatsapp-conversations`).

#### Company host

- **Root entity:** One company's hosting environment under
  `project/instrukt/design/architecture/company-hosting`: a dedicated isolated
  Linux guest on a host box (running its own single-company `instrukt`, local
  NATS, runtime, agent programs, and native Docker) or a single-host company
  home on a shared machine.
- **Invariants:** Company hosting stays independent of any specific runtime's
  internal storage format; an isolated company guest keeps its irreplaceable
  `~/.instrukt/`, runtime data, and provider logins self-contained inside that
  guest so moving the company to another host box preserves them without
  splitting shared host databases.
- **Identifier:** Company name.
- **Lifecycle:** Provisioned as one isolated Linux guest on a host box and
  migrated between host boxes under
  `project/instrukt/design/architecture/company-hosting`.

#### Knowledge proposal

- **Root entity:** One commit a company's conversation session made in that
  company's repository, in a turn whose speaker the connector recorded as an
  administrator of the company, or whose speaker could not be established.
- **Contains:** The commit; the branch it was made on; the connector, the
  conversation and the session; the speaker, by the provider identity and the
  name the connector supplied, and whether the turn was in a direct message;
  when it was recorded. An unestablished entry holds the cause in place of the
  speaker.
- **Invariants:**
  - A proposal is recorded only by this context's recording, once the commit
    is made, from the speaker of the session's turn in progress, through the
    speaker lookup every speaker decision of this context uses. No commit
    message, procedure text or anything the agent writes makes a commit a
    proposal.
  - An administrator is admitted in a direct message and in a channel alike.
  - A commit in a turn whose speaker is no administrator, or in a session
    bound to no conversation of the company, is not recorded and is no
    proposal; the proposal store is not opened for it.
  - When the speaker lookup answers with an error because the runtime or the
    state database does not answer, it is asked again for up to five seconds;
    an error that remains records the commit as unestablished, with the error
    as its cause. An unestablished entry admits nothing.
  - When the proposal store cannot be opened or written, the recording writes
    its cause to the commit's standard error and records nothing; the commit
    is unrecorded and waits for a person. A failure of this local store is a
    defect of the part, not an outage.
  - Every admitted proposal adds at least one commit to the company's
    remote-tracking canonical branch and changes only the company's knowledge
    as publication classifies it (Knowledge source classification, below), the
    root `AGENTS.md` rendered from it, the company's source records under
    `sources/`, and — for a **Trusted human pull request** only — regular-file
    changes to root `company.yaml` and `instrukt.yaml` (never symlinks or
    submodules). One path outside that leaves the whole head waiting for a
    person.
  - Admission depends on the caller's declared proposal source (selected by
    runner under `project/instrukt/spec/feature/runner/pull-request-review`):
    - **Recorded local proposal:** every commit the head adds to the
      remote-tracking canonical branch must be a recorded knowledge proposal, and
      changed paths are restricted strictly to company knowledge, rendered
      `AGENTS.md`, and `sources/<64-hex>.yaml` (never `company.yaml` or
      `instrukt.yaml`);
      one unrecorded or unestablished commit leaves the head waiting for a
      person, and an unreadable or unmigrated legacy proposal store fails
      closed.
    - **Trusted human pull request:** admitted on its non-empty diff against
      the remote-tracking canonical branch and the trusted-human path guard
      (company knowledge, rendered `AGENTS.md`, regular-file
      `sources/<64-hex>.yaml`, and regular-file `company.yaml` and
      `instrukt.yaml`, refusing symlinks and submodules) without requiring local
      `post-commit` proposal records.
- **Identifier:** Company and commit.
- **Lifecycle:** Recorded by this context's recording operation, which the
  repository's `post-commit` hook run invokes
  (`project/instrukt/spec/domain/repository`). Retired by a later recording
  once its commit is contained in the remote-tracking canonical branch, or no
  local branch, remote-tracking branch or worktree's `HEAD` holds it. A commit
  not yet pushed therefore stays current for as long as a branch or worktree
  carries it.
### Knowledge source classification

The proposal admission core consumes publication's ordinary company source
classification and separately retains its explicit rendered root entrypoint
case. The source-format input covers company-owned project taxonomy sources,
project index and optional schema; it admits neither base release-data edits
nor arbitrary generated/configuration/runtime paths. Company identity,
source-appropriate authorship (recorded speaker/admin for local proposals or
runner-established trusted human GitHub author for direct pull requests), and
whole-head path invariants apply.

This context separately admits the company's source records
(`general/spec/source-records`): a regular file directly under the
repository's top-level `sources/` directory, named by the 64 lowercase
hexadecimal digits of its source's content identity without the `sha256:`
prefix (`sources/<64-hex>.yaml`). Any other path under `sources/`, a nested
directory, a symbolic link or another name leaves the whole head waiting for
a person. Admission reads each changed path and its git entry mode, never a
file's content; a record's content is reviewed with the knowledge it travels
with. Publication's classification is unchanged: source records are never
knowledge and never published.

## Ubiquitous language

**Connector**
: One company home's named channel connection, declared under
  `connectors.<name>`. It uses a registered connector kind to carry addressed
  messages in and answers out, and implements the connector interface this
  context defines.

**Connector kind**
: A registered channel provider (such as `slack`, `teams`, or `website`),
  selected by a connector's `kind` field or by its map key under `connectors:`
  when `kind` is omitted. Each kind declares the provider settings its entry
  takes.
  The `website` connector kind serves a company's public Shadow DOM chat
  widget, browser session/SSE API, and email-verification landing endpoint on a
  guest-local loopback port exposed through `guest-public-ingress`
  (`project/instrukt/spec/feature/company/embedded-chat`), keeping visitor
  sessions and transcripts in `state/helpdesk.db`
  (`website_chat_conversations` and `website_chat_messages`, per
  `project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db`).

**Conversation**
: A person talking to a company's agent in one place of a connected channel,
  bound to exactly one agent session in the company's home.

**Addressed message**
: A message its connector's contract counts as meant for the agent; it starts
  one turn.

**Speaker**
: The company member whose addressed message started a conversation session's
  current turn.

**Curated turn status**
: An optional short, agent-authored progress line set via
  `instrukt company status` for the currently active addressed turn, replacing
  the default working indicator until overwritten or the turn ends.

**Company host**
: One company's hosting environment — an isolated Linux guest on a host box
  running its own single-company `instrukt` installation
  (`project/instrukt/design/architecture/company-hosting`), or a company home on
  a shared host.

**Knowledge proposal**
: A commit a company's conversation session made in its company's
  repository, in a turn whose speaker the connector recorded as an
  administrator of the company.

**Admitted proposal**
: A head that adds at least one commit to the company's remote-tracking
  canonical branch, whose changed paths are only the company's knowledge as
  publication classifies it, the root `AGENTS.md` rendered from it, the
  company's source records under `sources/`, and (for a trusted human pull
  request only) regular-file `company.yaml` and `instrukt.yaml`, and that
  satisfies the caller's declared admission source — either every added
  commit is a recorded knowledge proposal (recorded local proposal) or the
  caller supplies trusted human pull-request provenance
  (`project/instrukt/spec/feature/runner/pull-request-review`). Only an
  admitted proposal enters automated proposal handoff to integration.

## Ownership boundary

- **Owns:** connectors and their hosting; the provider-neutral connector
  interface (including context email enrichment, workspace member discovery,
  reachable channel discovery, and outreach target resolution); conversation
  bindings, canonical speaker email envelope framing, per-message turn delivery
  and live turn-completion reconciliation over `runtime`'s `read_state`, who is
  answered, the fixed reply to someone who is not, bounded failed-turn retry
  exhaustion, direct explicit replies (`instrukt company reply`), workspace
  member and reachable channel discovery (`instrukt company members`,
  `instrukt company channels`), direct outreach (`instrukt company message`),
  direct connector posting (including terminal error replies), curated working
  status (`instrukt company status`), fail-closed active-turn speaker resolution
  and its `SpeakerError` type, the meaning and writes of the conversation tables
  of `project/instrukt/spec/feature/work/state-database`, and curated turn
  status files (`state/company-turn-status/`).
  Also owns provider-neutral message-attachment routing (`audio/*` classified as
  voice messages and transcribed in message order; non-audio files named by name
  and media type and their content delivered readable to the turn), the
  code-owned in-memory size caps for fetched files, the internal `Transcriber` port and its direct OpenAI-compatible
  multipart HTTP adapter (`POST {url}/audio/transcriptions` through the
  host-constructed `instrukt-outside::Gate`), handing each fetched non-audio
  file to its turn as a runtime turn file, in message order, within code-owned
  per-file and per-message byte caps that never exceed the selected runtime's
  declared turn-file limits, classifying before the turn starts every file
  outside those limits (including an empty file, a blank name or media type,
  one longer than the runtime takes, and, in message order, a file that would
  carry a declared per-turn byte total past its limit) as not delivered so a
  permanent limit never becomes a retry, member-envelope transcript and attachment framing that
  marks each file delivered or not delivered with its cause, and bounded
  JetStream retry (`CONVERSATION_MAX_DELIVER`) with exhaustion settlement on
  transient attachment fetch, runtime upload or transcription unavailability.
- **Conversation context.** The company core owns selection, omission and
  fixed member-facing text (`project/instrukt/spec/feature/company/conversations`).
  Connectors supply ordered earlier records with speaker, optional canonical
  email, time, text, authorship, addressing and whether the record belongs to
  the conversation or its surrounding discussion. Connectors identify
  posts by their provider account. They exclude provider notices and
  private platform messages before offering records. The core tells the
  connector when it has enough. Reconnect deduplication uses the connector's
  opaque conversation and message identities.
- **Session authorship.** The core supplies an opaque per-post marker for
  each piece of an explicit reply or outreach. A connector carries that
  marker with the post and returns it as evidence on earlier records from
  its account. Only the core compares it with the receiving session, within
  the same company and named connector. A shared account alone establishes
  no session identity. A marker grants no authority. When the writing session
  wants the answer brought back, the marker also names that session, and the
  core believes the name only when the marker was made for that session. A
  connector that can start a conversation with a member also offers its post,
  marker included, as an earlier message when the member writes back.
- **Sources of earlier records.** The same transient selection accepts a
  finite range supplied by a connector or records read in pages. The scope
  is the actual provider conversation even when sessions are shared. The
  runner owns retention and retry of the addressed input
  (`project/instrukt/design/architecture/homes`, `sdlc/policy/state-storage`).

- **Does not own:** company homes, members, secrets and the `connectors:` map's
  validation, owned by configuration; the vendor-neutral runtime adapter
  boundary and concrete runtime adapters, owned by runtime
  (`project/instrukt/spec/domain/runtime`); keyed start and present-idle
  rollover orchestration, `instrukt run` process hosting, and assignment
  resolution, owned by runner; which MCP declarations a caller sees and the
  login a call carries, owned by runner
  (`project/instrukt/spec/feature/runner/mcp-access`); the state database's
  file, migrations and writer rules, owned by work.
- **Published contracts:**
  - The connector interface (`instrukt-connector`): every connector implements
    it, and the conversation core reaches a channel only through it. Alongside
    message intake, admission, context capture (carrying optional canonical
    `email` on both admitted senders and accompanying earlier messages),
    posting, private direct messages, and status, the interface defines
    provider-neutral member discovery (`list_members`, returning full workspace
    members with `id`, `name`, optional canonical `email`, and `is_admin`),
    channel discovery (`list_channels`, returning reachable joined channels with
    opaque `id`, display `name`, optional parent `group` for hierarchical
    messaging platforms, canonical `#`-prefixed `--to` `address`, and privacy
    flag), and target resolution (`resolve_target`,
    translating a parsed `TargetSpec` — canonical `Email`, `#`-prefixed
    `Channel` path including hierarchical names, or opaque `Conversation`
    fallback — into a verified reachable `ResolvedTarget` whose opaque
    `conversation` is accepted by `Connector::answer` and whose typed
    `TargetKind` distinguishes `Direct { recipient }` — carrying the provider
    user identity accepted by `Connector::direct_message` — from `Channel`, or
    a typed `TargetError` distinguishing `NotFound`, `Ambiguous`, and
    `Provider` failures). Provider
    details stay strictly inside each connector crate (`sdlc/principle/design-fundamentals`, DIP).
    For message attachments (`project/instrukt/spec/feature/company/message-attachments`),
    each `Incoming` message carries ordered provider-neutral `attachments`
    (`Attachment { id, name, media_type, size: Option<u64>, locator: Option<String> }`):
    each connector acts as an anti-corruption layer normalizing provider wrapper
    content types (such as Microsoft Teams `application/vnd.microsoft.teams.file.download.info`
    and `application/vnd.microsoft.card.audio`) into standard MIME `media_type`
    values, permitting absent upfront `size` when a provider omits byte lengths
    in message metadata, and keeping `locator` strictly credential-free (never
    placing pre-authenticated bearer URLs or secrets on NATS JetStream). The
    interface defines `fetch_attachment(conversation, message, attachment, max_bytes)`
    returning `Result<FetchedAttachment, AttachmentFetchError>` (`TooLarge`,
    `NotPermitted`, or transient `Unavailable(ConnectorError)`), passing full
    `(conversation, message, attachment)` context so connectors resolve
    provider- and context-dependent download locators (Slack `files.slack.com`
    and `files.info`, Bot Framework media URLs, short-lived pre-authenticated
    download URLs refreshed via provider APIs, or Graph `hostedContents`)
    strictly inside the connector crate under `max_bytes` with no copy stored on
    disk. `check_permissions` returns `Result<PermissionCheck, ConnectorError>`
    distinguishing `Ready`, non-withholding `Degraded { finding, wait }` (so a
    connector missing an optional capability scope such as Slack `files:read`
    keeps serving while surfacing its finding in operator status and re-checking
    on the outside-gate wait until cleared), and withholding `Err(ConnectorError)`.
  - Each connector kind's declaration: the fields its `connectors.<kind>` entry
    takes, published as data, against which configuration validates a company
    home (`project/instrukt/spec/domain/configuration`), together with the kind's
    setup at its provider, which `instrukt config schema` shows
    (`project/instrukt/spec/feature/configuration/configuration-editing`).
  - The hosting the runner declares and this context implements: opening and
    supervising the thin protocol connections (publishing raw addressed
    provider messages to `INSTRUKT_CONVERSATIONS` with deterministic
    `Nats-Msg-Id` before provider acknowledgement, running minimal watermark
    reconnect scans, and driving best-effort working status and in-memory
    outage notices), supplying the keyed conversation message handler (binding
    key extraction, fresh sender admission with in-memory refusal dedupe, fresh
    context capture, runtime dispatch, live `read_state` turn observation, and
    terminal error-reply/anomaly settlement) to runner's shared keyed-concurrency
    consumer runtime, seeding `connector_watermarks` from legacy read-back
    state at the upgrade boundary, and producing the conversations section of
    `instrukt events status`.
  - The conversation assignment lookup, which the runner's assignment
    resolution takes beside work's own, returning the connector's recorded role
    and company home. It recognises a conversation's session from the
    runner's binding of the conversation's key, which the runner records with
    the session's fixed native thread before the session starts, so a
    conversation session is recognised from its first command.
  - The direct explicit reply operation (`instrukt company reply`), which
    verifies an active company conversation binding via lock-free WAL read,
    checks that the target conversation is admitted on that
    `(company, connector)`, resolves active-turn correlation via `runtime`'s
    live `read_state` (failing closed on live observation error, and
    restricting addressed-turn linkage under `session_scope: company` to the
    active addressed turn's own conversation), opens that binding's declared
    `(company, connector)`, splits verbatim text to the connector's declared
    message limit, posts ordered pieces directly through `Connector::answer`
    outside any database lock (returning provider errors directly without
    persisting pre-effect outbox rows), and strictly after all pieces succeed
    commits a short local post-effect settlement write on `conversation_turns`
    in `state/instrukt.db` (`replied_at` and optional `provider_post_id`) while
    keeping active-turn speaker correlation intact until the turn exits.
  - The thread link of the direct explicit reply operation
    (`instrukt company reply --thread-link`), which takes the administrator
    standing and provider identity recorded with the active addressed turn,
    reads the calling session's link from `runtime`'s adapter, and delivers it
    through `Connector::direct_message` before the reply is posted. It looks
    nobody up, records nothing of its own, and for a connector requiring a
    verified destination uses that person's own verified personal
    conversation.
  - The curated turn status operation (`instrukt company status`), admitted
    under `company-reply`, which verifies an active addressed turn (Outcome 1)
    and target conversation binding (under `session_scope: company`, matching
    the active addressed turn's conversation), and atomically writes the
    validated progress line to `state/company-turn-status/<binding-digest>.json`
    without acquiring any database or writer lock.
  - The workspace member discovery operation (`instrukt company members`) and
    reachable channel discovery operation (`instrukt company channels`), both
    admitted under `company-reply`, each verifying an active company
    conversation binding via lock-free WAL snapshot, opening that binding's
    declared `(company, connector)` with company-scoped secrets through the
    registered connector kind, calling `Connector::list_members` or
    `Connector::list_channels` respectively, and outputting full workspace
    members (with canonical email addresses and `is_admin`) or reachable joined
    channels (with canonical `#`-prefixed `--to` addresses, optional group
    labels, privacy, and opaque IDs) without changing conversation state.
    Connector I/O holds no writer lock. After output, recording outside-call
    counts can wait for the writer lock (`project/instrukt/design/architecture/outside-gate`).
  - The direct outreach operation (`instrukt company message`), admitted under
    `company-reply`, which verifies an active company conversation binding via
    lock-free WAL snapshot, opens that binding's declared `(company, connector)`,
    parses and verifies `--to` via `Connector::resolve_target` (failing closed
    naming the unresolved target with nothing posted), splits verbatim text to
    the connector's declared message limit, and posts ordered pieces directly
    through `Connector::answer` without acquiring `state/writer.lock`, without
    persisting local outbox rows, without settling the calling session's active
    addressed turn, and without creating phantom `connected_conversations`
    bindings.


  - The reaction operation (`instrukt company react`), admitted under
    `company-reply`, which resolves its company and connector as direct
    outreach does and places one reaction on one named message through
    `Connector::react`, without changing conversation state or settling a turn.
    The message is named by its id within a conversation or by the provider's
    link. The connector reads a link as the conversation and message it names.
    The core then adds the current registration and the verified reference it
    holds for that conversation, as for outreach. Choosing the check mark and
    checking that the conversation is reachable belong to the connector. A
    connector that does not implement it refuses.


  - The customer channel operations (`instrukt company customer-channel`),
    admitted under `company-reply`, which resolve their company and connector as
    direct outreach does and create, adopt, show and fill the one internal
    channel a customer has. Creating, joining, inviting and reading who a channel
    is open to belong to the connector, as an optional capability of the connector
    interface (`channel_provisioning`). Which channel is whose, whom the company
    invites and what makes a channel usable belong to this context
    (`project/instrukt/spec/feature/company/customer-channels`).

  - The channel reading operation (`instrukt company read`), admitted under
    `company-reply`, which resolves its company and connector as direct outreach
    does and shows one thread or the top level of one channel, without changing
    conversation state. Listing a channel as the provider shows it now, and
    reporting a change no such listing shows, belong to the connector, as an
    optional capability of the connector interface (`channel_history`). What of
    it is new to a channel's agent, how much it is given and in what order belong
    to this context (`project/instrukt/spec/feature/company/channel-agent`).


  - The fail-closed speaker lookup: a function of this context returning a
    company-owned `SpeakerError` (mapped by each consumer seam, such as MCP
    access), called by the CLI for `instrukt mcp`, `post-commit` knowledge
    proposals, and `instrukt company status`, reading `state/instrukt.db`
    lock-free via WAL snapshot and correlating against `runtime`'s live
    `read_state`.
  Other contexts obtain conversation facts only through these; none reads the
  conversation tables or reply/status stores directly.
- **Allowed dependencies:** runtime supplies the vendor-neutral
  `RuntimeAdapter` trait (live `read_state` with structured active/recent turn
  correlation and neutral opening-input data, plus idempotent start and send
  primitives) through `instrukt-runtime`, without importing any concrete
  adapter crate; runner supplies keyed start and present-idle rollover
  orchestration, identity envelopes, and the state database handle the
  conversation core writes through; configuration supplies company homes with
  their settings, members and resolved secrets, and the declared connectors;
  work supplies the state database's file, writer lock and migrations. These
  relationships are specified in the context map position below.
- **Implementation roots:** `instrukt-company` (conversation core, outbound
  operations, status and connector host), `instrukt-connector` (connector
  interface and declarations), `instrukt-connector-slack`,
  `instrukt-connector-teams`, `instrukt-connector-telegram`, and
  `instrukt-connector-whatsapp` (provider adapters). The Teams adapter consumes
  `teams-protocol` through the boundary in `project/instrukt/design/architecture/overview`.

`instrukt-connector-whatsapp` implements the Meta WhatsApp Business Cloud API
push connector adapter (`kind = "whatsapp"`).

`instrukt company list` shares the `company` CLI namespace and is not this
context's: it lists the computer's recognised company homes and belongs to
configuration (`project/instrukt/spec/domain/configuration`,
`project/instrukt/spec/feature/configuration/company-homes`).

Knowledge proposals extend this boundary:

- **Owns:** which commits are knowledge proposals, and the unestablished
  entries; the admission rule; the recording, with its retry bound, its
  failure behaviour and its retirement; the proposal store with its bound and
  its condition.
- **Does not own:** what the company's knowledge is (configuration and
  publication, as cited in the invariants); the hook run at a commit
  (repository); reporting to the operator, opening a proposal's pull request
  and handing an approved one to the integrator
  (`project/instrukt/spec/domain/runner`); the review and its evidence
  (runner and work); the candidate (workflow and its integrator).
- **Published contracts:**
  - The proposal recording operation, which the `post-commit` hook run
    invokes through an interface core declares and the CLI wires. It never
    refuses or fails the commit. A recording writes the commit's atomic JSON
    file under `<company>/.instrukt/proposals/<commit_sha>.json` first, then
    computes which standing commit files the retirement rule retires and
    unlinks them lock-free.
  - The proposal lookups, declared by runner, implemented by this context and
    wired by the CLI, as the conversation assignment lookup is:
    - whether a head is an admitted proposal for the caller's declared
      admission source (recorded local proposal or trusted human pull
      request);
    - the unestablished entries whose commit a remote-tracking branch holds,
      with their causes;
    - the store's condition: usable, unreadable, or unwritable.
    Read lookups inspect `.instrukt/proposals/*.json` lock-free and never
    write the store; a corrupt JSON file fails closed.
- **State:**

  | Store | Nature | Owner | Loss cost | Medium and write isolation | Scope, bound and retirement |
  | --- | --- | --- | --- | --- | --- |
  | `state/company-turn-status/<binding-digest>.json` | Authoritative latest curated working status for one active addressed turn (`session`, `input_id`, `company`, `connector`, `conversation`, validated non-empty bounded single-line `text`, and `updated_at`), where `<binding-digest>` is the lowercase hexadecimal SHA-256 of `<company>\0<connector>\0<binding_conversation>`. | This context; single writer is `instrukt company status`. | Low: working indicator degrades to the default calm line. | Bounded single-record atomic JSON file written whole with owner-only permissions, symlink refusal, and zero database or writer lock. The connector host's status loop reads lock-free without mutating or unlinking the file, ignores entries whose `(session, input_id)` do not match the active turn, and warns and falls back to the default calm line on malformed or unknown-schema JSON. | Per home (`INSTRUKT_HOME`), excluded from home backup (`project/instrukt/spec/feature/runner/home-backup`). Bounded to at most one small file per conversation binding, overwritten in place by later status updates. |
  | Minimal restart-surviving conversation tables in `state/instrukt.db` (`connected_conversations`, `conversation_turns`, `connector_watermarks`) | Authoritative conversation-to-session bindings (`connected_conversations`, retaining the captured opening `RuntimeStart` request for idempotent keyed start replay and opening-turn `ColdMembership`), active-turn speaker correlation, retry/attempt disambiguation, and post-effect reply settlement (`conversation_turns`, carrying zero raw message body text), and per-connector reconnect watermarks (`connector_watermarks`, absent/`NULL` until a brand-new connector's first scan completes) (`project/instrukt/spec/feature/work/state-database`). Live cross-process connector connection state lives in `state/runner-hosts.json` (single-writer publication from the running runner); inbound queuing, deduplication, and failed-turn retry timing live on NATS JetStream (`INSTRUKT_CONVERSATIONS`); refusal dedupe, unavailable intervals, and active unfinished status tracking live ephemerally in runner process memory. | This context (meaning and writes); work owns `state/instrukt.db`'s file, `state/writer.lock`, and migrations. | Lost conversation-to-session bindings and active-turn speaker correlation; `connector_watermarks` loss falls back to the bounded reconnect scan relying on JetStream's 7-day deduplication window; must be preserved. | Shared SQLite WAL state database written in short transactions under `state/writer.lock` strictly outside external network I/O by the connector host, the keyed conversation consumer handler, and post-effect settlement in `instrukt company reply`. No dedicated `state/connector-read-back.sqlite` database exists. Read-only and non-settling synchronous callers (`instrukt mcp`, `post-commit` proposals, `instrukt company status`, `instrukt company members`, `instrukt company channels`, `instrukt company message`) read these tables via WAL snapshot without taking `state/writer.lock`. | Per home (`INSTRUKT_HOME`), covered by home backup (`project/instrukt/spec/feature/runner/home-backup`). `connector_watermarks` is strictly 1 row per declared `(company, connector)` (pruned on connector removal). `conversation_turns` separates current unsettled turns (`settled_at IS NULL`, bounded by `max_ack_pending`, never pruned by retention) from settled history (`settled_at IS NOT NULL`, bounded to 30 days after `settled_at` — exceeding the 7-day status failure window — and at most 1,000 settled rows per binding, pruned in bounded batches of up to 100 rows per periodic maintenance pass while marking `connected_conversations.turns_pruned = 1` so `ColdMembership` fails safe to `Unavailable`, and pruned on connector removal). Legacy `state/connector-read-back.sqlite` and 7 retired SQLite tables retire at schema migration 51; `connector_states` retires into `state/runner-hosts.json` at schema migration 65. |
  | Verified reply reference on `conversation_turns` | Authoritative, credential-free correlation of a turn with its provider registration, audience and service destination. | Company owns the reference and writes it at dispatch. Work owns the schema and migration. | A separate reply process or a restarted handler cannot recover an authenticated service address from a conversation ID alone. Without a required reference, posting stops. | The dispatch transaction writes the reference under the state database writer lock. The posting process takes a WAL snapshot by turn or latest admitted target before network I/O (`project/instrukt/spec/feature/work/state-database`). | Per home, at most one bounded reference per dispatched turn. The turn's retention and removal also retire its reference. |
  | `.instrukt/proposals/<commit_sha>.json` in the company's home, kept out of the repository by the home's ignore lines | Authoritative: who asked for each recorded commit, learned only while the turn is in progress. | This context; written only by its recording operation. | Lost intent, failing closed: an administrator's pending proposal is no longer admitted and waits for a person. | Lock-free per-commit atomic JSON files written whole beside their previous version and renamed into place with owner-only permissions (`0600` files in `0700` directory) and symlink refusal — zero SQLite database, lock file, or schema migration. Concurrent committing sessions produce distinct commit SHAs and never contend on a shared file or lock. | The company's home, self-contained and isolated from host `state/instrukt.db` so it moves cleanly with the company guest's backup (`project/instrukt/design/architecture/company-hosting`). Bounded by the recorded commits a local branch, remote-tracking branch or worktree's `HEAD` still holds and the remote-tracking canonical branch does not contain, retired by unlinking under the Lifecycle rule above. An unreadable file fails closed and is left as found, since nothing rebuilds it. |


- **Channels with one agent:** what such an agent was given of its channel, and
  the changes noted for it since, are authoritative state of this context in the
  `channel_agents` and `channel_thread_notes` tables of `state/instrukt.db`. What
  a message gives is written with its dispatch and counts from the transaction
  that records its answer or its settlement. The connector host writes a note
  before the connector acknowledges the change to its provider
  (`project/instrukt/spec/feature/work/state-database`).


- **Customer channels:** the association of a customer with its channel is
  authoritative state of this context in the `customer_channels` table of
  `state/instrukt.db`, written by `instrukt company customer-channel` in short
  transactions outside provider calls and covered by home backup
  (`project/instrukt/spec/feature/work/state-database`).

<!-- planned:company-mail-arrival-events -->
- **Shared company inboxes:** the per-inbox history cursor, watch renewal and
  expiration timestamps, last verified push timestamp, and alert-episode flags
  (`delivery_alerted`, `auth_alerted`) for declared `inboxes.<key>` are
  authoritative state of this context in the `company_inbox_cursors` table of
  `state/instrukt.db` (strictly one row per declared `(company, inbox)`, storing
  zero raw mail text, sender/subject/filename metadata, or credentials), written
  outside Gmail API I/O in the same SQLite transaction as `events` when
  recording `company.mail.received` and covered by home backup
  (`project/instrukt/spec/feature/company/mail-arrival-events`,
  `project/instrukt/spec/feature/work/state-database`).
<!-- /planned:company-mail-arrival-events -->

- **Allowed dependencies:** runtime supplies live `read_state` with structured
  active/recent turn correlation and neutral closed opening-input data for
  speaker lookup; the repository's own git answers refs and containment.

## Event subjects and origins

<!-- planned-change:company-mail-arrival-events -->
| Event | Subject | Origin | States |
| --- | --- | --- | --- |
| `company.member_joined` | `member:<company>/<connector>/<provider id>` | `company:<name>` | A person became one of the company's own on that connector. |
| `company.website_chat.reply_posted` | `conversation:<company>/<connector>/<conversation>` | `company:<name>` | A website chat reply or notice was stored. |
| `company.website_chat.visitor_verified` | `conversation:<company>/<connector>/<conversation>` | `company:<name>` | A website chat visitor verified their address. |
<!-- change:company-mail-arrival-events -->
| Event | Subject | Origin | States |
| --- | --- | --- | --- |
| `company.member_joined` | `member:<company>/<connector>/<provider id>` | `company:<name>` | A person became one of the company's own on that connector. |
| `company.website_chat.reply_posted` | `conversation:<company>/<connector>/<conversation>` | `company:<name>` | A website chat reply or notice was stored. |
| `company.website_chat.visitor_verified` | `conversation:<company>/<connector>/<conversation>` | `company:<name>` | A website chat visitor verified their address. |
| `company.mail.received` | `mail_message:<company>/<inbox>/<message_id>` | `company:<name>` | A message arrived in a declared shared company inbox (`{"inbox", "message"}` only). |
<!-- /planned-change:company-mail-arrival-events -->

## Use cases

- **Conversations** — [project/instrukt/spec/feature/company/conversations](../feature/company/conversations.md)
  — ask a company's agent where the team talks, be answered there by the one session that knows the conversation.
- **Slack connector** — [project/instrukt/spec/feature/company/slack-connector](../feature/company/slack-connector.md)
  — connect a company's Slack workspace without a public address; only a tag reaches the agent.
- **Teams conversations** — [project/instrukt/spec/feature/company/teams-conversations](../feature/company/teams-conversations.md)
  — ask privately or bring the agent into a shared discussion with its files.

- **Telegram conversations** — [project/instrukt/spec/feature/company/telegram-conversations](../feature/company/telegram-conversations.md)
  — connect a Telegram bot to the public help desk for private chats using outbound polling.
- **WhatsApp conversations** — [project/instrukt/spec/feature/company/whatsapp-conversations](../feature/company/whatsapp-conversations.md)
  — connect a company's Meta WhatsApp Business Cloud API phone number through
  guest-local public ingress into the public visitor help desk with verified
  email-wall admission, voice-note transcription, and 24-hour window email
  fallback.

- **Message attachments** — [project/instrukt/spec/feature/company/message-attachments](../feature/company/message-attachments.md)
  — speak to the company's agent with a voice message and be answered as if typed; send it other files and it reads them.
- **MCP access** — [project/instrukt/spec/feature/runner/mcp-access](../feature/runner/mcp-access.md)
  — a call carries the login of the person being answered; this context supplies who that person is.

- **Mail delivery** — [project/instrukt/spec/feature/company/mail-delivery](../feature/company/mail-delivery.md)
  — one internal, provider-neutral transactional SMTP sending path (`instrukt-company::mail`) for deterministic platform flows, consuming admitted per-company SMTP settings and committed company template overrides (`email-templates/<name>.yaml`) with shipped defaults, mandatory TLS/STARTTLS, zero local pre-effect outbox, and outside-call counting under `service = "smtp"`.

<!-- planned:company-mail-arrival-events -->
- **Mail arrival events** — [project/instrukt/spec/feature/company/mail-arrival-events](../feature/company/mail-arrival-events.md)
  — push-triggered company shared-mailbox intake (`instrukt-company::mail_inbox`) emitting `company.mail.received` events on the `mail_message` subject (`ReferenceKind::MailMessage`), keeping cursor, watch, and alert-episode bookmarks in `company_inbox_cursors` inside `state/instrukt.db` atomically with `events`, routing read-only Gmail v1 REST calls through runner's `instrukt-outside::Gate` and `CallMeter`, delegating company inbox OAuth registration/sign-in/renewal/revocation (`inbox:<key>`) to runner's `mcp::inbox` contract, and exposing event-confined `instrukt company mail show|fetch|evidence|retry|clients|sign-in|sign-out|status|sync` commands (separate from `email_responders` and `state/helpdesk.db`).
<!-- /planned:company-mail-arrival-events -->

## Governing designs and decisions

- [project/instrukt/adr/0010-use-narrow-teams-rest-clients](../../adr/0010-use-narrow-teams-rest-clients.md) — choice of Microsoft protocol client and transport boundary.
- [project/instrukt/adr/0011-resolve-channel-site-groups](../../adr/0011-resolve-channel-site-groups.md) — resolution of site-local grants for channel files.

- [project/instrukt/design/architecture/company-hosting](../../design/architecture/company-hosting.md) — uniform host-box to per-company Linux guest isolation and migration topology.
- [project/instrukt/adr/0005-per-company-linux-guest-isolation](../../adr/0005-per-company-linux-guest-isolation.md) — why each company is isolated in its own full Linux guest rather than host-orchestrated thin Docker containers.
- [project/instrukt/adr/0006-direct-openai-compatible-audio-transcription-client](../../adr/0006-direct-openai-compatible-audio-transcription-client.md) — why `instrukt-company`'s audio transcription adapter posts multipart requests directly through `instrukt_outside::http::build_client` and `instrukt-outside::Gate` rather than adopting `async-openai`, `genai`, or `openai-api-rs`.
<!-- planned:company-mail-arrival-events -->
- [project/instrukt/adr/0014-direct-gmail-rest-client-for-company-inboxes](../../adr/0014-direct-gmail-rest-client-for-company-inboxes.md) — narrow read-only Gmail v1 REST client over `instrukt-outside` and runner-owned `inbox:<key>` OAuth storage.
<!-- /planned:company-mail-arrival-events -->

## Context map position

- **runner → company — Customer / Supplier:** the runner's published
  outside-call count contract. This context's calls to outside services are
  counted by the host's call meter and handed to the runner's record at the end
  of each pass and when a one-shot command ends
  (`project/instrukt/design/architecture/outside-gate`, Counting calls).

- **Runtime** — customer / supplier: runtime supplies live `read_state` with
  structured active/recent turn correlation and neutral closed opening-input
  data for fail-closed active-speaker resolution and live turn tracking,
  idempotent start and send primitives, a follow-up send carrying its turn's
  files (an opening's files reach the start through runner's keyed start),
  and the selected runtime's declared turn-file limits
  (`project/instrukt/spec/domain/runtime`).
- **Runner** — customer / supplier, both ways: runner supplies the local NATS
  JetStream conversation publication transport (`INSTRUKT_CONVERSATIONS`), the
  shared keyed-concurrency consumer runtime (`company-conversations`), keyed
  start (which hands an opening turn's in-memory files to the runtime start on
  its first try and its replay, never persisting them) and present-idle
  rollover orchestration, identity envelopes and the state database handle;
  this context supplies thin connector hosting, the keyed conversation message
  handler, upgrade-boundary watermark seeding, the conversation assignment
  lookup that runner declares, the fail-closed speaker lookup that MCP access
  uses, and the direct messages to one person that MCP sign-in sends through a
  connector.
- **Configuration** — customer / supplier: configuration supplies company
  homes, their members, resolved secrets and declared connectors. Published
  language: this context's connector declarations, which configuration
  validates against.
  Configuration also supplies admitted global `llm.transcription` settings
  (`LlmAdmission`, withheld alone when invalid) and optional resolved `${NAME}`
  `api_key` from `~/.instrukt/secrets.env`
  (`project/instrukt/spec/feature/configuration/layered-configuration`).
- **Work** — customer / supplier: work supplies the state database's file,
  writer lock and migrations.
- **Repository** — customer / supplier: this context supplies the proposal
  recording operation the `post-commit` hook run invokes.
- **Runner** (knowledge proposals) — customer / supplier: runner declares the
  proposal lookups and this context implements them; what reaches the
  operator and what is carried to review and integration are the runner's.
- **Channel providers** — anti-corruption layer: each connector translates its
  provider's messages into conversation turns and answers back, at the
  connector interface.
- **Configured transcription endpoint** — anti-corruption layer: `instrukt-company`'s
  transcription adapter translates the admitted global OpenAI-compatible
  `POST {url}/audio/transcriptions` endpoint behind its internal `Transcriber`
  port, bringing every try through the host-constructed
  `instrukt-outside::Gate`
  (`project/instrukt/design/architecture/outside-gate`).

- **Configured company SMTP relay** — anti-corruption layer: `instrukt-company::mail`
  delivers deterministic platform transactional emails directly over mandatory
  STARTTLS or implicit TLS using each company's admitted `email` configuration
  and dedicated company-home SMTP credential, rendering committed
  `email-templates/<name>.yaml` overrides (falling back to shipped defaults on
  absence) and counting each attempted submission through the host's
  `CallMeter` (`service = "smtp"`) with zero local outbox.

- **Inbound shared-mailbox email answering (`instrukt-company::email_responder`)** —
  answers incoming mail for shared company mailboxes strictly through the
  company's declared mailbox MCP server (`instrukt mcp`) on the runner sweep
  cadence (`CompanyPorts::sweep_email_responders`), applying pre-jail HTML
  stripping, attachment exclusion, and fail-closed `TextScreening` with
  metadata-only staff alerts, jailed drafting (`company/procedure/email-answering`)
  and independently toggleable bounded review (`company/procedure/email-reviewing`),
  deterministic out-of-jail draft materialization and (in `send` mode)
  authority-revalidated host sending, with confirmed post-effect receipts and
  sweep cursors stored in registered `state/helpdesk.db`
  (`project/instrukt/spec/feature/company/inbound-mail-answering`).

## See Also

- [project/instrukt/spec/feature/company/visitor-assistance](../feature/company/visitor-assistance.md)
- [project/instrukt/spec/feature/company/inbound-mail-answering](../feature/company/inbound-mail-answering.md)
- [project/instrukt/adr/0010-use-narrow-teams-rest-clients](../../adr/0010-use-narrow-teams-rest-clients.md)
- [project/instrukt/adr/0011-resolve-channel-site-groups](../../adr/0011-resolve-channel-site-groups.md)
