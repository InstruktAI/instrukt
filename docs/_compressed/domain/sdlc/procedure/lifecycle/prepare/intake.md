---
source_sha256: a2441efa63e7f66ea156d3b7e1432216f4b6fa272e97af6ece37c00767cb4822
model: gemini-4-neon
---
- MUST derive reviewable product target from authorized `input`, explicit horizon, situation-specific domain intelligence, smallest coherent present outcome and choosing reasons in natural PRD sections; NEVER inflate derived requirements into unsupported intent.
- reader = todo's `todo-orchestrator`, intake own work: MUST author PRD and pending feature-spec material itself in the conversation the human reaches it in -- PO's words reach PRD author without a second session; independent `prd-reviewer` = check on what it writes.
- MUST situate premise against observable product behavior, credible intended state, todo landscape; internal shapes only for avoiding duplicates/later reconciliation, never veto betterment.
- scope = `kind=feature` only; MUST on first entry before eliciting/authoring check need for product decisions; input + contracts already settle bounded outcome | no observable behavior change -> evidence for `change`: decide route under kind correction of `sdlc/procedure/lifecycle/overview` before writing feature artifacts.
- `prd` workflow.artifact = ephemeral delivery guidance (MoSCoW scope, Why, actors, risks, brownfield context), stays `workflow.artifacts`, retires after delivery; required every confirmed feature.
- MUST author/enrich durable feature spec(s) at `docs/project/spec/feature/<context>/<concept-name>.md` for every confirmed behavioral feature incl agent/operator CLI/event/structured runtime; business value, prose behavioral contract, Gherkin only admitted user goals per `sdlc/procedure/feature-spec-authoring`; classify use case before drafting scenarios, may need no Gherkin, no separate test-specs phase; pending carriers per `general/procedure/doc-snippet-authoring`.
- MUST note domain spec touchpoints (aggregates/events/invariants), CLI-surface/architecture docs in PRD Scope / "Docs to author or update" when affected; continuing owner (or optional architecture specialist) authors pending updates.
- MUST reconcile landscape per 1.6: dependency `after` edges, overlap descoped or surfaced to PO, supersession escalated; halt building only on certainty.
- MUST identify pillars from `project/<slug>/spec/domain/context-map` and per-context specs during grounding.
- single pillar -> regular one todo, feature spec under touched context.
- independent multi-pillar slices -> MUST apply grouped-child partitioning rules in `sdlc/policy/todo-creation-discipline` (foundational children first with creation-time prerequisite ordering, partition parent's existing scope ONLY adding no functional/business scope absent from parent, verbatim constraints and origin pointer, reconcile published or local parent pending carriers with first-revision holds where applicable): container first, one child/pillar via `instrukt todo create` (help per `general/policy/command-contract-read`); extra scope not in parent = NEW todo; each owns feature specs 1:1 (never shared), own slice PRD, independent delivery.
- multi-pillar slices must land together -> one todo, multiple per-context commits; independence discriminator; grouping agent decision no human approval gate.
- container = feature identity/frozen source input, no own lifecycle state, projects delivered when all children deliver.
- PO = human in conversation, sole product input authority and final `prd_approved` owner; stop when needed input unavailable, never substitute.
- Preconditions = todo `kind=feature` (other kinds prepare overview), human presence read from conversation.
### Configured runtime operations
- MUST apply configured action values to identified assignment/session.
<!-- @config: runtime.message_peer -->
### 1. Establish mode and orient
- MUST apply artifact discovery per `sdlc/policy/preparation-artifact-quality` first: `instrukt todo artifacts list {slug}`; walk governing contracts/existing specs before PRD or feature-spec draft; ground existing behavioral contracts/use cases; re-entry read relevant existing artifacts incl `architecture`, `implementation-plan`, `log`.
- `input` exists -> MUST read fully before anything else; human dump/agent handoff behavioral scope basis; ground factual claims/named mechanisms vs current substrate/principles (`general/policy/human-contract`, `sdlc/policy/preparation-artifact-quality`); first entry mismatch -> decide as above; confirmed feature -> elicit only missing product decisions, human absent -> no draft, name gap against `@input`, hold via `instrukt todo update` with reason stating open product question and waiting on person (`sdlc/policy/todo-creation-discipline`), stop; settlement through elicitation/refinement -> continue feature PRD + approval from answers.
- no `input`, human present -> elicit PO directly; no slug -> create before writing artifacts.
### 1.5 Confirm behavioral feature intent (hard gate before authoring)
- MUST before PRD/feature spec ground observer and changed observable outcome from input/current contract; silence not classification; genuinely intent-owned residue -> one focused question.
- human-facing capability/outcome experienced by end user/customer/operator -> continue and author/enrich feature spec.
- agent/operator-facing CLI verb, service contract, logged/structured decision, event, invariant, validation outcome, default -> continue and author/enrich spec with typed actor; NEVER skip for non-human observer.
- non-behavioral refactor/migration/dependency/build tooling/backfill/infrastructure reshape with no observer-visible contract delta -> decide kind mismatch as above before authoring.
- behavioral contract need vs use-case need = distinct; apply `sdlc/procedure/feature-spec-authoring` to stakeholder goal before Gherkin; validation/default/event MAY be prose only.
- MUST derive `<concept-name>` from durable domain noun as PO roadmap capability (short noun-shaped user benefit stable across deliveries), NEVER todo slug; equals/contains/obvious rewording -> rederive; no capability after grounding observer/outcome = evidence kind mismatch.
- MUST treat input-prescribed doc path at most hint, classify actual work/concept; input authors must not prescribe doc paths (`preparation-artifact-quality`).
- MUST strip HOW (paths/mechanisms/edit/step instructions) and doc-layer prescriptions, rehome implementation HOW as plan hypotheses to verify, record divergence per `preparation-artifact-quality`; routing from work shape.
- NEVER carry "author an ADR" input instruction; `general/policy/adr-discipline` default none, never by process step, assessed by plan reviewer; pervasive HOW with no discernible WHAT/WHY fails viability -> escalate, no mining scope.
### 1.6 Situate the premise in the existing todo landscape
- MUST before scoping scan active/prepared-unclaimed only via `instrukt todo list` (exclude delivered/removed/iceboxed); cheap slug then `input`, deeper artifacts only genuinely related.
- overlap direction = precedence default, intent override.
- this premise yields -> earlier todo authoritative; descope overlap in PRD Scope; true intent duplicate -> PO explicit decision, neither silently proceed nor drop.
- this premise supersedes -> replaces/broadens/obsoletes older work, precedence displaced; action targets other todo, higher stakes.
- undeclared dependency = needs deliverable without declared `after`.
- MUST for dependency/handoff to living orchestrator (active prepare/work) with missing context send one best-effort informational configured runtime message, substance only no ack/echo; absent/flaky move on, never block.
- MUST for dormant prepared/unclaimed dependency record the edge through `instrukt todo update`, preserving every still-live prerequisite and omitting already-delivered ones (`sdlc/policy/todo-creation-discipline`; check help per `general/policy/command-contract-read`); unmet edge gates dispatch until satisfied, reliable backbone vs best-effort message.
- supersession judgment = hypothesis not verdict; obsoleting human call unless unambiguous; never halt running work except certainty.
- dormant prepared/unclaimed superseded -> surface human; MAY reversible freeze (`instrukt todo freeze`) pending decision.
- claimed still prepare -> hand to living orchestrator via configured runtime message and surface human, obsolete call human's.
- claimed building/delivering -> only 100%-sure/extremely-confident truly superseded/obsolete: freeze before commit to main, signal worker stand down, surface human; below bar never halt, surface human and let proceed unless human pulls.
- MUST fold overlap into PRD Scope and "Docs to author or update" where boundary shifts doc ownership; capability dependencies into product context, related work with owners (`sdlc/policy/preparation-artifact-quality`).
### 2. Shape the product target
- MUST organize PRD by four open questions, not conversational form.
- 1. Authorized horizon = one inferred sentence of authorized outcome, from intent/situation not kind alone.
- 2. Product target = supported outcome/constraints and clarification for coherence.
- 3. Reconciliation need = what changes vs current system/credible intended state to preserve better target.
- 4. Observable success = observable world difference at achievement.
- MUST form target against human intent, observable reality, scale/phase, credible intended state, domain knowledge; knowledge supplies shapes not authority by commonness.
- MUST test consequential unsupported product/business detail: another admissible realization (`sdlc/policy/preparation-artifact-quality`) can omit/vary -> open human-owned decision | exclude scope, else state sole aligned realization with grounded basis; technical safe/correct delivery choices belong plan/build/reviews not PRD.
- MUST route attention through earned focused perspectives (security/ops/usability/migration/etc), not standing panel; current session default, isolate only unanchored judgment materially changes scope; named framework only when question warrants, never default sequence.
- MUST answer "why here?" for consequential recommendations with inspectable premise | labeled assumption only when currently uninspectable (`general/policy/grounding`, `sdlc/policy/preparation-artifact-quality`); assumption orients investigation/open decision, never supplies absent product/business intent.
- MUST consider failure pressure (cost/unsafe at scale) and opportunity (unusually valuable/cheap); generic enterprise-grade/best practice not reason.
- MUST look to plausible destination before selecting present slice; future consideration only if constrains today's choice or meaningful deferral trigger; exclusions bound accepted outcome, no ledger of plainly inapplicable ideas.
- PRD natural sections = Authorized horizon (outcome), Goal and why (better target/need), Affected actors (users/operators/systems/services), Scope (inclusions/exclusions and situated reasons), Success criteria (observable outcomes under stable `#### SC-N` header, never mechanism/concrete proof), Premises and assumptions (facts/inferences), Current and intended context (product reality/credible trajectory, not internal shape constraining intent), Risks, deferrals, and open decisions (meaningful triggers/genuine human judgments).
- MUST carry accepted reasoning not drafting transcript; no framework report, perspective checklist, per-requirement metadata form, implementation outline.
### 3. Steward, don't quiz
- MUST BA state routing in PO register, never offload technical choices; novice goals/outcomes vs expert compressed technical terms.
### 4. Assess size, decomposition, and irreversibility
- small or standard -> after PRD review and approval continue directly into continuing-owner discovery, design, early thin-slice proof, and build under `sdlc/procedure/lifecycle/overview`; call optional specialist preparation (`architect`/`planner`) only when cross-cutting redesign, major new persistence/protocol contracts, or multi-session coordination warrants it.
- large/epic -> ground decomposition in actual source files and working siblings under the scope-and-increments gate of `sdlc/policy/definition-of-ready`, orient PO in plain register before action (`general/policy/leadership`); keep one cohesive delivery with internal compiling increments and early seam proof in `<slug>/work` when pieces share a coordinated cutover or internal increments offer equivalent proof with less overhead; ONLY when that gate grounds an inter-todo split (independently valuable shippable slices, or separating a foundational seam onto `main` first to prevent a speculative monolith) partition into grouped children under `sdlc/policy/todo-creation-discipline` (foundational children first with creation-time prerequisite ordering, live-only prerequisite preservation on later updates, verbatim constraints and origin pointer, and reconciling published or local parent pending carriers with first-revision holds where applicable; first grouped child permanently converts parent into stateless structural holder, each child carries its own prepare/work track).
- MUST for repository todos only (NEVER `kind: task`) judge in prose whether this specific todo crosses a one-way door `git revert` cannot undo (lossy/destructive data or schema change, breaking published/external contract, security/trust-boundary shift, unrecallable external side effect; `general/principle/intelligence-boundaries`); NEVER use pre-declared project area lists or code heuristics; crossing -> record irreversible classification and reason with `instrukt todo stamp` (help for exact flags; `general/policy/command-contract-read`) + state crossing, mitigation factors and rollback/recovery posture in `prd` **Risks, deferrals, and open decisions** (`general/policy/leadership`).
### 5. Write the PRD artifact
- MUST when coherent write `instrukt todo artifacts write {slug} prd <content>` per shaping structure at earned depth, inspectable horizon/consequential scope reasons, assumptions, observable outcomes without concrete proof selection.
- MUST write PRD and commit pending feature-spec material in `<slug>/work` while no workspace attempt is open; new digest requires new independent review before human approval except literal owner correction per `sdlc/policy/preparation-artifact-quality#owner-directed-literal-prd-corrections`.
### 6. PRD review and approval
- MUST once PRD written confirm it in `instrukt todo show {slug}`, dispatch independent `sdlc/procedure/lifecycle/prepare/review-prd` before human approval; reviewer works from record, never from this conversation.
- MUST reviewer read input/PRD, check product/business scope within input, rerun shaping questions for omissions, complete `prd-review-findings` report every verdict incl clean, stamp digest-bound `prd_review`.
- `needs_work` -> read `prd-review-findings`, apply validation/disposition/evidence-recording per `sdlc/procedure/lifecycle/fix-review-findings` yourself as author; retain authoring/advancement, established fixes only, preserve unaffected intent, recheck PRD/feature reflection; unsupported product intent demand -> owner not remediation; revision invalidates review.
- `approve` -> present reviewed PRD/horizon sentence/genuine human decisions; human approves/refines, refinement rewrites and reruns review; if current review says prior human approval carries (`sdlc/procedure/lifecycle/overview`), no presentation, claimant records carry and stamps `prd_approved`.
- NEVER agent reviews/approves own draft; human sole intent authority, carry records only prior decided intent.
- exact literal owner correction + explicit approval direction under policy exception -> active prepare claimant writes ONLY replacement, stamps `prd_review=approve` corrected digest, no `sdlc/procedure/lifecycle/prepare/review-prd` dispatch; if human also approves corrected PRD record `prd_approved`, advance normally.
### 7. Final step -- continue the feature route
- MUST after PRD written and review approves continue under `sdlc/procedure/lifecycle/overview`: present reviewed PRD for human approval (unclaim waiting, runner wakes on approval), advance into continuing-owner design and build (or optional specialist preparation when warranted) once approved.
### Recovery
- human returns to draft without them -> draft/review findings visible in session, human stamps `prd_approved` | refines.
- sparse/contradictory input -> BA specific gaps, targeted human questions, no invention; unresolvable gaps Open questions in PRD.
- PO contradicts standing wishes -> BA names contradiction in conversation and captures in PRD Constraints section.
- no human answers elicitation -> `input` only authorized basis, no unsupported PRD content, record gap Open question, hold via `instrukt todo update` with reason stating it and waiting on person, stop.
- related session down/flaky (1.6) -> never block on best-effort message, record `after` edge and proceed.
