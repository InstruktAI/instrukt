---
source_sha256: 83ab64aa1b28f208cd77e5da039da620a2e5ec39b6c75bdf8e52c2972f44b01b
model: gpt-6.2-sol
---
- MUST default test authorship for every SDLC delivery adding/changing scenario-bound behavior; all mandates apply unless explicit project-scope opt-out (`general/policy/conflict-resolution`): frozen corpus (no new tests) | no corpus.
- one-off scripts and outside-lifecycle work without feature-spec scenarios = no scenario-bound tests owed.
- MAY always remove obsolete test whose scenario retired.
- opt-out = agent-authored tests incl. old-shape golden fixtures in schema evolution, not forward migration; build smoke, live behavioral verification (`sdlc/policy/live-verification`) and post-activation inspection still required.
- MAY retain committed screenshot regression harness under opt-out if baselines captured from rendered system and approved outside authoring session; updates only with outside approval.

## What a test is
- MUST bind feature-spec scenario by `<spec_id>` and stable `UC-<area><n>`; Gherkin (`Given / When / Then`) is contract, body only drives real system; bind unbound scenario, never invent assertion.
- NEVER write or retain unbound test except smoke/wiring or admitted unit logic; missing bindable scenario means no test.
- MUST all functional/unit/smoke tests drive code against synthetic fixtures constructed/owned by test; NEVER assert repository-authored snippet prose/selection or `index.yaml` contents; authored `docs/`, instruction prose and repository selections verified by `instrukt docs validate` and independent review (`general/policy/documentation-discipline`, `sdlc/policy/no-semantic-validators`); machine-parsed executable assets (e.g. shipped workflow definitions) and spec-bound release snapshots governed by own contracts.
- MUST separate scenario author and binder: agent-authored/audited, frozen at intake under authorized intent (`sdlc/procedure/feature-spec-authoring`), independent preparation review checks derivation from intent not implementation; later build binds, never same pass.
- MAY bug lane without intake author at most one pending regression scenario in plan encoding exactly reported symptom (`lifecycle/prepare/plan-draft`, bug-scope clamp); build binds; further scenarios invention.
- MUST route seemingly missing test only by: existing scenario outcome -> its one test checks it | own internal logic -> fast unbound test if language policy and project ruling admit, else none at that level | new user goal -> human-only new intent (`general/policy/human-contract`), neither builder nor reviewer admits alone.
- NEVER wanting test or lacking guarantee justify scenario; adding/widening scenario in build = finding.
- unit eligibility = language testing policy decides whether compile-time guarantees justify colocated units or functional/smoke only; no inference from language label.

## Levels
- MUST functional primary: one real boundary interaction chain, real in-process components, mock only process/network crossing; assert own emitted/consumed shape/event/response contract -- trustworthy composition without broad E2E.
- functional boundary and legitimate mocks/unit masquerade = `sdlc/concept/functional-test-boundary`; self-asserted classification proves nothing; reviewer judges, never path check/scanner.
- MUST smoke small set of machine-checkable wiring facts (registered services, mounted routes, subscribed bus, one request end to end); startup without crash insufficient.
- MAY integration only rare justified behavior impossible to fake functionally (real external semantics); short list, justify each.

## File organization
- MUST one test file per feature spec, mirrored domain/identity/path, no invented unrelated path; language policy owns root, filename normalization/suffix, discovery and concrete functional/integration classification.
- NEVER test contract-defining artifact whose behavior is declaration (thin wrapper, git filter, fixed-response tool) -- literal echo; if branchy logic worth catching simplify or move to tested unit, not test shim; bug fix itself declaration (required dependency) also no reproduction test.

## Coverage and drift
- coverage = bound scenarios / total inventory, not source-to-test file mapping; bind `@critical` first, rest measured backlog.
- MUST reject duplicates in review (same behavior/failure mode/branch regardless of scenario id); automated failure conditions owned by coverage tool spec.
- MUST exactly one test per scenario, one execution of situation checks all required outcomes, never siblings/fault matrix; second binding duplicate regardless of added behavior; nonexistent scenario binding orphan also fails check.
- MUST reserve every planned binding in `<slug>/work` using `planned:<slug>` or `planned-change:<slug>`; `instrukt specs reserve` checks proposed bindings against on-main markers and `binding_reservations: {UC-id: todo-slug}` frontmatter.
- pending markers reach `main` at work delivery; delivery fold activates contract and clears owned reservations once candidate carries attached binding; integration gate catches concurrent cross-worktree duplicate.
- MUST serialize overlapping reservations via prerequisites; markers never nest.
- MUST rederive bound test whenever scenario Gherkin changes before completion; process/reviewer guard drift, not automated fingerprint.

## Change process
- MUST behavior delta spec -> test -> code; intent owner or authorized agent edits feature snippet first under authoring contract; builder reads current spec vs existing bindings, reviewer checks delta honored.
- MUST removed scenario -> delete bound test then exclusively covered code.
- MUST added scenario -> bind test -> confirm fails -> implement -> confirm passes.
- MUST changed scenario -> update bound test to new contract -> confirm fails against current code -> update code -> confirm passes.

## Spec structure
- MUST all projects regardless of test authorship follow `sdlc/procedure/feature-spec-authoring`: scenarios under `## Use cases`, identified by `### UC-<area><n>:` with exactly one fenced Gherkin block; ids unique, immutable, never renumber/reuse; anonymous scenario = block without `### UC-` header, id-assignment backlog; bindings `spec_id + UC-id`.

## Assertion craft
- NEVER assert string content by literal/substring/prefix/suffix/pattern; only snapshot of emitted string (contract) | narrow non-empty guard at accidental-erasure boundary (something not what) | named-constant identity when behavior turns on identity (production and test import same constant).
- MUST assert exceptions by type not message, states by typed/enum fields; scenario rendered prose snapshot-covered at renderer boundary.
- agent-facing advisory output (formatter instructions/prompts/guidance) = declaration; MAY snapshot, never mandated or asserted by content; prose change not coverage gap.
- MUST leave bare fixture/input literals inline, not magic-string violation or closed-vocabulary subject; fix forbidden content assertion with snapshot or identity-mattering imported production constant only, never test-local expected-value constant (literal echo); extraction into constant not valid review finding.
- NEVER primary assertions of logger/metric/trace calls or log text; native struct/model/config shape except external wire contract; private helpers; constructor/DI wiring; mock-call echo outside architectural boundary; expected values rebuilt from source literals; primitive side effects without application logic; passthrough forwarding unless itself contract; parametrized/table-driven bodies; redundant behavior across files.
- MUST one representative input and named test per behavioral code path, deterministic independent tests, behavioral-spec names; each answers what real bug in own code catches.
- MUST stage internal faults only to reproduce recorded occurrence or established dangerous path (`sdlc/concept/defect-evidence`); ordinary process/network outage fixture valid for admitted scenario; manipulated-only failure establishes no product defect.
- NEVER production test-only behavior hooks; declared config boundaries (API address, write fence, clock override) not hooks.
- MUST consciously approve snapshots by reading diff on update (person or agent, never CI, never blind `--snapshot-update`); confirm intended delta and sniff anomalies (empty/missing blocks, unfilled placeholders, stale interpolation, garbling); no need to rederive producing code or reread shaping rules; report changed content and why intended, unexplained delta unreviewed.
- MUST synchronize on observable condition with bounded timeout and clear error, not guessed real sleep or shrunk production timeout raced against real delay; timing behavior uses deterministic controlled clock/timer advance; no real-clock correctness races or padding sleeps; language policy owns waiting idiom; controlled clock only timing under test, lock/I/O waits always monotonic real time.
- MUST isolation for test/check/script use narrowest exact-location variable: tool variable first (`INSTRUKT_HOME`, `CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `T3CODE_HOME`), otherwise one location-specific variable defaulting normal place; NEVER override broad variables (`HOME`, XDG base directories, `TMPDIR`) to isolate; production resolves each location same way, not constructed from broad base.

- scope = all repositories, behavior-changing work, languages; language policy owns idioms/runners/paths/unit exception and exact placement.
- enforcement = per-language binding completeness (bound/unbound/duplicate/orphan) checks, unit stance; review spec structure and binding completeness/honesty (real system, no mock of subject); test-quality lane enforces synthetic fixtures and rejects real-clock margins (condition or controlled clock remedy, never widen).
