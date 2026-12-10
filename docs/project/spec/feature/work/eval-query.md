---
description: Read-only named lenses over recorded evaluation evidence, by doctrine window and model, on this computer and across the fleet, so no reader queries a store directly.
---

# Evaluation Query — Spec

## What it is

A developer, or an agent acting for them, asks the recorded evaluation
evidence a named question and gets a ready answer without reading any store.
Each question is a lens over the work record
(`project/instrukt/spec/feature/work/eval-report`, Outcome measures), governed
activity (`project/instrukt/spec/feature/work/governed-activity`) and runtime
activity (`project/instrukt/spec/feature/work/runtime-activity`), by doctrine
window and model. Answers are recorded facts and counts; they judge nothing
(`general/principle/intelligence-boundaries`).

## Canonical fields

### Surface

`instrukt eval query <lens>` answers one lens, readable or as JSON. It is
read-only. Every lens narrows by time range, doctrine window, project or
company, and model; the command's help spells the options.

### Lenses

| Lens | Answers |
| --- | --- |
| `summary` | Per doctrine window and model: delivery outcomes, governed actions taken, the share of sessions with runtime activity in which no governed action preceded their first runtime act, and the refusal and failure rates of governed actions |
| `activity` | Governed actions per action and outcome, by project or company, and this computer's individual governed actions, each with its session, role, model, doctrine window, outcome and refusal or failure code |
| `bypasses` | Sessions with runtime activity, each with the kinds of governed action that preceded its first runtime act of each kind, and those that took no governed action at all; on this computer, each session's compact runtime acts |
| `workspaces` | Workspaces with no recorded extraction, by reuse: governed reads and updates, and runtime file acts on their files |
| `docs` | Snippet reads per doctrine window, and for the doctrine currently published, the published snippets nobody read in its window |
| `refusals` | Refused and failed governed actions by action, role and doctrine window, with their codes |

Only governed actions count as governed steps; a session's attribution by the
runner places it in a role, model and doctrine window and is no step
(`project/instrukt/spec/feature/work/governed-activity`, Session attribution).
Whether a precedence pattern departs from doctrine is the reader's judgment;
no lens encodes doctrine's expectations.

### Computers and companies

A lens covers computers as the evaluation report does
(`project/instrukt/spec/feature/work/eval-report`, Computers in a report).
Another computer contributes counts only; lists of sessions, governed actions,
runtime acts and workspaces come from this computer alone. Answers group by project or company, and a
company's evidence is never pooled with another company's or a project's.

<!-- planned-change:remove-standing-agent-company-gates -->
Which evidence a company-assigned caller may read is decided at its admission
(`project/instrukt/spec/feature/configuration/roles-and-capabilities`). A
company's evidence never leaves the computer holding it: no
computer's answer to another computer carries it, and a company environment
asks no other computer.
<!-- change:remove-standing-agent-company-gates -->
A company's evidence never leaves the computer holding it: no computer's answer
to another computer carries it, and a company environment (a per-company home
host) asks no other computer and confines reads to its own company. Standing
and agent sessions are not confined or refused by session binding
(`project/instrukt/policy/standing-agent-freedom`).
<!-- /planned-change:remove-standing-agent-company-gates -->

### Limitations

Every answer states what limits it: computers without an answer and why,
computers or runtimes without runtime activity, sessions whose role or model
is unknown, evidence without a doctrine window, scopes whose workspaces could
not be listed, unreadable or unmigrated workspaces, and for earlier doctrine
windows that the snippets nobody read cannot be listed.

## Use cases

### UC-EQ1: A developer compares agent behavior across doctrine windows and models

```gherkin
Given recorded work and governed activity spanning two doctrine windows and two models
When the developer asks the summary lens
Then each window shows, per model, delivery outcomes, governed actions, the share of sessions acting before any governed step, and refusal and failure rates
And a process-document change is distinguishable from a model change
```

### UC-EQ2: A developer sees which governed actions agents take in each project or company

```gherkin
Given agents took governed actions in a project and in a company
When the developer asks the activity lens
Then each project and company shows its governed actions per action with how they ended
```

### UC-EQ3: A developer finds sessions that acted without governed steps

```gherkin
Given one agent session ran commands and searched the web without any governed action
And another session listed workspaces before changing a workspace's files
When the developer asks the bypasses lens
Then the first session appears as having taken no governed action
And the second shows the workspace listing preceding its first file change
```

### UC-EQ4: A developer finds workspaces worth extracting

```gherkin
Given a workspace read and updated across many sessions with no recorded extraction
And another workspace that records an extraction
When the developer asks the workspaces lens
Then the first workspace appears with its reuse counts
And the extracted workspace does not appear
```

### UC-EQ5: A developer finds doctrine nobody reads

```gherkin
Given published snippets in the current doctrine window, one of which no agent read
When the developer asks the docs lens for that window
Then each read snippet appears with its read count
And the unread snippet appears with none
```

### UC-EQ6: A developer finds where agents are refused

```gherkin
Given governed actions of one role were refused under the current doctrine window
When the developer asks the refusals lens
Then the refusals appear grouped by action, role and doctrine window with their codes
```

## See Also

- [project/instrukt/spec/feature/work/eval-report](eval-report.md)
- [project/instrukt/spec/domain/work](../../domain/work.md)
