---
eval: true
description: 'Feature-lane intake, performed by the todo-owner in its conversation with the human. Confirm observable behavior, shape the product target with its owner, and author the PRD and behavioral feature-spec contract before downstream derivation.'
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

You are the todo's `todo-owner`, and intake is your own work: you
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
- **Multi-pillar feature, slices INDEPENDENT** → load
  `sdlc/policy/todo-creation-discipline` on demand and apply its grouped-child
  partitioning rules (creating foundational children first with creation-time
  prerequisite ordering and reconciling parent pending carriers before
  proceeding). Create a container todo first, then one child per pillar through
  `instrukt todo create` (check command help for exact flags per
  `general/policy/command-contract-read`). A child that needs scope not present
  in the parent is a NEW todo, not a grouped child. Each child owns its own
  feature spec(s) 1:1; there is no shared feature spec across children. Each
  child has its own PRD workflow.artifact scoped to its slice. Children deliver
  independently.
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

### 1. Establish mode, ground first, and orient

Apply the artifact-discovery rule from `sdlc/policy/preparation-artifact-quality` first —
`instrukt todo artifacts list {slug}` — before assuming `input` is the only thing
present. A re-entry after later phases already ran may
carry `architecture`, `implementation-plan`, or a `log` breadcrumb; read
whatever exists that bears on re-orienting, not only the two cases below.

**Ground in repository reality before eliciting or drafting scope.** Before
asking the Product Owner or drafting scope, establish how the system already
serves the requested outcome. Trace the nearest working capability through its
governing contracts, the project's architecture `homes` map (when present), and
bounded-context owners (`sdlc/policy/preparation-artifact-quality`), and
reconcile the active todo landscape (Step 1.6). Identify exactly what remains
missing. Shape the smallest complete product change that closes that gap,
keeping capabilities owned elsewhere behind their existing contracts. Bring the
Product Owner only the remaining choices that materially change what people
receive, experience, or are exposed to, each with a grounded recommendation
and its consequences.

Carry that grounding forward: the bounded-context owners, `homes` entries,
working sibling trace, and surrounding-work facts established here remain hot
in this continuing `todo-owner` session and are captured in the PRD's
**Premises and assumptions** / **Current and intended context** and `log`, so
post-approval design and build extend this grounding rather than repeating it
cold (`sdlc/procedure/lifecycle/overview`).

Two cases determine where the PRD's basis comes from:

- **`input` artifact exists.** Read it in full before doing anything else. It
  may be a human dump or an agent-authored handoff; either carries the
  behavioral scope basis, while factual claims and named mechanisms remain
  premises to ground against current substrate and standing principles
  (`general/policy/human-contract`, `sdlc/policy/preparation-artifact-quality`).
  On first entry decide a mismatch as above. For a confirmed feature, ground in
  existing owners and capabilities first, then elicit only the genuine
  remaining human-owned product decisions.
  - When the human is present in this conversation, present the grounded scope
    and only those remaining product choices once, with grounded defaults and
    reasoning. If the human settles them and releases execution, amend `input`
    only when product intent materially changed (retaining original provenance
    and constraints and identifying this authorizing conversation per
    `sdlc/policy/todo-creation-discipline`; unchanged intent leaves `input`
    unchanged and records a concise `log` breadcrumb identifying this
    authorizing conversation session so `prd-reviewer` can verify the release
    directly).
  - If the human is unavailable and a genuine human-owned product choice
    remains open, name the gap against `@input`, place a hold through
    `instrukt todo update` whose reason states the open product question and
    which waits on a person (`sdlc/policy/todo-creation-discipline`), and stop
    before drafting. If `input` already settles all product choices, proceed to
    drafting; independent review will mark the draft as awaiting human
    authorization.
- **No `input` artifact, human is present.** The human is the PO. Ground in
  existing owners and capabilities first, then conduct elicitation directly in
  conversation and settle the product choices once before drafting.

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
- A **dormant prepared/unclaimed** todo this premise depends on → record the
  dependency edge through `instrukt todo update`, preserving every still-live
  prerequisite and omitting already-delivered ones
  (`sdlc/policy/todo-creation-discipline`; check command help for exact flags
  per `general/policy/command-contract-read`). The edge **records the ordering
  dependency that gates dispatch** — an unmet dependency holds the dependent
  until the dep is satisfied. That gate is the reliable backbone; the message
  above is the best-effort enhancement on top of it.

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

Keep the specification minimal to what this delivery owns
(`sdlc/policy/preparation-artifact-quality`): state the observable change this
delivery owns, and at an existing boundary state what the feature requests,
what it supplies, and how it responds to the result while referencing the
owning contract for everything that owner already provides. Every additional
requirement earns its place through an authorized product outcome that would
otherwise remain unsatisfied.

A consequential product or business detail the input does not carry is not
promoted to a PRD requirement on intake's own authority. Ask whether another
admissible realization (`sdlc/policy/preparation-artifact-quality`) could satisfy
the stated intent while omitting or varying the detail; if so, settle it with
the human during intake (or hold waiting on a person when no human is present)
or exclude it from contract scope, and otherwise state the sole aligned
realization with its grounded basis. Technical choices required for safe and
correct delivery remain the concern of design, build, and their reviews; they
do not become PRD requirements merely because intake can foresee them.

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
- **Current and intended context** — product reality, existing owners and
  homes, and credible trajectory, without turning internal implementation into
  a constraint on intent.
- **Risks and deferrals** — only meaningful deferral triggers, irreversibility
  crossing/mitigation/recovery when classified, and real risks. Genuine
  human-owned product choices are settled during intake (or held waiting on a
  person when no human is present) before writing the PRD, so the PRD carries a
  settled product outcome rather than a standing open-decisions list.

The PRD carries the accepted reasoning, not the drafting transcript. It does
not contain a framework report, perspective checklist, per-requirement metadata
form, or implementation outline.

### 3. Steward, don't quiz

The BA states routing decisions in the user's register — does not ask the user to make technical choices they have no basis for. Example phrasings:

- "Once we align on these choices and you give the go-ahead, I will write the PRD, have it independently reviewed against what we agreed, and move straight into design and build."
- "This feels like a lot to tackle in one go. Let me propose breaking it into smaller pieces we can tackle one at a time."
- "The existing contracts already cover the rest of this flow; only these two product choices remain before I take it from here."

Calibration applies: for a novice PO, frame in goals and outcomes; for an expert PO, compressed technical terms are fine.

### 4. Assess size, decomposition, and irreversibility

As the conversation progresses, assess the size and nature of the work and decide how to route it:

- **Small or standard work** — once the PRD is reviewed and approved, continue directly into continuing-owner discovery, design, early thin-slice proof, and build under `sdlc/procedure/lifecycle/overview`; call optional specialist preparation (`architect`/`planner`) only when cross-cutting redesign, major new persistence/protocol contracts, or multi-session coordination genuinely warrants it.
- **Large / epic work** — ground the decomposition decision in actual source files and working sibling capabilities under the scope-and-increments gate of `sdlc/policy/definition-of-ready` and orient the PO in plain register before acting (`general/policy/leadership`). Keep one cohesive delivery with internal compiling increments and early seam proof in `<slug>/work` when pieces share a coordinated cutover or internal increments offer equivalent proof with less overhead. Only when that gate grounds an inter-todo split (independently valuable shippable slices, or separating a foundational seam onto `main` first to prevent a speculative monolith), load `sdlc/policy/todo-creation-discipline` on demand and partition into grouped children under its grouped-child partitioning rules.

**Irreversibility classification (repository todos only).** Evaluate in prose whether this specific todo crosses a one-way door whose harm reverting a commit cannot undo — such as lossy or destructive data/schema changes, breaking published or external contracts, moving a security or trust boundary, or unrecallable external side effects (`general/principle/intelligence-boundaries`). Never classify `kind: task` todos and never rely on pre-declared project area lists or code heuristics. When the todo crosses a one-way door, record the irreversible classification and reason with `instrukt todo stamp` (see its help for exact flags; `general/policy/command-contract-read`) and state the crossing, mitigation factors, and rollback/recovery posture in `prd` under **Risks and deferrals** so human accountability and independent review see it upfront (`general/policy/leadership`).

### 5. Write the PRD artifact

When the target is coherent, write the PRD:

```
instrukt todo artifacts write {slug} prd <content>
```

The artifact follows the shaping structure above at the depth the work earns.
It makes the horizon and consequential scope reasons easy to inspect, preserves
assumptions, and states observable outcomes without selecting concrete proof.
Write the PRD, and commit the pending feature-spec material in `<slug>/work`,
while no workspace attempt is open. Every PRD digest requires an independent
review before `prd_approved` is recorded against it.

### 6. PRD review and approval

Once the PRD is written, confirm it in `instrukt todo show {slug}` and dispatch
an independent `sdlc/procedure/lifecycle/prepare/review-prd` worker before
recording `prd_approved`. The reviewer works independently from the todo record
and authorizing conversation, never trusting the author's summary.

The reviewer reads `input`, the PRD, pending feature-spec material, and
governing contracts. It verifies that the PRD's product and business scope
stays minimal to the gap this delivery owns, honors existing context owners and
homes, stays within authorized intent rather than inflating beyond it, and
re-runs the shaping questions to probe for omissions. A complete
`prd-review-findings` report accompanies every verdict, including clean passes,
and the reviewer stamps the digest-bound `prd_review` verdict.

- **`needs_work`** — read `prd-review-findings` and apply the
  finding-validation, disposition and evidence-recording rules in
  `sdlc/procedure/lifecycle/fix-review-findings` yourself, as the author;
  you retain artifact authoring and advancement. Apply only established fixes,
  preserve unaffected intent, and recheck the revised PRD and its feature-spec
  reflection before advancing. A demand for product intent the input does not
  carry returns to its owner rather than becoming remediation. A revised PRD
  invalidates the prior review and goes through independent review again.
- **`approve`** — read the report's `## Authorization and approval carry`
  conclusion (`sdlc/procedure/lifecycle/overview`):
  - **Verified prior human authorization** (or **carries** from an earlier
    `prd_approved` stamp) — the reviewer verified that the human already
    settled and released this exact outcome in the authorizing conversation (or
    that an earlier approval carries cleanly). Record `prd_approved` directly
    against the reviewed digest (citing the authorizing session or
    `--carry-from`) without presenting the same settled decisions a second
    time, and proceed straight into continuing-owner design and build.
  - **Awaiting human authorization** — no verified human intake release covers
    the drafted PRD yet (for example, an unattended draft from `input` alone,
    or a newly surfaced human-owned decision). Present the reviewed PRD, its
    authorized-horizon sentence, and any unresolved human-owned choice once.
    The human approves or refines product intent; a human refinement rewrites
    the PRD (and amends `input` when intent materially changed) and therefore
    re-runs independent review.

An agent may shape a draft but never reviews or approves its own output. The
human remains the sole authority for the intent `prd_approved` records;
recording verified intake authorization or a carried approval records only
intent the human has already decided.

### 7. Final step — continue the feature route

When the PRD is written and its independent review approves, continue under
`sdlc/procedure/lifecycle/overview`:
- When the review confirms verified prior human authorization (or carry),
  record `prd_approved` and advance immediately into continuing-owner design
  and build in this session, carrying forward the grounding already established
  at intake.
- When the review concludes the PRD is still awaiting human authorization,
  present the reviewed PRD once for the human's approval (unclaiming while
  waiting so the runner wakes you when approval arrives), and advance into
  continuing-owner design and build (or optional specialist preparation when
  warranted) once approved.

## Outputs

- **`prd_review` verdict** — independent verdict bound to the current PRD
  digest before `prd_approved` is recorded.
- **`prd-review-findings`** — a complete report accompanying every verdict,
  including clean passes and the `## Authorization and approval carry`
  conclusion.

- **`prd` artifact** — written via `instrukt todo artifacts write {slug} prd <content>`, following the PRD template structure for every confirmed feature.
- **Feature spec snippet** at `docs/project/spec/feature/<context>/<concept-name>.md` — produced for human-facing and agent/operator-facing behavioral features alike. Concept-named, never slug-named. Its new or changed material is pending under this slug.
- **Domain spec / CLI-surface spec / architecture doc touchpoints noted in PRD** — when the behavioral feature also changes domain or cross-cutting design. The continuing owner (or an optional architecture specialist) authors the pending updates; intake names the affected docs in the PRD's "Docs to author or update" section.
- **Kind mismatch** — a kind decision under `sdlc/procedure/lifecycle/overview` instead of feature-lane artifacts.
- **`prd_approved` stamp** — recorded once independent review approves and the
  human has authorized the intent (through verified attended intake release,
  post-review confirmation, or a verified carry from an earlier approval). The
  human always owns the intent it records.
- **Grouped child todos** when a grounded split under the scope-and-increments gate of `sdlc/policy/definition-of-ready` is executed — partitioned under `sdlc/policy/todo-creation-discipline`, with each child carrying its own slice and prepare/work track while the parent becomes a stateless structural holder.
- **Dependency edges + overlap reconciliation** (step 1.6) — an undeclared
  dependency is recorded through `instrukt todo update`, preserving every
  still-live prerequisite and omitting already-delivered ones
  (`sdlc/policy/todo-creation-discipline`); overlap where this premise yields
  is reconciled into the PRD Scope or surfaced to the PO; a supersession is
  escalated to the human, and a superseded todo already building is halted only
  on certainty.

## Recovery

- **Human returns to a PRD drafted without them.** The draft and its review
  findings are visible in the session. Human approves (`prd_approved`) or
  refines.
- **Input artifact is sparse or contradictory.** Ground in existing owners and
  capabilities first, then ask the human targeted questions for only the
  remaining human-owned product gaps. Do not invent product intent; if no human
  is present, place a hold waiting on a person naming the gap rather than
  drafting a PRD full of open questions.
- **PO contradicts standing wishes.** BA names the contradiction in the
  conversation and captures it in the PRD's Scope / Premises sections.
- **No human answers an elicitation question.** Treat the `input` artifact as
  the only authorized basis. Write no PRD content the input cannot support;
  name the gap against `@input`, place a hold through `instrukt todo update`
  whose reason states it and which waits on a person, and stop before drafting.
- **A related todo's session is down or flaky (step 1.6).** Do not block intake
  on the best-effort message. The recorded `after` edge is the backbone; the
  message is an enhancement. Record the edge and proceed.
