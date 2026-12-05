---
source_sha256: 155758a7c2e73b6f9b86e4611a10cbf4d0b192303758924ebb5ad4c995893536
model: gpt-6.2-sol
---
- NEVER grade, classify, score or auto-edit agent free text in code: category vocabulary tables inferring undeclared categories, semantic regex, importance/meaningfulness word-count thresholds, predicates on meaning/acknowledgment/actionability/worth emitting or any semantic property, rubric-driven auto-fixes (section grading/insertion), sentiment/completeness/quality scores -- heuristics decay and agents write to rubric.
- MUST use intelligence for decisions on agent free text; policy of what agents produce belongs in contextual briefing, not transport/validation/scoring wrappers.
- MAY run mechanical deterministic checks (commit SHA existence, snippet ID resolution, enum match, path confinement), documented wire-schema parsing, enum ordinal comparison, ID lookup, whitespace normalization.
- scope = all code wrapping, validating, scoring or auto-editing agent free text, commonly transport handlers, artifact validators, completion checkers, post-processors.
- enforcement = review; required read in `sdlc/procedure/lifecycle/work/build.md`, `sdlc/procedure/lifecycle/work/review-build.md`, `sdlc/procedure/lifecycle/fix-review-findings.md`; `general/principle/intelligence-boundaries` carries trigger heuristic, policy carries catalog.
- exceptions = none.
