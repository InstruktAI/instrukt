---
source_sha256: fe1e7ab9a2d461ed45c9a4b4bf33e87de9e7ea0a8a2cc05f2b9f048a98f53ca4
model: gpt-6.3-astra
---
## Reality
- MUST reflect every behavioral delta in owning snippet | explicit `doc_impact_none: <reason>`.
- behavioral delta = code-enforced observable behavior a test could bind; descriptive text is documentation itself, its edit is doc-layer change not contract delta.
- directive text on agent-reachable surface = executable contract (runtime decision block, worker brief, procedure step, CLI next move); discriminator = action directed, never readership; shared human/agent string resolves to contract.
- MUST reflect directive changes in owning snippet AND independently review commit; absence of test makes higher risk; NEVER label copy-only, wording or "no logic change".
- presentation-only model prompt (summary voice, title style) = no agent action; review by `general/policy/commits`.
- snippet without `delivered_by` = current contract; stale = defect; MUST update or mark pending when code changes; pending/clearing per `general/principle/documentation-first-development`, carriers `general/procedure/pending-snippet-carriers`.
- MUST session finding current contract limit record it in owning snippet: spec Known caveats | design Failure modes when system failure; sections per `general/spec/snippet-authoring-schema`.
- MUST for agent behavior correction trace every steering text (loaded snippets, command help/prompts, briefs, runtime values), rewrite/remove every competing statement; code steering named in change and carried by delivering todo; commit body names occurrence for review of read path.
## Delivery
- whether work becomes a todo = decided before this policy applies; this policy governs docs after that routing, grants no authority.
- MUST human-governed process decisions (closed list `general/policy/human-contract`) authored by addressed agent in human's session worktree before dependent todo/delegation, never handed off; other changes MAY author upfront if context lost by handoff | delegate if lossless.
- MUST functionality todo affected snippets authored/updated pending before plan drafted; creating session if holds context handoff loses, else claimant at preparation entry; planner shapes doc work, builder executes, does not decide reflection.
- feature spec owed only for behavioral work through todo, in owning bounded context; global doctrine = directive text, reflect/review, NEVER use case.
## Review and cross-project
- NEVER self-review governed docs; doc-only commit changing what snippet establishes/directs -> independent review by `commit-reviewer` session on worktree head before integration.
- MUST change to what agents are directed to do (directive text, contracts governing how work is validated and delivered included) carry intent in commit body per `general/policy/commits`, not reviewer brief; reviewer checks against producing conversation.
- MUST author classification (directive vs other established facts) select reviewer outside brief (`general/concept/agent-characteristics`); reviewer judges diff cost and sizes review, never takes classification from assignment; every check intelligence, never prose scanning.
- MUST apply `general/policy/commits` to curation and wording. For demotion, removal, relocation or prerequisite change establish what readers receive. Only mechanical curation preserving meaning and effective delivery without expanding ambient set is exempt -- structural validation alone cannot prove delivery.
- MUST independently review additions/promotions into ambient `expanded` and its prerequisite closure, `listed`, `agents` and its closure, procedure `activation_trigger`.
- company home knowledge = ordinary project snippets/index rendered into committed `AGENTS.md` and published skills; governed by `general/policy/snippet-value-contract`, `general/policy/agent-facing-text` and `general/principle/agent-boundaries` (business facts, operating policies and documented company-side routes only; no role/surface/platform boundary crossing); MUST separate branch or worktree, serving checkout on reviewed default branch, independent review before default branch (`general/policy/commits`).
- standalone descriptive prose outside snippet system and company knowledge (README) = not governed; directive text governed everywhere.
- MUST cross-project design-context author handing mechanical write to owning-project session pass authored content verbatim | write directly in owning repo one-off worktree; receiver applies verbatim, NEVER rewrite/summarize/improve, runs owning project validation/commit/review routing | reports blocker leaving content unchanged.
- scope = all agents/sessions/documentation changes/domains; plan review hard gate, build and worktree-head review backstop; independent doc-hygiene head review catches self-reviewed/stale snippets.
- exception = trivial implementation-internal changes without contract change touch no docs.
