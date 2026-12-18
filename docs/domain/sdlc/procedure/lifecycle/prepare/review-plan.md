---
eval: true
description: 'Optional specialist plan review. Independently challenge an implementation-plan against approved intent, project homes, smallest working existing-path extension, and triggered specialist gates.'
visibility: local
role: plan-reviewer
parameters:
  - name: slug
    required: true
---

# Review Plan — Procedure

## Required reads

- general
- [sdlc/procedure/lifecycle/review](../review.md)
- [sdlc/policy/preparation-artifact-quality](../../../policy/preparation-artifact-quality.md)

## Goal

Optional specialist review invoked when a separate planning pass is dispatched
(or used as an independent challenge reference). Validate `implementation-plan`
against approved intent, optional architecture, project homes, and triggered
quality obligations under `sdlc/procedure/lifecycle/review` (loading
`sdlc/policy/testing` and specialist sections of
`sdlc/policy/definition-of-done-lanes` on demand for touched surfaces). For
no-PRD change and bug work, also review the plan's _Intent & scope_ as the
place where the authorized horizon and its shaping become inspectable.

## Preconditions

- `instrukt todo artifacts read {slug} implementation-plan` exists.
- The approved intent artifact resolves (see
  `sdlc/concept/approved-intent-artifact`): `prd` for a `feature`,
  `input` for a `change` or `bug`. For a `change`, the absence of a PRD is the intended
  design — do NOT treat it as a defect or raise a finding for it. A `change`
  with a seeded plan still has `input`; the seed is a technical hypothesis,
  not a replacement intent record. A missing `input` is an intent-artifact
  defect, not an approvable state.

- For a `bug`, the approved intent is `input` (the reported symptom) and a
  verified, code-grounded root cause (the causal mechanism) must be present —
  via a `diagnosis` artifact for formal planning and non-obvious bugs, or a
  concise verified root-cause statement inside the transitional continuing-owner
  build-entry `implementation-plan` itself (never `log` alone, which is excluded
  from the irreversibility sign-off preparation digest) when an obvious bug uses
  that transitional route (`sdlc/policy/preparation-artifact-quality`). The plan
  or note must derive its fix and verification from that root cause; an absent
  or unverified root cause on a `bug` is a blocker, not an approvable state.
- **Transitional continuing-owner build-entry note (`sdlc/policy/preparation-artifact-quality`):**
  when `implementation-plan` is a concise transitional build-entry note authored
  by the continuing owner (for example to activate native irreversibility
  sign-off waiting on a pre-alignment runtime), enforce every substantive
  safeguard below — independent smallest-working-extension baseline, outcome
  coverage, architectural economy, domain ownership, governing contracts,
  `referenced-paths` drift coverage, concrete one-way-door mitigation and
  rollback/recovery posture when irreversible, and verified root cause for bugs
  — without requiring formal multi-task `Delivers:` formatting or per-task
  headers.

## Steps

Use `instrukt <command> -h` for individual commands.

First read the sdlc principles that apply to this work, as listed in the `sdlc` domain rendering.

### 1. Read primary sources and construct your baseline first

**Order matters — do not read `implementation-plan` until you have established
your own independent baseline from intent and the codebase.**

1. List the slug's artifacts (`instrukt todo artifacts list {slug}`) without
   reading author design reasoning yet.
2. Read the approved intent artifact — `prd` for a `feature`, `input` for a
   `change` or `bug` (retaining `input` even when a seeded plan exists). For a
   `bug`, read `diagnosis` when present (on an obvious bug using a transitional
   continuing-owner build-entry note without a separate `diagnosis` artifact,
   verify its root-cause statement inside `implementation-plan` in item 5).
3. Inspect the codebase directly: read project architecture homes (`homes` when
   present), walk the governing-contracts entry points yourself
   (`sdlc/policy/preparation-artifact-quality`), and trace the nearest working
   comparable flow in the repository.
4. **Construct the smallest *working* extension of the existing path** that
   satisfies every approved criterion, noting what durable state or contracts
   actually need to change.
5. **Only now read the author's design and notes:** read `log` (when present,
   since it may carry the continuing owner's proposed design), optional
   `instrukt todo artifacts read {slug} architecture` (when present), and
   `instrukt todo artifacts read {slug} implementation-plan`, then inspect the
   codebase files the plan references.

Review the plan against `input` (and approved `prd`/`diagnosis`) as the
authorized basis. A seeded plan is a technical hypothesis, not authorized scope.

### 2. Substantive delivery analysis

First derive the approach from the authorized intent through the design focuses
in `sdlc/policy/preparation-artifact-quality`, then compare it with the proposed
plan. Carry material differences into the existing delivery analysis and findings
before assessing task coverage; internal consistency alone does not establish
that the chosen approach is necessary or suitable.

Structural coverage ("a task exists for this requirement") is not sufficient.
Produce a concise `Delivery analysis` section in `plan-review-findings.md`
tracing every material approved outcome (`prd` for a `feature`; each goal or
outcome stated in `input` for a `change` or `bug`) to the concrete deliverables
(file edits, config changes, migrations, or tests) in the plan that satisfy it:

1. Point to the criterion (using `@<intent-artifact>#section-header` where a
   stable header exists, or a short unambiguous label otherwise) without
   copying upstream prose walls.
2. Point to the delivering task(s) (using `@implementation-plan#task-header` or
   task identifier for a formal plan, or the concrete approach/deliverable
   section of a transitional continuing-owner build-entry note) without copying
   task prose.
3. State in one sentence how the referenced deliverables satisfy the criterion.

Prefer stable headers when referencing upstream artifacts, but never block
approval solely because an upstream intent document lacks a Markdown anchor or
because a transitional build-entry note omits formal multi-task structure
(`sdlc/policy/preparation-artifact-quality`).

Findings:

- Criterion not addressed by any task or concrete deliverable -> **Requirement-Violation** (the
  highest severity; see `sdlc/procedure/lifecycle/review` for the severity schema). A task or deliverable bearing
  the requirement's name whose body narrows the criterion is a
  Requirement-Violation regardless of whether it exists.
- Task or deliverable references criteria it does not deliver -> Critical.
- Orphan task or unrequested deliverable (no intent criterion, architecture constraint, or feature-spec scenario) -> Important (gold-plating risk).
- Task or approach contradicts the intent artifact, architecture, or in-scope feature-spec scenarios -> Critical.
- Plan verbatim-copies upstream intent text into the plan instead of
  referencing it -> Important (per `sdlc/policy/preparation-artifact-quality`:
  upstream intent is referenced, not copied).

The reviewer cannot approve the plan (or transitional build-entry note) while
any material approved outcome lacks concrete deliverables in the delivery
analysis.

### 2c. Task composition (behavioral work)

Delivery analysis traces each task to its scenario, which cannot see a collision
between two tasks that are each individually correct. Identify every pair of
tasks that changes, or newly calls into, the same function, predicate, record,
or file region. For each pair, read both task bodies together in the order the
plan applies them and state whether each still delivers its referenced scenario
after both land. A pair that does not compose is a **Critical** finding against
the plan, not against either task alone.

Where a task reuses an existing discriminator at a call site that did not
previously use it, verify the plan enumerates the complete set of inputs that
discriminator matches **at the new site**. Its correctness for existing callers
is not evidence, and a blast radius computed over the discriminator's other
callers answers a different question than the one the change raises.

### 3. Scope & size

Validate DOR Gate 2 (Scope & size). The plan must describe one coherent,
bounded delivery. It may span builder sessions only when durable task
boundaries, completed-work evidence, and an unambiguous resumption point make
continuation possible without rediscovery. Apply the splitting heuristics from
the Definition of Ready policy against the grounded implementation surface,
not just the PRD prose or counts of files and tasks.

A decomposition finding must cite concrete architectural risk, new durable
state, or blast radius and explain why internal compiling increments with early
seam proof inside `<slug>/work` (and durable resumption notes) cannot adequately
manage the delivery risk (`sdlc/policy/definition-of-ready`, Gate 2). File
count, task count, or the mere existence of separable engineering phases where
internal increments offer equivalent proof with less coordination overhead are
never sufficient grounds to force an inter-todo split.

- Plan bundles multiple unrelated independently shippable product workstreams ->
  Critical.
- Plan combines a high-risk foundational seam with speculative dependent work
  where internal compiling increments inside `<slug>/work` cannot adequately
  contain the risk and independent verification on `main` first is required ->
  Critical (naming the concrete risk that internal increments leave uncontained).

This is not auto-remediable — scope splits require the drafter, not the
reviewer. If Gate 2 fails with that evidence, mark `needs_work`.

Technical readiness conflicts remain between the preparer and reviewer. Never
route one to the human intent path or ask the human to waive a readiness gate.
Human input is required only when remediation would change the authorized
product outcome, priority, risk appetite, or invoke the explicit emergency
exception. Product expansion continues to use the intent path under §3a.

### 3a. Review intent shaping for change and bug work

When no PRD exists, independently re-run the preparation shaping questions
against `input`, `diagnosis` when present, observable product reality, and the
credible intended state. Compare that reading with the plan's _Intent & scope_.

Verify that:

- the horizon is explicit and no broader than its authority;
- technical derivation is richer than the input where safe, correct delivery
  requires it, while product and business scope remains within its authority;
- consequential inclusions and exclusions explain why they belong here and
  rest on inspectable premises or named assumptions;
- product expansion beyond the input is returned to the feature intent path
  rather than laundered through implementation planning;
- future concerns either constrain today's choice, carry a meaningful deferral
  trigger, or are absent;
- observable outcomes are established before the tasks select implementation.

For a bug, the horizon is the bug-scope clamp and its structural-ratchet
boundary (`sdlc/procedure/lifecycle/prepare/plan-draft`); §5a applies it.

Reject any consequential product or business detail that exceeds what the
input carries — a scope the plan added on its own authority.
If another reasonable implementation could satisfy the input
while omitting or varying the detail, it is unspecified; technical prudence
does not make it authorized scope.

A divergence the plan records from the input's acceptance shape — what is
delivered, what an observer experiences, what kind of thing the work produces —
is never weighed on the planner's reasoning, however grounded that reasoning
reads. It is an intent change, and intent is not the planner's to change: the
verdict is `needs_work`, and the divergence is returned to the intent path as a
single question. The reviewer's task is to notice it, not to adjudicate it. Only
a recorded divergence about mechanism — which function, module, event, or
sequence realizes an outcome the input already fixed — is the planner's HOW and
is reviewed as such.

A missing or unjustified shaping outcome is a finding under the preparation
artifact quality policy. Do not add an intent-formation lane to the delivery
review catalogue; build and commit review validate delivery against already
approved intent and must not re-litigate it.

`input` is the basis for this comparison (`sdlc/policy/todo-creation-discipline`).
If a concrete discrepancy in `input` or an unresolved human-owned choice
surfaces, record a publishable summary in findings (keeping conversation
content in the runtime per `sdlc/policy/todo-creation-discipline`) so
`todo-orchestrator` pauses only the affected work and returns it to the
originating conversation (`general/policy/human-contract`).
Additional corroborative conversation gaps follow the shared review contract.

### 4. Plan-specific quality

Apply the plan-specific quality rules from the preparation artifact quality
policy:

- Every task has a rationale explaining _why_ this approach. Task with no
  rationale -> Important. Rationale that contradicts codebase patterns or
  loaded domain specs -> Critical.
- Every task names one bounded-context owner and one architectural layer inside
  that owner. A cross-context task names the published contract and separates
  each context's local change. Missing ownership is Important; shared,
  wrong-context, host-derived, or current-placement-derived ownership is
  Critical under `sdlc/policy/domain-ownership`.
- Unless the project opts out under `sdlc/policy/testing`, each task that binds a scenario names its
  scenario-bound test. A missing binding is Important.
- Every prescribed act is executable by the role and phase receiving it, from
  the environment that role runs in. A task that schedules an act its assigned
  role cannot legally or physically perform is Critical.
- Pending documentation lives in the same `<slug>/work` worktree and is folded
  by `integrate` at delivery. No plan task may direct a worker to fold pending
  markers (`instrukt docs fold`) or commit directly on `main` — both belong
  exclusively to `integrate` -> Critical. Reading doc snippets as implementation
  input, updating or adding pending doc snippets in `<slug>/work`, binding
  in-scope feature-spec scenarios, and implementing against published contracts
  are valid `<slug>/work` work.
- Referenced file paths are explicit in the plan tasks for grounding review.
  Missing or incomplete -> Important.

### 5. Grounding

Apply the grounding rule from the preparation artifact quality policy and
outward solution anchoring (`sdlc/policy/substrate-anchoring`). Verify
plan tasks against the domain specs loaded in step 1. Plans that reference
non-existent APIs, wrong schema fields, or incorrect directory structures are
defective — the builder will discover the error at build time, wasting a
session. Where the plan introduces or modifies an external protocol, API
client, auth/OAuth flow, retry/backoff mechanism, or general-purpose machinery
an established library provides — including on a `change`
or `bug` plan where `architecture` was skipped — verify the outward assessment
of established SDKs/libraries and any grounded ADR declining one; hand-rolling
or wrapping hand-rolled protocol code without that grounding is **Critical**
(`sdlc/policy/substrate-anchoring`).

Where the plan adds or changes code that calls an outside service or runs
without a request, verify that each such caller's stated idle, per-change and
growth cost is present in its owning contract and verified against the count
(`sdlc/policy/outside-call-cost`).

Independently re-derive ownership from domain meaning and reason to change.
Do not accept the plan's chosen module, caller, adapter, runner, scheduler,
storage location, todo boundary, or adjacent pattern as ownership evidence.
Verify every consumer uses the established owner's published contract and does
not duplicate its validation, defaults, recovery, or state transitions.

Apply the ownership rule to operational prerequisites and the acts that
establish them, including one-time readiness or migration work. An upstream
clause or prior approval does not establish ownership. Check each act against
the owning context's published contract and the receiving role's authority.
Cross-context coordination may invoke that contract; a task that takes over
the other owner's decision or reimplements its mechanism is Critical under the
domain-ownership lane. An unmet prerequisite is routed through the dependency
or blocker provisions of the preparation artifact quality policy.

Where the plan changes an operation a caller waits on, verify its statement of
what each caller waits for against the code it cites: the shared resources
held, their other holders, and whether the outcome reaches the caller within
its deadline (`sdlc/policy/preparation-artifact-quality`). A
missing statement, or one the code contradicts, is a finding.

### 5a. Diagnosis validation (only when a `diagnosis` artifact is present)

Applies only when the todo carries a `diagnosis` artifact (a `bug`). **Skip this
section entirely otherwise** — it does not apply to a `feature` or `change`. This
is the gate that substitutes for a separate diagnosis review: the diagnosis is
scrutinized here, in the same pass, against the code.

Read `instrukt todo artifacts read {slug} diagnosis` — the diagnosis carries its
own evidence substrate (the reproduction, the avenues walked, the observations
recorded as re-verifiable facts) alongside its conclusion — and validate:

- **The root cause is a causal mechanism, not a located symptom.** The root-cause
  section must explain _why_ the code produces the wrong behavior, traced to where
  the bad value or state originates, with the evidence chain that grounds it. Two
  distinct failures are both Critical: a root cause that is _ungrounded_ (plausible
  but not tied to code), and one that is _code-grounded but symptom-shaped_ — it
  names where the error surfaces or is thrown, not where it originates. A relocated
  symptom is not a root cause; approving it builds the fix on an unverified premise
  (the exact "delivered yet ineffective" failure this lane exists to stop).
- **The root cause is grounded in the recorded observations.** Investigation and
  conclusion are one act by one author: the `diagnosis` records the observations
  as re-verifiable facts and the causal mechanism those observations ground. Each
  root-cause claim must trace to a recorded observation in the artifact's own
  observation record. A root cause that asserts a mechanism the recorded
  observations do not evidence is Critical: an unsubstantiated conclusion,
  regardless of how plausible it reads.
- **The plan's fix removes the cause, not the symptom.** The plan's fix tasks must
  trace to the diagnosed root cause and eliminate it. A fix that leaves the cause in
  place and handles its consequences — a fallback, default substitution, or
  workaround that masks the symptom — does not address the diagnosis and is Critical
  (the fallback-policy check in §7 still applies on top).
- **A shared-contract cause has a complete implementation denominator.** When the
  diagnosis identifies shared contract knowledge or an invariant with multiple
  implementations, independently verify that its implementation census accounts for
  every producer, entry path, and consumer within the stated system boundary. Then
  verify the plan explains every census entry: reuse the single owner, change it, or
  leave it untouched only on the diagnosis's evidence-backed independence finding.
  A missing sibling implementation is a Critical diagnosis defect; an unexplained
  census entry in the plan is a Critical derivation defect. Reviewing only the plan's
  selected `referenced-paths` is self-consistency, not completeness.
- **The plan removes the cause.** The plan's tasks remove the diagnosed root
  cause and cover the reported `input` symptom. In a project that opts into
  tests, bind the regression scenario under its testing contract.
- **Bug scope.** Verify every task against the bug-scope clamp and its
  structural-ratchet boundary (`sdlc/procedure/lifecycle/prepare/plan-draft`).
  A task outside that boundary is Critical.
- **Scenario authoring is bounded to the regression scenario.** A bug plan
  authors at most one pending feature-spec scenario — the one encoding the
  reported symptom (`sdlc/procedure/lifecycle/prepare/plan-draft`). A
  second authored scenario, or one encoding behavior beyond the reported
  symptom, is Critical. When a bindable scenario already exists, the plan binds
  it and authors none.
- **Doc reflection matches the bug default.** The single regression scenario is
  the one sanctioned snippet addition. Beyond it, a fix that restores code to
  the documented contract carries `doc_impact_none`; other new contract text in
  a bug plan is Critical unless the diagnosed cause is that the documented
  contract itself is wrong, and then only the correction of that contract.

### 5b. Structural decisions no reviewed architecture carries

When the plan makes a structural decision that no reviewed architecture
carries — in a `change` or `bug`, or in a `feature` whose architecture was
skipped — apply the grounding and divergence checks of
`sdlc/procedure/lifecycle/prepare/review-architecture` to it, the
paradigm-native alternative built before you read the plan's
(`sdlc/policy/preparation-artifact-quality`: a structural decision carries
architecture review). A plan that makes one without carrying its architecture reasoning is a
Requirement-Violation, and so is a bug plan that patches locally where its
`diagnosis` names a prescribing decision that has failed this way before.

### 6. Architectural subtraction & triggered specialist gates

Evaluate the plan whole through the five organizing lenses of
`sdlc/procedure/lifecycle/review` and load specialist sections of
`sdlc/policy/definition-of-done-lanes` only for the surfaces the plan actually
touches. Report concrete findings and concise clean-pass substance — do **not**
produce a mandatory 15-row `N/A` table or audit untouched surfaces.

Apply these key gates whenever triggered by the plan:

- **Architectural subtraction & reuse** (`code` duplication, `paradigm` reuse,
  project homes): compare the plan against the smallest *working* extension you
  constructed in Step 1 *before* reading the plan. Reject comparisons against
  obviously inadequate strawmen. Every new durable store, cursor, protocol,
  lifecycle, recovery mechanism, or dependency beyond that working extension
  must prove why an existing owner or home cannot absorb it; an unjustified
  parallel mechanism or disproportionate machinery is an Important finding (or
  Critical when duplicating an existing domain owner). Also check
  `referenced-paths` so no task re-derives or duplicates an existing cited
  symbol, and verify the plan includes an early executable thin-slice check for
  its hardest architectural assumption when the work is substantial.
- **Domain ownership** (`ownership`): map every changed rule to its domain spec
  and layer, name each cross-context contract, and reject any task that
  implements another context's rule locally. Pattern consistency in adjacent
  code cannot satisfy this gate.
- **Tests & scenario reservations:** Apply the project ruling and
  `sdlc/policy/testing` to the plan's test evidence. Verify scenario binding
  reservations via `instrukt specs coverage` and `instrukt specs reserve`
  (Discipline below).
- **Security:** Apply the shared security check
  (`sdlc/policy/definition-of-done-lanes`) where exposure, boundaries, inputs,
  authorization, or CI controls change.
- **Documentation (hard gate):** Verify prepare-authored pending snippets (or
  an explicit `doc_impact_none` / valid `doc_deferred` disposition under
  `sdlc/procedure/lifecycle/prepare/plan-draft`). A behavioral delta with
  neither a snippet update nor an explicit justification is a
  Requirement-Violation. Check owner-local scenarios, valid `doc_deferred`
  constraints (declared `after`, valid inline snippet reference, drafted
  replacement text, no nested markers), and empty companions for retiring
  snippets (`general/procedure/doc-snippet-authoring`).
- **ADR discipline (hard gate):** Any ADR scheduled or authored in `<slug>/work`
  must satisfy `general/policy/adr-discipline` (one real, contestable
  architectural fork; no design/current-state cast as ADR; no slugs or
  pre-authored undelivered ADR). Violations are Requirement-Violation.
- **Process-change governance (hard gate):** Per
  `sdlc/policy/process-change-authority`, when any task implies a behavioral
  delta to a process-layer contract, verify a current or pending process
  contract binds it with before/after guarantees and material reason; if it
  relaxes a control, verify the commit carrying the relaxation holds independent
  no-stake approval.
- **Config surface & browser/UI & Layer 3 verification boundary:** When config
  keys change, confirm key, docs, and spec coverage. Reject as **Critical** any
  `implementation-plan` that prescribes `verifier`'s Layer 3
  `verification-plan` or oracle, invents external credential requirements absent
  from Layer 1 (`project/<project>/spec/verification-substrate`), or dictates
  when `verifier` must return `BLOCKED` (`sdlc/policy/live-verification`).
- **Optional event subscriptions:** When the events module is on and new
  standing-agent documentation is proposed, verify proposed subscriptions
  against event contracts and standing-role responsibilities.

### 7. Policy compliance

Check the plan against:

- **Code quality policy**: does the plan prescribe patterns consistent with
  existing codebase conventions?
- **Testing policy**: are test expectations aligned with testing standards?
- **Fallback policy**: does the plan introduce unjustified fallback paths?
  Every fallback must be justified by UX necessity. A fallback rarely names
  itself: "hardening", "graceful degradation", "defensive default", "safety
  net", "best-effort recovery", and "tolerant parsing" are the usual aliases —
  judge the mechanism (a substitute path taken when the primary fails or input
  is bad), not the label.
- **Intelligence boundaries** (per `general/principle/intelligence-boundaries`):
  reject plan tasks that prescribe regex / classifier / scorer / auto-fixer
  code on free-text content. Patterns: hardcoded vocabulary tables;
  word-count thresholds for "is this meaningful?"; `is_*` / `should_*`
  predicates on natural language; auto-rewriters that edit agent artifacts
  to match structural rubrics; tests, replays or scores whose subject is a
  document, a prompt or a skill, run by code or by staged agent sessions. The
  defining test: would the task be
  unnecessary if the agent's briefing said the right thing? If yes, the
  task belongs in the briefing, not the plan. Critical — these accumulate
  silently and corrupt the codebase faster than coupling violations
  because every implementation looks "well-typed and narrow."

Classify each violation by the severity tiers in
`sdlc/procedure/lifecycle/review`.

**Irreversibility and mitigation check (repository todos).** Independently judge whether the grounded change path crosses a one-way door whose harm reverting a commit cannot undo (`general/principle/intelligence-boundaries`). When the recorded classification is missing or inaccurate, record or revise the irreversibility classification and evidence directly through `instrukt todo stamp` (see its help for exact flags; `general/policy/command-contract-read`), and file a finding if a classified plan omits concrete mitigation steps or rollback/recovery procedures (`general/policy/leadership`).

### 8. Preserve reviewer separation

Plan reviewers evaluate; they do not author. A plan reviewer must not edit the
`implementation-plan`, upstream prepare artifacts, documentation snippets, source
files, tests, config, or generated files. The only writes a plan reviewer owns are the complete `plan-review-findings`
artifact for every pass, the `plan_review` verdict stamp, and an attributed irreversibility classification stamp through `instrukt todo stamp` when warranted by the review.

When the plan has a localized defect, record it as a finding and stamp
`needs_work`. The plan drafter owns the corrective edit, and `todo-orchestrator`
routes the findings and follow-up re-review from the factual ledger.

### 8a. Forbidden reviewer moves

Severity tiers and verdict arithmetic are owned by
`sdlc/procedure/lifecycle/review`; this phase adds none.

- **Pre-existing-pattern dodge.** The reviewer evaluates the plan's
  resulting state, not how it differs from a prior version. If the current
  text violates a cited rule, the finding stands.
- **Uncited findings.** If you cannot name the rule, you have an opinion,
  not a finding. Drop it.
- **Severity-softening to reach approve.** Words like "minor", "cosmetic",
  or "nice to have" are demotion language. Stop, re-cite, re-evaluate.
- **Symmetry demands on a consumer spec.** A finding that asks a consumer
  context's use case to be extended to mirror an owner's rule assigns the
  owner's behavior to the artifact under review
  (`sdlc/policy/preparation-artifact-quality`: evidence does not reallocate
  ownership). Drop it; the valid finding, if any, is the restatement itself.
- **Scope-enlarging findings.** A finding cites a contract the plan's current
  text violates. A finding that prescribes functionality, instrumentation,
  provisioning paths, or subsystems beyond the approved intent artifact is not
  a finding — findings carry no authority to enlarge the horizon
  (`sdlc/policy/preparation-artifact-quality`: evidence does
  not reallocate ownership). A genuine gap in the approved intent is reported
  as exactly that, for the claimant to route to the intent's owner; it is never
  encoded as a blocking demand for the missing work.
- **Re-opening passed text.** A re-review judges the changed text and the
  resolution of the prior findings. A finding against text the prior pass
  reviewed unchanged, and could have observed then, follows the late-finding
  rule (`sdlc/procedure/lifecycle/review`); it is not appended to remediation.
  A premise the disposition records as changed is
  part of that resolution: a statement still asserting the old premise, changed
  text or not, is a finding against the incomplete carry-through
  (`sdlc/policy/preparation-artifact-quality`).

When the current implementation-plan digest differs from the prior reviewed
target, compare the retained versions with
`instrukt todo artifacts diff {slug} implementation-plan <old-digest> <new-digest>`.
The factual ledger (`instrukt todo show {slug}`) and orchestrator brief identify
the current review target; no synthetic header is required. Re-validate the
changed evidence under the shared discovery and remediation boundaries.

### 9. Write verdict

Stamp the review verdict:

```bash
instrukt todo stamp {slug} --verdict approve --phase plan_review
# or
instrukt todo stamp {slug} --verdict needs_work --phase plan_review
```

Verdict rules:

- Complete your whole-change evaluation before stamping — do not stop at the
  first blocking finding; return every genuine finding found in the pass.
- `approve` only when no Requirement-Violation, Critical or Important finding remains unresolved.
- `needs_work` when any finding in those three tiers remains unresolved.
- **Round threshold.** Plan-review counts are observed from the record
  and refuse none. The count summons no one; continuation stays with
  `todo-orchestrator` under `sdlc/procedure/lifecycle/review`. The threshold
  never changes verdict arithmetic: the reviewer writes the complete report and
  stamps `approve` only at zero unresolved findings, or `needs_work` otherwise.

Write the complete pass via `instrukt todo artifacts write {slug} plan-review-findings <content>`
before stamping, with findings classified under
`sdlc/procedure/lifecycle/review`, delivery trace, architectural-subtraction
assessment, the arithmetic verdict, and concise clean-pass evidence when no
findings remain. Then stamp the verdict; the stamp binds the current
implementation-plan and report digests.

### 10. Report

Report:

```
PLAN REVIEW: {slug}

Verdict: [APPROVE | NEEDS WORK]
Review artifact: plan-review-findings
```

## Outputs

- A complete `plan-review-findings` report for every pass.
- A verdict stamped with `instrukt todo stamp`, bound to the current implementation
  plan and report digests.

## Recovery

- If any finding remains unresolved, mark `needs_work`. `todo-orchestrator`
  routes the findings; whether another pass follows is `todo-orchestrator`'s
  continuation judgment under the shared review procedure.
- If upstream artifacts themselves are the problem (plan is correct but PRD,
  architecture, or in-scope feature specs are wrong), flag as blocker — the affected
  upstream artifact must be re-reviewed first.

## Discipline

The reservation lane is easy to skip because it has no artifact of its own: before
stamping a verdict, inspect `instrukt specs coverage` and run
`instrukt specs reserve --slug {slug} --binding <spec_id>:<UC-id>` for every scenario the plan declares it
will bind. A binding already reserved by a different in-flight slug is a
Requirement-Violation under the Test coverage lane (`sdlc/policy/definition-of-done-lanes`) —
do not approve past it.
