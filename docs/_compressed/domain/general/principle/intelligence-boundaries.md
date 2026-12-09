---
source_sha256: e1085dd7d6287549b79b62804a82f79ac488b257027bb31a644dd4aa03e2f27c
model: claude-fable-5-2
---
- MUST judge meaning, importance, completeness, topicality and correctness of content by intelligence (agent reader), not code -- automation decays and rubrics invite gaming.
- NEVER classify, score, judge, evaluate or auto-edit free-text content by code -- heuristics drift silently, auto-editing substitutes rubric for intent.
- prose (documentation, procedures, policies, prompts, skills) = instructions agents trusted to follow; reader judges against authorized intent.
- NEVER test, replay or score prose itself to establish correctness, whether by code or staged agent sessions -- replay records one occasion, not intended standard.
- software check = establishes software behavior (e.g. parser or renderer), not text correctness.
- text review = governed by `general/policy/documentation-discipline`; evals = comparison of recorded work outcomes over time.
- MUST keep agent coordination out of code and product feature specifications; tools record neutral facts, workflow choreography, role handoffs and turn order live in briefs and procedures (`general/principle/trust-and-guardrails`); product feature specs contract software state and observable tool behavior.
- impulse to build a validator/classifier/scorer/checker for X = warning sign, X almost always semantic.
- MUST keep agent output policy and agent-to-agent choreography in briefing and procedures, not transport, validation, CLI policing or scoring code wrapping agent.
- PREFER fewer layers and better briefings vs defense-in-depth -- layered heuristics compound drift.
- automation cost vs agent cost = over codebase lifetime content grading costs more (drift, gaming, removal) than inference replaced.
