---
eval: true
description: 'Hunt for code, preparation artifacts, or pending contracts that violate documented design principles. Surface structural issues that a surface review would miss.'
visibility: internal
---

# Principle Violation Hunt — Procedure

## Goal

Hunt for code, preparation artifacts, or pending contracts that violate documented design principles. Surface structural issues — silent degradation, coupling violations, responsibility sprawl — that a surface-level review would miss.

## Preconditions

- The reviewed target is available (changed files in a diff or worktree, or preparation artifacts and pending contracts).
- The reviewer has loaded `sdlc/principle/design-fundamentals` for anti-pattern vocabulary.

## Steps

Work through each applicable category below against the reviewed target. For each violation found, report: location (file:line or artifact section), severity, principle violated, and what the target should do instead.

### 1. Fallback & Silent Degradation (Critical focus)

This is the highest-priority category. Unjustified fallbacks are **Critical** findings, including when named in an upstream work artifact (`general/policy/conflict-resolution`).

**Patterns to detect:**

- **Return-default on failure** — `return []`, `return None`, `return {}`, `return first_match` where the caller expects valid data and failure would be more correct.
- **Lookup with fallback resolution** — A function that looks up X, fails, then silently tries a different lookup path and returns that instead. The caller believes it got X; it got Y.
- **Broad exception catches** — `except Exception`, `except BaseException`, bare `except:`, `catch (Error)`, `catch (*)`. These hide unexpected failures behind expected-error handling.
- **Log-and-continue** — Catching an error, logging it, and continuing execution without surfacing the failure to the caller.
- **Silent default substitution** — A function receives `None` or missing data for a required parameter and substitutes a default instead of raising.

**Severity:** Critical unless justified by the standard below — documented in a code comment at the fallback site, or in the design during preparation.

**Justification standard:** "The user experience literally dies without this fallback" — convenience, robustness-theater, and "just in case" are not justification. A code comment (or the design during preparation) must explain the specific UX failure that the fallback prevents.

**Aliases:** A fallback rarely names itself. "Hardening", "graceful degradation", "defensive default", "safety net", "best-effort recovery", and "tolerant parsing" are the usual labels — judge the mechanism (a substitute path taken when the primary fails or input is bad), not the label. A renamed fallback is still a fallback and carries the same severity.

### 2. Fail Fast

- Defensive checks deep inside trusted code paths (validate at boundaries, trust within).
- Preconditions that silently pass instead of asserting.
- Functions that accept invalid input and attempt to "make it work" instead of rejecting.

**Severity:** Important.

### 3. Dependency Inversion (DIP)

- Core modules importing from adapter packages.
- Adapter-type branching in core code (`if adapter == "<adapter-kind>"`).
- High-level modules depending on low-level implementation details.

**Severity:** Critical at architectural boundaries, Important elsewhere.

### 3a. Domain Ownership

- A domain rule implemented in the caller, adapter, scheduler, runner, shared
  utility, persistence host, or current file instead of the context that owns
  its meaning and reason to change.
- A consumer restating, specializing, validating, defaulting, recovering, or
  mutating policy that belongs to another context.
- Correct architectural-layer placement inside the wrong bounded context.
- A cross-cutting coordinator, design surface, or shared module becoming the
  sole home of a participating context's invariant.
- A direct dependency that bypasses the owner's published command, query,
  event, or type.

**Severity:** Critical. Existing placement and adjacent pattern consistency do
not mitigate wrong ownership; they may be the defect being repeated.

### 4. Coupling & Law of Demeter

- Multi-dot chains reaching through object internals (`a.b.c.d`).
- God object dependencies — many modules importing the same mutable singleton.
- A module that breaks when an unrelated module changes.

**Severity:** Important for deep chains, Critical for god-object patterns.

### 5. Single Responsibility (SRP)

- Functions doing multiple unrelated things (description requires "and").
- Classes accumulating responsibilities beyond their original purpose.
- Modules mixing domain concerns (e.g., business logic and transport).

**Severity:** Important.

### 6. YAGNI / KISS

- Premature abstractions — base class/interface/utility for a pattern that occurs once.
- Configurability for a single consumer.
- Generic factories or dispatch tables where a direct call or simple conditional works.

**Severity:** Important. The hunt only flags premature abstractions, single-consumer
configurability, and accidental complexity that violates KISS or YAGNI — those are
real maintainability concerns. If the observation cannot be tied to a cited
principle, drop it; it is not a finding.

### 7. Encapsulation

- External code directly reading/writing internal state or private fields.
- Anemic domain models — objects that are data bags with all logic in external functions.
- State mutations without validation (e.g., `session.status = "active"` instead of `session.activate()`).

**Severity:** Important.

### 8. Immutability

- Functions mutating their input arguments.
- Shared mutable state accessed by multiple callers or coroutines.
- Mutable records passed across module boundaries.

**Severity:** Important for shared state mutation. Local mutation that does not
violate the immutability-preference policy is not a finding — drop the observation.

### 9. Intelligence in the wrong layer

Per `general/principle/intelligence-boundaries`. Code performing classification,
scoring, judgment, evaluation, or auto-editing of content semantics — work
the agent layer should do.

Patterns to detect:

- Hardcoded vocabulary tables for content categorization (`_ACK_*`,
  `_KEYWORDS`, `_HINTS`, `_PHRASES`).
- Regex on free text driving semantic decisions ("is this meaningful?",
  "is this an ack?", "is this idle chatter?").
- Word-count thresholds for "is this important?" / "is this actionable?".
- Predicates on natural language: `is_meaningful`, `should_emit`,
  `is_actionable`, `is_ack`, `classify_*` on free-text payloads.
- Auto-fixers that rewrite agent artifacts to match structural rubrics
  (regex section-header grading then regex-driven section insertion).
- Structural-rubric grading via regex on document headers / formatting
  ("documents with `## Goal` and `## Acceptance` score higher").
- A test, replay or score whose subject is a document, a prompt or a skill,
  whether code or staged agent sessions run it.
- Tool or ledger code that polices agent coordination
  (`general/principle/trust-and-guardrails`,
  `general/principle/intelligence-boundaries`): hardcoding agent role names to
  gate workflow steps, inspecting live turn state or conversation transcripts to
  decide coordination, embedding workflow choreography prose in CLI responses or
  help, or fabricating logical provenance (such as equating a mechanical writer
  identity with the human's originating conversation).
- Product feature specifications (`docs/project/spec/feature/*`) that encode
  agent-to-agent coordination or role handoffs instead of software state and
  observable tool behavior.

**Severity: Critical.** This pattern accumulates and corrupts the codebase
faster than coupling violations because every implementation looks
"well-typed and narrow." The defining test: would this code be unnecessary
if the agent's briefing said the right thing? If yes, it's policy in the
wrong layer.

### 10. Enforcement in the wrong layer

A structural invariant policed by a lint, guardrail, regex, or meta-test that
a type or schema could make **unrepresentable**. The fix is to move the
invariant up to the strongest layer that can express it (see the
enforcement-placement order of the test coverage lane in
`sdlc/policy/definition-of-done-lanes`),
not to add the scanner.

Patterns to detect:

- A closed or finite vocabulary modeled through permissive aliases and scattered
  constants instead of the closed type mandated by the applicable language
  policy, followed by a lint that forbids the literals the representation permits.
- A runtime assertion, source scan, or custom lint guard that re-checks a property
  a required parameter, nominal type, or closed type would reject statically.
- Domain vocabulary (the allowed values, the canonical module path) hard-coded
  into a generic tooling/lint script rather than owned by the domain type.

**The defining test:** would this lint/guard/test be unnecessary if the type
made the illegal state impossible to write? If yes, the enforcement is in the
wrong layer — the type is the fix, the scanner is the band-aid.

**Severity:** Important — **Critical** when the scanner has been added in place
of a type the applicable language policy already mandates.


### 11. Identity used as a mechanism gate or guessed

Identity on a record never gates a mechanism
(`general/concept/lineage-vs-authorship`).

Patterns to detect:

- A mechanism refuses, holds or degrades because an identity or session is absent.
- A mechanism guesses or substitutes an identity when none is resolvable.

**Severity:** Important.

### 12. Hand-rolled external protocol or infrastructure without outward grounding

Per `sdlc/policy/substrate-anchoring`, `general/principle/grounding`, and
`general/policy/adr-discipline`. External protocols, API clients, auth/OAuth
flows, retry/backoff mechanisms, and general-purpose machinery an established
library already provides (parsing, encoding, scheduling, schema generation,
migrations, storage formats) adopt a maintained off-the-shelf SDK or library
unless a grounded ADR proves a concrete gap; a dependency already in the
lockfile is adopted before anything is built beside it; serving the provider
side of a protocol is new infrastructure the approved intent names explicitly; externally defined data or
markup grammars and formats use a conforming implementation unless the change
declares a project-owned subset and refuses all inputs outside it (or carries a
grounded ADR).

Patterns to detect:

- Hand-rolled client, protocol, auth/OAuth, retry/backoff, or general-purpose
  machinery introduced or extended where an established SDK or library exists,
  or beside a lockfile dependency that already provides it, without an outward
  assessment and grounded ADR (a "subset" claim never exempts a protocol, API,
  auth/OAuth, or retry client from ADR grounding).
- Hand-rolled parser or formatter for an externally defined grammar/format that
  neither adopts a conforming implementation nor declares and enforces a strict
  project-owned subset (or carries a grounded ADR).
- Wrapping or extending pre-existing hand-rolled protocol code, or citing a
  local runtime choice (such as a synchronous-only I/O stack) as the reason to
  skip adopting the maintained ecosystem SDK.

**Severity:** Critical — active in both plan review (including `change` and
`bug` plans where `architecture` is skipped) and build or commit review.
Pre-existing hand-rolled code in the repository supplies no precedent shield.

## Outputs

- Issue list per category with severity, location, principle violated, and remediation guidance.
- Unjustified fallbacks are always escalated to Critical in the review findings.

## Recovery

- If scope is too large for a single pass, prioritize by blast radius: fallback/silent-degradation first, then DIP violations, then the rest.
- If a pattern is ambiguous (could be justified), flag it as Important with a note requesting explicit justification.
