---
source_sha256: 938a58829961de073547c82b065c75b5c236909972899f503ebe0bfc2beb0186
model: gpt-6.2-sol
---
- MUST align system shape, code, docs, conversation and team boundaries to business domain in domain-expert terms, not technology.
- MUST assign exactly one bounded-context owner per decision, behavior, invariant, state model, vocabulary term; technical hosts (adapter, handler, daemon worker, shared service, workflow) carry/coordinate, NEVER define meaning.
- bounded context = isolated semantic boundary with one model/vocabulary; same term may differ across contexts.
- ubiquitous language = negotiated shared vocabulary of domain experts/developers across identifiers, docs, tests, conversation.
- aggregate = cluster with root, invariant and transactional boundary.
- domain event = immutable domain fact in ubiquitous language, explicit cross-context boundary, consumer-needed data and audit trail.
- context map = dependencies, event relationships, partnerships/translation boundaries.
- anti-corruption layer = translation between models; downstream NEVER imports upstream model directly.
- MUST identify contexts, negotiate language, map relationships upfront; each context owns model, storage, vocabulary, events end-to-end; local feature/technology changes remain local, cross-context communication through events not direct calls; agents load local vocabulary, aggregates, events.
## 1. Ownership
- deployment shape != semantic ownership; service may realize one context, monolith several; owner controls state/decisions and publishes interaction contracts.
- PREFER service/module boundaries aligned to contexts; legacy mismatch -> authoritative map/domain specs + explicit implementation seams, NEVER co-location as shared ownership.
## 2. Domain spec
- MUST each context publish canonical domain spec (`sdlc/spec/domain-spec`) before implementation: language, aggregates/invariants, emitted/consumed events, JTBD | Gherkin use cases, context map position; evolve as source of truth.
- MUST code, tests, architecture docs reference spec; wrong spec -> fix first; code drift = code defect.
## 3. Language
- MUST glossary define vocabulary; code identifiers, functions, tables, events, snippet titles, conversation use same terms; synonyms -> choose one and migrate; overloaded term -> name hidden distinction.
## 4. Aggregates
- MUST explicit root, contained entities/value objects, root-enforced invariant; all state changes through root; one transaction one aggregate, no shared transactional state even within service; eventual cross-aggregate consistency via domain events.
## 5. Events
- MUST names use past-tense verbs in context language, domain meaning not technical detail (`workflow.finalized`, not `database_row_inserted`); payloads consumer-needed data not upstream internal state.
- MUST new events through taxonomy registry (`architectural-defaults` rule 4); ad-hoc bypass = defect.
## 6. Map
- MUST project's services map document explicit partnership, customer/supplier, conformist, anti-corruption layer, shared kernel; per-context specs reference upstream/downstream; update map when relationship changes.
- map = ownership/dependency contract not inventory; cross-context work changes each participant within owner; coordinator owns sequence, no participating rules.
## 7. Translation
- MUST ACL translate when consuming different/older models; MAY vN+1 temporarily wrap legacy vN modules, even if legacy authoritative for data.
## 8. Migration
- MUST rewrite satisfy surviving domain spec; parity against spec not old code line-by-line; implementation may change freely, domain cannot.
## Tensions
- MUST scale design depth not ownership: one-context change need not revisit map; tiny change may follow patterns only after matching owning contract; large change/new context -> full DDD pass.
- MUST rename inherited code to language when touching region; PREFER no standalone mass renames unless active confusion.
- MUST genuinely shared infrastructure (logging, time, IDs, serialization) in shared crates/modules without domain language, not contexts/services.
- MUST split UI submit spanning aggregates into commands per aggregate with UI orchestration, NEVER widen aggregate for form convenience.
- MUST event payloads support both integration and audit: consumer can act, reader understands what occurred.
- MUST name contexts/high-level events early, refine aggregates/language during implementation; spec/code evolve together -- avoid complete upfront design paralysis and code-emergent accidental complexity.
- MUST cross-context outcome compose published owner-local rules; breadth/coordination NEVER creates shared policy owner.
