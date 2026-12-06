---
description: Author, align, order, and retire pending documentation carriers (in-body planned markers and sibling companions) for tracked repository todos.
visibility: public
---

# Pending Snippet Carriers — Procedure

## Required reads

- [general/principle/documentation-first-development](../principle/documentation-first-development.md)

## Goal

Represent intended documentation changes for a tracked repository todo as valid, present-tense pending carriers that fold cleanly into the current contract on delivery without overwriting live contracts ahead of implementation.

## Preconditions

- A tracked repository todo `<slug>` owns the pending documentation change (`general/policy/commits`).
- Authoring authority and snippet value are established under `general/procedure/doc-snippet-authoring`.

## Steps

1. **Place pending carriers where the todo owns them.** Author pending carriers where `general/policy/commits` places the work: in `<slug>/work` by the todo's orchestrator and the workers it dispatches, or written ahead in a one-off worktree and merged onto `main` before the todo starts. Before delivery, `--target <slug>` reads `<slug>/work` (falling back to a legacy prepare branch during upgrade); when the todo delivers, `integrate` folds the pending carriers into the current contract on `main` (clearing `binding_reservations` once attached tests are present). A live snippet is never overwritten or deleted in place to describe a change before it is delivered.

2. **Match the carrier to the shape of the change.**
   - **ADD** (bounded new content: a new Gherkin scenario, a new rule, a new section): author in context under its correct heading, wrapped in a `planned` marker naming `<slug>`:

     ```
     <!-- planned:<slug> -->
     ...the new content...
     <!-- /planned:<slug> -->
     ```

     Gherkin appends as more `### UC-…` blocks; never reshuffle. On delivery the two marker lines vanish and the content stays live in place.
   - **CHANGE / REMOVE** (bounded replacement or localized removal): author current text and replacement in place, wrapped in a `planned-change` marker naming `<slug>`:

     ```
     <!-- planned-change:<slug> -->
     ...the current content...
     <!-- change:<slug> -->
     ...the replacement content...
     <!-- /planned-change:<slug> -->
     ```

     An empty replacement section is a localized removal. Default `instrukt docs get <id>` renders the current content with markers stripped; `instrukt docs get <id> --target <slug>` and delivery reconciliation render the replacement content with markers stripped.
   - **REPLACE** (wholesale rework): author a sibling **companion file** `<stem>.<slug>.md` beside `<stem>.md` — the complete next version of the parent, not a diff, carrying the parent's authored frontmatter fields and full body. The filename alone is the link; never add a frontmatter field to the parent. On delivery the companion replaces the parent and is deleted by integration.
   - **RETIRE** (the delivery removes the capability the whole snippet describes): author a zero-byte **empty companion** `<stem>.<slug>.md` beside `<stem>.md`. The parent stays live and true until delivery (`general/policy/documentation-discipline`). On delivery the fold deletes parent and companion together. Remove every reference to the retiring snippet (Required reads, See Also, inline citations) via the same slug's own `planned-change` carriers so nothing points at the deleted file once it folds. A parent carrying another slug's pending markers retires only after that slug resolves: dependency-order the retiring todo after it (`instrukt todo update B --after A`).
   - ADRs do not use pending markers or companions; they land as immutable decision records.

3. **Author every pending body as future live contract in present tense.** On delivery marker lines vanish (ADD) or the companion replaces the parent (REPLACE) verbatim — so the body must already read as correct current-state contract with nothing stripped. The delivering `<slug>` belongs exclusively in the marker or companion filename, never in body prose. Never write "Pending `<slug>`, …", "will", "is planned", or history/rationale narration inside the body (`general/policy/snippet-value-contract`).

4. **Keep live current text true.** A pending carrier holds what a delivery will improve, never what is already false. When rework was prompted by finding that live text is wrong rather than merely improvable, correct the current side in the same pass and let the replacement describe the future.

5. **Enforce marker placement, block boundaries, and non-nesting.**
   - **Own line:** Every `planned`, `planned-change`, and `change` marker sits alone on its line (only whitespace around it). Inline markers are rejected. To replace a clause inside a sentence, wrap the containing line or paragraph.
   - **Whole Markdown blocks:** Place every marker between whole Markdown blocks so adding or resolving its lines splits no block and passes formatting checks (`sdlc/policy/linting-requirements`). To add, change, or remove a table row, wrap the whole table.
   - **Never nest:** No marker may open inside another slug's open block — including inside fenced code blocks (sample marker syntax uses placeholder `<slug>` or `{slug}`). When a pending change targets a region another slug already wraps, dependency-order the todos (`instrukt todo update B --after A`) so the later change authors against the earlier slug's approved design.

6. **Handle co-tenant pending blocks and companion ordering.**
   - **Aligning** another slug's pending block (the owning slug's intent moved and its pending text no longer matches) is an edit to *their* contract, not a claim on it: edit in place inside their markers, add no marker of your own, and record the alignment in the `log` artifact (when present) or commit message.
   - **Superseding** it (your delivery makes their text false) must be attributable to your slug and must not land ahead of it: carry it in a region you own, or wait for their fold and declare the deferral in your plan's documentation lane.
   - **Companion ordering:** Two pending companions on the same parent MUST be dependency-ordered (`instrukt todo update B --after A`) — never two independent reworks of one file in flight.

7. **Check sibling files and discoverability before committing.**
   - Before editing any live parent `<stem>.md`, glob its stem (`ls docs/.../<stem>.*`). If a non-empty pending companion `<stem>.<slug>.md` exists, mirror the parent edit into that companion or coordinate ownership; never mirror into an empty retirement companion (adding bytes turns it into a replacement).
   - Verify pending discoverability with `instrukt docs index --target <slug>` and `instrukt docs get <id> --target <slug>`, and run `instrukt docs units --target <slug>` in `<slug>/work` so compressed units match the delivered source (`general/spec/snippet-authoring-schema`).

## Outputs

- Valid pending markers or sibling companions naming `<slug>`, ready to validate with `instrukt docs validate` and fold cleanly at delivery.

## Recovery

- If marker validation rejects a nested or inline marker, lift markers to their own lines around whole blocks or dependency-order competing slugs with `instrukt todo update B --after A`.
