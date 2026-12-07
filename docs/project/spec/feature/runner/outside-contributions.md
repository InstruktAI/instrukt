---
description: Outside pull requests are held to the project's stated bar by model-free checks, screened and assessed by a tool-less model, and put to an owner, with nothing outside-authored reaching a tool-capable agent or the project's secrets first.
delivered_by: [outside-pr-intake]
---
# Outside Contributions — Spec

## What it is

A project that opts in answers pull requests from outside its trusted
authors, rather than leaving them unanswered. Each outside head moves through
three stages. Model-free checks hold it to the project's stated bar. Screening
and a tool-less assessment read its text. An owner then receives the
assessment and decides whether the project adopts it
(`project/instrukt/spec/feature/work/contribution-adoption`).

Outside text and code are untrusted. Until an owner adopts a contribution,
only three things read its text: the model-free checks, untrusted-text
screening (`project/instrukt/spec/feature/screening/untrusted-text-screening`)
and one capability-free call
(`project/instrukt/spec/feature/screening/capability-free-calls`). Its code
runs only on GitHub's own runners, without the project's secrets and without
write access to the repository, and never on a project computer. No todo
orchestrator or other tool-capable agent session starts for an outside pull
request before adoption.

## Canonical fields

### Outside pull requests

An outside pull request is an open pull request on the opted-in project's
repository whose head branch lives in a fork, or whose author is outside the
project's trusted authors as
`project/instrukt/spec/feature/runner/pull-request-review` defines them. Two
kinds keep their own paths and are not outside pull requests here:

- a pull request an automated dependency-update bot opens
  (`project/instrukt/spec/feature/workflow/integration-gate`);
- a pull request a todo's work lifecycle owns
  (`project/instrukt/spec/feature/work/github-record`).

A draft waits until it is marked ready. Each new head is a new contribution
state and goes through every stage again. Nothing an earlier head earned
carries over to it.

### The contribution bar

The project states what an outside pull request must contain. A contributor
and their agent find the statement where GitHub shows it: the contributing
guide, the pull-request template and the instructions a contributor's agent
reads. The bar check holds every outside head to that statement.

### Stages of a head

| Stage | Reads the head's text | Outcome |
| --- | --- | --- |
| Model-free checks | Code only | Pass, or a failing required check naming each unmet requirement. |
| Screening | Untrusted-text screening | `safe` or `unsafe` (`project/instrukt/spec/feature/screening/untrusted-text-screening`). |
| Assessment | One capability-free call, for a head screened `safe` | A summary, a safety assessment, and a recommendation to adopt or decline. |
| Put to an owner | Nothing further | The project's owners are addressed on the pull request with the outcome. |

The model-free checks cover four things: the head's size and kind of
content, changes to workflow or agent-instruction files, hidden characters
(invisible or direction-changing characters), and the rest of the
contribution bar. A head that fails is told what is missing through the
check, and no model reads it. A head that passes goes to screening.

A head screening judges `unsafe` gets no assessment. It reaches the owners
marked as flagged, with no model-written summary of its text. Every head that
passes the checks reaches the owners, whatever screening judges.

While the screening endpoint is unavailable, a head waits at screening and
nothing reaches the owners for it unscreened
(`project/instrukt/spec/feature/screening/capability-free-calls`, its
`waiting` outcome).

### The check's integrity

The bar check reports without anyone approving a workflow run, including on a
first-time contributor's first pull request. It is judged by the project's own
definition of the check. A contribution that changes that definition is still
judged by the project's definition, not its own.

### What instrukt publishes

What instrukt publishes about an outside contribution can contain text
written by a model that read the contribution: the assessment, and a flagged
verdict's reason. That text is marked as a model's judgment of outside text.
It never mentions a person, renders a link, or renders markup beyond what
instrukt's own code adds around it. The owners are addressed by instrukt's
own code, never by model-written text.

## Use cases

### UC-OC1: An outside contributor learns what their pull request is missing

```gherkin
Given a project has opted in to outside contributions and states its contribution bar
When an outside contributor opens a ready pull request that does not meet the bar
Then the pull request carries a failing required check naming each unmet requirement
And no model reads the pull request's text
When the contributor pushes a head that meets the bar
Then the new head is checked afresh and the check passes
```

### UC-OC2: An owner receives an assessment of every outside pull request that meets the bar

```gherkin
Given a project has opted in to outside contributions
When an outside contributor's ready pull request passes the model-free checks
Then the project's owners are addressed on the pull request with a summary, a safety assessment and a recommendation to adopt or decline, marked as a model's judgment of outside text
And no tool-capable agent has read the pull request's text
When the contributor pushes a new head
Then the new head is checked, screened and assessed in its own right before it reaches the owners
But when screening judges the head unsafe
Then the owners are addressed on the pull request with the head marked as flagged and no model-written summary of its text
```

## Known caveats

- Screening lowers, but does not remove, the chance that a manipulative
  contribution reaches an owner as `safe`. The assessment is the judgment of a
  model that read outside text
  (`project/instrukt/spec/feature/screening/capability-free-calls`, Known
  caveats).
- The assessment and the owners' decisions are posted on the pull request, so
  on a public repository they are publicly visible.

## See Also

- [project/instrukt/spec/feature/work/contribution-adoption](../work/contribution-adoption.md)
- [project/instrukt/spec/feature/runner/pull-request-review](pull-request-review.md)
