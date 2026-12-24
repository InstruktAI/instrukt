---
source_sha256: 847ffe94da176e5f392571cfdb1cb74c1170451f849ffdccad6b22762fbf19f0
model: claude-opus-5-6
---
- scope = non-SDLC task route of `instrukt todo work {slug}`; `kind=task`, `input` present, `todo-owner` routes drafting/refinement. No PRD, architecture, implementation-plan or reviewer verdict.
- MUST as `task-preparer` run worktree-less child (`instrukt todo attempt` / `bind` without worktree/branch/base flags); NEVER author repo files/commits, execute task during preparation, create other todos or self-authorize. Use `instrukt <command> -h` for individual commands.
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
- MUST draft standalone repeatable `task-plan` for every firing: intent line ("I read your request as ..."), operations, requested result handoff if any (what and where, tool-supported destination/output artifact), whether run reports `log`. You own how at execution; human questions in this conversation, never promise external messaging.
### 5. Record timing and write task-plan
- MUST before releasing preparation retain requested timing via `instrukt todo update {slug} --schedule <value>`: ISO-8601 instant | `cron:<minute hour day month weekday>`; ordinary one-off unscheduled, NEVER add schedule for pickup.
- MUST personally write `instrukt todo artifacts write {slug} task-plan "..."`; versioned intent remains separate.
### 6. Request human authorization
- MUST inspect `instrukt todo show {slug}`; dispatched child -> `instrukt todo stamp {slug} --role-complete`, report drafted plan to `todo-owner`; direct orchestrator -> present plan, ask in own thread, release claim while pending (`instrukt todo update {slug} --unclaim`).
- MUST obtain human authorization for every plan (no separate reviewer verdict): in local human conversation (outside GitHub-mention turn) record human authorization of task plan, with originating conversation session when known, via `instrukt todo stamp` (help for exact flags), reason = human's approving words quoted verbatim with timestamp of their message; in `[GitHub Mention]` turn (`system/policy/message-identity-headers`) verify `owners_only=true` and current `task-plan` digest, record `instrukt todo stamp {slug} --task-approved --github-comment <comment-key> [--digest <prefix>] [--comment-digest <prefix>]` | `--request-changes task --github-comment <comment-key> [--digest <prefix>] [--comment-digest <prefix>]` (NEVER `--by human`; on post-delivery edit or undelivered cited comment refusal re-read printed current admitted text(s) and re-run with `--comment-digest <prefix>` only if still stating decision), answer via `instrukt todo reply {slug} --comment <comment-key> --body "<reply>"`; stale/non-owner -> record nothing and reply on GitHub. Bind `task_plan.digest` via `task_approved.target_digest`, retain `task_approved.by`; writing never authorizes.
- MUST on revised intent rewrite plan and seek human authorization again; changed plan invalidates prior binding; materially revised human-lineage input gets one fresh entry comparison.
### 7. Wait for pickup
- MAY settle; child completion releases attempt only. Approval and all prerequisite deliveries in either order; runner applies holds, pickup controls, optional timing and missed-run policy, wakes same writer first eligible run and every recurrence. NEVER repeat approval just for waiting.
- MUST on eligible runner occurrence addressed to you as plan writer skip drafting, follow `sdlc/procedure/lifecycle/task/run-task` here; original session lost -> surface interruption for recovery, NEVER substitute executor.
