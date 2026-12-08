---
description: Add, correct, or retire the company's knowledge directly through its repository and see the change through review to the default branch.
activation_trigger: A person asks to add, correct, or retire company knowledge, or a durable company fact or correction surfaces in conversation.
---

# Maintain Company Knowledge — Procedure

## Required reads

- [company-base/spec/authoring-format](../spec/authoring-format.md)

## Goal

Carry a grounded company-knowledge change through the company repository's
automated checks and independent review to the default branch, while keeping
the conversation with the person in plain business language.

## Preconditions

- Access to the company's repository (through a connected repository
  integration or a local checkout) and permission to open a pull request.
- The change is grounded in a company source or confirmed by a person who
  knows the affected company facts.

## Steps

1. Establish and confirm the change from its source.
   - When a person explicitly asks to add, correct, or retire company
     knowledge, ground the change in the affected company documents and carry
     it out directly — do not route the edit to another agent when this
     session has repository access.
   - When a durable company fact or correction surfaces implicitly in
     conversation, ask the person in plain business language whether they want
     it saved to company knowledge before changing the repository.
   - Clarify any unresolved or contradictory company fact with its owner, and
     preserve the meaning of unrelated company documents.
2. Create a branch and edit the source documents.
   - Open a fresh branch from the repository's default branch using whatever
     repository tool this session has (a connected GitHub integration, a
     clone, or a separate worktree). Leave the default branch untouched.
   - Edit only the company's source documents under `docs/project/` and their
     selection in `docs/project/index.yaml`, following
     `company-base/spec/authoring-format`. Keep the change focused on the
     stated outcome.
   - Leave root `AGENTS.md` and `skills/` untouched — the repository's
     automation generates them from the sources. Never write operational
     settings, login credentials, secrets, or local state into knowledge
     documents.

<!-- planned:restore-snippet-visibility-gating -->
   - Classify each added or changed document's `visibility` (`local`,
     `internal` default, or `public`) using the rules in
     `company-base/spec/authoring-format` and the company's documented public
     line. Authors set `visibility` directly and independent review confirms
     it — raising a document to `public` requires no separate human sign-off
     once the company's public line is established, while establishing that
     public line or making the first outward commitment to a channel involves
     the company owner.
<!-- /planned:restore-snippet-visibility-gating -->
3. Open the pull request and see checks and review through.
   - Commit the source change on the branch and open a pull request explaining
     the company-knowledge outcome and its factual basis.
   - Follow the pull request's automated checks and independent review until
     they pass. Where this session supports a scheduled check or timer, check
     back until checks and review complete; read any failing check output or
     review feedback, fix the issues on the branch, and check again until
     green.
   - Never present a change as complete while a required check is failing,
     pending, or unavailable, or while review findings remain open.
   - Complete merge through the repository's review path once checks and
     independent review pass; only changes on the reviewed default branch
     reach the company's agents.
4. Communicate in plain business language.
   - Keep repository mechanics (git, branches, pull requests, automated
     checks, review workflows, file paths such as `docs/project/`, YAML
     indexes, and skills) out of replies to non-technical people unless they
     ask for technical details.
   - Tell the person simply what was updated, whether it is live or waiting on
     review, and whether any company fact or blocker needs their decision.

## Outputs

The grounded source change carried through automated checks and independent
review to the default branch, or preserved open with a plain-language summary
of any remaining blocker.

## Recovery

- **Repository access is missing:** Follow `company-base/procedure/route-work`
  to hand over the grounded correction — with intent, decisions, and evidence
  — to the documented company agent or repository maintainer who can apply it.
- **A fact remains disputed:** Keep the affected change open with the
  conflicting accounts until the company owner resolves it.
- **Checks, review, or merge is blocked:** Preserve the branch and pull
  request, state the concrete blocker plainly, and continue only work that
  does not depend on resolving it.
