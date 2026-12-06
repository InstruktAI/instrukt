---
source_sha256: 2228619b97415236d594914ff357733da58124966499e0768121a0e964e76972
model: gpt-6.2-sol
---
- goal = hunt structural principle violations in code, preparation artifacts, pending contracts beyond surface review.
- preconditions = target diff/worktree changed files | preparation artifacts/pending contracts available; reviewer loaded `sdlc/principle/design-fundamentals` anti-pattern vocabulary.
- MUST inspect each applicable category; report location (file:line or artifact section), severity, violated principle, recommended remediation.
## 1. Fallback & Silent Degradation
- MUST highest priority; unjustified fallback Critical even named upstream (`general/policy/conflict-resolution`).
- MUST detect return-default on failure (`return []`, `return None`, `return {}`, `return first_match`) where valid data expected and failure more correct; lookup failure silently returning different lookup's result; broad catches (`except Exception`, `except BaseException`, bare `except:`, `catch (Error)`, `catch (*)`); log-and-continue without surfacing failure; required `None`/missing input silently substituted instead of raising.
- MAY fallback only justified by "The user experience literally dies without this fallback"; MUST code comment at site | design during preparation explain specific UX failure prevented; convenience, robustness-theater, "just in case" insufficient.
- MUST judge substitute path on primary failure/bad input not alias ("Hardening", "graceful degradation", "defensive default", "safety net", "best-effort recovery", "tolerant parsing"); renamed fallback same severity.
## 2. Fail Fast
- MUST flag Important: defensive checks deep in trusted paths (validate boundary, trust within), silently passing preconditions instead of asserting, making invalid input work instead of rejecting.
## 3. Dependency Inversion (DIP)
- MUST flag core importing adapters, core adapter-type branching (`if adapter == "<adapter-kind>"`), high-level depending on low-level details; Critical architectural boundaries, Important elsewhere.
## 3a. Domain Ownership
- MUST flag Critical: domain rule in caller/adapter/scheduler/runner/shared utility/persistence host/current file instead of owning context (meaning/reason to change); consumer restates/specializes/validates/defaults/recovers/mutates another context's policy; correct layer wrong context; cross-cutting coordinator/design/shared module sole home of participating invariant; dependency bypassing owner's published command/query/event/type.
- NEVER mitigate wrong ownership by existing placement or adjacent pattern consistency -- may repeat defect.
## 4. Coupling & Law of Demeter
- MUST detect multi-dot internals (`a.b.c.d`), god object (many modules import mutable singleton), module breaks on unrelated change; deep chains Important, god objects Critical.
## 5. Single Responsibility (SRP)
- MUST flag Important: function unrelated responsibilities (description needs "and"), class responsibility sprawl, module mixes domain concerns (business logic/transport).
## 6. YAGNI / KISS
- MUST flag Important only premature abstraction (base class/interface/utility used once), single-consumer configurability, accidental complexity (generic factory/dispatch vs direct call/simple conditional); drop if no cited principle.
## 7. Encapsulation
- MUST flag Important: external direct read/write internal/private state, anemic data bags with external logic, unvalidated mutation (`session.status = "active"` instead of `session.activate()`).
## 8. Immutability
- MUST detect input mutation, shared mutable state across callers/coroutines, mutable records across modules; shared mutation Important; drop local mutation not violating immutability-preference policy.
## 9. Intelligence in wrong layer
- MUST flag Critical code classifying/scoring/judging/evaluating/auto-editing content semantics (`general/principle/intelligence-boundaries`); defining test: unnecessary if agent briefing right -> policy wrong layer.
- MUST detect vocabulary tables for categorization (`_ACK_*`, `_KEYWORDS`, `_HINTS`, `_PHRASES`), free-text regex semantic decisions, word-count importance/actionability thresholds, natural language predicates `is_meaningful`, `should_emit`, `is_actionable`, `is_ack`, `classify_*`.
- MUST detect rubric auto-fixers (regex header grading/insertion), header/format grading ("documents with `## Goal` and `## Acceptance` score higher"), test/replay/score of document/prompt/skill by code or staged agents.
- MUST detect tool/ledger policing coordination (`general/principle/trust-and-guardrails`, `general/principle/intelligence-boundaries`): hardcoded agent roles gate steps, live turn/transcript inspection decides coordination, choreography prose in CLI response/help, fabricated logical provenance (mechanical writer = human originating conversation).
- MUST detect product feature specs (`docs/project/spec/feature/*`) encoding agent coordination/role handoffs instead of software state/observable tool behavior.
## 10. Enforcement in wrong layer
- MUST flag invariant policed via lint/guardrail/regex/meta-test when type/schema makes illegal state unrepresentable; move to strongest expressible layer (`sdlc/policy/definition-of-done-lanes` test coverage enforcement order), not scanner.
- MUST detect closed/finite vocabulary permissive aliases + scattered constants then literal-forbidding lint instead of mandated closed type; assertion/source scan/custom lint rechecking required parameter/nominal/closed type property; generic tooling/lint hardcoding domain allowed values/canonical module path instead of domain type.
- defining test = if type makes illegal state impossible to write, lint/guard/test unnecessary; severity Important, Critical when scanner substitutes language-policy-mandated type.
## 11. Identity gate or guess
- MUST flag Important mechanism refusing/holding/degrading on absent identity/session or guessing/substituting unresolved identity; record identity never gates mechanism (`general/concept/lineage-vs-authorship`).
## 12. Ungrounded external protocol/infrastructure
- MUST per `sdlc/policy/substrate-anchoring`, `general/principle/grounding`, `general/policy/adr-discipline` adopt maintained SDK/library for external protocols, API clients, auth/OAuth, retry/backoff, general machinery (parsing, encoding, scheduling, schema generation, migrations, storage formats) unless grounded ADR proves concrete gap; lockfile dependency first.
- MUST approved intent explicitly name serving provider side as new infrastructure; external data/markup grammar/format use conforming implementation | declared project-owned subset refusing all outside inputs | grounded ADR; subset NEVER exempts protocol/API/auth/OAuth/retry client ADR grounding.
- MUST detect hand-rolled introduction/extension beside established SDK/library/lockfile dependency without outward assessment and grounded ADR; parser/formatter absent conforming implementation, declared/enforced strict subset or grounded ADR; wrapping/extending existing hand-rolled protocol or local runtime choice (sync-only I/O) as excuse to skip maintained SDK.
- severity = Critical in plan review incl. `change`/`bug` skipping `architecture`, build/commit review; preexisting code no precedent shield.
## Outputs and recovery
- MUST output issue list per category with severity, location, principle, remediation; unjustified fallback always Critical in review findings.
- MUST prioritize oversized scope by blast radius: fallback/silent degradation -> DIP -> rest.
- MUST ambiguous possibly justified pattern flag Important with request for explicit justification.
