---
source_sha256: 50024a38e425891f1af79322167d1fc11b33b7524987a026a95e19153b31595c
model: gpt-6.2-sol
---
- conversation search = layers separated by purpose and owner, independent of runtime/project/storage/chat provider.
- business conversations = human-human discussion/company channels; MUST search via business chat connectors; application remains source of record, NEVER duplicate surrounding channel history into cold dialogue archive.
- active work = human/agent inputs to agents, delegated tasks, subagents, automated runs, tool traces and diffs; MUST search via active runtime; temporary hot window; finished quiet work eligible for runtime cleanup under its retention contract.
- human-agent dialogue = direct dialogue, human coaching of otherwise automated work, agent handling of connected human request; cold text-only history store, multi-year sense-making after hot work is gone.
- MUST keep pure agent-agent work in active-work layer; human entering to coach -> conversation relevant to dialogue layer; retention of handling a connected request does not extend to surrounding business history.
- feature contracts = owners of selection evidence, capture guarantees, isolation and cleanup conditions.
