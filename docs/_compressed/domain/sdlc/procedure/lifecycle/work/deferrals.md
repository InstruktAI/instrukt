---
source_sha256: 5db6db932a04b3fa2e1806c218884e90a96dc55fdaea497bc9d52d1f898b7884
model: gpt-6.3-astra
---
- scope = every out-of-scope build entry and live-verification addition (`sdlc/procedure/lifecycle/work/verify`); requires existing unprocessed deferrals artifact. Missing -> stop, report, never stamp.
- MUST 1. Read `instrukt todo artifacts read {slug} deferrals`, including `Pre-existing Observations` appended from `verification-findings`.
- entry = naming heading; `Kind` = `deferred-task` (undelivered plan task) | `ratchet-candidate` (unperformed structural deepening) | `observation` (possible out-of-scope defect seen in build/live verification); `What` = task, deepening or what seen and where; `Basis` = why outside build or how noticed. Entry proposes no outcome.
- MUST 2. Decide every entry by content even if `Kind` absent or outcome proposed; label guides attention only, proposal carries no weight. Defect claim | proposed defense -> observation regardless of label.
- MUST apply `sdlc/policy/todo-creation-discipline` to deferred task/ratchet candidate: warranted independent work -> follow `instrukt todo create` questions for independent todo; otherwise close. Add `--after {slug}` only for genuine technical dependency.
- NEVER attach deferred follow-up via `--group {slug}` -- grouping strips parent lifecycle state, reserved for planner's prepare-phase split of oversized plan into children.
- MUST ground every filing/creation yourself; recorded observation = search lead only. Cite required occurrence | dangerous path: defect -> new todo through `general/procedure/bug-reporting` as `<new_slug>` with evidence in `input`; defense -> file as work it is with same evidence. Otherwise close.
- MUST 3. Record disposition of every entry in todo's `log`: created/filed slug | reason closed.
- MUST 4. Confirm shared todo worktree clean at captured todo head -> `instrukt todo stamp {slug} --deferrals-processed`.
- MUST 5. Confirm dispositions and stamp in record -- stamp binds current artifact in same record transaction without branch advancement; record writes reflected to GitHub require no repository commit.
