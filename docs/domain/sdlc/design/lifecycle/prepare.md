---
description: 'Prepare phase design: todo-orchestrator performs feature intake with independent PRD review and human approval, and owns continuing technical discovery directly (with optional specialist architect/planner passes when scale or contention warrants them).'
---

# Prepare — Design

## Required reads

- [sdlc/design/lifecycle/overview](overview.md)

## Purpose

Define how preparation turns a problem impulse into grounded intent and
falsifiable technical direction for continuing engineering ownership.

One continuing `todo-orchestrator` drives the todo in prose from the factual
ledger. For `feature` work it performs intake itself in the human's
conversation, routes the PRD through independent `prd-reviewer`, and obtains
human PRD approval. Once intent is settled, the continuing engineering owner
handles discovery, its build-entry note in `implementation-plan`, and early
thin-slice proof directly in `<slug>/work` by default — invoking optional
specialist `architect` or `planner` passes (and their reviewers) when
cross-cutting scale, multi-session coordination, or architectural contention
warrants separate artifacts.

## Inputs/Outputs

**Inputs**

- whatever the todo carries: a brain dump (`input`), existing artifacts, or
  any other starting state — all treated as input to the process
- the codebase, project `homes`, and working sibling capabilities (ground truth)
- the todo list (signal about project direction and overlapping shared-contract work)
- applicable documentation and domain context
- whether a human is in the conversation, read from the conversation itself

**Outputs**

- `prd` (intake, `kind: feature`) — plus the feature spec snippet with Gherkin for Category A work
- concise build-entry note in `implementation-plan` (plus optional `log` design notes, or optional `architecture` + pending design snippets and formal `implementation-plan` when specialist passes run)

## Invariants

- One continuing `todo-orchestrator` drives the lifecycle in prose from the
  factual ledger (`instrukt todo show <slug> --json`), retaining its configured
  frontier model through repository delivery (`sdlc/procedure/lifecycle/overview`).
- Feature intake (`sdlc/procedure/lifecycle/prepare/intake`) is the
  orchestrator's own work so the human's words reach the PRD's author directly,
  with independent `prd-reviewer` review before human approval (`prd_approved`
  enforced in code before build or finalization).
- Separate `architect`/`architecture-reviewer` and `planner`/`plan-reviewer`
  passes are optional callable specialists (with `plan-reviewer` also gating
  irreversible sign-off on the build-entry note). Technical designs and plans
  remain falsifiable hypotheses subject to revision whenever early executable
  proof or implementation evidence contradicts them.
- Human refinement of intent invalidates downstream approvals and re-enters
  intake.
- Automation supplies supporting facts for judgment; it does not decide
  scope, trade-offs, or design quality on its own.
- **Gherkin (`Given / When / Then`) belongs in the feature spec snippet, not in `prd`.**
  PRD success criteria are outcome-shaped in the product owner's language —
  observable indicators of success without pre-imposing the test author's
  grammar. For Category A work, intake authors the Gherkin behavioral
  contract directly into the feature spec snippet (derived from those
  outcome-shaped criteria); for Category B/C work there is no Gherkin
  artifact. Carrying Gherkin in the PRD pushes the PO into a downstream
  author's format.

## Primary flows

### Composable preparation primitives

`todo-orchestrator` routes preparation in prose from the factual ledger rather
than a fixed state machine:

| Primitive | Procedure | Role | Default / Gate |
| --- | --- | --- | --- |
| Intake (`feature`) | `sdlc/procedure/lifecycle/prepare/intake` | `todo-orchestrator` + `prd-reviewer` | Required for `feature`; `prd_approved` (human gate) |
| Discovery & build-entry note | `sdlc/procedure/lifecycle/overview`, `sdlc/procedure/lifecycle/work/build` | `todo-orchestrator` (continuing owner) | Default for all repo work; adversarial peer challenge on consequential turns; `plan-reviewer` before human sign-off when irreversible |
| Architecture (optional) | `sdlc/procedure/lifecycle/prepare/architecture` | `architect` (+ optional `architecture-reviewer`) | Optional specialist for substantial cross-cutting structural work |
| Plan (optional) | `sdlc/procedure/lifecycle/prepare/plan-draft` | `planner` (+ optional `plan-reviewer`) | Optional specialist when coordination or multi-session resumption warrants a formal plan |

### Intake

`todo-orchestrator` interviews the Product Owner — the human — and fills the PRD template
via elicitation. PRD success criteria are outcome-shaped, in PO language. For
Category A work it also authors the feature spec snippet's Gherkin acceptance
scenarios in `<slug>/work`. It writes the PRD, dispatches independent
`prd-reviewer`, and presents the reviewed PRD for human approval. The human is
the sole authority on PRD correctness because only the human owns intent.

### Optional specialist passes (architecture, plan)

When scale, cross-cutting structural change, or multi-session coordination
warrants a dedicated specialist pass, `todo-orchestrator` dispatches
`architect` or `planner` in `<slug>/work` and optionally its independent
reviewer (`architecture-reviewer` / `plan-reviewer`). Otherwise, the continuing
owner records its concise build-entry note in `implementation-plan` (running
`plan-reviewer` before human sign-off when irreversible), crosses
`--build-started`, and proceeds directly into thin-slice executable proof and
implementation.

### No human in the conversation

With no human to interview, intake has no source for product intent beyond the
`input` artifact. A basis rich enough to write the PRD from proceeds to
authoring; a sparse or ambiguous one stops the prepare flow against `@input`
rather than producing a PRD nothing authorized. `prd_approved` is the human's
gate either way, so the chain pauses there until the human engages. Once the
PRD is approved, engineering delivery proceeds autonomously under the
continuing owner and independent review.

### Refinement

When the human refines intent, re-enter intake with the delta (downstream
approvals invalidate). Technical refinements within settled intent are handled
directly by the continuing engineering owner in `<slug>/work` (or routed to an
optional specialist pass if one is active).

### Drift

When the factual ledger reports that artifact-referenced paths, snippets, or
dependencies changed since a preparation artifact was authored, the continuing
engineering owner — or an optional dispatched
`sdlc/procedure/lifecycle/prepare/drift-analyze` worker — adjudicates and
stamps `--drift-reviewed` as `cosmetic` or `substantive`. Substantive drift
invalidates affected reviews (and PRD approval for substantive PRD drift) so
the affected artifact is re-derived before continuing.

## Failure modes

- PRD success criteria stay vague because intake elicitation was shallow.
- The BA front-loads Gherkin into the PRD instead of the feature spec
  snippet, pushing the PO into a test author's grammar.
- A procedure drifts into orchestrator-shaped action (dispatching workers
  for sub-phases) instead of doing the phase work itself.
- A PRD the human has never approved is auto-stamped `prd_approved`
  without the human's review.
- Reviewer findings cannot be addressed by the active procedure, and the
  chain grinds rather than surfacing the blocker.
- Drift is detected but the affected phase isn't re-derived, leaving
  downstream artifacts grounded in stale upstream truth.

## See Also

- [sdlc/procedure/lifecycle/overview](../../procedure/lifecycle/overview.md) —
  the unified prose-routed lifecycle playbook
- [sdlc/procedure/lifecycle/prepare/intake](../../procedure/lifecycle/prepare/intake.md)
- [sdlc/procedure/lifecycle/prepare/architecture](../../procedure/lifecycle/prepare/architecture.md)
- [sdlc/procedure/lifecycle/prepare/plan-draft](../../procedure/lifecycle/prepare/plan-draft.md)
