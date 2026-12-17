---
description: Outside pull requests are held to the project's stated bar by model-free checks, screened, assessed by a tool-less model as advice, and put to an owner to decide, with nothing outside-authored reaching a tool-capable agent or the project's secrets first.
delivered_by: [outside-pr-intake]
---
# Outside Contributions — Spec

## What it is

A project that opts in answers pull requests from outside its trusted
authors, rather than leaving them unanswered. Each outside head moves through
the stages below. Model-free checks hold it to the mechanical part of the
project's stated bar. Screening and a tool-less assessment read its text and
judge the rest of the bar. The project's owners then receive the assessment
and decide whether the project adopts it
(`project/instrukt/spec/feature/work/contribution-adoption`). The assessment
is advice to the owner.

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
`project/instrukt/spec/feature/runner/pull-request-review` defines them. Three
kinds keep their own paths and are not outside pull requests here:

- a pull request an automated dependency-update bot opens
  (`project/instrukt/spec/feature/workflow/integration-gate`);
- a pull request the bot of one of the project's configured GitHub Apps opens,
  the reviewer identity's own bot included
  (`project/instrukt/spec/feature/runner/pull-request-review`, Which heads are
  reviewed);
- a pull request a todo's work lifecycle owns
  (`project/instrukt/spec/feature/work/github-record`).

A draft waits until it is marked ready. Until an owner adopts one of its heads,
each new head is a new contribution state and goes through every stage again.
Nothing an earlier head earned carries over to it. Once an owner has adopted a
head, the pull request is bound to the adopted todo: a later push to it starts
no intake and reaches no agent
(`project/instrukt/spec/feature/work/contribution-adoption`).

### The contribution bar

The project states what an outside pull request must contain. A contributor
and their agent find the statement where GitHub shows it: the contributing
guide, the pull-request template and the instructions a contributor's agent
reads. Each requirement is one of two kinds:

- **Mechanical:** code decides it without judging what text means, such as
  size, restricted paths, hidden characters, or whether a required template
  heading is present and non-empty. The bar check holds every outside head to
  these.
- **Judged:** it asks what the text means, such as whether the stated problem
  is real or the described verification adequate. The tool-less assessment
  judges these; code never does
  (`general/principle/intelligence-boundaries`).

<!-- planned:outside-pr-intake -->
The check compares the unique merge base with the proposed head.
Changed bytes are the sum of removed and added line bytes, including
their original terminators. For a nontext replacement count both whole
objects. Additions and deletions count only the side present. Compare by
path without rename detection, so moves count as removal and addition.
A mode-only change adds no bytes. Count a gitlink by the raw length of
its object ID on each changed side without traversing it. Neither
attributes nor a shortened display patch
can change the comparison.

Required sections come from Markdown headings with content beyond
whitespace and template comments. A linked issue cannot replace a missing
section. The path check includes both sides of moves. The character
check covers introduced text, names and supplied prose, allowing ordinary
formatting whitespace. The assessment receives nontext, mode, link and
gitlink changes as inventory. An incomplete comparison remains outstanding.

The project App publishes the required check run `instrukt/contribution-bar`
on the head commit. Branch protection selects that name and the project
App as its source. Each failed requirement names the affected pull request.
Any failure blocks that commit, even if another proposal at the same
head passes independently.
Outstanding comparisons prevent success. With no applicable comparison
a project head receives a neutral result. The host being down leaves
the result expected or unfinished.

The runner records the check run it published per repository and head SHA,
tracking when each SHA was last seen as an observed head, and prunes a check
record only once more than 30 days have passed since that SHA was last seen.
A head returning within 30 days (including after draft, close and reopen
without a push, or a force-push back to an earlier SHA) updates its recorded
run in place without listing check runs; a SHA returning after its record was
pruned past 30 days may receive a second run, costing one creation.
<!-- /planned:outside-pr-intake -->

### Stages of a head

| Stage | Reads the head's text | Outcome |
| --- | --- | --- |
| Model-free checks | Code only, deciding mechanical requirements | Pass, or a failing required check naming each unmet requirement. |
| Screening | Untrusted-text screening | `safe` or `unsafe` (`project/instrukt/spec/feature/screening/untrusted-text-screening`). |
| Assessment | One capability-free call, for a head screened `safe` | Advice to the owner: a summary, a view of whether the head is safe to adopt, a judgment of the bar's judged requirements, and a recommendation to adopt or decline. |
| Put to an owner | Nothing further | The project's owners are addressed on the pull request with the outcome. |

The model-free checks cover four things: the head's size and kind of
content, changes to workflow or agent-instruction files, hidden characters
(invisible or direction-changing characters), and the bar's other mechanical
requirements. A head that fails is told what is missing through the
check, and no model reads it. A head that passes goes to screening.

A head screening judges `unsafe` gets no assessment. It reaches the owners
marked as flagged, with no model-written summary of its text. Every head that
passes the checks reaches the owners, whatever screening judges.

While the screening endpoint is unavailable, a head waits at screening or
assessment, and nothing reaches the owners for it unscreened
(`project/instrukt/spec/feature/screening/capability-free-calls`, its
`waiting` outcome). An assessment call that ends `refused` leaves the head
unassessed. It reaches the owners marked as not assessed, with no
model-written text.

### The check's integrity

The bar check reports without anyone approving a workflow run, including on a
first-time contributor's first pull request. It is judged by the project's own
definition of the check. A contribution that changes that definition is still
judged by the project's definition, not its own.

### What instrukt publishes

What instrukt publishes about an outside contribution can contain text
written by a model that read the contribution: the assessment, and a flagged
verdict's reason. That text is marked as a model's judgment of outside text,
given as advice.
It never mentions a person, renders a link, or renders markup beyond what
instrukt's own code adds around it. The owners are addressed by instrukt's
own code, never by model-written text.

## Use cases

### UC-OC1: An outside contributor learns what their pull request is missing

```gherkin
Given a project has opted in to outside contributions and states its contribution bar
When an outside contributor opens a ready pull request that does not meet the bar's mechanical requirements
Then the pull request carries a failing required check naming each unmet requirement
And no model reads the pull request's text
When the contributor pushes a head that meets them
Then the new head is checked afresh and the check passes
```

### UC-OC2: An owner receives an assessment of every outside pull request that meets the bar

```gherkin
Given a project has opted in to outside contributions
When an outside contributor's ready pull request passes the model-free checks
Then the project's owners are addressed on the pull request with a summary, a view of whether the head is safe to adopt, a judgment of the bar's judged requirements and a recommendation to adopt or decline, marked as a model's judgment of outside text given as advice
And no tool-capable agent has read the pull request's text
When the contributor pushes a new head
Then the new head is checked, screened and assessed in its own right before it reaches the owners
But when screening judges the head unsafe
Then the owners are addressed on the pull request with the head marked as flagged and no model-written summary of its text
```

## Known caveats

- Screening and the assessment guarantee nothing. Screening lowers, but does
  not remove, the chance that a manipulative contribution reaches an owner as
  `safe`. The assessment is the judgment of a model that read outside text:
  having no tools bounds what that model can do, not whether its judgment is
  right (`project/instrukt/spec/feature/screening/capability-free-calls`,
  Known caveats). What the owner decides on is stated in
  `project/instrukt/spec/feature/work/contribution-adoption`.
- The assessment and the owners' decisions are posted on the pull request, so
  on a public repository they are publicly visible.

## See Also

- [project/instrukt/spec/feature/work/contribution-adoption](../work/contribution-adoption.md)
- [project/instrukt/spec/feature/runner/pull-request-review](pull-request-review.md)
