---
source_sha256: c120801c29e73b9db693d7d3b4fa7e519de980b37976d96da572faeb3a8acc2d
model: antigravity
---
- Required reads = [general/principle/documentation-first-development](../principle/documentation-first-development.md).
- preconditions = tracked todo `<slug>` owns pending change (`general/policy/commits`); authority and value established under `general/procedure/doc-snippet-authoring`; read `general/spec/snippet-authoring-schema` for exact `delivered_by` and pending frontmatter rules.
1. MUST author pending carriers in `<slug>/work` (orchestrator/workers) or written ahead in one-off worktree merged onto `main` before todo starts; target-scoped `instrukt docs` views read `<slug>/work` (fallback legacy prepare branch); `integrate` folds into `main` clearing `binding_reservations` once attached tests present; NEVER overwrite or delete live snippet in place before delivery.
2. match carrier to shape:
   - NEW SNIPPET (brand-new undelivered file) = declare `delivered_by: [<slug>]` in frontmatter (`general/spec/snippet-authoring-schema`); NEVER omit `delivered_by` (absent marks live contract); `integrate` clears on delivery.
   - ADD (new content/scenario/rule/section in existing snippet) = in context under correct heading wrapped in `<!-- planned:<slug> -->` ... `<!-- /planned:<slug> -->`; Gherkin appends `### UC-...`, never reshuffle; delivery strips marker lines.
   - CHANGE/REMOVE (bounded replacement/removal) = `<!-- planned-change:<slug> -->` current `<!-- change:<slug> -->` replacement `<!-- /planned-change:<slug> -->`; empty replacement = localized removal; default `instrukt docs get` strips to current, target-slug mode (see help) and fold strip to replacement.
   - REPLACE (wholesale rework) = sibling companion `<stem>.<slug>.md` beside `<stem>.md`, complete next version with parent frontmatter/body (not diff); filename alone is link, NEVER add parent frontmatter field; delivery replaces parent and deletes companion.
   - RETIRE (whole snippet capability removed) = zero-byte sibling `<stem>.<slug>.md`; parent stays live true until delivery (`general/policy/documentation-discipline`); fold deletes both; remove all references (Required reads, See Also, inline) via same slug's `planned-change` carriers; parent carrying another slug's pending markers retires only after it via `instrukt todo update` (see help).
   - ADRs = immutable decision records, never pending markers or companions.
3. MUST author every pending body as future live contract in present tense; `<slug>` lives ONLY in `delivered_by`, marker, or companion filename, NEVER in body prose; NEVER write "Pending `<slug>`", "will", "is planned" or history narration (`general/policy/snippet-value-contract`).
4. MUST keep live current side true; when rework was prompted by already-false live text, fix current side in same pass and let replacement describe future.
5. marker grammar:
   - MUST place every `planned`, `planned-change`, `change` marker alone on its own line (no inline markers; wrap whole line/paragraph for clause edits).
   - MUST place markers between whole Markdown blocks so adding/resolving breaks no block (`sdlc/policy/linting-requirements`); table row change wraps whole table.
   - NEVER nest markers (including inside fenced code blocks; sample syntax uses `<slug>` or `{slug}`); competing pending edits on same region -> dependency-order via `instrukt todo update` (see help).
6. co-tenant edits and ordering:
   - aligning another slug's pending block (their intent moved) = edit in place inside their markers, add no marker of your own, note in `log` artifact or commit message.
   - superseding another slug's pending block (your delivery makes their text false) = must be attributable to your slug and not land ahead; carry in own region or wait for fold and declare deferral in plan docs lane.
   - MUST dependency-order two pending companions on same parent via `instrukt todo update`, never independent.
7. MUST before editing live parent `<stem>.md` glob `ls docs/.../<stem>.*`: mirror edits into any non-empty companion `<stem>.<slug>.md` or coordinate ownership; NEVER write into empty retirement companion.
- MUST verify pending discoverability, target-scoped rendering, and delivered compressed-unit freshness in `<slug>/work` through `instrukt docs index`, `instrukt docs get`, and `instrukt docs units` in target-slug mode (read each subcommand's help for exact flags; `general/spec/snippet-authoring-schema`).
- recovery = lift inline/nested markers to whole-block lines or dependency-order competing slugs through `instrukt todo update`.
