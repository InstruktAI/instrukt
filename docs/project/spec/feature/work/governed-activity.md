---
description: The always-on record of governed actions agents and people take through instrukt, attributed to actor, model and doctrine window, kept as evaluation evidence on every deployment.
delivered_by: [domain-event-ledger-and-behavioral-evals]
---

# Governed Activity — Spec

## What it is

A developer learns how agents use instrukt's governed tools under each
doctrine window and model, on every computer and company guest where instrukt
runs. Governed activity is the record of those actions, kept as evaluation
evidence beside the work record and read through evaluation
(`project/instrukt/spec/feature/work/eval-query`,
`project/instrukt/spec/feature/work/eval-report`).

Governed activity is not diagnostic logging. Logs serve finding defects and
follow the configured log level (`sdlc/policy/observability`); governed
activity is kept whatever the log level, on every deployment.

## Canonical fields

### Governed actions

A governed action is one invocation of an instrukt command by an agent or a
person, including reading a command's help and an invocation refused at
admission, and each session the runner starts or wakes for a role. Scheduler
wake-ups and maintenance the runner performs for no actor are not governed
actions.

### What an entry states

Each entry states:

- when and on which computer the action happened;
- the session it came from, where the caller is recognized;
- the acting role, the model and its version, and whether a person was
  involved, as far as instrukt knows them;
- the project or company it concerns;
- the doctrine window in force, identified by the eval fingerprint
  (`project/instrukt/spec/feature/publication/eval-fingerprint`);
- which action it was and the thing it concerned;
- how it ended: completed, refused or failed, with the identifying code of the
  refusal or failure;
- where the action produced one, a reference to the commit, artifact, stamp or
  record it produced.

What instrukt does not know stays unknown; nothing is inferred to fill it.

### Pointers, not payloads

An entry names what was acted on; it never copies it. Snippet, artifact,
workspace and message bodies, argument text beyond the identity of the thing
acted on, tool inputs and results, output and credentials are never kept.

### Recording leaves the action unchanged

Recording never changes what a command does, answers or exits with, and adds
no wait a caller can notice, also while the runner or other commands are
writing. When an entry cannot be kept, the command completes exactly as it
would without recording; the lost entry is a diagnostic, not a command failure.

### Every deployment, its own record

Personal computers, Linux nodes and company guests each keep their own
governed activity, whichever runtime runs the agent and also for plain
terminal use. A company's governed activity belongs to that company and is
reported only under it.

### Lifetime

Entries are immutable and kept for the long term; none expires automatically.

## Use cases

### UC-GA1: A developer's evaluation sees governed activity from every deployment

```gherkin
Given an agent ran instrukt commands in a company guest whose diagnostic logging is silenced
And one of those commands was refused at admission
When the developer examines that company's governed activity on the guest
Then each command appears with its session, role, model, doctrine window and how it ended
And the refused command appears as refused with its reason code
```

## See Also

- [project/instrukt/spec/feature/work/eval-query](eval-query.md)
- [project/instrukt/spec/feature/work/runtime-activity](runtime-activity.md)
- [project/instrukt/spec/domain/work](../../domain/work.md)
