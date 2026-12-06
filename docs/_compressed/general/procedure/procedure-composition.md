---
source_sha256: 02a8a4e710188de3dd7a4e20f89ed3cd3b22d43eddfcccd1ec42b23526564677
model: antigravity
---
- goal = keep launch-root procedures (`role`, `subscriptions`) uniquely owned per role, free of unintended duplicate handlers, and lean on activation via on-demand sub-procedures (`general/principle/priming`).
- preconditions = creating/changing `role` or `subscriptions`, or factoring large route out of entry procedure; read `general/spec/snippet-authoring-schema` for exact frontmatter fields.
1. launch-root frontmatter (`role`, `subscriptions`) marks dispatched/connected/subscribed sessions (`general/spec/snippet-authoring-schema`); on-demand activatable procedure carries `activation_trigger` without `role`, adding `role` only when also dispatched/connected as launch root.
2. MUST route by owning role: name responsible standing/dispatched role first; existing role -> add event/trigger as route in that role's sole entry procedure (declares all events its role answers and is the only procedure declaring that `role`); no role -> new launch-root procedure declares unique `role`.
3. MUST before declaring `subscriptions` check published responsibilities/events for overlap in same home kind; every subscribing procedure starts its own agent, so overlap valid only when separate agents intended.
4. MUST factor large handling into sub-procedure in entry procedure's group folder with no root frontmatter (`role`, `subscriptions`, `activation_trigger`):
   - entry route instructs agent to read sub-procedure by ID only when route taken.
   - NEVER list sub-procedure in entry's `## Required reads` (inlined every activation; rejected by validation).
   - shared handling used by other procedures stays Required read -- one role focus, event-specific handling loads only on arrival (`general/principle/priming`).
- recovery = on duplicate `role` or entry requiring own sub-procedure, consolidate routes under role's sole entry and replace Required read with on-demand ID instruction.
