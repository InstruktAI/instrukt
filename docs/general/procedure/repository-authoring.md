---
description: 'Place, commit via instrukt, review, and (when `modules.todos` is `true`) hand repository work to the integrator.'
activation_trigger: 'Before first write (edit, branch, worktree, commit) in a git repo when no brief or assignment names the workspace.'
visibility: public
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
  conversation that released it (`sdlc/policy/todo-creation-discipline`).

## Steps

1. **Place the work.** When `modules.todos` is `true` in an adopted project,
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

2. **Author and verify.** Make the change there and run the checks the
   repository's own instructions name, `instrukt docs validate` for snippets
   included.
3. **Commit through instrukt.** Commit with `instrukt repo commit`, declaring
   human involvement, and with `--todo <slug>` when the change carries pending
   documentation for that todo.
<!-- planned-change:native-subthread-commit-review -->
4. **Route review.** Decide by the routing rule of `general/policy/commits`
   whether independent review is owed; when it is, have the exact head
   reviewed before handoff.
<!-- change:native-subthread-commit-review -->
4. **Route review.** Decide by the routing rule of `general/policy/commits`
   whether independent review is owed. When it is, pick the `commit-reviewer`
   role's provider/model order and options from `instrukt agents list` (honoring
   local availability under `instrukt agents availability`) and delegate an
   independent `commit-reviewer` child sub-thread with shared workspace
   isolation before handoff:

   <!-- @config: runtime.dispatch -->

   Pass a concise coordinates-only assignment naming `worktree`, `branch`,
   `base..head` (against canonical main), `sdlc/procedure/lifecycle/work/review-commits`,
   optional `report` destination, optional widening source pointers (snippet id
   or `repo@commit:path`), and on re-review or dispute the prior report path
   and any disposition file path — carrying no narrative summary,
   classification, or asserted constraint (`sdlc/procedure/lifecycle/review`).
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
<!-- /planned-change:native-subthread-commit-review -->
5. **Hand off for integration.** In an ordinary adopted project where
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
