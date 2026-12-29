---
source_sha256: 12e4462c65eecd09780ffb594a0a062affb8f83ddd37a9dc06b65d6aa7dcf120
model: claude-opus-5-6
---
- MUST read general/policy/commits; place, commit, hand off per `general/policy/commits`.
- Preconditions = registered repo, canonical branch fetchable, change authority by explicit execution request | human conversation release (`general/policy/commits`).
## 1. Live work
- MUST before starting look for existing home for change: read `instrukt todo list`, each plausible match's `input`, inspect current state if build start affects choice; read `git worktree list` for active non-todo worktrees/branches and project open PRs; if runtime lists/reads threads find unsettled top-level threads in project/home, read opening/latest messages of each plausible overlap; runtime linked to same developer's other computers -> include project's threads there, name any computer you could not look at when reporting findings:
<!-- @config: runtime.look_around -->
<!-- @config: runtime.inspect_thread -->
<!-- @config: runtime.read_thread -->
- check = read-only; MAY message another thread only when it confirms real overlap needing boundary/sequencing coordination:
<!-- @config: runtime.message_peer -->
- check = cheap obvious-home check, not premise yields/supersedes/depends judgment; work another session or todo already holds goes there.
## 2. Place
- MUST when `modules.todos` is `true` in adopted project keep todo work to assigned orchestrator/dispatched workers in todo worktree; without such assignment work is ad hoc, including pending docs ahead of a todo.
- MUST place ad hoc work in one-off worktree from freshly fetched canonical branch, branch prefixed with change's Commitizen type, never todo branch (`general/policy/commits`); prepare/reuse via configured operation supplying project, branch, fetched base, continuing task; confirm repo, branch, head in returned runtime working context before authoring.
<!-- @config: runtime.prepare_workspace -->
- MUST when `modules.todos` is `false` | outside adopted project author on appropriate branch (canonical if no worktree/PR workflow required); no integrator paradigm enforced on main.
## 3. Author/verify
- MUST make change there, run repository-instructed checks including `instrukt docs validate` for snippets.
## 4. Commit
- MUST verify staged files, commit subject/body and both effective git identities (author and committer) satisfy `system/policy/public-surface-privacy`, then commit via `instrukt repo commit` declaring human involvement; `--todo <slug>` when carrying pending docs for that todo.
## 5. Review
- MUST decide independent review owed by `general/policy/commits` routing rule.
- MUST when owed take provider, model, effort and options `instrukt agents select commit-reviewer` prints, own provider last (`general/principle/verification-independence`), and delegate independent `commit-reviewer` child sub-thread with shared workspace isolation before handoff.
<!-- @config: runtime.dispatch -->
- MUST pass concise coordinates-only assignment (`worktree`, `branch`, `base..head` against canonical main, id of `commit-reviewer` role's procedure (`instrukt docs index --areas procedure` lists it as reviewing a committed head), optional `report` destination, optional widening source pointers by snippet id or `repo@commit:path`, and on re-review/dispute prior report path and any disposition file path) with no narrative summary, classification or asserted constraint.
- ad-hoc commit reviews outside a todo = no todo attempt reservation or instrukt binding; MUST delegate directly with shared isolation and resolved `commit-reviewer` provider/model/options and receive completion natively through runtime.
- MUST on fixing-head re-review or same-head evidence-only dispute continue same child reviewer directly with coordinates only (falling back to fresh `commit-reviewer` child on re-review only if prior child unavailable).
<!-- @config: runtime.message_child -->
- MUST wait for reviewer's recorded verdict (`instrukt review record`, visible in `instrukt review show <head>`) before handoff.
## 6. Integration
- MUST in ordinary adopted project with `modules.todos` `true` submit clean committed worktree head via `instrukt repo submit` (`general/policy/commits`); never shell-delete submitted worktree/branch -- runner mechanically reclaims declared build output while waiting, worktree/branches once merged (`general/policy/shared-machine-resources`).
- Outputs = reviewed committed one-off head submitted, integrator merges to main, runner reclaims after merge; if `modules.todos` `false` | outside adopted project, reviewed (or exempt) commit on target branch, no integrator handoff.
## Recovery
- MUST keep refused commit/review with this session, correct and commit again same branch.
- MUST move work begun in todo worktree/branch without assignment to one-off worktree before any further commit.
