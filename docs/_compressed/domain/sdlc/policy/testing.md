---
source_sha256: a0e8d8cf6ef9134be3b11deabf21d7109c2b09a11db57eba704f4e26199f42d5
model: gpt-6.2-astra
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
- MUST separate scenario author and binder: agent-authored/audited, frozen at intake under authorized intent (`sdlc/procedure/feature-spec-authoring`), independent preparation review checks derivation from intent not implementation; later build binds, never same pass.
- MAY bug lane without intake author at most one pending regression scenario in plan encoding exactly reported symptom (`lifecycle/prepare/plan-draft`, bug-scope clamp); build binds; only reuse matching failing situation/outcomes; proof of internal cause cannot replace symptom; further scenarios invention.
- MUST check smoke/migration obligations then route missing behavior coverage: existing scenario outcome -> its one test checks it | owned decision/interaction -> unbound if language and project permit and distinct protection warrants it | new user goal -> human-only new intent (`general/policy/human-contract`), neither builder nor reviewer admits alone.
- NEVER wanting test or lacking guarantee justify scenario; adding/widening scenario in build = finding.
- discretionary internal decision/interaction eligibility = language policy permission and compatible project ruling; required migration fixture independent of language eligibility.

## Levels
- MUST choose owner and smallest real boundary exposing specific production mistake and observable result; value decision beside owner when units admitted; representative distinct risks.
- MAY omit check for compiler, declaration, dependency guarantee, existing protection or no distinct credible failure worth maintaining; mandatory acceptance, migration, smoke and live verification still apply.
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
- NEVER primary assertions of logger/metric/trace calls or log text; native struct/model/config shape except external wire contract; private-helper calls as evidence; constructor/DI wiring; mock-call echo outside architectural boundary; expected values rebuilt from source literals; primitive side effects without application logic; passthrough forwarding unless itself contract; parametrized/table-driven bodies; redundant behavior across files.
- MUST one representative input and named test per behavioral code path, deterministic independent tests, behavioral-spec names; each answers what real bug in own code catches.
- MUST stage internal faults only to reproduce recorded occurrence or established dangerous path (`sdlc/concept/defect-evidence`); ordinary process/network outage fixture valid for admitted scenario; manipulated-only failure establishes no product defect.
- NEVER production test-only behavior hooks; declared config boundaries (API address, write fence, clock override) not hooks.
- MUST consciously approve snapshots by reading diff on update (person or agent, never CI, never blind `--snapshot-update`); confirm intended delta and sniff anomalies (empty/missing blocks, unfilled placeholders, stale interpolation, garbling); no need to rederive producing code or reread shaping rules; report changed content and why intended, unexplained delta unreviewed.
- MUST synchronize on observable condition with bounded timeout and clear error, not guessed real sleep or shrunk production timeout raced against real delay; timing behavior uses deterministic controlled clock/timer advance; no real-clock correctness races or padding sleeps; language policy owns waiting idiom; controlled clock only timing under test, lock/I/O waits always monotonic real time.
- MUST isolation for test/check/script use narrowest exact-location variable: tool variable first (`INSTRUKT_HOME`, `CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `T3CODE_HOME`), otherwise one location-specific variable defaulting normal place; NEVER override broad variables (`HOME`, XDG base directories, `TMPDIR`) to isolate; production resolves each location same way, not constructed from broad base.

- scope = all repositories, behavior-changing work, languages; language policy owns idioms/runners/paths/internal-test eligibility and exact placement.
- enforcement = per-language binding completeness (bound/unbound/duplicate/orphan) checks, unit stance; review spec structure and binding completeness/honesty (real system, no mock of subject); test-quality lane enforces synthetic fixtures and rejects real-clock margins (condition or controlled clock remedy, never widen).
