---
eval: true
description: 'Architecture, typing, contracts, state management, error handling. Generic quality standards for all code.'
visibility: internal
---

# Code Quality — Policy

## Rules

- Honor repository configuration and established conventions.
- Read `sdlc/policy/code-quality-practices` before designing, writing or
  reviewing code, including ad hoc changes.
- Read `sdlc/policy/testing` before deciding coverage or planning, changing
  or reviewing tests. Apply the project's testing ruling and use synthetic
  fixtures to check observable behavior at the smallest real boundary that
  exposes the failure.
- Read the core and testing policies of each language whose code the task
  touches before writing it (`sdlc/policy/<language>/core` and
  `sdlc/policy/<language>/testing`, where the language has them). Read
  `sdlc/principle/design-fundamentals` before an architectural or structural
  decision, and `sdlc/policy/ci-pipeline-conventions` before adding or
  changing a pipeline.
- Shape delivery approaches through the preparation design focuses in
  `sdlc/policy/preparation-artifact-quality` before selecting their mechanisms.
- Encode invariants explicitly and validate at boundaries.
- Preserve contract fidelity across all call chains.
- Keep responsibilities narrow and interfaces explicit.
- Place every domain rule in its single bounded-context owner and access it only
  through that owner's published contract.
- Fail fast on contract violations with clear diagnostics.
- Keep state ownership explicit and observable.
- Prefer simple, readable implementations over cleverness.
- Require tests or explicit justification for untested changes.
- Avoid hidden side effects; document mutation and I/O explicitly.
- Use types to express intent; narrow types at boundaries.

## Rationale

- Clear contracts reduce regressions and ease refactors.
- A language's own policy and the named design principles hold the rules a
  change is judged by; reading them first keeps the work from being planned
  against a remembered version of them.
- Explicit invariants make failures diagnosable and safe to recover.
- Consistent patterns allow cross-team tooling and automation.

## Scope

- Applies to all production code, scripts, and automation that can impact users or data.

## Enforcement

- Automated checks (lint, typecheck, tests) must pass before merge.
- Code review must verify contract clarity, error handling, and test coverage.
- Code review must reject behavior implemented in the wrong bounded context,
  duplicated owner policy in a consumer, and direct access around an owner's
  contract.

## Exceptions

- Emergency fixes may bypass normal breadth with explicit incident notes and follow-up tasks.
