---
eval: true
description: 'Choose tests by the failure they protect, the component that owns it and the smallest real boundary that exposes it. Acceptance bindings measure coverage of independently authored scenarios.'
visibility: internal
---

# Testing — Policy

## Rules

### Test authorship applies to SDLC delivery by default

**Test authorship applies by default to every SDLC delivery that adds or
changes scenario-bound software behavior.** Every mandate below governs by
default unless the project explicitly opts out through a project-scope ruling
(`general/policy/conflict-resolution`) — declaring either no new tests (frozen
corpus) or no test corpus at all.

One-off scripts and work outside the SDLC lifecycle that carry no feature-spec
scenarios owe no scenario-bound tests.

**Removing an obsolete test whose scenario was retired is always permitted.**

A project ruling that opts out of test authorship applies to agent-authored
tests (including old-shape golden-fixture tests under schema evolution, without
suspending forward migration itself). Build smoke, live behavioral verification
(`sdlc/policy/live-verification`), and post-activation operational inspection
remain required delivery checks even in a project that opts out of test
authorship. A committed screenshot-regression harness with baselines captured
from the rendered system and approved outside the authoring session may also
survive a test opt-out; baselines are updated only with approval from outside
the authoring session.

### What a test is

1. **Acceptance tests bind independently specified outcomes.** Each names the feature spec and stable scenario ID (`<spec_id>` and `UC-<area><n>`) whose Given / When / Then it exercises. Bind the complete situation at the smallest real caller surface where all its outcomes can be observed. An internal check or wiring smoke carries no scenario binding. The required old-shape migration fixture (`sdlc/policy/quality-predicate-registry`, `TQ-11`) also needs no binding in any language where test authorship applies. It loads old data through the production migration path. These checks do not add to the scenario inventory.

   **Tests verify code behavior against synthetic fixtures.** Every test drives code against fixtures it constructs or owns rather than asserting on the prose
   or selection contents of repository-authored documentation snippets and `index.yaml` files.
   Authored documentation (`docs/`), instruction prose, and repository `index.yaml` selections are
   verified by `instrukt docs validate` and independent review
   (`general/policy/documentation-discipline`, `sdlc/policy/no-semantic-validators`). Machine-parsed
   executable assets (such as shipped workflow definitions) and spec-bound release snapshots
   (rule 12) remain governed by their own contracts.
2. **Scenarios derive from authorized intent and are independently audited, never reverse-engineered from code.**
   - **Feature work (Category A):** Scenarios are authored and frozen at intake under authorized intent per `sdlc/procedure/feature-spec-authoring`, independently audited by PRD review before `prd_approved` is recorded, and bound during implementation — preserving independent upstream derivation audit and human approval ahead of build, followed by independent `build-reviewer` verification of bindings and mutations.
   - **Continuing-owner `change` and `bug` work (no separate planner):** Pending scenario updates — and, for a `bug`, at most one regression scenario encoding exactly the reported symptom (reusing an existing scenario only when it specifies the failing situation and outcomes; a test of the internal cause alone cannot reproduce a caller-observed symptom) — are authored and reserved via `instrukt specs reserve` in `<slug>/work` **before** binding their tests. Independent `build-reviewer` explicitly verifies both that every authored or modified scenario derives strictly from authorized `input`/`diagnosis` rather than reverse-engineering the code, and that each bound test kills the real production mutation at the smallest real boundary. When an optional planning pass is dispatched (`sdlc/procedure/lifecycle/prepare/plan-draft`), scenario authoring and reservation occur in that pass ahead of binding. Any scenario beyond authorized intent (or beyond the single regression scenario on a bug) is invention and a blocking finding.

   **When an owner or reviewer proposes more behavior coverage**, check the existing obligations for smoke and migration fixtures, then locate the behavior:
   - the behavior is among an existing scenario's required outcomes: that scenario's one test checks
     it (rule 8);
   - it concerns the project's own decision or interaction: consider an unbound test under rules 3–6. Omit a check when the language or project does not admit it, or it adds no distinct protection;
   - it is a new user goal: that is new intent, which only the human brings
     (`general/policy/human-contract`). No agent authors it, and neither an owner nor a reviewer
     admits it alone.

   Wanting a test, or being unable to guarantee behavior without one, is never grounds for an
   unauthorized scenario. A scenario invented or widened beyond authorized intent is a review finding, not a remedy.

3. **Language and project policies govern eligibility.** An unbound internal decision or interaction test requires permission from the applicable language testing policy and must fit the project ruling. The specific migration obligation in rule 1 applies independently of permission for discretionary internal tests.

### Levels

4. **Choose the owner and the smallest real boundary that catches the failure.** Name the production mistake and the observable result it would change. Exercise a decision made from ordinary values beside the code that makes it, where the language admits unit tests. Use representative inputs for distinct risks. Skip a proposed check when the compiler, a declaration, a dependency guarantee or an existing test already supplies the same protection, or when there is no distinct credible failure worth maintaining. Required scenario, migration, smoke and live-verification evidence still applies.

   **Settle this before writing the test's code**, for each test: the mistake it catches, the smallest boundary that catches it, what it shares with existing tests, and, for a test of the assembled product, which part of the assembly a smaller test would leave out. Record the answer where the route already records design: the design note, the plan's test evidence, or the commit body.

   **Project extension point:** `project/<slug>/policy/test-design` is a project's own rules for choosing, sharing and bounding the cost of its tests. Where `docs/project/index.yaml` lists it, read it before settling the above and before reviewing a test. Without it, say so in that record and apply this policy alone.

   A functional test enters a real caller surface, runs the in-process chain and observes the outcome. It fakes only at process or network boundaries (`sdlc/concept/functional-test-boundary`). Use a full product journey when independently correct components can still deliver a wrong user outcome. A broader fixture needs a failure that would escape a smaller one. Reviewers establish this from the code and assertions.
5. **Smoke proves wiring, machine-checkably.** A small set of tests assert concrete wiring facts —
   services registered, routes mounted, the bus subscribed, one request flowing end to end. A journey that observes the same wiring failure already provides that proof. A successful startup alone proves too little.
6. **Exercise an owned interaction where it can actually fail.** Drive the production caller and collaborator together. Retain the real store, broker, clock sampling or process lifecycle when the claimed result depends on its semantics. Double only dependencies outside the interaction being claimed. For example, a writer and reader can each pass with hand-built fixtures while the producer emits a record the consumer cannot read. Pass the production record between them to expose that failure. When no smaller existing interface exposes the failure, retain the broader proof until a replacement catches it.

### File organization

7. **Mirror the feature spec for acceptance tests.** Within each owning test target, group bindings for a spec in one mirrored file. Different targets may serve different caller surfaces from the same spec. Each scenario still has one binding across all targets. Unbound checks live with the owner of their behavior. The applicable language
   testing policy owns the root, filename normalization, suffix, runner discovery rules, and the
   concrete form of functional or integration classification.

   **Contract-defining artifacts are not tested — the artifact is the spec.** A thin shim whose
   behavior is its own declaration — a command wrapper, a git filter, a fixed-response tool — is not
   tested: a test of it would only restate the contract it declares (the literal-echo anti-pattern).
   Test feature behavior bound to a spec, never a declaration. If such a tool grows branchy
   decision-logic worth catching, that is a signal to simplify the tool or move the logic into a
   tested unit — not to add a test to the tool. **This holds when the fix to a bug is itself such a
   declaration (for example, declaring a required dependency): there is no reproduction test, because
   a test would only restate the declaration.**

### Coverage and drift

8. **Coverage is measured against the scenario inventory** — scenarios bound ÷ total — not by
   source-to-test file mapping. Bind `@critical`-tagged scenarios first; the remainder is a measured
   backlog. Two tests are a duplicate when they exercise the same behavior — the same failure mode
   or branch — whether or not they name the same scenario; duplicates are rejected at review;
   automated failure conditions are owned by the coverage tool's spec. A representative journey and a local decision test may share inputs when each detects a different failure. Before moving, narrowing or removing an existing test, identify where its distinct regressions will still be caught, or explain why it supplied no independent protection.
   One scenario is realized by exactly one test, which drives one execution of the scenario's situation and checks
   all of its required outcomes — never a bundle of sibling cases or a fault matrix; a second test bound to the same scenario is a duplicate, whatever
   behavior it claims to add. A binding to a non-existent scenario is an orphan; it too
   fails the check.

   Every scenario binding needs an uncontested reservation (`instrukt specs reserve`)
   in `<slug>/work` before binding tests — authored directly by the continuing
   engineering owner on the standard route, or during planning when
   `sdlc/procedure/lifecycle/prepare/plan-draft` is dispatched.

9. **A changed scenario forces its bound test to be revisited.** When a scenario's Gherkin changes,
   the bound test is re-derived from the new contract before the change is done (rule 10) — the
   spec-drift guard. This is carried by the change process and the reviewer, not by an automated
   fingerprint: a behavior contract cannot change without its test being revisited.

### The change process

10. **Behavior changes start in the spec, then flow spec → test → code.** The feature snippet is
    edited first — by the intent owner or by an agent under authorized intent, per the authoring
    contract; the build agent reads the current spec against the existing bindings and
    works the delta:
    - **Removed scenario** → delete its bound test, then the code it exclusively covered.
    - **Added scenario** → bind it (write the test), confirm it fails, implement, confirm it passes.
    - **Changed scenario** → update the bound test to the new contract, confirm it fails against
      current code, update the code, confirm it passes.
      The agent derives the delta by reading the spec against what is already bound; the reviewer
      checks the delta was honored.

11. **Bind by stable identity.** Use the spec id and use-case id together.
    All projects follow `sdlc/procedure/feature-spec-authoring` for scenario
    structure and identity, even where test authorship is disabled.

### Assertion craft (all languages)

12. **Choose the assertion by what can fail.** Apply the string-content
    rule in `sdlc/policy/quality-predicate-registry` (`TQ-07`). For emitted
    text use a snapshot. A test captures what its own feature decides: the
    whole output when that output is its feature's, and only the part it
    checks when it reads its result through another feature's output. A
    non-empty guard is sufficient only where accidental
    erasure is the failure. For identity-dependent behavior import the same
    named constant as production. Keep protocol identifiers in named constants
    with their values snapshot-covered at the schema boundary.
    Assert exception types and typed or enum state fields. Snapshot scenario
    prose at the renderer boundary. Agent guidance may be snapshotted, but
    changes to it create no coverage obligation. Never assert guidance by content.
    Keep fixture and input literals inline. A test-local constant that repeats
    an expected string proves nothing. Reviewers cannot require that extraction.
13. **Prove the observable consequence.** Apply the primary-evidence rules
    in `sdlc/policy/quality-predicate-registry` (`TQ-04`, `TQ-06`). Distinguish
    external wire contracts from native shapes, real boundary behavior from
    mock echoes, and contractual forwarding from incidental passthrough.
    Reject log text, reconstructed source literals and primitive side effects
    without application behavior as primary evidence. Reject parametrized
    or table-driven bodies and redundant coverage across files.
14. **One behavioral path per test.** Use one representative input and one
    named test per behavioral path. Keep tests deterministic and independent.
    Give each a name that specifies the behavior and identify the real bug it
    would catch. A fault inside the system — a crash mid-step,
    a timed interleaving, a staged lock or write failure — is staged only to reproduce a recorded
    occurrence or an established dangerous path (`sdlc/concept/defect-evidence`); an ordinary
    outage at the process or network line stays a valid fixture for an admitted scenario. A failure
    produced only by conditions the test itself manipulated establishes no product defect.
    Production code carries no test-only hooks that stage behavior for a test; declared
    configuration boundaries (an API address, a write fence, a clock override) are not hooks.
15. **Read each snapshot diff before accepting it.** A person or agent
    checks the intended change and looks for omissions, empty results,
    unresolved placeholders, stale values or garbled output. Re-deriving
    the output is unnecessary. Only a person or agent updates snapshots.
    CI never updates them.
    Report what changed and why under `sdlc/policy/quality-predicate-registry`
    (`TQ-12`). An unexplained change remains unreviewed.
16. **Correctness never depends on real-clock timing.** A test synchronizes on the observable
    condition it cares about — an emitted event, a state transition, a recorded call — never on a
    real-wall-clock sleep chosen as a guess about how long that condition takes, and never on a
    shrunk production timeout raced against a real delay. A test whose pass/fail turns on which of two
    real-time intervals wins is non-deterministic by construction: it passes in isolation and flakes
    under parallel load, where worker CPU contention perturbs scheduling without bound. Wait on the
    condition with a bounded timeout that raises a clear error; when the behavior under test _is_
    timing (a debounce window, a retry backoff, a deadline), drive time deterministically — a
    controlled clock or an explicit timer advance — rather than sleeping real time and asserting on
    the outcome of the race. Real time spent sleeping in a test is a defect twice over: it either
    races (a flake) or pads the suite for no assertion value. The concrete waiting idiom is
    per-language (see the per-language testing policy). A controlled clock drives only the timing
    behavior under test; lock and I/O waits always run on monotonic real time.
17. **Isolation moves only what it isolates.** A test, check or script that keeps a run away from
    live locations sets the narrowest variable that names exactly that location: the tool's own
    variable first (`INSTRUKT_HOME`, `CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `T3CODE_HOME`), otherwise
    one variable named for that one location, defaulting to its normal place. A variable every
    other tool also reads (`HOME`, the XDG base directories, `TMPDIR`) is never overridden to
    isolate, because it silently relocates git, signing keys, SSH, caches and every other tool's
    state. Production code resolves each location the same way, never by constructing it from a
    broad base.

    **Ambient VCS hook variables never reach a disposable test repository.** When a git hook
    (such as `pre-commit`) invokes a test suite or disposable-repository check, clear Git's own
    current repository-local environment variable set (queried dynamically from Git rather than
    hardcoded) at that test-runner boundary so a test subprocess cannot inherit `GIT_DIR`,
    `GIT_INDEX_FILE`, or `GIT_COMMON_DIR` and mutate the host repository, while leaving checks
    that intentionally inspect the host commit's staged index untouched. Every test and test
    fixture that drives a real VCS subprocess uses the project's isolated VCS helper or shared
    test-repository fixture rather than an ad-hoc raw VCS command, and obeys the language testing
    policy's placement boundary between fast unit tests and subprocess integration tests
    (`sdlc/policy/quality-predicate-registry`, `TQ-10`, `TQ-14`).

## Rationale

- Verification independence (`general/principle/verification-independence`) is
  preserved by the independent review and approval chain — feature scenarios are
  independently audited in PRD review before `prd_approved` is recorded ahead of
  build,
  optional `plan-reviewer` may audit scenario derivation and reservations ahead
  of implementation when a plan is drafted, and independent `build-reviewer`
  verifies scenario derivation (on continuing-owner `change`/`bug` work),
  actual scenario bindings, and real-boundary mutation killing on every
  delivery — so SDLC deliveries carry honest scenario-bound tests by default
  while ad-hoc scripts outside the SDLC lifecycle carry no scenario-bound test
  burden. Explicit project opt-out remains available for repositories that
  intentionally keep no test corpus.
- A complete scenario binding preserves the independently specified outcome. Tests of decisions and interactions catch failures at their owner without replaying unrelated parts of that journey.
- Binding to tech-agnostic Gherkin derived from authorized intent — with
  independent derivation review (ahead of build for features, and at independent
  build review or optional plan review for continuing-owner `change`/`bug` work)
  — removes agent discretion over what to assert, makes coverage objective and
  non-redundant, and lets the same scenarios bind to a future re-implementation
  — a migration parity oracle. The independence is in the independent review and
  approval chain, not in which species typed the sentence.
- Where the applicable language policy determines that compile-time guarantees do not justify
  agent-authored unit tests, such a test grades its own code and drifts to green-theater; functional
  tests catch the real composition failures.
- A test coupled to a real-clock margin is non-deterministic under the parallel test harness: worker
  CPU contention makes scheduling jitter unbounded, so the test flakes on code it never touched. A
  flaky test is worse than no test — it fails the shared gate on unrelated changes and erodes trust
  in the signal every other agent depends on.

## Scope

- All repositories and all behavior-changing work, in every language. Language-specific idioms,
  runners, file paths, and eligibility for internal tests are defined in the per-language testing policy.

## Enforcement

- Binding completeness — bound / unbound / duplicate / orphan against the scenario inventory — is
  enforced; bindings are expressed and checked per-language.
- Reviewers check binding completeness against the scenario inventory
  defined under `sdlc/procedure/feature-spec-authoring` and verify its structure.
- Per-language checks enforce the unit-test stance for each language.
- The reviewer judges binding honesty: does the test drive the real system for its scenario without
  mocking the thing under test.
- The test-quality review lane rejects a test that couples correctness to a real-clock margin — an
  arbitrary sleep, or a shrunk timeout raced against a real delay; the remedy is condition-based
  synchronization or a controlled clock, never a widened margin.
- The test-quality review lane enforces the synthetic-fixture boundary (rule 1).
- The test-quality review lane enforces test placement and isolation (`sdlc/policy/quality-predicate-registry`, `TQ-10`, `TQ-14`).

## Exceptions

- Language testing policies own eligibility and placement for unbound internal tests (rule 3).
