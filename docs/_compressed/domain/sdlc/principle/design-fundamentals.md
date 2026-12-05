---
source_sha256: 267dbd278c08be9a16bfa91543c6d90354dadcb77f42427e0c4bbf4611edbe48
model: gpt-6.2-astra
---
- SRP (Single Responsibility Principle) = one reason to change per module, function or class; "and" joining responsibilities signals excess. Extract concerns; orchestrator composes. Trivial log + return may stay together -- reasons to change determine boundaries.
- DIP (Dependency Inversion Principle) = high-level core defines protocol/shape; low-level adapters implement; neither depends on other's internals. Never import adapter into core or branch on `if adapter == "s3"`. KISS vs DIP: invert at architectural boundaries (core/adapter, core/transport); monolith need not invert every internal seam.
- DRY (Don't Repeat Yourself) = one authoritative representation per piece of knowledge; extract business rule to single owner, reference from consumers -- scattered copies diverge.
- NEVER duplicate knowledge for performance; fix owner's composition/costly dependency. DRY vs decoupling: identical syntax with independent domain reasons to change may remain duplicated -- wrong shared abstraction couples domains.
- KISS (Keep It Simple, Stupid) = start with simplest solution meeting requirement; indirection only when direct path fails or real requirement demands it (e.g. `if/else` suffices for two cases). Essential complexity inheres in problem; accidental complexity comes from solution.
- YAGNI (You Aren't Gonna Need It) = build current requirement in simple extensible form. No second consumer today -> no abstraction; known upcoming requirement within scope may justify forward design, speculation beyond scope never does.
- MUST loosely couple through narrow explicit stable interfaces, hiding implementation; pass dependencies as parameters or inject at construction -- internal changes stay local.
- afferent coupling = count of incoming module dependencies; high -> difficult safe change. Efferent coupling = count of outgoing module dependencies; high -> fragility.
- MUST group related behaviors by single domain concern (e.g. `session_lifecycle`); avoid technical-category drawers (`utils`, `helpers`, `common`) -- cohesion keeps related changes together.
- PREFER composition ("has-a") over inheritance ("is-a"); combine simple independent pieces via focused single-concern mixins, protocols, delegation -- implicit base contracts break subclasses.
- MUST observe Law of Demeter: talk to immediate collaborators, ask data owner (`order.shipping_postcode()` | `shipping.postcode_for(order)`); avoid behavioral reach-through (`order.customer.address.postcode`). Stable well-typed data navigation (`config.database.url`) acceptable.
- MUST encapsulate private state and validate transitions internally behind intent-expressing methods (`session.activate()` vs `session.status = "active"`). Hide state, expose diagnostics through logging, status methods and health checks.
- MUST fail fast on violated contract: assert entry preconditions, validate user input, API responses and adapter outputs; raise typed exception with diagnostic context, never silently default required `None` or proceed on corrupted/partial state. Trust typed contracted internals. Fail operation loudly, recover at service level for uptime.
- PREFER immutable values/records; return new values. Keep mutable state with single explicit lifecycle owner; local mutation acceptable for performance-critical hot paths or accumulation -- shared mutation introduces invisible coupling and races.
- arbiter when principles conflict = `sdlc/principle/module-depth`.
