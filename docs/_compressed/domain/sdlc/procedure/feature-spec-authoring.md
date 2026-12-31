---
source_sha256: 5f6d1bb6106b9197fb29bc786c54f73e07a0ba740518781951ba61e0eda6f918
model: claude-opus-5-6
---
- MUST load hub-and-spoke placement (`sdlc/principle/documentation-first-development`) and pending mechanics (`general/procedure/doc-snippet-authoring`); concept-name spec at `spec/feature/<context>/<concept-name>.md` in owning context's scope (usually `docs/project/`), never slug-name.
### 1. Classify twice
- MUST ask whether change alters test-bindable contract; no -> stop, no feature spec. Then establish stakeholder and completed user goal before Gherkin: stakeholder's own terms, product owner can accept/reject release on it (section 3a). Configuration task can qualify; supporting fields, parser branches, validation examples or usefulness alone never qualify.
- MUST place necessary subfunction/internal rules, invariants, refusals and tables in prose. Both prose and scenarios bind only software state and observable tool behavior (`general/principle/intelligence-boundaries`); coordination, role handoffs, workflow choreography belong in `docs/domain/sdlc/procedure/` procedures and briefs.
- MUST treat goal-threatening refusal, ordinary outage or failure with recorded occurrence/dangerous path (`sdlc/concept/defect-evidence`) as goal extension. Crash/interleaving matrices are mechanism, never extensions; put required invariants in prose.
- MUST changed exposure -> state software-owned observable protection incl. permitted recipient/effect and required protection unavailable behavior (`sdlc/policy/security-awareness`); internal safeguards in prose unless user-goal rule admits scenario.
- MUST use code inventory only to establish implementation behavior (`general/principle/intent-first-documentation`); author admitted goals in Gherkin at step 4. Classify existing scenarios before repair, including ones naming functions/events/fields: repair wording for valid goal, retire mechanics/duplicates under step 5. Preserve necessary requirement at actual owner; exclude incidental details per `general/policy/snippet-value-contract`.
### 1a. Select owning context
- MUST choose context deciding behavior per `sdlc/policy/domain-ownership`; observer, adapter, transport, scheduler and runtime host do not determine owner. Split journeys into owner-local contracts; architecture may coordinate, never share ownership. Unclear single owner -> stop and resolve boundary.
- MUST decide per use case: before authoring read specs of every context whose outcomes its `Then` asserts. Discover via `instrukt docs index --areas spec` (includes current project) | `instrukt docs index --project <slug>` (named project); use `--target <slug>` for pending owner. No cross-context reference list; ownership boundary claims live in owner's domain spec (`sdlc/spec/domain-spec`); cite dependency's spec plainly by id.
### 2. Name stakeholder actor
- MUST name person pursuing goal or agent acting for named person; ambiguous actor or coordinating platform machinery = defect.
### 3. Write at behavior level
- MUST every sentence survive behavior-preserving refactor unchanged regardless of stakeholder; exclude function names, modules, schema fields, CLI internals and event names.
### 4. Structure use cases for stable identity
- MUST place identified scenarios under `Use cases` in `spec/feature` schema (`instrukt docs schema <folder>`): unique within-spec `UC-<area><n>:` subsection, exactly one fenced Gherkin block each. Anonymous Gherkin outside `UC-` heading -> classify under step 1 before id; only admitted goals enter id backlog and acquire bindings. Address = `spec_id + UC-id`.
### 5. Honor identity immutability
- NEVER renumber or reuse assigned id. Header carries id alone; predicate states current behavior, leave edit counts, revision digits and supersession history in git. Retire by retaining header without Gherkin block.
- MUST treat change as semantic if anything bound to old sentence would now judge differently. Revalidate every bound source declaration in same change -- synchronization rejects intermediate state.
### 6. Gate volume by falsifiability
- MUST one falsifiable behavioral rule, one facing, one trigger class per use case. Data variations = examples/outline within it, one test runs one representative row (`sdlc/policy/testing`, rule 8); never table differing outcomes. Split unrelated rules.
- MUST state a decision that depends on several conditions once as a rule in the spec's prose, its owner's tests covering each condition, and let the scenario show one situation in which the person meets its result -- the use case's one test checks every promised outcome (`sdlc/policy/testing`, rule 8), so walking each condition forces one long test.
- MUST collapse duplicates corpus-wide: strip actor/surface words from `Then`; same rule -> one owner's scenario regardless of facing, entry point, transport or computer. Prepare lanes prune by these rules; no numeric cap.
- NEVER restate consumer observation of another context's decision. Cite owner id in one prose sentence about local contribution or write local use case asserting only local decisions.
### 7. Mark pending behavior
- MUST state future contract in present tense within delivering todo's `planned:<slug>` (new scenario) or `planned-change:<slug>` (changed); delivery folds marker. Never overwrite live spec with undelivered behavior. False current spec -> bind planned marker to delivering todo or correct to current truth.
### Recovery
- MUST multiple blocks under one `UC-` -> classify each before restructuring; consolidate variations, retire mechanics preserving requirements, assign fresh ids only to distinct admitted goals; preserve original identity and revalidate affected bindings.
- MUST collision -> established lineage retains id; between pending claims earlier committed reservation wins. Later carrier's owner assigns fresh id in intended semantic family, updates every carrier-owned reference, reruns synchronization. Never rename both sides/live id or rely on automatic reassignment.
- MUST all `Then` clauses foreign -> retire per step 5, at most one prose sentence naming local contribution and owner id. Mixed -> delete foreign clause, never reword. Pending foreign scenario -> delete with planned block, never reuse id. Never extend consumer scenario toward owner rule.
