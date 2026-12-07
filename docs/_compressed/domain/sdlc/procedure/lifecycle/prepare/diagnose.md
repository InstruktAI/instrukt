---
source_sha256: 3055c8c05fae11fdb2a3f0a4eb71f1845acc08dfef44250051eb9504b308c1c0
model: gemini-4-neon
---
- entry = `kind == bug`, non-obvious cause routed by `todo-orchestrator`, symptom and discovery context in `instrukt todo artifacts read {slug} input`; absent current settled stamp = mid-exchange.
- `diagnosis` = symptom, reproduction, avenues walked, re-verifiable observations and mechanism tracing wrong behavior to specific code originating bad value/state; investigation and conclusion have one author.
- MUST establish verified cause before planning/writing fix; driver owns triage, dispatch, interrogation and stamps only; peer owns investigation and all revisions; `sdlc/procedure/lifecycle/prepare/diagnose-peer` alone owns artifact schema.
- NEVER investigate in parallel, settle own frame, open worktree, write production code, commit or prescribe fix/verification approach; planner derives remedy, builder implements during `sdlc/procedure/lifecycle/work/build`.
- MUST apply configured actions to identified assignment and session.
<!-- @config: runtime.dispatch -->
<!-- @config: runtime.inspect_thread -->
<!-- @config: runtime.message_child -->
<!-- @config: runtime.message_peer -->
<!-- @config: runtime.read_thread -->
<!-- @config: runtime.finish_thread -->

### 1. Triage before dispatch
- MUST read own symptom, run `instrukt todo list`, filter in-flight `bug` todos, read related candidates' `input`; judge twins by same root symptom (error signature/failing surface), never string match or shared file/area alone.
- MUST first confirm occurrence or dangerous path cited in `input` and creation record under `sdlc/policy/todo-creation-discipline`; evidence holds -> continue; missing/failed evidence -> retire with reason in `log`; human's own request for fix exempt, acknowledgement of agent report insufficient.
- retirement here = no peer; run `instrukt todo remove {slug}`, confirm outcome, complete handoff and all record writes then finish withdrawn orchestrator thread via `runtime.finish_thread` under `sdlc/policy/todo-creation-discipline`.
- MUST retain further advanced twin (has `diagnosis` or live peer); both fresh -> earliest-created then lexically-first slug. Non-survivor compares inputs before removal; only if confident discovery context genuinely adds information, message survivor's active session once via configured message instruction, substance only; otherwise silence. Retire naming survivor in reason.
- MUST confirm expected behavior, accepted limit or already-fixed signal against `input`, current contracts and targeted evidence; confirmed -> evidence in `log`, retire; insufficient confidence -> retain and dispatch; no suppression ledger.
- MUST re-derive observable wrong behavior from evidence for solution/missing-capability input; brief symptom; embedded suggestion has no diagnosis or planning authority (`sdlc/policy/process-change-authority`).
- MUST test reporter's auditable account under 1a before dispatch; otherwise proceed to 2.

### 1a. Settle reporter's evidenced cause
- MUST require all five: other session authored account distinct from observations in `input`; each transition has third-party-openable observation/source address and falsifier; every occurrence explained including shared-contract producers/entry paths/consumers; strongest rival and recorded separating observation; evidenced provenance verdict and stated unknowns.
- MUST open cited sources; only if every transition, occurrence and rival confirmed without own investigation, transcribe account and references into `diagnosis` unchanged in substance, record opened source and result per transition and why further discovery adds nothing, stamp `--diagnosis-settled` per 4 then inspect `instrukt todo show {slug}`.
- MUST dispatch on gap, contradictory source, surviving rival or need to investigate; confidence, proposed fix and bare pointers insufficient. Same plan-review settlement standard (`sdlc/procedure/lifecycle/prepare/review-plan`).

### 2. Dispatch peer
- MUST reserve one diagnoser attempt via `instrukt todo attempt`, delegate returned assignment natively per configured instruction, record native child id with `todo bind` before peer records work; driver retains execution claim across revisions.
- MUST use procedure role mapping in `~/.instrukt/agents.yaml`, per-task overrides first, exhaust each ready profile's tier chain before next; retry another entry only after proven pre-creation rejection, retain attempt on ambiguous start; exhaustion = anomaly.
- MUST record/reuse peer session id with configured inspection/message instructions, read conversation as needed; never redispatch for silence. Brief only symptom, evidence and creation context, never suspected mechanism or candidate commits -- independent frame.

### 3. Interrogate written mechanism in order
- MUST 1. target weakest/largest causal jump.
- MUST 2. ask which observation proves transition and what it rules out; compatibility insufficient.
- MUST 3. challenge origin vs upstream cause at system boundary, apply operation-outcome vs failure-handling distinction (`sdlc/procedure/lifecycle/prepare/diagnose-peer`), test contract applicability to conditions and occurrence coverage.
- MUST 4. challenge shared-contract horizontal coverage with evidence for each producer, entry path and consumer; unexplained sibling prevents settlement.
- MUST 5. request strongest rival and separating observation, or reason alternatives empty.
- MUST 6. return named gaps to peer to gather evidence; never investigate for peer.
- MUST 7. leave pen with peer for every revision; never press own mechanism through peer.
- MUST interrogate each answer as next claim, including evidenced peer challenge to question/boundary; challenge circularity, restatement or plausibility until every inference and observation's provenance independently auditable. Existing evidence may answer; state repeatability limits for irreproducible incidents. Lifecycle authority never decides argument.

### 4. Settle and advance
- MUST read three conditions from artifact (1a: confirmation record): every transition evidenced, strongest rival no longer explains observations, discrepancy explained across all reported occurrences. Exclude only with evidence occurrence lacks discrepancy; missing observation/outside proposed chain insufficient.
- MUST after peer completes challenged revision and releases own attempt, driver runs `instrukt todo stamp {slug} --diagnosis-settled` then checks ledger via `instrukt todo show {slug}`; stamp binds current digest, revision requires resettlement. Planner derives fix; plan reviewer retests cause and derivation.
- NEVER settle likely cause, located symptom, persuasive prose, exhaustion or agreement by standing; unmet conditions -> unresolved recovery.
- MUST before advancing a settled repository bug/incident diagnosis judge in prose whether removing the cause or repairing affected state crosses a one-way door `git revert` cannot undo (lossy data repair, irreversible migration, breaking published contract, trust-boundary shift, unrecallable external effect; `general/principle/intelligence-boundaries`); crossing -> record irreversible classification and one-way-door reason via `instrukt todo stamp` (help for exact flags; `general/policy/command-contract-read`) so planning/review require mitigation and rollback analysis (`general/policy/leadership`).

### Pre-completion checklist
- MUST locate earliest violated contract inside stated boundary and explain comparable non-failing cases; evidence-backed census of all shared-contract implementations.
- MUST state mechanism decidable at one site; family census records two searches, every site matching/not matching/undecided; return reachability investigations or searches beyond two to peer to cut back (`sdlc/procedure/lifecycle/prepare/diagnose-peer`).
- MUST check transition observations/falsifiers/auditability, reproduction or instability reason, synthetic label and organic gap; separate observation from interpretation, mark superseded entries instead of deleting.
- MUST record strongest credible rival, executed separating check and result or reason none; record minimal causal set and counterfactual.
- provenance = Regression: named commit and diff hunk | Latent: introducing and reachability changes | Provenance not established: files, range, search terms actually covered. Record sibling damage for separate triage (`sdlc/policy/todo-creation-discipline`).
- MUST check peer principal every version (1a: driver transcriber, reporter account and sources named), Attack record of challenged transitions and resolving evidence, truthful Status and current settled stamp.

### Recovery
- MUST if no mechanism grounds or any settlement condition unmet, peer records verified facts, contested positions (both if persistently evidenced), separating observation and Status `Unresolved` in `diagnosis`; technical result stays with agent owner under `general/policy/human-contract`.
- MUST apply actionable-continuation/retirement rules of `sdlc/policy/todo-creation-discipline` before hold; justified hold -> record specific next contribution, owner, release condition and evidence; `instrukt todo stamp {slug} --diagnosis-unresolved --reason "<condition and next contribution>"` records audited `diagnosis_unresolved` without settlement. No actionable continuation -> preserve diagnosis, retire via governing cleanup/removal; no identical redispatch.
- MUST on satisfied hold driver records new evidence then `instrukt todo update {slug} --release`; peer retains revisions, same settlement standard. Closed human-lane decision -> ask in its thread for specific input under `general/policy/human-contract`; unresolved positions and recovery evidence in diagnosis only, no substitute approval artifact.
- MUST if behavior correct, peer records in diagnosis and reports; driver records evidenced classification and closes/reclassifies.
- MUST write/settle grounded process-design gap even if remedy changes process contract; bug may correct within authorized symptom and causal scope (`sdlc/policy/process-change-authority`).
- MUST for prescribed mechanism name governing contract and whether design's `Failure modes` records failure (`sdlc/procedure/lifecycle/prepare/diagnose-peer`, Mechanism); challenge both. Repeat -> remedy reopens decision (`sdlc/policy/preparation-artifact-quality`, Structural decisions carry architecture review); prepare session records failure in design when plan reflects documentation.
