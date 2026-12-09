---
source_sha256: 6eebe7df1bfc28303d2401fce173827312655255491022b9fd7bfefe0b12258b
model: claude-fable-5-2
---
- MUST cite snippet by id (`general/policy/leadership`, `<domain>/spec/<name>`, `project/<slug>/spec/domain/<context>`) in `## Required reads`, See Also and prose; never file path or home location; CLI resolves id; code reference stays repository-relative path.
- MAY name domain bare (`<domain>`) in `## Required reads` = domain's `expanded` set with closure, as `instrukt docs get --domain <x>` renders in full.
- Required reads = static declarations, single enforced mandatory-read mechanism for static artifacts; runtime-generated brief/formatter/peer message names id and when needed `instrukt docs get <id>`, receiver reads under own discipline -- no embedded rendering.
- MUST require only knowledge beyond other required-read closures; redundant read = validation finding naming implying read.
- MUST for local retrieval reference upward only wherever reference stands (Required reads incl. bare domains, See Also, prose): `system` -> `system` only, `agents` snippet (correction for one agent CLI) MAY also name `general`; `general` -> `general` and `system`; other domain -> own domain, `general` and `system`, never sibling; project -> own project, `system`, any domain (incl. `general`), never another project; `index.yaml` -> own position only (`general/spec/snippet-authoring-schema`).
- id shown as illustration = same direction; MUST use placeholder such as `<domain>/policy/<name>` where illustration needs an id the text may not name -- reader holds upstream bodies only.
- NEVER reference project material in published snippet, Required read or citation; project implementation lives in its own loaded snippets.
- reader's own project pattern (project/<slug>/... where <slug> = reader's project) = placeholder, not reference; MAY occur anywhere.
## Skill bodies
- MUST keep skill-selected body self-contained: instructions, selected docs and transitive prerequisites belong to body, carried in own skill; references only within skill; no originating computer, separate installed body or platform baseline needed.
- skill boundary = additional to local direction; excluded body retains local contract.
- company skill authored body = explicitly declared shared company base + company-owned project knowledge, fixed by owning publication contract; references add no layers; selected documents and transitive prerequisites remain within composition and carried in skill; ordinary domain skill not widened beyond own domain by company exception.
- NEVER satisfy boundary by importing/bundling external documents or prerequisite closures, removing references or leaving them unresolved -- required knowledge must actually exist within authored body.
## Inline citations
- MUST cite another owner's rule as one-clause gist + backticked owner id, never restate; gist carries force at point of action; Gherkin predicate owned elsewhere = same rule, not new use case under other actor/surface; cite own one-sentence contribution + owner id.
- bare backticked id = pointer, not citation; use for where not what.
- NEVER cite path or section anchor -- anchor-dependent rule belongs in smaller snippet.
- MUST if more than gist needed make owner Required read or narrow citing text; gist uses owner's terms for required behavior, not internal lists/sections/headings.
- citation/anti-duplication = within permitted boundary, no authority to reference/import outside published skill.
- scope = all AI agents, all repos, static/runtime documentation references; static declarations apply to prerequisite-bearing snippets and `index.yaml` entries.
- MUST place static Required reads in `Required reads` section immediately after H1; soft references in bottom `See also` section.
- validation = unknown required id/domain, redundant closure read, Required read/See Also against direction; MUST reviewers hold every other id mention to direction.
- MUST reviewers judge skill knowledge completeness + prerequisites against boundary by intelligence; structural links/clean rendering alone do not establish completeness.
- MUST reviewers replace restatement with owner citation only within permitted boundary.
- MUST changing snippet author checks all its citations before commit, reviewer rechecks all (touched or not); fixes limited to citations not own content.
- MUST when changed what owner establishes, author finds citing snippets by id; reviewer checks each citation still holds.
- inline citation vs example vs placeholder = reading judgment, no scanner (`general/principle/intelligence-boundaries`).
- exception = domain entry rule of `system/policy/context-retrieval` names `general` domain and its read command -- it is the instruction that loads `general`, reader acts on it holding `system` alone.
