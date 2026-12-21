---
description: Evidence-bound human approval and intent checks bound to a version and observed conversation.
visibility: internal
---
# Approvals — Spec

## What it is

The work record stores approval decisions and intent checks with their
attribution and target digests.

## Canonical fields

### Approval records

Work records approval stamps and their evidence. The gates they satisfy are
specified in
`project/instrukt/spec/feature/workflow/preparation`.

| Approval source | Attribution retained |
| --- | --- |
| Human action on GitHub | The identity GitHub reports for that action, the source comment, the words it was given in and the approved evidence. |
| Human statement in a session | The session (runtime and id), recorded by that session’s agent, and the approved evidence; no guessed GitHub identity. |
| Peer approval recorded earlier | The peer session, reasoning and approved evidence, marked as peer approval. It stays as history and satisfies no gate. |

GitHub-mention input cannot satisfy a human gate approval as a `Human statement
in a session`: a human approval arising from GitHub enters only as a `Human
action on GitHub` admitted under
`project/instrukt/spec/feature/work/github-record` (with turn and delivery
provenance from `project/instrukt/spec/domain/runner`). Local human statements
in a session outside GitHub-mention handling use `Human statement in a session`
as above.

Approval binds the current artifact; changing it leaves the old approval stale.
The evidence and provenance envelope belongs to
`project/instrukt/spec/feature/work/stamps`.

An irreversibility sign-off is a human approval record binding the todo's
current preparation evidence; the gate it satisfies, and which revisions leave
it stale, are specified in
`project/instrukt/spec/feature/workflow/irreversible-work-sign-off`. It comes
from either source above. As a `Human action on GitHub` it can also be one
action by a project owner on the todo's issue, carrying no comment and no
words: the record retains the identity GitHub reports for that action, the
action itself and the evidence current when it was taken. The same action by a
collaborator who is not an owner records no sign-off; who is an owner belongs
to `project/instrukt/spec/feature/work/github-record`.

Every recorded PRD or task-plan approval is eligible for carry only on a
current independent reviewer's conclusion, under
`project/instrukt/spec/feature/workflow/preparation`. Carry retains the
earlier source, identity and evidence and binds the current target. Only a
human's approval is carried; carrying a peer approval recorded earlier is
refused. A carry is recorded with
`instrukt todo stamp <slug> --prd-approved --carry-from <stamp-id>` (or
`--task-approved`), accepted only when a current review verdict `approve` binds
the new digest; the new stamp records `carried_from`, so the original approver
stays attributed. Without that verdict the carry is refused, naming the missing
verdict. An irreversibility sign-off is never carried.

Pull-request owner approvals (direct native approving review, verbal approval
on an owner's own pull request, or reviewer-carried approval to a later head)
follow this same original-owner attribution and current-independent-approval
carry discipline in `review_owner_approvals` via `instrukt review
owner-approve` (`project/instrukt/spec/feature/work/review-conversation`,
`project/instrukt/spec/feature/work/github-apps`).

### Intent check

`instrukt todo stamp <slug> --intent-checked [--conversation <runtime:id>]`
binds the current `input` digest to the checking actor and the supplied
conversation, if any. The command stores the supplied session reference
without reading the conversation. An omitted conversation stays absent.
Changing `input` changes the digest that a current check must identify.

### Command boundary

Approvals and intent checks are recorded through `instrukt todo stamp` and
are visible through `instrukt todo show`. They are stamps of the work record:
rows of the state database's `stamps` table with `fact` `approval` or
`intent_checked`
(`project/instrukt/spec/feature/work/state-database`). An approval stamp records a human's decision and retains
the source attribution above even when an agent records the decision.

<!-- planned-change:enforce-prd-review-approval-gate -->
Local-session approval commands are `instrukt todo stamp <slug> --prd-approved
--by human [--session <runtime:id>]`, `instrukt todo stamp <slug>
--task-approved --by human [--session <runtime:id>]`, and
`instrukt todo stamp <slug> --irreversible-sign-off --by human [--session <runtime:id>]`.
GitHub-attributed comment decisions are recorded by the todo's orchestrator
through `instrukt todo stamp <slug> --prd-approved|--task-approved|--irreversible-sign-off|--request-changes <prd|task|irreversibility> --github-comment <comment-key> [--digest <prefix-or-full>] [--comment-digest <prefix>]`
instead of by the runner's reflection pass. An irreversibility sign-off is
refused on `kind: task`, refused when the todo is not currently classified as
irreversible, and refused with `--carry-from`. A comment-less GitHub one-click
irreversibility sign-off (project-owner removal of `needs-sign-off` under
`project/instrukt/spec/feature/work/github-record`) is recorded directly by the
runner's reflection pass as an `approval` stamp binding the current preparation
digest with `Actor::GitHub { login }`, the GitHub label action identity in
`source_action`, `source_comment_key: NULL`, no words, and no
`approval_attention` row. No command records a peer approval, and an approval
states no reason (a GitHub comment approval retains the owner's
HTML-comment-stripped comment words from GitHub, never agent-authored text).
<!-- change:enforce-prd-review-approval-gate -->
Local-session approval commands are `instrukt todo stamp <slug> --prd-approved
--by human [--session <runtime:id>]`, `instrukt todo stamp <slug>
--task-approved --by human [--session <runtime:id>]`, and
`instrukt todo stamp <slug> --irreversible-sign-off --by human [--session <runtime:id>]`.
GitHub-attributed comment decisions are recorded by the todo's orchestrator
through `instrukt todo stamp <slug> --prd-approved|--task-approved|--irreversible-sign-off|--request-changes <prd|task|irreversibility> --github-comment <comment-key> [--digest <prefix-or-full>] [--comment-digest <prefix>]`
instead of by the runner's reflection pass. Recording `--prd-approved` — whether
via `--by human`, `--carry-from`, or `--github-comment` — requires a current
independent approving `prd_review` verdict bound to the current `prd` and
`prd-review-findings` versions under
`project/instrukt/spec/feature/workflow/preparation` and is refused without
mutating the record otherwise; `--request-changes prd --github-comment` remains
admissible without an approving review. An irreversibility sign-off is
refused on `kind: task`, refused when the todo is not currently classified as
irreversible, and refused with `--carry-from`. A comment-less GitHub one-click
irreversibility sign-off (project-owner removal of `needs-sign-off` under
`project/instrukt/spec/feature/work/github-record`) is recorded directly by the
runner's reflection pass as an `approval` stamp binding the current preparation
digest with `Actor::GitHub { login }`, the GitHub label action identity in
`source_action`, `source_comment_key: NULL`, no words, and no
`approval_attention` row. No command records a peer approval, and an approval
states no reason (a GitHub comment approval retains the owner's
HTML-comment-stripped comment words from GitHub, never agent-authored text).
<!-- /planned-change:enforce-prd-review-approval-gate -->

Code enforces two turn-origin boundaries at `instrukt todo stamp`:

- **Blocking `Human statement in a session` and `--carry-from` on GitHub-mention
  turns:** when the caller runs in a session (or a child binding of a todo whose
  bound `todo-owner`) currently executing a `github_mention` delivery
  turn observed via `runner`'s active-turn provenance query (`read_state_within`
  + `active_turn.input_id` against `runtime_inputs`, failing closed if
  provenance is unobservable while any `github_mention` entry for that session
  is `selected` (waiting), `accepted`, or `entered` with `watch_run = 1`),
  `--by human` and `--carry-from` are refused. Local-session human statements
  outside GitHub-mention turns remain unaffected.
- **Two-part owner-only admission for `--github-comment <comment-key>`:** code
  requires (1) the caller's active turn to be a `github_mention` turn for this
  todo observed via `runtime_inputs` (`kind = 'github_mention'`,
  `dispatch_command_id == active_turn.input_id`,
  `input_id == "github-mention:<todo_id>:<trigger_comment_key>"`) whose
  triggering comment is live-verified on GitHub as owner-only addressed, AND (2)
  the cited `<comment-key>` to belong to this todo's reflected issue or pull
  request, to be either that triggering comment or a previously handed-over
  mention (`runner`'s lock-free `is_mention_handed_over` query over
  `runtime_inputs` where `kind = 'github_mention'`,
  `input_id = "github-mention:<todo_id>:<comment_key>"`, and
  `state IN ('accepted', 'entered') OR accepted_at IS NOT NULL OR entered_run IS NOT NULL`),
  not to have already recorded a decision on this todo (`stamps.source_comment_key`),
  and to be live-verified on GitHub right now (outside `state/writer.lock` and
  `reflection.lock`) as existing, still
  addressing the configured author App handle after conforming CommonMark/GFM
  HTML comment stripping, and having only non-bot project owners (repository
  admins or listed `github.approvers`, each with write access) among its author
  and every GraphQL `userContentEdits` editor. When the triggering or cited
  comment was edited after delivery (or a cited earlier comment was not
  delivered in this turn's context), code refuses without committing unless
  `--comment-digest <prefix>` matches the current live admitted text (or
  combined triggering + cited texts when citing an earlier comment), printing
  the current admitted text(s) and expected `--comment-digest` so the
  orchestrator re-reads the current words before recording. The stamp records
  `Actor::GitHub { login }`, `source_comment_key`, `source_comment_url`, all
  `writers`, and the HTML-comment-stripped words read directly from GitHub.

## Use cases

### UC-AP1: Authorize a reviewed outcome

<!-- planned-change:enforce-prd-review-approval-gate -->
```gherkin
  Given a developer's todo is waiting at a human approval moment
  And the required review is complete
  When the developer approves the current outcome
  Then the record attributes that approval to its observed source
  And binds the approval to the evidence they approved
  But when a gate decision arises from GitHub-mention input
  Then it is not recorded as a human statement in a session
```
<!-- change:enforce-prd-review-approval-gate -->
```gherkin
  Given a developer's todo is waiting at a human approval moment
  And the required independent review is complete
  When the developer approves the current outcome
  Then the record attributes that approval to its observed source
  And binds the approval to the evidence they approved
  But when no current independent approving prd_review verdict stands for the current PRD and findings
  Then recording PRD approval is refused without changing the record
  But when a gate decision arises from GitHub-mention input
  Then it is not recorded as a human statement in a session
```
<!-- /planned-change:enforce-prd-review-approval-gate -->

### UC-AP2: Inspect the evidence of an intent check

```gherkin
Given a todo has a current input version
When a caller records an intent check with an explicit originating conversation
Then the record identifies the checked digest, the checking actor and the supplied conversation
```

### UC-AP3: An earlier approval carries to a revised outcome only under a current review

```gherkin
  Given a developer approved an outcome that was later revised
  When an agent carries that approval to the revised outcome
  Then the carry is accepted only when a current review approves the revised outcome
  And the approval remains attributed to the developer who gave it
  But when no current review approves the revised outcome
  Then the carry is refused and names the missing review
```

### UC-AP4

### UC-AP5: Sign off irreversible work with one action on GitHub

```gherkin
Given a project owner reviews a todo on GitHub that waits for their irreversibility sign-off
When they sign it off from its issue with one action
Then the record attributes a sign-off of the todo's current preparation to their GitHub login
But when a collaborator who is not a project owner takes that action
Then no sign-off is recorded
```

## Known caveats

None.

## See Also
- [project/instrukt/spec/domain/work](../../domain/work.md)
