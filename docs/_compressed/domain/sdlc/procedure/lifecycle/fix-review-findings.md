---
source_sha256: ae322039918e8a6f95b275f0c63f2ee10e68a2b8913bce74f23d893fcf0dbba0
model: gpt-6.2-sol
---
- scope = all lifecycle review phases, artifact-agnostic adjudication and convergence within frozen scope; dispatch names findings and target.
- targets = `prd-review-findings` -> `prd`; `architecture-review-findings` -> `architecture`; `plan-review-findings` -> `implementation-plan`; `review-findings` -> code in worktree; legacy `requirements-review-findings` -> `requirements`; current feature preparation PRD per `sdlc/procedure/lifecycle/overview`.
- `todo-orchestrator` = routes remediation to owner; build review target code in `<slug>/work`; upstream artifact invalidation goes back to orchestrator for owning preparation role, never builder altering approved scope.
- MUST first check prepare narrative finding against record-drift exception in `sdlc/policy/definition-of-done-lanes` (Bug-fix review lane); all 3 conditions -> `log` entry not kickback, verdict should already reflect before dispatch.
- preconditions = named findings exist with non-`APPROVE` verdict; target exists (artifact | worktree files).
## Steps
- 1. MUST read `instrukt todo artifacts read {slug} {findings_artifact_name}`; extract Requirement-Violation, Critical, Important; finding = adversarial claim not instruction; first audit disclosed `Method:` admissibility (documentary: direct source/document comparison; defect: `sdlc/concept/defect-evidence`, observed occurrences, ordinary-use and deliberate-misuse paths); independently establish citation, applicability, causal contradiction, frozen scope fit, every premise vs current substrate.
- MUST dispose every finding -- disposition required does not confer truth/design authority; NEVER remediate/respond to investigation lead or let it enlarge work.
- MUST before further remediation of already remediated work compare earlier finding, disposition and answering change; repeated failure same invariant -> re-derive affected unit not patch again (`sdlc/procedure/lifecycle/review`); grounded defect in continuation -> `todo-orchestrator` owns continuation under same contract.
- 2. MUST record exactly one disposition (fix | reject | kick back) per finding in findings artifact before editing/remediation.
- fix = applicable cited clause, admissible disclosed `Method:` (defects satisfy `sdlc/concept/defect-evidence`), established contradiction, closure within frozen scope; cite governing clause and independent source observation establishing applicability/contradiction, not reviewer assertion (`sdlc/procedure/lifecycle/review`).
- MUST reject missing/inadmissible `Method:`, unestablished clause, refuted premise, enlarged horizon (new functionality, instrumentation, subsystems or scope beyond frozen denominator, invalid per `sdlc/policy/definition-of-done-lanes`); record evidence; rejection stands until reviewer overturns on changed substrate/material new evidence (`sdlc/procedure/lifecycle/review`).
- MUST fix valid omission of required reflection, verification or gate on authorized work -- within scope.
- MUST kick back only valid finding whose resolution changes upstream lifecycle phase's owned contract (work -> prepared artifact -> Prepare); destination phase never person; proposal cannot create boundary.
- complete remediation = all-rejections pass (zero target edits, grounded dispositions) | prune repeatedly failing mechanism if simpler policy-compliant boundary fulfills all approved criteria and eliminates interaction (prune-before-patch `sdlc/procedure/lifecycle/review`); return to review.
- MUST for each fix understand issue/location, minimally satisfy independently validated invariant; removal/narrowing before addition; remove unnecessary mechanism rather than harden it; compare added volume with finding before committing -- excess = expansion.
- NEVER take closure wording as design/authority or incorporate reviewer/own conjecture; added mechanism justified by authorized intent | principle applied to verified substrate.
- MUST verify after each fix: lint at commit gate, tests only per project contract (`sdlc/policy/testing`).
- MUST commit one code fix per issue; artifact targets persist via `instrukt todo artifacts write {slug} {target_artifact_name} "<content>"`.
- 3. MUST update "Dispositions" with fix change + commit hash/artifact version | rejection grounded reason + source | kickback destination phase + unresolved issue; persist `instrukt todo artifacts write {slug} {findings_artifact_name} "<content>"`.
- 4. NEVER change verdict or producer-write `APPROVE`; dispositions = remediation evidence; continuing reviewer re-evaluates, updates report, stamps arithmetic verdict.
- 5. MUST commit all changed worktree files when target files changed (all edited files belong to task); no empty commit for evidence-only rejection.
- 6. MUST stamp code remediation including evidence-only pass `instrukt todo stamp {slug} --build-complete`; non-code prepare fixes use dispatch-named verdict/artifact stamp.
- 7. MUST report FIX COMPLETE in session output; reviewer reads dispositions/commits; message no other session; precisely address findings, never improve adjacent code.
- outputs = updated target for fixes/pruning, unchanged on evidence-only rejection; updated findings "Dispositions" with producer evidence and reviewer-owned verdict.
## Recovery
- blocked fix -> document blocker in findings and request guidance.
- regression from fix -> document in findings, continue next issue.
- ambiguous finding/closure -> do not interpret/remediate, return to review for clarification/reclassification; lead stays outside remediation.
