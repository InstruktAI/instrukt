---
source_sha256: 48f553c0108ef1c90e41dddbbf1a27393d88aef5709d02900abfa0b0f9bce9d5
model: gpt-6.3-astra
---
## Required reads

- [general/concept/documentation-snippets](../concept/documentation-snippets.md)
- [general/principle/intent-first-documentation](../principle/intent-first-documentation.md)
- [general/policy/referencing-doc-snippets](referencing-doc-snippets.md)
- [general/policy/artifact-scope](artifact-scope.md)

## Value test
- MUST earn snippet by changing future-agent behavior in at least some session; before drafting:
1. Name specific future-agent question answered.
2. Prove not already answered by relevant source read under a minute, already-loaded global policy/principle, project README, or existing snippet (reference instead).
- MUST if question unnamed or already answered skip | add one-line upstream pointer under "See also" of existing snippet; default skip unless justified, not produce when applicable.
## Anti-patterns
- NEVER restate code/config/workflow YAML; point to authoritative artifact.
- NEVER copy values owned by code/config/schema/runtime registry (numbers, durations, limits, thresholds, ports, paths, defaults, cadences, retention, enum members, configured services, registry contents); state purpose/invariants/owner, declaration carries value; never copy owned example shape (JSON/YAML, generated file contents, captured output), name schema/source instead -- stale copies compete with authority.
- MUST one owning snippet per normative rule; other snippets cite gist + owner id (`general/policy/referencing-doc-snippets`); applies across global/local, policies, principle vs operational policy, own sections; permitted reference boundary governs, external citation/bundling outside declared authored skill body cannot satisfy completeness.
- MUST local variation own only what changes -- copied steps miss corrections and safeguards.
- NEVER section echo: Enforcement names who detects violation and where (gate/review lane/check), one line if reviewers applying Rules are whole mechanism; never re-list Rules as violations; Rationale names protected invariant not rule.
- MUST test consumer restatement by deleting every `Then` clause or sentence whose outcome another context's spec owns; actor/surface/transport/location words (operator, view, row, pane, command, adapter, computer, relay) not predicate; if nothing remains remove use case, cite owner once in prose; if own gesture/request contents/display remains, use case only if falsifiable without owner's outcome in `Then` clauses, else at most one sentence + owner id (`general/policy/referencing-doc-snippets`); deciding context = domain ownership question; pending owner's rule discover via `instrukt docs index` slug suffix, render `instrukt docs get <id> --target <slug>`.
- NEVER layer bleed: principle owns disposition/reasons/tensions not enforcement-grade rules; operational policy owns rules not procedure mechanics; procedure owns steps.
- MUST ambient `index.yaml` `expanded` + closure (every session position reaches) | `agents` (every session of CLI) hold dispositions and universally acted-on rules only; declaration schemas, catalogs, role mechanics, lookup tables on demand, named by always-on rule when applicable.
- MUST reserve `listed` for references readers need to know exist before task names them. Procedure `activation_trigger` for independent recognition of an operation MUST pass stricter `general/procedure/index-curation` test. Neither for ADRs, feature specs, subsystem designs or position-wide catalog -- each ambient character costs all reached sessions (`docs/system/` every adopting computer session; domain incl. `docs/domain/general/` every loading session; `docs/project/` every repo session).
- NEVER generic language/framework facts already covered by global language policy.
- NEVER vendor restatement as own contract; third-party behavior conditional on vendor version/config/state, cite vendor source in one depending bounded context, never universalize one observation.
- NEVER fill taxonomy slots for coverage; discovery-to-taxonomy = shapes worth considering not checklist.
- NEVER one-off runbook snippet for single cutover/migration/fleet reconfiguration; steps belong to performing todo's `implementation-plan` | `task-plan`, reviewed and retired with work; irreversible steps warrant plan review not snippet.
- MUST avoid prohibition priming: state role's wanted reality not excluded acts; definition/reader roles/bounded counter for already invited act owned by `general/policy/agent-facing-text`.
- MUST body state only present-tense intent/contract, never narration:
  - history -> git; no previous contract/version/revision/edit count in body (re-derive from current reality yields same bytes); incident reason = present invariant not incident retelling.
  - rationale -> own Rationale section if type has one else drop; ADR only real contestable decision (`general/policy/adr-discipline`), pointer in `## See Also` never inline.
  - pending status/provenance -> `delivered_by` frontmatter only, never delivering slug in body; pending body present-tense contract (`general/principle/documentation-first-development`).
  - future framing -> present-tense intended shape, not forecast.
## Commands and placeholders
- MUST retrieval mechanics stated once per target (`system/policy/context-retrieval` local; `SKILL.md` published); outside baseline/schema snippets defining local retrieval (`system/policy/context-retrieval`, `general/policy/agent-artifact-governance`, `general/spec/snippet-authoring-schema`, `general/policy/referencing-doc-snippets`, `general/concept/documentation-snippets`) name snippet ID only rather than repeat `instrukt docs get`.
- MUST local-only shared doctrine anchor exact `instrukt <subcommand>`; no copied `--flag` recipes, leave syntax to `<command> -h` (`general/policy/command-contract-read`).
- MUST multi-target snippets (local runtimes + published skills/remote) place target-specific steps behind `<!-- @config: ... -->` placeholders filled per target, not vague prose replacing commands.
- MUST CLI commands in inline code spans or fenced blocks (`general/spec/snippet-authoring-schema`); project snippets exempt shared retrieval/`--flag` restrictions.
## Statement ownership
- MUST split mixed-owner statement before placement; owner decides home.
- own surface guarantee = domain's surface spec verified by feature spec; third-party behavior = vendor source/docs cited by depending procedure; rule across activities = owning policy available at each decision; operation within task = procedure step or shared procedure named by callers; deployment fact = owning project, procedure names needed capability not version; outcome decided by another context = deciding context spec, observer spec at most one sentence of own contribution + owner id.
- MUST spec state current delivered behavior; undelivered intent only pending section under delivering slug.
## Value creators
- durable intent code cannot express = constraint reasons, defenses, trade-offs; non-obvious gotchas = avoid wrong path; live tech debt/drift = known intent-implementation divergences/deprecation phases; reverse pointers = implementing project points to global policy ID instead of duplicating contract, adds only local extension if any.
- scope = all snippet authoring and company home knowledge: manual `general/procedure/doc-snippet-authoring`, automated project analysis, future flows (scaffolding/manual updates); company ordinary project snippets/index value test, `general/policy/agent-facing-text` and all anti-patterns incl. Narration apply fully within self-contained skill body reference boundary (`general/policy/referencing-doc-snippets`).
- enforcement = procedural not structural; author before drafting, reviewer during review; no automated free-text grader (`general/principle/intelligence-boundaries`).
- `general/procedure/doc-snippet-authoring` Required-reads this policy, installs Step 0 ("Earn the snippet") before taxonomy; a snippet-authoring procedure Required-reads `general/procedure/doc-snippet-authoring`, inherits transitively.
- MUST reviewer reject failed value test, skip snippet | replace with reference under "See also" of upstream source; discovery-to-taxonomy tables in `project-analysis` and `init-scaffolding` each row conditional on value test.
- no exceptions; failed value test -> no snippet authored.
