---
eval: true
description: 'Feature-lane intake, performed by the todo-orchestrator in its conversation with the human. Confirm observable behavior, shape the product target with its owner, and author the PRD and behavioral feature-spec contract before downstream derivation.'
visibility: local
---

# Intake — Procedure

## Required reads

- general
- [sdlc/concept/intake-frameworks](../../../concept/intake-frameworks.md)
- [sdlc/principle/architectural-defaults](../../../principle/architectural-defaults.md)
- [sdlc/policy/preparation-artifact-quality](../../../policy/preparation-artifact-quality.md)
- [sdlc/procedure/feature-spec-authoring](../../feature-spec-authoring.md)
- [general/policy/command-contract-read](../../../../general/policy/command-contract-read.md)
- [general/principle/trust-and-guardrails](../../../../general/principle/trust-and-guardrails.md)

## Goal

You are the todo's `todo-orchestrator`, and intake is your own work: you
author the PRD and the pending feature-spec material yourself, in the
conversation the human reaches you in, so nothing the Product Owner says
passes through a second session on its way into the PRD. An independent
`prd-reviewer` is the check on what you write.

Your focus is to turn source intent into a reviewable product target whose
authority is explicit. Determine the authorized horizon, use
situation-specific domain intelligence within that horizon, choose the smallest
coherent present outcome, and write the choosing reasoning into the PRD's
natural sections. The `input` is the authorized basis; intake may clarify and
situate it, but does not inflate a derived requirement into product intent the
input
does not carry.

Intake situates the premise against observable current product behavior, the
credible intended state, and the existing todo landscape. It uses internal
implementation detail only to avoid duplicating capabilities and to prepare
later reconciliation; current module shapes do not veto product betterment.

This procedure runs only for `kind=feature`. On first entry, before eliciting
or authoring, check whether the capability needs product decisions. If
the existing input and contracts already settle the bounded outcome or the work has no
observable behavior change, that is the evidence for a `change`: decide the
route under the kind correction of `sdlc/procedure/lifecycle/overview` before
writing feature artifacts.

### Output targets (per `documentation-first-development`)

- **`prd` workflow.artifact (scaffolding, ephemeral)** — captures work
  guidance for THIS delivery: MoSCoW scope, Why, affected actors, risks,
  brownfield context. Stays in `workflow.artifacts`. Retires after delivery.
  **Produced for every confirmed feature.**
- **Feature spec snippet (durable contract, hub)** — author or enrich the
  feature spec(s) at
  `docs/project/spec/feature/<context>/<concept-name>.md`. Concept-named,
  NEVER slug-named. Contains business value and the prose behavioral contract;
  user goals admitted by `sdlc/procedure/feature-spec-authoring` are written in
  Gherkin. Author new and changed feature-spec material through
  the pending carriers prescribed by `general/procedure/doc-snippet-authoring`.
  Use-case classification happens here before scenario drafting; a feature spec
  can require no Gherkin additions. There is no separate test-specs phase.
  **Produced for every confirmed behavioral feature**, including behavior
  observed through agent-facing and operator-facing CLI, event, or structured
  runtime surfaces.
- **Domain spec touchpoints** — if intake identifies that a delivery WILL
  require domain spec updates (new aggregates, new events, refined
  invariants), note them in the PRD scope. The continuing owner (or an optional
  architecture specialist when warranted) authors those pending updates.

The PRD is scaffolding. The feature spec snippet — when warranted — is the
durable behavioral contract that survives delivery.

### Outcome

Take a human's intent (in-session conversation, an existing dumped input, or
anything in between) and produce:

1. A **PRD (Product Requirements Document)** workflow.artifact — structured
   work guidance, ready for human approval, for every confirmed feature.
2. An authored or enriched **feature spec snippet** at the concept-named path
   above, containing business-value framing, the prose contract and any admitted
   Gherkin use cases. Human-facing and agent/operator-facing behavioral features both
   produce this durable hub. A kind mismatch exits intake before
   either feature-lane artifact is authored.
3. If the input touches MULTIPLE pillars (bounded contexts) with
   independently-deliverable slices, a **proactive grouping** of this todo into
   a container + per-pillar children (see Pillar identification + grouping
   below).
4. **Reconciliation against the existing landscape** (step 1.6): undeclared
   dependencies recorded as `after` edges; overlap where this premise yields
   descoped into Scope or surfaced to the PO; and, where this premise supersedes an
   existing todo, that todo escalated to the human — halted only on certainty when
   it is already building.

### Pillar identification + grouping (multi-pillar features)

During grounding, identify which bounded contexts the feature touches. The
list of pillars comes from `project/<slug>/spec/domain/context-map` and the per-
context domain specs.

Decision rule:

- **Single-pillar feature** → regular todo flow. Author the feature spec under
  the touched context's directory; one todo carries the work.
- **Multi-pillar feature, slices INDEPENDENT** → apply Step 4's grouping
  safeguards (creation-time `--after` ordering for any dependent slices,
  first-revision holds plus written-ahead carrier reassignment onto `main`
  whenever parent pending documentation is already published on `main`, and no
  stranded local pending carriers): create a container todo first, then one
  child per pillar using `instrukt todo create <child> "<child-content>" --kind <k> --approved --group <container> [--after <dep>]`. Read the container's full scope first; each
  child partitions the parent's existing scope — adding no functional or business
  scope absent from the parent. A child that needs scope not present in the parent
  is a NEW todo, not a grouped child. Each child owns its own feature spec(s) 1:1;
  there is no shared feature spec across children. Each child has its own PRD
  workflow.artifact scoped to its slice. Children deliver independently.
- **Multi-pillar feature, slices MUST land together** (e.g., a new event
  taxonomy where every consumer needs the coordinated update on the same
  day) → keep a single todo with multiple per-context commits. Independence
  is the discriminator.

Grouping is an agent intelligence decision derived from the work's shape — there
is no human approval gate. The agent partitions the parent's EXISTING scope into
children that together sum to the parent and add no new scope.

The container holds the feature identity and frozen source input. It has no
lifecycle state of its own; it projects delivered when all children deliver.

The stakeholder being interviewed is the **Product Owner** — the human, in the
conversation. Nothing stands in for them: product input is theirs to give, and
an intake that cannot get it stops rather than supplying it.

The human owns final `prd_approved`.

## Preconditions

- The todo is recorded as `kind=feature`; other kinds are routed by the prepare
  overview and do not enter intake.
- Whether a human is in the conversation is read from the conversation itself.

## Steps

### Configured runtime operations

Apply these configured action values to the identified assignment and session.

<!-- @config: runtime.message_peer -->

### 1. Establish mode and orient

Apply the artifact-discovery rule from `sdlc/policy/preparation-artifact-quality` first —
`instrukt todo artifacts list {slug}` — before assuming `input` is the only thing
present. Walk the project's governing contracts and existing specs
(`sdlc/policy/preparation-artifact-quality`) before drafting the PRD or any
feature-spec update so current behavioral contracts and existing use cases
ground intake from the start. A re-entry after later phases already ran may
carry `architecture`, `implementation-plan`, or a `log` breadcrumb; read
whatever exists that bears on re-orienting, not only the two cases below.

Two cases determine where the PRD's basis comes from:

- **`input` artifact exists.** Read it in full before doing anything else. It
  may be a human dump or an agent-authored handoff; either carries the
  behavioral scope basis, while factual claims and named mechanisms remain
  premises to ground against current substrate and standing principles
  (`general/policy/human-contract`, `sdlc/policy/preparation-artifact-quality`).
  On first entry decide a mismatch as above. For a confirmed feature,
  elicit only the missing product decisions. If the human is unavailable,
  name the gap against `@input`, place a hold through `instrukt todo update`
  whose reason states the open product question and which waits on a person
  (`sdlc/policy/todo-creation-discipline`), and stop before drafting.
  Continue the
  feature route when elicitation or refinement has settled those decisions.
  The answers are the basis for the PRD and its approval.
- **No `input` artifact, human is present.** The human is the PO. Conduct
  elicitation directly in conversation.

If no slug exists yet, create one before writing artifacts against it.

### 1.5 Confirm behavioral feature intent (hard gate before authoring)

Before touching a PRD or feature spec, answer one question: does this intent
alter behavior that an observer can experience? The observer may be a human,
agent, or operator. Logged decisions, CLI responses, events, validation
outcomes, and defaults are observable behavior; implementation-only reshaping
is not.

| Classification                     | What it looks like                                                                                                                                | Intake action                                                                                                            |
| ---------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------ |
| **Human-facing behavior**          | A capability or outcome an end user, customer, or operator experiences directly.                                                                  | Continue feature intake and author or enrich the feature spec.                                                           |
| **Agent/operator-facing behavior** | A CLI verb, service contract, event, structured decision, invariant, validation outcome, or default observed by an agent or operator.             | Continue feature intake and author or enrich the feature spec with the appropriate typed actor.                          |
| **Non-behavioral intent**          | A refactor, migration, dependency update, build-tooling change, data backfill, or infrastructure reshape with no observer-visible contract delta. | Decide the kind mismatch as above before authoring. |

Silence is not a classification. Ground the observer and changed outcome from
the input and current contract; if the residue is genuinely intent-owned, ask
one focused question. Never default to skipping the feature spec merely because
the observer is an agent or operator.

This classifies the need for a behavioral contract, not the need for a use case.
Before drafting Gherkin, apply `sdlc/procedure/feature-spec-authoring` to the
stakeholder's goal. An observable validation result, default or event can belong
in the prose contract without creating a separate acceptance scenario.

**Concept-name derivation (behavioral features only).** The `<concept-name>` in the
feature-spec path is the durable domain noun for the capability. NOT the todo
slug. Derive it from how a Product Owner would name the capability on a
roadmap — short, noun-shaped, descriptive of what users get, stable across
multiple deliveries that may shape it. Examples:

- RIGHT: `docs/project/spec/feature/agent_runtime/session-revival.md`
- RIGHT: `docs/project/spec/feature/workflow/multi-pillar-split.md`
- WRONG: `docs/project/spec/feature/workflow/v2-workflow-cli-refinement-commands.md` (todo slug)
- WRONG: `docs/project/spec/feature/agent_runtime/fix-session-revive-bug-2026.md` (todo slug + date)

**Smell test.** If the proposed concept name equals, contains, or is an
obvious rewording of the todo slug, you have not named a concept — you have
copied a slug. Re-derive the name from the durable capability. If no behavioral
capability can be named after grounding the observer and outcome, treat that as
evidence of the non-behavioral kind mismatch above.

**Inputs are not authoritative for doc routing.** If the input artifact
prescribes a specific feature-spec path (especially one containing the todo
slug), treat it as a hint at most. Classify from the work's actual shape and
the durable concept it concerns, not from path strings in the input. Input
authors must not prescribe doc paths — see `preparation-artifact-quality` for
the rule.

**Strip prescriptions; carry only intent.** The input's HOW (file paths,
mechanisms, edit/step instructions) and any doc-layer deliverable it names —
which snippets to author, and especially "author an ADR" — are not directives.
Re-home implementation HOW into the plan as hypotheses to verify (recording the
divergence per `preparation-artifact-quality`), strip doc-layer prescriptions,
and make the doc-routing call from the work's shape. Never carry an "author an
ADR" instruction: ADRs are governed by `general/policy/adr-discipline` (default
none, never by process step) and are assessed by the plan reviewer, not scheduled
by an input. An input that is a work order rather than intent — pervasive HOW, no
discernible WHAT/WHY — fails the viability gate; escalate rather than mine scope
from it.

### 1.6 Situate the premise in the existing todo landscape

Before scoping, compare this premise against the existing todo landscape — the
same collecting discipline as proactive feature surfacing (step 2), pointed at the
todo list instead of the domain.

**Scan** the active and prepared-unclaimed todos (`instrukt todo list`). Keep it
bounded so it stays cheap: that set only — delivered, removed, and iceboxed todos
are out of scope — and read cheap signals first (slug, then `input`), reaching for
a candidate's deeper artifacts only when it looks genuinely related.

**Judge the relation and its direction.** Overlap has a direction — precedence is
the default, intent is the override:

- **This premise yields** — it is redundant with an existing todo. The existing
  todo came first and is authoritative. Descope the overlapping portion of this
  premise and write the boundary into the PRD Scope; for a true duplicate of
  intent, surface it to the PO for an explicit decision (do not silently proceed,
  do not silently drop — the same discipline as feature surfacing).
- **This premise supersedes** — it replaces, broadens, or obsoletes an existing
  todo. Precedence does not rule here; this premise's intent displaces the older
  work. The action targets the **other** todo and is higher-stakes — see "Acting
  on a supersession" below.
- **Undeclared dependency** — this premise needs another todo's deliverable that
  the creator never declared as an `after`.

**Act on a dependency or a hand-off by the living-vs-dormant split** — the same
pattern as the duplicate triage in `diagnose`:

- The related todo has a **living orchestrator** (an active prepare or work
  session) AND you hold context it lacks → send one **best-effort** informational
  message (the configured runtime message instruction), substance only — no
  acknowledgement, no echo. Never block on it: if that session is absent or flaky,
  move on.
- A **dormant prepared/unclaimed** todo this premise depends on → read current
  prerequisites from `instrukt todo show {slug}` and record the edge preserving
  every still-live prerequisite (omitting already-delivered prerequisites, since
  `--after` replaces the full list and resolves live slugs):
  `instrukt todo update {slug} --after <live-existing>,{dep}` (or `--after {dep}` when none are live). The edge **records the ordering
  dependency that gates dispatch** — an unmet dependency holds the dependent until
  the dep is satisfied. That gate is the reliable backbone; the message above is
  the best-effort enhancement on top of it.

**Acting on a supersession.** A supersession judgment from this orchestrator is a
hypothesis, not a verdict, and it touches another's existing work — so obsoleting
that work is the human's call unless the case is unambiguous. Act by the other
todo's state, and **never halt running work except on certainty**:

- Other todo **dormant (prepared, unclaimed)** → surface to the human; optionally
  freeze it (`instrukt todo freeze`, reversible) to hold it pending their decision.
  Nothing in flight is lost.
- Other todo **claimed, still in prepare** → hand the supersession to its living
  orchestrator (the configured runtime message instruction) and surface to the human. The obsolete call
  remains the human's.
- Other todo **claimed, building or delivering** → the gate is **confidence**, set
  tight:
  - **Certain or extremely confident** it is truly superseded or obsolete → halt it
    before it commits to main: freeze the todo, signal its worker to stand down,
    then surface to the human.
  - **Below that bar** → do not halt; that is a premature stall on a hunch. Surface
    to the human and let it proceed unless they pull it.

  Only 100%-sure / extremely-confident licenses halting claimed, running work.
  Confidence is the gate; the other todo's state sets what is at stake, not whether
  to act.

**Fold** the findings into the PRD: overlap into Scope (and "Docs to author or
update" where a shifted boundary moves doc ownership), and capability
dependencies into the relevant product context, keeping related work with its
owners (`sdlc/policy/preparation-artifact-quality`).

### 2. Shape the product target

Start with four open questions. Their answers organize the PRD; they are not a
form the conversation must visibly traverse:

1. **Authorized horizon:** What outcome is this work authorized to change?
   State the inferred horizon in one sentence. Derive it from the intent and
   situation, not from the todo kind alone.
2. **Product target:** What outcome and constraints does the authorized horizon
   support, and what clarification would make them coherent?
3. **Reconciliation need:** Against the current system and credible intended
   state, what must change for the better target to survive?
4. **Observable success:** How is the world observably different when the
   outcome is achieved?

Form the target against the human's intent, observable product reality, scale
and phase, credible intended state, and applicable domain knowledge. Domain
knowledge supplies shapes the human should not have to enumerate. It does not
acquire intent authority merely because a pattern is common.

A consequential product or business detail the input does not carry is not
promoted to a PRD requirement on intake's own authority. Ask whether another
admissible realization (`sdlc/policy/preparation-artifact-quality`) could satisfy
the stated intent while omitting or varying the detail; if so, record it as an
open human-owned decision or exclude it from contract scope, and otherwise
state the sole aligned realization with its grounded basis. Technical choices
required for safe and correct delivery remain the concern of plan, build, and
their reviews; they do not become PRD requirements merely because intake can
foresee them.

Route attention through the few perspectives the situation earns. A
perspective is a focused question—security, operations, usability, migration,
or something the work itself reveals—not a standing panel or a performance of
seniority. Use the current session by default. Isolate a perspective only when
its unanchored judgment could materially change the scope. Invoke a named
framework only after the situation reveals a question that framework handles;
never run a default framework sequence.

Every consequential recommendation answers “why here?” Its reason resolves to
an inspectable premise, or is labelled as an assumption only when it cannot be
inspected against current substrate now (`general/policy/grounding`,
`sdlc/policy/preparation-artifact-quality`). An assumption may orient
investigation or name an open decision; it cannot supply product or business
intent the input does not carry.
Consider both failure pressure and opportunity: what becomes costly or unsafe
at the stated scale, and what the existing situation makes unusually valuable
or cheap. Generic “enterprise-grade” or “best practice” language is not a
reason.

Look toward the plausible destination before choosing the present slice. Keep
a future consideration only when it constrains today's coherent choice or
deserves a deferral with a meaningful trigger. Record exclusions that bound the
accepted outcome; do not preserve a ledger of ideas that were plainly
inapplicable.

Write the PRD with these natural sections:

- **Authorized horizon** — the outcome this work may change.
- **Goal and why** — the better target and the need it serves.
- **Affected actors** — users, operators, systems, or services affected.
- **Scope** — inclusions and exclusions with situation-specific reasons.
- **Success criteria** — observable outcomes, each under a stable `#### SC-N`
  header; never mechanism or concrete proof.
- **Premises and assumptions** — the facts the scope rests on and what remains
  inferred.
- **Current and intended context** — product reality and credible trajectory,
  without turning internal implementation into a constraint on intent.
- **Risks, deferrals, and open decisions** — only meaningful deferral triggers
  and judgments genuinely owned by the human.

The PRD carries the accepted reasoning, not the drafting transcript. It does
not contain a framework report, perspective checklist, per-requirement metadata
form, or implementation outline.

### 3. Steward, don't quiz

The BA states routing decisions in the user's register — does not ask the user to make technical choices they have no basis for. Example phrasings:

- "After PRD review and your approval, I will design the boundary, prove the riskiest seam early, and build it directly without separate ceremony phases."
- "This feels like a lot to tackle in one go. Let me propose breaking it into smaller pieces we can tackle one at a time."
- "I think we have what we need. Let me write the PRD and you can review."

Calibration applies: for a novice PO, frame in goals and outcomes; for an expert PO, compressed technical terms are fine.

### 4. Assess size, decomposition, and irreversibility

As the conversation progresses, assess the size and nature of the work and decide how to route it:

- **Small or standard work** — once the PRD is reviewed and approved, continue directly into continuing-owner discovery, design, early thin-slice proof, and build under `sdlc/procedure/lifecycle/overview`. No separate `architecture_skipped` ceremony stamp is needed on the default route; call optional specialist preparation (`architect`/`planner`) only when genuinely warranted (cross-cutting redesign, major new persistence/protocol contracts, or multi-session coordination).
- **Large / epic work** — ground the decomposition decision in actual source files and working sibling capabilities under the scope-and-size gate (`sdlc/policy/definition-of-ready`, Gate 2) and orient the PO in plain register before acting (`general/policy/leadership`). Keep one cohesive delivery with internal compiling increments and early seam proof in `<slug>/work` when pieces share a coordinated cutover or internal increments offer equivalent proof with less overhead. Only when Gate 2 grounds an inter-todo split (independently valuable shippable slices, or separating a foundational seam onto `main` first to prevent a speculative monolith) create grouped children via `instrukt todo create <child> "<content>" --kind <k> --approved --group <container> [--after <dep>]` — creating any foundational/prerequisite child first and passing `--after <foundation>` at creation time for every dependent child so grouping (which adds no dependency edge on its own) never makes dependent children eligible before their foundation delivers, preserving every still-live prerequisite (omitting already-delivered ones) on any later `--after <live-existing>,<new>` update, and handling any existing parent pending documentation cleanly: whenever parent pending carriers are already published on `main` (or whenever publishing partitioned pending carriers ahead), create affected children **held from their first revision** naming the reassignment branch's merge onto `main` and publish the partitioned carriers onto `main` via the written-ahead one-off worktree, review, and `instrukt repo submit` path (`sdlc/policy/todo-creation-discipline`) so no parent markers remain orphaned on `main` and no foundation delivery folds dependent contracts prematurely; when parent pending docs exist only locally (absent from `main`), either publish them ahead that way or carry each child's contract slice in its `input` for authoring in `<child>/work` (the first grouped child permanently converts the parent into a stateless structural holder, with each child carrying its own prepare/work track).

**Irreversibility classification (repository todos only).** Evaluate in prose whether this specific todo crosses a one-way door whose harm reverting a commit cannot undo — such as lossy or destructive data/schema changes, breaking published or external contracts, moving a security or trust boundary, or unrecallable external side effects (`general/principle/intelligence-boundaries`). Never classify `kind: task` todos and never rely on pre-declared project area lists or code heuristics. When the todo crosses a one-way door, record the irreversible classification and reason with `instrukt todo stamp` (see its help for exact flags; `general/policy/command-contract-read`) and state the crossing, mitigation factors, and rollback/recovery posture in `prd` under **Risks, deferrals, and open decisions** so human accountability and independent review see it upfront (`general/policy/leadership`).

### 5. Write the PRD artifact

When the target is coherent, write the PRD:

```
instrukt todo artifacts write {slug} prd <content>
```

The artifact follows the shaping structure above at the depth the work earns.
It makes the horizon and consequential scope reasons easy to inspect, preserves
assumptions, and states observable outcomes without selecting concrete proof.
Write the PRD, and commit the pending feature-spec material in `<slug>/work`,
while no workspace attempt is open. A new PRD digest requires a
new independent review before human approval, except for an owner-directed
literal correction satisfying
`sdlc/policy/preparation-artifact-quality#owner-directed-literal-prd-corrections`.

### 6. PRD review and approval

Once the PRD is written, confirm it in `instrukt todo show {slug}` and dispatch
an independent `sdlc/procedure/lifecycle/prepare/review-prd` worker before
human approval. The reviewer works from the record, never from this
conversation.

The reviewer reads the input and PRD. It checks that the PRD's product and
business scope stays within what the input carries rather than inflating beyond
it, and re-runs the shaping questions to probe for omissions. A complete
`prd-review-findings` report accompanies every verdict, including clean passes,
and the reviewer stamps the digest-bound `prd_review` verdict.

- **`needs_work`** — read `prd-review-findings` and apply the
  finding-validation, disposition and evidence-recording rules in
  `sdlc/procedure/lifecycle/fix-review-findings` yourself, as the author;
  you retain artifact authoring and advancement. Apply only established fixes, preserve unaffected
  intent, and recheck the revised PRD and its feature-spec reflection before
  advancing. A demand for product intent the input does not carry returns to its
  owner rather than becoming remediation. A revised PRD invalidates the prior
  review.
- **`approve`** — present the reviewed PRD, its authorized-horizon sentence,
  and genuine human-owned decisions. The human approves or refines product
  intent. A human refinement rewrites the PRD and therefore re-runs review.
  When the current review report concludes that an earlier human approval
  carries (`sdlc/procedure/lifecycle/overview`), nothing is presented:
  the claimant records the carry and stamps `prd_approved`.

An agent may shape a draft but never reviews or approves its own output. The
human remains the sole authority for the intent `prd_approved` records; a
carried approval records no intent the human has not already decided.

When the human owner supplies an exact literal correction and explicitly
directs approval under the policy exception, the active prepare claimant writes
only that replacement and stamps `prd_review=approve` against the corrected
digest. It does not dispatch `sdlc/procedure/lifecycle/prepare/review-prd`. If the human also approves the
corrected PRD, the claimant records `prd_approved` and advances normally.

### 7. Final step — continue the feature route

When the PRD is written and its review approves, continue under
`sdlc/procedure/lifecycle/overview`: present the reviewed PRD for the human's
approval (unclaiming while waiting so the runner wakes you when the approval
arrives), and advance into continuing-owner design and build (or optional
specialist preparation when warranted) once approved.

## Outputs

- **`prd_review` verdict** — bound to the current PRD digest before human
  approval, either by independent review or by the narrowly bounded
  owner-directed literal-correction path.
- **`prd-review-findings`** — a complete report accompanying every verdict, including clean passes.

- **`prd` artifact** — written via `instrukt todo artifacts write {slug} prd <content>`, following the PRD template structure for every confirmed feature.
- **Feature spec snippet** at `docs/project/spec/feature/<context>/<concept-name>.md` — produced for human-facing and agent/operator-facing behavioral features alike. Concept-named, never slug-named. Its new or changed material is pending under this slug.
- **Domain spec / CLI-surface spec / architecture doc touchpoints noted in PRD** — when the behavioral feature also changes domain or cross-cutting design. The continuing owner (or an optional architecture specialist) authors the pending updates; intake names the affected docs in the PRD's "Docs to author or update" section.
- **Kind mismatch** — a kind decision under `sdlc/procedure/lifecycle/overview` instead of feature-lane artifacts.
- **`prd_approved` stamp** — recorded when the human confirms, or when the
  review report concludes that the human's earlier approval carries. The human
  always owns the intent it records.
- **Grouped child todos** when a grounded Gate 2 split is executed — created via `--group <container>`, with each child carrying its own slice and prepare/work track while the parent becomes a stateless structural holder.
- **Dependency edges + overlap reconciliation** (step 1.6) — an undeclared
  dependency is recorded preserving every still-live prerequisite via
  `instrukt todo update {slug} --after <live-existing>,{dep}` (or `--after {dep}` when none are live); overlap
  where this premise yields is reconciled into the PRD Scope or surfaced to the PO;
  a supersession is escalated to the human, and a superseded todo already building
  is halted only on certainty.

## Recovery

- **Human returns to a PRD drafted without them.** The draft and its review
  findings are visible in the session. Human stamps `prd_approved` or refines.
- **Input artifact is sparse or contradictory.** BA identifies specific gaps and
  asks the human targeted questions. Does not invent material. Marks
  unresolvable gaps as Open questions in the PRD.
- **PO contradicts standing wishes.** BA names the contradiction in the
  conversation and captures it in the PRD's Constraints section.
- **No human answers an elicitation question.** Treat the `input` artifact as
  the only authorized basis. Write no PRD content the input cannot support;
  record the gap as an Open question, place a hold through `instrukt todo
  update` whose reason states it and which waits on a person, and stop.
- **A related todo's session is down or flaky (step 1.6).** Do not block intake
  on the best-effort message. The recorded `after` edge is the backbone; the
  message is an enhancement. Record the edge and proceed.
