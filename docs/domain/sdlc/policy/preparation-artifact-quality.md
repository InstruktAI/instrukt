---
eval: true
description: 'Quality rules for preparation artifacts (PRD, architecture, and plans). Shared by creators and reviewers.'
visibility: internal
---

# Preparation Artifact Quality — Policy

## Required reads

- [sdlc/policy/domain-ownership](domain-ownership.md)

## Rules

### Referencing upstream intent

Downstream artifacts reference upstream intent — they do not copy it.
Architecture, plans, and reviews point at the upstream source by
artifact path and markdown section header. The reference IS the contract; the
upstream artifact is the single source of truth for its own text.

- Reference form: `@{artifact-name}#{section-header}` (e.g.
  `@prd#success-criteria`, `@architecture#state-ownership`,
  `@implementation-plan#task-3-rename-with-dependents`). When pointing at a whole
  artifact rather than a section, drop the `#`-suffix.
- Markdown headers in upstream artifacts are the anchor surface. Authors of
  referenced artifacts (PRD, architecture, implementation-plan) MUST give
  each addressable unit — every success criterion, every architectural
  decision, every plan task — its own stable header so downstream artifacts
  can point at it.
- Verbatim copy-paste, block-quoting, embedding, or paraphrasing of upstream
  text into the downstream artifact is defective. The source text lives in
  one place; duplicating it creates drift and turns mismatches into a
  judgment call.

When the reviewer or builder needs the upstream text, they read the cited
artifact at the cited header. Tooling (e.g. `instrukt todo artifacts read`)
makes the dereference cheap.

### Governing contracts

Before designing or reviewing a preparation artifact, ground against the
project contracts that govern the touched contexts and surfaces:

- the project's architecture homes map (`homes`, when present), context map,
  and cross-cutting designs governing the touched surfaces;
- the domain spec of each bounded context the work touches, and the feature
  specs, governing designs, and decision records relevant to the touched area
  (`sdlc/spec/domain-spec`);
- relevant project policies and published domain contracts governing the
  surfaces the work enters (no exhaustive inventory of unrelated policies).

When a formal `architecture` or `implementation-plan` artifact is authored, the
artifact that first decides the mechanism carries a concise **Governing
contracts** section naming the governing contracts that bear on the work and
stating how the work honours them (or naming any conflict and why the target
requires departure). Later artifacts reference that section rather than
restating it.

Every review of that artifact checks the same governing entry points
independently before reading that section, then compares. A governing contract
that bears on the work and is contradicted or silently ignored is a finding
against the artifact.

An entry point the project lacks — no context map, a touched context without a
domain spec, a touched file outside every domain spec's implementation roots —
is noted as a gap while work continues from the entry points that exist.

Domain specs are the ground truth. Grounding, leakage detection, and
review-awareness cannot be evaluated without them.

### Artifact discovery

Before reading artifacts for context, discover what actually exists.

- Run `instrukt todo artifacts list {slug}` first. Read whichever present
  artifacts are relevant to this phase's own purpose.
- `log`, when present, is always relevant regardless of phase or kind — the
  one artifact that carries factual FYI context (a related todo noticed, a
  record correction owed) no other artifact captures. Read it whenever it
  exists.
- Which other present artifacts matter, and why, is still phase-specific
  judgment — a procedure names that judgment locally (e.g., "`diagnosis`
  holds the verified root cause and nothing more"). Only the discovery
  mechanic is shared; the relevance judgment is not.

### Related work context

Preparation artifacts describe the capabilities the work depends on and cite
their owning contracts. Keep current capability distinct from intended
capability; the preparation, review, build or delivery status of another todo
belongs to authoritative todo state, not to the PRD, architecture or plan.
Dispatch ordering belongs to the recorded dependency edges.

A related todo may be named to locate its input or contract. Incidental
observations needed for a handoff belong in the `log`, with their observation
time and source; current status is read afresh from the todo owner.

### Intent shaping

Preparation determines the work's authorized horizon before enriching or
constraining it. The horizon is inferred from the source intent and the
situation, then stated in the artifact the human or reviewer will consume; it
is not selected from a hard kind lookup.

Preparation uses six design focuses before selecting a mechanism:

1. **Outcome:** What is authorized to improve, for whom, and what observable
   result makes the work useful? Which proposed improvements actually serve it?
2. **Context:** What do the actual scale, trust boundary, current behavior and
   operating and maintenance costs require, rather than a hypothetical system?
3. **Existing solutions:** How is this class of outcome already achieved here
   and in established practice? What can be reused, and what concrete gap earns
   construction or a departure from it?
4. **Ownership and composition:** Who owns each decision, state and effect,
   and how do the boundaries compose into the complete outcome?
5. **Consequences:** Which failure, recovery, security and performance concerns
   arise in this use case, and which guarantees can their actual owners support?
6. **Delivery:** What is the smallest complete change, how will the existing
   verification path assess it, and what remains outside that evidence?

These focuses direct attention, not artifact structure. Record the conclusions
that change the design in the existing artifact's natural sections, at the level
that artifact owns. Scale the depth to the work; a focus earns no extra feature,
research project, report, or not-applicable catalogue. Author and challenger
derive their own reading before reconciling it (`general/policy/leadership`).

When work changes exposure, author and challenger independently trace the
affected boundary under `sdlc/policy/security-awareness`. Requirements
identify the protected outcome and intended audience. Design accounts for
the protection that survives a failure. The plan connects changed obligations
to tasks and existing verification, including continued legitimate use.
Carry irreversible consequences in the existing classification and recovery
analysis where applicable. A route without a separate design artifact keeps
the decision in the artifact that makes it.

Every consequential inclusion and exclusion explains why it belongs here. Its
reason rests on an inspectable premise, or names an assumption only for what
cannot be inspected against current substrate now (`general/policy/grounding`);
any checkable factual, size, capacity, or feasibility claim is verified before
entering a criterion. A failure mode the design itself introduces is resolved in
the design or explicitly accepted by the party that owns the trade-off with its
consequence stated; recording it as a risk leaves it unresolved. Inference
beyond the evidence is permitted when the additional premise stays visible;
evidence, inference, and human-ratified intent never collapse into one authority
claim.

Target formation uses the human's intent, observable product reality, scale and
trajectory, credible intended state, and applicable domain knowledge. Internal
module shapes and implementation conventions enter when the target is
reconciled with the system; they do not silently bound what the product is
allowed to become.

The accepted artifact carries the choosing reasoning in its natural sections:
the authorized horizon, why consequential scope belongs here, exclusions that
bound the outcome, assumptions, meaningful deferrals and their triggers, and
observable outcomes. It carries no transcript appendix or requirement-by-
requirement metadata form. Independent review re-runs the questions to probe
for omissions and checks the reasons that survived into the artifact.

### Grounding

Preparation grounds two different questions without merging them:

- **State truth:** what users can do now, what the running code and current
  contracts implement, and what approved pending work credibly intends.
- **Solution truth:** how this class of problem is understood in the relevant
  domain, including authoritative prior art when the situation warrants it.

Current and intended state remain distinguishable. Prior art may originate a
proposal but holds no authority over product intent. An inference may extend
the evidence only when its additional premise is visible as an assumption.

Existing APIs, patterns, conventions, and scaffolds are assessable defaults.
Use them when they serve the approved target. Departures are permitted when the
artifact names the conflict and explains why the target requires adaptation,
replacement, retirement, or a genuinely different shape. Conformance to the
current implementation is not correctness by itself, and novelty is not value
by itself.

Verify state claims against code and loaded domain specs. Verify solution
claims against authoritative external evidence when they matter. Before choosing
new construction, assess established implementations and compositions for the
same outcome as well as the comparable in-system path. Name what is reused and
the concrete gap that remains; interface familiarity or a list of references is
not an assessment of existing solutions (`general/principle/grounding`,
`sdlc/policy/substrate-anchoring`). This
applies to designs carried by specs, mechanism notes, and `change` or `bug`
plans where `architecture` is skipped, as well as architecture
artifacts — including outward SDK and library adoption for external protocols,
APIs, auth/OAuth flows, and retry/backoff mechanisms under
`sdlc/policy/substrate-anchoring`. For every external system the work depends on, the artifact names
the primitives that system offers for the problem, read from its current
documentation, and the part of the design each one carries
(`sdlc/procedure/lifecycle/prepare/architecture`, step 1a). For infrastructure
or a security boundary the design adds of its own, it also names the reference
implementations, current vendor documentation and a comparable production
architecture behind its adopt-or-build judgment.
A grounded
artifact neither invents a mechanism from memory nor lets the present codebase
veto a better, approved target without examination.

### Input artifact quality

The `input` artifact is the human's intent dropped into the workflow before
intake. It describes WHAT the human wants and WHY. It does NOT prescribe
WHERE durable docs land — that's intake's classification job
(see `sdlc/procedure/lifecycle/prepare/intake` step 1.5).

Concrete signals of leakage in `input` — each is a defect:

- **Naming specific feature-spec, domain-spec, or design-doc paths.** Inputs
  that say "author `docs/project/spec/feature/<x>/<y>.md`" are prescribing
  doc routing the author may have classified wrong. Especially toxic when
  the path contains the todo slug, because intake takes the
  string literally and creates a slug-named non-feature snippet — exactly
  the failure that
  `documentation-first-development` section 8a/8b exists to prevent.
- **Naming specific implementation paths or file locations.** Same leakage
  shape as PRD-quality rules below; input is upstream of PRD, so the rule
  applies harder.
- **Prescribing specific event names, schema fields, CLI verb names, or
  config keys** that aren't directly observable user behavior. These belong
  in the architecture phase (after classification + grounding), not in the
  intent capture.

The discriminator: could intake classify this work into Category A/B/C
freely, or has the input already foreclosed the routing decision by naming
specific docs? If foreclosed, it's leakage.

What inputs SHOULD contain instead of doc paths:

- **Intent in user/operator language** — "agents should be able to rename a
  todo without losing dependency edges," not "add `instrukt todo update <slug> --slug <new-slug>` in the CLI implementation module".
- **Affected actors and surfaces** at the level of "which audience" — "this
  is for agents preparing todos," "this is for end users in the dashboard,"
  "this is internal cleanup with no user-facing surface."
- **Acceptance shape** — what observably needs to be true for the work to
  count as done.
- **Brownfield context** — what code/docs already exist that the work
  touches, named for grounding (not for prescribing destinations).
- **An explicit note that this is NOT a feature** when the author knows the
  work is Category B (contract/surface refinement) or Category C
  (implementation-only). Saves intake from misclassifying.

A correctly-shaped input lets intake classify and route. An input that
prescribes doc paths skips classification and bakes in the author's
(possibly wrong) routing guess.

### Consuming upstream intent — HOW is a hypothesis, not a directive

The producer-side rules above keep mechanism out of intent where possible. This
rule is the consumer-side backstop for when it leaks through anyway — and it is
the stronger of the two, because the consumer is the party standing in front of
the code.

Any mechanism named in an upstream intent artifact (`input` or `prd`), or any
unreviewed mechanism suggestion, is a **hypothesis to verify against the
codebase, never a directive to execute** (and even a reviewed design remains
revisable when implementation evidence disproves its premise under *Technical
designs are falsifiable hypotheses* below). The author consuming an intent
artifact owns the HOW.

- **Treat every named mechanism as a grounding lead, not a settled decision.**
  Open the code it points at and confirm the mechanism actually does what the
  upstream artifact assumes. An upstream HOW that was never opened against the
  source is unverified regardless of how confident it reads.
- **When the verified HOW diverges from the suggestion, reality wins** — follow
  the verified mechanism and **record the divergence** in the artifact you
  produce (one line: "input suggested X; using Y because <code reality>"). The
  record is the feedback signal that the upstream guess was wrong; without it the
  same wrong mechanism silently re-propagates downstream.
- **A mechanism divergence is the steward's call, taken without stopping the
  human.** Surface to the human only when correcting the HOW forces a change in
  scope or intent — and that is an upstream-layer change, handled by re-entering
  that layer, not by quietly widening the current artifact.
- **An acceptance-shape statement is never a mechanism hint.** What the input
  says is delivered, what an observer experiences, or what kind of thing the
  work produces is WHAT, even when a mechanism word appears in it. A divergence
  from it is not recorded and proceeded on; the author stops and re-enters the
  intent layer with one question — or, when carrying the input clause would
  contradict a standing principle, its own goal, or verified substrate reality,
  resolves the conflict under `general/policy/human-contract` and
  `general/policy/conflict-resolution` rather than copying the defect forward.
  Recording such a divergence as HOW, however well argued, is the invention
  this policy exists to catch.
- **Inputs are never rejected for carrying HOW.** The lead is kept and tested,
  not gated away — the mechanism hint is signal even when it is wrong.

A plan or architecture that adopts an upstream mechanism it never verified
against the code is defective **even when the mechanism happens to be correct**:
the defect is the unverified adoption, because the next wrong guess rides the
same unchecked path.

### Technical designs are falsifiable hypotheses; authorized intent is binding

Authorized intent — the human's recorded outcomes, constraints, exclusions,
and approved product decisions (`input`, approved `prd`, and verified bug
`diagnosis`), together with standing invariants (`sdlc/policy/code-quality`)
and bounded-context ownership — binds delivery. Technical designs and
implementation plans (file placement, helper names, decomposition, intermediate
mechanisms, and estimates) are **falsifiable engineering hypotheses** written
before full code reality is met, not stone tablets.

- **Reconsider the design when implementation disproves it.** When coding
  reveals that a planned mechanism adds disproportionate state, duplicates an
  existing operation, or collides with an external contract, reconsider the
  approach immediately rather than building defensive machinery around a flawed
  premise. On a reversible todo — or when a revision on an irreversible todo
  preserves the signed-off one-way-door crossing, mitigation factors, and
  rollback/recovery posture unchanged — a continuing engineering owner revises
  the design directly (with an independent peer challenge on consequential
  turns, `sdlc/policy/peer-invocation`), updates any affected pending design
  snippets in `<slug>/work`, and records the disproving evidence and updated
  technical decision in `log`. Whenever a revision crosses a new one-way door —
  or on an irreversible todo alters the signed-off one-way-door crossing,
  mitigation factors, or rollback/recovery posture — because `log` and pending
  snippets are excluded from the irreversibility sign-off preparation digest,
  the continuing owner MUST classify irreversibility if not yet classified and
  update `implementation-plan` (and `architecture` when present) with the
  revised crossing, mitigation, and rollback/recovery posture so any prior
  sign-off invalidates; when `workflow.irreversible_sign_off` is enabled, run
  `plan-reviewer`, obtain fresh human irreversibility sign-off, and re-cross
  `--build-started` before continuing executable work or handing off. A
  delegated builder pauses and surfaces any design contradiction to
  `todo-orchestrator` for design reconsideration rather than silently inventing
  parallel mechanisms or patching around it.
- **Evaluate complexity by architectural consequences, not line budgets.**
  Mapping lines of code to a success criterion does not establish that the
  criterion requires that much machinery. Interrogate the actual engineering
  cost throughout design, implementation, and review:
  1. What new durable state, schemas, or retention lifecycles now exist?
  2. What new protocol, synchronization, or recovery behavior must future
     engineers understand?
  3. Which callers know more than they did before (`sdlc/principle/module-depth`)?
  4. Which existing operation or home (`sdlc/policy/substrate-anchoring`) is
     being duplicated or left redundant?
  5. Could the authorized outcome still be delivered cleanly if this mechanism
     disappeared?
  When measured implementation growth materially departs from the design's
  expectations, reassess the whole approach against the smallest working
  extension of an existing end-to-end flow before expanding further.
- **Independent review judges the actual diff.** A difference from a draft
  plan's placement, names, or decomposition is never a finding by itself; a
  finding cites the invariant, outcome, or architectural-economy breach the
  diff introduces and establishes the material consequence
  (`sdlc/procedure/lifecycle/review`).

### Missing upstream intent — reconstruct before you invent or escalate

The section above governs when a mechanism is named. This is its mirror. When the
upstream intent a downstream artifact needs is **missing or underspecified** — a
contract snippet that should exist and does not, an intent the `input` never made
explicit — the author neither fills the gap by inference nor reflexively escalates
it. Both are the same failure: acting without having gone to the source.

- **Reconstruct from what went before.** The originating change, the prior
  contract, the diagnosis, the git history — read them and rebuild the intent. A
  missing snippet whose content is recoverable from source is recovered, not
  invented and not bounced to the human.
- **Author on earned confidence.** Contract-level text is the highest-blast-radius
  output prepare produces, and nothing downstream catches it wrong; earning the
  confidence means having touched the concrete prior state, not pattern-matched it.
- **Escalate only the irreducible residue** — the judgment genuinely the human's to
  make — and escalate by holding, not by forcing a decision the source could have
  settled. See `general/principle/autonomy` (ground before you infer or escalate).

### Scope is bounded — the intent is the whole horizon

The artifact states what outcome the work is authorized to change. That
horizon is derived from intent and situation, not from the todo kind alone:

- Restorative work is anchored by the observed wrong behavior and, for a bug,
  the diagnosed causal mechanism. Betterment may make the restoration coherent
  and durable; it does not smuggle adjacent product scope into the fix.
- Implementation-internal work stays within the contract it preserves.
- Product-shaping work enriches sparse input with situation-specific domain
  intelligence: the shapes, cases and consequences the stated outcome already
  implies. Scope stays what the input carries. A guarantee another sound
  realization of the input could do without is not carried by it, and a
  reason for it, however well argued, does not make it scope.

For a feature, the PRD carries the horizon into independent review and human
approval. For `change` or `bug` work without a PRD, the continuing engineering
owner's design notes (or an optional `implementation-plan`'s _Intent & scope_
when drafted) carry the horizon, enforced at independent build review (or
optional plan review). If shaping discovers a product outcome beyond the
authority of the input, the work re-enters the product-intent path; neither
design notes nor a plan may launder that expansion into implementation scope.

Inside the authorized horizon, the author owns mechanism within each affected
bounded context's ownership contract. A decision that changes the horizon, a
documented product contract, or a context boundary returns to the authority
that owns that decision. A future concern appears in present scope only when it
constrains today's coherent choice; otherwise it is dropped or recorded as a
deferral with a meaningful trigger.

### Evidence does not reallocate ownership

A risk, defect, omission, or unknown discovered in an adjacent capability, or a
prerequisite an upstream clause places on that capability, is evidence about
that capability; it is not authority for the current work to
implement, strengthen, validate, or prove the adjacent owner's behavior. At an
existing boundary, the current artifact states the handoff it owns and
references the downstream contract for everything after that handoff.

If the adjacent contract cannot support the authorized outcome, the artifact
records a dependency or blocker, or returns an explicit scope-change proposal
to the intent owner. It never converts the concern into current acceptance
criteria, runtime-specific branches, new success detection, duplicated policy,
or a proof obligation inside the wrong context.

This applies equally to review findings. A finding identifies a defect against
the governing contract; it carries no authority to enlarge the horizon or
assign another context's behavior to the artifact under review. Remediation
re-checks both scope authority and domain ownership before changing an upstream
artifact.

In the document layer the same bound holds for findings on feature and domain
specs: a finding never asks a consumer context's use case to be extended,
completed, or made symmetric with the owner's rule. A use case or clause whose
predicate another context decides closes by removal or by a one-sentence
pointer to the owner (`general/policy/snippet-value-contract`, Consumer
restatement); a remediation that elaborates the duplicate instead is a new
finding against the remediation, not a closure.

### PRD quality

The PRD states what and why, never how. It is a product contract whose natural
sections make the scope choice reviewable:

- the authorized outcome horizon;
- the better target and why it matters here;
- consequential inclusions and exclusions, each grounded in an inspectable
  premise or a named assumption;
- meaningful deferrals with triggers;
- observable success outcomes;
- unresolved decisions that genuinely belong to the human.

An open human decision is admissible only when at least two distinct realizations
each honor standing principles and the system's existing standard path — or
prove a concrete gap where that standard path fails — and diverge on a
genuinely human-owned axis (product, business, strategic, or exposure). A
realization that introduces a backward-compatibility or version-tolerance
fallback for unmigrated owned data instead of forward-migrating once
(`sdlc/policy/backward-compatibility-hygiene`), or departs from the existing
standard path without proving why that path cannot satisfy the outcome
(`sdlc/policy/definition-of-done-lanes`), is not an admissible option. When
standing principles and the existing standard path leave only one compliant
realization, the PRD states that aligned decision as decided scope with its
grounded basis rather than asking the human to pick between the standard path
and an exception or fallback.

The PRD does not prove that a prescribed process was followed. It preserves the
semantic outcomes of shaping so an independent reader can audit the choices and
re-run the questions for omissions.

Concrete signals of implementation leakage remain defects:

- Enumerating specific directory paths, file names, or file locations.
- Naming specific config field names, YAML keys, or database columns.
- Prescribing specific function signatures, class names, or module structure.
- Specifying implementation counts, minimums, or thresholds that are not
  observable product constraints.
- Listing internal taxonomy fields or identifiers when the governing contract
  can be referenced instead.

The discriminator is whether a different sound implementation could satisfy
the outcome. A real product constraint may narrow the solution space; an
unverified mechanism suggestion may not.

### A contract clause is checked against the decision it came from

Reviewing an artifact for internal coherence cannot detect a clause that reads
perfectly and says something the deciding party never agreed to. An absolute
ruling silently acquires a qualifier, the qualified version is self-consistent,
and every later reader treats the weakened form as the contract.

So when a clause carries a decision — a human's ruling, an approved intent, a
prior contract it restates — review compares the clause to that source, not only
to the artifact around it. The comparison is against what the source actually
says; a paraphrase that "captures the spirit" is precisely the failure mode,
because it always does, to the author.

A qualifier that appears where the source stated none, or a condition attached
to something the source stated unconditionally, is a defect regardless of how
reasonable it reads.

### Owner-directed literal PRD corrections

An exact correction supplied by the human owner in a live conversation does
not require a fresh independent PRD review when all of the following hold:

- the human names the precise value, order, label, or sentence to replace and
  its exact replacement;
- the active prepare claimant applies only that bounded replacement, with no
  inferred companion edits, new scope, or agent-authored interpretation; and
- the human explicitly directs the claimant to approve the corrected digest.

In that case the claimant writes the complete `prd-review-findings` report
before stamping. The report records the bounded replacement, the closure
rationale, and the authenticated transcript that carries the human's authority;
it does not claim that an independent reviewer ran. The claimant may then stamp
`prd_review=approve` against the new PRD and report digests without dispatching
`sdlc/procedure/lifecycle/prepare/review-prd`. The stamp's caller remains the claimant and never
impersonates or names the human. If applying the correction requires synthesis,
reconciliation, or judgment beyond the exact replacement, the exception does
not apply and normal independent review remains mandatory.

### Architecture artifact quality

Architecture bridges PRD intent to code reality. It must be technical enough to
guide specs and plan tasks, but it must not smuggle in product scope that the PRD
does not contain.

Quality rules:

- References the PRD sections it derives from by `prd#section-header`. No
  verbatim copy.
- Preserves the approved target while reconciling it with current code and
  credible intended state. Existing implementation is evidence and a default,
  never a silent veto.
- Names affected services, modules, events, surfaces, and state ownership when
  they apply.
- Names current patterns reused, adapted, replaced, or retired when that
  relation matters, with the reason tied to the approved target.
- Keeps state evidence, solution evidence, inference, and assumptions
  distinguishable.

- Records open architectural questions explicitly instead of hiding them in
  implementation-plan tasks.

### Structural decisions carry architecture review

A structural decision shapes the system beyond the work that makes it: it
writes a decision record, reworks a cross-cutting design or a domain spec's
model, or changes how callers receive an outcome, which store is a record's
system of record, where durable state is stored (`sdlc/policy/state-storage`),
or a resource every caller of an operation crosses. It gets
architecture treatment whatever the todo's kind:

- Its author names, for each concern it touches, the paradigm that already
  governs that concern — the platform's architectural defaults
  (`sdlc/principle/architectural-defaults`) and the designs the
  governing-contracts walk reaches — and places every operation callers see
  within it, with what those callers wait for.
- A decision record's alternatives include the option the governing paradigm
  already gives, and rejecting that option carries its argument.
- Its independent reviewer builds the paradigm-native alternative before
  reading the author's, and judges the decision against it.

Where an optional `architecture` phase carries the decision, its architecture
review applies this check. On the default continuing-owner route (or a `change`
or `bug` with no separate architecture phase), the continuing engineering owner
carries the same structural reasoning in its design note (`log` or optional
`implementation-plan`), authors the durable design into the affected pending
snippets in `<slug>/work`, consults an independent adversarial peer before
broad implementation (`sdlc/policy/peer-invocation`), and independent
`build-review` (or `plan-review` when an optional formal plan is dispatched)
applies the architecture review criteria
(`sdlc/procedure/lifecycle/prepare/review-architecture`) to that structural
decision.

A bug whose settled diagnosis names a prescribing design or decision record
that has already produced this failure, as that design's `Failure modes`
record, makes its remedy a structural decision that reopens the prescribing
decision: it is superseded or amended, and a local repair covers only what the
reopened decision leaves to it. Removing a cause the decision prescribes stays
inside the bug's causal scope; a reopened decision whose change alters a
human-owned outcome returns that outcome to the human
(`general/policy/human-contract`). Whether or not the failure is a repeat, the
prepare session records it in the prescribing design's `Failure modes` with the
plan's documentation reflection.

### DoD-driven review-awareness

Plans anticipate what delivery review will check. The PRD owns observable
outcomes; architecture owns the technical reconciliation needed to preserve
them; the plan names the task that delivers each outcome and architectural
constraint. A plan task without a concrete deliverable is incomplete. Unless the project opts out under
`sdlc/policy/testing`, a task delivering a scenario names its binding. For an internal change, the plan identifies the admitted owner-level evidence or explains why no additional test is warranted. Preparation prescribes no log records or
runtime evidence for a delivery. The PRD remains mechanism-free and carries no
DoD-implications block.

Where the work changes an operation a caller waits on, the plan states for each
such caller what it waits for, which shared resources the operation holds and
who else holds them, and whether the outcome reaches the caller within its
deadline (`sdlc/policy/code-quality-practices`, Concurrency). Plan review checks
that statement before build; build review checks the code against it.

### Tasks are checked against each other, not only against their scenarios

A plan is not a list of independently correct tasks. Two tasks may each deliver
their referenced scenario faithfully and destroy one another when applied to the
same code, and tracing each to its own scenario cannot see that — the check runs
per task, and the collision lives between them.

So a plan states, and its review verifies, how the tasks compose where they
touch the same surface. Any two tasks that change or newly call into the same
function, predicate, or record are read together, in the order the plan applies
them, against the question: after both land, does each still do what its
scenario says?

### A discriminator that gains a caller is enumerated at that caller

When a task reuses an existing predicate, filter, matcher, or classifier at a
site that did not call it before, the plan states the **complete set of inputs
that discriminator matches at the new site** — not what it was written for, and
not who else already calls it. Reuse is not evidence of safety: the predicate
was correct for its original callers and knows nothing of the new one.

The related blast-radius question is asked about the right object. Adding a
filter to a call site exposes everything that flows through that site;
computing the radius over "who else calls the predicate I did not modify"
answers a different question and returns a reassuring empty set.

### Review report artifacts

Every independent review pass writes its concise, evidence-backed report before
it stamps a verdict (`prd-review-findings`, `architecture-review-findings`,
`plan-review-findings`, or `review-findings`). A clean pass records its target,
verdict, and concrete `Why No Issues` evidence without padding the report with
unused lane inventories or repeated boilerplate, so the current report always
explains the pass that produced the current stamp.

The verdict state binds the reviewed target digest and the report artifact's
current digest. An absent report, a target rewrite, or a later report rewrite
leaves the verdict non-current and routes through review again. The report
remains evidence, not authority: read its content for the analysis and the
stamp for the workflow decision, and never infer one from the other.

### Acceptance scenario quality

Feature specs state their behavioral contracts in prose. User goals admitted
under `sdlc/procedure/feature-spec-authoring` are written as Gherkin use cases
with stakeholder actors, behavior-level language and immutable identities.
That admission precedes the scenario-quality checks below; observability alone
does not admit a use case. Preparation creates no executable tests. Quality rules:

- **Behavioral focus**: scenarios encode observable behavior (inputs, outputs,
  side effects), not implementation structure. A scenario that asserts a
  specific internal function call is implementation leakage. Every scenario
  sentence survives any behavior-preserving refactor.
- **Owner-local**: every `Then` clause asserts a decision the spec's own
  context owns. A clause asserting another context's outcome, or a scenario
  that exists only to re-observe another context's rule through this
  context's surface, is consumer restatement
  (`general/policy/snippet-value-contract`) and is removed before review, with
  the owner cited once by id.
- **Forbidden assertion targets**: scenarios must not prescribe logger-call,
  log-level, metric/trace, config/model/native-shape, private-helper,
  constructor-wiring, or mock-call-echo assertions. Logs are diagnostic evidence,
  not feature behavior. Config and native models are tested through accepted and
  rejected external inputs, wire/API payloads, or effective runtime behavior.
- **No source code**: scenarios may name existing test surfaces or expected
  assertions, but must not include executable test code, helper function bodies,
  or expected-failure markers. The builder writes or updates tests during work.
- **No implementation leakage in scenario structure**: test organization, helper
  names, and fixture details must not prescribe internal architecture. Test what
  the code does, not how it is structured.
- **Grounding against existing test patterns**: new scenario-derived tests must follow the
  existing test conventions in the codebase (naming, fixtures, assertion style).
  A scenario that requires a novel testing pattern without justification is defective.

### Plan-specific quality

Formal `implementation-plan` artifacts (authored when an optional planning pass
is dispatched to guide a separate builder or coordinate multi-session work) must
provide enough detail to execute without guessing:

*(Continuing-owner build-entry note: on the default continuing-owner route
without a separate specialist planning pass, a concise build-entry note in
`implementation-plan` carrying target scope, brief approach, concrete
one-way-door mitigation and rollback/recovery posture when irreversible, a
verified root-cause statement when an obvious `bug` skipped a separate
`diagnosis` artifact, and one ` ```referenced-paths ` block of expected touched
files for code-drift detection satisfies build entry without requiring the
formal multi-task plan structure below.)*

- **Every task begins with references to the upstream items it delivers** —
  by artifact path and section header, e.g.
  `Delivers: prd#criterion-a, prd#criterion-b, architecture#event-naming,
docs/project/spec/feature/workflow/todo-rename#scenario-rename-conflict`. The task body then describes the work
  and must name each referenced item in its delivery description — showing
  which change satisfies which reference. A task that references items it
  does not deliver, or delivers work not traceable to any referenced upstream
  item, is defective. Copy-pasting the upstream text into the task is
  defective; the reference is the contract.
- Every task has a rationale explaining _why_ this approach, not just _what_.
- **A rationale rests on a contract, never on a precedent.** A past commit
  shows what was done once; it authorizes nothing. A task step a precedent
  suggests is checked against the contract that governs that act before the
  plan adopts it, and a step no contract supports is dropped.
- Unless the project opts out under `sdlc/policy/testing`, each task that binds a scenario names the
  specific scenario-bound test. Do not name logger/config/native-shape/private-
  helper/wiring assertions as deliverables.
- Tasks trace to the approved intent artifact, architecture, or feature-spec
  scenarios. No orphan tasks (gold-plating) and no orphan intent criteria
  (coverage gaps).
- Referenced file paths are explicit in the plan tasks for grounding and
  staleness review.
- The implementation plan declares exactly one ` ```referenced-paths ` fenced
  contract block listing every file the grounded plan expects the work to create
  or modify. This block is the authoritative code drift surface. It anticipates
  the work and is not an allowlist of builder edits. Per-task prose may still
  name files for builder grounding, but prose path mentions are not part of the
  drift contract.
- **A remediation carries its premise through the whole plan.** When a fix
  changes something the plan stands on — a mechanism or scope boundary —
  every statement that depends on it is brought into line in the same
  revision: tasks, blast radius, lane coverage. The
  disposition names the changed premise and the sections carried through.

## Rationale

- Domain intelligence adds value only when it can widen the candidate target
  before scope is chosen, while inspectable premises and independent review
  prevent a generic recital from acquiring intent authority.
- Separating target formation from implementation reconciliation prevents the
  present codebase from becoming an accidental product veto while preserving
  the economy and safety of established patterns.
- Keeping observable outcomes in the PRD and delivery tasks in the plan lets
  each artifact answer one question without embedding implementation detail in
  the product contract.
- A related todo's progress changes independently of the work's capability
  contract. Copying that progress into a preparation artifact creates a stale
  second answer; references and dependency edges preserve the relationship
  while leaving status with its owner.

- Preparation artifacts flow through a chain: creator → reviewer → gate →
  builder → code reviewer. Quality failures in early stages compound
  downstream. A PRD that prescribes implementation detail confuses the builder.
  A plan that misses a DoD gate produces review findings that cost more to fix
  than to prevent.
- Validating structure without substance is the most common failure mode:
  checking "grounding" without the governing contracts is checking against
  air. A search its author steers finds what the author already expects, and
  misses exactly the contract the author did not think of. Fixed entry points
  give author and reviewer the same reading set, so an omission surfaces as a
  finding rather than an excuse. Naming only what bears keeps the section about
  the work instead of a catalogue of everything the walk passed.
- A todo's kind records how the work entered the lifecycle, not what it
  decides, so a change can carry a decision that shapes the whole system.
  Routing architecture review by kind lets that decision pass through the
  narrower questions of plan review. An alternative is judged fairly only
  against the strongest option the system already has; an author who never
  names that option has not decided against it.
- The cost a design accepts is paid by every caller of the operation. Stated at
  plan time, it can still change the design; found at build time, it can only
  be patched.
- Artifact discovery replaces a fixed prose enumeration, which goes stale the
  moment the artifact vocabulary grows and silently omits whatever it was
  never updated to name, with a live check of what is actually present.
- Shared quality rules between creators and reviewers ensure the creator
  targets the same bar the reviewer enforces. The reviewer is a safety net,
  not the first line of defense.
- HOW must align with code reality, not up-front guesswork. Upstream intent is
  authored before the code is examined, so its mechanism hints are
  cache-of-a-guess, not source of truth (`general/principle/grounding`). An
  agent that treats them as directives propagates errors no later gate catches.
  Verifying and overriding at the point of consumption — rather than rejecting
  the input at its boundary — puts the decision where the knowledge is, and
  keeps the useful lead instead of discarding it. Treating upstream inputs as
  unverified premises rather than exemptions prevents early guesses from
  hardening into unchallengeable contracts across downstream review rounds.
- A plan is written before the implementation exists, so its placement, names,
  and decomposition are forecasts the implementation can falsify (`general/principle/grounding`).
  Binding the builder to them turns every code discovery into a plan defect and
  moves a decision to prepare that only the builder has the evidence for.
  Binding what the delivery must preserve keeps kickback for a prepared outcome,
  contract, or reviewed decision that is wrong, and keeps the diff, not the
  plan's forecast of it, as what build review judges.
- A precedent records an act, not whether it was right or whether it holds in
  the role and environment the plan assigns. Copied without its contract, it
  carries an unchecked act into a plan that every later gate then reads as
  settled.
- Runtime log judgment belongs to the integrator after activation. Designing
  per-outcome evidence during preparation adds contracts and review work
  without improving that judgment.
- A fix applied only where a finding points leaves every other statement that
  relied on the old premise asserting it. Each leftover surfaces as the next
  pass's finding, so a plan remediated spot by spot converges one leftover per
  review round.

## Scope

- Applies to all preparation artifacts: `prd`, `architecture`,
  `implementation-plan`, and readiness reports.
- Applies to all agents creating or reviewing these artifacts: intake,
  architecture, plan, reviewers, and gate assessors.
- Applies to builders, build reviewers, and `todo-orchestrator` sessions where an
  implementation meets the plan that anticipated it.

## Enforcement

- Creators self-check against this policy before delivering artifacts.
- Reviewers validate against this policy and flag violations as findings.
- The DOR gate verifies cross-artifact coherence assuming individual
  artifacts meet this quality bar.

## Exceptions

- Emergency hotfixes may skip formal preparation with explicit follow-up.
