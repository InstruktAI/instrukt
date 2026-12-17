---
source_sha256: 55588c83096702f7e123a6ea98c21093c718c84a719b7b751f00ede95f4e3c78
model: gemini-4-hydrogen
---
- MUST validate `implementation-plan` against approved PRD, optional architecture, in-scope feature-spec scenarios, policies, DoD gates and lanes -- builder no guessing, reviewer no surprises.
- no-PRD change/bug Intent & scope = inspectable authorized horizon and situation-specific shaping, preparation quality not DoD lane.
- prerequisites = `instrukt todo artifacts read {slug} implementation-plan` exists; approved intent resolves per `sdlc/concept/approved-intent-artifact`: `prd` for `feature`, `input` for `change`/ `bug`; no PRD for change intended, NEVER finding; seed technical hypothesis not intent; missing input defect blocks approval.
- bug prerequisite = `input` symptom + `diagnosis` verified code-grounded causal mechanism; MUST derive fix/verification from cause; absent diagnosis blocker.
- MUST use `instrukt <command> -h` for individual commands; first read applicable principles listed in `sdlc` domain rendering.
### 1. Read context
- MUST apply discovery per `sdlc/policy/preparation-artifact-quality` (`instrukt todo artifacts list {slug}`); read `log` when present and all relevant present artifacts.
- MUST read `instrukt todo artifacts read {slug} implementation-plan`, approved intent by kind (seeded plan retains input), `instrukt todo artifacts read {slug} architecture` and `instrukt todo artifacts read {slug} diagnosis` when present.
- MUST read `instrukt todo artifacts read {slug} input` for change/bug; artifact presence creates no fallback authority across kinds; review against authorized input, never seed scope.
- MUST read relevant referenced code and code review procedure; walk governing-contracts entry points independently before reading/comparing plan's Governing contracts section or references (`sdlc/policy/preparation-artifact-quality`).
### 2. Substantive delivery analysis
- MUST first derive approach independently from intent through design focuses in `sdlc/policy/preparation-artifact-quality`, compare plan, carry material differences into delivery analysis/findings before task coverage -- consistency alone not necessity/suitability.
- MUST write `Delivery analysis` in `plan-review-findings.md` per success criterion (PRD criterion for feature, each input goal/outcome for change/bug); structural coverage insufficient.
- 1. MUST reference criterion by `@<intent-artifact>#section-header`, never copy.
- 2. MUST reference delivering task body/bodies by `@implementation-plan#task-header`, never copy.
- 3. MUST state in one sentence how tasks deliver criterion, naming specific file edits/config changes/test additions/other prescribed concrete deliverables.
- MUST flag missing stable markdown header on criterion/task; upstream author adds header, never workaround quoting prose.
- findings = unaddressed or body narrows criterion despite task name -> Requirement-Violation (highest per `sdlc/procedure/lifecycle/review`); task references undelivered criteria -> Critical; orphan (no intent criterion/architecture constraint/scenario) -> Important (gold-plating); contradiction of intent/architecture/in-scope scenario -> Critical; copying instead of `@artifact#section-header` -> Important (`sdlc/policy/preparation-artifact-quality`).
- NEVER approve if any criterion lacks delivery entry naming concrete deliverables.
### 2c. Task composition (behavioral work)
- MUST identify every pair changing or newly calling same function/predicate/record/file region; read bodies together in application order and state whether each still delivers referenced scenario after both land; non-composition Critical against plan not individual task.
- MUST verify reused discriminator at new call site enumerates complete matching inputs there; existing callers' correctness/blast radius not evidence.
### 3. Scope & size
- MUST validate DOR Gate 2: one coherent bounded delivery; multiple builder sessions only with durable task boundaries, completed-work evidence and unambiguous resume point without rediscovery; apply Definition of Ready splitting heuristics to grounded implementation surface, not prose/counts.
- MUST cite grounded change volume/complexity estimate and why durable boundaries cannot prevent context loss for size finding; file/task counts alone never suffice.
- Critical = independently shippable workstreams or multiple separable phases without half-working codebase; scope failure -> `needs_work`, not auto-remediable; drafter owns split.
- MUST keep readiness conflicts preparer/reviewer, never human intent path/waiver; human input only if remediation changes authorized product outcome/priority/risk appetite or explicit emergency exception; expansion via 3a.
### 3a. Review intent shaping for change and bug work
- MUST when no PRD independently rerun shaping against `input`, `diagnosis` when present, observable reality and credible intended state; compare Intent & scope.
- MUST verify explicit horizon within authority; richer technical derivation where safe/correct delivery needs it but no product/business expansion; consequential inclusions/exclusions justified by inspectable premises/named assumptions; expansion routed to feature intent; future concerns constrain current choice or meaningful deferral trigger or absent; observable outcomes before implementation tasks.
- bug horizon = bug-scope clamp/structural-ratchet boundary (`sdlc/procedure/lifecycle/prepare/plan-draft`), applied in 5a.
- MUST reject consequential product/business detail beyond input; another reasonable implementation omitting/varying it -> unspecified, technical prudence not authority.
- MUST treat acceptance-shape divergence (delivered thing, observer experience, kind of outcome) as intent change regardless of grounded reasoning -> `needs_work`, return single question to intent path, never adjudicate; mechanism divergence (function/module/event/sequence realizing fixed outcome) reviewed as planner HOW.
- MUST flag missing/unjustified shaping per preparation artifact quality; NEVER add intent-formation delivery lane or relitigate at build/commit review.
- MUST base comparison on `input` (`sdlc/policy/todo-creation-discipline`); concrete discrepancy/unresolved human choice -> publishable summary in findings, conversation content remains runtime, `todo-orchestrator` pauses affected work only and returns to origin (`general/policy/human-contract`); corroborative gaps follow shared review contract.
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
- MUST skip entirely otherwise (feature/change); substitutes separate diagnosis review in same pass against code.
- MUST read `instrukt todo artifacts read {slug} diagnosis` with reproduction, avenues walked, observations as re-verifiable facts, conclusion.
- MUST verify causal mechanism explains why wrong behavior occurs, traced to origin of bad value/state and evidence chain; ungrounded root cause OR code-grounded symptom location rather than origin Critical.
- MUST each root-cause claim trace to diagnosis's own observation record; investigation/conclusion one act one author; unsupported mechanism Critical regardless plausibility.
- MUST fix tasks trace to and eliminate cause; fallback/default/workaround masking symptom while cause remains Critical (7 fallback policy also applies).
- MUST for shared contract/invariant multiple implementations independently verify census every producer/entry/consumer within stated system boundary; plan accounts for each by reuse single owner, change or leave untouched only on evidence-backed independence finding; missing sibling Critical diagnosis defect, unexplained entry Critical derivation defect; selected `referenced-paths` alone not completeness.
- MUST remove cause and cover reported input symptom; testing-opted-in project binds regression scenario per contract.
- MUST every task within bug-scope clamp/structural-ratchet (`sdlc/procedure/lifecycle/prepare/plan-draft`); outside Critical.
- MUST at most one pending feature-spec regression scenario encoding reported symptom; second or beyond symptom Critical; existing bindable scenario -> bind and author none.
- MUST only regression scenario sanctioned snippet addition; restoring documented contract -> `doc_impact_none`; other new contract text Critical unless diagnosed cause is wrong documented contract, then only that correction.
### 5b. Structural decisions no reviewed architecture carries
- MUST for change/bug or feature skipping architecture apply grounding/divergence checks of `sdlc/procedure/lifecycle/prepare/review-architecture`, build paradigm-native alternative before reading plan's (`sdlc/policy/preparation-artifact-quality`).
- Requirement-Violation = structural decision lacking architecture reasoning, or bug local patch where diagnosis names prescribing decision previously failed this way.
### 6. Review lane anticipation
- MUST write `Lane anticipation` in `plan-review-findings.md`, every catalog lane (`sdlc/policy/definition-of-done-lanes`) one line satisfied (how), triggered-but-unmet (finding), or `N/A` (reason); deliverable lanes name artifact and producing phase, task only when work produces it.
- MUST assess planned test evidence under project ruling and `sdlc/policy/testing`: scenario bindings, internal test eligibility and owner, reason for any task adding no test.
- MUST apply shared security lane (`sdlc/policy/definition-of-done-lanes`); locate applicable validation and authorization, tasks delivering changed protections and planned evidence for affected path.
- documentation hard gate = prepare-authored pending snippet/section or `doc_impact_none` | `doc_deferred` (`sdlc/procedure/lifecycle/prepare/plan-draft`); no work-phase doc task required; change has no PRD, behavioral delta without update or explicit `doc_impact_none: <reason>` -> blocking Requirement-Violation until reflected/justified.
- MUST owner-local check each pending feature-spec region per `sdlc/policy/preparation-artifact-quality`; other context decides predicate -> Important, remove or one-sentence owner pointer.
- MUST accept `doc_deferred: <holding-slug> -- <inline-snippet-reference>#<section>` only if region in target `<slug>/work` enclosed by holder's pending marker, holder already in todo `after`, inline reference per `general/policy/referencing-doc-snippets` points to held snippet and populates referenced-snippet provenance (holder fold -> upstream drift -> redraft), replacement text directly beneath; any failed condition Requirement-Violation; never undeclared collision/nested marker/untracked wait.
- MUST when removing whole live-snippet capability or last command-artifact dispatcher name each retiring file and verify empty companion authored in `<slug>/work` under slug (`general/procedure/doc-snippet-authoring`); absent companion, deletion task or after-delivery removal Requirement-Violation.
- ADR hard gate = scheduled or authored in `<slug>/work` held to `general/policy/adr-discipline` and `general/procedure/adr-authoring`: one real contestable fork; reject design/current-state cast as ADR, non-decision cleanup/alignment with no fork (default none), work/slugs in body, pre-authored for undelivered work; Requirement-Violation until dropped/corrected; plan and build review enforce authored ADRs.
- process-change hard gate = per `sdlc/policy/process-change-authority`, process-layer behavior delta (lifecycle state machines/gate composition/review lanes/procedures/todo/state semantics) requires current/pending contract binding every implemented behavior, material reason and before/after guarantee; excess Requirement-Violation -> prepare-time authoring; relaxation of validation/delivery control -> verify todo allowed and independent approval on commit carrying relaxation into contract, merits belong to commit reviewer; classify human consequences per `general/policy/human-contract`, never human approval of mechanics; descriptive/restoration edits exempt.
- config surface = key, wizard entry, sample line, spec section each with delivering task.
- browser frontend/web UI = changed flow task; live browser verification downstream `verifier` (`sdlc/policy/live-verification`).
- layer 3 verification boundary = Critical if `implementation-plan` prescribes `verifier` Layer 3 `verification-plan` or oracle, invents external credentials absent from Layer 1 (`project/<project>/spec/verification-substrate`), or dictates `BLOCKED` (`sdlc/policy/live-verification`).
- reuse/duplication (`code` Duplication item 4, `paradigm` Component reuse item 2, `simplify`) = no deliverable, verdict against `referenced-paths`; task re-derives/mirrors/reimplements cited existing symbol instead of extract once/reuse -> Important.
- MUST for `simplify` independently construct smallest alternative via existing paths before reading plan's; extra task/file/mechanism without grounded reason or missing size budget or budget exceeding alternative without per-part reason -> Important (`sdlc/procedure/lifecycle/prepare/plan-draft`).
- domain ownership (`ownership`) = map every changed rule to domain spec/layer, name cross-context contracts, reject local implementation of other context's rule; adjacent pattern not sufficient.
- MUST flag omitted/false-satisfied lane in plan's lane report Important, drafter corrects; missing own anticipation line incomplete review not plan finding.
### 6a. Lane execution gate
- NEVER stamp `plan_review` before every catalog lane verdicted satisfied/triggered-but-unmet/`N/A` with reason, always-on plus triggered conditional (`bug-fix` when `kind == "bug"`, `types` if added/modified type, `doc-first paradigm` for ad-hoc commit series); complete missing lines and whole sweep despite first blocker; `needs_work` includes all lanes' findings.
### 6b. Optional event-subscription lane
- MUST when events on review subscriptions for new standing-agent docs against event contracts/role responsibilities; check which event wakes which agent and procedure carrying subscription; record findings or clean-pass evidence; `N/A` if off or no new standing-agent docs.
### 7. Policy compliance
- MUST check code quality against conventions and tests against standards; every fallback justified by UX necessity, judge substitute on primary failure/bad input not labels ("hardening", "graceful degradation", "defensive default", "safety net", "best-effort recovery", "tolerant parsing").
- MUST reject regex/classifier/scorer/auto-fixer on free text per `general/principle/intelligence-boundaries`: hardcoded vocabulary, meaningfulness word counts, `is_*`/`should_*` natural language predicates, rubric auto-rewriters, tests/replays/scores on docs/prompts/skills by code or staged agent sessions; if correct briefing makes task unnecessary, belongs in briefing not plan; Critical.
- MUST classify all violations per `sdlc/procedure/lifecycle/review`.
- MUST for repository todos independently judge whether grounded change path crosses a one-way door `git revert` cannot undo (`general/principle/intelligence-boundaries`); missing or inaccurate classification -> record/revise irreversibility classification and evidence directly via `instrukt todo stamp` (help for exact flags; `general/policy/command-contract-read`); classified plan omitting concrete mitigation steps or rollback/recovery procedures -> finding (`general/policy/leadership`).
### 8. Preserve reviewer separation
- NEVER edit plan, upstream prepare artifacts, snippets, code/tests/config/generated files; only writes complete `plan-review-findings` each pass, `plan_review` stamp, and an attributed irreversibility classification stamp through `instrukt todo stamp` when warranted by the review.
- MUST record localized defect -> `needs_work`; drafter corrects, `todo-orchestrator` routes findings/re-review from factual ledger.
### 8a. Forbidden reviewer moves
- severity/verdict arithmetic = `sdlc/procedure/lifecycle/review`, no added tiers.
- MUST judge resulting state not diff, pre-existing violation stands; drop uncited opinion, never soften severity ("minor"/"cosmetic"/"nice to have") to approve, stop/re-cite/re-evaluate.
- NEVER demand consumer spec mirror owner's rule; drop symmetry demand, valid finding is restatement itself (`sdlc/policy/preparation-artifact-quality`).
- NEVER enlarge approved horizon via findings (functionality/instrumentation/provisioning/subsystems); cite violated contract; report genuine intent gap for claimant to route to owner, not blocking work demand (`sdlc/policy/preparation-artifact-quality`).
- MUST re-review changed text/resolution of prior findings; unchanged previously observable finding follows late-finding rule (`sdlc/procedure/lifecycle/review`), not appended remediation; changed premise recorded in disposition -> old premise still asserted even unchanged is incomplete carry-through finding (`sdlc/policy/preparation-artifact-quality`).
- MUST for changed digest compare retained versions via `instrukt todo artifacts diff {slug} implementation-plan <old-digest> <new-digest>`; factual ledger `instrukt todo show {slug}` and orchestrator brief identify target, no synthetic header; revalidate changed evidence per shared discovery/remediation boundaries.
### 9. Write verdict
- MUST before stamp pass 6a; `approve` only zero unresolved Requirement-Violation/Critical/Important; any unresolved -> `needs_work`.
- round counts = observed from record, refuse none, summon no one, continuation `todo-orchestrator` under `sdlc/procedure/lifecycle/review`; threshold never changes arithmetic.
- MUST write complete pass before stamp via `instrukt todo artifacts write {slug} plan-review-findings <content>`, classified findings, full anticipation, delivery analysis, arithmetic verdict and clean-pass evidence at zero findings.
- MUST before stamping inspect `instrukt specs coverage` and run `instrukt specs reserve --slug {slug} --binding <spec_id>:<UC-id>` per declared binding; other in-flight slug reservation -> Test coverage Requirement-Violation (`sdlc/policy/definition-of-done-lanes`), never approve.
- MUST stamp `instrukt todo stamp {slug} --verdict approve --phase plan_review` | `instrukt todo stamp {slug} --verdict needs_work --phase plan_review`; binds current plan/report digests.
### 10. Report
- MUST report `PLAN REVIEW: {slug}`, `Verdict: [APPROVE | NEEDS WORK]`, `Review artifact: plan-review-findings`.
- outputs = complete findings every pass, verdict via `instrukt todo stamp` bound to plan and report digests.
- recovery = unresolved -> `needs_work`, orchestrator routes and judges continuation; upstream PRD/architecture/in-scope specs wrong despite correct plan -> blocker, affected upstream re-reviewed first.
