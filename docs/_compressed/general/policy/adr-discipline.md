---
source_sha256: 3d71926bf596e7b41f710a1eaa886254b0119953d576f90969d6d6b404acf801
model: gpt-6.2-sol
---
- MUST read general/spec/snippet-authoring-schema (../spec/snippet-authoring-schema.md).
- ADR = one real contestable atomic decision with genuine alternatives, only when its reasoning is needed to work safely with what was built.
- PREFER no ADR; MUST omit for new/tightened contracts, clarifications, restatements, alignment to settled decisions, unclear cases; NEVER author preemptively, to satisfy process or by clerical habit.
- MUST author BEFORE | ALONGSIDE primary artifact change, never retroactively long after.
- MUST place at `docs/project/adr/NNNN-<kebab-case-title>.md`, peer to `spec/`, `design/`, `policy/`, `procedure/`, `concept/`, NOT under `design/`; follow `type: adr` schema (Context / Decision / Consequences, required `date` and `number` frontmatter); discover via `instrukt docs index --areas adr`.
- MUST keep primary artifacts (specs, procedures, principles) current state only, not reasoning logs; ADR contains only why of contested fork, not definition/contract/current state (spec/policy/schema material even if dressed as ADR).
- MUST point related project-scoped snippet to ADR via soft reference in `## See Also`; NEVER point global snippet to project ADR -- portable doctrine; project ADR discoverable via project index, records why project adopted global contract; NEVER name ADR reasoning inline in primary body.
- ADR body (Context / Decision / Consequences / Alternatives Considered) = immutable historical record; only mutable element optional `## Status`; absent status = live accepted.
- MUST record reversal/narrowing in new ADR, then set old `## Status` to `Superseded by ADR-NNNN` | `Superseded in part by ADR-NNNN` | `Deprecated`; NEVER edit old body or delete ADR -- decision and supersession stay on timeline.
- MUST keep one standalone ADR per atomic decision; cohesive contract whose parts cross-reference = spec/domain doc, not mutually referencing ADRs.
- MAY reference earlier ADR in body; NEVER reference later ADR there; sole forward link = `## Status` supersession pointer added at supersession, not authoring; only place later ADR id appears in earlier ADR; applies ADR -> ADR only, not snippet `## See Also`.
- NEVER include todo, slug, `delivered_by`, delivery or TBD -- record decisions, never work; `adr` snippet outside pending/delivery machinery, no `delivered_by` or companion file; lands when decision made.
- scope = all agents authoring/modifying snippets under `docs/`, architecture under `docs/project/design/architecture/`, policies/principles/procedures/concepts/specs at any level.
- MUST consult policy in doc-snippet-authoring; reviewers verify real contested fork and reject no-fork ADR.
- no ADR required = typos, formatting, example additions, reorganization without semantic change, broken-reference fixes; inventory of existing state not fresh decision (decision when implementation landed); internal-only wording/readability changes without decision; when in doubt write none.
