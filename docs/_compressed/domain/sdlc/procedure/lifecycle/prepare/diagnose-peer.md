---
source_sha256: 6ab67136546e701d1bed031fad85abdf7a9efecd7085aafa36893a8a74885f15
model: gemini-4-neon
---
- entry = `todo-orchestrator` | `diagnosis-driver` dispatched recorded `diagnoser` for `bug` needing root cause; `instrukt todo artifacts read {slug} input` holds symptom and discovery context. Dispatcher retains execution claim; peer independently owns investigation and every `diagnosis` revision.
### 1. Locate organic evidence
- MUST read `instrukt todo show {slug}` and `input`; locate organic trigger and evidence surface via creation record. `human_involved` = participation only; agent-added causes, remedies, numeric bounds and adjacent scope remain hypotheses.
### 2. Isolate mechanism and bound provenance
- MUST presume real defect until evidence disproves, reproduce where possible, check provenance for every bug, bisect failing path, isolate one falsifiable mechanism; label synthetic reproduction and gap from organic path.
- MUST identify failing-path files, anchor reachability on mechanism with `git log --oneline -S<symbol> -- <files>` | `-G<pattern>`; if unsettled, at most one plausible-window `git log --oneline -- <files>` scan and inspect candidate diffs. Supplied commits are candidates only.
- MUST record exactly one verdict: `Regression` = breaking commit + quoted hunk of previously working behavior; `Latent` = introducing and reachability changes + hunks; `Provenance not established` = files, range, pathspecs, `-S`/`-G` terms searched. Stop after anchor and one scan.
- MUST leave unrelated changes in named commits for separate triage (`sdlc/policy/todo-creation-discipline`).
### 3. Establish investigation boundary
- MUST record operation, applicable expected outcome under observed conditions, contract source/applicability and boundary evidence; distinguish underlying failure from reporting/handling. Include handling affecting execution, recovery or state; presentation alone sufficient only with evidence underlying outcome conforms. Shared error signature proves no shared cause.
- MUST trace back to earliest violated contract within boundary; record complete minimal causal set including enabling races, ordering or omitted handling. Shared contract root -> enumerate/classify every in-boundary producer, entry path and consumer from observations.
- MUST account for occurrences individually | evidence-supported causal groups; distinguish reproduction-supported transitions from unsupported ones for reported occurrences. Record unexplained occurrences and missing evidence.
### 4. Write auditable diagnosis
- MUST write `diagnosis` via `instrukt todo artifacts write {slug} diagnosis <content>`; separate observations from argument citing them.
- Status = `Draft` | `Settled` | `Unresolved`.
- Symptom = expected vs observed, expectation source and applicability, organic trigger, reproduction status, synthetic-to-organic gap.
- Provenance = exactly one step 2 verdict with its required evidence.
- Observations = what seen, how obtained, why inspected.
- Causal trace = each transition, supporting observations, falsifier, comparable near misses, occurrence coverage, shared-root implementation census.
- Alternatives = strongest credible rival and discriminating check actually run | reason none survives statement.
- Root cause = minimal causal set + counterfactual, no fix.
- Mechanism = failing instance + producing code shape confirmable/refutable by reading one site; if prescribed by governing design/decision record, name contract id and whether design's `Failure modes` records failure.
- Family census = at most two searches: introducing commit diff if named, one codebase search for mechanism shape. Record searches and every site as `matching` | `not matching` | `undecided`; NEVER investigate family-site reachability, likelihood or impact -- match is a lead (`sdlc/concept/defect-evidence`).
- Attack record = initially empty | pending.
- MUST when diagnosed mechanism or its remediation crosses a one-way door `git revert` cannot undo record irreversible boundary and recovery constraints inside Observations and Root cause (no fix prescription, no stamp) so driver classifies and planning carries mitigation/rollback (`general/principle/intelligence-boundaries`, `general/policy/leadership`).
### 5. Wait and revise
- MUST idle after writing until prepare driver accepts | challenges; on gap/challenge gather missing evidence, revise yourself, record challenged transition, evidence and resulting movement in Attack record.
- NEVER triage, dispatch children, interrogate own artifact, prescribe fix/verification, change production code/tests, create worktree/commit, stamp diagnosis/verdict, transition todo, drive preparation or call `instrukt todo work`.
- MUST write `Status: Unresolved` if no grounded cause, with verified observations, competing mechanisms and separating observation. Correct behavior -> record conclusion and evidence; driver owns reclassification/closure.
- MUST diagnose/report process-design gap without process change; driver owns authority escalation. Refused artifact write -> preserve refusal, report to driver; no alternate write path or claim transfer.
