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
| A fact for an orchestrator or a standing agent, from another agent, a person's command or an outside system | An event of a type the procedure subscribed to, delivered by the runner. |

### Homes

<!-- planned-change:revert-external-effect-intent-home -->
| Concern | Home | Specified in |
|---|---|---|
| Learning a fact from an outside system | The runner's sources. State that can be asked for is read each round with conditional requests. A signed webhook arrives through the ingress receiver. | `project/instrukt/spec/feature/runner/event-activation`, `project/instrukt/spec/feature/runner/single-ingress-webhook-termination`, `project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework` |
| Showing instrukt's own state on an outside system | The owning context's reflection, decided from its own record: it writes where the record differs from what it last wrote there, or where a source's read shows that someone else changed it. It reads back only to confirm a write it just made or to settle one whose outcome it does not know. | `project/instrukt/spec/feature/work/github-record` |
| Recording that something happened, for others to react to | An event of a declared type, appended to the event log in the transaction that records the fact. | `project/instrukt/spec/feature/runner/event-envelope`, `project/instrukt/spec/feature/runner/event-transport` |
| Getting an event to whoever wants it, retrying, and setting aside what keeps failing | NATS JetStream on the two messaging endpoints owns delivery: keeping a message until it is acknowledged, offering it again, dropping a repeat of its occurrence ID, counting attempts, setting aside what keeps failing in a dead-letter stream, and each reader's position. instrukt keeps the event log with each fact's publication state, published by the recording command at once and again by the runner's round until accepted, and the retained consumers' one matcher. | `project/instrukt/spec/feature/runner/event-transport`, `project/instrukt/spec/feature/runner/event-consumers` |
| Saying which procedure reacts to which event | The procedure's frontmatter. | `project/instrukt/spec/feature/runner/procedure-subscription-routing` |
| Starting a session, and replacing one that is gone | The runner's keyed start and rollover. | `project/instrukt/spec/feature/runner/session-continuity` |
| Handing an event to a session | The runner's input log. | `project/instrukt/spec/feature/runner/procedure-event-delivery` |
| Starting a todo's orchestrator and bringing it back | The runner's pickup, read from the work record each round. | `project/instrukt/spec/feature/runner/work-dispatch` |
| Noticing an orchestrator that stopped moving | The runner's watch: one recovery input, then `runner.attention.execution_stalled` to the coordinator. | `project/instrukt/spec/feature/runner/session-continuity`, `project/instrukt/spec/feature/runner/fleet-attention` |
| Running something at a time | The minute wake-up and task timing. | `project/instrukt/spec/feature/runner/task-timing` |
| Waiting, backing off or cooling down inside a long-lived loop | The outside gate. | `project/instrukt/design/architecture/outside-gate` |
| Keeping durable state | One owning context per store. The stores are listed in the overview, under "The home" and "Review gate". | `sdlc/policy/state-storage`, `project/instrukt/design/architecture/overview` |
| Releasing a todo's worktree and branch | Work releases them; the runner schedules reclamation. | `project/instrukt/spec/feature/work/todos`, `project/instrukt/spec/feature/runner/worktree-reclamation` |
| Validating configuration and deciding whether a command may run on it | The configuration context. | `project/instrukt/spec/domain/configuration` |
| Talking with a company member | Company conversations: connector intake, the relay and the explicit reply outbox. | `project/instrukt/spec/feature/company/conversations` |
| A durable record of intent before an external effect other than starting a session | The runner's external-effect intent store (`state/effect-intents.db` under `state/effect-intents.lock`): deterministic pre-effect intent with reconciliation metadata, explicit direct or reconciled settlement, and active deduplication receipts kept separate from retired history. | `project/instrukt/spec/feature/runner/external-effect-intent` |
<!-- change:revert-external-effect-intent-home -->
| Concern | Home | Specified in |
|---|---|---|
| Learning a fact from an outside system | The runner's sources. State that can be asked for is read each round with conditional requests. A signed webhook arrives through the ingress receiver. | `project/instrukt/spec/feature/runner/event-activation`, `project/instrukt/spec/feature/runner/single-ingress-webhook-termination`, `project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework` |
| Showing instrukt's own state on an outside system | The owning context's reflection, decided from its own record: it writes where the record differs from what it last wrote there, or where a source's read shows that someone else changed it. It reads back only to confirm a write it just made or to settle one whose outcome it does not know. | `project/instrukt/spec/feature/work/github-record` |
| Recording that something happened, for others to react to | An event of a declared type, appended to the event log in the transaction that records the fact. | `project/instrukt/spec/feature/runner/event-envelope`, `project/instrukt/spec/feature/runner/event-transport` |
| Getting an event to whoever wants it, retrying, and setting aside what keeps failing | NATS JetStream on the two messaging endpoints owns delivery: keeping a message until it is acknowledged, offering it again, dropping a repeat of its occurrence ID, counting attempts, setting aside what keeps failing in a dead-letter stream, and each reader's position. instrukt keeps the event log with each fact's publication state, published by the recording command at once and again by the runner's round until accepted, and the retained consumers' one matcher. | `project/instrukt/spec/feature/runner/event-transport`, `project/instrukt/spec/feature/runner/event-consumers` |
| Saying which procedure reacts to which event | The procedure's frontmatter. | `project/instrukt/spec/feature/runner/procedure-subscription-routing` |
| Starting a session, and replacing one that is gone | The runner's keyed start and rollover. | `project/instrukt/spec/feature/runner/session-continuity` |
| Handing an event to a session | The runner's input log. | `project/instrukt/spec/feature/runner/procedure-event-delivery` |
| Starting a todo's orchestrator and bringing it back | The runner's pickup, read from the work record each round. | `project/instrukt/spec/feature/runner/work-dispatch` |
| Noticing an orchestrator that stopped moving | The runner's watch: one recovery input, then `runner.attention.execution_stalled` to the coordinator. | `project/instrukt/spec/feature/runner/session-continuity`, `project/instrukt/spec/feature/runner/fleet-attention` |
| Running something at a time | The minute wake-up and task timing. | `project/instrukt/spec/feature/runner/task-timing` |
| Waiting, backing off or cooling down inside a long-lived loop | The outside gate. | `project/instrukt/design/architecture/outside-gate` |
| Keeping durable state | One owning context per store. The stores are listed in the overview, under "The home" and "Review gate". | `sdlc/policy/state-storage`, `project/instrukt/design/architecture/overview` |
| Releasing a todo's worktree and branch | Work releases them; the runner schedules reclamation. | `project/instrukt/spec/feature/work/todos`, `project/instrukt/spec/feature/runner/worktree-reclamation` |
| Validating configuration and deciding whether a command may run on it | The configuration context. | `project/instrukt/spec/domain/configuration` |
| Talking with a company member | Company conversations: connector intake, the relay and the explicit reply outbox. | `project/instrukt/spec/feature/company/conversations` |
<!-- /planned-change:revert-external-effect-intent-home -->

### No home yet

A change that needs one of these returns it to its dispatcher as an architecture gap.

- A change across several files that must happen entirely or not at all.
- Moving a todo's work, or a project, to another computer.

## Invariants

- One home per concern. A second table, queue, schedule or module for a
  concern in the map is a defect, also when a spec prescribes it.
- A fact reaches an orchestrator or a standing agent from outside its own
  thread as an event. The runner's one recovery input is the only other
  entry.
- The orchestrator and its workers use the runtime. Events do not carry what
  the runtime already carries inside a todo.
- A home is used through its published contract. A feature does not write
  another home's tables.
- instrukt does not read an outside system to check what it wrote there
  itself. What it last wrote is in its own record; it reads back only to
  confirm a write it just made or to settle one whose outcome it does
  not know. It writes again when the record differs from what it last
  wrote, or when a source's own read shows that someone else changed it.
- The round's cadence and its sources' conditional reads are how
  instrukt learns what others changed. Where a webhook names a thing a
  source reads, it may bring that read forward; it never replaces the
  read, and no source is rebuilt onto webhooks.
- No round checks an outside system for damage to what instrukt set up
  there. Damage is met by the write that runs into it, and a check for
  it belongs at the runner service's start and on a slow schedule in
  the home for running something at a time.
<!-- planned:revert-external-effect-intent-home -->
- External handoffs go directly through the third-party service's SDK, CLI,
  or broker without local pre-effect intent stores (`sdlc/policy/state-storage`).
<!-- /planned:revert-external-effect-intent-home -->

## Primary flows

1. An outside system changes. The runner's source reads the change, or the
   ingress receiver accepts the signed webhook, and an event of a declared
   type is appended.
2. A command records a fact in its own store and appends the event in the
   same transaction.
3. The event platform publishes the event and its consumers accept it. The
   procedure matcher records an activation for each procedure whose
   frontmatter subscribes to that type.
4. The runner starts that procedure's session, or wakes the one that exists,
   and hands it the event through the input log.
5. The agent acts. What it records is a fact again, and the flow repeats from
   step 2.

## Failure modes

- **A feature bypasses a home.** Its messages are outside event retry and
  parking, its waits are outside the gate, and its state has a second writer.
  The existing-path check of `sdlc/policy/definition-of-done-lanes` judges it.
- **A concern has no home.** Features each build their own. The gap is
  returned and the home designed once.

### Known divergences

These deliver to a session, keep a schedule, or read an outside system for
what instrukt wrote there, outside the homes above. A change inside one
keeps its current shape and adds no state to it. A divergence that is not
listed here is reported to the dispatcher.

| Divergence | Where it is specified |
|---|---|
| Approvals and gate decisions reach the orchestrator through approval attention, with a table of its own. | `project/instrukt/spec/feature/runner/session-continuity` (Approval attention and execution observation), `project/instrukt/spec/feature/work/state-database` (`approval_attention`) |
| A requested review's verdict reaches the asking session through verdict notices. | `project/instrukt/spec/feature/runner/requested-review` |
| A requested review wakes its reviewer through keyed wake. | `project/instrukt/spec/feature/runner/session-continuity` (Keyed wake) |
| Author asks for a held candidate keep an attempt table of their own. | `project/instrukt/spec/feature/runner/pull-request-review` |
| The input log accepts these as direct writers. | `project/instrukt/spec/feature/runner/procedure-event-delivery` |
| A member's message reaches the company agent through company's own queue and retry schedule. | `project/instrukt/spec/feature/company/conversations` |
| A pull request's review request is re-emitted on a schedule of its own. | `project/instrukt/spec/feature/runner/pull-request-review` |
| A computer that holds no review evidence for an eligible head reads the reviewer bot's own publications for that commit from GitHub each round, with unconditional requests. | `project/instrukt/spec/feature/work/github-apps` (Verdict publication) |
| Board setup checks and repairs the owned fields, options and views at the start of every reflection pass that writes a card. | `project/instrukt/spec/feature/work/github-record` |
