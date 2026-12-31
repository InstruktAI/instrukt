---
source_sha256: 5e89ad608607840883bc0068f96e5679a7298ec05aa39dc8d78fa5989125f67f
model: claude-opus-5-6
---
- MUST default test authorship for every SDLC delivery adding/changing scenario-bound behavior; all mandates apply unless explicit project-scope opt-out (`general/policy/conflict-resolution`): frozen corpus (no new tests) | no corpus.
- one-off scripts and outside-lifecycle work without feature-spec scenarios = no scenario-bound tests owed.
- MAY always remove obsolete test whose scenario retired.
- opt-out = agent-authored tests incl. old-shape golden fixtures in schema evolution, not forward migration; build smoke, live behavioral verification (`sdlc/policy/live-verification`) and post-activation inspection still required.
- MAY retain committed screenshot regression harness under opt-out if baselines captured from rendered system and approved outside authoring session; updates only with outside approval.

## What a test is
- MUST bind each complete acceptance situation at its smallest real caller surface with `<spec_id>` + stable `UC-<area><n>`; upstream `Given / When / Then` supplies outcomes, never invent assertions.
- NEVER bind internal checks or wiring smoke; mandatory old-shape `TQ-11` fixture (`sdlc/policy/quality-predicate-registry`) loads via production migration without binding across languages where test authorship applies -- no scenario credit.
- MUST all tests drive code against synthetic fixtures constructed/owned by test; NEVER assert repository-authored snippet prose/selection or `index.yaml` contents; authored `docs/`, instruction prose and repository selections verified by `instrukt docs validate` and independent review (`general/policy/documentation-discipline`, `sdlc/policy/no-semantic-validators`); machine-parsed executable assets (e.g. shipped workflow definitions) and spec-bound release snapshots governed by own contracts.
- MUST derive scenarios from authorized intent with independent audit, NEVER reverse-engineered from code: feature (Category A) -> authored/frozen at intake (`sdlc/procedure/feature-spec-authoring`), independently audited in PRD review before `prd_approved` is recorded ahead of build, then bound during build; continuing-owner `change`/`bug` (no separate planner) -> author pending scenario updates (for `bug`, at most one regression scenario encoding exact reported symptom; reuse existing only when matching failing situation/outcomes; internal-cause test cannot replace caller symptom) and reserve bindings via `instrukt specs reserve` in `<slug>/work` BEFORE binding tests; optional `plan-reviewer` (when `sdlc/procedure/lifecycle/prepare/plan-draft` runs) MAY audit scenario derivation and reservations ahead of implementation; independent `build-reviewer` MUST verify actual scenario bindings and real-boundary mutation killing on EVERY delivery (as well as strict derivation from authorized `input`/`diagnosis` on continuing-owner `change`/`bug` work). Any scenario beyond authorized intent (or beyond one bug regression scenario) = blocking finding.
- MUST check smoke/migration obligations then route missing behavior coverage: existing scenario outcome -> its one test checks it | owned decision/interaction -> unbound if language and project permit and distinct protection warrants it | new user goal -> human-only new intent (`general/policy/human-contract`), neither owner nor reviewer admits alone.
- NEVER wanting test or lacking guarantee justify unauthorized scenario; inventing/widening scenario beyond authorized intent = finding.
- discretionary internal decision/interaction eligibility = language policy permission and compatible project ruling; required migration fixture independent of language eligibility.

## Levels
- MUST choose owner and smallest real boundary exposing specific production mistake and observable result; value decision beside owner when units admitted; representative distinct risks.
- MUST skip proposed check when compiler, declaration, dependency guarantee or existing test already supplies same protection, or when there is no distinct credible failure worth maintaining; required scenario, migration, smoke and live-verification evidence still applies.
- MUST settle before writing the test's code, per test: mistake it catches, smallest boundary that catches it, what it shares with existing tests and, for a test of the assembled product, which part of the assembly a smaller test would leave out; record where the route already records design (design note | plan's test evidence | commit body).
- project extension point `project/<slug>/policy/test-design` = project's own rules for choosing, sharing and bounding the cost of its tests; listed in `docs/project/index.yaml` -> MUST read it before settling the above and before reviewing a test; absent -> say so in that record and apply this policy alone.
- MUST functional enter real caller surface, exercise real in-process chain, fake only process/network boundary (`sdlc/concept/functional-test-boundary`); use full journey for failures independently correct parts can still produce; judge wider setup by failure escaping smaller proof.
- MUST smoke small set of machine-checkable wiring facts (registered services, mounted routes, subscribed bus, one request end to end); startup without crash insufficient; existing journey observing same wiring failure supplies smoke proof.
- MUST exercise owned interaction with real caller and collaborator; retain store, broker, time sampling or lifecycle when semantics matter; doubles outside claimed interaction only; retain broader proof until feasible narrower replacement catches failure.

## File organization
- MUST group acceptance bindings for spec in one mirrored file per owning test target, one binding per scenario across targets; unbound checks with owner; language policy owns root, filename normalization/suffix, discovery and concrete functional/integration classification.
- NEVER test contract-defining artifact whose behavior is declaration (thin wrapper, git filter, fixed-response tool) -- literal echo; if branchy logic worth catching simplify or move to tested unit, not test shim; bug fix itself declaration (required dependency) also no reproduction test.

## Coverage and drift
- coverage = bound scenarios / total inventory, not source-to-test file mapping; bind `@critical` first, rest measured backlog.
- MUST reject duplicates in review (same behavior/failure mode/branch regardless of scenario id); automated failure conditions owned by coverage tool spec; shared inputs across levels valid for distinct failures; moving/narrowing/removing requires retained protection for each regression or reason check has no independent value.
- MUST exactly one test per scenario, one execution of situation checks all required outcomes, never siblings/fault matrix; second binding duplicate regardless of added behavior; nonexistent scenario binding orphan also fails check.
- MUST have uncontested reservation (`instrukt specs reserve`) in `<slug>/work` before binding tests -- authored directly by continuing engineering owner on standard route, or during planning when `sdlc/procedure/lifecycle/prepare/plan-draft` is dispatched.
- MUST rederive bound test whenever scenario Gherkin changes before completion; process/reviewer guard drift, not automated fingerprint.

## Change process
- MUST behavior delta spec -> test -> code; intent owner or authorized agent edits feature snippet first under authoring contract; builder reads current spec vs existing bindings, reviewer checks delta honored.
- MUST removed scenario -> delete bound test then exclusively covered code.
- MUST added scenario -> bind test -> confirm fails -> implement -> confirm passes.
- MUST changed scenario -> update bound test to new contract -> confirm fails against current code -> update code -> confirm passes.

- MUST bind spec id + use-case id; all projects follow `sdlc/procedure/feature-spec-authoring` for structure and identity even with test authorship disabled.

## Assertion craft
- MUST apply `sdlc/policy/quality-predicate-registry` `TQ-07`: snapshot emitted text; non-empty guard only for accidental erasure; identity-dependent behavior -> import same named constant as production; protocol identifiers named constants with values snapshot-covered at schema boundary.
- MUST capture what the test's own feature decides: whole output when it is that feature's, only the part checked when the result is read through another feature's output.
- MUST assert exception types and typed/enum state fields; snapshot scenario prose at renderer boundary. MAY snapshot agent guidance, changes carry no coverage obligation; NEVER assert guidance by content.
- MUST leave input/fixture literals inline, never require extraction to test-local expected constant -- repetition proves nothing.
- MUST apply `sdlc/policy/quality-predicate-registry` `TQ-04` and `TQ-06`; distinguish external wire contract vs native shape, real boundary behavior vs mock echo, contractual forwarding vs incidental passthrough. NEVER primary assertions of log text, reconstructed source literals or primitive effects without application behavior; reject parametrized/table-driven bodies and redundant coverage across files.
- MUST one representative input and named test per behavioral code path, deterministic independent tests, behavioral-spec names; each answers what real bug in own code catches.
- MUST stage internal faults only to reproduce recorded occurrence or established dangerous path (`sdlc/concept/defect-evidence`); ordinary process/network outage fixture valid for admitted scenario; manipulated-only failure establishes no product defect.
- NEVER production test-only behavior hooks; declared config boundaries (API address, write fence, clock override) not hooks.
- MUST person | agent read snapshot diff before acceptance, match intent, check omissions, empty results, unresolved placeholders, stale values and garbled output; no re-derivation needed. NEVER update snapshots in CI; report change and why (`sdlc/policy/quality-predicate-registry` `TQ-12`), unexplained delta unreviewed.
- MUST synchronize on observable condition with bounded timeout and clear error, not guessed real sleep or shrunk production timeout raced against real delay; timing behavior uses deterministic controlled clock/timer advance; no real-clock correctness races or padding sleeps; language policy owns waiting idiom; controlled clock only timing under test, lock/I/O waits always monotonic real time.
- MUST isolation for test/check/script use narrowest exact-location variable: tool variable first (`INSTRUKT_HOME`, `CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `T3CODE_HOME`), otherwise one location-specific variable defaulting normal place; NEVER override broad variables (`HOME`, XDG base directories, `TMPDIR`) to isolate; production resolves each location same way, not constructed from broad base.
- NEVER let ambient VCS hook vars reach disposable test repo: git hooks (`pre-commit`) invoking test suites or disposable-repository checks MUST dynamically clear Git's current repository-local variable set (`GIT_DIR`, `GIT_INDEX_FILE`, `GIT_COMMON_DIR`, etc., queried from Git, never hardcoded) at that test-runner boundary while leaving checks inspecting the host commit's staged index untouched; VCS-subprocess tests and test fixtures MUST use project isolated VCS helper or shared test-repo fixture (NEVER ad-hoc raw VCS command) and obey language placement boundary between fast unit tests and subprocess integration tests (`sdlc/policy/quality-predicate-registry`, `TQ-10`, `TQ-14`).

- scope = all repositories, behavior-changing work, languages; language policy owns idioms/runners/paths/internal-test eligibility and exact placement.
- enforcement = per-language binding completeness (bound/unbound/duplicate/orphan) checks, unit stance; review spec structure and binding completeness/honesty (real system, no mock of subject); test-quality lane enforces synthetic fixtures, rejects real-clock margins (condition or controlled clock remedy, never widen), and enforces test placement and isolation (`sdlc/policy/quality-predicate-registry`, `TQ-10`, `TQ-14`).
