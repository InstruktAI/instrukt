---
description: Opt-in human sign-off, bound to current preparation, before a todo classified as crossing a one-way door is built or landed.
---

# Irreversible Work Sign-off — Spec

## Required reads

- [project/instrukt/spec/feature/workflow/preparation](preparation.md)

## What it is

A developer can require that repository work an agent has classified as
irreversible — work whose harm reverting the commit cannot undo — waits for a
human sign-off before it is built and before it is handed off for landing.
The requirement is off unless the developer turns it on; with it off,
classified work proceeds autonomously.

## Canonical fields

### Classification

Whether a todo crosses a one-way door is an agent's judgment, recorded on the
todo by the preparation and review lanes and shown in its ledger. The workflow
reads the recorded classification and never infers, grades or derives it
(`general/principle/intelligence-boundaries`). The record, its attribution and
its history belong to `project/instrukt/spec/domain/work`.

### When sign-off is required

Sign-off is required for a feature, change or bug todo while both hold:

- the todo is classified irreversible, and
- the effective sign-off setting for its project is on. The setting is off in
  the home by default, and a project inherits the home unless it sets its own
  value (`project/instrukt/spec/feature/configuration/layered-configuration`).

Task todos are outside this gate: every task run already waits for a human
approval of its current task plan (Approval gates, in the required read).

### What it blocks

While sign-off is required and no human sign-off of the todo's current
preparation is recorded:

- build start is refused, and the runner does not dispatch the todo into build;
- hand-off of a candidate for landing is refused, including for a todo
  classified after its build started;
- the todo waits for a person, which the ledger and its GitHub `Needs you`
  marker show (`project/instrukt/spec/feature/work/github-record`).

The wait and its sign-off apply the same way whether it begins at build entry
or, for a todo classified after its build started, at hand-off.

A refusal names the door: a human sign-off of the current preparation
(`general/principle/trust-and-guardrails`).

### Currency

A sign-off is bound to the preparation it signed off. A new version of any of
the todo's intent or preparation artifacts — intent, requirements, diagnosis,
architecture or plan, whichever the todo carries, on a planned or a
fast-tracked todo — leaves the sign-off stale, and the gate waits for a new
one; a sign-off is never carried to revised preparation. Build commits leave a
current sign-off current. The gate reads the classification and the setting
when build starts and at hand-off, so a change to either takes effect at the
next of those points.

<!-- planned:outside-pr-intake -->
For an adopted change the current input binds the source decision and
proposal. The existing-work entry is a sign-off boundary on classification.
An owner adopting a proposal supplies no sign-off for execution or delivery
(`general/policy/leadership`).
<!-- /planned:outside-pr-intake -->

### Who signs off

Only a human approval record satisfies the gate, from either source that work
attributes — a human statement in a session recorded by an agent, or a project
owner's action on GitHub (`project/instrukt/spec/feature/work/approvals`).

## Use cases

### UC-IS1: Irreversible work waits for a developer's sign-off before it is built

```gherkin
Given a developer requires sign-off for irreversible work in their project
And an agent has classified a prepared todo there as irreversible
When the todo's preparation completes
Then the todo is not built
And it shows that it waits for a person
When the developer signs off its current preparation
Then its classification no longer holds it back from build
But when its preparation is revised after the sign-off
Then the todo is neither built nor handed off for landing until the developer signs off again
```

### UC-IS2: Irreversible work proceeds autonomously when no sign-off is required

```gherkin
Given a developer has not turned on sign-off for irreversible work
And an agent has classified a prepared todo as irreversible
When the todo's preparation completes
Then its classification does not hold it back from build or landing
```

## See Also

- [project/instrukt/spec/domain/workflow](../../domain/workflow.md)
- [project/instrukt/spec/feature/runner/work-dispatch](../runner/work-dispatch.md)
