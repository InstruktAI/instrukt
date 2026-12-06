---
source_sha256: 94ccfb6405ee54a0166993bacd4559745e72f2e7b837a4c40feef2c4d4a29ca0
model: gpt-6.2-sol
---
- depth = small stable interface hiding meaningful cohesive complexity; measured by caller knowledge, NEVER implementation size.
- MUST settle ownership, cohesion, invariant boundaries first (`sdlc/principle/architectural-defaults`, `sdlc/principle/domain-driven-design`); then depth arbitrates granularity/exposure within them -- deep god module still a god module.
- MUST govern inside by functional design (small pure transformations, explicit data flow, composition), interface by deep-module design (one cohesive operation; callers never sequence incidental implementation steps) -- wiring failure surface and caller context.
- MUST provide testable shape via public contract with real | controlled effect collaborators; internal patching needed = shallow module | misplaced effects; test admission separately evidence-gated.
- PREFER one-sentence cohesive contract naming supported operations, invariants, failure semantics; decomposition private; "and" = split signal, paragraph = god-module signal, neither proof; ownership, invariants, reason to change decide.
- MUST let depth arbitrate conflicting fundamentals: SRP counts reasons to change, not functions; split making callers know more loses; KISS measured at call site not diff; DRY knowledge once inside owning module; YAGNI depth for present complexity, NEVER imagined callers.
- MUST invert only nondeterministic/side-effectful resource boundaries (storage, clock, transport, filesystem, randomness, environment); one composition root acquires concrete capabilities, modules receive narrow capabilities, construct internals privately.
- NEVER use dependency container, service locator, internal patch seam or interaction-recording mocks; MAY use controlled clocks, temporary/in-memory stores, independently conformant adapters.
- seam = interface location where behavior can change without editing there; placement decision distinct from implementation.
- leverage = capability per unit of interface learned; locality = concentration of change, bugs, knowledge, verification.
- MUST reserve "boundary" for bounded contexts, never seams.
- MUST keep everything outside public contract private; NEVER expose for test convenience, reuse state-model term for second concept, or name beyond construct's authority; domain name only for owned domain decision, mechanism name otherwise.
- pass-through = interface as large as implementation; unchanged public forwarding = inventory fact, stable capability | mergeable seam; signal for judgment NEVER automatic deletion.
- reuse = evidence not goal; one-caller helper not defect, many private functions healthy; judge caller knowledge not count.
- MUST apply depth to new work, structural ratchet on delivery's own change path (`sdlc/policy/definition-of-done` section 2), and deliberate deepening via `sdlc/procedure/deepening-discovery` module by module through normal lifecycle; no mandated rewrite.
