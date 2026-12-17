---
description: A project owner adopts an assessed outside pull request as a todo that carries the contributor's commits with their authorship, or declines it; only an owner's decision on the current head counts.
delivered_by: [outside-pr-intake]
---
# Contribution Adoption — Spec

## What it is

An owner decides what becomes of an outside contribution once it has been
assessed (`project/instrukt/spec/feature/runner/outside-contributions`). They
adopt it or decline it. The assessment advises that decision and does not
make it: the owner decides on their own reading of the pull request. Adoption makes the outside proposal the project's own
work: a todo whose intent is the pull request and whose work carries the
contributor's commits. From there the ordinary lifecycle takes it, with
independent review, live verification and the integrator. Its pull request is
owner-gated under the owner gate's own rules
(`project/instrukt/spec/feature/work/review-conversation`, Owner gate). The
project's agents address findings in the todo's own work, without access to
the contributor's fork. No other path merges an outside pull request as it is.

## Canonical fields

### The decision

| Decision | Outcome |
| --- | --- |
| Adopt | A todo is created for the contribution. The contributor is told on their pull request where the work continues, and the pull request stays open until the work is delivered. |
| Decline | The contributor is told the owner's decision on their pull request, and the pull request is closed with it. No todo is created. |
| None yet | The pull request waits. Nothing is created. |

Only the project's owners decide, as
`project/instrukt/spec/feature/work/github-record` (Comments addressed to
instrukt) defines them. Anyone else's decision, a collaborator's included,
adopts and declines nothing. A decision applies to the head it was given on.
While a newer head of the pull request has not been assessed and decided,
the decision adopts nothing.

Adoption is the owner's authorization for the project's agents to read the
contribution. It is the owner's to give for any head put to them, a head that
screening flagged included, and no screening verdict or assessment gives it
in their place.

<!-- planned:outside-pr-intake -->
The project App shows the full head and a fresh offer identifier, asks
owners to inspect the original change and check the intent for publication,
and gives two standalone comment forms, `adopt <head> <offer>` and
`decline <head> <offer>`. Only a whole command on that source after
the current offer counts. Work verifies the live comment, every writer's
owner standing and the ready comparison again before recording the first
valid action in discussion order. Missing history leaves the decision
unsettled. A returning head needs its new offer.

Currency ends at the last live observation. A concurrent push cannot
change admitted material. A decline closes only the observed proposal.
If that close overtakes a push, work reopens the replacement for intake.
<!-- /planned:outside-pr-intake -->

### The adopted todo

| Part | Value |
| --- | --- |
| Intent | The pull request's title, description and link, with the owner's adoption recorded as the decision that approved it. |
| Work | The contributor's commits from the adopted head, each keeping the contributor as its author. |
| Lifecycle | Continues from independent review of the adopted head. Where an adopted todo's lifecycle starts is workflow's (`project/instrukt/spec/domain/workflow`). |

When the work is delivered, the contributor's commits reach the canonical
branch with the contributor as their author, and the outside pull request is
closed with a link to the delivered change. A push to the contributor's fork
after adoption reaches nothing: the pull request is bound to the todo, and the
link on their pull request says where the work now continues.

## Use cases

### UC-CA1: An owner adopts an outside contribution as project work

```gherkin
Given an outside contributor's pull request has been assessed and put to the project's owners
When an owner adopts its current head
Then a todo exists whose intent is the pull request and whose work carries the contributor's commits with the contributor as author
And the contributor is told on their pull request where the work continues
And the pull request stays open
But when someone who is not an owner adopts it
Then no todo is created and the pull request is unchanged
But when the contributor has pushed a newer head that has not been assessed and decided
Then the owner's decision on the earlier head creates no todo
```

### UC-CA3: An adopted contribution is delivered

```gherkin
Given an owner adopted an outside contribution and its pull request stays open
When the adopted todo's work reaches the canonical branch
Then the outside pull request is closed with a link to the delivered change
But when the contributor pushes to the fork after adoption
Then no agent reads the push and no new assessment is made
```

### UC-CA2: An owner declines an outside contribution

```gherkin
Given an outside contributor's pull request has been assessed and put to the project's owners
When an owner declines it
Then the contributor is told the owner's decision on their pull request
And the pull request is closed with that decision
And no todo is created
```

## See Also

- [project/instrukt/spec/feature/runner/outside-contributions](../runner/outside-contributions.md)
- [project/instrukt/spec/feature/work/todos](todos.md)
