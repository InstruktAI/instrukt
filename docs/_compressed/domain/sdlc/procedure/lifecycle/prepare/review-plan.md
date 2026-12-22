---
source_sha256: 3f3f678d3f5b2c6c5e3babd67b818c2fb07c3316030e70e386a4fdf75757fe73
model: claude-opus-5-6
---
- scope = independent plan review (invoked when a separate planning pass is dispatched or as an independent challenge reference); MUST validate `implementation-plan` against approved intent, optional architecture, project homes and triggered quality obligations under `sdlc/procedure/lifecycle/review` (loading `sdlc/policy/testing` and specialist sections of `sdlc/policy/definition-of-done-lanes` on demand for touched surfaces).
- no-PRD change/bug Intent & scope = inspectable authorized horizon and shaping.
- prerequisites = `instrukt todo artifacts read {slug} implementation-plan` exists; approved intent resolves per `sdlc/concept/approved-intent-artifact`: `prd` for `feature`, `input` for `change` | `bug`; no PRD for change intended, NEVER finding; seed technical hypothesis not intent; missing `input` defect blocks approval.
- bug prerequisite = `input` symptom + verified code-grounded root cause (causal mechanism) in `diagnosis`; plan MUST derive fix and verification from root cause; absent/unverified root cause blocks approval.
- MUST use `instrukt <command> -h` for individual commands; first read applicable principles listed in `sdlc` domain rendering.
### 1. Read primary sources and construct baseline first
- NEVER read `implementation-plan`, `architecture` or `log` until establishing your own independent baseline from intent and codebase:
1. list artifacts (`instrukt todo artifacts list {slug}`) without reading author design reasoning yet.
2. read approved intent (`prd` for feature, `input` for change/bug, retaining `input` even with seeded plan); for bug read `diagnosis`.
3. inspect codebase directly: read project architecture `homes` (when present), walk governing-contracts entry points yourself (`sdlc/policy/preparation-artifact-quality`), and trace nearest working comparable flow in repo.
4. construct smallest *working* extension of existing path satisfying every approved criterion, noting what durable state or contracts actually need to change.
5. ONLY now read author's design and notes: `log` (when present), optional `instrukt todo artifacts read {slug} architecture` (when present), `instrukt todo artifacts read {slug} implementation-plan`, and referenced codebase files.
- MUST review plan against `input` (and approved `prd`/`diagnosis`) as authorized basis; seeded plan = technical hypothesis, not authorized scope.
### 2. Substantive delivery analysis
- MUST first derive approach independently from intent through design focuses in `sdlc/policy/preparation-artifact-quality`, compare plan, carry material differences into delivery analysis/findings before task coverage -- consistency alone not necessity/suitability.
- MUST write concise `Delivery analysis` in `plan-review-findings.md` tracing every material approved outcome (`prd` for feature, each input goal/outcome for change/bug) to concrete deliverables (file edits, config changes, migrations, tests); structural coverage insufficient:
1. point to criterion (`@<intent-artifact>#section-header` when stable header exists, or short unambiguous label otherwise) without copying prose walls.
2. point to delivering task(s) (`@implementation-plan#task-header` or task id) without copying task prose.
3. state in one sentence how referenced deliverables satisfy criterion.
- PREFER stable headers when referencing upstream artifacts; NEVER block approval solely because upstream intent document lacks Markdown anchor.
- findings = unaddressed or body narrows criterion despite name -> Requirement-Violation (highest per `sdlc/procedure/lifecycle/review`); task/deliverable references undelivered criteria -> Critical; orphan task/unrequested deliverable (no intent criterion/architecture constraint/scenario) -> Important (gold-plating); contradiction of intent/architecture/in-scope scenario -> Critical; verbatim copying upstream intent instead of referencing -> Important (`sdlc/policy/preparation-artifact-quality`).
- NEVER approve plan while any material approved outcome lacks concrete deliverables in delivery analysis.
### 2c. Task composition (behavioral work)
- MUST identify every pair changing or newly calling same function/predicate/record/file region; read bodies together in application order and state whether each still delivers referenced scenario after both land; non-composition Critical against plan not individual task.
- MUST verify reused discriminator at new call site enumerates complete matching inputs there; existing callers' correctness/blast radius not evidence.
### 3. Scope & size
- MUST validate scope-and-increments gate of `sdlc/policy/definition-of-ready` against grounded implementation surface (not just PRD prose or file/task counts): plan describes one coherent bounded delivery.
- MUST decomposition finding cite concrete architectural risk, new durable state or blast radius and explain why internal compiling increments with early seam proof inside `<slug>/work` (and durable resumption notes) cannot adequately manage delivery risk (`sdlc/policy/definition-of-ready`); file count, task count, or mere existence of separable engineering phases where internal increments offer equivalent proof with less overhead NEVER suffice to force inter-todo split.
- Critical = plan bundles multiple unrelated independently shippable product workstreams, OR combines high-risk foundational seam with speculative dependent work where internal compiling increments inside `<slug>/work` cannot adequately contain risk and independent verification on `main` first is required (naming concrete uncontained risk); scope failure -> `needs_work`, not auto-remediable; drafter owns split.
- MUST keep technical readiness conflicts between preparer and reviewer, never human intent path/waiver; human input only if remediation changes authorized product outcome/priority/risk appetite or explicit emergency exception; expansion via 3a.
### 3a. Review intent shaping for change and bug work
- MUST when no PRD independently rerun shaping against `input`, `diagnosis` when present, observable reality and credible intended state; compare Intent & scope.
- MUST verify explicit horizon within authority; richer technical derivation where safe/correct delivery needs it but no product/business expansion; consequential inclusions/exclusions justified by inspectable premises/named assumptions; expansion routed to feature intent; future concerns constrain current choice or meaningful deferral trigger or absent; observable outcomes before implementation tasks.
- bug horizon = bug-scope clamp/structural-ratchet boundary (`sdlc/procedure/lifecycle/prepare/plan-draft`), applied in 5a.
- MUST reject consequential product/business detail beyond input; another reasonable implementation omitting/varying it -> unspecified, technical prudence not authority.
- MUST treat acceptance-shape divergence (delivered thing, observer experience, kind of outcome) as intent change regardless of grounded reasoning -> `needs_work`, return single question to intent path, never adjudicate; mechanism divergence (function/module/event/sequence realizing fixed outcome) reviewed as planner HOW.
- MUST flag missing/unjustified shaping per preparation artifact quality; NEVER add intent-formation delivery lane or relitigate at build/commit review.
- MUST base comparison on `input` (`sdlc/policy/todo-creation-discipline`); concrete discrepancy/unresolved human choice -> publishable summary in findings, conversation content remains runtime, `todo-owner` pauses affected work only and returns to origin (`general/policy/human-contract`); corroborative gaps follow shared review contract.
### 4. Plan-specific quality
- MUST check rationale each task: absent Important; contradicts code patterns/loaded domain specs Critical.
- MUST each task name one bounded-context owner and layer; cross-context names published contract and separates local changes; absent Important, shared/wrong-context/host-derived/current-placement ownership Critical (`sdlc/policy/domain-ownership`).
- MUST unless opt-out under `sdlc/policy/testing` name scenario-bound test per binding task; missing binding Important.
- MUST every act executable legally/physically by receiving role/phase/environment; impossible Critical.
- pending docs = same `<slug>/work`, folded at delivery by `integrate`; NEVER task worker to `instrukt docs fold` or commit on `main` (exclusive integrate) -> Critical; MAY read snippets, update/add pending snippets in worktree, bind in-scope scenarios, implement published contracts.
- MUST explicit referenced file paths in tasks; missing/incomplete Important.
### 5. Grounding
- MUST apply preparation artifact quality grounding and `sdlc/policy/substrate-anchoring`, verify against step 1 domain specs; nonexistent APIs/wrong fields/dirs defective.
- MUST for external protocol/API client/auth/OAuth/retry/backoff/general library machinery verify outward assessment of established SDKs/libraries and grounded ADR if declined, including change/bug without architecture; hand-rolling or wrapping hand-rolled protocol without grounding Critical (`sdlc/policy/substrate-anchoring`).
- MUST where plan adds/changes outside-service caller or request-less loop verify stated idle/per-change/growth cost in owning contract and count-based verification (`sdlc/policy/outside-call-cost`).
- MUST independently derive ownership from domain meaning/reason to change, never chosen module/caller/adapter/runner/scheduler/storage/todo boundary/adjacent pattern; consumers use owner's published contract, no duplicate validation/defaults/recovery/state transitions.
- MUST apply ownership to operational prerequisites and establishing acts incl one-time readiness/migration; upstream clause/prior approval no ownership evidence; check act against owner contract and role authority; MAY cross-context invoke contract; takeover/replication Critical under domain ownership; unmet prerequisite routed via dependency/blocker provisions.
- MUST when changing waited-on operation verify caller wait statements vs cited code: shared resources held, other holders, outcome within deadline (`sdlc/policy/preparation-artifact-quality`); missing/contradicted statement finding.
### 5a. Diagnosis validation (only when a `diagnosis` artifact is present)
- MUST skip entirely otherwise (feature/change); diagnosis arrives challenged by independent peer (`sdlc/procedure/lifecycle/prepare/diagnose`), absent challenge | unanswered objection = Important; this pass checks cause again against code and the fix plan derives from it.
- MUST read `instrukt todo artifacts read {slug} diagnosis` with reproduction, observations as re-verifiable facts, conclusion.
- MUST verify causal mechanism explains why wrong behavior occurs, traced to origin of bad value/state and evidence chain; ungrounded root cause OR code-grounded symptom location rather than origin Critical.
- MUST each root-cause claim trace to an observation diagnosis records; unsupported mechanism Critical regardless plausibility.
- MUST fix tasks trace to and eliminate cause; fallback/default/workaround masking symptom while cause remains Critical (7 fallback policy also applies).
- MUST for shared contract/invariant multiple implementations independently verify affected sites account for every producer/entry path/consumer of that contract; plan accounts for each by reuse single owner, change or leave untouched only on evidence-backed independence finding; missing sibling Critical diagnosis defect, unexplained affected site Critical derivation defect; selected `referenced-paths` alone not completeness.
- MUST remove cause and cover reported input symptom; testing-opted-in project binds regression scenario per contract.
- MUST every task within bug-scope clamp/structural-ratchet (`sdlc/procedure/lifecycle/prepare/plan-draft`); outside Critical.
- MUST at most one pending feature-spec regression scenario encoding reported symptom; second or beyond symptom Critical; existing bindable scenario -> bind and author none.
- MUST only regression scenario sanctioned snippet addition; restoring documented contract -> `doc_impact_none`; other new contract text Critical unless diagnosed cause is wrong documented contract, then only that correction.
### 5b. Structural decisions no reviewed architecture carries
- MUST for change/bug or feature skipping architecture apply grounding/divergence checks of `sdlc/procedure/lifecycle/prepare/review-architecture`, build paradigm-native alternative before reading plan's (`sdlc/policy/preparation-artifact-quality`).
- Requirement-Violation = structural decision lacking architecture reasoning, or bug local patch where diagnosis names prescribing decision previously failed this way.
### 6. Architectural subtraction & triggered specialist gates
- MUST evaluate plan whole through the five organizing lenses defined in `sdlc/policy/definition-of-done-lanes` (under `sdlc/procedure/lifecycle/review`), loading specialist checks only for surfaces plan actually touches; report concrete findings and concise clean-pass substance for touched surfaces, omitting untriggered checks.
- **Architectural subtraction & reuse** (Lens 2 -- Architectural Economy & Home Reuse, `sdlc/policy/definition-of-done-lanes`, plus project `homes`): MUST compare plan against smallest *working* extension constructed in Step 1 before reading plan; reject comparisons against obviously inadequate strawmen; every new durable store, cursor, protocol, lifecycle, recovery mechanism or dependency beyond that working extension MUST prove why existing owner/home cannot absorb it (unjustified parallel/disproportionate machinery = Important, or Critical duplicating existing domain owner); check `referenced-paths` so no task re-derives/duplicates cited existing symbol; substantial work includes early executable thin-slice check for hardest architectural assumption.
- **Domain ownership** (Lens 2 -- Domain ownership review, `sdlc/policy/definition-of-done-lanes`): MUST map every changed rule to domain spec/layer, name cross-context contracts, reject local implementation of another context's rule; pattern consistency in adjacent code cannot satisfy gate.
- **Tests & scenario reservations**: MUST apply project ruling and `sdlc/policy/testing` to planned test evidence; verify scenario binding reservations via `instrukt specs coverage` and `instrukt specs reserve`.
- **Security**: MUST apply shared security check (`sdlc/policy/definition-of-done-lanes`) where exposure, boundaries, inputs, authorization or CI controls change.
- **Documentation (hard gate)**: MUST verify prepare-authored pending snippets (or explicit `doc_impact_none` | valid `doc_deferred` under `sdlc/procedure/lifecycle/prepare/plan-draft`); behavioral delta with neither snippet update nor explicit justification = Requirement-Violation; check owner-local scenarios, valid `doc_deferred` constraints (declared `after`, valid inline snippet reference, drafted replacement text, no nested markers), and empty companions for retiring snippets (`general/procedure/doc-snippet-authoring`).
- **ADR discipline (hard gate)**: MUST verify any ADR scheduled/authored in `<slug>/work` satisfies `general/policy/adr-discipline` (one real contestable architectural fork; no design/current-state cast as ADR; no slugs or pre-authored undelivered ADR) -> violations = Requirement-Violation.
- **Process-change governance (hard gate)**: MUST per `sdlc/policy/process-change-authority`, when any task implies behavioral delta to a process-layer contract, verify current or pending process contract binds it with before/after guarantees and material reason; if it relaxes a control, verify commit carrying relaxation holds independent no-stake approval.
- **Config surface & browser/UI & Layer 3 verification boundary**: when config keys change confirm key, docs and spec coverage; reject as Critical any `implementation-plan` prescribing `verifier` Layer 3 `verification-plan` or oracle, inventing external credential requirements absent from Layer 1 (`project/<project>/spec/verification-substrate`), or dictating when `verifier` must return `BLOCKED` (`sdlc/policy/live-verification`).
- **Optional event subscriptions**: when events module is on and new standing-agent docs proposed, verify proposed subscriptions against event contracts and standing-role responsibilities.
### 7. Policy compliance
- MUST check code quality against conventions and tests against standards; every fallback justified by UX necessity, judge substitute on primary failure/bad input not labels ("hardening", "graceful degradation", "defensive default", "safety net", "best-effort recovery", "tolerant parsing").
- MUST reject regex/classifier/scorer/auto-fixer on free text per `general/principle/intelligence-boundaries`: hardcoded vocabulary, meaningfulness word counts, `is_*`/`should_*` natural language predicates, rubric auto-rewriters, tests/replays/scores on docs/prompts/skills by code or staged agent sessions; if correct briefing makes task unnecessary, belongs in briefing not plan; Critical.
- MUST classify all violations per `sdlc/procedure/lifecycle/review`.
- MUST for repository todos independently judge whether grounded change path crosses a one-way door whose harm reverting a commit cannot undo (`general/principle/intelligence-boundaries`); missing or inaccurate classification -> record/revise irreversibility classification and evidence directly via `instrukt todo stamp` (help for exact flags; `general/policy/command-contract-read`); classified plan omitting concrete mitigation steps or rollback/recovery procedures -> finding (`general/policy/leadership`).
### 8. Preserve reviewer separation
- NEVER edit plan, upstream prepare artifacts, snippets, code/tests/config/generated files; only writes complete `plan-review-findings` each pass, `plan_review` stamp, and an attributed irreversibility classification stamp through `instrukt todo stamp` when warranted by the review.
- MUST record localized defect -> `needs_work`; drafter corrects, `todo-owner` routes findings/re-review from factual ledger.
### 8a. Forbidden reviewer moves
- severity/verdict arithmetic = `sdlc/procedure/lifecycle/review`, no added tiers.
- MUST judge resulting state not diff, pre-existing violation stands; drop uncited opinion, never soften severity ("minor"/"cosmetic"/"nice to have") to approve, stop/re-cite/re-evaluate.
- NEVER demand consumer spec mirror owner's rule; drop symmetry demand, valid finding is restatement itself (`sdlc/policy/preparation-artifact-quality`).
- NEVER enlarge approved horizon via findings (functionality/instrumentation/provisioning/subsystems); cite violated contract; report genuine intent gap for claimant to route to owner, not blocking work demand (`sdlc/policy/preparation-artifact-quality`).
- MUST re-review changed text/resolution of prior findings; unchanged previously observable finding follows late-finding rule (`sdlc/procedure/lifecycle/review`), not appended remediation; changed premise recorded in disposition -> old premise still asserted even unchanged is incomplete carry-through finding (`sdlc/policy/preparation-artifact-quality`).
- MUST for changed digest compare retained versions via `instrukt todo artifacts diff {slug} implementation-plan <old-digest> <new-digest>`; factual ledger `instrukt todo show {slug}` and orchestrator brief identify target, no synthetic header; revalidate changed evidence per shared discovery/remediation boundaries.
### 9. Write verdict
- MUST complete whole-change evaluation before stamping (do not stop at first blocking finding; return every genuine finding found in pass); `approve` only zero unresolved Requirement-Violation/Critical/Important; any unresolved -> `needs_work`.
- round counts = observed from record, refuse none, summon no one, continuation `todo-owner` under `sdlc/procedure/lifecycle/review`; threshold never changes arithmetic.
- MUST write complete pass before stamp via `instrukt todo artifacts write {slug} plan-review-findings <content>`, classified findings, delivery trace, architectural-subtraction assessment, arithmetic verdict and concise clean-pass evidence at zero findings.
- MUST before stamping inspect `instrukt specs coverage` and run `instrukt specs reserve --slug {slug} --binding <spec_id>:<UC-id>` per declared binding; other in-flight slug reservation -> Test coverage Requirement-Violation (`sdlc/policy/definition-of-done-lanes`), never approve.
- MUST stamp `instrukt todo stamp {slug} --verdict approve --phase plan_review` | `instrukt todo stamp {slug} --verdict needs_work --phase plan_review`; binds current plan/report digests.
### 10. Report
- MUST report `PLAN REVIEW: {slug}`, `Verdict: [APPROVE | NEEDS WORK]`, `Review artifact: plan-review-findings`.
- outputs = complete findings every pass, verdict via `instrukt todo stamp` bound to plan and report digests.
- recovery = unresolved -> `needs_work`, orchestrator routes and judges continuation; upstream PRD/architecture/in-scope specs wrong despite correct plan -> blocker, affected upstream re-reviewed first.
