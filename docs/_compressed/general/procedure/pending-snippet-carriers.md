---
source_sha256: 22a3e9b3004935f5dc854456c77a346ee580a1ca2c5da9277c9a0067ee8be9c4
model: antigravity
---
- Required reads = [general/principle/documentation-first-development](../principle/documentation-first-development.md).
- preconditions = tracked todo `<slug>` owns pending change (`general/policy/commits`); authority and value established under `general/procedure/doc-snippet-authoring`.
1. MUST author pending carriers in `<slug>/work` (orchestrator/workers) or written ahead in one-off worktree merged onto `main` before todo starts; `--target <slug>` reads `<slug>/work` (fallback legacy prepare branch); `integrate` folds into `main` clearing `binding_reservations` once attached tests present; NEVER overwrite or delete live snippet in place before delivery.
2. match carrier to shape:
   - ADD (new content/scenario/rule/section) = in context under correct heading wrapped in `<!-- planned:<slug> -->` ... `<!-- /planned:<slug> -->`; Gherkin appends `### UC-...`, never reshuffle; delivery strips marker lines.
   - CHANGE/REMOVE (bounded replacement/removal) = `<!-- planned-change:<slug> -->` current `<!-- change:<slug> -->` replacement `<!-- /planned-change:<slug> -->`; empty replacement = localized removal; default `instrukt docs get <id>` strips to current, `--target <slug>` and fold strip to replacement.
   - REPLACE (wholesale rework) = sibling companion `<stem>.<slug>.md` beside `<stem>.md`, complete next version with parent frontmatter/body (not diff); filename alone is link, NEVER add parent frontmatter field; delivery replaces parent and deletes companion.
   - RETIRE (whole snippet capability removed) = zero-byte sibling `<stem>.<slug>.md`; parent stays live true until delivery (`general/policy/documentation-discipline`); fold deletes both; remove all references (Required reads, See Also, inline) via same slug's `planned-change` carriers; parent carrying another slug's pending markers retires only after it via `instrukt todo update B --after A`.
   - ADRs = immutable decision records, never pending markers or companions.
3. MUST author every pending body as future live contract in present tense; `<slug>` lives ONLY in marker or companion filename, NEVER in body prose; NEVER write "Pending `<slug>`", "will", "is planned" or history narration (`general/policy/snippet-value-contract`).
4. MUST keep live current side true; when rework was prompted by already-false live text, fix current side in same pass and let replacement describe future.
5. marker grammar:
   - MUST place every `planned`, `planned-change`, `change` marker alone on its own line (no inline markers; wrap whole line/paragraph for clause edits).
   - MUST place markers between whole Markdown blocks so adding/resolving breaks no block (`sdlc/policy/linting-requirements`); table row change wraps whole table.
   - NEVER nest markers (including inside fenced code blocks; sample syntax uses `<slug>` or `{slug}`); competing pending edits on same region -> `instrukt todo update B --after A`.
6. co-tenant edits and ordering:
   - aligning another slug's pending block (their intent moved) = edit in place inside their markers, add no marker of your own, note in `log` artifact or commit message.
   - superseding another slug's pending block (your delivery makes their text false) = must be attributable to your slug and not land ahead; carry in own region or wait for fold and declare deferral in plan docs lane.
   - MUST dependency-order two pending companions on same parent (`instrukt todo update B --after A`), never independent.
7. MUST before editing live parent `<stem>.md` glob `ls docs/.../<stem>.*`: mirror edits into any non-empty companion `<stem>.<slug>.md` or coordinate ownership; NEVER write into empty retirement companion.
- MUST verify pending discoverability via `instrukt docs index --target <slug>`, `instrukt docs get <id> --target <slug>`, and `instrukt docs units --target <slug>` in `<slug>/work` (`general/spec/snippet-authoring-schema`).
- recovery = lift inline/nested markers to whole-block lines or dependency-order competing slugs via `instrukt todo update B --after A`.
