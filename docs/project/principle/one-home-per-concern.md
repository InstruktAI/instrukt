---
description: Every concern in instrukt has one home; a feature uses it, and a concern without a home goes back as an architecture gap.
---

# One Home Per Concern — Principle

## Principle

Every concern in instrukt has one home, and a feature uses that home. A fact
reaches an orchestrator or a standing agent as an event, through the runner.
Inside a todo, the orchestrator and its workers work through the runtime.
Where something is delivered, retried, queued, scheduled or stored is decided
once, in the architecture, and a feature inherits the answer.

## Rationale

A table that queues one feature's messages, or a schedule that retries one
feature's failures, serves that feature only: the next feature cannot reuse
it and the next reader has to learn it. Parts that share homes stay
decoupled, so one can be replaced, or an outside system connected, without
touching the others. The measure is what connecting a new outside system
costs: a source declaration and a procedure.

## Implications

- Before you decide how a fact reaches a session, how a failure is retried,
  where something waits, when something runs, or where state is kept, read
  `project/instrukt/design/architecture/homes` and use the home it names.
- A concern that map marks as having no home is an architecture gap. Return
  it to whoever dispatched you, with what the change needs. The home is
  designed there, once.
- A feature brings no table, queue, schedule or module of its own for a
  concern that has a home, because a second mechanism is the coupling this
  principle removes. A spec that prescribes one is the defect: return it.
- The map lists the known divergences. A change inside one keeps its current
  shape and adds no state to it. Report a divergence that is not listed to
  whoever dispatched you.
<!-- planned-change:helpdesk-store-and-ephemeral-jail -->
- Local SQLite storage is capped at three databases: `state/instrukt.db` for
  authoritative operational state, optional `state/history.db` for searchable
  history indexing, and `state/activity.db` for evaluation evidence. Never
  introduce a new per-feature or per-concern SQLite database, and never build
  a local pre-effect outbox for third-party SDK, CLI, or broker writes
  (`sdlc/policy/state-storage`).
<!-- change:helpdesk-store-and-ephemeral-jail -->
- Local SQLite storage follows the registered-stores rule
  (`sdlc/policy/state-storage`,
  `project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db`):
  authoritative operational state consolidates in `state/instrukt.db` by
  default; never introduce single-table or single-row satellite databases,
  per-writer lock-splitting databases, unregistered per-feature databases, or
  local pre-effect outboxes for third-party SDK, CLI, or broker writes. A
  distinct workload with no shared transaction with `state/instrukt.db` earns
  its own registered SQLite store (and paired lock file) only via an ADR and a
  `project/instrukt/design/architecture/homes` registration entry proving an
  incompatible retention/erasure lifecycle, independent write/lock isolation,
  or blast-radius boundary (currently `state/history.db`, `state/activity.db`,
  and `state/helpdesk.db`).
<!-- /planned-change:helpdesk-store-and-ephemeral-jail -->
- NATS JetStream is the single messaging spine for reactive runner features:
  external connectors are thin protocol adapters translating external traffic
  to and from internal NATS events, never feature-local queues or retry loops.

## Tensions

- **Fast against shared.** A mechanism of the feature's own is quicker to
  build than extending a home. The cost arrives with the next feature.
- **Uniform against native.** Inside a todo the runtime already carries the
  work between an orchestrator and its workers. Events do not replace it.

## See Also

- `project/instrukt/adr/0003-two-store-sqlite-ceiling`
- `project/instrukt/adr/0004-nats-single-messaging-spine-for-runner`
- `project/instrukt/adr/0007-separate-activity-store-for-evaluation-evidence`
<!-- planned:helpdesk-store-and-ephemeral-jail -->
- `project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db`
<!-- /planned:helpdesk-store-and-ephemeral-jail -->
