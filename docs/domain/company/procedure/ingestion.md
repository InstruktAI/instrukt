---
description: Ingest a file, zip archive, or folder of company material into company knowledge snippets with a human walk-through, content-identity source records under `sources/`, and a closing report of public snippets.
activation_trigger: A person hands over a file, zip archive, or folder of company material to take into a company's knowledge.
visibility: internal
---

# Company Material Ingestion — Procedure

## Required reads

- [general/spec/source-records](../../general/spec/source-records.md)
- [general/policy/snippet-value-contract](../../general/policy/snippet-value-contract.md)
- [general/spec/snippet-authoring-schema](../../general/spec/snippet-authoring-schema.md)

## Goal

Turn handed company material — a file, a zip archive, or a folder, whether
handed in an operator session, during onboarding, or sent in the company's
chat — into reviewed company knowledge snippets and `sources/<64-hex>.yaml`
entries in the company repository after a validity-and-currency walk-through
with the human in the session, while committing no raw material and giving the
human a short informational closing report of what became `public`.

## Preconditions

- The company's repository checkout is available (the serving home checkout in
  a company chat session, or the company repository in an operator session).
- A human in the session handed over material to take into company knowledge
  and is available for the walk-through.

## Steps

1. **Inventory and hash every handed file.** Handle a single file, a folder, or
   a zip archive on the fly without copying raw material into the company
   repository:
   - Unpack any zip archive into a scratch directory outside the company
     repository and inspect each member file individually.
   - For each file, compute its SHA-256 content identity (`shasum -a 256` or
     `sha256sum`) over its exact bytes and check `sources/<64-hex>.yaml` in the
     company repository (`general/spec/source-records`). When `sources/` is not
     yet present or an earlier run is not yet integrated in the current
     checkout, treat the committed knowledge under `docs/project/` as the truth
     and compare handed material against it.
   - **Unreadable or undelivered material:** name every unreadable file — and
     any chat file marked not delivered in the member envelope, with its stated
     cause — to the human. Never silently skip it or record it as accepted.
   - **Already recorded (same hash):** do not extract it again. Tell the human
     per file what was decided and when, and ask only whether they confirm or
     reverse the decision. Keep previously ignored parts ignored on an
     unchanged source. When identical bytes arrived under a further filename,
     plan to append that name to the existing entry's `names` list.
   - **Changed version of an earlier source (new hash):** locate the earlier
     entry for that source, compare the new file only against the snippets its
     predecessor produced and that entry's recorded `left_out` notes, and
     prepare proposed snippet additions and revisions. Preserve every edit or
     update a human made to those snippets since (never reverting to what the
     source said before) and keep previously left-out parts out unless the
     human asks to revisit them. Plan a new `sources/<64-hex>.yaml` entry
     naming `supersedes: sha256:<previous-64-hex>`.
   - **Credentials in material:** reject any file holding credentials (alone or
     inside an archive). Produce no snippets from it, record it as `rejected`
     for holding credentials with no credential text anywhere in its entry,
     tell the human which file it was without repeating the credential, and
     direct any needed credential to the company's secret storage
     (`instrukt secrets set`, company-scoped; check `instrukt secrets set -h`)
     rather than knowledge or material.

2. **Walk through the extraction with the human before writing.** Present one
   light summary of the run covering the new and changed material: per source,
   what it became (proposed snippet IDs) and what was left out. Go through it
   for validity and currency only — do not ask for snippet-by-snippet approval
   and do not show or ask about snippet visibility. Ask once per source where
   the original lives in the company's own storage (`none` is a valid answer).
   Apply the human's corrections:
   - a discarded file produces no snippets and receives a `rejected` entry with
     their reason;
   - an ignored part appears in no snippet and receives a `part-ignored` entry
     with `left_out` notes;
   - outdated extracted content is dropped;
   - content the human updates or corrects is written to the human's account.
   Write no snippet and no `sources/` entry until this walk-through finishes.

3. **Author snippets, citations, visibility, and source records on a branch.**
   In a company chat session where the speaker is a non-administrator
   (`admin=false`), stop before creating a worktree, branch, or commit: remove
   any temporary scratch directory, and route the post-walk-through proposed
   snippets and source-record metadata (`identity`, `names`, `size`,
   `disposition`, `location`, `left_out`) to the company's feedback
   channel (or workspace administrators) under `company/procedure/assistance`
   Step 3 so a verified workspace administrator approves before anything is
   committed. In an operator session or a verified administrator chat turn
   (`admin=true`), work in a separate git worktree on a new branch from the
   company repository's default branch so the serving home checkout stays clean
   (`general/policy/commits`):
   - Author the accepted and revised snippets under `docs/project/` and update
     `docs/project/index.yaml` as warranted, following
     `general/spec/snippet-authoring-schema` and
     `general/policy/snippet-value-contract`. For a change to how readers
     find a procedure, apply `general/procedure/index-curation`.
     Cite in each produced snippet
     where its source lives in the company's own storage, or state that the
     original was not retained.
   - Set and curate each snippet's `visibility` (`local`, `internal` default,
     or `public`) under `general/policy/artifact-scope` without involving the
     human. While the company's public line is not yet established in company
     knowledge, keep every snippet from ingestion non-public.
   - Write each `sources/<64-hex>.yaml` entry (`general/spec/source-records`:
     `identity`, `names`, `size`, `handled_at`, `disposition`, `reason`,
     optional `left_out`, `produced`, `location`, optional `supersedes`)
     reflecting the post-walk-through outcome — including entries for rejected
     and part-ignored files. Never copy or stage handed raw material or
     unpacked archive files in the repository, and remove any temporary scratch
     directory once done.
   - Run `instrukt docs render` in the authoring worktree to validate
     references and regenerate `AGENTS.md`, stage the updated documents under
     `docs/`, rendered `AGENTS.md`, and `sources/*.yaml` entries, commit with a
     clear message, verify with `instrukt docs render --check`, and push the
     branch. Keep the authoring worktree through review and integration, then
     clean it up once integrated or closed.

4. **Follow review and deliver the closing report.** Wait for or check the
   company's ordinary independent knowledge review on the pushed proposal (the
   review confirms visibility):
   - **Operator session:** read the proposal's pull request through the
     repository host (MCP or `gh`) until the review confirms its snippets, then
     deliver the closing report in the session.
   - **Company chat session:** read the proposal through a declared
     repository-host MCP service when available, or on a Git-remote-only
     company run `git fetch` and check whether the proposal head is contained
     in the remote canonical branch (integration follows only an approving
     review). Deliver the closing report through `instrukt company reply`. When
     the review verdict has not arrived within the current turn, deliver the
     closing report on that conversation's next turn.
   The closing report lists each snippet from that run that is now `public` by
   its canonical ID with a one-line reason it was made public, or `none` when
   none are. It is strictly informational: it asks nothing, gates nothing, and
   requires no reply.

## Outputs

- Reviewed company knowledge snippets under `docs/project/` citing their
  sources, matching `sources/<64-hex>.yaml` entries committed beside them with
  no raw material stored, and one informational closing report listing any
  snippets from the run that became `public`.

## Recovery

- **A walk-through spans multiple turns in chat.** Work from what was extracted
  during the delivering turn; a member who wants a file read again sends it
  again, and its SHA-256 hash recognizes it if already recorded.
- **Concurrent runs touch the same source hash.** Both runs write
  `sources/<64-hex>.yaml`; repository review and integration surface the
  collision, and the later run's walk-through resolves it.
- **Review requests changes.** Revise snippets or entries in the retained
  authoring worktree, re-run `instrukt docs render` and
  `instrukt docs render --check`, push, and deliver the closing report once
  review confirms the snippets.
