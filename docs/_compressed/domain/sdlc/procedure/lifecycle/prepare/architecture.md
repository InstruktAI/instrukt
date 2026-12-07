---
source_sha256: f7b143f9fe4c60c43265ba3096beb947bb07a384a8a6b765214b89b727f7764c
model: gemini-4-neon
---
- MUST ground approved PRD in code, identify touched contexts, cross-cutting concerns, existing services/event flows, necessary new components and decomposition; preserve better target over current implementation; wider prepare lifecycle remains yours.
- MUST author durable structural decisions directly in docs (per `documentation-first-development`), not separate architecture contract artifact.
- per-context changes = `docs/project/spec/domain/<context>.md` (aggregates, emitted events, invariants, ubiquitous language, internal model).
- cross-cutting changes = architecture design docs; MAY use `docs/project/design/architecture/<topic>.md` for genuinely single-document topic; composite -> `docs/project/design/architecture/<topic>/overview.md` plus named sibling facets and topic-owned companions when useful (contexts, communication, transport, context map, deployment).
- MUST index new design snippet/decision record in governing domain spec | context map if cross-cutting, through same pending carrier (`sdlc/spec/domain-spec`).
- MUST keep cross-cutting docs owning relationships only; every behavior, invariant, state transition, vocabulary decision, validation rule owned by one context's domain/feature spec; connectors (diagram, coordinating flow, runtime host, shared module) never gain ownership by connecting.
- MUST update both faces when applicable; cross-context event family -> producing context domain spec AND `project/<slug>/spec/domain/event-catalog`; MAY add context-map edge if consumer set changes.
- MUST limit `architecture` authoring to structural-decision-owning snippets (`sdlc/policy/preparation-artifact-quality`); reflection updates (policies, principles, procedures, consumer docs) belong to `sdlc/procedure/lifecycle/prepare/plan-draft`, reference only; feature-spec intent gap -> `sdlc/procedure/lifecycle/prepare/intake`, NEVER overwrite intake pending block.
- MUST use pending carriers per `general/procedure/doc-snippet-authoring`; shared visual -> `general/procedure/visualizing-for-humans`, editable source/optional render supplementary, snippets authoritative with normal pending semantics.
- MUST keep implementation tactics/library choices/internal sequencing ephemeral in `architecture` delivery-reasoning artifact, never rewrite approved PRD or restate snippet contract.
- provenance = documentation diff in `<slug>/work` (`sdlc/principle/documentation-first-development`); MAY cite own pending snippets; MUST name worktree-only ADR by repository path not `@` reference.
- Preconditions = `prd` exists, current digest approved `prd_review` and current `prd_approved`; active slug (not icebox/delivered); groundable codebase, re-ground stale substrate before substantive work.
- MUST read applicable sdlc principles in `sdlc` domain rendering first.
### 1. Load context
- MUST discover artifacts per `preparation-artifact-quality` (`instrukt todo artifacts list {slug}`), read `log` when present and other present history artifacts.
- MUST read approved `prd` fully; distinguish authorized horizon, premises, assumptions, exclusions, deferrals, observable outcomes by authority; distinguish observable current product behavior and approved pending credible intended state from internal module shapes.
- MUST read relevant PRD-referenced/implied paths: brownfield touched services/modules/scaffolds, greenfield adjacent/analogous platform reference patterns; governing contracts via `preparation-artifact-quality` (Governing contracts), project cross-cutting designs; relevant platform-quality-flavors when available (API/frontend/CLI scaffolding, event-bus patterns, language tooling); architectural defaults baseline.
### 1a. Ground state and external primitives before any mechanism
- MUST before mechanism per `general/principle/grounding` first determine whether each state earns durable persistence under `sdlc/policy/state-storage` (transient, diagnostic and inter-component IPC state stay ephemeral in memory, logs or live transport); for durable state name decider, change frequency, existing platform home and place it there; deliberate intent fact = configuration regardless of reader; classify/place introduced/relocated/changed durable state per `sdlc/policy/state-storage`.
- MUST inventory each external system's relevant primitives from current docs: state placement/change authority, write guarantees, event delivery, identity/permissions.
- MUST name nearest existing in-system path and external primitive for each design part, build only gap; use project's named concern home (delivery/retry/queue/schedule/storage), record under Governing paradigms; explicitly homeless concern -> return separately-owned platform gap, no local mechanism.
### 2. Reason through the architecture
- MUST start approved target then implementation reality; resolve collisions to preserve target; existing patterns/defaults starting point not veto; deliberate divergence tied to approved outcome and evidenced trade-off.
- MUST satisfy policy/default-driven support with minimal boundary (e.g. refusal with explicit door), not generalized protocols/extra state/coordination unless explicit approved criterion demands protected behavior.
- MUST distinguish current product contract, current implementation, credible intended state, relevant solution truth; record conflicts/assumptions; prior art informs mechanism not invents intent.
- MUST split sections: delivery reasoning in `architecture` for planner/reviewer; resulting contract in snippets; neither restates other.
- Governing contracts = `preparation-artifact-quality` walk, relevant contracts and honor/departure reasons.
- Governing paradigms = each concern's paradigm, named project home where present, each caller-visible operation's place and what callers wait for; structural decisions follow `preparation-artifact-quality` (Structural decisions carry architecture review).
- Target preservation = approved outcomes/constraints and implementation pressures.
- Current and intended state = existing state, credible approved pending changes, reinforcement/conflicts.
- Brownfield reconciliation = touched services/modules/events/surfaces/patterns, reuse/adapt/replace/retire and target-linked reasons.
- Affected services / domains = changed bounded contexts and nature of change.
- Responsibility ownership = each changed behavior/invariant/state transition/vocabulary decision's single context owner, layer, published contract for every consumer.
- Event flow changes = produced/consumed events, compatibility, existing taxonomy reuse where serves target.
- Surface changes = user/external surfaces named by outcome and applicable scaffold | justified alternative.
- State ownership and storage = introduced/modified state, single owner, explicit observation contracts, durable classification/placement per `sdlc/policy/state-storage`.
- Platform defaults assessed = fitted defaults/flavors reused; gaps/adaptations/divergences with evidenced trade-offs; missing flavor design constraint not hack permission/veto.
- Prior art & adopt-vs-build = external primitive inventory step 1a; own infrastructure/security boundary -> reference implementations, current vendor docs, >=1 comparable production architecture, decision and reason; bespoke infrastructure/custom security without evidence blocking finding (`general/principle/grounding`).
- Decomposition = non-trivial work split into architectural units supporting plan tasks.
- Open architectural questions = technical uncertainty resolved with evidence/independent challenge; only human-owned consequences to human (`general/policy/human-contract`); unresolved product intent to intake.
- MUST for repository todos re-evaluate whether technical design crosses a one-way door `git revert` cannot undo or resolves one feared earlier (`general/principle/intelligence-boundaries`), record/revise irreversibility classification and technical basis via `instrukt todo stamp` (help for exact flags; `general/policy/command-contract-read`); classified irreversible -> document concrete mitigation mechanisms, blast-radius containment and rollback/recovery design across affected surfaces/storage (`general/policy/leadership`).
### 3. Brownfield blast radius
- MUST derive dependents/event consumers/implicit cross-service dependencies under `sdlc/procedure/blast-radius-discovery` (tool applicability, freshness, fallback owner); distinguish confirmed vs inferred.
### 4. Write the architecture delivery-reasoning artifact
- MUST author affected structural snippets first through pending carrier naming slug; untouched if section inapplicable; then `instrukt todo artifacts write {slug} architecture <content>` for step 2 reasoning and ephemeral tactics.
- NEVER manual snippet table or recorded head SHA in artifact, design restatement, implementation, tests, convenient pattern rewriting target, silent one-off; authoritative documentation diff; scaffold/flavor reuse where fits, mismatch -> grounded adaptation | separately-owned platform gap | explicit alternative.
### 5. Complete and return to `todo-orchestrator`
- MUST after artifact and pending structural docs committed in `<slug>/work` stamp `instrukt todo stamp {slug} --role-complete` and end turn.
- `todo-orchestrator` = reads `instrukt todo show {slug} --json`, dispatches independent `architecture-reviewer`; reviewer alone stamps `architecture_review` verdict; `approve` -> planning/build; `needs_work` -> findings back here.
- MUST read `architecture-review-findings`, apply finding-validation/disposition/evidence-recording rules in `sdlc/procedure/lifecycle/fix-review-findings` to snippets/artifact; after remediation snippet edits rewrite artifact before `--role-complete` to recapture current owned-snippet provenance.
- status-quo absorption = defect even if technically coherent; MUST ground/check per `sdlc/policy/preparation-artifact-quality`; unresolved ownership blocks design; resolve domain meaning, never default caller/adapter/daemon/scheduler/shared utility/current file.
- ambiguous PRD -> resolve against approved intent/sources before deriving; unresolved product intent to intake; technical realization within established intent architecture's responsibility, ground and record material reason in artifact, contract in snippets.
- missing flavor -> design fork: determine required reusable platform capability | reasoned adjacent adaptation | established alternative; split independently valuable platform gap; escalate only surviving paths changing product intent/human-owned trade-off, never hack or veto.
