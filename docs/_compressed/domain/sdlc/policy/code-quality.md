---
source_sha256: 5926b714dc2aadd267d9735e8bd3b5c1a133469785ffff206058983658268498
model: gemini-4-neon
---
## Engineering judgment hierarchy

- MUST weigh competing engineering concerns in strict tier order (higher outranks lower) -- prevents defensive over-engineering against simplicity:
  1. Authorized outcomes & genuine invariants = human intent, trust/security boundaries, data integrity, public-surface privacy, bounded-context ownership, external compatibility, required lifecycle guarantees.
  2. Architectural economy = extend existing operation/owner, minimize new durable state/protocols/cross-context contracts/failure modes; PREFER smallest complete change justified by outcome.
  3. Proportionate operational cost & resilience = optimize against measured workload, credible failures and actual harm (`sdlc/concept/defect-evidence`); NEVER add persistent cache, parallel state machine or cross-context contract merely to save a rare external call or speculative tail race (proven quota exhaustion | loss of authorized decision = tier 1).
  4. Local craft preferences = style, decomposition preferences and optional polish where they improve code without adding complexity or blocking delivery for aesthetics.

## Core standards

- MUST honor repo config and established conventions; consult specialist policies on demand when changed surface triggers them: `sdlc/policy/code-quality-practices`, `sdlc/policy/testing` (synthetic fixtures at smallest real boundary under project ruling), `sdlc/policy/<language>/core`, `sdlc/policy/<language>/testing`, `sdlc/principle/design-fundamentals`, `sdlc/principle/module-depth`, `sdlc/policy/ci-pipeline-conventions`.
- MUST encode invariants explicitly, validate at boundaries, preserve contract fidelity across call chains, fail fast with clear diagnostics.
- MUST place every domain rule in its single bounded-context owner and access only via its published contract.
- MUST keep state ownership explicit and observable without hidden side effects.
- PREFER simple readable implementations over cleverness; MUST use types to express intent and narrow boundaries.
- MUST test behavioral changes or explicitly justify untested changes; automated lint, typecheck and tests pass before merge.
- scope = all production code, scripts and automation impacting users or data.
- MUST independent review verify authorized outcomes, architectural economy, contract clarity, error handling and real-boundary test evidence, rejecting wrong-context behavior, duplicated owner policy, unjustified new mechanisms and direct contract bypasses.
- MAY bypass normal breadth for emergency fixes with explicit incident notes and follow-up tasks.
