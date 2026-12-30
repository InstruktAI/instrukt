---
source_sha256: 985b2b467b1df22bef8b6d5ee33a2067e5c3f752f3cfdae6a2482d8035abab17
model: gpt-6.3-astra
---
## Engineering judgment hierarchy

- MUST weigh competing engineering concerns in strict tier order (higher outranks lower) -- prevents defensive over-engineering against simplicity:
  1. Authorized outcomes & genuine invariants = human-authorized outcomes (without treating unverified mechanism hints in intent as directives or granting exemptions from standing principles, `general/policy/conflict-resolution`), trust/security boundaries, data integrity, public-surface privacy, bounded-context ownership, external compatibility, required lifecycle guarantees.
  2. Architectural economy = extend existing operation/owner, minimize new durable state, coordination protocols, cross-context contracts and failure modes; PREFER smallest complete change justified by outcome.
  3. Proportionate operational cost & resilience = optimize against measured workload, credible failures and actual harm (`sdlc/concept/defect-evidence`); NEVER add persistent cache, parallel state machine or cross-context contract merely to save a rare external call or speculative tail race (proven quota exhaustion | loss of authorized decision = tier 1).
  4. Local craft preferences = style, decomposition preferences and optional polish where they improve the system without adding complexity or blocking delivery for aesthetics.

## Core standards

- MUST honor repo config and established conventions.
- MUST where Blueprint is enabled follow `sdlc/procedure/blast-radius-discovery` before a nontrivial change to existing code | concluding a file or symbol has no dependents.
- MUST consult specialist policies on demand when changed surface triggers them: `sdlc/policy/code-quality-practices` for implementation craft; `sdlc/policy/testing` when planning, changing or reviewing tests (using synthetic fixtures at smallest real boundary exposing failure under project testing ruling); `sdlc/policy/<language>/core` and `sdlc/policy/<language>/testing` for each language touched; `sdlc/principle/design-fundamentals` and `sdlc/principle/module-depth` on structural decisions; `sdlc/policy/ci-pipeline-conventions` when adding or changing a pipeline.
- MUST encode invariants explicitly, validate at boundaries, preserve contract fidelity across call chains, fail fast on contract violations with clear diagnostics.
- MUST place every domain rule in its single bounded-context owner and access only via its published contract.
- MUST keep state ownership explicit and observable; avoid hidden side effects.
- PREFER simple readable implementations over cleverness; MUST use types to express intent and narrow boundaries.
- MUST test behavioral changes or explicitly justify untested changes; automated lint, typecheck and tests pass before merge.
- scope = all production code, scripts and automation that can impact users or data.
- MUST independent review verify authorized outcomes, architectural economy, contract clarity, error handling and real-boundary test evidence, rejecting wrong-context behavior, duplicated owner policy, unjustified new mechanisms and direct contract bypasses.
- MAY bypass normal breadth for emergency fixes with explicit incident notes and follow-up tasks.
