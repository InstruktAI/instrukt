---
source_sha256: 6f5c2e354d494c2533e758751066484c31fdb0d9aef81ab79bf23ecc9a2b9a61
model: gpt-6.2-astra
---
- MUST load required reads; know bounded contexts from `docs/project/spec/domain/*` or record absence. Require blueprint facts (`instrukt blueprint affected`, co-change history); report unknown coverage, never infer independence from missing/unsupported edges.
- scope = one deepened module, bounded by scope and cost caps.
### 1. Scope before scanning
- MUST take human-named module, subsystem or pain point directly; otherwise inspect good stretch of `git log --oneline` for repeated changes. Widen only for scattered changes without hot spot; no hot spot in scoped area and no direction -> report and stop, never scan whole codebase. Read domain specs and relevant ADRs first.
### 2. Settle ownership first
- MUST name owning context and existing module whose contract candidate deepens/extends per `substrate-anchoring` before judging depth; unanchored -> drop and record why. Never merge across contexts, move invariant owner or reimplement existing capability; boundary-dependent justification belongs to domain ownership.
### 3. Explore by friction
- MUST dispatch one sub-agent for organic scoped walk; note observed friction: concept scattered over modules, interface near implementation complexity, extracted testable functions whose calling bugs lack locality, leaking seams, interface obstructing tests.
- MUST deletion-test shallow suspects: deletion concentrates complexity in one place vs merely moves it; concentration signals opportunity.
- in-process = pure computation/in-memory, no I/O -> test interface directly, no effect boundary.
- local-substitutable = real local stand-in exercises existing internal effect seam.
- remote but owned = own network service -> effect boundary is seam; inject transport adapter.
- true external = third-party uncontrolled service -> inject independently conformant adapter at effect boundary, never recorder.
- MUST classify dependencies to constrain design; ownership, invariants, reason to change and expected leverage decide deepening. Effect boundary justifies inversion; controlled collaborator exercises existing seam, test double alone never justifies one.
### 4. Rank and select from evidence
- MUST rank by deletion test, dependency category, blueprint blast radius with confidence limits, churn, co-change and number of callers orchestrating steps. Agent selects one and records reason. Changed human experience, widened requested scope or safety-gated action -> surface under `general/policy/human-contract` and `general/policy/leadership` before proceeding.
- MUST produce durable ranked report for agents/peers; surface only on explicit request or crossing closed human lane; render per `general/procedure/visualizing-for-humans`. Per candidate: files, one sentence each problem/solution, leverage/locality/test gains, before/after diagram, dependency category, owning context, anchor, selection and reason. Flag ADR conflict only for friction warranting reopening.
- MUST use domain specs' domain language and exact `module-depth` vocabulary: module, interface, implementation, depth, seam, adapter, leverage, locality. Report orients; never hand human technical menu.
### 5. Stress-test selection
- MUST dispatch independent peer to falsify ownership, anchor, dependency category, contents behind seam, surviving tests and overlooked cheaper candidate. Findings follow `sdlc/procedure/lifecycle/review`; objection is claim, never order. Agents establish facts.
### 6. Design it twice
- MUST frame constraints, dependency category and rough illustrative sketch; dispatch two parallel designers with different constraints drawn from minimum interface, maximum flexibility, trivial common caller, ports/adapters for cross-seam dependency. Third only for unresolved material fork within cost ceiling.
- MUST each return interface, invariants, ordering, error modes, usage example, hidden implementation, dependency strategy and high/thin leverage. Compare depth, locality, seam placement -> choose one or hybrid, record reason; independent peer checks constraints. Put design in report; human decides only within their lane.
### 7. Record side effects
- MUST update owning domain spec's ubiquitous language as soon as new/sharpened term resolved. Record rejection; human rejection for load-bearing reason earns ADR only under `general/policy/adr-discipline`, ephemeral/self-evident reasons earn none.
- MUST send chosen design through normal lifecycle front door as bounded todo with anchor and dependency category; never implement here.
