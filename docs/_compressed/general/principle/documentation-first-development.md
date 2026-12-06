---
source_sha256: 16d76ae600cbbbfdeaf6d7a4c1661453c94b4fc33afe1468cab747a1166040f2
model: antigravity
---
- documentation = source of truth for current and intended system; intended snippet = shareable, reviewable, binding design, not wish or forecast.
- MUST design in docs before implementation, but tracked document only after active participants converge and authoring context releases agreed outcome -- conversation and living workspace shape design, not contract.
- MUST distinguish intended behavior from current contract and name delivery making it current; unmarked text = current behavior.
- pending representation and authoring mechanics = `general/spec/snippet-authoring-schema` and `general/procedure/pending-snippet-carriers`.
- MUST fold delivered pending material into current contract without erasing unrelated current or pending contracts; system enforces reconciliation, not memory.
- MUST keep shared design in reachable pending docs, not fragmented todo-local artifacts; pending snippets get same review surface as code (PRs, lint, validation); related builds reference same design -- alignment before implementation cost.
- enforceable rules = `general/policy/documentation-discipline`: functionality work authors snippets first, every behavioral delta reflected, stale current snippet = defect.
- authoring mechanics (planned sections and companions) = `general/procedure/pending-snippet-carriers` (reached from `general/procedure/doc-snippet-authoring`); field shapes = `general/spec/snippet-authoring-schema`.
- `instrukt docs index` = owning slugs inline for every pending snippet; current no suffix, new pending `(delivered by: <slugs>)`, live with incoming change `(superseded by: <slugs>)` -- state and delivery owner in one lookup.
- MUST revive delivery path | remove pending material when deferred, frozen or abandoned delivery no longer committed -- doc layer holds actual delivery intent.
- MUST check whether design is pending before assuming current behavior -- product owner forward anchor vs agent current ground.
- MUST author design learned by touching code as pending, attempt work, revise as learned, then deliver -- honest current vs intended, not omniscience.
- NEVER touch doc layer for trivial implementation-internal changes without contract change -- scale with reach and size.
