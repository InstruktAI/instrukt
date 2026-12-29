---
source_sha256: cd0cba1f7078694f0f58994928f151ffe78abac8d06b0869e297bada400c7b02
model: claude-opus-5-6
---
- MUST verify ALL gates before calling ANY work complete; done = production-ready, not merely code written.

## Functionality
- MUST implement all requirements, work as specified, handle every reachable condition (`sdlc/concept/defect-evidence`), handle and review error paths, remove debug/temp code.
- MUST stop bug fix at verified cause, smallest root-cause removal, no unrelated hardening; report unrelated findings separately (`sdlc/policy/todo-creation-discipline`).

## Code quality
- MUST follow project conventions, explicit complete types, no unnecessary abstractions, pure functions where appropriate, explicit dependencies, no duplication, fail fast on contract violations.
- MUST justify each fallback with code comment explaining UX need.
- MUST assess structural debt in every todo's directly exercised modules/seams; default preparatory deepening if behavior-preserving, owner-local, contract-preserving, coherent as one reviewable commit and within cost cap; otherwise record candidate and deferral reason; NEVER introduce or worsen principle violation.

## Testing
- MUST pass pre-commit hooks; browser frontend/web UI changes pass live browser verification (`sdlc/policy/live-verification`) | applicable build/CI browser smoke for `HOTFIX_DEFERRED` or ad-hoc commits.
- MUST apply following test checks unless explicit project opt-out per `sdlc/policy/testing`; frozen corpus still runs under project's ruling.
- MUST pass all tests, one complete acceptance binding per in-scope added/changed scenario, no stale bindings; delete retired scenario tests, no orphan or duplicate bindings (reviewer checked; MAY run `instrukt specs coverage` on demand).
- NEVER weaken/delete spec-bound assertions; bug fix binds regression scenario reproducing defect at real boundary.
- MUST use deterministic tests, descriptive behavioral names, behavior rather than implementation; NEVER primary assertions of logger calls/levels, config/model/native shapes, private-helper calls, constructor/DI wiring or mock-call echoes.

## Lint and types
- MUST have no lint/type errors or unused imports/variables, imports at module top level, complete type annotations.

## Security
- MUST keep secrets out of commits, sensitive data out of logs, validate inputs at boundaries, no injection vulnerabilities, authorization checks present, no info leakage in errors.
- MUST preserve intended audience and legitimate operation at changed boundaries (`sdlc/policy/security-awareness`); evidence covers delivery's relied-on security checks (`sdlc/policy/ci-pipeline-conventions`).
- MUST put new program reaching the network | new destination of existing one in committed outbound rules (`sdlc/procedure/network-access-rules`).

## Documentation
- MUST keep comments accurate, explain complex logic, document API contracts, note breaking changes, remove commented-out code, update README/docs to current behavior, update user-facing interface docs for changed/new commands, update relevant docs/tooling for new config surface, update affected spec/principle/policy/concept/ADR snippets or record no-doc-impact justification.

## Commit hygiene
- MUST atomic complete change, proper message format, attribution footer.

## Observability
- MUST log key boundaries and error paths with appropriate levels and context.

## After build
- MUST deliver all authorized outcomes (treating any optional plan's task decomposition and placement as a revisable technical hypothesis under `sdlc/policy/preparation-artifact-quality`), complete pending contract updates and scenario bindings in `<slug>/work`, commit code; no TODOs/FIXMEs without tickets.

## After review
- MUST address all static findings, verdict APPROVE, no critical issues; browser frontend/web UI without downstream live verification (ad-hoc or `HOTFIX_DEFERRED`) independently verified via CI/review smoke or verification gap recorded as finding.

## After live verification
- MUST record live behavioral verification disposition for exact committed candidate HEAD on lifecycle todos (`sdlc/policy/live-verification`, `sdlc/procedure/lifecycle/work/verify`); applicable tests pass integration gate (CI or documented local suite).

## Before finalize
- MUST merge/deliver, update state, record delivery in work record, clean working directory.
- NEVER call done with failing tests, lint errors, local-only success, deferred tests, unhandled reachable conditions, provisional hardcoding, bypassed hooks or commented-out broken code.
- scope = all features, bug fixes, doc changes merged to main.
- enforcement = static reviewers confirm remaining evidence before approval (independent browser verification absent downstream pass); independent live verification proves real-surface behavior before finalize; CI (`sdlc/procedure/lifecycle/integrate`) runs suites; no delivered marking before DoD satisfied.
- MAY defer non-critical DoD items for emergency hotfixes with explicit follow-up tickets.
