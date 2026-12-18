---
description: 'Work phase design: continuing engineering ownership from thin-slice proof through implementation, independent whole-change review, live verification, and upward design reconsideration.'
visibility: internal
---

# Work — Design

## Required reads

- [sdlc/design/lifecycle/overview](overview.md)

## Purpose

Define how authorized intent is realized into economical, verified code through
continuing engineering ownership paired with independent exact-SHA review and
live behavioral verification.

## Inputs/Outputs

**Inputs**

- `input` (and approved `prd` for features, or settled `diagnosis` for bugs)
- project `homes`, domain specs, and working sibling capabilities
- in-scope feature-spec scenarios
- concise build-entry note in `implementation-plan` (or optional specialist
  `architecture` and formal `implementation-plan` when specialist passes ran)
- computed supporting context and evidence where automation can provide it

**Outputs**

- implemented change and pending contract updates in `<slug>/work`
- independent whole-change review findings (`build_review`) and live verification findings (`--verification`)
- approved, verified exact candidate HEAD ready for integration

## Invariants

- Authorized intent (`input`, approved `prd`, `diagnosis`) and standing
  invariants bind delivery; technical designs and optional plans are
  falsifiable hypotheses, not stone tablets.
- One continuing engineering owner (`todo-orchestrator`) normally owns
  discovery, thin-slice proof, implementation, pending docs, and remediation
  directly in `<slug>/work` while no child workspace attempt is open; a
  delegated `builder` worker is optional when delegation earns its keep (and
  never edits upstream prepare artifacts while delegated).
- Independent exact-SHA static review (`build-reviewer`) always runs in a
  separate session distinct from every writer; when live behavioral verification
  executes (Tier 1 or Tier 2 under `sdlc/policy/live-verification`),
  independent `verifier` likewise runs in a separate session distinct from
  every writer (Tier 0 prose or deterministic changes admit `tier_0_skip` under
  `sdlc/policy/live-verification` without dispatching `verifier`).
- Fixes are treated as new work that must be re-reviewed, and repeated
  failures on the same invariant or disproportionate machinery trigger upward
  design reconsideration rather than symptom patching.
- Automation supplies supporting evidence and mechanical integrity checks,
  while engineering judgment governs architectural economy, review, and fixes.

## Primary flows

### Build

Goal:

- prove risky seams early via a thin executable slice, then realize authorized
  intent economically with continuous deterministic checks

Lead/support:

- Continuing engineering owner (`todo-orchestrator`, or optional delegated `builder`) leads
- Independent adversarial peer supports on consequential architectural turns

How rigor is preserved:

- execution stays bound to authorized intent, project `homes`, single
  bounded-context ownership, and ongoing architectural-cost interrogation
- risky seams compile and run against real contracts early before broad expansion

Automation supplies:

- structural context, impact clues, and available mechanical checks
- diffable evidence, test execution, and other computable support

Human/AI touchpoint:

- AI performs most implementation work
- humans enter when trade-offs, risk, or domain meaning cannot be delegated

Exit condition:

- the realized change is coherent against the full artifact chain, not just
  against local convenience

### Review

Goal:

- validate the built change whole against intent, architectural economy,
  correctness, security/privacy, and real-boundary proof

Owner / independence:

- independent `build-reviewer` executes whole-change static review on the exact
  committed candidate HEAD
- independent `verifier` executes black-box live behavioral verification on the
  real runtime surface when warranted (`sdlc/policy/live-verification`)

How rigor is preserved:

- review asks whether the right thing was built economically and correctly
  without sharing authoring context with the producer
- orthogonal static and black-box checks catch both design/structural defects
  and real-surface behavioral escapes

Automation supplies:

- exact committed diffs, failing/passing evidence, ledger state, and other
  factual review inputs where available

Human/AI touchpoint:

- AI performs independent review and live verification
- humans enter where product acceptance, exposure, or irreversibility requires
  explicit human judgment

Exit condition:

- findings are explicit and evidence-backed enough to either approve the exact
  HEAD or send it back for targeted remediation or design reconsideration

### Fix and re-review

Goal:

- resolve valid findings (or simplify flawed mechanisms upward) without losing
  alignment with authorized intent

Owner / independence:

- continuing engineering owner (`todo-orchestrator`, or optional delegated
  producer when one wrote the change) leads remediation and design
  reconsideration
- independent `build-reviewer` (and `verifier` where warranted) re-verify the
  resulting exact HEAD

How rigor is preserved:

- fixes remain bound to authorized intent and engineering precedence
- every remediation round closes by independently re-validating the exact
  resulting commit rather than assuming patches are safe

Automation supplies:

- rerun evidence, changed-scope evidence, and other mechanically generated
  support for confirming whether the fix truly addressed the finding

Human/AI touchpoint:

- AI performs most fix work
- humans enter when findings reveal a deeper mismatch in intent, acceptance, or
  allowable trade-offs

Exit condition:

- the review loop closes only when the change is approved, not when the builder
  subjectively feels done

### Work loop matrix

| Step | Main question | Owner | Rigor mechanism |
| --- | --- | --- | --- |
| `build` | Can we prove risky seams early and realize authorized intent economically? | Continuing engineering owner (`todo-orchestrator`, or optional `builder`) | Bound to authorized intent, `homes`, single-context ownership, thin-slice proof, and ongoing architectural-cost interrogation |
| `review` | Is this change a good, economical evolution serving the authorized outcome? | Independent `build-reviewer` | Whole-change evaluation across five lenses, primary-source baseline first, consequence-based blocking findings |
| `fix` | Should we fix locally or reconsider the design? | Continuing engineering owner (or optional `builder`) | Re-reviewed on exact HEAD; repeated invariant failure or disproportionate machinery reopens the design |

## Failure modes

- builders optimize only for passing specs or only for checking off plan tasks
- review checks local correctness but misses intent drift
- fixes become narrow patches that introduce new misalignment or churn
- teams treat approval as a one-pass outcome instead of an iterative convergence
  loop

## See Also

- [sdlc/procedure/lifecycle/overview](../../procedure/lifecycle/overview.md) —
  operational steps for executing the unified lifecycle
