---
source_sha256: fdc31f987b6d227a2956337aa779eb18cb16f76d88742e4e489889305716aa69
model: antigravity
---
- entry = active undelivered slug, approved independently reviewed and human-approved PRD (`instrukt todo artifacts read {slug} prd`), architecture exists (`instrukt todo artifacts read {slug} architecture`).
- MUST first read applicable principles listed in `sdlc` domain rendering; test approved target against current code, credible intended state, solution evidence, operational concurrency and platform defaults.
### 1. Read context
- MUST discover artifacts via `instrukt todo artifacts list {slug}` per `preparation-artifact-quality`; read `log` if present and every relevant present artifact.
- MUST before design material establish baseline from PRD and code alone: nearest existing in-system path doing same job, external systems' primitives verified in current docs (`sdlc/procedure/lifecycle/prepare/architecture`, step 1a); independently classify each datum approved outcomes touch per `sdlc/policy/state-storage` — first judging whether it earns durable persistence at all or stays in memory, logs or live transport.
- MUST read architecture delivery reasoning and cited code; discover complete `docs/` diff against merge base with canonical main (new pending snippets, companions, in-body markers, ADRs, frontmatter, `index.yaml`); compare each snippet's `--target {slug}` pending view under review to current contract.
- MUST independently walk governing-contract entry points before reading artifact's Governing contracts section, then compare (`preparation-artifact-quality`).
### 2. Verify grounding
- MUST verify cited code, events, services, scaffolds and state ownership against source; verify relied-on solution claims against authoritative prior art. Distinguish current contract, current implementation, credible intended state, inference and assumptions.
- MUST trace every material choice to approved outcome/constraint and verify target remains reachable.
- MUST verify each changed behavior, invariant, transition, validation and vocabulary decision has one bounded-context owner and correct layer within it (`sdlc/policy/domain-ownership`); other contexts use published contracts. Cross-cutting design owns relationship only.
- MUST compare every introduced, relocated or changed durable datum's placement in changed design snippets against independent step 1 classification; classify unanticipated state before reading rationale. Check loss cost, write pattern and existing store against source.
### 3. Reject undocumented divergence and unsupported invention
- MUST reject defaults divergence without stated trade-off serving approved outcome; NEVER narrow intent to fit defaults or convenient current paths. Departure from code names collision, evidence and why target warrants change.
- MUST construct governing paradigm's alternative for every structural choice before author's rationale; reject unweighed alternative, unargued rejection, or caller-visible operation outside paradigm without stating what callers wait for (`preparation-artifact-quality`, Structural decisions carry architecture review).
- MUST judge each departure from step 1 baseline as cost requiring approved-outcome justification; mechanism duplicating sufficient path/primitive = finding. Finding answered with more mechanism -> verify defended criterion in approved intent before next pass.
- MUST reject bespoke infrastructure/security lacking authoritative prior art and adopt-vs-build judgment; reject prior art adding scope -- solution evidence advises mechanisms/trade-offs.
- Critical = wrong context, duplicated consumer policy, host-as-owner, or dependency bypassing owner's contract, even in correct layer or following adjacent pattern.
- MUST reject unclassified durable state and storage breaching `sdlc/policy/state-storage` | `sdlc/policy/substrate-anchoring`. Critical = no persisted home, durable state in derived store, unwarranted persistence of transient/diagnostic/IPC state (incl. durable request receipts/queues not required by approved intent), unwarranted local outbox, pre-effect intent store, shadow mirror or additional database for external handoff. Other storage breach = Important (medium mismatch, undeclared scope, bound or transfer).
- MUST confine documentation edits to `architecture` structural design (`sdlc/procedure/lifecycle/prepare/architecture`); consequential reflection -> plan drafting; feature-spec changes -> intake, never edit intake's pending block in place.
### 4. Write complete review report
- MUST before stamping every pass write `architecture-review-findings` via `instrukt todo artifacts write {slug} architecture-review-findings <content>`; include every executed lane, arithmetic verdict and clean-pass analysis when no findings; apply shared severity schema and policy citations.
### 5. Stamp verdict
- MUST bind verdict to current architecture/report digests via `instrukt todo stamp`: `instrukt todo stamp {slug} --verdict approve --phase architecture_review` | `instrukt todo stamp {slug} --verdict needs_work --phase architecture_review`.
- MUST apply finding validity, classification, arithmetic and re-review boundaries from `sdlc/procedure/lifecycle/review`; judge architecture against evidence and target, never solely conformance or novelty. NEVER review implementation, add scope, write implementation plan or silently repair decisions owned by drafter/human.
- MUST flag ambiguous product intent as blocker, re-engage PRD before advance. Verified substrate/standing principle shows approved outcome unreachable or violating principle (`general/policy/conflict-resolution`) -> blocking finding naming compliant target and evidence (`sdlc/procedure/lifecycle/review`).
- MUST judge architecture's technical realization of clear reachable outcome against approved outcome, governing contracts and verified substrate; never block as ambiguity. Unexplained defaults divergence -> `needs_work`, never guess rationale.
