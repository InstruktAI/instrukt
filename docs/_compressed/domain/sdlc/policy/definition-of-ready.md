---
source_sha256: ada7923f40967af57fd1f54bbb389b2b929a509bfe5a19920e0fd7090c27eb1e
model: gemini-4-neon
---
- MUST satisfy ALL gates below before a todo enters build (applies to all todos before entering the build phase): Ready ONLY when all gates are satisfied -> proceed to build; any failed gate blocks the item until clarified, split, or deferred; emergency hotfix MAY bypass with explicit risk acceptance and follow-up.
### 1. Intent & success
- MUST state authorized horizon, enrich target where domain intelligence warrants; NEVER convert advice into human intent. Explain consequential inclusions/exclusions via inspectable premises or named assumptions. Success = observable outcomes, not mechanism or concrete proof.
- MUST for `kind: feature` (and any todo carrying a PRD) pass independent PRD review before human approval (`prd_approved`) is recorded against the PRD; for no-PRD work (`change`/`bug`), continuing engineering owner's design/scope (or optional `implementation-plan` Intent & scope when drafted) stays anchored to `input` (and `diagnosis` for bugs) and is checked at independent build review (or optional plan review).
### 2. Scope, increments & engineering feedback
- MUST separate indivisible product cutover from engineering feedback increments: before build entry on substantial work, identify riskiest seam/external boundary and thin compiling increment that will prove it first; execute that thin increment immediately after crossing build entry (`--build-started`) and challenge interfaces before broad expansion.
- MUST justify cross-cutting changes against nearest existing end-to-end operation; name one bounded-context owner per behavior/invariant/state transition/validation rule/vocabulary decision, partitioning crossings into owner-local changes via explicit contracts (never shared ownership).
- MUST keep multiple phases inside one todo (using compiling increments and early seam proof in `<slug>/work`) when they share an indivisible product cutover; PREFER keeping one cohesive behavior in one todo; MAY split into dependent todos when independent increments can land cleanly behind an inactive setting or deliver standalone value, OR when separating a foundational seam (runtime adapter capability, shared schema migration, reusable domain extension) prevents a speculative monolith and lets the seam verify independently on `main` before dependent work builds on it.
- MUST open actual source files and working sibling capabilities before deciding increment vs split; judge architectural risk, new durable state and blast radius, NEVER file/task counts or input description alone.
- MUST treat detailed inputs naming files/mechanisms as hypotheses, NEVER mechanical scripts -- verify every seam against current code and external contracts first.
- PREFER internal compiling increments over inter-todo splits when internal increments provide the same early proof with less coordination overhead.
### 3. Delivery quality
- MUST apply testing contract unless project opts out (`sdlc/policy/testing`); address edge cases and error paths or explicitly defer them with a meaningful trigger; honor Definition of Done.
### 4. Approach known
- MUST apply `sdlc/policy/preparation-artifact-quality` design focuses to approach and independent challenge; ground material choices in sources (a named helper or interface alone is not evidence the complete approach was assessed); assess current patterns and credible intended state against approved target.
- PREFER fitting reuse; ground adaptation, replacement, retirement or deliberate divergence; MUST assign remaining unknowns a concrete next contribution and owner within authorized scope (their existence never authorizes a research or verification capability, `sdlc/policy/todo-creation-discipline`).
- MUST resolve plan-changing architecture decisions; name bounded-context owner/layer and published cross-context contracts (command/query/event/type).
### 5. Research complete
- MUST when introducing/modifying third-party tools, libraries or integrations research them from authoritative sources and document sources in findings; no third-party deps -> satisfied.
### 6. Security awareness
- MUST on API endpoints, auth/authorization boundaries, data handling, user input paths, credential management or delivery-protection changes have continuing owner's design (or optional implementation plan) identify security implications and concrete mitigations; no security surface -> satisfied.
### 7. Performance sensitivity
- MUST for hot paths, large dataset operations, latency-critical flows or resource-intensive operations have continuing owner's design (or optional implementation plan) note performance constraints and address them proportionately; insensitive -> satisfied.
### 8. Dependencies & preconditions
- MUST list prerequisites, block if needed; verify configs, access, environments and reachable/stubbed externals.
### 9. Integration safety
- MUST permit incremental merge with stable main, explicit entry/exit points, rollback/containment for risky changes.
### 10. Tooling impact
- MUST on tooling/scaffolding changes update relevant scaffolding procedure and verify once; unchanged -> satisfied.
### Remediation & enforcement
- MUST return unresolved human horizon/product judgment to intent shaping; replace unsupported scope with situation-specific reason, inspectable premise or named assumption; omitted valuable outcome -> rerun open shaping questions, revise slice; oversized execution -> stage compiling increments with early seam proof and durable resumption notes in `<slug>/work` first, split into dependent todos when independently shippable/valuable OR separating a foundational seam lets it verify on `main` first; unknown approach -> gather authoritative solution evidence before planning; unresolved/shared ownership -> resolve boundary/contracts before planning implementation, never default to placement/hosting/caller proximity; missing observable outcome -> clarify intent before planning implementation; address security/performance/tooling gaps only when triggered, never adding work merely to satisfy a catalogue.
- MUST for substantial work have continuing engineering owner (or optional planner) ground discovery, identify nearest existing end-to-end operation and establish first falsifying seam check before broad implementation; human approval gates (`prd`, `task`, `irreversible` sign-off) remain enforced before crossing their boundary.
