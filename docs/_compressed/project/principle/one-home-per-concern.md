---
source_sha256: e9f5812a7f934b0f0618f6b1e2d0c618ce9cd82aefe15b2b1915b388588b75dc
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
- local SQLite storage is capped at three databases: `state/instrukt.db` (authoritative operational state), optional `state/history.db` (searchable history indexing), and `state/activity.db` (evaluation evidence); NEVER introduce a new per-feature/per-concern SQLite database or build a local pre-effect outbox for third-party SDK/CLI/broker writes (`sdlc/policy/state-storage`).
- NATS JetStream = single messaging spine for reactive runner features; external connectors = thin protocol adapters translating external traffic to/from internal NATS events, NEVER feature-local queues or retry loops.
- fast vs shared: a feature's own mechanism builds quicker than extending a home; the cost arrives with the next feature.
- uniform vs native: inside a todo the runtime already carries the work between an orchestrator and its workers; events do not replace it.
