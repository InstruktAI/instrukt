---
description: 'Place, commit via instrukt, review, and (when `modules.todos` is `true`) hand repository work to the integrator.'
activation_trigger: 'Before first write (edit, branch, worktree, commit) in a git repo when no brief or assignment names the workspace.'
visibility: local
---

# Repository Authoring — Procedure

## Required reads

- [general/policy/commits](../policy/commits.md)

## Goal

Place, commit, and hand off repository work as `general/policy/commits` gives
it: when `modules.todos` is `true` in an adopted project, a todo's work goes in
that todo's worktree and everything else is ad hoc on a one-off branch prefixed
with the change's Commitizen type (never a todo's branch); when `modules.todos`
is `false` or outside an adopted project, no integrator paradigm is enforced on
main.

## Preconditions

- The repository is registered and its canonical branch can be fetched.
- Authority for the change exists: an explicit execution request, or a human
  conversation that released it (`general/policy/commits`).

## Steps

<!-- planned-change:work-from-any-computer -->

1. **Check the live work first.** Before starting, look for an existing home
   for the change. Read `instrukt todo list`, which lists the todos the change
   could overlap with; for each plausible match read its `input`, and inspect
   its current state when whether it has started build affects the choice.
   Live work also runs outside todos: read `git worktree list` for active
   non-todo worktrees and branches, and the project's open pull requests.
   Where the active runtime lists and reads threads, find unsettled top-level
   threads in the project or home and read the opening and latest messages of
   each plausible overlap:

<!-- change:work-from-any-computer -->

1. **Check the live work first.** Before starting, look for an existing home
   for the change. Read `instrukt todo list`, which lists the todos the change
   could overlap with; for each plausible match read its `input`, and inspect
   its current state when whether it has started build affects the choice.
   Live work also runs outside todos: read `git worktree list` for active
   non-todo worktrees and branches, and the project's open pull requests.
   Where the active runtime lists and reads threads, find unsettled top-level
   threads in the project or home and read the opening and latest messages of
   each plausible overlap. Where the runtime is linked to other computers of the
   same developer, include the project's threads there, and name any computer
   you could not look at when you report what you found:

<!-- /planned-change:work-from-any-computer -->

   <!-- @config: runtime.look_around -->

   <!-- @config: runtime.inspect_thread -->

   <!-- @config: runtime.read_thread -->

   The check is read-only. Message another thread only when it confirms a real
   overlap whose boundary or sequencing needs coordination:

   <!-- @config: runtime.message_peer -->

   It is a cheap check for an obvious existing home, not the judgment whether
   one premise yields to, supersedes or depends on another. Work another
   session or todo already holds goes there.
2. **Place the work.** When `modules.todos` is `true` in an adopted project,
   work on a todo belongs to its orchestrator and the workers it dispatches in
   the todo's worktree; you hold neither role without an assignment saying so,
   so your work is ad hoc. That includes pending documentation you write ahead
   for a todo. Work ad hoc in a one-off worktree from the freshly fetched
   canonical branch, on a branch prefixed with the change's Commitizen type and
   never a todo's branch (`general/policy/commits`). Prepare or reuse that
   isolated checkout through the configured operation below, supplying the
   project, branch, fetched base and continuing task. Confirm its repository,
   branch and head in the runtime's returned working context before authoring.
   When `modules.todos` is `false` or outside an adopted project, author on the
   appropriate branch (including the canonical branch when no worktree or PR
   workflow is required).

   <!-- @config: runtime.prepare_workspace -->

3. **Author and verify.** Make the change there and run the checks the
   repository's own instructions name, `instrukt docs validate` for snippets
   included.
4. **Commit through instrukt.** Verify that staged files, the commit subject
   and body, and both effective git identities (author and committer) satisfy
   `system/policy/public-surface-privacy`, then commit with
   `instrukt repo commit`, declaring human involvement, and with
   `--todo <slug>` when the change carries pending documentation for that todo.
5. **Route review.** Decide by the routing rule of `general/policy/commits`
   whether independent review is owed.

   When it is, take the provider, model, effort and options that
   `instrukt agents select commit-reviewer` prints, which puts your own provider
   last (`general/principle/verification-independence`), and delegate an
   independent `commit-reviewer` child sub-thread with shared workspace
   isolation before handoff:

   <!-- @config: runtime.dispatch -->

   Pass a concise coordinates-only assignment naming `worktree`, `branch`,
   `base..head` (against canonical main), the id of the `commit-reviewer`
   role's procedure (`instrukt docs index --areas procedure` lists it as
   reviewing a committed head),
   optional `report` destination, optional widening source pointers (snippet id
   or `repo@commit:path`), and on re-review or dispute the prior report path
   and any disposition file path — carrying no narrative summary,
   classification, or asserted constraint.
   Ad-hoc commit reviews outside a todo carry no todo attempt reservation or
   instrukt binding: delegate directly with shared isolation and the resolved
   `commit-reviewer` provider/model/options, and receive completion natively
   through the runtime. On re-review of a fixing head or an evidence-only
   dispute on the same head, continue that same child reviewer directly with
   coordinates only (falling back to a fresh `commit-reviewer` child on
   re-review only if the prior child is unavailable):

   <!-- @config: runtime.message_child -->

   Wait for the reviewer's recorded verdict (`instrukt review record`, visible
   in `instrukt review show <head>`) before handoff.
6. **Hand off for integration.** In an ordinary adopted project where
   `modules.todos` is `true`, submit the clean committed worktree head to the
   integrator with `instrukt repo submit` (`general/policy/commits`). Do not
   delete the submitted worktree or its branch with shell commands: the runner
   mechanically reclaims declared build output while waiting and removes the
   worktree and its branches once merged
   (`general/policy/shared-machine-resources`). When `modules.todos` is `false`
   or outside an adopted project, no integrator handoff applies.

## Outputs

- When `modules.todos` is `true` in an ordinary adopted project: a reviewed,
  committed head on a one-off branch submitted via `instrukt repo submit`,
  merged onto main by the integrator, and mechanically reclaimed by the runner
  once merged.
- When `modules.todos` is `false` or outside an adopted project: the reviewed
  (or exempt) commit on its target branch.

## Recovery

- A refused commit or review stays with this session: correct the change and
  commit again on the same branch.
- Work begun in a todo's worktree or on its branch without that todo's
  assignment moves to a one-off worktree before any further commit.
