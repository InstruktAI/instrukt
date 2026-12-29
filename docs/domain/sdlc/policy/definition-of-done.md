---
eval: true
description: 'Baseline quality gates defining when work is truly complete. Functionality, quality, testing, security, documentation.'
visibility: internal
---

# Definition Of Done — Policy

## Rules

Work is not done when code is written. Work is done when it meets all quality gates and is ready for production.

Before considering ANY work complete, verify ALL criteria are met:

### 1. Functionality

- [ ] All requirements implemented
- [ ] Code works as specified
- [ ] Edge cases handled: every reachable condition (`sdlc/concept/defect-evidence`)
- [ ] Error paths handled and reviewed
- [ ] No debug/temp code remains
- [ ] Bug fixes stop at the verified cause: smallest change that removes the root cause, no "while I'm here" hardening beyond it; unrelated findings surfaced during investigation are reported separately (`sdlc/policy/todo-creation-discipline`)

### 2. Code Quality

- [ ] Follows project patterns and conventions
- [ ] Types explicit and complete
- [ ] No new abstractions beyond requirements
- [ ] Functions are pure where appropriate
- [ ] Dependencies passed explicitly
- [ ] No code duplication
- [ ] No unjustified fallback paths (each fallback has a code comment explaining why UX requires it)
- [ ] Contract violations fail fast
- [ ] Structural ratchet honored (below)

**Structural ratchet.** Every todo assesses structural debt in the modules and
seams its change path directly exercises. It performs a preparatory deepening
by default when the improvement is behavior-preserving, owner-local,
contract-preserving, coherent as one reviewable commit, and fits the todo's
cost cap. Otherwise it records a deepening candidate with the reason for
deferral. No delivery may introduce or worsen a principle violation.

### 3. Testing

- [ ] Pre-commit hooks pass
- [ ] Browser-based frontend or web UI changes pass live browser verification (`sdlc/policy/live-verification` — or an applicable build/CI browser smoke check on `HOTFIX_DEFERRED` or ad-hoc commits)

Apply the scenario-binding and test-quality checks below by default unless the
project explicitly opts out of test authorship under `sdlc/policy/testing`.
Existing tests in a project that keeps a frozen corpus still run under that
project's ruling.

- [ ] All tests pass
- [ ] Every in-scope added or changed scenario has one complete acceptance binding; no binding is stale
- [ ] Removed scenarios' tests are deleted; no orphan bindings remain
- [ ] No spec-bound assertion was weakened or deleted
- [ ] Bug fixes bind a regression scenario reproducing the defect at a real boundary
- [ ] No duplicate or orphan bindings for in-scope specs (reviewer-checked; `instrukt specs coverage` may be run on demand to surface them)
- [ ] Tests are deterministic (no flaky tests)
- [ ] Test names are descriptive behavioral specifications
- [ ] Tests verify behavior, not implementation
- [ ] Tests do not assert logger calls/log levels, config/model/native shapes, calls to private helpers, constructor/DI wiring, or mock-call echoes as primary evidence

### 4. Linting & Type Checking

- [ ] No lint violations
- [ ] No type errors
- [ ] No unused imports
- [ ] No unused variables
- [ ] All imports at module top level
- [ ] Type annotations complete

### 5. Security

- [ ] No secrets committed
- [ ] No sensitive data in logs
- [ ] Input validation at boundaries
- [ ] No injection vulnerabilities
- [ ] Authorization checks present
- [ ] Error messages don't leak info
- [ ] Changed boundaries preserve the intended audience and legitimate
      operation under `sdlc/policy/security-awareness`. Evidence covers the
      security checks the delivery relies on (`sdlc/policy/ci-pipeline-conventions`).
- [ ] A new program that reaches the network, or a new destination of an existing
      one, is in the committed outbound rules (`sdlc/procedure/network-access-rules`)

### 6. Documentation

- [ ] Comments accurate (not stale)
- [ ] Complex logic explained
- [ ] API contracts documented
- [ ] Breaking changes noted
- [ ] No commented-out code
- [ ] README and docs updated to reflect current behavior
- [ ] User-facing interface documentation updated for new/changed commands
- [ ] If new configuration surface introduced, relevant documentation and tooling updated
- [ ] Affected doc snippets (spec/principle/policy/concept/ADR) updated to reflect changed behavior, or a no-doc-impact justification recorded

### 7. Commit Hygiene

- [ ] Change is atomic and complete
- [ ] Commit message follows format
- [ ] Attribution footer present

### 8. Observability

- [ ] Logging at key boundaries
- [ ] Appropriate log levels used
- [ ] Context included in log messages
- [ ] Error paths logged

### After Build

- [ ] Implementation delivers all authorized outcomes (treating any optional plan's task decomposition and placement as a revisable technical hypothesis under `sdlc/policy/preparation-artifact-quality`)
- [ ] Pending contract updates and scenario bindings completed in `<slug>/work`
- [ ] Code committed
- [ ] No TODOs or FIXMEs without tickets

### After Review

- [ ] All static review findings addressed
- [ ] Verdict is APPROVE
- [ ] No critical issues remain
- [ ] For browser-based frontend or web UI changes carrying no downstream live verification pass (ad-hoc commits or `HOTFIX_DEFERRED` hotfixes), behavior is independently verified via CI or review smoke, or a verification gap is recorded as a finding

### After Live Verification

- [ ] Live behavioral verification disposition recorded for the exact committed candidate HEAD on lifecycle todos (`sdlc/policy/live-verification`, `sdlc/procedure/lifecycle/work/verify`)
- [ ] Applicable tests pass at the integration gate (CI or documented local suite)

### Before Finalize

- [ ] Changes merged/delivered
- [ ] State updated
- [ ] Delivery recorded in the work record
- [ ] Clean working directory

Work is NOT done if ANY of these are true:

- ❌ "Tests failing but I'll fix them later"
- ❌ "Lint errors but they're minor"
- ❌ "Works on my machine"
- ❌ "I'll add tests in a follow-up"
- ❌ "An unhandled reachable condition (`sdlc/concept/defect-evidence`), left for later"
- ❌ "Hardcoded for now, will parameterize later"
- ❌ "Bypassed hooks to commit faster"
- ❌ "Commented out broken code"

## Rationale

- A consistent DoD prevents “almost done” work from leaking into production.
- Explicit gates reduce regressions and hidden operational costs.

## Scope

- Applies to all features, bug fixes, and doc changes merged to main.

## Enforcement

- Static reviewers confirm the remaining DoD evidence before approval (with independent browser verification when no downstream live verification pass runs); independent live verification (`sdlc/policy/live-verification`) proves real-surface behavior before finalization; CI (`sdlc/procedure/lifecycle/integrate`) executes test suites.
- Work items are not marked delivered until DoD is satisfied.

## Exceptions

- Emergency hotfixes may defer non-critical DoD items with explicit follow-up tickets.

## See Also

- [sdlc/policy/definition-of-done-lanes](definition-of-done-lanes.md) — the review-time enforcement of these gates. Each review lane is a DoD gate (or the requirement contract) checked at review; the catalog is referenced by the build reviewer, the commit reviewer, and the planner.
