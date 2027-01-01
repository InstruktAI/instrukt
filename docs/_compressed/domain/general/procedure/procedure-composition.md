---
source_sha256: 56e89ac244b1a9f3bc4f89759a11ebb1b965a7506f69eccb91f1a1c569e3d314
model: gpt-6.3-astra
---
- goal = keep shared work in one procedure (`general/policy/snippet-value-contract`), launch-root procedures (`role`, `subscriptions`) uniquely owned per role, free of unintended duplicate handlers, lean via on-demand sub-procedures (`general/principle/priming`).
- scope = choosing, writing or adapting procedure; launch declarations | factoring large route -> read `general/spec/snippet-authoring-schema` for exact frontmatter fields.
## Choose what to reuse
1. MUST seek shared procedure for same outcome, read steps, outputs and recovery; fits -> use ID directly.
2. MUST shared procedure consulting local fact, preference or policy -> record in project or company knowledge, keep shared entry.
3. MUST changed workflow -> local variation sole entry, require shared procedure by ID in `## Required reads` within `general/policy/referencing-doc-snippets` boundary, state what shared procedure handles and only local differences; name additional conditional procedure at need -- reads instruct same agent (`general/spec/snippet-authoring-schema`).
4. MUST distinct process shared workflow cannot serve -> write independent procedure, reuse applicable smaller procedures (`general/policy/snippet-value-contract`).
## Write for variation
- MUST shared author name local choices, answer sources and missing-answer handling; make mandatory safeguards explicit; check agent sees policy before acting; resolve conflicting decision with owner before relying on variation.
- local variation | later shared revision grants no new contact or record change authority (`general/principle/agent-boundaries`).
## Launch or route
1. `role` and `subscriptions` identify session entry (`general/spec/snippet-authoring-schema`). MUST apply `general/procedure/index-curation` before giving any procedure an `activation_trigger`. With cue, `role` only if dispatcher or connector also launches sessions into procedure.
2. MUST route by owning role: name responsible standing/dispatched role first; existing role -> add event/trigger as route in that role's sole entry procedure (declares all events its role answers and is the only procedure declaring that `role`); no role -> new launch-root procedure declares unique `role`.
3. MUST before declaring `subscriptions` check published responsibilities/events for overlap in same home kind; every subscribing procedure starts its own agent, so overlap valid only when separate agents intended.
4. MUST factor large handling into sub-procedure in entry procedure's group folder with no root frontmatter (`role`, `subscriptions`, `activation_trigger`):
   - entry route instructs agent to read sub-procedure by ID only when route taken.
   - NEVER list sub-procedure in entry's `## Required reads` (inlined every activation; rejected by validation).
   - shared handling that specific procedures opt into (such as `general/procedure/working-tools` or shared domain policies) stays a `Required read`, while standing activation delivers applicable shared event-handling instructions automatically (`general/spec/snippet-authoring-schema`) -- one role focus, event-specific handling loads only on arrival (`general/principle/priming`).
- outputs = single entry per routine, decisions available at need, valid launch-root declarations (`instrukt docs validate`).
- MUST unresolved required procedure -> check publication and reference boundary (`general/policy/referencing-doc-snippets`), report remaining gap to owner, leave affected work pending -- copy loses corrections (`general/policy/snippet-value-contract`).
- recovery = on duplicate `role` or entry requiring own sub-procedure, consolidate routes under role's sole entry and replace Required read with on-demand ID instruction.
