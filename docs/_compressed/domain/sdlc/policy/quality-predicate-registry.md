---
source_sha256: a5e0e6611538866aba58aa74c5f1394f77ea045be7129e20fd4b3265541e35c9
model: gpt-6.2-astra
---
- registry = phase-neutral, one stable ID and meaning per predicate; phases consume, NEVER copy or reinterpret text.
- MUST planner name satisfaction of every triggered ID; mark untriggered `N/A` with reason in plan lane coverage.
- MUST plan reviewer independently verdict every ID; planner evidence = input, never proof; reject missing or implausible evidence plans for triggered IDs.
- MUST builder self-verify every ID before completion, record concrete evidence by ID under `Build Gates (Builder)` in `quality-checklist`.
- MUST build reviewer independently re-prove every predicate, record by ID in tests lane of `review-findings`; builder evidence = input, never proof.
- MUST commit reviewer independently apply every diff-triggered ID; no planner/builder evidence to trust.
- MUST evidence or reasoned `N/A` for every ID; silence is not coverage.
## Test-quality predicates
- `TQ-01` = any added/changed test: reject acceptance missing valid `<spec_id>` + `UC-<id>` or internal borrowing ID; unbound requires wiring smoke, language/project-admitted decision or interaction, `TQ-11` migration fixture or explicit project exception; reject test targeting contract-defining declaration that is its own spec; bug regression binds approved regression scenario, not unbound exception. Evidence: binding ID | named sanctioned exception + why; native binding lint then review.
- `TQ-02` = any functional test: reject internal-symbol entry instead of real caller surface, fake in-process collaborator bypassing real chain, test-only production hook staging behavior. Evidence: named real entry and every faked process/network boundary; review judgment.
- `TQ-03` = every behavioral/smoke test: reject claimed failure surviving test or wider setup without distinct protection when smaller feasible boundary catches it. Evidence: concrete killing mutation, owner, required real boundary (smoke may be missing route, registration, subscription or end-to-end connection); review judgment.
- `TQ-04` = observes config/defaults/native shape: reject pinning hardcoded default, fallback, constructor default, config literal, model/native shape instead of behavior driven. Evidence: downstream behavioral branch | delete non-behavioral test; importing production constant may prove resolution without pinning value; review judgment.
- `TQ-05` = third-party code/external service test: reject retesting dependency's declared behavior instead of application adapter contract or relied-upon external semantic. Evidence: named application contract | relied-upon external semantic, plus application failure caught; review judgment.
- `TQ-06` = any assertion: reject primary evidence of logger, metric, trace, private-helper invocation, constructor/DI capture, mock-call echo, passthrough, primitive side effect, wiring detail. Evidence: observable app behavior instead; smoke may assert concrete registration/route wiring but `TQ-03` applies; review judgment.
- `TQ-07` = string-content assertion: reject literal, substring, prefix, suffix, pattern. Evidence: snapshot | narrow non-empty boundary guard | imported production constant when behavior turns on identity; snapshot tooling then review.
- `TQ-08` = AST/source/file scan assertion: reject runtime test scanning production source/file text for static structural rule. Evidence: type, native lint or justified custom lint owning invariant; type system/native lint, NEVER runtime test.
- `TQ-09` = time-dependent test: reject real-clock timing, guessed sleeps, races between shortened production intervals, controlled clock driving lock/I/O wait. Evidence: observable synchronization with bounded failure | controlled clock/timer advance; deterministic clock/synchronization design then review.
- `TQ-10` = language-testing-policy-governed test: reject discretionary decision/interaction lacking language and project eligibility or functional label violating `TQ-02`. Evidence: route under `sdlc/policy/testing`, rule 2: existing scenario's one test | admitted internal test | human-originated new intent. Missing bindable scenario alone establishes no contract defect; language-specific lint where mechanical then review.
- `TQ-11` = owned persisted/serialized field-set change: reject changed shape without forward migration and old-shape golden fixture loading through new model. Evidence: migration path + fixture proving old input becomes current shape; migration tooling then review.
- `TQ-12` = any snapshot delta: reject unread diff, unmatched intent, unchecked anomaly or unreported change. Evidence: report line what changed + why intended; snapshot tooling then review.
- `TQ-13` = scenario inventory/bound test change: reject duplicate, orphaned, stale, removed, weakened binding or one test bundling siblings/fault matrix. Evidence: binding-coverage output + scenario-to-test delta; native binding lint then review.
- MUST place enforcement at strongest expressible layer: type -> native lint -> justified custom lint -> agent judgment; NEVER scanners grading semantic real-boundary honesty, mutation killing or dependency retesting.
- scope = every plan, build, build review, commit review adding/changing/removing/relying on tests; only `TQ-*` defined now, registry admits future families.
- MUST block build completion without evidence or reasoned `N/A` per ID; unresolved triggered build/commit violations block approval under existing verdict arithmetic.
- MAY custom automated check only where Enforcement column permits and types/native tooling cannot express invariant.
- exceptions = only owning predicate's stated exceptions; smoke exempt scenario binding and functional entry, not mutation killing; `TQ-01` unbound internal tests/migration fixture satisfy remaining applicable predicates.
