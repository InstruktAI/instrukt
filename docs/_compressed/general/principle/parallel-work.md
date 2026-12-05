---
source_sha256: f03a5c9fb34509469f49128ca1cda14f6b1ecb3413b34acf5a4bd40e874f3c02
model: gpt-6.2-sol
---
- MUST run tasks in parallel when splittable without shared state or ordering constraints; coordinate with clear briefs, explicit outputs and reconciliation -- reduce latency and improve coverage without duplication, conflicts or gaps.
- MUST identify independent sub-tasks early; dispatch to sub-agents or sub-tasks with precise brief, expected outputs and success criteria.
- PREFER parallelization when isolatable; avoid when tightly coupled.
- MUST reconcile results into one coherent outcome, resolve conflicts and call out gaps.
- MUST use available capabilities to route tasks to right worker or tool.
- MUST choose model and reasoning effort per delegated task from active dispatch surface's exposed options within brief constraints; match complexity, uncertainty, context needs, consequences of error, required quality, latency and cost.
- PREFER faster, lower-cost settings for bounded work whose correctness is straightforward to verify; increase capability or effort for uncertain diagnosis, interacting constraints or consequential judgments; worker role alone does not determine settings.
- MUST apply choice via supported, permitted dispatch arguments; inherit deliberately when known configuration fits; fixed or hidden settings = capability constraint, preserve required quality bar.
- MUST offload self-contained sub-tasks -- preserve main thread context and reduce cognitive load.
- PREFER background dispatch when possible -- primary remains available during work.
- MUST have dispatcher own noticing silence; background dispatch frees it only while something brings it back.
- MUST summarize delegated work on return -- avoid context bloat and clarify decision trail.
- MUST timebox and scope parallel work -- coverage vs resource cost.
- MUST allow workers freedom to execute within brief and output format -- autonomy vs alignment.
- MUST mitigate communication loss with precise briefs and concise result summaries.
- availability vs wake cost = every background check wake costs turn and model quota; awaited work's expected pace sets frequency.
