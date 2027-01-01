---
eval: true
description: The five organizing review lenses and surface-triggered specialist checks enforcing the Definition of Done across build, commit, and optional preparation reviews.
visibility: internal
---

# Review Lenses & Specialist Checks — Policy

## Rules

Review asks one primary whole-change question: **is this change a good,
economical evolution of this system in service of the authorized outcome?**
This catalog organizes that judgment into **five lenses** plus
**surface-triggered specialist checks**, defined once here and loaded on demand
by:

- `sdlc/procedure/lifecycle/review` — the shared review execution contract,
  which owns severity tiers, citation rules, consequence thresholds, and
  verdict arithmetic.
- `sdlc/procedure/lifecycle/work/review-build` and
  `sdlc/procedure/lifecycle/work/review-commits` — independent code and commit
  reviews.
- `sdlc/procedure/lifecycle/prepare/review-prd` — independent PRD and
  pending-scenario review before recording `prd_approved` on `kind: feature`.
- `sdlc/procedure/lifecycle/prepare/review-architecture` and
  `sdlc/procedure/lifecycle/prepare/review-plan` — optional specialist
  preparation reviews when invoked.

Every finding cites the contract the reviewed target violates and establishes a
material consequence under the engineering judgment hierarchy
(`sdlc/policy/code-quality`). A finding that prescribes new functionality,
instrumentation, or subsystems beyond approved intent enlarges the horizon and
is invalid (`sdlc/policy/preparation-artifact-quality`); a genuine intent gap
is reported as an investigation lead, never encoded as a blocking demand.

A project-scope testing opt-out ruling (`sdlc/policy/testing`) supersedes test
authorship checks, golden-fixture test requirements under Schema evolution
(without suspending forward migration itself), and per-criterion named-test
demands in Scope verification for that project, per
`general/policy/conflict-resolution`: reviewers judge each criterion against
the changed code and approved intent. Demanding or rewarding forbidden test
authorship violates the project ruling.

### Five organizing lenses

| Lens | Primary focus | Specialist checks loaded when triggered |
| --- | --- | --- |
| **1. Intent & Scope Fidelity** | Authorized outcomes delivered completely; nothing narrowed or dropped; no unrequested features, behavioral deltas, or policy-amplified gold-plating | § Scope verification; § Bug-fix review (`kind == "bug"`); § Doc-first paradigm check (ad-hoc commits or continuing-owner work without separate pending-doc preparation) |
| **2. Architectural Economy & Home Reuse** | Existing path and project homes reused; single bounded-context owner; smallest complete mechanism; no unjustified parallel machinery, durable state, or redundant code; outside-call cost proportionate | § Architectural economy & paradigm fit; § Domain ownership review; § Principle violation hunt (`sdlc/procedure/lifecycle/work/principle-violation-hunt`) |
| **3. Correctness & Reachable Defects** | Real bugs, boundary contracts, reachable shared-resource waits, visible error handling (no silent failures or unjustified fallbacks), type invariants, intelligence boundaries, accurate comments and boundary logging | § Code quality review; § Error handling review (`sdlc/procedure/lifecycle/work/silent-failure-audit`); § Type design review; § Intelligence-boundaries; § Comment accuracy review; § Logging review |
| **4. Security & Privacy Boundaries** | Real exposure trace across callers and outputs, secrets, input validation, injection, authorization, public-surface privacy, agent input/disclosure boundaries, CI/supply-chain integrity, clean committed config | § Security review |
| **5. Real-Boundary Proof & Contracts** | Tests catch real production mutations at real boundaries without anti-patterns; forward schema migrations and golden fixtures; doc snippets, config surfaces, and directive text accurate and clean | § Test coverage check (`sdlc/policy/quality-predicate-registry`); § Documentation and config surface check; § Doc-snippet hygiene |

### Whole-change review; surface-triggered depth

Evaluate the change whole through the five organizing lenses, and consult the
specialist check sections below **only when the changed surface triggers
them**. Report concrete findings and concise clean-pass substance for the
surfaces actually touched; silence on an untriggered surface check is normal.

### A verdict and its supporting evidence are written together

Review evidence describes the state the verdict is issued against. When a
follow-up review approves work it previously rejected, its report reflects the
resolved state of the prior findings and the remediation delta rather than
leaving contradicting unresolved findings alongside an approval.

The verdict is written by the reviewer alone. An author recording its own
approval after applying fixes — however faithfully it applied them — destroys
the one property the artifact exists to carry, which is that someone other than
the author looked.

### Every review pass leaves current, bound evidence

Every build and optional preparation review writes its complete phase-specific
report before stamping a verdict, including a clean pass. The stamp binds the
current target digest and current report digest together with the verdict,
caller session, and timestamp. An absent report, an absent binding, or a later
rewrite of either target or report leaves the verdict non-current and cannot
satisfy a review gate.

This binding proves that a versioned report existed for the reviewed target; it
does not prove the report's analysis was intellectually sound. Reviewer
separation, grounded evidence, citations, and verdict arithmetic remain
judgment gates.

### A restriction answers what it no longer covers

A diff that narrows an existing rule — removing a condition it matched, replacing
a set it read with a smaller one, or tightening the state that triggers it —
states what the rule no longer catches. This holds whether the rule is expressed
in code or in directive text, and it holds however sound the narrowing is: the
reviewer's question is not whether the change is correct but what coverage it
withdraws. A restriction whose author cannot name what it drops is reviewed as a
scope change, not as the correction it was offered as.

### Specialist check catalog

#### Scope verification

**Authority:** the intent basis the invoking procedure resolves. For a lifecycle
review it is the requirement contract — `prd` (feature) or `input` (change/bug).

The reviewed changes must satisfy the resolved authorized intent within the
named review target — nothing more, nothing less (for lifecycle work, see
`sdlc/concept/approved-intent-artifact`).

Trace every material outcome or criterion in the authorized intent to the
specific reviewed change (file, symbol, or behavior) that delivers it and,
unless the project opts out under `sdlc/policy/testing`, to its real-boundary
proof (naming the production mutation a credited test catches, or why no
additional test is warranted for an internal change). Keep the trace concise —
reference criteria by section or short label rather than copying prose walls.

Findings:

- Criterion not delivered or silently narrowed → **Requirement-Violation** (`sdlc/procedure/lifecycle/review`).
- Unless the project opts out under `sdlc/policy/testing`, the named test would pass on a broken implementation → **Requirement-Violation**.
- Unrequested feature (no criterion drives it) → **Critical**.
- Policy-amplified gold-plating — a supporting mechanism introduced for a global policy whose state, rules, or coordination grow disproportionate to any criterion in the approved intent → **Critical**. When a mechanism fails an internal consistency check, verify that the mechanism itself is warranted by approved intent before demanding further state or rules to harden its edge cases.
- For a change/bug, a behavioral delta the intent does not call for — including one introduced alongside a necessary change, or one resolving a forced decision by new behavior where established behavior or human escalation was the path → **Critical**.
- Directive text authored where the intent called only for its removal or correction → **Critical**. Replacing an instruction the intent condemned with a different instruction of the author's own devising is a behavioral delta wearing the shape of the requested edit (`general/policy/documentation-discipline`).
- Gold-plating (scope creep beyond the authorized intent) → **Important**.
- **Disproportionate architectural cost** — a new mechanism, store, cursor, protocol, dependency, or lifecycle introduced where a smaller extension of an existing path satisfies every approved criterion, or durable machinery untraceable to any authorized outcome → **Important** (or **Critical** when duplicating an existing domain owner or home). Name the smaller working alternative and the part to remove; judge by architectural consequence, not raw line count.

A reviewer cannot approve while any material required outcome lacks delivering
code or real proof.

#### Code quality review

**Authority:** `sdlc/policy/definition-of-done` on code quality, `sdlc/policy/code-quality-practices`, `sdlc/principle/design-fundamentals`.

Systematically check changed code for bugs, pattern violations, and structural anti-patterns. Read `sdlc/policy/code-quality-practices` and `sdlc/principle/design-fundamentals` before starting.

For each changed file, evaluate:

1. **Bug detection** — Logic errors, null/undefined handling, race conditions, off-by-one errors, resource leaks. Focus on code paths that can produce wrong results or crash. A race or interleaving is a finding only when it is reachable under `sdlc/concept/defect-evidence` — a recorded occurrence, a real producer whose output reaches it, or a dangerous path; an unproven interleaving is at most a nonblocking lead.
2. **Contract fidelity** — Do call sites honour the contract of the functions they call? Are preconditions met? Are return values handled correctly?
3. **Pattern violations** — Does the code follow the established patterns in adjacent code? Import conventions, error handling style, naming, module structure.
4. **Duplication** — Is logic copy-pasted where it should be extracted? Is an existing utility, or a dependency already in the lockfile, ignored?
5. **Unnecessary complexity** — Premature abstraction, over-engineering, dead code, unreachable branches, abstractions with a single consumer, and a named constant for a string with a single use (`sdlc/policy/code-quality-practices`).
6. **Language-policy ownership** — For every changed code file, load the applicable language policy and apply its rules for string ownership, closed vocabularies, typing, and tooling. Findings cite that language owner. A generic review rule never substitutes its own language construct or command.
7. **Shared-resource cost** — Where the change makes a path wait on a lock, transaction or other resource that unrelated work also holds, name those other holders and what they do while holding it, whether the wait is bounded, and whether the outcome reaches each caller within that caller's deadline. Judge it from the change, the resource's other holders in the code, and the callers the path serves. The wait is a finding only when it is reachable under `sdlc/concept/defect-evidence`.
8. **Executable logic in carriers** — In every changed file whose purpose is configuration, declaration, orchestration or convention, whatever its format, each executable body it carries — a Make recipe, a workflow run block, a build step, a hook — is a single delegation line to a script or module. Declarative content is unaffected, and a file may hold several such bodies; a body that branches, loops, computes or parses is code in the wrong place (`sdlc/policy/no-inline-logic`).

Only report findings with high confidence — quality over quantity. Each finding must name the file, line range, the specific violation, and a concrete fix.

Severity guidance:

- Bugs that produce wrong results or crash → **Critical**.
- Contract violations at boundaries → **Critical**.
- A reachable wait on a shared resource that can outlast its caller's deadline → **Critical**.
- Pattern violations that increase maintenance cost → **Important**.
- Executable logic in a carrier file → **Important**.
- Unnecessary complexity or duplication → **Important**.
- Minor style inconsistencies that do not violate a cited policy → **drop the observation; it is not a finding**.

#### Domain ownership review

**Authority:** `sdlc/policy/domain-ownership` and the project's
context map and domain specs.

For every changed behavior, invariant, state transition, validation rule, and
ubiquitous-language decision:

1. Name its single bounded-context owner from domain meaning and reason to
   change, not from caller, adapter, scheduler, runtime host, storage location,
   todo boundary, current file, or adjacent pattern.
2. Verify the implementation sits in the correct architectural layer inside
   that owner. Correct layer placement in the wrong context does not pass.
3. Verify every consumer crosses through the owner's published command, query,
   event, or type and does not restate, specialize, validate, default, recover,
   or mutate the owner's rule locally.
4. Verify cross-cutting coordinators and design surfaces own only the
   relationship, never the participating domain behavior.
5. Verify every changed spec, plan, or design states only its own context's
   rules. A contract that dictates a mechanism another context's design owns —
   which checks a gate runs, how a peer selects or authorizes — is a consumer
   restating that owner's rule in the contract layer. Code that conforms to such
   a contract carries the same defect.

Wrong-context placement, duplicated owner policy, host-as-owner reasoning, and
direct bypass of an owner's published contract are **Critical**, including when
a reviewed contract called for them. Unresolved
ownership is also Critical; reviewers do not infer an owner from existing
placement. This is semantic reviewer judgment. Mechanical dependency checks
may expose crossings, but no path-name or prose scanner determines ownership.

#### Architectural economy & paradigm fit

**Authority:** `sdlc/principle/design-fundamentals`, `sdlc/policy/backward-compatibility-hygiene`, `sdlc/policy/substrate-anchoring`, `general/principle/grounding`, `sdlc/policy/state-storage`, `sdlc/policy/code-quality`.

Assess architectural economy upfront alongside correctness — never defer
simplification, subtraction, or superseded-code removal to a late-only pass:

1. **Data flow**: Does it use the established data layer, or bypass it with inline hacks?
2. **Component reuse & subtraction**: Does it reuse and parameterize existing components instead of copy-pasting or wrapping them in single-consumer abstractions? Does it remove code, fallbacks, or unused dependencies that the change supersedes or makes redundant?
3. **Pattern consistency**: Does it follow patterns established by adjacent code?
4. **Schema evolution**: For data the project owns (persisted state, config, artifacts), does it migrate the stored shape forward, or carry a backward-compatibility branch for an old shape? The contract for owned data is forward-migration (`sdlc/policy/backward-compatibility-hygiene`: owned data migrates forward); a version-tolerance branch in domain code is the violation, not the workaround. Any change to the field set of an owned persisted or serialized model — adding a field, renaming a field, removing a field, or tightening one to required — is itself a schema change: the diff must include the forward-migration step that rewrites existing records to the new shape **and** a golden-fixture test that loads an old-shape record through the new model. A field-set change with no migration is a defect that surfaces only when a pre-change record is read back, never in the change's own tests. The trap is a rename that does not bump the schema version: affected records are already stamped at the latest version, so a version-gated `vN → vN+1` hop never runs on them — the migration must normalize them unconditionally.

5. **Structural ratchet**: Does the delivery leave the modules and seams on its
   change path no worse, and carry its ratchet disposition — a preparatory
   deepening commit, or a recorded deepening candidate with the reason for
   deferral (`sdlc/policy/definition-of-done`)? The reviewer blocks an introduced or
   worsened violation. It may challenge a deferral only by disproving its
   stated reason, never by substituting the reviewer's preferred refactor.
   Untouched debt outside the change path is never a finding.

6. **Existing path**: Before reading the change's own reasoning, establish how
   this system already reaches the same kind of outcome for a comparable case.
   Does the change take that path, or does it assemble a new mechanism beside
   it, even one whose every part reuses an existing module
   (`sdlc/policy/substrate-anchoring`)? An undeclared parallel is **Critical**. A declared
   divergence whose reason does not hold is **Important**.
   Being prescribed by a reviewed spec, plan or design does not declare a
   divergence: a parallel is declared only where its reason for leaving the
   existing path is stated, and that reason is judged here. The existing path
   includes the homes the project's architecture design names.
   The existing path can lie outside the repository: a shared repository the
   project consumes — shared workflows, presets, packages — is part of the
   system it already has, and a local mechanism reproducing one is a parallel
   to it.

   The existing path can also be an established solution outside the system
   (`sdlc/policy/substrate-anchoring`, `general/principle/grounding`): an
   external protocol, API client, auth/OAuth flow, retry/backoff mechanism, or
   general-purpose machinery an established library already provides (parsing,
   encoding, scheduling, schema generation, migrations, storage formats)
   adopts a maintained off-the-shelf SDK or library unless a grounded ADR
   (`general/policy/adr-discipline`) proves a concrete gap that adopting or
   bridging it cannot satisfy; an externally defined data or markup grammar or
   format uses a conforming implementation unless the change declares a
   project-owned subset and refuses everything outside it (or carries a
   grounded ADR). Introducing or extending a hand-built implementation outside
   those bounds with no grounded outward assessment and required ADR is an
   undeclared parallel (**Critical**);
   pre-existing hand-rolled code in the repository and local runtime choices
   provide no precedent shield. A constraint offered as the reason to diverge
   is grounded at its source like any other reason (**Important** when it does
   not hold). A reviewer checking the change against a canonical implementation
   of the same specification has already found the existing path.

7. **State placement**: Does every piece of durable state the change
   introduces, relocates or changes earn its persistence under
   `sdlc/policy/state-storage` and `sdlc/policy/substrate-anchoring`? Durable
   state with no persisted home or living inside a derived store,
   unwarranted persistence of transient, diagnostic, or IPC state (including
   durable request receipts or queues not required by approved intent), or an
   unwarranted local outbox, pre-effect intent store, shadow mirror, or
   additional database for an external handoff is **Critical**. Any other
   `sdlc/policy/state-storage` breach is **Important**.

8. **Outside call cost**: For any change that adds or modifies a caller of a
   service the project does not run, or a loop, schedule, retry or sweep that
   runs without a request, apply `sdlc/policy/outside-call-cost`: distinguish
   zero avoidable **recurring idle/polling** cost from bounded live reads on
   rare, event-driven one-shot transitions (do not force disproportionate local
   caches, cursors, or retention stores solely to eliminate an infrequent
   one-shot read). An uncounted recurring caller, an idle recurring charged
   call contradicting stated cost, or a periodic polling read replacing an
   available service event without a declared fallback is **Critical**; a
   missing cost statement for recurring/polling callers is **Important**.

9. **Verification cost** — When suites, setup or triggers change in a CI
   project, apply `sdlc/policy/ci-pipeline-conventions` across the delivery.
   From the diff and recorded evidence, check the project budget, the reason
   for each repeated heavy run and the protection retained by any move.
   A relaxation without the approval required by
   `sdlc/policy/process-change-authority` is **Critical**. Other introduced
   or worsened verification cost breaches are **Important**. Judge the
   checks at their assigned stage under the static review boundary in
   `sdlc/procedure/lifecycle/review`.

Paradigm violations with material architectural or maintenance consequence are
**Important** at minimum. An introduced or worsened violation on the change
path, superseded code left behind, copy-paste of a parameterizable component,
or single-consumer over-abstraction is Important. Bypassing the data layer,
backward-compatibility branches on owned data, or field-set changes without a
forward migration and old-shape golden-fixture test are **Critical**. Pure
style or naming preferences without a concrete maintenance consequence are
dropped under `sdlc/policy/code-quality`.

#### Principle violation hunt

**Authority:** the documented design principles (`sdlc/procedure/lifecycle/work/principle-violation-hunt`).

Systematic check of the reviewed target — changed code, preparation artifacts, or pending contracts — against documented design principles, with fallback detection as the most prominent target. Its brief carries the complete target and the intent basis, and the hunt reads beyond them wherever a principle leads.

Use the `sdlc/procedure/lifecycle/work/principle-violation-hunt` procedure for detailed hunt criteria.

**Severity baseline:** Unjustified fallback paths are **Critical**, including when named in an upstream work artifact (`general/policy/conflict-resolution`). A fallback is justified only when UX literally dies without it, documented in a code comment at the fallback site (or, in preparation, justified by that exact standard in the design).

#### Intelligence-boundaries

**Authority:** `general/principle/intelligence-boundaries`.

Find code that classifies, scores, judges, evaluates, or auto-edits free-text
content semantics — intelligence that belongs in an agent's briefing, not in code
the agent wraps. Consult `sdlc/policy/no-semantic-validators` for the detection
patterns and `sdlc/procedure/lifecycle/work/principle-violation-hunt` for the
defining test.

The lane's question is positive: list every decision the change makes about
free text and name where each executes. A judgment moved from an agent into
code is the finding. That a change removes an agent, invokes fewer agents, or
makes work "mechanical" is never a compliance argument; it is the exact shape
the principle warns against.

A contract or plan that makes documentation, a prompt or a skill the subject of
a test, a replay or a score is the same finding, whether code or staged agent
sessions would run the check (`general/principle/intelligence-boundaries`).

Code that polices agent coordination is also a **Critical** finding here
(`general/principle/trust-and-guardrails`,
`general/principle/intelligence-boundaries`): hardcoding agent role names to
gate workflow steps, inspecting live turn state or conversation transcripts to
decide coordination, embedding workflow choreography prose in CLI responses or
help, or fabricating logical provenance. Product feature specifications
(`docs/project/spec/feature/*`) that prescribe agent-to-agent coordination or
role handoffs instead of software state and observable tool behavior carry the
same **Critical** finding.

#### Security review

**Authority:** `sdlc/policy/definition-of-done` on security, `sdlc/policy/security-awareness`, `system/policy/public-surface-privacy`.

Trace any change in exposure, including the effects of directive text on
existing downstream recipients. For preparation judge the proposed path
at the artifact's level. For build and commit review follow the actual
change through its callers and outputs. For changed exposure name
the affected boundary, the protection and its basis, including what still
protects the asset after a failure. Apply the static review boundary in
`sdlc/procedure/lifecycle/review`.

Check the applicable security gates:

1. **Secrets**: No hardcoded credentials, API keys, tokens, or passwords in the diff.
2. **Sensitive data in logs**: Log statements must not emit PII, tokens, or credentials.
3. **Input validation**: User input and external data validated at boundaries.
4. **Injection**: No untrusted data interpolated into shell commands, SQL, templates, or another executable language.
5. **Authorization**: Access control checks present where required.
6. **Error messages**: Stack traces and internal paths not exposed to end users.
7. **Public-surface privacy**: Inspect changed text surfaces, introduced commit
   messages, effective author and committer identities, and intermediate changes
   semantically against `system/policy/public-surface-privacy`.
8. **Agent input and disclosure** — Follow outside content into a decision
   and information through secondary destinations. Check that authority
   and audience are preserved and legitimate delegated work remains possible
   (`system/policy/information-boundaries`).
9. **Supply chain and CI** — For a changed workflow or relied-on control,
   check third-party reference integrity, credential scope, permissions,
   recipients and what the check actually covers. Distinguish selection,
   execution and enforcement. Apply `sdlc/policy/ci-pipeline-conventions`
   and verify any relaxation follows `sdlc/policy/process-change-authority`.

Security violations are **Critical** findings. Apply the existing finding
standard to a missing obligation. A hypothetical compromise alone supplies
no defect evidence (`sdlc/concept/defect-evidence`).

#### Test coverage check

**Authority:** `sdlc/policy/definition-of-done` on testing, `sdlc/policy/testing` and the per-language testing policy.

This lane applies the atomic rejection predicates in
`sdlc/policy/quality-predicate-registry` and the doctrine in
`sdlc/policy/testing` plus the relevant per-language testing
policy. The registry owns the rejection predicate and required evidence; the
testing policies own the behavioral model and language idioms. Read and apply
both; do not re-derive or restate either here.

This check triggers whenever the change alters testable behavior, adds or modifies scenarios, or touches test files — including behavioral changes where no test files changed (omitted for pure prose or documentation edits carrying no behavioral delta). Read any changed or newly added tests directly and map each to the production behavior it claims to protect — never infer test value from file names, coverage output, or suite counts. The presence of tests is not evidence of adequate review.

Apply the policy, not a per-function reflex:

- **Coverage is the scenario inventory, not "every new function."** A coverage finding requires an **unbound feature-spec scenario this change delivers** (absent one — internal machinery or contract-defining artifacts — missing tests are not a finding).
- **Respect scenario-authorship authority and language unit-test boundaries (`sdlc/policy/testing`, `sdlc/policy/quality-predicate-registry` `TQ-10`).** Apply the scenario-authorship authority in `sdlc/policy/testing` (build passes on `kind: feature` or planner-frozen routes never add or widen scenarios; continuing-owner `change` or `bug` work may author pending scenario updates before binding their tests, with at most one symptom-exact regression scenario on a `bug`, audited here for strict derivation from authorized `input`/`diagnosis`). Adding a prohibited unit test (including one wearing a `functional` label against non-boundary internals — verify against `sdlc/concept/functional-test-boundary`) is a finding on every route.
- **Spec-delivered test specs:** every assertion from the spec-delivery commit must still exist; a removed or weakened assertion is **Critical** (diff the spec-delivery commit against the final assertions).
- **Apply `TQ-03` to placement as well as strength.** Identify the production mutation and the smallest real boundary that exposes it. For a proposed move or removal, verify the destination catches each distinct regression or identify the protection that makes the test redundant.
- **Superseded owned-data shapes (`sdlc/policy/backward-compatibility-hygiene`):** reject any test that pins an old config, artifact, or persisted-aggregate schema meant to migrate forward, even when a `TQ-11` migration and golden-fixture test already exist; schema-evolution coverage belongs in the `vN → vN+1` migration test asserting the current shape.
- **Refactor leftovers and filesystem-inventory snapshots:** reject refactor-leftover existence checks asserting a removed source path remains absent, and reject filesystem-inventory snapshots produced by walking a directory tree (assert a direct condition such as "no files written to this root" instead).
- **String-assertion exemption list:** an untouched test file on the project's string-assertion exemption list is acceptable; if the change touches a listed file, it must migrate to snapshots and be removed from the exemption list in the same change.
- **Apply `TQ-01`–`TQ-14` from `sdlc/policy/quality-predicate-registry` and the weak-test, snapshot, isolation, and reservation rules in `sdlc/policy/testing`** (including rejecting unreserved or colliding scenario bindings via `instrukt specs reserve`, placeholder/xfail spec tests, static-property meta-tests `TQ-08`, language placement breaches `TQ-10`, missing migration golden fixtures `TQ-11`, unreviewed snapshot deltas `TQ-12`, and test or hook-boundary isolation breaches `TQ-14`).
- **Browser / web UI changes without downstream live verification:** verify observable behavior independently via review browser smoke, CI browser verification, or a separate `verifier` pass per `sdlc/procedure/lifecycle/review`.

Severity guidance:

- Weakening or deleting prepare-delivered spec assertions → **Critical**.
- Unreserved or colliding scenario binding → **Requirement-Violation**.
- An unbound in-scope scenario this change delivers (absent a project opt-out) → **Important**.
- Weak test, unnameable killing mutation, `functional`-marked non-boundary unit test (**Critical** if weakening/replacing a prepare-delivered assertion), unreviewed snapshot delta, or other `TQ-01`–`TQ-14` / `sdlc/policy/testing` breach → **Important**.
- Missing browser-smoke verification on a browser/UI change carrying no downstream `verifier` pass (`HOTFIX_DEFERRED` or ad-hoc commit) → **Important**.
- Supplemental cleanup observations where a strong behavioral test already exists → **drop the observation; it is not a finding**.

#### Error handling review

**Authority:** `sdlc/policy/definition-of-done` on observability, `sdlc/procedure/lifecycle/work/silent-failure-audit`.

Audit all error handling paths in the diff for silent failures, inadequate logging, and inappropriate fallback behavior. Use the `sdlc/procedure/lifecycle/work/silent-failure-audit` procedure for the systematic approach.

Key targets:

1. **Empty catch blocks** — absolutely forbidden.
2. **Broad exception catches** — `catch (Exception)` or `except Exception` that hide unrelated errors.
3. **Log-and-continue** — logging an error but continuing execution without surfacing to the caller.
4. **Silent defaults** — returning `[]`, `None`, `0`, or fallback values on error without logging.
5. **Optional chaining abuse** — `?.` chains that silently skip operations that should fail visibly.
6. **Retry without escalation** — retry loops that exhaust attempts without informing the caller or user.

For each handler, ask: would a developer debugging this 6 months from now have enough information in the logs to find the problem?

Severity guidance:

- Silent failures (error swallowed, no log, no user feedback) → **Critical**.
- Broad catches that could mask unrelated errors → **Critical**.
- Poor error messages or missing context in logs → **Important**.
- Unjustified fallback behaviour → **Important** (or **Critical** if it masks data corruption).

#### Type design review

**Authority:** `sdlc/policy/definition-of-done` on code quality — type design.

When the diff introduces or modifies types, data models, or record structures, evaluate the type design quality.

For each type, assess:

1. **Invariant identification** — What consistency rules, valid state constraints, or relationship constraints does the type encode? Are they explicit or implicit?
2. **Encapsulation** — Are internals hidden? Can invariants be violated from outside the type?
3. **Invariant enforcement** — Are invariants checked at construction? Are all mutation points guarded? Can invalid instances be created?
4. **Usefulness** — Do the invariants prevent real bugs? Are they aligned with domain requirements?

Common anti-patterns to flag:

- Anemic domain models with no behaviour (just data bags with external logic).
- Types that expose mutable internals.
- Invariants enforced only through documentation, not code.
- Missing validation at construction boundaries.
- Types with too many responsibilities.
- **Closed vocabulary not modeled as the language-mandated closed type** — a finite set of related values remains expressible as scattered literals at production call sites instead of through its single semantic owner. The applicable language policy defines the construct. Test inputs and fixtures remain under the testing policy.
- **Invariant policed by a scanner a type could own** — an invariant enforced by an external lint, guardrail, regex, or meta-test when the language's type or schema system could make the illegal state unrepresentable. The scanner is the band-aid; the type is the fix. See the enforcement-placement order in the test-coverage lane.

Severity guidance:

- Types that allow invalid states to be constructed → **Important**.
- Closed vocabulary represented outside the applicable language's required closed type → **Important** (**Critical** when divergent inlined literals have already caused a defect).
- Invariant enforced by a lint/guard a type could make unrepresentable → **Important**.
- Exposed mutable internals on shared types → **Important**.
- Missing construction validation on boundary types → **Important**.
- Minor encapsulation improvements that do not violate a cited policy → **drop the observation; it is not a finding**.

#### Comment accuracy review

**Authority:** `sdlc/policy/definition-of-done` on documentation — comments.

Verify that comments on changed code are factually accurate, non-stale, and earn their place. A wrong comment is worse than no comment.

For each comment on changed code:

1. **Verify accuracy** — Cross-reference every claim against the actual implementation. Do described parameters, return types, and behaviour match the code?
2. **Check for staleness** — Does the comment describe the code as it was before this change, not as it is now? Stale comments after a refactor are a common source of confusion.
3. **Evaluate value** — Comments explaining "why" are valuable. Comments restating what the code obviously does are noise. Comments describing the past ("used to", "removed", "was previously") belong in git history, not in code.
4. **Flag misleading elements** — Ambiguous language, outdated references, assumptions that no longer hold, TODOs that are already done.

Severity guidance:

- Factually incorrect comments that will mislead future readers → **Important**.
- Stale comments that describe pre-change behaviour → **Important**.
- Commented-out code → **Important**.
- Redundant comments that restate obvious code → **Important**.

#### Logging review

**Authority:** `sdlc/policy/definition-of-done` on observability, `sdlc/policy/observability` (level and content) + the applicable language logging policy (mechanism).

Verify that changed code follows the observability contract and its language realization. Load both before reviewing.

Check for:

1. **Correct log levels** — every changed statement carries the level `sdlc/policy/observability` assigns to its event class. Misleveled logs pollute or hide signal.
2. **Structured format** — Log statements must use the structured fields and interpolation rules defined by the applicable language logging policy.
3. **Sensitive data** — No log statement emits what the observability policy's never-log rules exclude.
4. **Ad-hoc debug probes** — Direct standard-output calls or temporary logging added during development must be removed or converted according to the applicable language logging policy.
5. **Identifier integrity** — Identifiers appear at full value, per the observability policy.
6. **Boundary coverage** — Significant operations are observable at the points the observability policy's boundary rule names.

Severity guidance:

- Sensitive data in logs → **Critical**.
- Ad-hoc debug probes left in production code → **Important**.
- Wrong log levels that hide errors or pollute the production level → **Important**.
- Missing boundary logging for significant operations → **Important** (`sdlc/policy/definition-of-done`: logging at key boundaries is required).

#### Documentation and config surface check

**Authority:** `sdlc/policy/definition-of-done` on documentation, `sdlc/principle/documentation-first-development`.

When the delivery changes CLI subcommands, config keys, API endpoints, or user-facing behavior:

1. CLI help text updated for new/changed subcommands.
2. Configuration documentation and tooling updated if new config keys introduced or the config surface changed.
3. README or relevant docs reflect current behavior.
4. Breaking changes documented.

**Doc-snippet reflection (always, not only interface changes):** when the delivery
changes or adds a documented behavioral contract, the corresponding doc snippet
(spec / principle / policy / concept / ADR) must be updated to match — through a pending carrier
(`general/procedure/doc-snippet-authoring`) for lifecycle work, or directly for
an in-place correction. A behavioral delta whose contract snippet was not updated, with no
recorded `doc_impact_none: <reason>`, is a finding. This is the build/commit-review
backstop to preparation documentation reflection, so a forgotten snippet update
cannot reach delivery.

**No account- or installation-specific literals in committed configuration
(every diff that changes a committed configuration or declaration file):** a committed configuration or declaration file carries
only what holds for everyone who clones the repository. A value that belongs to
one account, organization, installation or machine — an account, App,
installation or repository identity, an owning company or person, a host, a
path, a credential — is authored as a whole environment reference
(`${NAME}` or `${NAME:-default}`), with the value in that installation's
environment. Such a literal in a committed configuration file is **Critical**,
whoever wrote it and whatever the delivery's subject: a fork or another
installation inherits it as if it were its own.

**Worktree doc boundary (build reviews):** pending documentation and code share
the todo's single `<slug>/work` worktree, so pending snippet edits under
`docs/**` in `<slug>/work` are in jurisdiction and reviewed under the doc
checks below (including `Doc-snippet hygiene`). Folding pending markers
(`instrukt docs fold`) or committing directly on `main` remains strictly out of
jurisdiction (**Critical**) — both belong exclusively to `integrate` at delivery.
A continuing engineering owner updates pending docs in `<slug>/work` directly
within approved intent; a delegated `builder` discovering an unexpected
contract need surfaces it rather than silently altering approved scope.

Missing documentation updates are **Important** findings. Missing config surface updates are **Critical** (agents depend on accurate config specs).

#### Doc-snippet hygiene

**Authority:** `general/principle/intent-first-documentation` + `general/principle/agent-boundaries` (company/platform and role boundaries) + `general/policy/adr-discipline` + `general/policy/snippet-value-contract` (every anti-pattern it names, not Narration alone) + `general/policy/referencing-doc-snippets` (citation form) + `general/policy/agent-facing-text` (reader framing) + `sdlc/policy/process-change-authority` + `sdlc/policy/language-policy-ownership`.

Conditional lane — fires whenever the diff touches a `docs/**` snippet,
company home knowledge (a company repository's project snippets and their
index), **or any
directive-text surface** (below).
The DoD docs lane above checks that docs _exist and reflect the change_; this
lane checks that the changed prose is _clean_ and _the author's to write_. A
snippet or company knowledge body states present-tense intent, facts, or
contract — nothing else. This is a reviewer judgment, not an automated grader:
code that scores free-text prose quality would itself violate
`general/principle/intelligence-boundaries`, so the reviewer reads the prose and applies
the rule. Tooling may **route** a diff into this lane by locating changed string
literals on the surfaces named below; it never grades what those literals say.

**Scope.** Audit the **changed regions** (added/modified lines and their enclosing
section), the snippet's **frontmatter**, and any **newly-added or delivered**
planned block (`&lt;!-- planned:slug --&gt;`), planned-change block
(`&lt;!-- planned-change:slug --&gt;`), or companion (`<stem>.<slug>.md`). For
company home knowledge — including purely descriptive documents or index-only
changes — audit the changed regions and frontmatter under the full
`general/policy/snippet-value-contract` (including Narration),
`general/policy/agent-facing-text`, and `general/principle/agent-boundaries`
checks. Do NOT
re-audit unrelated regions of a snippet the diff merely touched elsewhere —
pre-existing narration outside the change is not this change's finding. A
delivered planned, planned-change, or companion body is fully in scope, because
delivery touches it.

**Skill-body boundary check.** When the diff changes a body selected for skill
publication, its selection, or its export/reference-handling contract, apply
the self-contained reference boundary in
`general/policy/referencing-doc-snippets`. Inspect the complete declared authored
body, its selected documents and their transitive prerequisites, as well as the
intended skill content. Confirm that documentation references remain within the
body's own skill and judge whether its instructions provide the specialised knowledge
needed to execute the work. An outside reference or prerequisite, or a
rendering that conceals a missing instruction, is
**Important**. Report the affected body and closure evidence. Structural checks
cover declared references; prose completeness is reviewer judgment here.

**Agent-boundaries check.** When the diff touches company home knowledge (a
company repository's `docs/project/` snippets or `docs/project/index.yaml`) or
company-facing shared doctrine (shared instructions published into company
skills), apply `general/principle/agent-boundaries`:
- **Company home knowledge:** Guard against good-faith authoring drift that
  would mis-steer that company's own agents (cloud and host agents alike).
  Reject prose or index changes that: (1) direct one company agent to assume
  another role's responsibility (such as telling a cloud agent to perform
  host/software work or telling an operations agent to write code); (2) embed
  surface-specific UI or client mechanics (such as app-specific panels,
  artifacts, or single-client formatting) into shared company documents;
  (3) duplicate tool or service usage mechanics owned by separate domain
  skills rather than recording company-specific choices; (4) add behavioral
  prompt-tuning overrides aimed at altering standing agent conduct; or
  (5) promote live operational state or bulky catalogs into baseline `expanded`
  knowledge.
- **Company-facing shared doctrine:** Enforce the hard company/platform wall —
  reject platform internals, host paths, platform CLI tooling, shared doctrine
  collection names, or routes to alter platform or domain instructions from the
  company side.

A breach of the company/platform wall or a directive steering an agent past its
role or permission boundary is **Critical**; other boundary drift in company
home knowledge is **Important**.

**Visibility classification check.** When the diff adds or changes any snippet
under `docs/**` (including company home knowledge), confirm its `visibility`
(`local`, `internal` default, or `public`) against `general/policy/artifact-scope`
(voice decides `public`, source test, never-public list, split mixed snippets
with stricter level winning until split, `local` vs `internal`, more private
when unsure, and visibility closure). Raising a snippet to `public` is confirmed
by independent review here and requires no separate human approval once a
company's public line is established. A snippet exposing never-public or internal
material as `public`, or computer-only operational material to published skills
as `internal`, is **Critical**; an ambiguous or unsplit mixed snippet is
**Important**. This is semantic reviewer judgment, never a type validator
(`general/principle/intelligence-boundaries`).

**Use-case changes.** Apply `sdlc/procedure/feature-spec-authoring` to each
changed representation, including a retirement. Verify the retained stakeholder
outcome or necessary invariant at its actual owner, together with affected
identities, references, acceptance bindings and pending contracts. Preserving a
requirement does not mean copying implementation traces into prose
(`general/policy/snippet-value-contract`).

**Co-tenant edits.** A diff may change a region enclosed by a different slug's
pending marker — a structural fact tooling may route on. Judge which edit it is.
_Aligning_ that slug's text with its own moved intent is legitimate: read that
slug's intent artifact and the diff, and ask only whether the edit preserves that
intent. Not its code, not its plan in full. _Superseding_ it — the changed text
becomes false when the editing slug delivers — must be attributable to the
editing slug and must not land ahead of it; an unattributed supersession folds
with the owning slug and ships a change its own review never saw.

**Directive-text surfaces.** Agent-facing directive text lives outside `docs/**`
as often as inside it, so this lane's trigger is the content, not the path. A
directive-text surface is any string a run of the system prints or hands to a
reader that names a next move: build-target and script output (`Makefile`,
`tools/**`), CLI help and error text, printed gate and guidance blocks, command
bodies, and dispatched-worker briefs. `general/policy/documentation-discipline`
owns the directive-versus-descriptive cut; apply it rather than re-deriving one.
On these surfaces the narration anti-patterns below do not apply — they are
snippet-body rules — and three checks do:

- **Authorization.** The changed directive text is one the approved intent called
  for. Text authored where the intent called only for removal or correction is
  the `scope` lane's finding (below), raised there.
- **Process-change.** Directive text that alters a process-layer behavioral
  contract is governed by `sdlc/policy/process-change-authority`:
  verify the agent-owned mechanism is covered by a current or pending contract
  and independently reviewed, and classify only its underlying consequence
  under `general/policy/human-contract`.
- **Reader framing.** The changed text states the reality wanted from the role
  its load path reaches (`general/policy/agent-facing-text`). Text that names
  acts that role excludes is this check's finding, unless it is that policy's
  counter for an act the reader is already invited to take.

**Behavior-correction check.** When the change corrects what agents did (its
commit body names the occurrence, `general/policy/documentation-discipline`),
the reviewer follows every text the acting agent reads at that moment — the
snippets its load path reaches, the help and prompts of the command it runs,
the briefs and runtime values it receives — and confirms that path now leads to
the corrected behavior. A statement still steering the old behavior, including
one the diff left beside its new text, is **Important** unless the change names
it as code carried by the todo that delivers it. Checking the diff against its
own description does not satisfy this check.

**How the instruction reaches the reader.** Trace the changed instruction
from each affected entry to the decision it governs. Check what the reader
actually receives, including callers, required reads, compressed instructions
and affected skills. A reference helps only if the reader reaches it in time.
For a route removed or narrowed, establish what still delivers the work.

Apply `general/procedure/index-curation` to every activation cue the change
adds, changes or relies on, even if its frontmatter stayed the same.
Independently identify a concrete occasion that calls for the operation,
a nearby one that does not and what existing routes would miss. A needless
or overbroad cue, or a required instruction that fails to reach its reader,
is **Important** unless the consequence warrants a higher severity. State
the affected reader and consequence. For a clean result, briefly show how
the reader gets there and why any such cue is necessary.

**Procedure composition check.** For a new or changed procedure, apply
`general/procedure/procedure-composition` even when configuration alone
selects it. Compare the requested outcome with the shared work available.
Flag copied steps and unnecessary local procedures as **Important**. Check
that the acting agent reaches the local decisions and retains the shared
safeguards within its authority.

When a changed procedure carries root
frontmatter, or its subscriptions or Required reads changed, the reviewer reads
the frontmatter of every other procedure in the corpus, pending ones included,
and applies what `general/procedure/procedure-composition` requires of a
procedure a session is started into:
its role is declared by no other procedure, an event or trigger whose
responsibility a standing role already carries is a route in that role's entry
procedure, and none of its own sub-procedures is a Required read. Each finding
is **Important**. The check reads across todos because each delivery's own
review sees only its own procedure.

**Frontmatter liveness check.** `delivered_by` is authorship provenance, not a
dispatch gate. The reviewer checks frontmatter shape and stale delivered
relationships against `general/spec/snippet-authoring-schema`:
a known slug whose todo is already delivered is a finding, because delivery
should have folded it. A slug absent from the local todo store is not a finding:
each computer's work record holds only the todos created on it, so a git-carried pending snippet can name work this computer's record does not hold.
Do not use `instrukt todo show <slug>` 404 as evidence that a pending snippet is
undeliverable.

**Project extension-point check.** For each changed general procedure, ask the
authoring rule's question (`general/procedure/index-curation`): does
this procedure have to behave differently per project? If it does, it declares
a named extension point with its purpose, carries no project-specific content,
and reports when a run finds no project fill. For each changed project fill,
check that it uses a declared name and is listed in `docs/project/index.yaml`:
in `listed` when only that procedure needs it, in `expanded` only when every
agent in the project needs it on every run. Check the other end of every
affected declaration or fill.

**Companion re-sync check.** When a commit edits a live parent `<stem>.md` and
a non-empty pending companion `<stem>.<slug>.md` exists, the reviewer reads
both the parent diff and the companion. The commit is flagged unless the
companion is re-synced in the same change or the diff records a deliberate
coordination decision. An empty companion retires its parent and carries no
body to re-sync. This is reviewer judgment over the changed files, not an
automated free-text grader.

**Process-change check.** When changed prose alters a process-layer behavioral
contract, apply `sdlc/policy/process-change-authority`: verify
the before/after guarantee and material reason are recorded, the mechanism is
covered by the changed contract, and ordinary independent review applies. A
control relaxation additionally requires explicit approval from a reviewer
with no stake in the work it unblocks. Return to the human only for an
underlying consequence in the closed human lane; asking for human approval of
the mechanism is itself a finding. Descriptive edits that preserve behavior do
not trigger this check.

**Language-owner check.** When changed generic sdlc prose or an
agent-executable example prescribes syntax, a type construct, library, runner,
marker, filename, compiler capability, checker, or exact command, flag it as
wrong-owner placement unless comparison or routing is the snippet's subject.
The concrete rule belongs in the applicable language policy and the generic
surface references that owner. Judge the meaning; do not build or rely on a
keyword scanner.

**Snippet command check.** For every changed snippet region (`docs/**`), verify
that CLI commands sit inside backticks or fenced code blocks
(`general/spec/snippet-authoring-schema`). For changed regions in shared
doctrine (`docs/system/`, `docs/domain/**`), additionally verify compliance
with the shared-doctrine command rules in
`general/policy/snippet-value-contract`.

For each changed snippet region (and any `index.yaml` or expanded-closure diff that promotes a snippet into an ambient set), verify compliance with `general/policy/snippet-value-contract`, `general/policy/referencing-doc-snippets`, `general/policy/agent-facing-text`, and (for `docs/project/adr/**`) `general/policy/adr-discipline` / `general/procedure/adr-authoring`:

- **Anti-patterns owned by `general/policy/snippet-value-contract`:** Narration (history, stray rationale, inline provenance/slug, future framing), Restatement, Value-copying, Duplication (open every newly added or changed citation and verify its gist against the actual owner — never ask a consumer spec to elaborate another context's rule; delete or point once), Section echo, Layer bleed, Manual in the always-on set (triggered by `index.yaml` or expanded-closure promotions even when the snippet body is untouched), and Prohibition priming (`general/policy/agent-facing-text`).
- **ADR contract (`general/policy/adr-discipline`):** reject forward ADR references, work/slug/`delivered_by`/companion references in an ADR, and non-atomic or sharded ADRs.

Severity guidance:

- **Critical:** delivered planned/companion body retaining future-framing or slug; forward ADR reference or work reference in an ADR; language-specific directive in a generic snippet conflicting with or bypassing the language owner.
- **Important:** any introduced or left-uncorrected `snippet-value-contract` anti-pattern in a changed region (narration, duplication/misrepresented citation, consumer restatement, section echo, layer bleed, manual-in-always-on-set, restatement, value-copying, value-test failure, prohibition priming), unsynced pending companion, non-atomic/sharded ADR, CLI command outside code span/fence, shared-doctrine command violation, or non-conflicting language directive in a generic snippet — excluding the **Critical** cases above and untouched pre-existing narration below.
- **Drop (not a finding):** pre-existing narration in an untouched region (the sweep owns it, not this review).

#### Doc-first paradigm check

**Authority:** `sdlc/policy/todo-creation-discipline` and `general/policy/documentation-discipline`.

Conditional lane. Triggers for an ad-hoc commit review with no prepare artifacts, or for a continuing-owner lifecycle review where no separate preparation pass authored pending docs; when a todo's preparation pass already authored pending docs on `<slug>/work`, the Documentation and Doc-hygiene lanes assess them directly and this lane verifies no contract delta was missed.

For an ad-hoc commit review, establish whether the work qualified for its execution route under the intake contract. Commit size, file count and absence of prepare artifacts do not establish a violation.

Apply documentation obligations under `general/policy/documentation-discipline`; the documentation and doc-hygiene lanes assess their satisfaction. Ad-hoc delivery alone creates no feature-spec obligation, and global doctrine receives no use case.

A routing or documentation finding must satisfy the validity and closure rules in `sdlc/procedure/lifecycle/review`. Acknowledging or deferring a valid unresolved finding does not close it.

#### Bug-fix review

**Authority:** `sdlc/policy/definition-of-done` on testing, `sdlc/procedure/lifecycle/prepare/diagnose`, `sdlc/policy/peer-invocation`. Conditional check — fires when `kind == "bug"`.

When `kind == "bug"`, the `input` artifact is the bug report and the intent source (no `prd`),
sharpened by the `diagnosis` root cause. Verify:

1. Fix addresses the evidenced concern in `input`. Independently separate the
   failure from its handling (`sdlc/procedure/lifecycle/prepare/diagnose`, step 2)
   in the established cause, then verify that the delivered behavior satisfies that concern under the diagnosed conditions.
   A recorded disposition or named follow-up does not establish delivery.
2. Root cause analysis is sound, and the cause was challenged where it had to be.
   A `diagnosis` records its independent peer's challenge, and the evidence
   recorded there answers each objection; the recorded peer session is the
   source to check it against. A bug without a `diagnosis` has a directly
   visible cause (`sdlc/procedure/lifecycle/prepare/diagnose`, Preconditions).
   A fix resting on an unchallenged
   diagnosis, an unanswered objection, or an undiagnosed cause that is not
   directly visible is an **Important** finding, closed by completing the
   diagnosis and its challenge.
3. Fix is minimal and targeted: the smallest change that removes the diagnosed
   mechanism where the diagnosis places it — the reproducing site and, for a
   shared-contract root, every affected site it records — plus a scenario-bound
   regression test unless the project opts out of test authorship — and **nothing
   else**. A delta that removes no part of the cause — guards against causes no
   diagnosis has established, extra validation layers, defensive defaults,
   fallbacks, adjacent refactors, new capability — is a **Critical** scope
   finding, even when the approved plan contains it: for a bug, `input` +
   `diagnosis` outrank the plan as scope authority. A family site outside
   that boundary owes nothing in this delivery (`sdlc/concept/defect-evidence`,
   family site).
4. Investigation and documentation sections are complete.
5. Unless the project opts out of test authorship, a reproduction test exists before
   the fix, binding either a pre-existing scenario or the single regression
   scenario authored for this symptom before binding its test (by the continuing owner, or
   by an optional plan phase; `sdlc/policy/testing`: the bug-lane exception). A contract-defining artifact with no bindable scenario
   needs no test (`sdlc/policy/testing`: a
   contract-defining artifact is its own spec).
6. The reproduction test passes after the fix when item 5 requires one.
7. No scenario beyond the single regression scenario was authored, and beyond that scenario no new
   contract text shipped unless the diagnosed cause is a wrong documented contract — a fix that
   restores documented behavior carries `doc_impact_none`.

Missing reproduction test for a bug fix is a **Critical** finding whenever
test authorship applies (absent a project opt-out) and a bindable scenario
exists. Demanding a test under a no-tests ruling or for a fix that is itself a
declaration is the error, not the missing test.
All other review lanes still apply.

**Record-drift exception to item 2.** "Root cause analysis is sound" is not
Critical when all three hold at once:

1. The delivered code already satisfies every criterion in `input` — Scope
   verification is clean, nothing is left to build.
2. The only defect is that `diagnosis`/`investigation`/`implementation-plan`
   describe stale reality — a factual claim about what already happened (a
   root cause, a "this passes at HEAD" claim), not a wrong claim about what
   should have been built. Nothing about the approach was wrong.
3. Correcting the record implies no new functional or business decision — a
   rewrite of a description, not a re-derivation of intent.

When all three hold, the discrepancy is not Critical, does not force `REQUEST
CHANGES`, and its remedy is not kickback — record it as a `log` entry on the
todo instead: a factual note, never a
substitute for a real finding. Fail any one condition and this is a normal
finding at full severity: a root cause that is actually wrong — even when the
shipped fix happens to pass — does not qualify, nor does a fix that took a
wrong approach and merely happens to work. This is a narrow, checkable
exception for when delivery is already correct and only the trailing record is
wrong about it, not a general softening of root-cause rigor.

## Rationale

Review quality comes from answering whether a change is a sound, economical
evolution of the system, checking architectural economy upfront alongside
correctness. Organizing the catalog into five lenses with surface-triggered
specialist reference checks keeps every hard invariant intact while focusing
reviewer attention on real architectural cost, reachable defects, ownership,
security, and proof.

Separating investigators remains useful when a change is larger than one
reviewer can hold whole; on a change one reviewer holds whole, focused whole-
change inspection catches cross-file interactions that fragmented checklists
miss.

Defining the lenses and specialist checks once here prevents drift between
build review, commit review, PRD review, and optional preparation reviews, and
keeps each check anchored to its owning Definition of Done gate or requirement
contract.

Every check asks whether a change is right, and a narrowing can be right at every
step while the rule it lands on ends up catching nothing. Correctness is
evaluated per claim; coverage is a property of the whole rule, and no per-claim
check reads it. That is why a narrowing arrives as its most persuasive form — a
fact correction, a field-name fix, a false premise removed — and passes review on
the strength of being true. Asking what a restriction withdraws is the only
question that reads the rule rather than the claim, and it costs one sentence
from an author who already knows the answer.

## Scope

Applies to build reviews, commit reviews, PRD reviews, and optional preparation reviews.

## Enforcement

Reviewers use this catalog as the lane inventory. Procedure snippets own execution
mechanics, verdict arithmetic, and report shape.

## Exceptions

None.
