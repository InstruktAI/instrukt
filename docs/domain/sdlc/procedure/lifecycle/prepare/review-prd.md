---
eval: true
description: Independently review a drafted PRD's horizon, ownership boundaries,
  minimal specification, scope reasoning, assumptions, observable outcomes, and
  authorization coverage before `prd_approved` is recorded.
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

Decide whether a drafted `prd` is a trustworthy, minimal product contract that
honors existing ownership boundaries, and whether verified human authorization
already covers it (from attended intake or an earlier carried `prd_approved`
stamp) or is still owed before `prd_approved` is recorded. Review the
authority, feasibility premises, standing-principle compliance, and reasoning
that survived into the PRD, then independently probe for supported outcomes the
draft may have omitted. Leave architectural decomposition, implementation
mechanism, and concrete proof to downstream phases.

## Preconditions

- The todo is a `feature` with a drafted `prd`.
- The current PRD digest has not yet been recorded as `prd_approved`.
- The reviewer is dispatched independently from the drafting context.

## Steps

### Configured runtime operations

Apply these configured action values to the identified assignment and session.

<!-- @config: runtime.read_thread -->

1. Establish an independent baseline before judging the draft's claims:
   discover the todo's artifacts, read `input` and any `log` or deferral
   material bearing on product intent, and walk the project's governing
   contracts — `homes` (when present), owning bounded-context specs, and the
   nearest working sibling capability — to see what the system already owns
   and what gap remains. Then read the drafted `prd` and any pending
   feature-spec snippets and scenarios in `<slug>/work` (inspecting `git diff`
   under `docs/project/spec/feature/` and reading their `--target {slug}`
   pending view against the current contract). Take `input` as the behavioral
   scope basis (`sdlc/policy/todo-creation-discipline`). When attended intake
   recorded a material intent refinement in `input`, verify that newly
   recorded delta once against the authorizing conversation named in the record
   (unchanged intent leaves `input` unchanged and requires no repeated entry
   comparison). Surface any concrete contradiction or unresolved human-owned
   choice as a publishable finding (keeping conversation content in the runtime
   per `sdlc/policy/todo-creation-discipline`) so `todo-owner` returns it to the
   authorizing conversation (`general/policy/human-contract`). Fidelity to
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
   - **Ownership boundaries and minimal specification:** the PRD specifies
     only the observable change this delivery owns. At an existing boundary, it
     states what the feature requests, what it supplies, and how it responds to
     the result while citing the owning contract for everything that owner
     already supplies (`sdlc/policy/preparation-artifact-quality`). Each
     requirement earns its place through an authorized product outcome that
     would otherwise remain unsatisfied; capabilities owned elsewhere,
     duplicate policies, or unrequested fallback/transport chains are findings.
   - The present slice is coherent for the project's scale and phase. A future
     concern appears only when it constrains today's choice or has a meaningful
     deferral trigger.
   - Observable outcomes are complete and mechanism-free.
   - Human-owned judgments are settled before drafting (not invented, hidden,
     or parked in an unresolved PRD decision list). Any unratified agent
     default promoted into decided scope — or any genuinely unresolved
     human-owned choice left hanging in the PRD — is a blocking finding.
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
6. Record an `## Authorization and approval carry` section on every pass (this
   judgment is not a finding and does not enter the verdict). Distinguish
   clearly between three states:
   - **Verified prior human authorization:** locate the authorizing
     conversation from `input`'s amendment provenance, `log`, or the todo's
     recorded `todo-owner` session in `instrukt todo show {slug}`, and read
     the relevant turns directly through `runtime.read_thread`. When during
     attended intake the human settled every consequential product choice and
     explicitly released execution in that verified authorizing conversation,
     and this PRD (with its pending feature-spec scenarios) adds no unratified
     default, widened exposure, or scope beyond what the human authorized,
     state the authorizing session and conclude **`verified prior human
     authorization`** so `todo-owner` may record `prd_approved` directly
     without re-asking the human.
   - **Earlier `prd_approved` carries:** when any recorded approval binds an
     earlier digest of this PRD (`approved_digest` in `instrukt todo show
     {slug}`), compare the two versions with `instrukt todo artifacts diff
     {slug} prd <approved-digest> <current-digest>` under the carry rule owned
     by `sdlc/procedure/lifecycle/overview`. State for each change the ground
     it carries on or why it returns to the human, and conclude **`carries`**
     or **`returns to the approval gate`**; an uncertain change returns. Carry
     preserves the approval's attribution and evidence.
   - **Awaiting human authorization:** the PRD is faithful to `input` and
     technically sound, but no verified human intake release (or valid carry)
     covers this drafted scope yet (for example, an unattended draft from
     `input` alone, or a revision introducing a choice the human has not yet
     decided). Conclude **`awaiting human authorization`** so `todo-owner`
     presents the reviewed PRD for human approval before recording
     `prd_approved`.
7. Write the complete `prd-review-findings` report for this pass, including all
   review sections, `## Authorization and approval carry`, and the verdict even
   when no findings remain. Classify and cite every finding under the severity
   schema and citation requirement the shared review procedure defines, and
   derive the verdict arithmetically from the unresolved findings in those
   tiers. Then stamp `needs_work` or `approve` for `prd_review`. The stamp
   binds the current PRD digest and the current report digest. `todo-owner`
   reads the updated factual ledger, handles `needs_work` as the PRD's author,
   and on `approve` either records `prd_approved` directly (when the report
   concludes verified prior human authorization or `carries`) or presents the
   reviewed PRD for human approval (when `awaiting human authorization`).

## Outputs

- A complete `prd-review-findings` report for every pass, including an
  `## Authorization and approval carry` conclusion (`verified prior human
  authorization`, `carries`, or `awaiting human authorization`).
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
