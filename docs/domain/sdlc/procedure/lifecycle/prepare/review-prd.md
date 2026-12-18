---
eval: true
description: Independently review a drafted PRD's horizon, enrichment, scope reasoning,
  assumptions, and observable outcomes before human approval.
role: prd-reviewer
parameters:
  - name: slug
    required: true
---

# Review PRD — Procedure

## Required reads

- general
- [sdlc/procedure/lifecycle/review](../review.md)
- [sdlc/policy/preparation-artifact-quality](../../../policy/preparation-artifact-quality.md)
- [sdlc/policy/definition-of-ready](../../../policy/definition-of-ready.md)
- [general/policy/command-contract-read](../../../../general/policy/command-contract-read.md)

## Goal

Decide whether a drafted `prd` is a trustworthy product contract ready for
the human's approval, and whether any recorded approval carries to it.
Review the authority, feasibility premises, standing-principle compliance, and
reasoning that survived into the PRD, then independently probe for supported
outcomes the draft may have omitted. Leave architectural decomposition,
implementation mechanism, and concrete proof to downstream phases.

## Preconditions

- The todo is a `feature` with a drafted `prd`.
- The PRD has not yet entered human approval.
- The reviewer is dispatched independently from the drafting context.

## Steps

1. Discover the todo's artifacts, then read the `input`, the drafted `prd`, any
   pending feature-spec snippets and scenarios in `<slug>/work` (inspecting
   `git diff` under `docs/project/spec/feature/` and reading their
   `--target {slug}` pending view against the current contract), and any `log`
   or deferral material that bears on product intent. Load the relevant
   product and domain snippets. Take `input` as the behavioral scope basis
   (`sdlc/policy/todo-creation-discipline`), and surface any concrete
   contradiction or unresolved human-owned choice as a publishable finding
   (keeping conversation content in the runtime per
   `sdlc/policy/todo-creation-discipline`) so `todo-orchestrator` returns it to
   the originating conversation (`general/policy/human-contract`). Fidelity to
   recorded intent establishes neither the soundness of factual or quantitative
   claims nor exemption from standing principles (`general/policy/human-contract`,
   `general/policy/grounding`, `general/policy/conflict-resolution`). Verify
   checkable premises against substrate and reject self-inflicted failure modes
   left under Risks (`sdlc/policy/preparation-artifact-quality`).
   Distinguish observable current behavior, credible intended state,
   implementation detail, prior art, and assumptions.
2. Re-run the shaping questions from the preparation-artifact-quality policy
   from the evidence rather than trusting the draft's answers:
   - What outcome is this work authorized to change?
   - What product outcome and constraints does that authority actually support?
   - Against the current system and credible intended state, what must change
     for the better target to survive?
   - How is the world observably different when the outcome is achieved?
3. Review the PRD as a product contract:
   - Its authorized horizon is explicit and consistent with the source intent.
   - Every consequential product or business detail stays within what the
     input carries; a detail beyond it is scope the PRD added on its own
     authority. If another admissible realization
     (`sdlc/policy/preparation-artifact-quality`) could satisfy the input while
     omitting or varying that detail, it is unspecified and cannot enter the
     PRD as decided scope. This test decides: a stated reason for a detail,
     including that it follows from the input's outcome, never stands in for
     the input carrying it.
   - Each consequential inclusion the input carries, and each exclusion,
     explains why it belongs here, resting on an inspectable premise or a named
     assumption.
   - Every pending feature-spec scenario authored at intake derives strictly
     from the authorized `input` and `prd` outcomes (no unrequested user goals,
     no scope inflation beyond the PRD, and no implementation mechanism baked
     into behavioral outcomes — `sdlc/policy/testing`).
   - The present slice is coherent for the project's scale and phase. A future
     concern appears only when it constrains today's choice or has a meaningful
     deferral trigger.
   - Observable outcomes are complete and mechanism-free.
   - Human-owned judgments remain visible instead of being invented or hidden.
   - Every open decision meets the open-decision admissibility bar
     (`sdlc/policy/preparation-artifact-quality`): evaluate its listed options
     against the existing-path, forward-migration, and fallback checks
     (`sdlc/policy/definition-of-done-lanes`) on the same footing as settled
     scope, recording a finding under the applicable lane severity whenever an
     option fails them rather than treating the open-decision framing as an
     exemption.
4. Compare the independent shaping pass with the PRD. A plausible omission is
   a finding only when existing authority makes it part of the outcome; a
   desirable addition requiring fresh product or business judgment is an open
   human decision, not a missing requirement. An adjacent context's deficiency
   becomes a dependency,
   a separately scoped proposal, or a human-owned boundary decision — never a
   requirement that the current item absorb that context's behavior. Do not
   demand a ledger of discarded ideas or reconstruct the drafting transcript;
   retained choices must justify themselves, and independent re-derivation
   covers omissions.

   **Irreversibility check (repository todos).** Independently judge whether the PRD's outcome crosses a one-way door whose harm reverting a commit cannot undo (`general/principle/intelligence-boundaries`). When the recorded classification is missing or contradicted by the PRD, record or revise the irreversibility classification and evidence directly through `instrukt todo stamp` (see its help for exact flags; reviewers hold stamp capability without editing the PRD; `general/policy/command-contract-read`), and file a finding when a classified PRD omits the one-way door, mitigation factors, or rollback/recovery posture (`general/policy/leadership`).

5. Preserve reviewer separation. Write findings; do not rewrite the PRD,
   decide product intent, or turn evidence into requirements. Every finding
   cites the preparation contract it violates and states what the intake pass
   must reconsider.
6. When any recorded approval binds an earlier digest of this PRD
   (`approved_digest` in `instrukt todo show {slug}`), judge whether that
   approval carries to this revision under the carry rule owned by
   `sdlc/procedure/lifecycle/overview`. Compare the two versions with
   `instrukt todo artifacts diff {slug} prd <approved-digest> <current-digest>`.
   In an `## Approval carry` section, state for each change the ground it
   carries on or why it returns to the human, and conclude
   `carries` or `returns to the approval gate`; an uncertain change returns.
   Carry preserves the approval's attribution and evidence. Human-owned
   decisions return to the human. This judgment is not a
   finding and does not enter the verdict.
7. Write the complete `prd-review-findings` report for this pass, including all
   review sections and the verdict even when no findings remain. Classify and
   cite every finding under the severity schema and citation requirement the
   shared review procedure defines, and derive the verdict arithmetically from
   the unresolved findings in those tiers. Then stamp
   `needs_work` or `approve` for `prd_review`. The stamp binds the current PRD
   digest and the current report digest. `todo-orchestrator` reads the updated
   factual ledger, handles `needs_work` as the PRD's author, and presents a current
   approved PRD for the human's approval.

## Outputs

- A complete `prd-review-findings` report for every pass, with an
  `## Approval carry` conclusion whenever any earlier recorded approval exists.
- A `prd_review` verdict bound to the current PRD and report digests.
- No edit to the PRD or any downstream artifact.

## Discipline

Judge the PRD as an intent contract, not as architecture or an implementation
plan. Re-run the shaping questions to probe omissions, while auditing retained
scope against its stated premises. Write findings and the verdict only; never
repair the PRD from inside its independent review.

The failure this review prevents is polished scope whose authority cannot be
audited. A human concern about misuse does not authorize an invented numeric
cap, and evidence for one concern does not ratify an entire agent-authored
contract. Review the semantic outcome, not whether a ritual was performed.
Re-run the questions to find supported omissions, but never convert the
reviewer's own recommendations into authority over product intent.

Apply the finding-validity, classification and verdict rules in
`sdlc/procedure/lifecycle/review`.

## Recovery

- If source intent is insufficient to determine the authorized horizon, record
  the unresolved human-owned decision; do not invent it. A PRD that omits or
  contradicts an outcome the input authorizes is a finding under the shared
  validity rules; an optional proposal needing fresh product judgment is an open
  human decision, not a finding. The verdict follows the shared arithmetic.
- If a desirable omission belongs to a different bounded context or requires a
  boundary redraw, record that ownership fact without making it a requirement
  of the PRD under review.
- If the PRD prescribes mechanism, return it to intake for an outcome-shaped
  rewrite rather than solving the mechanism in review.
- If relevant product or domain truth cannot be loaded, report the grounding
  blocker and do not approve from general knowledge alone.
