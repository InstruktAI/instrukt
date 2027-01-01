---
description: Ingest a file, zip archive, or folder of company material into company knowledge snippets with a human walk-through, content-identity source records under `sources/`, and a closing report of public snippets.
activation_trigger: A person hands over a file, zip archive, or folder of company material to take into a company's knowledge.
visibility: local
---

# Company Material Ingestion — Procedure

## Required reads

- [company/policy/file-storage](../policy/file-storage.md)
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

Use this walk-through for knowledge intake. A document received for a
transaction belongs with the business record. Enter it here only when it
also supplies material for company knowledge.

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

2. **Recommend what to keep before writing.** Group new and changed material
   for one short walk-through. Give the reason for each recommendation, the
   proposed snippet IDs per source and what would be left out. Use judgment
   about what the original contributes (`general/principle/artifact-preservation`).
   These groups guide the conversation only.

   | Recommendation | When it fits |
   | --- | --- |
   | Consolidate | The current facts suffice for future use. |
   | Consolidate and preserve | The facts matter and so does the work, such as a designed catalogue already in circulation. |
   | Keep for reference | People need the original. Record when to consult it and where to find it rather than transcribing it. |
   | Leave out | The material adds nothing useful to the knowledge base. |
   | Owner decision | Validity, audience, retention or independent value is unclear. State the question and what is at stake. |

   Check validity and currency with the human and agree what to preserve.
   Confirm the original's location once per source or propose a home for a
   new upload. `none` means no original is retained. Keep uncertain decisions
   open. Exclusion never authorizes deletion. Do not ask for snippet-by-snippet
   approval or show or ask about snippet visibility. Apply corrections:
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
   channel (or workspace administrators) only within the intended audience
   under `company/procedure/assistance`
   Step 3 so a verified workspace administrator approves before anything is
   committed. In an operator session or a verified administrator chat turn
   (`admin=true`), work in a separate git worktree on a new branch from the
   company repository's default branch so the serving home checkout stays clean
   (`general/policy/commits`):
   - For a retained original, follow `company/policy/file-storage` before
     relying on its location. If preservation is pending, keep the affected
     source open and tell the owner what is needed. Use the existing reason,
     location and produced IDs to connect the decision with its result.
   - Author the accepted and revised snippets under `docs/project/` and update
     `docs/project/index.yaml` as warranted, following
     `general/spec/snippet-authoring-schema` and
     `general/policy/snippet-value-contract`. For a change to how readers
     find a procedure, apply `general/procedure/index-curation`.
     Cite the retained edition or state that no original was kept. Where
     the audience cannot see the source location, keep it in the authorized
     source record alone. Public guidance may link only to the approved
     public edition.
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
