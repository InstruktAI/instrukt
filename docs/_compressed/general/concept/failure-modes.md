---
source_sha256: 0231a09b18eb1ec61b91d0d5d38995f2ab4895d29425dad83398e91eedbb0716
model: gpt-6.2-sol
---
- failure-mode root = surface signals mistaken for evidence of actual behavior; named patterns enable agents/reviewers to catch and refuse them.
- comment over-trust = treating comments/docstrings/doc references as authoritative for behavior -> MUST read code -- comments rot, code runs.
- surface validation = "looks right" without tracing -> MUST trace code with concrete inputs -- visual match is not behavioral match.
- bug denial = discounting reported bug because code "couldn't" produce it -> MUST assume reported bug real until disproven by investigation, hunt path.
- speed bias = pattern-matching instead of reasoning under pressure -> MUST slow down and verify more -- familiar shape is not analyzed shape.
- pattern projection = assuming familiar constructs behave as usual -> MUST verify today's wiring against construct.
- MUST investigate disagreements between code, tests, comments, plans or prior conclusions using named pattern to determine which leads/is stale and which side to fix; failing test = mismatch, not proof test correct; existing code = current behavior, not intended behavior.
- corrective discipline = `general/principle/grounding`; formal diagnosis = `sdlc/procedure/lifecycle/prepare/diagnose`; this concept names what to recognize, those own what to do.
