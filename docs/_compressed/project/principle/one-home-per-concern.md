---
source_sha256: 5398916b5398387a5612aeb4e4642a96c3c07d798bf9aa9239438f2785e8b1c0
model: claude-opus-5-5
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
- fast vs shared: a feature's own mechanism builds quicker than extending a home; the cost arrives with the next feature.
- uniform vs native: inside a todo the runtime already carries the work between an orchestrator and its workers; events do not replace it.
