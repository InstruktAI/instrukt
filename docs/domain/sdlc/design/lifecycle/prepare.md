---
description: 'Prepare phase design: todo-owner performs feature intake with independent PRD review and human approval, and owns continuing technical discovery directly (with optional specialist architect/planner passes when scale or contention warrants them).'
---

# Prepare — Design

## Required reads

- [sdlc/design/lifecycle/overview](overview.md)

## Purpose

Define how preparation turns a problem impulse into grounded intent and
falsifiable technical direction for continuing engineering ownership.

One continuing `todo-owner` drives the todo in prose from the factual
ledger. For `feature` work it grounds in existing homes, owners, working
siblings, and active todos first, settles remaining product choices once with
the human in conversation, authors the PRD and pending feature-spec scenarios,
and routes them through independent `prd-reviewer` before `prd_approved` is
recorded. Once intent is settled, the continuing engineering owner carries that
grounding directly forward into design and early thin-slice proof in
`<slug>/work` by default — invoking optional specialist `architect` or
`planner` passes (and their reviewers) when cross-cutting scale, multi-session
coordination, or architectural contention warrants separate artifacts.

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
- `diagnosis` carrying its peer challenge (non-obvious `kind: bug`)
- optional `log` design notes (or optional `architecture` + pending design snippets and formal `implementation-plan` when specialist passes run)

## Invariants

- One continuing `todo-owner` drives the lifecycle in prose from the
  factual ledger (`instrukt todo show <slug> --json`), retaining its configured
  frontier model through repository delivery (`sdlc/procedure/lifecycle/overview`).
- Feature intake (`sdlc/procedure/lifecycle/prepare/intake`) is the
  orchestrator's own work: `todo-owner` grounds in `homes`, governing
  contracts, bounded-context owners, nearest working siblings, and active todos
  before eliciting from the human or drafting scope so the PRD stays minimal to
  the gap this delivery owns. Independent `prd-reviewer` verifies fidelity,
  ownership boundaries, and authorization coverage before `prd_approved` is
  recorded (`prd_approved` enforced in code before build or finalization).
- Grounding established at intake stays hot in the continuing `todo-owner`
  session and carries forward into design and build through the PRD and `log`
  rather than being re-mandated cold at later stages.
- Separate `architect`/`architecture-reviewer` and `planner`/`plan-reviewer`
  passes are optional callable specialists. Technical designs and plans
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

`todo-owner` routes preparation in prose from the factual ledger rather
than a fixed state machine:

| Primitive | Procedure | Role | Default / Gate |
| --- | --- | --- | --- |
| Intake (`feature`) | `sdlc/procedure/lifecycle/prepare/intake` | `todo-owner` + `prd-reviewer` | Required for `feature`; `prd_approved` (human gate) |
| Diagnosis (non-obvious `bug`) | `sdlc/procedure/lifecycle/prepare/diagnose` | `todo-owner` + independent peer | Required before a fix when the cause is not directly visible; every written `diagnosis` is challenged (`sdlc/policy/peer-invocation`) |
| Discovery & design | `sdlc/procedure/lifecycle/overview`, `sdlc/procedure/lifecycle/work/build` | `todo-owner` (continuing owner) | Default for all repo work; adversarial peer challenge on consequential turns; `--build-started` activates native irreversibility sign-off wait when enabled |
| Architecture (optional) | `sdlc/procedure/lifecycle/prepare/architecture` | `architect` (+ optional `architecture-reviewer`) | Optional specialist for substantial cross-cutting structural work |
| Plan (optional) | `sdlc/procedure/lifecycle/prepare/plan-draft` | `planner` (+ optional `plan-reviewer`) | Optional specialist when coordination or multi-session resumption warrants a formal plan |

### Intake

`todo-owner` grounds in existing homes, owning contracts, the nearest working
sibling, and active todos first, then brings the Product Owner only the
genuine remaining product choices with grounded defaults and reasoning. Once
the human settles those choices and releases execution (recording material
intent refinements in `input` only when intent changed), `todo-owner` writes
the settled PRD with outcome-shaped success criteria in PO language and, for
Category A work, authors the feature spec snippet's Gherkin acceptance
scenarios in `<slug>/work`. Independent `prd-reviewer` audits fidelity,
minimal specification, ownership boundaries, and authorization coverage before
`prd_approved` is recorded. When `prd-reviewer` approves and confirms that the
human's attended intake release already covers the exact PRD (or that an
earlier approval carries), `todo-owner` records `prd_approved` directly and
continues into design and build without re-asking the human; when authorization
is still owed (for example, an unattended draft), `todo-owner` presents the
reviewed PRD once for human approval. The human remains the sole authority on
intent.

### Optional specialist passes (architecture, plan)

When scale, cross-cutting structural change, or multi-session coordination
warrants a dedicated specialist pass, `todo-owner` dispatches
`architect` or `planner` in `<slug>/work` and optionally its independent
reviewer (`architecture-reviewer` / `plan-reviewer`). Otherwise, the continuing
owner classifies irreversibility, crosses `--build-started` directly without a
placeholder `implementation-plan`, and proceeds into thin-slice executable proof
and implementation.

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

- Intake elicits or drafts scope before grounding in existing homes and owners,
  absorbing capabilities owned elsewhere or questioning already-settled choices.
- Already-settled choices from attended intake are presented a second time as
  open decisions instead of proceeding once independent `prd-reviewer` verifies
  the human's intake release.
- PRD success criteria stay vague because intake elicitation was shallow.
- The BA front-loads Gherkin into the PRD instead of the feature spec
  snippet, pushing the PO into a test author's grammar.
- A procedure drifts into orchestrator-shaped action (dispatching workers
  for sub-phases) instead of doing the phase work itself.
- Recording `prd_approved` with no verified human authorization (from attended
  intake or post-review confirmation) or verified carry from an earlier
  approval.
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
