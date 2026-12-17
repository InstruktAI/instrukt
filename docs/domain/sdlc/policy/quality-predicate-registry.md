---
eval: true
description: Atomic quality rejection predicates shared by planning, building, and review, with stable evidence IDs and explicit enforcement placement.
visibility: internal
---

# Quality Predicate Registry — Policy

## Rules

### One instrument across phases

This registry is phase-neutral. Each predicate has one stable ID and one
meaning. The phases consume the same predicate differently:

- The planner names how every triggered predicate is satisfied. Untriggered
  predicates are marked `N/A` with a reason in the plan's lane coverage.
- The plan reviewer independently verdicts every predicate. Planner evidence
  is an input, never proof.
- The builder self-verifies every predicate before build completion and records
  concrete evidence by ID under `Build Gates (Builder)` in `quality-checklist`.
- The build reviewer independently re-proves every predicate and records the
  result by ID in the tests lane of `review-findings`. Builder evidence is an
  input, never proof.
- The commit reviewer independently applies every predicate triggered by the
  reviewed diff. There is no planner or builder evidence to trust.

Silence is not coverage. Every predicate receives evidence or a reasoned
`N/A`. A phase does not copy or reinterpret the predicate text.

### Test-quality predicates

| ID      | Reject when                                                                                                                                                                                                                                                                                                                                               | Applies when                                                     | Required evidence                                                                                                                                                         | Strongest enforcement                                    |
| ------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------- |
| `TQ-01` | An acceptance test lacks its valid `<spec_id>` + `UC-<id>` binding, or an internal check borrows one. Unbound checks must be wiring smoke, internal decisions or interactions admitted by language and project, the required `TQ-11` migration fixture, or an explicit project exception. A declaration that is its own spec supplies no test target. Bug regression tests bind the approved regression scenario and are not an unbound exception. | Any test added or changed.                                       | Binding ID, or the named sanctioned exception and why it applies.                                                                                                         | Native binding lint, then review.                        |
| `TQ-02` | A functional test enters through an internal symbol rather than the behavior's real caller surface, or fakes an in-process collaborator so the real chain never runs, or production code carries a test-only hook that stages behavior for it.                                                                                                                                                                                     | Any functional test.                                             | Named real entry surface and every faked process or network boundary.                                                                                                     | Review judgment.                                         |
| `TQ-03` | The claimed failure survives the test, or a smaller feasible boundary catches the same failure and the wider setup protects no distinct outcome.                                                                                                                                                                                                                                                                                  | Every behavioral and smoke test.                                 | One concrete production mutation that turns the test red, its owner and the real boundary needed to expose it. For smoke, this may be a missing route, registration, subscription, or end-to-end connection.                   | Review judgment.                                         |
| `TQ-04` | The assertion pins a hardcoded default, fallback, constructor default, config literal, or model/native shape rather than the behavior that value drives.                                                                                                                                                                                                  | A test observes configuration, defaults, or native shape.        | Named downstream behavioral branch, or deletion of the non-behavioral test. Importing a production constant may prove the resolution mechanism without pinning its value. | Review judgment.                                         |
| `TQ-05` | The test re-tests a dependency's declared behavior instead of the application's adapter contract or a relied-upon external semantic.                                                                                                                                                                                                                      | A test exercises third-party code or an external service.        | Named application contract or relied-upon external semantic, plus the application failure the test catches.                                                               | Review judgment.                                         |
| `TQ-06` | Primary evidence is a logger, metric, trace, invocation of a private helper, constructor/DI capture, mock-call echo, passthrough, primitive side effect, or wiring detail.                                                                                                                                                                                                | Any assertion.                                                   | The observable application behavior asserted instead. A smoke test may assert concrete registration or route wiring, but `TQ-03` still applies.                           | Review judgment.                                         |
| `TQ-07` | String content is asserted by literal, substring, prefix, suffix, or pattern.                                                                                                                                                                                                                                                                             | Any string-content assertion.                                    | Snapshot, narrow non-empty boundary guard, or imported production constant where behavior turns on identity.                                                              | Snapshot tooling, then review.                           |
| `TQ-08` | A runtime test scans production source or file text to enforce a static structural rule.                                                                                                                                                                                                                                                                  | A test uses AST/source/file scanning as its assertion substrate. | The type, native linter, or justified custom lint that owns the invariant.                                                                                                | Type system or native lint; never a runtime test.        |
| `TQ-09` | Pass or fail depends on real-clock timing, guessed sleeps, or a race between shortened production intervals, or a controlled clock drives a lock or I/O wait.                                                                                                                                                                                                                                              | Any time-dependent test.                                         | Observable synchronization condition with bounded failure, or a controlled clock/timer advance.                                                                           | Deterministic clock/synchronization design, then review. |
| `TQ-10` | A discretionary internal decision or interaction test lacks language and project eligibility; or any governed test violates the language testing policy's placement boundary (such as running subprocess, store, or socket I/O inside a fast colocated unit-test module) or wears a functional label while violating `TQ-02`. | Any test governed by a language testing policy. | Applicable route under `sdlc/policy/testing` (behavior-coverage routing) and placement under the language testing policy: the existing scenario's one test, an admitted internal test at its permitted boundary, or human-originated new intent. Absence of a bindable scenario alone establishes no contract defect. | Language-specific lint where mechanical, then review. |
| `TQ-11` | Owned persisted data changes shape without a forward migration and an old-shape golden fixture that loads through the new model.                                                                                                                                                                                                                          | An owned persisted or serialized field set changes.              | Migration path and golden fixture proving old input becomes the current shape.                                                                                            | Migration tooling, then review.                          |
| `TQ-12` | A snapshot changes without its diff being read, matched to intent, anomaly-checked, and reported.                                                                                                                                                                                                                                                         | Any snapshot delta.                                              | Report line naming what changed and why it is intended.                                                                                                                   | Snapshot tooling, then review.                           |
| `TQ-13` | A scenario binding is duplicate, orphaned, stale, removed, or weakened, or one test bundles sibling cases or a fault matrix.                                                                                                                                                                                                                                                                                   | The scenario inventory or bound tests change.                    | Binding-coverage output plus the scenario-to-test delta.                                                                                                                  | Native binding lint, then review.                        |
| `TQ-14` | A test, fixture, or check overrides broad ambient variables (`HOME`, XDG base directories, `TMPDIR`) to isolate; a hook-invoked test-runner or disposable-repository check boundary leaves Git's repository-local variables (`GIT_DIR`, `GIT_INDEX_FILE`, `GIT_COMMON_DIR`, etc.) unstripped (without disturbing checks that intentionally inspect the host commit index); or a test or test fixture spawns an ad-hoc raw VCS subprocess bypassing the project's isolated VCS helper or shared test-repository fixture (`sdlc/policy/testing`, narrow-location and VCS-hook isolation). | Any test, test fixture, or check script touching filesystem locations, environment variables, or disposable VCS subprocesses. | Named narrow location variable, isolated VCS helper or shared fixture, or dynamic hook-boundary scrub of Git's current repository-local variable set proving host repositories and live homes cannot be mutated. | Isolated check launcher / shared fixture, then review. |

### Enforcement placement

Move a predicate to the strongest layer that can express it: type first, native
lint second, justified custom lint third, agent judgment last. Semantic
questions such as real-boundary honesty, mutation killing, and whether a test
re-tests a dependency remain review judgments; do not build scanners that grade
them.

## Rationale

Agents compress dense prose and omit predicates that never enter their active
context. Stable IDs make omission visible, direct required reads make the
instrument available, and phase symmetry makes quality the builder's duty
rather than only the reviewer's cleanup. Separating predicates from rationale
keeps the gate scannable without discarding the reasoning in the broader
testing and review policies.

## Scope

The test-quality predicate family applies to every plan, build, build review,
and commit review that adds, changes, removes, or relies on tests. The registry
is designed to accept other lane families later; only the `TQ-*` family is
defined here now.

## Enforcement

- Plan review rejects missing or implausible evidence plans for triggered IDs.
- Build completion requires builder evidence or a reasoned `N/A` for every ID.
- Build and commit review independently apply triggered IDs; unresolved
  violations block approval under existing verdict arithmetic.
- A custom automated check is accepted only when the predicate's Enforcement
  column permits it and types/native tooling cannot express the invariant.

## Exceptions

None beyond the exceptions stated in the predicate that owns them. A smoke test
is exempt from scenario binding and functional-boundary entry, but not from
mutation killing. The unbound internal tests and migration fixture admitted by `TQ-01` still satisfy every applicable quality predicate.

## See Also

- [sdlc/policy/testing](testing.md)
- [sdlc/policy/definition-of-done-lanes](definition-of-done-lanes.md)
- [sdlc/concept/functional-test-boundary](../concept/functional-test-boundary.md)
