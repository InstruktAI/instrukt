---
source_sha256: d284502b6eb7fc8326f724b906ecd3cf7abc95f96d52308db0bd8b4d498e9e7c
model: claude-opus-5-6
---
- scope = every todo carrying a `prd`; task plans and irreversibility sign-offs follow `sdlc/procedure/lifecycle/overview`; no exceptions.
- MUST offer every reviewed PRD to the human: independent `prd-reviewer` approves a PRD without earlier approval -> `todo-owner` presents it in its own conversation, releases its claim, stops -- whoever asks for work has not seen the design that answers it; scope, exclusions and risks are theirs to decide.
- approval = human's answer to that PRD, given after being shown the reviewed PRD, in `todo-owner`'s conversation | by an owner on the todo's GitHub issue; what a human said earlier (asking for the work, settling intake choices, releasing it) shapes the PRD -- presenting asks for that decision, not for confirmation of settled intent (`general/policy/human-contract`).
- approval carries to a revision only while everything the human approved still holds: each change corrects reasoning, evidence, wording or mechanism and leaves scope, every outcome and every success criterion as approved -- nothing new to decide.
- MUST return every other revision, and one whose effect is uncertain, to the human; `todo-owner` presents what differs from the PRD they approved.
- `prd-reviewer` decides whether an approval carries, comparing approved and revised PRD; author NEVER classifies own revision.
- enforcement = `prd-reviewer` records carry conclusion in its report; work record requires current approving review before any PRD approval is recorded; quoted words and timestamp let anyone hold the stamp against the conversation.
