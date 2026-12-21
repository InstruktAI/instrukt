---
source_sha256: 836244da25dbbfae01b9264acb1862c10a4eddc3076ce9e1e49a87fd7e4ced8d
model: gemini-4-neon
---
- home = the one place in instrukt that owns a concern; where something is delivered, retried, queued, scheduled or stored is decided once, in the architecture, and a feature inherits the answer.
- MUST use the concern's home in every feature -- a table or schedule of one feature's own serves that feature only: the next feature cannot reuse it and the next reader has to learn it.
- MUST let a fact reach an orchestrator or a standing agent as an event, through the runner; inside a todo, orchestrator and workers work through the runtime.
- shared homes keep parts decoupled: one replaced, or an outside system connected, without touching the others; measure = connecting a new outside system costs a source declaration and a procedure.
- MUST read `project/instrukt/design/architecture/homes` and use the home it names before deciding how a fact reaches a session, how a failure is retried, where something waits, when something runs, or where state is kept.
- MUST return a concern that `project/instrukt/design/architecture/homes` marks as having no home to the dispatcher as an architecture gap, with what the change needs -- the home is designed there, once.
- NEVER bring a table, queue, schedule or module of the feature's own for a concern that has a home -- a second mechanism is the coupling this principle removes.
- MUST return a spec that prescribes such a mechanism: it is the defect.
- MUST keep a change inside a known divergence the map lists in its current shape, adding no state to it; MUST report an unlisted divergence to the dispatcher.
- local SQLite storage follows the registered-stores rule (`sdlc/policy/state-storage`, `project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db`): authoritative operational state consolidates in `state/instrukt.db` by default; NEVER introduce single-table/single-row satellite DBs, per-writer lock-splitting DBs, unregistered per-feature DBs, or local pre-effect outboxes for third-party SDK/CLI/broker writes; a distinct workload with no shared transaction with `state/instrukt.db` earns its own registered SQLite store (and paired lock file) only via an ADR and a `project/instrukt/design/architecture/homes` entry proving an incompatible retention/erasure lifecycle, independent write/lock isolation, or blast-radius boundary (currently `state/history.db`, `state/activity.db`, `state/helpdesk.db`).
- NATS JetStream = single messaging spine for reactive runner features; external connectors = thin protocol adapters translating external traffic to/from internal NATS events, NEVER feature-local queues or retry loops.
- fast vs shared: a feature's own mechanism builds quicker than extending a home; the cost arrives with the next feature.
- uniform vs native: inside a todo the runtime already carries the work between an orchestrator and its workers; events do not replace it.
