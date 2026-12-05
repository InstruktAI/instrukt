---
source_sha256: 66831a1f8b1d6c413ba72798b79e75b6837824d92d7a13fb6c8c23d2df1b0ff1
model: gpt-6.2-astra
---
- scope = every out-of-scope build entry and live-verification addition (`sdlc/procedure/lifecycle/work/verify`); requires existing unprocessed deferrals artifact. Missing -> stop, report, never stamp.
- MUST 1. Read `instrukt todo artifacts read {slug} deferrals`, including `Pre-existing Observations` appended from `verification-findings`.
- entry = naming heading; `Kind` = `deferred-task` (undelivered plan task) | `ratchet-candidate` (unperformed structural deepening) | `observation` (possible out-of-scope defect seen in build/live verification); `What` = task, deepening or what seen and where; `Basis` = why outside build or how noticed. Entry proposes no outcome.
- MUST 2. Decide every entry by content even if `Kind` absent or outcome proposed; label guides attention only, proposal carries no weight. Defect claim | proposed defense -> observation regardless of label.
- MUST apply `sdlc/policy/todo-creation-discipline` to deferred task/ratchet candidate: warranted independent work -> `instrukt todo create <new_slug> '<content>' --kind <kind> --approved`; otherwise close. Add `--after {slug}` only for genuine technical dependency.
- NEVER attach deferred follow-up via `--group {slug}` -- grouping strips parent lifecycle state, reserved for planner's prepare-phase split of oversized plan into children.
- MUST ground every filing/creation yourself; recorded observation = search lead only. Cite required occurrence | dangerous path: defect -> new todo through `general/procedure/bug-reporting` as `<new_slug>` with evidence in `input`; defense -> file as work it is with same evidence. Otherwise close.
- MUST 3. Record disposition of every entry in todo's `log`: created/filed slug | reason closed.
- MUST 4. Confirm shared todo worktree clean at captured todo head -> `instrukt todo stamp {slug} --deferrals-processed`.
- MUST 5. Confirm dispositions, stamp and release in record, report summary -- stamp binds current artifact and releases this deferrer attempt in same record transaction without branch advancement; record writes reflected to GitHub require no repository commit.
