---
description: Correct or extend the company's knowledge from its sources, with independent pull-request review and validation and Actions feedback.
activation_trigger: A person asks to correct or extend the company's knowledge, or an agent with repository access identifies a grounded knowledge correction.
---

# Maintain Company Knowledge — Procedure

## Required reads

- [company-base/spec/authoring-format](../spec/authoring-format.md)

## Goal

Carry a grounded company-knowledge change through independent review to the
company's reviewed default branch.

## Preconditions

- Access to the company's repository and authority to propose the change.
- The repository holds company knowledge in the ordinary project source model
  described by `company-base/spec/authoring-format`.
- The correction or addition is grounded in a company source or in direction
  from a person who knows the affected company facts.

## Steps

1. Establish the intended correction from its source. Read the affected
   company documents and clarify any unresolved company fact with its owner.
   Preserve the meaning of the company's other documented facts.
2. Create an authoring branch in a separate worktree of the company's home or
   in a clone of its repository, conventionally named `company-<slug>`.
   Keep the serving home on its reviewed default branch. A cloud author with
   repository access uses the same branch and pull-request path without
   needing instrukt installed or any other doctrine collection.
3. Edit the company-owned source snippets under `docs/project/` and the
   `docs/project/index.yaml` that selects them, following
   `company-base/spec/authoring-format`. Select what every company agent
   needs as baseline and what applies only to particular work on demand.
   Keep shared company-base instructions in their instrukt-owned source;
   propose a shared-instruction correction to that source's maintainer.
4. Check the change against the source facts and the authoring format. When
   instrukt is available, read its command help and run `instrukt docs
   validate` in the authoring checkout, correcting every finding. Without
   instrukt, check the authored structure and references directly and use
   the repository's CI feedback for its automated checks.
5. Commit the source change on the authoring branch, push it and open a pull
   request explaining the company-knowledge outcome and its factual basis.
   After pushing or opening the pull request, inspect its GitHub Actions
   results. Read the failing job's output, fix failures in the branch and
   inspect the results again. Carry a failed or unavailable required check as
   open rather than presenting the change as ready for review or merge.
6. Obtain review from someone other than the pull request's author. Address
   the review and check results before treating the change as ready to
   merge. Merge through the repository's review and integration path; the
   reviewed default branch is how the change reaches the company's agents.
   Report the pull request and whether the change has reached that branch.

## Outputs

The proposed source change and its pull request, with its source basis,
independent review, check results and integration outcome.

## Recovery

- Repository access or proposal authority is missing: return the grounded
  correction and affected source to the company's repository maintainer.
- A fact remains disputed: keep the affected change open with its conflicting
  sources until the company owner resolves it.
- Validation, Actions, review or integration is blocked: preserve the branch
  and pull request, state the concrete blocker and continue only work that
  does not depend on resolving it.

## Discipline

Author knowledge in its source documents and selection. Root `AGENTS.md` and
`skills/` are generated outputs and are left as rendered. Company settings,
credentials, secrets and ignored local state stay with their own owners and
are not knowledge documents.
