---
eval: true
description: "Convert a task todo's raw input into a durable, repeatable task-plan
  and request the human's authorization. Non-SDLC: task routing within prepare,
  with no PRD, architecture, implementation plan or reviewer verdict."
role: task-preparer
parameters:
  - name: slug
    required: true
---

# Prepare Task — Procedure

## Required reads

- general
- [general/principle/continuity](../../../../general/principle/continuity.md)
- [sdlc/spec/todo-kind-task](../../../spec/todo-kind-task.md)

## Goal

Turn a `kind=task` todo's raw `input` into a `task-plan` — the durable,
authorized instruction set the task executes on every run — and then request
the human's authorization. Do not execute the task during
preparation or create other todos. On a runner occurrence addressed to
you as the plan writer, skip drafting and follow
`sdlc/procedure/lifecycle/task/run-task`
in this conversation. It is the task route of `instrukt todo work {slug}`.
A task is non-SDLC: no PRD, architecture, implementation-plan, or reviewer
verdict applies.

## Preconditions

- The todo is `kind=task` and `todo-owner` routed it here for `task-plan`
  drafting (or a refinement pass on an existing `task-plan`), with an `input`
  artifact present.
- Tasks have no git worktree: when dispatched as `task-preparer`, the session
  runs as a worktree-less child attempt (`instrukt todo attempt` / `bind`
  without worktree/branch/base flags) and authors no repository files or commits.
- The `input` is the versioned intent record. For human-lineage work, the entry
  audit compares it read-only against its authorizing human conversation
  (`sdlc/policy/todo-creation-discipline`).

### Configured runtime operations

<!-- @config: runtime.read_thread -->

<!-- @config: runtime.message_peer -->

## Steps

Use `instrukt <command> -h` for individual commands.

0. **Audit the handoff.** Read `instrukt todo show {slug}`, the `input`, and
   `log` when present. If prerequisites are undelivered or a hold is active,
   preserve state and stop without drafting. When `todo-owner` has not
   already cleared the preparation-entry audit on the current `input` version
   (including initial entry, an unchanged `input` returning after an earlier
   unresolved entry stop, or a materially revised `input`), apply
   `sdlc/policy/todo-creation-discipline` using `runtime.read_thread` and
   `runtime.message_peer` before drafting.
   Establish the requested action boundary, result, recipient, and timing from
   what the `input` carries, including its logically necessary implications and
   existing authoritative constraints. If another reasonable execution could
   satisfy everything the input carries while omitting or varying a proposed
   operational or business limit, that limit is unspecified. Keep it out of requested scope or present it explicitly for the
   human to decide during authorization.

1. **Read the `input`.** `instrukt todo artifacts read {slug} input`. Read it as
   intent to interpret, not a spec to obey literally. When Step 0 applies, use
   the verified action boundary rather than treating the entire agent-authored
   input as the human's request.

2. **Reject if the intent touches the repo.** Judge the input against the
   boundary in `sdlc/spec/todo-kind-task`. If fulfilling it
   requires modifying a repository file or making a commit, do not draft a
   `task-plan`: report to the human that the todo is misclassified — name the
   repo-touching work implied — and recommend `instrukt todo update {slug}
--kind <change|feature|bug>`. Stop here.

3. **Check for an obvious duplicate.** Scan `instrukt todo list` for a plausible
   match — the shallow, bounded check `sdlc/spec/todo-kind-task`
   requires. If one turns up, surface it to the human before drafting rather
   than proceeding; do not attempt deeper reconciliation.

4. **Interpret it into a `task-plan`.** Author the plan as the durable, repeatable
   contract reused on every firing:
   - an intent line ("I read your request as …");
   - the operations the run performs;
   - the result handoff the human asked for, if any — what to produce and where it
     goes — an output artifact or destination supported by the configured
     tooling. Questions needing the human are asked in this conversation; the plan claims no external messaging capability;
   - whether the run reports its `log`.
     The plan is the _what_; you decide the _how_ at execution.

5. **Record requested timing before releasing preparation.** If the
   request specifies timing, use `instrukt todo update {slug} --schedule <value>`
   with the ISO-8601 instant or `cron:<minute hour day month weekday>`.
   Leave an ordinary one-off unscheduled. Never add a schedule to get
   pickup. Write the `task-plan` yourself so the record identifies your
   conversation as its preparer. `instrukt todo artifacts write {slug} task-plan "…"`.

6. **Request the human's authorization.** Inspect `instrukt todo show {slug}`.
   When running as a dispatched `task-preparer` child, stamp
   `instrukt todo stamp {slug} --role-complete` and report the drafted `task-plan`
   to `todo-owner`; when running directly as `todo-owner`, present
   the `task-plan`, ask in your thread, and unclaim
   (`instrukt todo update {slug} --unclaim`) while the approval is pending.
   A human authorizes every task plan. There is no separate reviewer verdict.
   In a local human conversation (outside a GitHub-mention turn), record the
   human's authorization of the task plan, with the originating conversation
   session when known, through `instrukt todo stamp` (see its help for exact
   flags). Give as its reason the human's approving words quoted verbatim with
   the timestamp of their message.
   When an owner approves or requests changes in an addressed GitHub mention on
   the task's reflected issue (a `[GitHub Mention]` turn,
   `system/policy/message-identity-headers`), verify that `owners_only=true`
   and that the decision concerns the current `task-plan` digest, record it
   through
   `instrukt todo stamp {slug} --task-approved --github-comment <comment-key> [--digest <prefix>] [--comment-digest <prefix>]`
   or `instrukt todo stamp {slug} --request-changes task --github-comment <comment-key> [--digest <prefix>] [--comment-digest <prefix>]`
   (never `--by human` during a GitHub-mention turn; if the comment was edited
   after delivery or a cited earlier comment was not delivered in this turn's
   context, re-read the printed current admitted text(s) and re-run with
   `--comment-digest <prefix>` only if the current text still states that
   decision), and answer on GitHub through
   `instrukt todo reply {slug} --comment <comment-key> --body "<reply>"`;
   if stale or from a non-owner, record nothing and reply on GitHub.
   Authorization binds `task_plan.digest` through `task_approved.target_digest`
   and retains `task_approved.by`; writing the plan never authorizes it.

7. **Wait for pickup.** You may settle. Completion of a delegated attempt
   releases that attempt only. The runner wakes this conversation for the
   first eligible run and every recurrence. Approval and delivery of all
   prerequisites may arrive in either order. The runner applies holds,
   pickup controls, optional timing and missed-run policy. Never ask for
   approval again merely because you waited.

## Outputs

- A `task-plan` artifact (durable, repeatable instruction set).
- The request for the human's authorization and an evidence-bound human stamp;
  the intent record remains versioned separately from the task plan.

## Recovery

- **Input too sparse to interpret.** Surface the gap and ask one direct question;
  do not invent scope into the plan.
- **The `input` does not support the claimed request.** Do not draft from the
  agent-authored additions. Surface the mismatch and wait for a human-owned
  action boundary.
- **Intent requires repo modification.** Refuse per Step 2; do not draft a
  `task-plan`.
- **Plausible duplicate found.** Refuse per Step 3; surface it to the human
  rather than guessing whether it is truly redundant.
- **Refinement.** When the human revises the intent, rewrite the `task-plan` and
  request the human's authorization again. A changed plan invalidates its prior
  approval binding; a materially revised human-lineage `input` receives one
  fresh entry comparison (`sdlc/policy/todo-creation-discipline`).

## Discipline

Never authorize your own plan. Keep the plan usable across firings and
check classification and duplication before drafting. Execute only on
the runner's eligible occurrence in this conversation. If the original
session is lost, surface the interruption for recovery. Never substitute
another executor.
