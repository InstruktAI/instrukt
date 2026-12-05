---
source_sha256: ab4a49a4f97f68bd35cf8ed4f2345e4c2282a75c885bd5968d8fffa2adde89a6
model: gpt-6.2-sol
---
- MUST read general/policy/commits; place, commit, hand off per `general/policy/commits`.
- Preconditions = registered repo, canonical branch fetchable, change authority by explicit execution request | human conversation release (`sdlc/policy/todo-creation-discipline`).
## 1. Place
- MUST when `modules.todos` is `true` in adopted project keep todo work to assigned orchestrator/dispatched workers in todo worktree; without such assignment work is ad hoc, including pending docs ahead of a todo.
- MUST place ad hoc work in one-off worktree from freshly fetched canonical branch, branch prefixed with change's Commitizen type, never todo branch (`general/policy/commits`); prepare/reuse via configured operation supplying project, branch, fetched base, continuing task; confirm repo, branch, head in returned runtime working context before authoring.
<!-- @config: runtime.prepare_workspace -->
- MUST when `modules.todos` is `false` | outside adopted project author on appropriate branch (canonical if no worktree/PR workflow required); no integrator paradigm enforced on main.
## 2. Author/verify
- MUST make change there, run repository-instructed checks including `instrukt docs validate` for snippets.
## 3. Commit
- MUST use `instrukt repo commit` declaring human involvement; `--todo <slug>` when carrying pending docs for that todo.
## 4. Review
- MUST decide independent review owed by `general/policy/commits` routing rule; if owed review exact head before handoff.
## 5. Integration
- MUST in ordinary adopted project with `modules.todos` `true` submit clean committed worktree head via `instrukt repo submit` (`general/policy/commits`); never shell-delete submitted worktree/branch -- runner mechanically reclaims declared build output while waiting, worktree/branches once merged (`general/policy/shared-machine-resources`).
- Outputs = reviewed committed one-off head submitted, integrator merges to main, runner reclaims after merge; if `modules.todos` `false` | outside adopted project, reviewed (or exempt) commit on target branch, no integrator handoff.
## Recovery
- MUST keep refused commit/review with this session, correct and commit again same branch.
- MUST move work begun in todo worktree/branch without assignment to one-off worktree before any further commit.
