---
source_sha256: e83de3751862a56da7021e6c394d8d2d57968c40d348e8c05a072fa3133be975
model: gemini-4-neon
---
## Referencing upstream intent

- MUST have architecture, plans and reviews reference upstream intent by artifact path and markdown section header: `@{artifact-name}#{section-header}`; whole artifact -> drop `#` suffix -- single source of text.
- MUST give every addressable PRD criterion, architecture decision and implementation-plan task its own stable markdown header.
- NEVER copy-paste, block-quote, embed or paraphrase upstream text downstream -- duplication drifts.
- MUST reader read cited artifact at cited header when needing upstream text (e.g. `instrukt todo artifacts read`).

## Governing contracts

- MUST before designing | reviewing preparation artifacts ground against project contracts governing touched contexts and surfaces: architecture `homes` (when present), context map and cross-cutting designs for touched surfaces, domain spec of each touched bounded context and relevant feature specs/designs/ADRs (`sdlc/spec/domain-spec`), and relevant project policies and published domain contracts governing entered surfaces (no exhaustive inventory of unrelated policies).
- MUST when formal `architecture` or `implementation-plan` is authored have first mechanism-deciding artifact carry concise Governing contracts section naming bearing contracts and how honored (departure -> conflict + why target requires it); later artifacts reference, never restate; preparation review checks same entry points independently first then compares; note missing entry points as gaps without stopping.

## Artifact discovery and related work

- MUST run `instrukt todo artifacts list {slug}` before reading context artifacts; read relevant present artifacts and `log` when present; distinguish current vs intended capability; related todo status belongs to authoritative todo state, dispatch order to dependency edges; incidental observations go in `log` with time and source.

## Intent shaping

- MUST infer authorized horizon from source intent and situation before enriching | constraining it; state in artifact human | reviewer consumes, never hard kind lookup.
- MUST apply six design focuses before mechanism selection (attention not mandatory artifact structure): (1) Outcome, (2) Context, (3) Existing solutions, (4) Ownership and composition, (5) Consequences, (6) Delivery.
- MUST record design-changing conclusions naturally at artifact's owned level scaled to work; NEVER derive extra feature, research project, report or N/A catalog from a focus; author and challenger derive own reading before reconciling (`general/policy/leadership`).
- MUST on changed exposure trace boundary independently (`sdlc/policy/security-awareness`); explain consequential inclusions/exclusions with inspectable premise | named assumption; verify checkable factual/feasibility claims before criterion; resolve design-introduced failure modes in design | explicit trade-off acceptance; NEVER collapse evidence, inference and human intent.
- MUST preserve choosing reasoning naturally (authorized horizon, inclusions, exclusions, assumptions, deferrals/triggers, observable outcomes); no transcript appendix or per-requirement metadata form; independent review checks omissions and retained reasons.

## Grounding

- state truth = current observable behavior, code/contracts, credibly intended pending work; solution truth = domain understanding incl. authoritative prior art; MUST ground separately and distinguish current/intended state.
- MAY prior art originate proposal, never own product intent; MUST verify state claims against code/domain specs and material solution claims against authoritative external evidence; before new construction assess established libraries/SDKs and comparable in-system path (`general/principle/grounding`, `sdlc/policy/substrate-anchoring`).
- MUST for every external dependency name primitives offered from current docs and design part each carries (`sdlc/procedure/lifecycle/prepare/architecture`, step 1a); own infrastructure/security boundary -> also survey reference implementations, vendor docs and comparable production architecture; NEVER invent from memory or let present code silently veto approved target.

## Input quality

- `input` = human WHAT/WHY before intake; durable-doc WHERE = intake classification (`sdlc/procedure/lifecycle/prepare/intake` step 1.5).
- NEVER prescribe specific feature-spec/domain-spec/design-doc paths, implementation file locations, or internal event/schema/CLI/config names not directly observable behavior -- intake must freely classify Category A/B/C.
- PREFER `input` carrying user/operator-language intent, affected actors/surfaces at audience level, observable acceptance shape, existing brownfield code/docs as grounding not destinations, and explicit NOT-feature note when Category B/C is known.

## Consuming upstream intent

- MUST treat any mechanism in `input` | `prd` or unreviewed suggestion as hypothesis, never directive; even reviewed designs stay revisable when implementation evidence disproves their premise.
- MUST open pointed-to code and verify named mechanisms; follow verified reality over suggestion and record divergence in one line; acceptance shape (deliverable, observer experience, kind produced) = WHAT -> acceptance divergence stops and re-enters intent layer with one question (`general/policy/human-contract`, `general/policy/conflict-resolution`).
- NEVER reject input for HOW; keep and test lead.

## Technical designs as falsifiable hypotheses

- authorized intent (`input`, `prd`, `log`), standing invariants (`sdlc/policy/code-quality`) and bounded-context ownership bind delivery; technical designs and plans (placement, helper names, decomposition, intermediate mechanisms, estimates) = falsifiable hypotheses, not stone tablets.
- MUST reconsider design immediately when implementation reveals disproportionate state, duplicated existing operation or external contract collision rather than building defensive machinery: continuing owner revises directly (peer challenge on consequential turns, `sdlc/policy/peer-invocation`) and records decision/reason; delegated builder pauses and surfaces contradiction to `todo-orchestrator`.
- MUST evaluate complexity by architectural consequences throughout design, implementation and review, NEVER raw line budgets (mapping lines to criteria proves nothing): (1) new durable state/schemas/retention lifecycles, (2) new protocols/synchronization/recovery behavior, (3) callers knowing more (`sdlc/principle/module-depth`), (4) duplicated or left-redundant operations/homes (`sdlc/policy/substrate-anchoring`), (5) whether outcome survives if mechanism disappears; material departure -> reassess whole approach against smallest working extension of existing end-to-end flow.
- MUST independent review judge actual diff; placement/name/decomposition difference from draft plan is never a finding by itself; finding cites invariant/outcome/architectural-economy breach with material consequence (`sdlc/procedure/lifecycle/review`).

## Missing upstream intent

- MUST missing/underspecified upstream intent -> reconstruct from originating change, prior contract, diagnosis, git history; recover recoverable snippet, never invent by inference or reflexively escalate (`general/principle/autonomy`).

## Scope and ownership

- MUST state authorized outcome horizon from intent and situation (restorative for bug, implementation-internal, or product shaping without adding guarantees another sound realization could omit); feature -> PRD carries horizon into independent review and human approval; no-PRD `change`/`bug` -> continuing owner's design notes (or optional `implementation-plan` Intent & scope when drafted) carry horizon, enforced at independent build review (or optional plan review); product expansion beyond input re-enters feature intent path (never laundered via design notes or plan).
- MUST keep mechanism inside horizon/context ownership; adjacent risk/defect/prerequisite = evidence not authority to implement/validate adjacent owner -> state handoff at boundary or file dependency/blocker/scope proposal; review finding never enlarges horizon or reassigns ownership; NEVER demand consumer use case mirror owner's rule (`general/policy/snippet-value-contract`).

## PRD quality

- MUST PRD state what/why never how; preserve authorized horizon, better target, inclusions/exclusions with premises/assumptions, meaningful deferrals/triggers, observable outcomes, unresolved genuinely human decisions.
- MUST open human decision have >=2 distinct principle-compliant realizations diverging on genuinely human-owned axis (no backward-compat fallback or unproven standard-path departure as option); only one compliant realization -> state decided scope without asking human.
- implementation leakage defects = dirs/files, config/YAML/DB internals, signatures/module structure, non-observable counts/thresholds; check decision-bearing clauses verbatim against source.
- MAY skip fresh independent PRD review solely for live human-owner exact literal replacement explicitly approved by human: write complete `prd-review-findings` with bounded replacement and transcript provenance (no claim independent reviewer ran), then stamp `prd_review=approve`; any synthesis/judgment -> normal independent review mandatory.

## Architecture quality

- MUST bridge PRD to code technically without new product scope; reference `prd#section-header`; preserve approved target reconciled with current code and credible intended state; name affected contexts, ownership, reuse/adaptation/retirement, evidence vs assumptions, open technical questions.
- structural decision = decision record, cross-cutting design/domain-spec rework, caller outcome delivery, system of record, durable state location (`sdlc/policy/state-storage`), shared caller resource -> MUST receive architecture treatment naming governing paradigm, caller waits, native alternative and argument; reviewer builds smallest working paradigm-native alternative before reading author's; absent separate `architecture` phase, continuing owner carries reasoning in design note (`log` | optional `implementation-plan`) and pending design snippets in `<slug>/work`, consults independent peer before broad build (`sdlc/policy/peer-invocation`), and independent `build-review` (or optional `plan-review`) applies `sdlc/procedure/lifecycle/prepare/review-architecture` criteria.
- MUST bug settled diagnosis naming prescribing design/ADR already failing per its `Failure modes` reopen that decision; record failure in prescribing design's `Failure modes`.

## Delivery, review reports and scenarios

- MUST plan (when drafted) trace delivering tasks to outcomes, concrete deliverables, admitted test evidence (`sdlc/policy/testing`), caller waits/shared resources (`sdlc/policy/code-quality-practices`), task composition on shared surfaces and reused-predicate complete input sets; NEVER prescribe log records/runtime delivery evidence in preparation.
- MUST every independent review pass write concise evidence-backed report before stamping verdict (`prd-review-findings`, `architecture-review-findings`, `plan-review-findings`, `review-findings`); clean pass records target, verdict and `Why No Issues` without padding with unused lane inventories or boilerplate; verdict binds target + report digests; read report for analysis, stamp for workflow decision.
- MUST feature-spec scenarios encode observable inputs/outputs/side effects owned by own context, surviving behavior-preserving refactors (`sdlc/procedure/feature-spec-authoring`); NEVER prescribe logger/metric/config/native-shape/private-helper/wiring/mock-echo assertions or executable test code in preparation.
- MUST formal `implementation-plan` tasks (when an optional planning pass is drafted) include upstream `@artifact#header` references, contract-grounded rationale (not precedent), explicit paths and one ` ```referenced-paths ` block (drift surface, not edit allowlist); remediation changing premise carries through every dependent statement. Transitional continuing-owner build-entry note exception: on pre-alignment runtimes requiring `implementation-plan` for `--build-started`, a concise note carrying target scope, brief approach, concrete one-way-door mitigation and rollback/recovery posture when irreversible, a verified root-cause statement when an obvious `bug` skipped a separate `diagnosis` artifact, and one ` ```referenced-paths ` block satisfies the gate and preserves code-drift detection without formal multi-task plan format.

## Scope, enforcement and exception

- scope = all preparation artifacts (`prd`, `architecture`, `implementation-plan`, readiness reports), creators/reviewers, continuing owners, builders and build reviewers; MAY emergency hotfix skip formal preparation with explicit follow-up.
