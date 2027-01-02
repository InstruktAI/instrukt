---
description: The map of homes — for each cross-cutting concern the one place in instrukt that owns it, the concerns that have no home yet, and the known divergences.
---

# Homes — Design

## Required reads

- [project/instrukt/design/architecture/overview](overview.md)

## Purpose

For each concern a feature would otherwise solve for itself, this map names
the one place that owns it. A change uses the home named here
(`project/instrukt/principle/one-home-per-concern`). Whoever changes a home
changes this map in the same delivery.

## Inputs/Outputs

### Lanes

| What travels | How it travels |
|---|---|
| Work inside a todo, between an orchestrator and its workers | The runtime. The orchestrator starts a worker, instructs it and receives its end. The worker's stamp in the work record is the evidence of what it did. |
| A fact for a standing agent, from another agent, a person's command or an outside system | An event of a type the procedure subscribed to (via published procedure frontmatter or an enabled committed `company.yaml` `procedures.<key>.subscriptions` entry scoped to `company:<name>`) — or a committed `company.yaml` scheduled procedure due event (`runner.company_procedure_due`) routed exclusively to its named procedure — delivered by the runner (always active whenever `runner.runtime` is configured). |
| A fact for a todo's orchestrator, from another agent, a person's command or an outside system | An event of a type the procedure subscribed to on a runner-enabled host, or the runner's pickup and input log for `modules.todos`-local inputs (an admitted GitHub mention, an authorized task occurrence wake, or the runner's one recovery input). |
| An addressed company member message for a company conversation session | Published by the thin protocol connector to the isolated local NATS JetStream conversation stream (`INSTRUKT_CONVERSATIONS`) and delivered by the runner's shared keyed-concurrency consumer (`company-conversations`), structurally separate from domain event streams so `procedure-activation` never receives conversation traffic. |

The single ingress receiver also serves providers that push conversation
messages. Runner carries a verified submission to the declaring computer
for local acceptance (`project/instrukt/spec/domain/runner`). Retention starts
at the local conversation stream. The connector supplies the translation at
both ends (`project/instrukt/spec/domain/company`).

Product feedback crosses the company boundary by an explicit HTTPS submission.
The ingress receiver hands it to the cluster stream `INSTRUKT_FEEDBACK`,
a sibling of the sign-in return stream outside event activation. Task timing
opens the reader on the separate reacting computer. Screening supplies the
verdicts before the runner's keyed start, and the thread reaches its operator
through existing operator attention
(`project/instrukt/spec/feature/runner/product-feedback`,
`project/instrukt/spec/domain/runner`).


A webhook delivery crosses from the ingress to the reacting computer through
the cluster stream `INSTRUKT_INBOUND`, which holds what nobody has verified yet
and which no event consumer reads. Verified there, it becomes an event on the
ordinary event stream
(`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`).


### Homes

<!-- planned-change:github-messages-acted-on-at-once -->
| Concern | Home | Specified in |
|---|---|---|
| Learning a fact from an outside system | The runner's sources. A change arrives as an event published from a verified webhook; the runner's change-notice reader turns it into the subject it names, and the source that owns that subject reads it at its next round. A subject the runner's own Git observation finds new is read once when it is found. What a next step waits for is also asked about at each round of the service, uncharged while unchanged. A sweep, at the runner service's start and at the sweep cadence, reads state that can be asked for with conditional requests and catches a missed event; an installation without an ingress may declare a faster one. | `project/instrukt/spec/feature/runner/event-activation`, `project/instrukt/spec/feature/runner/single-ingress-webhook-termination`, `project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework`, `sdlc/policy/outside-call-cost` |
<!-- change:github-messages-acted-on-at-once -->
| Concern | Home | Specified in |
|---|---|---|
| Learning a fact from an outside system | The runner's sources. A change arrives as an event published from a verified webhook; the runner's change-notice reader turns it into the subject it names and wakes the runner service to read it immediately (coalescing bursts). A subject the runner's own Git observation finds new is read once when it is found. For a project connected to GitHub by a confirmed active webhook, the reacting computer recovers failed deliveries from GitHub's delivery list on a conditional cadence and makes no minute awaited reads; an unconnected project keeps awaited reads at each round of the service, uncharged while unchanged. A sweep, at the runner service's start and at the sweep cadence, reads state that can be asked for with conditional requests and catches a missed event; an installation without an ingress may declare a faster one. | `project/instrukt/spec/feature/runner/event-activation`, `project/instrukt/spec/feature/runner/single-ingress-webhook-termination`, `project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework`, `sdlc/policy/outside-call-cost` |
<!-- /planned-change:github-messages-acted-on-at-once -->
| Showing instrukt's own state on an outside system | The owning context's reflection: for recurring reflection, it writes where its own record differs from what it last wrote there (or where a source's read shows external change) and reads back only to confirm a write or settle an uncertain write; for rare or one-shot event-driven transitions, bounded live reconciliation is permitted when maintaining a persistent local cache would add disproportionate state or recovery complexity (`sdlc/policy/outside-call-cost`). | `project/instrukt/spec/feature/work/github-record` |
| Recording that something happened, for others to react to | An event of a declared type, appended to the event log in the transaction that records the fact. | `project/instrukt/spec/feature/runner/event-envelope`, `project/instrukt/spec/feature/runner/event-transport` |
| Getting an event to whoever wants it, retrying, and setting aside what keeps failing | NATS JetStream on the two messaging endpoints owns delivery: keeping a message until it is acknowledged, offering it again, dropping a repeat of its occurrence ID, counting attempts, setting aside what keeps failing in a dead-letter stream, and each reader's position. instrukt keeps the event log with each fact's publication state, published by the recording command at once and again by the runner's round until accepted, and the retained consumers' one matcher. | `project/instrukt/spec/feature/runner/event-transport`, `project/instrukt/spec/feature/runner/event-consumers` |
| Saying which procedure reacts to which event | The procedure's frontmatter, or a committed `company.yaml` `procedures.<key>` entry for company-scoped event `subscriptions` (`company:<name>` origin) and scheduled company due events (`runner.company_procedure_due`, where subscribed frontmatter and subscriptions are excluded). | `project/instrukt/spec/feature/runner/procedure-subscription-routing`, `project/instrukt/spec/feature/configuration/company-homes` |
| Starting a session, and replacing one that is gone | The runner's keyed start and rollover. | `project/instrukt/spec/feature/runner/session-continuity` |
| Handing an event to a session | The runner's input log. | `project/instrukt/spec/feature/runner/procedure-event-delivery` |
| Starting a todo's orchestrator and bringing it back | The runner's pickup, read from the work record each round; an admitted GitHub mention on an active, unheld todo waiting at a human approval gate wakes or rolls over its bound orchestrator through the same keyed pickup path and hands the mention over through the runner's input log. | `project/instrukt/spec/feature/runner/work-dispatch`, `project/instrukt/spec/feature/runner/procedure-event-delivery` |
| Noticing an orchestrator that stopped moving | The runner's watch: one recovery input, then `runner.attention.execution_stalled` to the coordinator. | `project/instrukt/spec/feature/runner/session-continuity`, `project/instrukt/spec/feature/runner/fleet-attention` |
| Running something at a time | The minute wake-up and task timing. | `project/instrukt/spec/feature/runner/task-timing` |
| Waiting, backing off or cooling down inside a long-lived loop | The outside gate. | `project/instrukt/design/architecture/outside-gate` |
| Keeping durable state | Registered SQLite stores (`project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db`): `state/instrukt.db` consolidates all authoritative local operational state by default (logical ownership per context using short WAL transactions under `state/writer.lock`); distinct workloads with no shared transaction with `state/instrukt.db` earn a registered store (with its own advisory lock file) via an ADR + registration here when justified by an incompatible retention/erasure lifecycle, independent write/lock isolation, or blast-radius boundary — currently optional `state/history.db` (searchable history indexing), `state/activity.db` (evaluation evidence), and `state/helpdesk.db` (stranger-facing help-desk state across all channels). Unregistered per-feature, single-table/single-row, per-writer lock-splitting, and pre-effect outbox SQLite stores remain prohibited. | `sdlc/policy/state-storage`, `project/instrukt/design/architecture/overview`, `project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db` |
| Protecting machine-local secrets and encrypting credentials kept in `state/instrukt.db` at rest | Configuration's owner-only `<selected INSTRUKT_HOME>/secrets.env` holds every configured and state secret that is included in encrypted home backups (including `${NAME}` references, `INSTRUKT_NATS_SEED`, and `INSTRUKT_STATE_KEY`, never in SQLite or a company home); work's state-database credential cipher encrypts credential columns in `state/instrukt.db` before writes and decrypts after reads. Non-exportable, host-bound macOS code-signing credentials (`signing/unlock-secret` and `signing/authority-backup.passphrase`, paired with `signing/code-signing.keychain-db` and `signing/authority-backup.p12`) live separately in `0700` `<live INSTRUKT_HOME>/signing/` because `secrets.env` is exported by `instrukt backup` and restored across computers (violating `sdlc/procedure/macos-stable-code-signing`) and `install.sh` signs binaries before a home or `secrets.env` exists and before breaking-release home migration without creating or mutating `secrets.env`. | `project/instrukt/spec/feature/configuration/owned-files`, `project/instrukt/spec/feature/work/state-database`, `project/instrukt/spec/feature/distribution/release-installer`, `project/instrukt/spec/feature/runner/home-backup` |
| Keeping evaluation evidence: what agents and people did, read later and reacted to by no one | Work's activity store `state/activity.db`, appended by the acting process at the CLI boundary, by session attribution at the runner's start, and by runtime-activity capture in runner maintenance. Not the event log, which is for facts others react to. | `project/instrukt/design/architecture/evaluation-evidence`, `project/instrukt/spec/domain/work` |
| Releasing a todo's worktree and branch | Work releases them; the runner schedules reclamation. | `project/instrukt/spec/feature/work/todos`, `project/instrukt/spec/feature/runner/worktree-reclamation` |
| Validating configuration and deciding whether a command may run on it | The configuration context. | `project/instrukt/spec/domain/configuration` |
| Talking with a company member | Thin protocol connectors over the runner's NATS JetStream messaging spine for inbound delivery and retry, direct connector SDK calls for outbound replies, and durable thread-to-session bindings in `state/instrukt.db`. | `project/instrukt/spec/feature/company/conversations` |
| Running stranger-facing jailed procedures, public email-wall verification, inbound shared-mailbox answering, and live activity | Ephemeral per-turn networkless Docker containers (`docker run --rm`, `label=instrukt.jail=true`, zero mounts, `--log-driver none`) running Pi directly with guest-side Provider Gateway, Command Proxy (including reserved built-in `cli: helpdesk-hand-over`, `cli: email-draft`, and `cli: email-review-verdict`), and startup/periodic crash-orphan reaper; stranger-facing conversation history, turns, audited tool steps, email-wall channels, hashed single-use verification tokens, send throttles, cross-channel UTC daily caps, hand-over state, and inbound email responder post-effect receipts and sweep cursors (swept on the runner sweep cadence via `CompanyPorts::sweep_email_responders` with enabled responders demanding the runner service) live in registered `state/helpdesk.db` (schema v4) under `state/helpdesk.lock` with tiered automatic retention pruning, `VACUUM`/WAL truncation, and `instrukt helpdesk list|reply|resume|erase|export` (`project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db`, `project/instrukt/spec/feature/company/visitor-assistance`, `project/instrukt/spec/feature/company/inbound-mail-answering`); public email-verification links land on the loopback ingress receiver at `/hooks/inbound/helpdesk/verify/<token>` and trigger opening jailed turns over `INSTRUKT_CONVERSATIONS`; deduplicated provider failure episodes stay in `state/instrukt.db` atomically with `OperatorAttentionRequested` (`operator-alert` consumer / `runner.notify`); ephemeral live turn activity streams on the bounded local-only JetStream stream `INSTRUKT_JAILED_ACTIVITY` (`instrukt.local.jailed.<conversation-id>.activity`, ADR 0004). | `project/instrukt/spec/feature/company/visitor-assistance`, `project/instrukt/spec/feature/company/inbound-mail-answering`, `project/instrukt/spec/feature/runner/procedure-isolation`, `project/instrukt/spec/feature/runner/anomaly-notification`, `project/instrukt/spec/feature/work/state-database`, `project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db` |
| Serving a company's public website chat widget, live SSE stream, and late-reply email | Company website connector (`kind: website`) serving its Shadow DOM script, browser session API, SSE stream, and SafeLinks-safe email-verification landing endpoint on a loopback port routed via `guest-public-ingress`; stranger-facing visitor sessions and transcript rows live in registered `state/helpdesk.db` (`website_chat_conversations`, `website_chat_messages`, introduced in schema v2, under `state/helpdesk.lock` with `PRAGMA secure_delete = ON` and `VACUUM`/WAL truncation on idle pruning and connector removal, per `project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db`; `instrukt helpdesk export` includes transcripts linked to a verified email, and `instrukt helpdesk erase` removes website sessions and transcripts by verified email or channel reference); after committing a transcript row, replies and verification completions append `company.website_chat.reply_posted` and `company.website_chat.visitor_verified` through the event home (`events` in `state/instrukt.db`, no nested locks, no local outbox) so the retained `website-chat-reply` local consumer pushes live frames to connected SSE streams or falls back to `mail-delivery` via the email-wall contract; one ordered consumer on `INSTRUKT_JAILED_ACTIVITY` fans out allow-listed live tool-call activity. | `project/instrukt/spec/feature/company/embedded-chat`, `project/instrukt/spec/feature/company/conversations`, `project/instrukt/spec/feature/company/mail-delivery`, `project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db` |
| Counting what instrukt spends on an outside service, and telling the operator before an allowance runs out | The outside gate's call count, fed by every caller where its call leaves, long-lived loops and one-shot commands alike. The runner keeps the count in `state/instrukt.db`, shows it in `instrukt status`, and notifies an allowance the service says is nearly spent as an anomaly. | `project/instrukt/design/architecture/outside-gate`, `project/instrukt/spec/feature/runner/anomaly-notification`, `sdlc/policy/outside-call-cost` |
| Remembering which material was already taken in, extracted or read, and what it produced | One content-identity source record per host: in a company's knowledge repository, one file per source under `sources/`, named by the 64 hexadecimal digits of the source's content identity and committed beside the knowledge it produced; in a living workspace, the source record in its envelope, written by `instrukt workspace`. Raw material is never stored by instrukt. | `general/spec/source-records`, `project/instrukt/spec/domain/company`, `project/instrukt/spec/domain/workspace` |

**Host resources at pickup.** The runner's host-resource admission is the
single home for local resource ceilings on unattended work. It joins
configuration's admitted settings, publication's checkout locations, and the
runtime's pressure grades to the runner's pickup decision. For disk headroom it
uses worktree reclamation for relief, maintenance attention for episode history
and the retained operator alert consumer for delivery. For sustained processor
or memory overload it uses the runtime's standing pressure report (falling back
to the wake's reading on one-shot ticks) and maintenance attention to wake the
standing installation inspector through its subscriptions
(`project/instrukt/spec/feature/runner/host-resource-admission`,
`project/instrukt/spec/domain/runner`).



**What a running session runs on.** A change of a role's choices is a fact,
and so is an account running out of quota or having quota again. Each is
announced as an event in the transaction that records it. The runner's input
log holds it for each session until the runtime took it, and the runner's
delivery applies it. No other schedule, queue or table takes part
(`project/instrukt/spec/feature/configuration/agent-selection`,
`project/instrukt/spec/feature/runner/session-continuity`).

**What a runtime reports as it happens.** A runtime can report facts about
its sessions or computer (such as runs ending on quota, finished ad hoc turns,
or host pressure grade changes) over a standing connection. Its adapter keeps
the connection's shapes and hands the runner the same neutral fact a read
gives. The runner's service keeps each such report on a thread of its own,
records what it says where a read's result is recorded, and keeps stream replay
positions ephemeral in memory. For quota and pressure reports, what the stream
missed is found by the reads that exist without it. For ad hoc turn endings —
which have no separate todo-execution read — the runner keeps a single
monotonic coverage floor (`wakeups.adhoc_turns_at`) in `state/instrukt.db` to
exclude pre-cutover historical turns and runs bounded catch-up and pending-turn
reconciliation across stream gaps, outages, and safety sweeps through the same
watch and a single-flight pass the service starts after a wake, off its wake
loop
(`project/instrukt/spec/feature/runtime/adapter`,
`project/instrukt/spec/feature/runner/fleet-attention`).



**Guests of a host box.** A guest that is stopped cannot report itself, and
its runner's maintenance attention stops with it. The host box's timed fleet
check is the home for noticing that, reading the operator's fleet manifest.
It keeps no store of its own beyond when each present failure was first seen,
and hands every alert to the retained operator alert consumer
(`project/instrukt/spec/feature/distribution/company-guests`,
`project/instrukt/spec/feature/runner/anomaly-notification`). What a running
guest can observe about itself stays with that guest's runner.

**Versioned external applications in a company guest.** Non-agent external
company executables run under native guest system `systemd` supervision managed
by the hosting layer (`project/instrukt/spec/feature/distribution/company-guest-applications`),
reusing `instrukt backup`, `instrukt events alert`, and `hosting/fleet-smoke.sh`
without adding a generic execution engine, OAuth broker, or satellite SQLite
store to `instrukt`.



**A todo that runs on another computer.** Its home computer keeps deciding and
recording: pickup chooses the computer, the work record holds which one it is,
and the watch, the input log and recovery work as for a session here. The
runtime alone starts, reads and messages the session there. Its adapter finds
in the recorded start which computer a session is on, so nothing above it tells
the two apart, and a computer that cannot be reached is an unknown observation,
never a session that is gone. Between the computers themselves goes only what
the runtime cannot know: whether the other takes a todo, that a todo runs there
now, who keeps a project's list, commands on that list, and vouched ad hoc
turn-ending notices routed to a project's home computer for ownership
classification and fleet-attention delivery
(`project/instrukt/spec/feature/runner/build-computers`,
`project/instrukt/spec/domain/runner`,
`project/instrukt/spec/feature/runtime/adapter`,
`project/instrukt/spec/feature/runner/fleet-attention`).

**A project's list.** One computer keeps it, and work alone decides which one,
where a command on the list enters. On every other computer the same operation
is asked of the keeper and carried out there. What an operation needs from the
asking computer, a checkout's facts or commits, travels with it: commits over
the project's own remote, under a ref instrukt clears again. Configuration,
installation and the runner read the recorded keeper to know whether a list is
this computer's to serve. No other part tells the two apart.



### No home yet

A change that needs one of these returns it to its dispatcher as an architecture gap.

- A change across several files that must happen entirely or not at all.
- Moving a todo's record, or a project, to another computer.
- Live queries and on-demand commands between interactive CLI invocations and a
  running runner (in-memory runtime status and foreground triggers without
  disk-file or SQLite IPC).

## Invariants

- One home per concern. A second table, queue, schedule or module for a
  concern in the map is a defect, also when a spec prescribes it.
- A fact reaches a standing agent from outside its own thread as an event
  (always active whenever `runner.runtime` is configured). A fact for a todo's
  orchestrator or task preparer reaches it as an event on a runner-enabled host,
  or through the runner's pickup and input log for `modules.todos`-local inputs
  (an admitted GitHub mention, an authorized task occurrence wake, or the
  runner's one recovery input), posting GitHub replies directly through the
  GitHub SDK without a local outbox, pre-effect intent table, feature-owned
  queue, or retry schedule.
- The orchestrator and its workers use the runtime. Events do not carry what
  the runtime already carries inside a todo.
- A home is used through its published contract. A feature does not write
  another home's tables.
- instrukt does not poll an outside system on a timer to check what it wrote
  there itself. For recurring reflection, what it last wrote is in its own
  record; it reads back to confirm a write it just made, to settle one whose
  outcome it does not know, or when an event or safety net reports external
  change. Bounded event-driven reconciliation on rare or one-shot transitions
  is permitted when maintaining a persistent local cache would add
  disproportionate state or recovery complexity (`sdlc/policy/outside-call-cost`,
  `sdlc/policy/code-quality`).
<!-- planned-change:github-messages-acted-on-at-once -->
- What others changed in an outside system reaches instrukt as an event
  published from a verified webhook, and the source that reads the named
  thing reads it at its next round. A sweep at the runner service's start
  and at the sweep cadence makes the sources' conditional reads and catches
  a missed event; between sweeps a round reads only what an event named,
  what its own Git observation found new and, in the service, the few
  subjects a next step is waiting for
  (`project/instrukt/spec/feature/runner/event-activation`, Awaited reads).
  Those need no event to be learned in time; an installation without an
  ingress may declare a faster sweep for everything else.
  Remote main and watched upstream refs are observed with Git on each
  round.
<!-- change:github-messages-acted-on-at-once -->
- What others changed in an outside system reaches instrukt as an event
  published from a verified webhook; the runner service wakes immediately
  (with bounded burst coalescing) to read the named subject. For a project
  connected to GitHub by a confirmed active webhook, the reacting computer
  checks GitHub's webhook delivery list on a conditional cadence to redeliver
  failed messages, and the service makes no minute awaited reads. A sweep at
  the runner service's start and at the sweep cadence makes the sources'
  conditional reads and catches a missed event; between sweeps a round reads
  only what an event named, what its own Git observation found new, the
  delivery list of a connected project on the reacting computer and, for
  projects without a confirmed webhook connection, the few subjects a next
  step is waiting for
  (`project/instrukt/spec/feature/runner/event-activation`, Awaited reads).
  An installation without an ingress may declare a faster sweep for
  everything else. Remote main and watched upstream refs are observed with
  Git on each round.
<!-- /planned-change:github-messages-acted-on-at-once -->
- Every call to an outside service is counted where it leaves, per caller,
  charged and uncharged apart (`sdlc/policy/outside-call-cost`).
- No round checks an outside system for damage to what instrukt set up
  there. Damage is met by the write that runs into it, and a check for
  it belongs at the runner service's start and on a slow schedule in
  the home for running something at a time.
- External handoffs go directly through the third-party service's SDK, CLI,
  or broker without local pre-effect intent stores (`sdlc/policy/state-storage`).
- Local SQLite storage follows the registered-stores rule
  (`project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db`):
  authoritative operational state consolidates in `state/instrukt.db` by
  default, and only registered stores backed by an ADR and an entry in this
  map (`state/history.db`, `state/activity.db`, `state/helpdesk.db`) keep a
  separate SQLite file and paired advisory lock file; no feature introduces an
  unregistered per-feature, single-table/single-row, per-writer lock-splitting,
  or pre-effect outbox database.
- Transient requests, live runner diagnostics, and CLI-to-runner command or
  status handoffs stay ephemeral (`sdlc/policy/state-storage`) and never
  introduce SQLite tables, durable receipt protocols, or disk-file IPC.
- NATS JetStream is the single messaging spine for reactive `instrukt-runner`
  features: external connectors translate protocol traffic to and from internal
  NATS events without maintaining feature-local queues, retry loops, or
  pre-effect outboxes.

## Primary flows

1. An outside system changes. The runner's source reads the change, or its
   webhook arrives and is verified, and an event is appended.
2. A command records a fact in its own store and appends the event in the
   same transaction.
3. The event platform publishes the event and its consumers accept it. The
   procedure matcher records an activation for each procedure whose
   frontmatter subscribes to that type, each enabled committed `company.yaml`
   `procedures.<key>` entry whose `subscriptions` match that type for its own
   `company:<name>` origin (or, for a scheduled company due event, exclusively
   for the delivered procedure named by committed `company.yaml`).
4. The runner starts that procedure's session, or wakes the one that exists,
   and hands it the event through the input log.
5. The agent acts. What it records is a fact again, and the flow repeats from
   step 2.


What a standing agent works under can change between two of these wakes.
Publication (`instrukt docs`) owns which knowledge is current, the input log
states its revision with every delivery, and the agent compares it with the
revision its last read returned
(`project/instrukt/spec/feature/runner/procedure-event-delivery`). A feature
adds no event, stored marker or restart of its own to refresh an agent.


## Failure modes

- **A feature bypasses a home.** Its messages are outside event retry and
  parking, its waits are outside the gate, and its state has a second writer.
  The existing-path check of `sdlc/policy/definition-of-done-lanes` judges it.
- **A concern has no home.** Features each build their own. The gap is
  returned and the home designed once.

- **Task handover loses its target.** Task timing selects an occurrence.
  Pickup uses work's retained plan writer and the runner's shared input log
  for the wake. A missing preparer requires recovery in place under
  `project/instrukt/spec/feature/runner/session-continuity`. Ordinary keyed
  rollover would give approved work to a different conversation.

### Known divergences

These deliver to a session, keep a schedule, or read an outside system for
what instrukt wrote there, outside the homes above. A change inside one
keeps its current shape and adds no state to it. A divergence that is not
listed here is reported to the dispatcher.

| Divergence | Where it is specified |
|---|---|
| Approvals and gate decisions reach the orchestrator through approval attention, with a table of its own. | `project/instrukt/spec/feature/runner/session-continuity` (Approval attention and execution observation), `project/instrukt/spec/feature/work/state-database` (`approval_attention`) |
| The input log accepts approval attention as a direct writer (`modules.todos`-local admitted GitHub mentions, authorized task occurrence wakes, and the runner's one recovery input are declared home entries in `Lanes` and `Homes`, not divergences). | `project/instrukt/spec/feature/runner/procedure-event-delivery` |
| Board setup checks and repairs the owned fields, options and views at the start of every reflection pass that writes a card. | `project/instrukt/spec/feature/work/github-record` |
| Live runner diagnostics (`state/computer-fleet.json`, `state/runner-hosts.json`, `state/runner-workers/*.json`, `state/runner-skipped-wake.json`, `state/runner-admission.json`) are written to disk files for status commands to read instead of live runner queries. | `project/instrukt/spec/domain/runner`, `project/instrukt/design/architecture/overview` |
| Active-turn working status (`state/company-turn-status/*.json`) is written to disk files by `instrukt company status` for the connector host's status loop to read instead of a live command handoff. | `project/instrukt/spec/domain/company`, `project/instrukt/design/architecture/overview` |

## See Also

- `project/instrukt/adr/0003-two-store-sqlite-ceiling`
- `project/instrukt/adr/0004-nats-single-messaging-spine-for-runner`

- `project/instrukt/adr/0007-separate-activity-store-for-evaluation-evidence`
- `project/instrukt/design/architecture/evaluation-evidence`

- `project/instrukt/adr/0009-application-level-aead-for-state-db-credentials`
- `project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db`
