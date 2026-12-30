---
eval: true
description: 'Architecture, typing, contracts, state management, error handling. Generic quality standards for all code.'
visibility: internal
---

# Code Quality — Policy

## Rules

### Engineering judgment hierarchy

When valid engineering concerns pull against each other, weigh them in this
order — higher tiers outrank lower ones:

1. **Authorized outcomes and genuine invariants.** Human-authorized outcomes
   (without treating unverified mechanism hints in intent as directives or
   granting exemptions from standing principles —
   `general/policy/conflict-resolution`), trust and security boundaries, data
   integrity, public-surface privacy, bounded-context ownership, external
   compatibility, and required lifecycle guarantees.
2. **Architectural economy.** Extend the existing operation and its owner;
   minimize new durable state, coordination protocols, cross-context contracts,
   and failure modes. Prefer the smallest complete change justified by the
   outcome.
3. **Proportionate operational cost and resilience.** Optimize against measured
   workload, credible failure modes, and actual harm (`sdlc/concept/defect-evidence`).
   Never add a persistent cache, parallel state machine, or cross-context
   contract merely to save a rare external request or close a speculative tail
   race; a proven quota-exhaustion path or loss of an authorized decision sits
   in tier 1.
4. **Local craft preferences.** Style, decomposition preferences, and optional
   polish apply where they improve the system without adding complexity or
   blocking delivery for aesthetic reasons.

### Core standards

- Honor repository configuration and established conventions.
- Where Blueprint is enabled, follow `sdlc/procedure/blast-radius-discovery`
  before a nontrivial change to existing code or concluding that a file or
  symbol has no dependents.
- Consult specialist policies on demand when the changed surface triggers them:
  `sdlc/policy/code-quality-practices` for implementation craft,
  `sdlc/policy/testing` when planning, changing, or reviewing tests (using
  synthetic fixtures at the smallest real boundary exposing the failure under
  the project's testing ruling), language policies (`sdlc/policy/<language>/core`
  and `sdlc/policy/<language>/testing`) for each language touched,
  `sdlc/principle/design-fundamentals` and `sdlc/principle/module-depth` on
  structural decisions, and `sdlc/policy/ci-pipeline-conventions` when adding
  or changing a pipeline.
- Encode invariants explicitly and validate at boundaries.
- Preserve contract fidelity across all call chains.
- Place every domain rule in its single bounded-context owner and access it only
  through that owner's published contract.
- Fail fast on contract violations with clear diagnostics.
- Keep state ownership explicit and observable; avoid hidden side effects.
- Prefer simple, readable implementations over cleverness, and use types to
  express intent and narrow boundaries.
- Test behavioral changes or explicitly justify untested changes.

## Rationale

- Unranked rules push agents toward defensive over-engineering whenever a minor
  operational or craft rule collides with architectural simplicity; an explicit
  precedence lets judgment protect real invariants without building fortresses.
- Loading specialist policies on demand for the surfaces actually touched gives
  accurate grounding without crowding out codebase context.
- Clear contracts and single-owner boundaries prevent brownfield erosion across
  parallel deliveries.
- Explicit invariants make failures diagnosable and safe to recover.

## Scope

- Applies to all production code, scripts, and automation that can impact users or data.

## Enforcement

- Automated checks (lint, typecheck, tests) must pass before merge.
- Independent review verifies authorized outcomes, architectural economy,
  contract clarity, error handling, and real-boundary test evidence, rejecting
  wrong-context behavior, duplicated owner policy, unjustified new mechanisms,
  and direct access around an owner's contract.

## Exceptions

- Emergency fixes may bypass normal breadth with explicit incident notes and follow-up tasks.
