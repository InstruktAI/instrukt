---
source_sha256: 29804bf9154bbcc3612240e5062d212a7d89896d784494300247786e0bf57d3d
model: gemini-4-neon
---
- goal = trustworthy minimal `prd` product contract honoring existing ownership boundaries; judge whether verified human authorization covers it (attended intake or carried `prd_approved`) or is still owed before `prd_approved` is recorded; audit authority, feasibility premises, standing principles, retained reasoning; independently probe supported omissions; architecture decomposition, implementation mechanism, concrete proof downstream.
- preconditions = `feature` todo, drafted `prd`, current digest not yet recorded as `prd_approved`, independent dispatch from drafting context.
### Configured runtime operations
- MUST apply configured action values to identified assignment/session.
<!-- @config: runtime.read_thread -->
## 1. Ground
- MUST establish independent baseline BEFORE judging draft claims: discover artifacts, read `input` and relevant `log`/deferral material, walk governing contracts (`homes` when present, owning bounded-context specs, nearest working sibling) to see what system already owns and what gap remains; then read drafted `prd` and pending feature-spec snippets/scenarios in `<slug>/work` (`git diff` under `docs/project/spec/feature/` and `--target {slug}` pending view vs current contract).
- MUST use `input` as behavioral scope basis (`sdlc/policy/todo-creation-discipline`); when attended intake recorded material intent refinement in `input`, verify that newly recorded delta once against authorizing conversation named in record (unchanged intent -> unchanged `input`, no repeated entry comparison); concrete contradiction/unresolved human-owned choice -> publishable finding, conversation content stays in runtime per same policy, `todo-owner` returns to authorizing conversation (`general/policy/human-contract`).
- NEVER treat intent fidelity as factual/quantitative soundness or exemption from principles (`general/policy/human-contract`, `general/policy/grounding`, `general/policy/conflict-resolution`).
- MUST verify checkable premises against substrate, reject self-inflicted failure modes left under Risks (`sdlc/policy/preparation-artifact-quality`); distinguish current observable behavior, credible intended state, implementation detail, prior art, assumptions.
## 2. Re-run shaping from evidence, not draft answers
- MUST ask what outcome work authorized to change; what product outcome/constraints authority supports; against current system/credible intended state what must change for better target to survive; how world observably differs on achievement.
## 3. Product contract
- MUST ensure explicit authorized horizon consistent with source intent.
- MUST every consequential product/business detail be carried by input; if another admissible realization (`sdlc/policy/preparation-artifact-quality`) satisfies input while omitting/varying detail, unspecified -> cannot enter as decided scope; stated rationale (incl follows from outcome) never substitutes for authority.
- MUST each consequential inclusion carried by input and each exclusion justify belonging here on inspectable premise/named assumption.
- MUST verify every pending feature-spec scenario authored at intake derives strictly from authorized `input` and `prd` outcomes (no unrequested user goals, no scope inflation beyond PRD, no implementation mechanism baked into behavioral outcomes -- `sdlc/policy/testing`).
- MUST verify ownership boundaries and minimal specification (`sdlc/policy/preparation-artifact-quality`): PRD specifies only observable change this delivery owns, states request/supply/response at existing boundaries while citing owning contract for owner-supplied behavior; every requirement earns place through authorized outcome otherwise unsatisfied; elsewhere-owned capabilities, duplicated policies or unrequested fallback/transport chains = findings.
- MUST present slice coherent for project scale/phase; future concern only if constrains today's choice or meaningful deferral trigger.
- MUST observable outcomes complete, mechanism-free; human-owned judgments settled before drafting (not invented, hidden or parked in unresolved PRD decision list); unratified agent default promoted to decided scope or genuinely unresolved human-owned choice left hanging in PRD = blocking finding.
## 4. Compare independent shaping with PRD
- MUST treat plausible omission as finding only when existing authority entails it; desirable addition requiring new product/business judgment = open human decision, not missing requirement.
- MUST adjacent context deficiency -> dependency | separately scoped proposal | human-owned boundary decision, never requirement to absorb adjacent behavior.
- NEVER demand discarded-idea ledger or reconstruct drafting transcript; retained choices justify themselves, independent re-derivation covers omissions.
- MUST for repository todos independently judge whether PRD outcome crosses a one-way door `git revert` cannot undo (`general/principle/intelligence-boundaries`); missing or contradicted classification -> record/revise irreversibility classification and evidence directly via `instrukt todo stamp` (help for exact flags; no PRD edit; `general/policy/command-contract-read`); classified PRD omitting one-way door, mitigation factors or rollback/recovery posture -> finding (`general/policy/leadership`).
## 5. Separation
- MUST write findings citing violated preparation contract and what intake must reconsider; never rewrite PRD, decide product intent or convert evidence to requirements.
## 6. Authorization and approval carry
- MUST record `## Authorization and approval carry` on every pass (not finding, not verdict input), distinguishing three states:
  1. `verified prior human authorization`: locate authorizing conversation from `input` amendment provenance, `log` or todo's recorded `todo-owner` session in `instrukt todo show {slug}` and read relevant turns directly via `runtime.read_thread`; attended intake human settled all consequential choices and explicitly released execution in that verified authorizing conversation, PRD + pending feature-spec add no unratified default/widened exposure/scope -> name authorizing session, `todo-owner` may record `prd_approved` directly without re-asking human.
  2. `carries` | `returns to the approval gate`: when earlier `approved_digest` exists (`instrukt todo show {slug}`), compare `instrukt todo artifacts diff {slug} prd <approved-digest> <current-digest>` under `sdlc/procedure/lifecycle/overview`; state carry ground per change or why returns; uncertain change returns; carry preserves attribution/evidence.
  3. `awaiting human authorization`: faithful to `input` and technically sound, but no verified human intake release or valid carry covers drafted scope yet (unattended draft, newly surfaced human-owned trade-off, uncertain carry) -> `todo-owner` presents reviewed PRD for human approval before recording `prd_approved`.
## 7. Report and stamp
- MUST write complete `prd-review-findings` every pass incl clean, all review sections, `## Authorization and approval carry` conclusion and verdict; apply finding validity, citation, severity and arithmetic of `sdlc/procedure/lifecycle/review`.
- MUST stamp `needs_work` | `approve` for `prd_review`, binding current PRD + report digests; `todo-owner` reads updated factual ledger, handles `needs_work` as PRD author, and on `approve` records `prd_approved` directly (verified prior human authorization or `carries`) or presents reviewed PRD for approval (`awaiting human authorization`).
- NEVER edit PRD/downstream artifacts; semantic outcome not ritual; recommendations never product authority.
## Recovery
- MUST insufficient source intent -> record unresolved human-owned decision, never invent; authorized outcome omitted/contradicted = finding under shared validity rules; optional proposal needing fresh judgment = open decision not finding; shared verdict arithmetic.
- MUST desirable omission in another bounded context/needs boundary redraw -> record ownership, not current PRD requirement.
- MUST mechanism-prescribing PRD -> intake for outcome-shaped rewrite, never solve mechanism in review.
- MUST unavailable relevant product/domain truth -> report grounding blocker, never approve from general knowledge alone.
