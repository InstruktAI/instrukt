---
description: A person co-reviews a pull request with instrukt's independent reviewer on GitHub — by mention, native review, inline comment or thread reply — owners gate a pull request's final approval once involved, and co-review can revise the verdict of a commit until it reaches the canonical branch.
delivered_by: [github-pr-coreview]
---
# Review Conversation — Spec

## What it is

A person reviewing a pull request that instrukt's independent reviewer reviews
reviews it together with that reviewer, in GitHub's own review tools. What they
write reaches the reviewer, the reviewer answers where they wrote, and where
their point holds the reviewer's findings and verdict take it in — also after
the reviewer published a verdict, for as long as the reviewed commit has not
reached the canonical branch. The verdict stays the independent reviewer's. Once
an owner is involved in a pull request, its final approval is theirs as well.

## Canonical fields

### Pull requests

| Pull request | Its independent reviewer |
| --- | --- |
| A todo's pull request (`project/instrukt/spec/feature/work/github-record`) | The reviewer of the todo's build review. |
| A pull request under automatic review (`project/instrukt/spec/feature/runner/pull-request-review`, Which heads are reviewed) | The reviewer that answers its head's review request. |

Any other pull request has no independent reviewer, and nothing written on it
reaches one.

### What reaches the reviewer

Input is a comment, a native pull-request review (its body and its inline diff
comments) or a reply in a review thread, as
`project/instrukt/spec/feature/work/github-record` (Comments addressed to
instrukt) defines it. On a pull request this spec covers, input reaches its
independent reviewer when it:

- mentions the reviewer App's handle;
- is a native pull-request review or one of its inline diff comments; or
- is a reply in a review thread the reviewer bot started.

No handle is needed on an inline comment or a thread reply. Admission of the
input's text — its writers, bot exclusion, the fixed reply for a person without
write access, HTML-comment stripping and the screening of other people's text
around it — is `github-record`'s, Comments addressed to instrukt, applied
unchanged. Each piece reaches the reviewer once, with its writers' GitHub
identities and its place on the pull request: the thread, and for an inline
comment the diff position it was written on. Input that arrives before the
reviewer's verdict on the current head is part of that review.

What wakes the reviewer to a piece names only where it is — the pull request,
its head, the thread and the diff position — and never carries its words. The
reviewer reads the admitted input from GitHub as input it judges; its
assignment stays instrukt's text alone.

### The reviewer's answer

The reviewer answers each piece where it was written, as the reviewer bot. It
records a new version of the commit's verdict only when its report or its
verdict changes, as when it adopts a point as a finding; an answer, an
explanation or a point it rejects is a reply and records nothing. How it judges
input, whose product or intent decision it accepts as decided, how such a
decision on a todo's pull request reaches the todo's orchestrator, and when it
asks an owner a question are its review procedure's
(`sdlc/procedure/lifecycle/review`).

### Owner gate

Owners are the project's owners as `github-record` (Comments addressed to
instrukt) defines them. An owner is involved in a pull request once the reviewer
asks them a question on it, or once their own input on it reaches the reviewer.

From then until its commit reaches the canonical branch, the pull request is
owner-gated: no head of it is approved until an owner approves that head there,
or the reviewer carries an owner's approval to it.
A pull request no owner answers stays held. The reviewer's verdict stays its
own and stays required: an owner's approval adds to it and never replaces it. A
collaborator who is not an owner co-reviews and releases nothing. A pull request
no owner is involved in is approved by its reviewer alone.

An owner approves a head by an approving review on the pull request; on a pull
request they authored, which GitHub does not let its author approve, they
approve in words to the reviewer. The approval is of the head it was given on,
and keeps the owner's GitHub identity and the review or comment it was given
in. The reviewer may carry an owner's approval to a later head only when that
head does nothing but address what the owner agreed; the carried approval keeps
its original owner's attribution.

Until an owner-gated head holds an owner's approval, given on it or carried to
it, it does not carry instrukt's approving review status on GitHub; the
reviewer's own review of it still shows
its verdict. What an owner-gated head holds back from the canonical branch
belongs to `project/instrukt/spec/feature/workflow/integration-gate`.

### Owner-review setting

A project can require an owner's approval on every reviewed pull request. With
its owner-review setting on, every pull request this spec covers is owner-gated
from its first review, as if an owner were involved from the start. The setting
governs only that final approval: preparation reviews, review rounds that
request changes and reviews of commits outside a pull request are unaffected.
It is off unless the project turns it on, and then the owner gate engages only
as above. Its key belongs to
`project/instrukt/spec/feature/configuration/layered-configuration`.

### Revision of the verdict

While the canonical branch does not contain the reviewed commit, co-review that
changes the reviewer's judgment leads to a revised verdict with its complete
revised report — also after the earlier verdict was recorded or stamped and
after the work was handed to the integrator, and including an approval replaced
by a change request. The revised verdict becomes the commit's current verdict
and is published over the earlier one as every current verdict is: for a todo's
pull request as its build review (`github-record`), for a pull request under
automatic review as its review and review status
(`project/instrukt/spec/feature/work/github-apps`, Verdict publication), where
the pull request's author meets its findings. How a todo's work returns to
address them belongs to `project/instrukt/spec/feature/workflow/delivery-cycle`;
what a current change-requesting verdict holds back belongs to
`integration-gate`.

Co-review that reaches the reviewer of a reviewed commit wakes the reviewer that
recorded its current verdict, in its own thread, which is kept while the commit
is not on the canonical branch
(`project/instrukt/spec/feature/runner/thread-retention`). When that thread is
gone, a successor reviewer of the commit is started instead. What a successor
reads of the original before it revises, and when it reviews the commit afresh
instead, are its review procedure's (`sdlc/procedure/lifecycle/review`).

Which version of a verdict is current and which revisions are admitted belong
to the verdict's owner: for a pull request under automatic review,
`github-apps` (Review evidence; Admission of review evidence); for a todo's pull
request, whose verdict is the todo's build-review verdict,
`project/instrukt/spec/feature/work/stamps`. Co-review never makes the person,
the authoring session or the orchestrator the reviewer of a commit.

## Use cases

### UC-CR1: Co-review a pull request with its reviewer

```gherkin
Given a developer's pull request is reviewed by instrukt's independent reviewer
When a collaborator with write access reviews it on GitHub, comments on its diff or replies in the reviewer's review thread
Then the reviewer receives what they wrote without being mentioned in each comment
And the collaborator is answered by the reviewer bot where they wrote
But when a bot account or a person without write access writes it
Then the reviewer receives nothing
```

### UC-CR2: Revise a verdict through co-review before delivery

```gherkin
Given a developer's pull request head carries the reviewer's approving verdict and has not reached the canonical branch
When a collaborator's co-review shows the reviewer a defect it verifies
Then the reviewer's change-requesting verdict with its revised findings becomes the commit's current verdict
And the pull request shows that change-requesting review in place of the approval
But when the reviewer finds the collaborator's point mistaken
Then it answers with its evidence and the commit's verdict keeps its current version
```

### UC-CR3: Hold a pull request for its owner once they are involved

```gherkin
Given a developer owns their project's repository and a pull request is reviewed by instrukt's independent reviewer
When the developer co-reviews the pull request, or the reviewer asks them a question on it
Then no head of the pull request is approved until the developer or another owner approves it there, or the reviewer carries an owner's approval to it
And it stays held while no owner answers
But a pull request no owner is involved in is approved by its reviewer alone
```

### UC-CR5: Require an owner's approval on every reviewed pull request

```gherkin
Given a developer owns their project's repository and turns on the project's owner-review setting
When a pull request of the project is reviewed and its reviewer approves it
Then that head is not approved until the developer or another owner approves it there, or the reviewer carries an owner's approval to it
But when the reviewer requests changes
Then the setting changes nothing about that round
```

## See Also

- [project/instrukt/spec/feature/work/github-apps](github-apps.md)
- [project/instrukt/spec/feature/work/github-record](github-record.md)
- [project/instrukt/spec/feature/runner/pull-request-review](../runner/pull-request-review.md)
- [project/instrukt/spec/feature/workflow/integration-gate](../workflow/integration-gate.md)
