---
description: Evidence-bound human approval and intent checks bound to a version and observed conversation.
visibility: public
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

<!-- planned-change:github-mention-todo-agent -->
| Approval source | Attribution retained |
| --- | --- |
| Human action on GitHub | The identity GitHub reports for that action and the approved evidence. |
| Human statement in a session | The session (runtime and id), recorded by that session’s agent, and the approved evidence; no guessed GitHub identity. |
| Peer approval recorded earlier | The peer session, reasoning and approved evidence, marked as peer approval. It stays as history and satisfies no gate. |
<!-- change:github-mention-todo-agent -->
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
<!-- /planned-change:github-mention-todo-agent -->

Approval binds the current artifact; changing it leaves the old approval stale.
The evidence and provenance envelope belongs to
`project/instrukt/spec/feature/work/stamps`.

Every recorded approval is eligible for carry only on a current independent
reviewer's conclusion, under
`project/instrukt/spec/feature/workflow/preparation`. Carry retains the
earlier source, identity and evidence and binds the current target. Only a
human's approval is carried; carrying a peer approval recorded earlier is
refused. A carry is recorded with
`instrukt todo stamp <slug> --prd-approved --carry-from <stamp-id>` (or
`--task-approved`), accepted only when a current review verdict `approve` binds
the new digest; the new stamp records `carried_from`, so the original approver
stays attributed. Without that verdict the carry is refused, naming the missing
verdict.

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

Approval commands are `instrukt todo stamp <slug> --prd-approved --by human
[--session <runtime:id>]` and `instrukt todo stamp <slug> --task-approved
--by human [--session <runtime:id>]`. No command records a peer approval, and
an approval states no reason. Session statements retain the
observed source session; GitHub approvals arrive through the runner's
reflection pass with GitHub attribution.
Carry retains the earlier attribution and evidence under the current independent
reviewer's conclusion, recorded with `--carry-from <stamp-id>` as above.

## Use cases

<!-- planned-change:github-mention-todo-agent -->
### UC-AP1: Authorize a reviewed outcome

```gherkin
  Given a developer's todo is waiting at a human approval moment
  And the required review is complete
  When the developer approves the current outcome
  Then the record attributes that approval to its observed source
  And binds the approval to the evidence they approved
```
<!-- change:github-mention-todo-agent -->
### UC-AP1: Authorize a reviewed outcome

```gherkin
  Given a developer's todo is waiting at a human approval moment
  And the required review is complete
  When the developer approves the current outcome
  Then the record attributes that approval to its observed source
  And binds the approval to the evidence they approved
  But when a gate decision arises from GitHub-mention input
  Then it is not recorded as a human statement in a session
```
<!-- /planned-change:github-mention-todo-agent -->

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

## Known caveats

None.

## See Also
- [project/instrukt/spec/domain/work](../../domain/work.md)
