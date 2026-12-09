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
<!-- planned-change:restore-company-analysis -->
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

   - Classify each added or changed document's `visibility` (`local`,
     `internal` default, or `public`) using the rules in
     `company-base/spec/authoring-format` and the company's documented public
     line. Authors set `visibility` directly and independent review confirms
     it — raising a document to `public` requires no separate human sign-off
     once the company's public line is established, while establishing that
     public line or making the first outward commitment to a channel involves
     the company owner.
<!-- change:restore-company-analysis -->
2. Create a branch and edit the source documents.
   - Open a fresh branch from the repository's default branch using whatever
     repository tool this session has (a connected GitHub integration, a
     clone, or a separate worktree). Leave the default branch untouched.
   - Edit only the company's source documents under `docs/project/`, their
     selection in `docs/project/index.yaml`, and source-record entries under
     `sources/` when ingesting handed material, following
     `company-base/spec/authoring-format`. Never commit raw handed files or
     archives. Keep the change focused on the stated outcome.
   - Leave root `AGENTS.md` and `skills/` untouched — the repository's
     automation generates them from the sources. Never write operational
     settings, login credentials, secrets, or local state into knowledge
     documents.

   - Classify each added or changed document's `visibility` (`local`,
     `internal` default, or `public`) using the rules in
     `company-base/spec/authoring-format` and the company's documented public
     line. Authors set `visibility` directly and independent review confirms
     it — raising a document to `public` requires no separate human sign-off
     once the company's public line is established, while establishing that
     public line or making the first outward commitment to a channel involves
     the company owner.
<!-- /planned-change:restore-company-analysis -->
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

<!-- planned:restore-company-analysis -->
### Ingesting company material

When a person hands over a file, a zip archive, or a folder of company material
to take into the company's knowledge, process the handed material on the fly
and carry the resulting snippets and `sources/` entries through steps 2–4:

1. **Identify each file by content hash.** Unpack any zip archive into a
   temporary working location outside the repository and inspect each file
   individually by the SHA-256 hash of its exact bytes. Look up
   `sources/<64-hex>.yaml` in the company repository for every file (when
   `sources/` is not yet present or an earlier run is not yet integrated in the
   current checkout, compare against the committed knowledge as truth):
   - **Already recorded (same hash):** do not extract it again. Report what was
     decided and when, and ask only whether the human confirms or reverses that
     decision. Keep previously ignored parts ignored on an unchanged source; if
     the identical bytes arrived under a further filename, add that name to the
     existing entry.
   - **Changed version of an earlier source (new hash):** compare the new file
     only against the snippets its predecessor entry produced and that entry's
     recorded `left_out` notes. Propose snippet additions and revisions against
     the current snippets, preserving every edit or update a human made since
     (never reverting a snippet to what the source said before) and keeping
     previously left-out parts out unless the human asks to revisit them. Plan
     a new entry naming `supersedes: sha256:<previous-64-hex>`.
   - **Unreadable material:** name each unreadable file to the human; never
     silently skip it or record it as accepted.
   - **Credentials in material:** reject any file holding credentials (whether
     handed alone or inside an archive), write no knowledge from it, record it
     as `rejected` for holding credentials with no credential text anywhere in
     its entry, tell the human which file it was without repeating the
     credential, and direct any needed credential to the company's secret
     storage rather than knowledge documents.
2. **Walk through the extraction before writing anything.** Present a light
   summary of the run over the new and changed material: per source, what it
   became (the proposed snippet ids) and what was left out. Walk through it
   with the human for validity and currency — never snippet-by-snippet approval
   and never visibility. Ask once per source where the original lives in the
   company's own storage (`none` is a valid answer). Apply every correction:
   - a discarded file produces no snippets and receives a `rejected` entry;
   - an ignored part appears in no snippet and is recorded under `part-ignored`
     with its `left_out` notes;
   - outdated extracted content is dropped;
   - content the human updates or corrects is written to the human's account.
   Write no snippet and no `sources/` entry until this walk-through is done.
3. **Write snippets, source citations, visibility, and entries.** On the branch
   from step 2:
   - Author the accepted and revised snippets under `docs/project/`, citing in
     each snippet where its source lives in the company's own storage (or that
     the original was not retained).
   - Set and curate each snippet's `visibility` (`local`, `internal` default,
     or `public`) under `company-base/spec/authoring-format` without involving
     the human. While the company's public line is not yet established in
     company knowledge, keep every snippet from ingestion non-public.
   - Write each `sources/<64-hex>.yaml` entry (accepted, rejected, and
     part-ignored alike) matching the post-walk-through outcome, and leave all
     handed files and unpacked scratch files outside the repository.
   - Take the branch through step 3's pull request, automated checks, and
     independent review (which confirms visibility).
4. **Deliver the closing report.** Once independent review has confirmed the
   run's snippets, send one short report in the same session listing each
   snippet from that run that is now `public` by its canonical id with a
   one-line reason it was made public, or `none` when none are. Keep the report
   strictly informational — it asks nothing, gates nothing, and requires no
   response.
<!-- /planned:restore-company-analysis -->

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
