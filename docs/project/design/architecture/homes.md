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

<!-- planned-change:company-procedure-subscriptions-and-authoring -->
| What travels | How it travels |
|---|---|
| Work inside a todo, between an orchestrator and its workers | The runtime. The orchestrator starts a worker, instructs it and receives its end. The worker's stamp in the work record is the evidence of what it did. |
| A fact for a standing agent, from another agent, a person's command or an outside system | An event of a type the procedure subscribed to — or a committed `company.yaml` scheduled procedure due event (`runner.company_procedure_due`) routed exclusively to its named procedure — delivered by the runner (always active whenever `runner.runtime` is configured). |
| A fact for a todo's orchestrator, from another agent, a person's command or an outside system | An event of a type the procedure subscribed to on a runner-enabled host, or the runner's pickup and input log for `modules.todos`-local inputs (an admitted GitHub mention, an authorized task occurrence wake, or the runner's one recovery input). |
| An addressed company member message for a company conversation session | Published by the thin protocol connector to the isolated local NATS JetStream conversation stream (`INSTRUKT_CONVERSATIONS`) and delivered by the runner's shared keyed-concurrency consumer (`company-conversations`), structurally separate from domain event streams so `procedure-activation` never receives conversation traffic. |
<!-- change:company-procedure-subscriptions-and-authoring -->
| What travels | How it travels |
|---|---|
| Work inside a todo, between an orchestrator and its workers | The runtime. The orchestrator starts a worker, instructs it and receives its end. The worker's stamp in the work record is the evidence of what it did. |
| A fact for a standing agent, from another agent, a person's command or an outside system | An event of a type the procedure subscribed to (via published procedure frontmatter or an enabled committed `company.yaml` `procedures.<key>.subscriptions` entry scoped to `company:<name>`) — or a committed `company.yaml` scheduled procedure due event (`runner.company_procedure_due`) routed exclusively to its named procedure — delivered by the runner (always active whenever `runner.runtime` is configured). |
| A fact for a todo's orchestrator, from another agent, a person's command or an outside system | An event of a type the procedure subscribed to on a runner-enabled host, or the runner's pickup and input log for `modules.todos`-local inputs (an admitted GitHub mention, an authorized task occurrence wake, or the runner's one recovery input). |
| An addressed company member message for a company conversation session | Published by the thin protocol connector to the isolated local NATS JetStream conversation stream (`INSTRUKT_CONVERSATIONS`) and delivered by the runner's shared keyed-concurrency consumer (`company-conversations`), structurally separate from domain event streams so `procedure-activation` never receives conversation traffic. |
<!-- /planned-change:company-procedure-subscriptions-and-authoring -->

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

### Homes

<!-- planned-change:company-procedure-subscriptions-and-authoring -->
| Concern | Home | Specified in |
|---|---|---|
| Learning a fact from an outside system | The runner's sources. A change arrives as a signed event through the ingress receiver; the runner's change-notice reader turns it into the subject it names, and the source that owns that subject reads it at its next round. A subject the runner's own Git observation finds new is read once when it is found. A sweep, at the runner service's start and at the sweep cadence, reads state that can be asked for with conditional requests and catches a missed event; an installation without an ingress declares a faster sweep. | `project/instrukt/spec/feature/runner/event-activation`, `project/instrukt/spec/feature/runner/single-ingress-webhook-termination`, `project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework`, `sdlc/policy/outside-call-cost` |
| Showing instrukt's own state on an outside system | The owning context's reflection: for recurring reflection, it writes where its own record differs from what it last wrote there (or where a source's read shows external change) and reads back only to confirm a write or settle an uncertain write; for rare or one-shot event-driven transitions, bounded live reconciliation is permitted when maintaining a persistent local cache would add disproportionate state or recovery complexity (`sdlc/policy/outside-call-cost`). | `project/instrukt/spec/feature/work/github-record` |
| Recording that something happened, for others to react to | An event of a declared type, appended to the event log in the transaction that records the fact. | `project/instrukt/spec/feature/runner/event-envelope`, `project/instrukt/spec/feature/runner/event-transport` |
| Getting an event to whoever wants it, retrying, and setting aside what keeps failing | NATS JetStream on the two messaging endpoints owns delivery: keeping a message until it is acknowledged, offering it again, dropping a repeat of its occurrence ID, counting attempts, setting aside what keeps failing in a dead-letter stream, and each reader's position. instrukt keeps the event log with each fact's publication state, published by the recording command at once and again by the runner's round until accepted, and the retained consumers' one matcher. | `project/instrukt/spec/feature/runner/event-transport`, `project/instrukt/spec/feature/runner/event-consumers` |
| Saying which procedure reacts to which event | The procedure's frontmatter, or a committed `company.yaml` `procedures.<key>` entry for scheduled company due events (`runner.company_procedure_due`, where subscribed frontmatter is excluded). | `project/instrukt/spec/feature/runner/procedure-subscription-routing`, `project/instrukt/spec/feature/configuration/company-homes` |
| Starting a session, and replacing one that is gone | The runner's keyed start and rollover. | `project/instrukt/spec/feature/runner/session-continuity` |
| Handing an event to a session | The runner's input log. | `project/instrukt/spec/feature/runner/procedure-event-delivery` |
| Starting a todo's orchestrator and bringing it back | The runner's pickup, read from the work record each round; an admitted GitHub mention on an active, unheld todo waiting at a human approval gate wakes or rolls over its bound orchestrator through the same keyed pickup path and hands the mention over through the runner's input log. | `project/instrukt/spec/feature/runner/work-dispatch`, `project/instrukt/spec/feature/runner/procedure-event-delivery` |
| Noticing an orchestrator that stopped moving | The runner's watch: one recovery input, then `runner.attention.execution_stalled` to the coordinator. | `project/instrukt/spec/feature/runner/session-continuity`, `project/instrukt/spec/feature/runner/fleet-attention` |
| Running something at a time | The minute wake-up and task timing. | `project/instrukt/spec/feature/runner/task-timing` |
| Waiting, backing off or cooling down inside a long-lived loop | The outside gate. | `project/instrukt/design/architecture/outside-gate` |
| Keeping durable state | Three-store SQLite ceiling: `state/instrukt.db` for all authoritative local operational state (logical ownership per context using short WAL transactions), optional `state/history.db` for searchable history indexing, and `state/activity.db` for evaluation evidence; no new per-feature SQLite stores. | `sdlc/policy/state-storage`, `project/instrukt/design/architecture/overview` |
| Protecting machine-local secrets and encrypting credentials kept in `state/instrukt.db` at rest | Configuration's owner-only `<selected INSTRUKT_HOME>/secrets.env` holds every configured and state secret that is included in encrypted home backups (including `${NAME}` references, `INSTRUKT_NATS_SEED`, and `INSTRUKT_STATE_KEY`, never in SQLite or a company home); work's state-database credential cipher encrypts credential columns in `state/instrukt.db` before writes and decrypts after reads. Non-exportable, host-bound macOS code-signing credentials (`signing/unlock-secret` and `signing/authority-backup.passphrase`, paired with `signing/code-signing.keychain-db` and `signing/authority-backup.p12`) live separately in `0700` `<live INSTRUKT_HOME>/signing/` because `secrets.env` is exported by `instrukt backup` and restored across computers (violating `sdlc/procedure/macos-stable-code-signing`) and `install.sh` signs binaries before a home or `secrets.env` exists and before breaking-release home migration without creating or mutating `secrets.env`. | `project/instrukt/spec/feature/configuration/owned-files`, `project/instrukt/spec/feature/work/state-database`, `project/instrukt/spec/feature/distribution/release-installer`, `project/instrukt/spec/feature/runner/home-backup` |
<!-- change:company-procedure-subscriptions-and-authoring -->
| Concern | Home | Specified in |
|---|---|---|
| Learning a fact from an outside system | The runner's sources. A change arrives as a signed event through the ingress receiver; the runner's change-notice reader turns it into the subject it names, and the source that owns that subject reads it at its next round. A subject the runner's own Git observation finds new is read once when it is found. A sweep, at the runner service's start and at the sweep cadence, reads state that can be asked for with conditional requests and catches a missed event; an installation without an ingress declares a faster sweep. | `project/instrukt/spec/feature/runner/event-activation`, `project/instrukt/spec/feature/runner/single-ingress-webhook-termination`, `project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework`, `sdlc/policy/outside-call-cost` |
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
| Keeping durable state | Three-store SQLite ceiling: `state/instrukt.db` for all authoritative local operational state (logical ownership per context using short WAL transactions), optional `state/history.db` for searchable history indexing, and `state/activity.db` for evaluation evidence; no new per-feature SQLite stores. | `sdlc/policy/state-storage`, `project/instrukt/design/architecture/overview` |
| Protecting machine-local secrets and encrypting credentials kept in `state/instrukt.db` at rest | Configuration's owner-only `<selected INSTRUKT_HOME>/secrets.env` holds every configured and state secret that is included in encrypted home backups (including `${NAME}` references, `INSTRUKT_NATS_SEED`, and `INSTRUKT_STATE_KEY`, never in SQLite or a company home); work's state-database credential cipher encrypts credential columns in `state/instrukt.db` before writes and decrypts after reads. Non-exportable, host-bound macOS code-signing credentials (`signing/unlock-secret` and `signing/authority-backup.passphrase`, paired with `signing/code-signing.keychain-db` and `signing/authority-backup.p12`) live separately in `0700` `<live INSTRUKT_HOME>/signing/` because `secrets.env` is exported by `instrukt backup` and restored across computers (violating `sdlc/procedure/macos-stable-code-signing`) and `install.sh` signs binaries before a home or `secrets.env` exists and before breaking-release home migration without creating or mutating `secrets.env`. | `project/instrukt/spec/feature/configuration/owned-files`, `project/instrukt/spec/feature/work/state-database`, `project/instrukt/spec/feature/distribution/release-installer`, `project/instrukt/spec/feature/runner/home-backup` |
<!-- /planned-change:company-procedure-subscriptions-and-authoring -->
| Keeping evaluation evidence: what agents and people did, read later and reacted to by no one | Work's activity store `state/activity.db`, appended by the acting process at the CLI boundary, by session attribution at the runner's start, and by runtime-activity capture in runner maintenance. Not the event log, which is for facts others react to. | `project/instrukt/design/architecture/evaluation-evidence`, `project/instrukt/spec/domain/work` |
| Releasing a todo's worktree and branch | Work releases them; the runner schedules reclamation. | `project/instrukt/spec/feature/work/todos`, `project/instrukt/spec/feature/runner/worktree-reclamation` |
| Validating configuration and deciding whether a command may run on it | The configuration context. | `project/instrukt/spec/domain/configuration` |
| Talking with a company member | Thin protocol connectors over the runner's NATS JetStream messaging spine for inbound delivery and retry, direct connector SDK calls for outbound replies, and durable thread-to-session bindings in `state/instrukt.db`. | `project/instrukt/spec/feature/company/conversations` |
| Counting what instrukt spends on an outside service, and telling the operator before an allowance runs out | The outside gate's call count, fed by every caller where its call leaves, long-lived loops and one-shot commands alike. The runner keeps the count in `state/instrukt.db`, shows it in `instrukt status`, and notifies an allowance the service says is nearly spent as an anomaly. | `project/instrukt/design/architecture/outside-gate`, `project/instrukt/spec/feature/runner/anomaly-notification`, `sdlc/policy/outside-call-cost` |
| Remembering which material was already taken in, extracted or read, and what it produced | One content-identity source record per host: in a company's knowledge repository, one file per source under `sources/`, named by the 64 hexadecimal digits of the source's content identity and committed beside the knowledge it produced; in a living workspace, the source record in its envelope, written by `instrukt workspace`. Raw material is never stored by instrukt. | `general/spec/source-records`, `project/instrukt/spec/domain/company`, `project/instrukt/spec/domain/workspace` |

**Host resources at pickup.** The runner's host-resource admission is the
single home for local resource ceilings on unattended work. It joins
configuration's admitted settings and publication's checkout locations to
the runner's pickup decision. It uses worktree reclamation for relief,
maintenance attention for episode history and the retained operator alert
consumer for delivery
(`project/instrukt/spec/feature/runner/host-resource-admission`,
`project/instrukt/spec/domain/runner`).

### No home yet

A change that needs one of these returns it to its dispatcher as an architecture gap.

- A change across several files that must happen entirely or not at all.
- Moving a todo's work, or a project, to another computer.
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
- What others changed in an outside system reaches instrukt as a signed
  event through the ingress receiver, and the source that reads the named
  thing reads it at its next round. A sweep at the runner service's start
  and at the sweep cadence makes the sources' conditional reads and catches
  a missed event; between sweeps a round reads only what an event named or
  what its own Git observation found new. An installation without an
  ingress declares a faster sweep and learns changes from the sweep alone.
  Remote main and watched upstream refs are observed with Git on each
  round.
- Every call to an outside service is counted where it leaves, per caller,
  charged and uncharged apart (`sdlc/policy/outside-call-cost`).
- No round checks an outside system for damage to what instrukt set up
  there. Damage is met by the write that runs into it, and a check for
  it belongs at the runner service's start and on a slow schedule in
  the home for running something at a time.
- External handoffs go directly through the third-party service's SDK, CLI,
  or broker without local pre-effect intent stores (`sdlc/policy/state-storage`).
- Local SQLite storage stays within the three-store ceiling (`state/instrukt.db`
  for authoritative operational state, optional `state/history.db` for
  searchable history indexing, and `state/activity.db` for evaluation
  evidence); no feature introduces a dedicated SQLite database or lock file
  per concern.
- Transient requests, live runner diagnostics, and CLI-to-runner command or
  status handoffs stay ephemeral (`sdlc/policy/state-storage`) and never
  introduce SQLite tables, durable receipt protocols, or disk-file IPC.
- NATS JetStream is the single messaging spine for reactive `instrukt-runner`
  features: external connectors translate protocol traffic to and from internal
  NATS events without maintaining feature-local queues, retry loops, or
  pre-effect outboxes.

## Primary flows

<!-- planned-change:company-procedure-subscriptions-and-authoring -->
1. An outside system changes. The runner's source reads the change, or the
   ingress receiver accepts the signed webhook, and an event of a declared
   type is appended.
2. A command records a fact in its own store and appends the event in the
   same transaction.
3. The event platform publishes the event and its consumers accept it. The
   procedure matcher records an activation for each procedure whose
   frontmatter subscribes to that type (or, for a scheduled company due event,
   exclusively for the delivered procedure named by committed `company.yaml`).
4. The runner starts that procedure's session, or wakes the one that exists,
   and hands it the event through the input log.
5. The agent acts. What it records is a fact again, and the flow repeats from
   step 2.
<!-- change:company-procedure-subscriptions-and-authoring -->
1. An outside system changes. The runner's source reads the change, or the
   ingress receiver accepts the signed webhook, and an event of a declared
   type is appended.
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
<!-- /planned-change:company-procedure-subscriptions-and-authoring -->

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
