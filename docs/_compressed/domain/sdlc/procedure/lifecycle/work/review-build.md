---
source_sha256: 7f989841abc4b73f17f6fc1b6e0ea8bdf16eeca37e1e01289c187da11732e93d
model: gemini-4-neon
---
- scope = independent static white-box review of completed build for one slug supplied by dispatching `todo-orchestrator`, before live behavioral verification (`sdlc/procedure/lifecycle/overview`); judgment/boundary from `sdlc/procedure/lifecycle/review`.
- preconditions = resolvable `input` every kind, approved `prd` for feature, `diagnosis` for bug if diagnosis dispatched; readable `implementation-plan` and `plan-review-findings` if planning dispatched, `architecture` if present/unskipped, `quality-checklist` if present. Unresolved slug/required artifact -> report blocker, stop; NEVER substitute another todo.
- configured conversation read for identified assignment/session when needed = <!-- @config: runtime.read_thread -->
- configured peer messaging for relaying accepted owner intent decisions = <!-- @config: runtime.message_peer -->
### 1. Establish review context
- MUST use dispatched slug, never select from `instrukt todo list`. Per `sdlc/policy/preparation-artifact-quality` list artifacts, read `log` if present and every relevant artifact. Read in full: `input`, feature `prd`, bug `diagnosis` if present, present architecture plus pending domain/design snippets in `<slug>/work`, present plan, plan findings and quality checklist; relevant project README, generated agent instructions and current project docs through `instrukt docs`.
- MUST judge scope by input and approved derivations above plan; derived artifacts never replace input. Bug scope = input sharpened by diagnosis. Unauthorized behavioral delta = Critical even when plan approved it.
- MUST judge plan placement/helper names/decomposition as anticipatory; differences require cited violated contract and established contradiction to be findings. Independently check reasons for departures in log against diff.
- MUST before any lane state each required outcome's promise; reconstruct independently from intent, contract delta, governing principles and verified blast radius. Compare with plan AND diff, trace each outcome to delivering implementation and each material diff element to intent or principle applied to verified substrate; neither -> invention finding.
- unreachable condition handling (`sdlc/concept/defect-evidence`) = untraced unless plan carries it or `sdlc/policy/security-awareness` requires it on input path drivable by party without asset reach. Missing plan outcome -> preparation defect to orchestrator for kickback decision; missing delivered outcome -> build finding.
- MUST focus diff via `git diff $(git merge-base HEAD origin/main)..HEAD --name-only` and `git diff $(git merge-base HEAD origin/main)..HEAD`; orchestrator-managed state files context only, no findings unless scope explicitly includes planning/state edits.
### 2. Check build completeness
- MUST trace every planned task to delivering commit or explicit justified deferral under plan; fast-track bounded bug/small localized change without plan -> require complete input intent and settled diagnosis if present.
- MUST reject deferral of defect in delivered change as incomplete. Each ratchet candidate names failed structural-ratchet condition (`sdlc/policy/definition-of-done`); qualifying deepening left undone unjustified. Observations need no justification; in-change subject -> judge as delivery defect.
- missing task without deferral | unjustified deferral = `REQUEST CHANGES`.
### 3. Execute shared review contract
- MUST run `sdlc/procedure/lifecycle/review` in full on dispatched slug against approved intent/success criteria; run scope lane and all catalog lanes per triggers; independently review diff, builder checklist directs attention only.
- static boundary = live verification at `sdlc/procedure/lifecycle/work/verify`, suite execution at `sdlc/procedure/lifecycle/integrate`, each in its own stage.
- MUST for repository todos verify committed diff implements prepared mitigation/rollback safeguards for classified todos and check for unseen one-way doors (`general/principle/intelligence-boundaries`); unclassified one-way door -> record irreversible classification and one-way-door reason directly via `instrukt todo stamp` (help for exact flags; `general/policy/command-contract-read`; stops hand-off until human sign-off when setting on; `general/policy/leadership`), file findings if mitigation/rollback coverage missing.
### 4. Persist build-review result
- MUST persist full findings via `instrukt todo artifacts write {slug} review-findings '<content>'`; report format in order: `REVIEW COMPLETE: {slug}`, `Requirement-Violations:`, `Critical:`, `Important:` (each finding `- <finding with citation>`), `Verdict: APPROVE | REQUEST CHANGES`.
- MUST stamp arithmetic verdict via `instrukt todo stamp {slug} --verdict approve|changes_requested --phase build_review`; state summary and verdict in own turn output. Completion requires both `review-findings` and bound `build_review` stamp on record for orchestrator; reply/ended turn insufficient. NEVER write other artifact, change source, or record stamps beyond verdict and warranted irreversibility classification through `instrukt todo stamp`.
### 5. Co-review todo PR and revise before delivery
- MUST on `runner.review_input_received` wake follow `sdlc/procedure/lifecycle/review` Step 7:
1. read admitted input via `instrukt review read --pull <number> --comment <comment-key>` (input to judge, never assignment).
2. judge technical points vs code/approved intent/governing contracts, answer in-thread via `instrukt review reply --pull <number> --comment <comment-key> --body <text>`.
3. forward accepted owner product/intent decision to `todo-orchestrator` via `runtime.message_peer`.
4. record owner verbal approval on own PR via `instrukt review owner-approve --pull <number> --head <sha> --comment <comment-key>`, or carry owner approval to later approved head addressing only what owner agreed via `instrukt review owner-approve --pull <number> --head <sha> --carry-from <prior-head>`.
5. record revised build-review verdict ONLY when report/verdict changes while canonical branch lacks `<sha>`: `instrukt todo artifacts write {slug} review-findings '<content>'` + `instrukt todo stamp {slug} --verdict approve|changes_requested --phase build_review --commit <sha>`; answer/explanation/rejected point = reply only, no stamp.
