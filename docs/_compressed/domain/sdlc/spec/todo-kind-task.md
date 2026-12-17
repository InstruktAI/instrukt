---
source_sha256: d3c164a54a5f6615c2e60f5afe560e867da373b8661d3b045ccb9f7c7a536fc8
model: gpt-6.3-astra
---
- `task` = one of four canonical todo kinds; pure external side effects under durable human-authorized `task-plan`, outside SDLC (no PRD, architecture, implementation-plan or reviewer verdict).
- MUST record requested outcome in every task's `input` artifact -> `sdlc/procedure/lifecycle/task/prepare-task` drafts plan from input -> human authorization binds plan and records approver -> `sdlc/procedure/lifecycle/task/run-task` executes in same plan writer's conversation incl. delegated preparation, input waits and recurrence. Optional schedule; absent -> once on first eligible pickup after approval and all dependencies delivered.
- MAY perform instrukt CLI operations, external API/service calls, messaging, notifications, research, data-gathering and filesystem writes confined to task's own workspace (`{project_root}/.instrukt/workspace/{slug}/`).
- NEVER edit tracked repository files or commit under `task`.
- MUST classify at creation (filer) and independently recheck before drafting (task preparation, only remaining check before human authorization): intent requires touching codebase -> `change`/`feature`/`bug`; pure side effects -> `task`.
- MUST apply general minimal duplicate-check at creation (`sdlc/policy/todo-creation-discipline`); task preparation performs shallow scan only, never deeper yields/supersedes/dependency reconciliation -- other three kinds have entry-phase homes for deep judgment; task's missing home remains a separately scoped gap.
