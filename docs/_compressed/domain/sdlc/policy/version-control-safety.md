---
source_sha256: 71dc473e8c9378aee78718e6e330d12cb5cddb936e5be04be3edde5d4310c4fb
model: gpt-6.2-sol
---
- MAY work on task-required files in dirty `main`; repo root cleanliness not required for integration: integrator uses runtime-recognized isolated worktree, path supplied by runtime (`sdlc/procedure/lifecycle/integrate`).
- MAY report unrelated local changes for awareness; NEVER stop, reroute, escalate or change execution solely because unrelated files dirty; local changes block only if overlapping task scope or concrete data-loss risk.
- worktrees = all files belong to task; MUST commit everything.
- MUST resolve every edit target (patch/editor/shell-write tools included) under active worktree root from that root + repo-relative path; NEVER reuse absolute path rooted in project checkout or another worktree -- isolation.
- MUST modify only request-required files; commit task changes before reporting done.
- PREFER straightforward task-scoped commits over surgical staging.
- NEVER discard or overwrite uncommitted work without explicit instruction.
- MUST change committed files only in a commit: automation writing committed files runs in pre-commit stage and stages its writes into that commit; post-commit/merge/checkout automation and scheduled/background jobs write only uncommitted generated files and machine-local state outside repo -- no unauthored unreviewed changes.
- scope = all repos and agents.
- `instrukt repo commit` = canonical commit interface (`general/policy/commits`), composes message, takes review-routing choice, stages nothing; staging and other git operations agent-owned; raw git not blocked.
- exceptions = none.
