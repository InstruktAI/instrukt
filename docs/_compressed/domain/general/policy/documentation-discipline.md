---
source_sha256: dbffd9f21358dbccef337849c0d9963bd914132d353f6f7c059e7345e9f9cb10
model: antigravity
---
## Reality
- MUST reflect every behavioral delta in owning snippet | explicit `doc_impact_none: <reason>`.
- behavioral delta = code-enforced observable behavior a test could bind; descriptive text is documentation itself, its edit is doc-layer change not contract delta.
- directive text on agent-reachable surface = executable contract (runtime decision block, worker brief, procedure step, CLI next move); discriminator = action directed, never readership; shared human/agent string resolves to contract.
- MUST reflect directive changes in owning snippet AND independently review commit; absence of test makes higher risk; NEVER label copy-only, wording or "no logic change".
- presentation-only model prompt (summary voice, title style) = no agent action; review by `general/policy/commits`.
- snippet without `delivered_by` = current contract; stale = defect; MUST update or mark pending when code changes; pending/clearing per `general/principle/documentation-first-development`, carriers `general/procedure/pending-snippet-carriers`.
- MUST session finding current contract limit record it in owning snippet: spec Known caveats | design Failure modes when system failure; sections per `general/spec/snippet-authoring-schema`.
- MUST for agent behavior correction trace every steering text (loaded snippets, command help/prompts, briefs, runtime values), rewrite/remove every competing statement; code steering named in change and carried by delivering todo (`sdlc/policy/process-change-authority`); commit body names occurrence for review of read path (`sdlc/policy/definition-of-done-lanes`, Doc-snippet hygiene).
## Delivery
- todo routing = `sdlc/policy/todo-creation-discipline`; this policy governs docs after routing, grants no authority.
- MUST human-governed process decisions (closed list `general/policy/human-contract`) authored by addressed agent in human's session worktree before dependent todo/delegation, never handed off; other changes MAY author upfront if context lost by handoff | delegate if lossless.
- MUST functionality todo affected snippets authored/updated pending before plan drafted; creating session if holds context handoff loses, else claimant at preparation entry; planner shapes doc work, builder executes, does not decide reflection.
- feature spec owed only for behavioral work through todo, in owning bounded context (`sdlc/principle/documentation-first-development`, `sdlc/procedure/feature-spec-authoring`); global doctrine = directive text, reflect/review, NEVER use case.
## Review and cross-project
- NEVER self-review governed docs; doc-only commit changing what snippet establishes/directs -> independent `sdlc/procedure/lifecycle/work/review-commits` on worktree head before integration.
- MUST directive/process-layer change (`sdlc/policy/process-change-authority`) carry intent in commit body per `general/policy/commits`, not reviewer brief; reviewer checks against producing conversation.
- MUST author classification (directive vs other established facts) select reviewer outside brief (`general/procedure/orchestration`); reviewer judges diff cost and sizes review, never takes classification from assignment (`sdlc/procedure/lifecycle/work/review-commits`); every check intelligence, never prose scanning.
- mechanical curation preserving semantics and not expanding ambient set = no independent review: demote `index.yaml` `expanded` to `listed`, remove index entry or `activation_trigger`, reorder, relocate, remove dead/obsolete snippets, wire Required reads outside every `expanded` or `agents` closure, typos/formatting/link repairs; `instrukt docs validate` checks references/schema/closure overlap (`general/policy/commits`).
- MUST independently review additions/promotions into ambient `expanded`, `listed`, `agents`, procedure `activation_trigger`, transitive Required reads closure of `expanded` or `agents` except demotion expanded to listed (`sdlc/policy/definition-of-done-lanes`).
- company home knowledge = ordinary project snippets/index rendered into committed `AGENTS.md` and published skills; governed by `general/policy/snippet-value-contract`, `general/policy/agent-facing-text` and `general/principle/agent-boundaries` (business facts, operating policies and documented company-side routes only; no role/surface/platform boundary crossing); MUST separate branch or worktree, serving checkout on reviewed default branch, independent review before default branch (`general/policy/commits`).
- standalone descriptive prose outside snippet system and company knowledge (README) = not governed; directive text governed everywhere.
- MUST cross-project design-context author handing mechanical write to owning-project session pass authored content verbatim | write directly in owning repo one-off worktree; receiver applies verbatim, NEVER rewrite/summarize/improve, runs owning project validation/commit/review routing | reports blocker leaving content unchanged.
- scope = all agents/sessions/documentation changes/domains; plan review hard gate, build and worktree-head review backstop (`sdlc/policy/definition-of-done-lanes`); independent doc-hygiene head review catches self-reviewed/stale snippets.
- exception = trivial implementation-internal changes without contract change touch no docs.
