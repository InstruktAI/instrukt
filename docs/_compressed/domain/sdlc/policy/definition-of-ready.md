---
source_sha256: da91e1dc78103a401d3c912c27a370a4086d5c7e1d4d2fd80bdf1c270991f5b3
model: gpt-6.3-astra
---
- Ready = all gates satisfied for any todo before build; prepare and independent review produce evidence. Ready -> build; any failed gate -> block until clarified, split, deferred or otherwise remediated. Orchestrator NEVER dispatches build before prepare complete. Emergency hotfix MAY bypass with explicit risk acceptance and follow-up.
### 1. Intent & success
- MUST state authorized horizon, enrich target where situation-specific domain intelligence warrants; NEVER convert advice into human intent. Explain consequential inclusions/exclusions via inspectable premises or named assumptions. Success = observable outcomes, not mechanism or concrete proof.
- MUST independently review product intent before human approval; no PRD -> plan review applies same contract to plan's Intent & scope.
### 2. Scope & size
- MUST deliver one coherent bounded outcome, identify and justify cross-cutting changes. Multiple builder sessions only with durable plan task boundaries, completed-work evidence and unambiguous resumption without rediscovery.
- MUST name one bounded-context owner per behavior, invariant, state transition, validation rule and vocabulary decision; partition crossings into owner-local changes joined by explicit contracts, never shared ownership.
- MUST keep indivisible cutover/outcome phases as tasks in one todo. Before splitting open actual source files listed in input, assess change volume/complexity, never count files/tasks or decide from description alone (3-line edit across 15 files = one delivery).
- MUST keep one behavior including model and consumers together; split into dependent todos only if independently shippable AND independently valuable. Half-working intermediate -> keep together with durable execution boundaries.
- MUST weigh exact paths/lines/before-after code as completed discovery reducing split case; NEVER split if dependencies, state management, review and sequencing cost exceed session-size benefit.
### 3. Delivery quality
- MUST apply testing contract unless explicit project opt-out (`sdlc/policy/testing`); address edges/errors or defer with meaningful trigger; task respects Definition of Done.
### 4. Approach known
- MUST apply `sdlc/policy/preparation-artifact-quality` design focuses to approach and independent challenge; ground material choices in sources, naming helper/interface alone insufficient. Assess current patterns and credible intended state against approved target.
- PREFER fitting reuse; ground adaptation, replacement, retirement or deliberate divergence. MUST assign remaining unknowns concrete next contribution and owner within authorized scope, never infer research/verification capability (`sdlc/policy/todo-creation-discipline`).
- MUST resolve all plan-changing architecture decisions; each plan task names bounded-context owner and layer therein; each crossing names published command/query/event/type consumer uses.
### 5. Research complete
- MUST on introduced/modified third-party tools, libraries or integrations research and document authoritative sources in findings; no third-party dependencies -> satisfied.
### 6. Security awareness
- MUST on trust boundary/data flow/security control changes (API endpoints, authn/authz, data handling, user input paths, credentials) identify security implications in requirements and specific mitigation tasks in plan; no security surface -> satisfied.
### 7. Performance sensitivity
- MUST for throughput/latency/resource impacts (hot paths, large datasets, latency-critical or resource-intensive operations) record constraints in requirements and address in plan; insensitive -> satisfied.
### 8. Dependencies & preconditions
- MUST list prerequisite tasks, block if needed; know required configs/access/environments; external systems reachable or stubbed.
### 9. Integration safety
- MUST permit incremental merge with stable main, explicit entry/exit points, rollback or containment for risky changes.
### 10. Tooling impact
- MUST on tooling/scaffolding changes update relevant scaffolding procedure and verify once; unchanged -> satisfied.
### Remediation
- MUST return unresolved human horizon/product judgment to intent shaping; replace generic/unsupported scope with situation-specific reason, inspectable premise or named assumption; omitted valuable outcome -> rerun open shaping questions, revise slice.
- MUST for oversized execution establish task boundaries/resumption evidence first, apply split test; unknown approach -> authoritative solution evidence before planning; unresolved/shared ownership -> resolve boundary/contracts before implementation planning, never default to placement/hosting/caller proximity.
- MUST clarify missing observable outcome before implementation planning; address security/performance/tooling gaps only where triggered, never for catalogue compliance.
