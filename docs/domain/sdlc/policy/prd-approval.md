---
description: When a human approves a PRD, what counts as that approval, and when an approval carries to a revision.
---

# PRD Approval — Policy

## Rules

- **Every reviewed PRD is offered to the human.** Once the independent
  `prd-reviewer` approves a PRD that has no earlier approval, `todo-owner`
  presents it to the human in its own conversation, releases its claim and
  stops.
- **The human's answer to that PRD is the approval.** It is given after they
  were shown the reviewed PRD, in the `todo-owner`'s conversation or by an
  owner on the todo's GitHub issue. What a human said earlier, such as asking
  for the work, settling choices at intake or releasing it, shapes the PRD.
- **An approval carries to a revision only while everything the human approved
  still holds.** Each change then corrects reasoning, evidence, wording or
  mechanism, and leaves the scope, every outcome and every success criterion
  as approved.
- **Every other revision returns to the human,** and so does one whose effect
  is uncertain. `todo-owner` presents what differs from the PRD they approved.
- **`prd-reviewer` decides whether an approval carries,** by comparing the
  approved and the revised PRD. The author never classifies its own revision.

## Rationale

The person who asks for work has not seen the design that answers it. The PRD
is where they first can, so an earlier release says nothing about the scope,
exclusions and risks it holds. Presenting it asks for that decision, which is
different from asking them to confirm settled intent again
(`general/policy/human-contract`). A correction that leaves the approved
design as it was gives them nothing new to decide.

## Scope

- Every todo that carries a `prd`. Task plans and irreversibility sign-offs
  follow `sdlc/procedure/lifecycle/overview`.

## Enforcement

- `prd-reviewer` records the carry conclusion in its report. The work record
  requires a current approving review before any PRD approval is recorded.
- The approval's quoted words and their timestamp let anyone hold the stamp
  against the conversation.

## Exceptions

- None.
