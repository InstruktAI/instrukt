---
source_sha256: 8744c30ebbdb79cf53a8a247dfcc105492cd9decf3862de8f4c2e49156093d63
model: gpt-6.2-astra
---
- scope = non-SDLC task route of `instrukt todo work {slug}`; `kind=task`, `input` present, `todo-orchestrator` routes drafting/refinement. No PRD, architecture, implementation-plan or reviewer verdict.
- MUST as `task-preparer` run worktree-less child (`instrukt todo attempt` / `bind` without worktree/branch/base flags); NEVER author repo files/commits, execute task, create other todos or self-authorize. Use `instrukt <command> -h` for individual commands.
- runtime conversation read = <!-- @config: runtime.read_thread -->
- runtime peer messaging = <!-- @config: runtime.message_peer -->
### 0. Audit handoff
- MUST read `instrukt todo show {slug}`, versioned intent `input`, and `log` if present; prerequisite undelivered or active hold -> preserve state, stop before drafting.
- MUST unless orchestrator cleared preparation-entry audit on current input version (initial, unchanged after unresolved stop, materially revised), apply `sdlc/policy/todo-creation-discipline` before drafting; compare human-lineage input read-only to authorizing conversation using `runtime.read_thread` and `runtime.message_peer`.
- MUST establish action boundary, result, recipient, timing from input, logical necessities and authoritative constraints. Limit another reasonable compliant execution could omit/vary = unspecified; exclude or explicitly present for human authorization decision.
### 1. Read input
- MUST read `instrukt todo artifacts read {slug} input` as intent to interpret; use verified boundary where Step 0 applies. Sparse -> surface gap, ask one direct question; unsupported agent additions -> surface mismatch, await human-owned boundary.
### 2. Reject repo work
- MUST check `sdlc/spec/todo-kind-task`; required file modification or commit -> stop without plan, report misclassification to human naming implied repo work, recommend `instrukt todo update {slug} --kind <change|feature|bug>`.
### 3. Check obvious duplicate
- MUST scan `instrukt todo list` shallowly per `sdlc/spec/todo-kind-task`; plausible match -> stop before drafting, surface to human, no deeper reconciliation.
### 4. Interpret into task-plan
- MUST draft standalone repeatable `task-plan` for every firing: intent line ("I read your request as ..."), operations, requested result handoff if any (what and where, tool-supported destination/output artifact), whether run reports `log`. Run agent owns how; human questions in run session thread, never promise external messaging.
### 5. Write task-plan
- MUST write `instrukt todo artifacts write {slug} task-plan "..."`; versioned intent remains separate.
### 6. Request human authorization
- MUST inspect `instrukt todo show {slug}`; dispatched child -> `instrukt todo stamp {slug} --role-complete`, report drafted plan to `todo-orchestrator`; direct orchestrator -> present plan, ask in own thread, release claim while pending (`instrukt todo update {slug} --unclaim`).
- MUST obtain human authorization for every plan; record `instrukt todo stamp {slug} --task-approved --by human [--session <runtime:id>]`; GitHub approvals arrive by pull. Bind `task_plan.digest` via `task_approved.target_digest`, retain `task_approved.by`; writing never authorizes.
- MUST if scheduling requested retain input timing on record via `instrukt todo update {slug} --schedule <value>`: ISO-8601 instant | `cron:<minute hour day month weekday>`. Runner owns due-time/missed-run decisions; scheduling never authorizes.
- MUST on revised intent rewrite plan and seek human authorization again; changed plan invalidates prior binding; materially revised human-lineage input gets one fresh entry comparison.
### 7. Hand off to runner
- runner dispatch = current plan and authorization stamp on record, claim released, authorized, unheld, pickup-eligible, due and dependency gate satisfied -> automatic `sdlc/procedure/lifecycle/task/run-task`.
