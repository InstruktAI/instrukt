---
eval: true
description: 'Optional specialist architecture review. Independently challenge an architecture design against the approved intent, project homes, smallest working existing-path extension, and codebase reality.'
visibility: local
role: architecture-reviewer
parameters:
  - name: slug
    required: true
---

# Review Architecture — Procedure

## Required reads

- general
- [sdlc/procedure/lifecycle/review](../review.md)
- [sdlc/policy/preparation-artifact-quality](../../../policy/preparation-artifact-quality.md)
- [sdlc/principle/architectural-defaults](../../../principle/architectural-defaults.md)
- [sdlc/policy/state-storage](../../../policy/state-storage.md)

## Goal

Optional specialist review invoked when a separate architecture pass is
dispatched (or used as an independent architectural challenge). Validate that
the architecture preserves and can reach the approved target economically while
reconciling it with current code, project homes, credible intended state,
relevant solution evidence, and operational concurrency. Reject unsupported
invention, parallel mechanisms where a smaller working extension of an existing
path suffices, and status-quo absorption.

## Preconditions

- `instrukt todo artifacts read {slug} prd` exists and is approved.
- `instrukt todo artifacts read {slug} architecture` exists.
- Slug is active and not delivered.

## Steps

First read the sdlc principles that apply to this work, as listed in the `sdlc` domain rendering.

### 1. Read context

- List the slug's artifacts (`instrukt todo artifacts list {slug}`) without
  reading author design reasoning yet (`log` may carry the owner's proposed
  design).
- `instrukt todo artifacts read {slug} prd` — the approved product contract.
- From the PRD and the code alone, before any design material or `log`, name
  the nearest existing in-system path that does the same job, read the
  primitives the work's external systems offer for it from their current
  documentation (`sdlc/procedure/lifecycle/prepare/architecture`, step 1a), and
  construct the **smallest working extension** of the governing paradigm and
  existing path that satisfies every approved outcome. This independent baseline
  is what Step 3 judges every structural decision in the proposed design
  against.
- In the same pass, before any design material or `log`, classify each piece of
  state the PRD's outcomes touch under `sdlc/policy/state-storage` — first
  judging whether it earns durable persistence at all or belongs strictly in
  memory, logs, or live transport. Step 2 compares the design against this
  classification.
- Walk the governing-contracts entry points yourself before you read the
  artifact's Governing contracts section, then compare
  (`preparation-artifact-quality`, Governing contracts).
- **Only now read the proposed design and author notes:** read `log` when
  present, `instrukt todo artifacts read {slug} architecture`, and any other
  relevant present artifacts.
- Discover the complete documentation change set directly from the worktree's
  diff under `docs/` against its merge base with canonical main (covering new
  pending snippets, companions, in-body pending markers, ADRs, frontmatter
  edits, and `index.yaml`), then read each pending snippet in its
  `--target {slug}` pending view compared with its current
  contract — the design under review is the pending material, not the live text.
- Relevant code paths cited by the artifact.

### 2. Verify grounding

Verify cited code paths, events, services, scaffold choices, and state
ownership against source. Verify solution claims against authoritative prior
art when the design depends on them. Confirm the artifact keeps current
contract, current implementation, credible intended state, inference, and
assumptions distinguishable.

Trace every material architectural choice back to an approved outcome or
constraint. A grounded description of the current code is not enough when the
design fails to carry the target forward.

For every changed behavior, invariant, state transition, validation rule, and
vocabulary decision, verify both coordinates required by
`sdlc/policy/domain-ownership`: one bounded-context owner and
one correct architectural layer inside that owner. Verify every other context
uses an explicit published contract. A cross-cutting design document may own
the relationship only; it cannot be the sole home of a participating domain
rule.

For every piece of durable state the design introduces, relocates or changes,
compare its placement in the changed design snippets with your own
classification from step 1. A piece of state your classification did not
anticipate is classified before you read its reasoning. Verify the design's loss
cost, write pattern and existing store against source.

### 3. Reject undocumented divergence and unsupported invention

Reject divergence from architectural defaults when its trade-off is unstated or
does not serve an approved outcome. Defaults are starting positions, not
authority to narrow intent.

Reject status-quo absorption when the architecture omits or weakens an approved
outcome merely because the current implementation lacks a convenient path. A
departure from current code may be correct; it must name the collision, the
evidence, and why the target earns the change.

For every structural decision, compare the proposed design against the smallest
*working* extension you independently constructed in Step 1 (before reading
`log` or `architecture`). Reject a decision that never weighs a real working
extension (comparing only against obviously inadequate strawmen), rejects it
without concrete evidence, adds a new state owner or recovery protocol an
existing owner can absorb, or places an operation callers see outside its
governing paradigm without saying what those callers then wait for
(`preparation-artifact-quality`, Structural decisions carry architecture
review).

Against the baseline of the existing path and external primitives named in
step 1, judge every part of the design that departs from them as a cost the
artifact must justify
from an approved outcome; a mechanism built where the existing path or a
primitive already serves is a finding. When a finding you raised is answered by
more mechanism, check before the next pass that the criterion it defends is
carried by the approved intent, not only by the artifact.

Reject bespoke infrastructure or security mechanisms without authoritative
prior-art evidence and an adopt-vs-build judgment. Also reject prior art used as
authority to add product scope: solution evidence advises mechanism and
trade-offs, not intent.

Reject wrong-context placement, duplicated policy in a consumer, host-as-owner
reasoning, or a direct dependency that bypasses the owning context's contract.
These are Critical findings even when the code would sit in the correct
architectural layer or match an adjacent implementation pattern.

Reject durable state the design leaves unclassified, and storage that breaks
`sdlc/policy/state-storage` or `sdlc/policy/substrate-anchoring`. Durable state
with no persisted home, durable state inside a derived store, unwarranted
persistence of transient, diagnostic, or IPC state (including durable request
receipts or queues not required by approved intent), or an unwarranted local
outbox, pre-effect intent store, shadow mirror, or additional database for an
external handoff is Critical. Any other storage breach (mismatched medium or
undeclared scope, bound, or transfer) is Important.

Verify that documentation edits stay within `architecture`'s structural-design
ownership (`sdlc/procedure/lifecycle/prepare/architecture`): consequential
reflection updates belong to plan drafting, and a needed feature-spec change
returns to intake rather than editing intake's pending block in place.

**Irreversibility and mitigation check (repository todos).** Independently judge whether the technical design crosses a one-way door whose harm reverting a commit cannot undo (`general/principle/intelligence-boundaries`). When the recorded classification is missing or contradicted by the design, record or revise the irreversibility classification and evidence directly through `instrukt todo stamp` (see its help for exact flags; `general/policy/command-contract-read`), and file a finding if a classified design omits concrete mitigation or rollback/recovery mechanics (`general/policy/leadership`).

### 4. Write the complete review report

Write `architecture-review-findings` on every pass before stamping, covering
the relevant organizing lenses (`sdlc/policy/definition-of-done-lanes`) and
triggered checks, the arithmetic verdict, and concise clean-pass substance when
no findings remain:

```bash
instrukt todo artifacts write {slug} architecture-review-findings <content>
```

The report carries the severity schema and policy citation requirement defined
in the shared review procedure.

### 5. Write verdict

Stamp the review verdict:

```bash
instrukt todo stamp {slug} --verdict approve --phase architecture_review
# or
instrukt todo stamp {slug} --verdict needs_work --phase architecture_review
```

## Outputs

- A complete `architecture-review-findings` report for every pass.
- A verdict stamped with `instrukt todo stamp`, bound to the current architecture
  and report digests.

## Discipline

Review in both directions: the target must survive contact with reality, and
the architecture must survive contact with evidence. Conformance alone and
novelty alone are equally insufficient.

Review the architecture, not the implementation. Do not add scope, do not
write the implementation plan, and do not silently repair architectural
decisions that need the drafter or human to own them.

Apply finding validity, classification, verdict arithmetic and re-review
boundaries from `sdlc/procedure/lifecycle/review`.

## Recovery

- If the PRD is ambiguous about product intent, flag a blocker — the PRD must
  be re-engaged before the architecture can advance. If verified substrate or a
  standing principle shows an approved PRD outcome cannot be reached or carries
  a principle violation (`general/policy/conflict-resolution`), record a
  blocking finding stating the compliant target state and its evidence
  (`sdlc/procedure/lifecycle/review`). A technical realization the architecture
  chose within an unambiguous, reachable outcome is judged against the approved
  outcome, governing contracts and verified substrate, not blocked as
  ambiguity.
- If the architecture diverges from the defaults with an unstated rationale,
  mark `needs_work` rather than guessing the rationale.

## See Also

- [sdlc/procedure/lifecycle/prepare/architecture](architecture.md)
