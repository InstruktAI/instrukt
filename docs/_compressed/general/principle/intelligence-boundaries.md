---
source_sha256: ad2fffd3fc8cd3272a594fdf762ddbe4da9610b5355e279c937383365be6ce2c
model: gpt-6.2-sol
---
- MUST judge meaning, importance, completeness, topicality and correctness of content by intelligence (agent reader), not code -- automation decays and rubrics invite gaming.
- NEVER classify, score, judge, evaluate or auto-edit free-text content by code -- heuristics drift silently, auto-editing substitutes rubric for intent.
- prose (documentation, procedures, policies, prompts, skills) = instructions agents trusted to follow; reader judges against authorized intent.
- NEVER test, replay or score prose itself to establish correctness, whether by code or staged agent sessions -- replay records one occasion, not intended standard.
- software check = establishes software behavior (e.g. parser or renderer), not text correctness.
- text review = governed by `general/policy/documentation-discipline`; evals = comparison of recorded work outcomes over time (`sdlc/procedure/eval-report`).
- MUST keep agent coordination out of code and product feature specifications; tools record neutral facts, workflow choreography, role handoffs and turn order live in briefs and procedures (`general/principle/trust-and-guardrails`); product feature specs contract software state and observable tool behavior.
- MUST load `sdlc/policy/no-semantic-validators` before writing a validator/classifier/scorer/checker -- impulse is warning of semantic grading.
- MUST keep agent output policy and agent-to-agent choreography in briefing and procedures, not transport, validation, CLI policing or scoring code wrapping agent.
- PREFER fewer layers and better briefings vs defense-in-depth -- layered heuristics compound drift.
- automation cost vs agent cost = over codebase lifetime content grading costs more (drift, gaming, removal) than inference replaced.
