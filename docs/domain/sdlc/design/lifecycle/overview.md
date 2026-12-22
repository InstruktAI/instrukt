---
description: 'Top-level software development lifecycle design: shared artifact authority, continuing ownership and independent boundaries, rigor model, and phase boundaries.'
visibility: internal
---

# SDLC Overview — Design

## Required reads

- [sdlc/principle/externalized-structural-context](../../principle/externalized-structural-context.md)

## Purpose

Define the top-level software development lifecycle used by the platform.

This design is intentionally above machine implementation details. It defines:

- the phase boundaries of the lifecycle
- the authority relationship between lifecycle artifacts
- the split between continuing engineering ownership and independent boundaries
- the split between automation and judgment

The lifecycle is designed for autonomy without losing rigor.

## Inputs/Outputs

**Inputs**

- problem impulse, context, and existing artifacts
- current codebase and system reality
- computed supporting context where automation can provide it

**Outputs**

- aligned lifecycle artifacts
- implemented software change
- reviewed and integrated system change

## Invariants

- Downstream work derives from upstream artifact authority instead of
  re-inventing it (`input`, approved `prd` for features, verified `diagnosis`
  for bugs).
- PRD intent and feature-spec acceptance scenarios stay in the same hot scope
  at intake so acceptance does not drift from intent.
- One continuing engineering owner carries repository reality, design, early
  executable seam proof, implementation, testing, pending docs, and remediation
  continuously inside `<slug>/work`; optional specialist phases (`architecture`,
  formal multi-task `implementation-plan`) derive from upstream intent when
  scale, cross-cutting risk, or multi-session coordination warrants them.
- Automation computes what can be computed so human and AI judgment can focus on
  interpretation, architectural trade-offs, and decisions.
- Structural context is an SDLC input where available; it does not replace
  judgment.
- Humans enter at explicit product, exposure, and irreversibility touchpoints
  rather than technical arbitration or accidental process breaks.
- Independent verification holds the hard trust boundaries: exclusive workspace
  attempts, independent exact-SHA static review (`build-reviewer`) and live
  behavioral verification (`verifier`), human approval/irreversibility gates,
  and integrator-only `main`.

## Primary flows

### Prepare (Product Intent & Optional Specialist Shaping)

For `kind: feature`, Prepare turns a product impulse into an independently
reviewed, human-approved `prd` and pending feature-spec scenarios authored by
the continuing owner (`todo-owner`) directly with the human. For
`change` and `bug` work, Prepare settles root cause and moves straight into
continuing-owner discovery, design, and build. For a non-obvious bug the
continuing owner writes a `diagnosis`, and an independent peer challenges it
before any fix is written (`sdlc/procedure/lifecycle/prepare/diagnose`).

Produces:

- `prd` + pending feature-spec scenarios (for `kind: feature`)
- `diagnosis` (for non-obvious `kind: bug`)
- optional `log` design notes (or optional specialist `architecture` and formal
  multi-task `implementation-plan` when scale, cross-cutting risk, or
  multi-session coordination warrants them)

Rigor is preserved by:

- grounding once in repository reality (architecture `homes`, owning contracts,
  working sibling flow, relevant specs, overlapping work) before intake
  elicitation and carrying that grounding forward in the continuing
  `todo-owner` session into design and build (orienting in full on cold entry)
- keeping acceptance scenarios close to intent while context is hot
- independent `prd-reviewer` verification of fidelity, ownership boundaries,
  and authorization coverage before `prd_approved` is recorded on features
- adversarial peer challenge (`sdlc/policy/peer-invocation`) of every written
  `diagnosis`, and of consequential architectural choices for substantial,
  cross-cutting, or external-boundary work before committing broad code (a
  routine localized change without a `diagnosis` needs none)

### Work (Continuing Engineering Ownership)

Work realizes approved intent in `<slug>/work` through one continuing
engineering owner.

Flow:

- orient in repository reality & record any design note in `log` (or invoke
  optional specialist `architecture` / formal `implementation-plan`)
- classify irreversibility & cross `--build-started` build entry (activating
  native irreversibility sign-off waiting when enabled and owed)
- prove the riskiest seam in an early thin compiling slice, then implement,
  test, and author pending docs with continuous deterministic checks
- independent exact-SHA static review (`build-reviewer`) + live verification
  (`verifier`)
- remediate directly or reconsider/simplify the design upward, then re-verify
  until independently approved

Rigor is preserved by:

- continuing repository understanding from discovery through remediation inside
  one engineering owner
- four-tier engineering judgment (*Outcomes & invariants → Architectural
  economy → Proportionate cost/resilience → Local craft*)
- whole-change consequence-based independent review and orthogonal black-box
  live verification on the exact candidate HEAD
- re-validating every fix and pruning flawed mechanisms instead of layering
  defensive patches

### Integration

Integration turns locally valid changes into globally safe system truth under
concurrent delivery.

Rigor is preserved by:

- considering queue context and overlap before landing
- making sequencing explicit instead of accidental
- requiring focused behavioral verification whenever concurrent deliveries or a
  moved `main` touch a shared invariant
- validating cutover safety and post-landing system coherence

### Ownership and independence boundaries

The lifecycle separates **continuing engineering ownership** from
**independent judgment at hard boundaries**:

| Lifecycle boundary          | Owner                                                | Independent check                                        |
| --------------------------- | ---------------------------------------------------- | -------------------------------------------------------- |
| Feature `prd` & scenarios   | `todo-owner` (grounds first, settles once with human) | `prd-reviewer` verifies fidelity & authorization before `prd_approved` |
| Bug `diagnosis`             | `todo-owner`                                         | adversarial peer challenges every written diagnosis before a fix (`sdlc/policy/peer-invocation`) |
| Discovery, design & build   | `todo-owner` (or optional specialists)        | adversarial peer (`sdlc/policy/peer-invocation`, on consequential architectural work) |
| Candidate static review     | —                                                    | independent `build-reviewer` (whole-change, exact HEAD)  |
| Live behavioral proof       | —                                                    | independent `verifier` (black-box, exact HEAD)           |
| Remediation & simplification| `todo-owner` (or delegated producer)          | fresh exact-SHA `build-reviewer` + `verifier`            |
| Promotion to `main`         | standing `integrator`                                | required CI checks + shared-invariant behavioral check   |

Integration guards both intended system behavior and mechanical/cutover safety
simultaneously before advancing `main`.

### Shared rigor model

The lifecycle preserves rigor by combining:

- continuing ownership inside `<slug>/work` with repository-first orientation
- explicit upstream intent authority and human product/irreversibility gates
- adversarial peer challenge of every written `diagnosis` before a fix
- early executable proof of the riskiest seam and adversarial peer challenge on
  consequential architectural choices before broad expansion
- independent whole-change review and live verification bound to exact SHAs
- aggressive supporting automation that computes facts for judgment

### Persistent quality focus points

These are continuous pressures across the lifecycle, not isolated later phases:

- correctness
- security
- maintainability
- performance
- observability
- operability
- simplicity
- integration fit
- product fidelity

## Failure modes

- Feature-spec acceptance scenarios drift from PRD intent because they are
  written cold or too late.
- Fragmented handoffs across separate sessions lose repository context and turn
  design flaws into defensive local patches.
- Review focuses on shallow surface checklists instead of judging whole-change
  architectural economy, real defects, and intent fidelity.
- Risky runtime or migration seams remain unproven until late integration.
- Integration is treated as "merge after approval" instead of concurrency-safe
  system convergence.
- Structural context is unavailable or ignored, causing grep-driven planning,
  duplicated paths, zombie code, and hidden impact.

## See Also

- [sdlc/procedure/lifecycle/overview](../../procedure/lifecycle/overview.md) —
  operational steps and factual-ledger commands for executing this lifecycle
