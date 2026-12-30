---
source_sha256: 34dad23a149a7389fd8317e4e998b701ffe856c913b7cdaa727c5e52faaee5bb
model: gpt-6.3-astra
---
- goal = keep launch-root procedures (`role`, `subscriptions`) uniquely owned per role, free of unintended duplicate handlers, and lean on activation via on-demand sub-procedures (`general/principle/priming`).
- preconditions = creating/changing `role` or `subscriptions`, or factoring large route out of entry procedure; read `general/spec/snippet-authoring-schema` for exact frontmatter fields.
1. `role` and `subscriptions` identify session entry (`general/spec/snippet-authoring-schema`). MUST apply `general/procedure/index-curation` before giving any procedure an `activation_trigger`. With cue, `role` only if dispatcher or connector also launches sessions into procedure.
2. MUST route by owning role: name responsible standing/dispatched role first; existing role -> add event/trigger as route in that role's sole entry procedure (declares all events its role answers and is the only procedure declaring that `role`); no role -> new launch-root procedure declares unique `role`.
3. MUST before declaring `subscriptions` check published responsibilities/events for overlap in same home kind; every subscribing procedure starts its own agent, so overlap valid only when separate agents intended.
4. MUST factor large handling into sub-procedure in entry procedure's group folder with no root frontmatter (`role`, `subscriptions`, `activation_trigger`):
   - entry route instructs agent to read sub-procedure by ID only when route taken.
   - NEVER list sub-procedure in entry's `## Required reads` (inlined every activation; rejected by validation).
   - shared handling used by other procedures stays Required read -- one role focus, event-specific handling loads only on arrival (`general/principle/priming`).
- recovery = on duplicate `role` or entry requiring own sub-procedure, consolidate routes under role's sole entry and replace Required read with on-demand ID instruction.
