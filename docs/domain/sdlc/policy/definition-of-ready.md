---
eval: true
description: 'Definition of Ready gates for work items before they enter implementation. Establishes required inputs, scope clarity, and verification readiness.'
visibility: internal
---

# Definition Of Ready — Policy

## Rules

A todo is **Ready** only when all gates below are satisfied. If any gate fails,
the item is blocked until it is clarified, split, or deferred.

Gates (all required):

1. **Intent & success**

- The authorized outcome horizon is explicit.
- The target is richer than the input where situation-specific domain
  intelligence earns that enrichment, without converting advice into human
  intent.
- Consequential inclusions and exclusions explain why they belong here,
  resting on inspectable premises or named assumptions.
- Success criteria describe observable outcomes rather than mechanisms or
  concrete proof.
- For `kind: feature` (and any todo carrying a PRD), product intent passes
  independent PRD review before human approval (`prd_approved`) is recorded
  against the PRD. For no-PRD work (`change` or
  `bug`), the continuing engineering owner's design/scope (or optional
  `implementation-plan`'s _Intent & scope_ when drafted) stays anchored to
  `input` (and `diagnosis` for bugs) and is checked at independent build review
  (or optional plan review).

2. **Scope, increments & engineering feedback**
   - **Separate product cutover from engineering increments.** An indivisible
     product outcome (one eventual activation or user-visible cutover) does not
     require an indivisible engineering feedback cycle. Before build entry on
     substantial work, identify the riskiest seam or external boundary and the
     thin compiling increment that will prove it first; execute that thin
     increment immediately after crossing build entry (`--build-started`) and
     challenge its interfaces before expanding the rest of the delivery.
   - Cross-cutting changes are called out explicitly and justified against the
     nearest existing end-to-end operation.
   - Every behavior, invariant, state transition, validation rule, and
     vocabulary decision has one named bounded-context owner. Cross-context
     work is partitioned into owner-local changes joined by explicit contracts;
     todo coherence never creates shared ownership.
   - Multiple phases remain inside one todo (using compiling increments and
     early seam proof in `<slug>/work`) when they share an indivisible product
     cutover, or split into dependent todos when independent increments can
     land cleanly behind an inactive setting or deliver standalone value.

   **Splitting heuristics — ground in code before deciding:**
   - **Ground first.** Open the actual source files and working sibling
     capabilities before deciding whether to stage increments in one worktree
     or split into dependent todos. Judge architectural risk, new durable
     state, and blast radius — not file counts or task counts. Never decide
     from the input description alone.
   - **Coherence vs. feedback risk.** One cohesive behavior normally stays one
     todo. Split into dependent todos either when pieces are independently
     valuable OR when separating a foundational seam (for example, a runtime
     adapter capability, a shared schema migration, or a reusable domain
     extension) prevents a speculative monolith and lets the seam be verified
     independently on `main` before dependent work builds on it.
   - **Treat detailed inputs as hypotheses, not mechanical scripts.** A detailed
     input naming files or mechanisms does not mean brownfield discovery is
     finished; verify every named seam against current code and external
     contracts before committing to it.
   - **Coordination cost.** Splitting creates inter-todo dependencies and
     sequencing overhead; where compiling increments inside one `<slug>/work`
     worktree provide the same early proof with less overhead, prefer internal
     increments.

3. **Delivery quality**

- The testing contract applies by default unless the project explicitly opts out (`sdlc/policy/testing`).
- Edge cases and error paths are addressed or explicitly deferred with a
  meaningful trigger.
- Definition of Done applies and is not contradicted by the task.

4. **Approach known**

- The preparation design focuses in `sdlc/policy/preparation-artifact-quality`
  have informed the approach and its independent challenge. Material choices
  have source-grounded reasons; a named helper or interface is not evidence that
  the complete approach has been assessed.
- Current patterns and credible intended state have been assessed against
  the approved target.
- Reuse is the default when it serves the target; any adaptation,
  replacement, retirement, or deliberate divergence has a grounded reason.
- Remaining unknowns have a concrete next contribution and owner within the
  authorized scope; their existence does not authorize a research or verification
  capability (`sdlc/policy/todo-creation-discipline`).
- No architectural decision that could change the plan remains unresolved.
- Every plan task names both its bounded-context owner and its architectural
  layer inside that context. Every crossing names the published command,
  query, event, or type through which the consumer depends on the owner.

5. **Research complete (when applicable)**
   - Third-party tools, libraries, or integrations have been researched.
   - Sources are authoritative and documented in the findings.
   - If no third-party dependencies exist, this gate is automatically satisfied.
   - Triggered when the change introduces or modifies third-party tooling/integrations.
6. **Security awareness (when applicable)**
   - If the change introduces or modifies API endpoints, authentication or
     authorization boundaries, data handling, user input paths, or credential
     management, or changes the protection a delivery relies on, the continuing
     owner's design (or optional implementation plan) must identify security
     implications and concrete mitigations.
   - If the change has no security surface, this gate is automatically satisfied.
   - Triggered by changes to trust boundaries, data flows or security controls.
7. **Performance sensitivity (when applicable)**
   - If the change touches hot paths, large dataset operations, latency-critical
     flows, or resource-intensive operations: the continuing owner's design (or
     optional implementation plan) must note the performance constraints and
     address them proportionately.
   - If the change is not performance-sensitive, this gate is automatically
     satisfied.
   - Triggered when the change affects throughput, latency, or resource
     consumption.
8. **Dependencies & preconditions**
   - Prerequisite tasks are listed and blocked if needed.
   - Required configs, access, and environments are known.
   - Required external systems are reachable or stubbed.
9. **Integration safety**
   - The change can be merged incrementally without destabilizing main.
   - Entry/exit points are explicit; rollback or containment exists if risky.
10. **Tooling impact (only if applicable)**
    - If the work changes tooling or scaffolding, the relevant scaffolding
      procedure is updated and verified once.
    - If tooling is unchanged, this gate is automatically satisfied.

Decision:

- **Ready**: proceed to the work phase (build).
- **Not Ready**: block the item until remediation is complete.

Remediation playbook:

- Horizon or product judgment unclear → retain the unresolved human-owned
  decision and return to intent shaping.
- Generic or unsupported scope → replace recital with a situation-specific
  reason, inspectable premise, or named assumption.
- Valuable outcome omitted → re-run the open shaping questions and revise the
  current slice.
- Too large for one uninterrupted execution context → stage compiling
  increments with early seam proof inside `<slug>/work` and durable resumption
  notes first; split into dependent todos when pieces are independently
  shippable and valuable OR separating a foundational seam lets it verify
  independently on `main` before dependent work builds on it.
- Unknown approach → gather authoritative solution evidence before planning.
- Unresolved or shared ownership → resolve the context boundary and contracts
  before planning implementation; current placement, hosting, or caller
  proximity is not a default.
- Missing observable outcome → clarify the intent before planning implementation.
- Security, performance, or tooling gaps → address them where this situation
  triggers them; do not add work merely to satisfy a catalogue.

## Rationale

- Readiness gates prevent ambiguous, oversized, or unverifiable work from
  entering the build pipeline.
- Clear readiness reduces rework, churn, and review failures.

## Scope

- Applies to all todos before entering the build phase.

## Enforcement

- For substantial work, the continuing engineering owner (or a specialist
  planning pass when dispatched) grounds discovery, identifies the nearest
  existing end-to-end operation, and establishes the first falsifying seam
  check before broad implementation.
- Human approval gates (`prd`, `task`, and `irreversible` sign-off where
  applicable) remain enforced before work crosses their boundary.

## Exceptions

- Emergency hotfixes may bypass gates with explicit risk acceptance and follow-up.
