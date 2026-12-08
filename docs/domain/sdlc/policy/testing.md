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
2. **The scenario author and the test binder are distinct roles.** A scenario is authored and
   frozen at intake, under authorized intent, per
   `sdlc/procedure/feature-spec-authoring` — agent-authored and agent-audited, with
   independent preparation review as the check that the scenario derives from the authorized
   intent rather than from the code that will satisfy it. A later build pass binds it. A test
   is never written by the same pass that authored its scenario — that is grading one's own work and
   collapses the guarantee.

   The bug lane, which has no intake, carries one bounded exception: the
   bug's plan phase authors at most one pending regression scenario encoding exactly the reported
   symptom (see `lifecycle/prepare/plan-draft`, bug-scope clamp), and the build pass binds it — the
   author/binder separation holds across the phases. Reuse an existing scenario only when it specifies the failing situation and outcomes. A test of the internal cause alone cannot reproduce a symptom experienced by a caller. Any scenario beyond that one is invention, not
   the exception.

   **When a builder or reviewer proposes more behavior coverage**, check the existing obligations for smoke and migration fixtures, then locate the behavior:
   - the behavior is among an existing scenario's required outcomes: that scenario's one test checks
     it (rule 8);
   - it concerns the project's own decision or interaction: consider an unbound test under rules 3–6. Omit a check when the language or project does not admit it, or it adds no distinct protection;
   - it is a new user goal: that is new intent, which only the human brings
     (`general/policy/human-contract`). No agent authors it, and neither a builder nor a reviewer
     admits it alone.

   Wanting a test, or being unable to guarantee behavior without one, is never grounds for a
   scenario. A scenario added or widened inside a build pass is a review finding, not a remedy.

3. **Language and project policies govern eligibility.** An unbound internal decision or interaction test requires permission from the applicable language testing policy and must fit the project ruling. The specific migration obligation in rule 1 applies independently of permission for discretionary internal tests.

### Levels

4. **Choose the owner and the smallest real boundary that catches the failure.** Name the production mistake and the observable result it would change. Exercise a decision made from ordinary values beside the code that makes it, where the language admits unit tests. Use representative inputs for distinct risks. Skip a proposed check when the compiler, a declaration, a dependency guarantee or an existing test already supplies the same protection, or when there is no distinct credible failure worth maintaining. Required scenario, migration, smoke and live-verification evidence still applies.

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

   Every scenario a plan will bind is reserved in `<slug>/work` using pending
   markers (`planned:<slug>` or `planned-change:<slug>`), and `instrukt specs reserve`
   checks proposed bindings against on-main reservations (pending markers and
   `binding_reservations: {UC-id: todo-slug}` frontmatter). Pending markers reach
   `main` at work delivery, where delivery folding activates the contract and
   clears owned reservations once the candidate carries its attached test binding;
   the integration gate catches any concurrent cross-worktree duplicate.
   Overlapping reservations serialize through prerequisites; markers never nest.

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

### Spec structure (so scenarios have stable identity)

11. Spec structure and use-case identity are owned by
    `sdlc/procedure/feature-spec-authoring`, which applies in every project
    regardless of test authorship: scenarios live under `## Use cases`, each identified scenario
    is a `### UC-<area><n>:` subsection with exactly one fenced Gherkin block, ids are unique,
    immutable, never renumbered or reused. A
    Gherkin block not yet under a `### UC-` header is an **anonymous scenario** — the
    id-assignment backlog. Bindings reference `spec_id + UC-id`.

### Assertion craft (all languages)

12. **String content is never asserted by literal, substring, prefix, suffix, or pattern.** Three
    permitted moves: a **snapshot** of any emitted string (the snapshot is the contract); a narrow
    **non-empty guard** at boundaries where accidental erasure is the failure mode (asserts that
    something was produced, never what); and a **named-constant identity** comparison when behavior
    turns on identity (production and test import the same constant). Assert exceptions by type, not
    message text; assert states by typed/enum fields. Rendered prose that realizes a spec scenario is
    snapshot-covered at the renderer's boundary. Agent-facing advisory output — formatter
    instructions, prompts, guidance strings — is its own declaration: a snapshot of it is permitted
    but never mandated, and it is never asserted by content. A change to such prose is not a coverage
    gap; the only forbidden outcome is a content-grading assert. A bare string literal used as test
    input or fixture data is unremarkable and stays inline — it is not a magic-string violation, and
    the closed-vocabulary/constant discipline does not reach it. When a forbidden content assertion
    must be fixed, the remedy is a **snapshot** or, only when behavior turns on identity, the
    **imported production constant** — never a constant defined inside the test to hold the expected
    value. Hoisting a literal into a test-local constant is not a remedy but literal-echo;
    "extract this string into a constant" is therefore not a valid review finding against a test.
13. **Rejected as primary assertions:** logger/metric/trace calls and log text; native
    struct/model/config shapes that are not an external wire contract; calls to private helpers as evidence of behavior; constructor
    or dependency-injection wiring; mock-call echoes where the mocked thing is not an architectural
    boundary; literal-echo (rebuilding an expected value from source-visible literals); primitive
    side-effects (only that a file/record was created) with no application logic exercised;
    passthrough-only forwarding that is not itself the contract; parametrized / table-driven bodies
    (one representative input per behavioral path, one named test per path); and redundant coverage
    of the same behavior across files.
14. **One behavioral path per test.** A case is a code path, not an input row. Tests are
    deterministic, independent, and named so the name is a behavioral specification. Every test
    answers: _what real bug in our code would this catch?_ A fault inside the system — a crash mid-step,
    a timed interleaving, a staged lock or write failure — is staged only to reproduce a recorded
    occurrence or an established dangerous path (`sdlc/concept/defect-evidence`); an ordinary
    outage at the process or network line stays a valid fixture for an admitted scenario. A failure
    produced only by conditions the test itself manipulated establishes no product defect.
    Production code carries no test-only hooks that stage behavior for a test; declared
    configuration boundaries (an API address, a write fence, a clock override) are not hooks.
15. **Snapshot approval is a conscious act.** A snapshot's regression value is realized only when its
    diff is read at update time — CI never updates snapshots, so a person or agent does, and a blind
    `--snapshot-update` converts the test into theater and forfeits the guarantee. The approval is
    cheap and bounded: confirm the diff is the delta you intended, then sniff for anomalies — empty or
    missing blocks, unfilled placeholders, stale interpolations, garbled content. It does not require
    re-deriving the value from the producing code or re-reading the rules that shaped it; intent-match
    plus anomaly-sniff is the whole act. When a snapshot changes, state in the report what changed and
    why it is intended — an unexplained snapshot delta is an unreviewed one.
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

## Rationale

- Verification independence (`general/principle/verification-independence`) is
  preserved by upstream role separation — scenarios are authored and reviewed
  under authorized intent before the builder binds them — so SDLC deliveries
  carry scenario-bound tests by default while ad-hoc scripts outside the SDLC
  lifecycle carry no scenario-bound test burden. Explicit project opt-out
  remains available for repositories that intentionally keep no test corpus.
- A complete scenario binding preserves the independently specified outcome. Tests of decisions and interactions catch failures at their owner without replaying unrelated parts of that journey.
- Binding to tech-agnostic Gherkin authored upstream of the build — under authorized intent, with
  independent derivation review — removes agent discretion over what to assert, makes coverage
  objective and non-redundant, and lets the same scenarios bind to a future re-implementation — a
  migration parity oracle. The independence is in the role separation and the review chain, not in
  which species typed the sentence.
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
- Spec structure (the `## Use cases` section, well-formed unique `### UC-` ids, one Gherkin block
  per id) and binding completeness are upheld at review.
- Per-language checks enforce the unit-test stance for each language.
- The reviewer judges binding honesty: does the test drive the real system for its scenario without
  mocking the thing under test.
- The test-quality review lane rejects a test that couples correctness to a real-clock margin — an
  arbitrary sleep, or a shrunk timeout raced against a real delay; the remedy is condition-based
  synchronization or a controlled clock, never a widened margin.
- The test-quality review lane enforces the synthetic-fixture boundary (rule 1).

## Exceptions

- Language testing policies own eligibility and placement for unbound internal tests (rule 3).
