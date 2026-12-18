---
source_sha256: d3493290c4d59ced64362058dcd21f5f4d746fc6b5d35d4f56649c6cd0fb4e8b
model: gemini-4-neon
---
## Referencing upstream intent

- MUST have architecture, plans and reviews reference upstream intent by artifact path and markdown section header: `@{artifact-name}#{section-header}`; whole artifact -> drop `#` suffix -- reference = contract, upstream = single source of its text.
- MUST give every addressable PRD criterion, architecture decision and implementation-plan task its own stable markdown header -- anchor surface.
- NEVER copy-paste, block-quote, embed or paraphrase upstream text downstream -- duplication drifts.
- MUST reviewer | builder read cited artifact at cited header when needing upstream text (e.g. `instrukt todo artifacts read`).

## Governing contracts

- MUST before designing | reviewing a preparation artifact ground against the project contracts governing touched contexts and surfaces: project architecture homes map (`homes`, when present), context map and cross-cutting designs governing touched surfaces; domain spec of each touched bounded context and feature specs, governing designs and decision records relevant to touched area (`sdlc/spec/domain-spec`); relevant project policies and published domain contracts governing entered surfaces (no exhaustive inventory of unrelated policies).
- MUST when a formal `architecture` or `implementation-plan` artifact is authored have the first mechanism-deciding artifact carry a concise Governing contracts section naming bearing contracts and how honored (departure -> conflict + why target requires it); later artifacts reference that section, never restate.
- MUST every review of that artifact independently check the same governing entry points before reading that section, then compare; a bearing governing contract contradicted or silently ignored = finding against the artifact.
- MUST note missing entry points (no context map, touched context without domain spec, touched file outside all domain spec implementation roots) as gaps while work continues from existing entry points.
- domain specs = ground truth required to evaluate grounding, leakage and review-awareness.

## Artifact discovery and related work

- MUST run `instrukt todo artifacts list {slug}` before reading context artifacts; read relevant present artifacts; always read `log` when present regardless of phase/kind -- unique factual FYI context.
- relevance of other artifacts = phase-specific judgment and reason named locally by procedure (e.g. `diagnosis` = verified root cause only); discovery mechanic alone shared.
- MUST describe dependent capabilities and cite owning contracts; distinguish current vs intended capability; related todo preparation/review/build/delivery status belongs to authoritative todo state, dispatch order to recorded dependency edges.
- MAY name related todo to locate input | contract; MUST put incidental handoff observations in `log` with time and source; read current status afresh from todo owner.

## Intent shaping

- MUST infer authorized horizon from source intent and situation before enriching | constraining it; state in artifact human | reviewer consumes, never hard kind lookup.
- MUST apply six design focuses before mechanism selection (attention not artifact structure):
  1. Outcome: authorized improvement, for whom, observable useful result, proposed improvements serving it.
  2. Context: actual scale, trust boundary, current behavior, operating/maintenance costs vs hypothetical system.
  3. Existing solutions: how outcome already achieved here and established practice, reuse and concrete gap earning construction | departure.
  4. Ownership and composition: owner of each decision/state/effect, boundaries composing complete outcome.
  5. Consequences: use-case failure/recovery/security/performance, guarantees actual owners can support.
  6. Delivery: smallest complete change, existing verification path and outside its evidence.
- MUST record design-changing conclusions in natural sections at artifact's owned level; scale depth to work; NEVER derive extra feature, research project, report or not-applicable catalog from a focus; author and challenger derive own reading before reconciliation (`general/policy/leadership`).
- MUST changed exposure -> author and challenger independently trace boundary (`sdlc/policy/security-awareness`); requirements name protected outcome and audience; design covers protection surviving failure; plan maps changed duties to tasks and verification incl. legitimate use; use existing irreversibility classification/recovery where applicable; no design artifact -> decision in deciding artifact.
- MUST explain each consequential inclusion/exclusion with inspectable premise | named assumption only where current substrate cannot now be inspected (`general/policy/grounding`); verify checkable factual/size/capacity/feasibility claims before criterion.
- MUST resolve design-introduced failure mode in design | explicit acceptance by trade-off owner with consequence stated; risk listing alone unresolved.
- MAY infer beyond evidence only with visible extra premise; NEVER collapse evidence, inference and human-ratified intent into one authority claim.
- MUST form target from human intent, observable product reality, scale/trajectory, credible intended state and applicable domain knowledge; internal modules/conventions enter reconciliation, never silently bound target.
- MUST accepted artifact preserve choosing reasoning in natural sections: authorized horizon, why consequential scope belongs, exclusions bounding outcome, assumptions, meaningful deferrals/triggers and observable outcomes; no transcript appendix or per-requirement metadata form.
- MUST independent review rerun shaping questions for omissions and inspect retained reasons.

## Grounding

- state truth = what users can do now, running code/current contracts implement, approved pending work credibly intends; solution truth = domain understanding incl. authoritative prior art when warranted; MUST ground separately, distinguish current/intended state.
- MAY prior art originate proposal, never own product intent; inference extends evidence only with visible assumption.
- MUST use existing APIs/patterns/conventions/scaffolds when they serve approved target; MAY depart with named conflict and why target requires adaptation/replacement/retirement/different shape -- conformance alone not correctness, novelty alone not value.
- MUST verify state claims against code and loaded domain specs; verify material solution claims against authoritative external evidence; before new construction assess established implementations/compositions for same outcome and comparable in-system path, name reuse and concrete gap; familiarity/reference list not assessment (`general/principle/grounding`, `sdlc/policy/substrate-anchoring`).
- scope of grounding = architecture, specs, mechanism notes, `change` | `bug` plans where `architecture` skipped, incl. outward SDK/library adoption for external protocols, APIs, auth/OAuth, retry/backoff under `sdlc/policy/substrate-anchoring`.
- MUST for every external dependency name primitives offered for problem from current docs and design part each carries (`sdlc/procedure/lifecycle/prepare/architecture`, step 1a); own infrastructure/security boundary -> also reference implementations, current vendor docs and comparable production architecture behind adopt-or-build judgment.
- NEVER invent mechanism from memory or let present code veto better approved target without examination.

## Input quality

- `input` = human WHAT/WHY before intake; durable-doc WHERE = intake classification (`sdlc/procedure/lifecycle/prepare/intake` step 1.5).
- NEVER prescribe specific feature-spec/domain-spec/design-doc paths (e.g. `docs/project/spec/feature/<x>/<y>.md`, especially todo-slug path -> slug-named non-feature snippet, `documentation-first-development` section 8a/8b); implementation paths/file locations; event names/schema fields/CLI verbs/config keys not directly observable behavior (architecture after classification/grounding) -- intake must freely classify Category A/B/C.
- PREFER input carrying user/operator-language intent (not implementation prescription e.g. `instrukt todo update <slug> --slug <new-slug>`), affected actors/surfaces at audience level, observable acceptance shape, existing brownfield code/docs for grounding not destinations; explicitly NOT feature when author knows Category B (contract/surface refinement) | C (implementation-only).

## Consuming upstream intent

- MUST treat any mechanism in `input` | `prd` or unreviewed suggestion as hypothesis, never directive; even a reviewed design remains revisable when implementation evidence disproves its premise; consuming author owns HOW.
- MUST open pointed-to code and verify every named mechanism does what upstream assumes; unverified adoption defective even if correct.
- MUST follow verified reality over suggestion; record divergence in produced artifact in one line ("input suggested X; using Y because <code reality>"); stewardship call without stopping human; surface only where correction changes scope/intent -> re-enter upstream layer, never quietly widen.
- acceptance shape (deliverable, observer experience, kind of thing produced) = WHAT even with mechanism word; NEVER treat divergence as HOW and proceed.
- MUST on acceptance divergence stop and re-enter intent layer with one question | where input contradicts standing principle, own goal or verified substrate, resolve under `general/policy/human-contract` and `general/policy/conflict-resolution` instead of copying defect.
- NEVER reject input for HOW; keep and test lead.

## Technical designs are falsifiable hypotheses

- authorized intent (`input`, approved `prd`, verified bug `diagnosis`), standing invariants (`sdlc/policy/code-quality`) and bounded-context ownership bind delivery; technical designs and implementation plans (file placement, helper names, decomposition, intermediate mechanisms, estimates) = falsifiable engineering hypotheses, not stone tablets.
- MUST reconsider design immediately when implementation reveals disproportionate state, duplicated existing operation or external contract collision rather than building defensive machinery: on a reversible todo -- or when a revision on an irreversible todo preserves signed-off one-way-door crossing, mitigation factors and rollback/recovery posture unchanged -- continuing owner revises design directly (independent peer challenge on consequential turns, `sdlc/policy/peer-invocation`), updates affected pending design snippets in `<slug>/work`, and records disproving evidence and updated technical decision in `log`; whenever a revision crosses a new one-way door or on an irreversible todo alters signed-off one-way-door crossing, mitigation factors or rollback/recovery posture (because `log` and pending snippets are excluded from irreversibility sign-off preparation digest), continuing owner MUST classify irreversibility if not yet classified and update `implementation-plan` (and `architecture` when present) with revised crossing, mitigation and rollback/recovery posture so any prior sign-off invalidates, and when `workflow.irreversible_sign_off` is enabled run `plan-reviewer`, obtain fresh human irreversibility sign-off and re-cross `--build-started` before continuing executable work or handing off; delegated builder pauses and surfaces any design contradiction to `todo-orchestrator` for design reconsideration rather than silently inventing parallel mechanisms or patching around it.
- MUST evaluate complexity by architectural consequences throughout design, implementation and review, NOT line budgets (mapping lines to a criterion proves nothing): (1) new durable state/schemas/retention lifecycles, (2) new protocol/synchronization/recovery behavior future engineers must understand, (3) callers knowing more (`sdlc/principle/module-depth`), (4) existing operations/homes duplicated or left redundant (`sdlc/policy/substrate-anchoring`), (5) whether outcome survives cleanly if mechanism disappeared; material implementation growth departure -> reassess whole approach against smallest working extension of existing end-to-end flow before expanding.
- MUST independent review judge actual diff; placement/helper-name/decomposition difference from draft plan is never a finding by itself; finding cites invariant, outcome or architectural-economy breach with material consequence (`sdlc/procedure/lifecycle/review`).

## Missing upstream intent

- MUST missing/underspecified upstream intent -> reconstruct from originating change, prior contract, diagnosis, git history; recover recoverable snippet, never invent by inference or reflexively escalate.
- MUST earn confidence for contract-level authoring by touching concrete prior state not pattern matching; escalate only irreducible genuinely human judgment by holding, not forcing source-settleable decision (`general/principle/autonomy`).

## Scope and ownership

- MUST state authorized outcome horizon from intent and situation not kind alone: restorative = observed wrong behavior + diagnosed causal mechanism for bug, betterment only coherent durable restoration not adjacent product scope; implementation-internal = preserved contract; product shaping = enrich sparse input with situation-specific domain intelligence on shapes/cases/consequences already implied, never add guarantees another sound realization could omit even with strong rationale.
- MUST feature PRD carry horizon to independent review/human approval; change | bug without PRD -> continuing engineering owner's design notes (or optional `implementation-plan` Intent & scope when drafted) carry horizon, enforced at independent build review (or optional plan review); product outcome beyond input authority -> re-enter product-intent path, never launder expansion via design notes or plan.
- MUST author own mechanism inside horizon/context ownership; return changed horizon, documented product contract or context boundary to owning authority; future concern enters present scope only if constrains today's coherent choice, else drop | defer with meaningful trigger.
- adjacent risk/defect/omission/unknown/prerequisite = evidence not authority to implement/strengthen/validate/prove adjacent owner behavior; MUST state owned handoff at existing boundary and reference downstream contract for rest.
- MUST adjacent contract unable to support authorized outcome -> dependency | blocker | explicit scope-change proposal to intent owner; NEVER convert concern into current criteria, runtime-specific branches, new success detection, duplicated policy or wrong-context proof obligation.
- review finding = defect against governing contract, no authority to enlarge horizon or reassign context behavior; MUST remediation recheck scope authority and domain ownership before upstream edit.
- NEVER feature/domain spec finding demand consumer use case extended/completed/symmetric with owner; MUST clause/use case whose predicate another context decides close by removal | one-sentence owner pointer (`general/policy/snippet-value-contract`, Consumer restatement); elaborating duplicate = new remediation finding not closure.

## PRD quality

- MUST PRD state what/why never how, product contract natural sections preserve authorized horizon, better target and why here, consequential inclusions/exclusions with inspectable premise | named assumption, meaningful deferrals/triggers, observable success outcomes, unresolved genuinely human decisions; semantic shaping outcomes for independent audit and rerunning questions for omissions, not process proof.
- MUST open human decision have >=2 distinct realizations each honoring standing principles and system's existing standard path | proving concrete gap where standard path fails, diverging on genuinely human-owned axis (product/business/strategic/exposure); backward-compatibility/version-tolerance fallback for unmigrated owned data instead of forward-migrating once (`sdlc/policy/backward-compatibility-hygiene`) | unproven departure from existing standard path (`sdlc/policy/definition-of-done-lanes`) = inadmissible option; only one compliant realization -> state aligned decision as decided scope with grounded basis, never ask human to pick between standard path and exception/fallback.
- implementation leakage defects = specific dirs/files/locations, config fields/YAML keys/DB columns, signatures/classes/module structure, implementation counts/minimums/thresholds not observable product constraints, internal taxonomy fields/ids when governing contract referencable.
- discriminator = could different sound implementation meet outcome? real product constraint MAY narrow solution space; unverified mechanism NEVER.
- MUST review decision-bearing clause (human ruling, approved intent, restated prior contract) against actual source not just internal coherence or spirit; added qualifier/condition to unconditional source = defect regardless of plausibility.
- MAY skip fresh independent PRD review solely for live human-owner exact correction: precise value/order/label/sentence and exact replacement named, active prepare claimant applies only bounded replacement (no inferred companion edits/new scope/interpretation), human explicitly directs approval of corrected digest.
- MUST in that exception claimant write complete `prd-review-findings` before stamp, recording bounded replacement, closure rationale, authenticated transcript carrying authority, no claim independent reviewer ran; MAY stamp `prd_review=approve` against new PRD/report digests without dispatching `sdlc/procedure/lifecycle/prepare/review-prd`; caller claimant never impersonates/names human; synthesis/reconciliation/judgment beyond replacement -> normal independent review mandatory.

## Architecture quality

- MUST bridge PRD to code technically enough for specs/tasks without new product scope; reference `prd#section-header` not copy; preserve approved target reconciled with current code and credible intended state (existing implementation evidence/default never silent veto).
- MUST name applicable affected services/modules/events/surfaces/state ownership; current patterns reused/adapted/replaced/retired where relation matters and why tied to target; distinguish state/solution evidence/inference/assumptions; explicitly record open architectural questions not hide in tasks.
- structural decision = shapes beyond work: decision record, cross-cutting design/domain-spec model rework, caller outcome delivery, record system of record, durable state location (`sdlc/policy/state-storage`), resource every operation caller crosses; MUST architecture treatment regardless of kind.
- MUST structural author name governing paradigm per concern (platform defaults `sdlc/principle/architectural-defaults` + designs reached in governing-contracts walk), place every caller-visible operation in it with what callers wait for; decision record alternatives include native option, rejection carries argument; independent reviewer build paradigm-native alternative before reading author's, judge against it.
- MUST optional `architecture` phase carry decision when it runs | on default continuing-owner route (or `change`/`bug` with no separate architecture phase), continuing owner carries same structural reasoning in design note (`log` | optional `implementation-plan`), authors durable design into affected pending snippets in `<slug>/work`, consults independent adversarial peer before broad implementation (`sdlc/policy/peer-invocation`), and independent `build-review` (or `plan-review` when optional formal plan dispatched) applies `sdlc/procedure/lifecycle/prepare/review-architecture` criteria.
- MUST bug settled diagnosis naming prescribing design/decision record already producing this failure per its `Failure modes` -> structural remedy reopens decision (supersede/amend), local repair only what reopened decision leaves; removing prescribed cause within bug causal scope; changed human-owned outcome returned to human (`general/policy/human-contract`).
- MUST prepare record failure in prescribing design's `Failure modes` with plan documentation reflection whether repeat or not.

## Delivery and review awareness

- PRD owns observable outcomes; architecture owns technical reconciliation; MUST plan name delivering task per outcome and architecture constraint, concrete deliverable each task; unless project opts out under `sdlc/policy/testing`, name scenario-bound test for task delivering scenario; internal change -> admitted owner-level proof or why no additional test warranted.
- NEVER preparation prescribe log records/runtime delivery evidence; PRD mechanism-free no DoD-implications block.
- MUST changed operation caller waits on -> plan state per caller what waits for, shared resources operation holds and who else holds them, whether outcome arrives within deadline (`sdlc/policy/code-quality-practices`, Concurrency); plan review check before build, build review check code against it.
- MUST plan state and review verify task composition on shared surface; any two tasks changing | newly calling same function/predicate/record read together in applied order: after both land each still meets scenario.
- MUST reused predicate/filter/matcher/classifier at new site -> plan enumerate complete set of inputs matched at new site, not original purpose/other callers; blast radius = all flows through site not other callers of unchanged predicate.
- MUST every independent review pass write concise evidence-backed report before stamp: `prd-review-findings`, `architecture-review-findings`, `plan-review-findings`, `review-findings`; clean pass records target, verdict and concrete `Why No Issues` evidence without padding with unused lane inventories or repeated boilerplate.
- verdict binds reviewed target digest + report current digest; absent report | target rewrite | later report rewrite -> non-current, routes through review again; report evidence not authority; MUST read report for analysis, stamp for workflow decision, never infer one from other.

## Acceptance scenarios

- MUST feature specs state behavioral contracts in prose; admitted user goals under `sdlc/procedure/feature-spec-authoring` = Gherkin use cases, stakeholder actors, behavior language, immutable identities; admission precedes quality checks, observability alone not admission; preparation creates no executable tests.
- MUST scenarios encode observable inputs/outputs/side effects not structure/internal calls; every sentence survives behavior-preserving refactor.
- MUST each `Then` assert decision own context owns; other context outcome | scenario solely re-observing other's rule through own surface = consumer restatement (`general/policy/snippet-value-contract`), remove before review with owner once by id.
- NEVER prescribe logger-call/log-level/metric/trace/config/model/native-shape/private-helper/constructor-wiring/mock-call-echo assertions; logs diagnostic not feature behavior; test config/native models through accepted/rejected external inputs, wire/API payloads | effective runtime behavior.
- MAY name existing test surfaces/expected assertions; NEVER include executable test code/helper bodies/expected-failure markers; builder writes/updates tests during work.
- NEVER test organization/helper names/fixture details prescribe architecture; MUST new scenario-derived tests follow existing naming/fixtures/assertion conventions; novel pattern without justification defective.

## Plan quality

- continuing-owner build-entry note = on default route without separate specialist planning pass, concise build-entry note in `implementation-plan` carrying target scope, brief approach, concrete one-way-door mitigation and rollback/recovery posture when irreversible, verified root-cause statement when obvious `bug` skipped separate `diagnosis`, and one ` ```referenced-paths ` block of expected touched files for code-drift detection satisfies build entry without requiring formal multi-task plan structure below.
- MUST formal `implementation-plan` tasks (authored when optional planning pass dispatched) begin with references by artifact path/header to upstream items delivered (e.g. `Delivers: prd#criterion-a, prd#criterion-b, architecture#event-naming, docs/project/spec/feature/workflow/todo-rename#scenario-rename-conflict`); body name each reference with change satisfying it; undelivered references/untraceable work/copied upstream text defective.
- MUST each task rationale why approach not just what; rationale rests on governing contract never precedent; check precedent-suggested step against act's contract before adoption, drop unsupported step.
- MUST scenario-binding tasks name specific scenario-bound test unless project opts out under `sdlc/policy/testing`; NEVER logger/config/native-shape/private-helper/wiring assertions as deliverables.
- MUST tasks trace to approved intent artifact/architecture/feature-spec scenarios; no orphan tasks or orphan intent criteria; explicit referenced file paths in tasks for grounding/staleness review.
- MUST implementation plan declare exactly one ` ```referenced-paths ` fenced contract block listing every grounded expected create/modify file; authoritative code drift surface not builder edit allowlist; per-task prose file mentions MAY ground builder but not drift contract.
- MUST remediation changing premise (mechanism/scope boundary) align every dependent statement same revision incl. tasks/blast radius/lane coverage; disposition names changed premise and sections carried through.

## Scope, enforcement and exception

- scope = all preparation artifacts (`prd`, `architecture`, `implementation-plan`, readiness reports), agents creating or reviewing them (intake, architecture, plan, reviewers, gate assessors), and builders, build reviewers and `todo-orchestrator` sessions where implementation meets plan.
- MUST creator self-check before delivery; reviewers validate policy and flag violations as findings; DOR gate verifies cross-artifact coherence assuming individual quality.
- MAY emergency hotfix skip formal preparation with explicit follow-up.
