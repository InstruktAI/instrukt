---
description: Runtime-neutral deletion of finished, quiet threads under one shared retention window, with durable human-dialogue capture and protected work kept.
---
# Thread Retention — Spec

## What it is

Thread retention releases the runtime storage occupied by finished work.
The runner selects threads for deletion under the computer owner's admitted
retention settings; the selected runtime performs deletion through its optional
non-live purge capability and owns its lifecycle and storage cleanup
(`project/instrukt/spec/feature/runtime/adapter`). Sidebar archiving is not the
retention outcome.

The search-layer distinction is
`general/concept/conversation-search-layers`. Long-term dialogue capture is
owned by `project/instrukt/spec/feature/runner/history`.

## Canonical fields

### Shared retention window

<!-- planned-change:configurable-thread-retention-window -->
One finished-and-quiet retention window applies equally to human–agent dialogue
and background-only work. Dialogue classification changes the cold-capture
requirement, not the window. Configuration owns
the admitted setting, off state and conversion of earlier retention
settings (`project/instrukt/spec/feature/configuration/layered-configuration`).
An off window deletes no thread. An enabled window requires
the selected runtime's purge capability; unsupported capability is distinct
from an unavailable runtime.
<!-- change:configurable-thread-retention-window -->
The runner applies the operator's chosen window to both human dialogue and
background-only work. Each pass measures elapsed time from the thread's
finish and latest activity, even when those predate a change to the window.
Shortening the window can make existing threads eligible on the next pass.
All capture, extraction and protection requirements still apply.

Configuration supplies the admitted window or disables retention
(`project/instrukt/spec/feature/configuration/layered-configuration`).
With retention off, the runner deletes no thread. An enabled window requires
the selected runtime's purge capability. Unsupported capability is distinct
from an unavailable runtime.
<!-- /planned-change:configurable-thread-retention-window -->

### Eligibility for every thread category

The runner considers only threads returned by the selected runtime's retention
inventory for registered projects on the computer. That inventory includes
automated and child threads that the runtime exposes for those projects.
Project/company listing is owned by the runtime and publication contracts;
retention does not discover projects by searching foreign stores.

A thread is eligible only when the runtime confirms it finished and quiet:
not running, queued, snoozed, or waiting on a person's input or approval.
Both the finishing time and most recent activity must be at least the
shared window old. Any post-finish activity restarts the quiet clock.
Unknown finishing time, activity, quietness or dialogue classification leaves
the thread undeleted.

### Capture before dialogue deletion

The runner deletes a human–agent thread only after history confirms durable
capture of that thread's latest retained content. An earlier capture, an
attempted extraction, or a scheduled batch is insufficient. Missing, failed,
incomplete or stale capture keeps the runtime thread. Classification and
source freshness come through the neutral runtime boundary; the runner
interprets no vendor storage fields.

Pure A2A, subagent and untouched automated threads require no cold capture.
They are deleted only after the same shared window and while no live parent depends
on them. A human-coached automated thread belongs to the dialogue category,
not the capture-free category.

### Behavioral-fact extraction boundary

The pre-deletion boundary composes with periodic extraction of compact
behavioral facts before the source content disappears. Retention exposes that
boundary; the extraction owner decides which facts are retained and whether
their extraction is complete. Only that owner's durable completion matching
the exact home, source incarnation, full native loss set and execution
revisions releases deletion. Changed revisions require a new matching answer.
An absent implementation or store, absent wiring, disabled or unsupported
extraction, pending or failed extraction, and unavailable or nonmatching
completion all defer deletion with their cause. Completion with no facts
still requires the extraction owner to have examined the matching revision;
absence is not empty successful extraction.

This handoff applies to dialogue and background-only threads independently
of history's durable dialogue capture. Retention queries completion read-only;
it neither starts extraction work nor opens the activity stores. It does not
copy agent-to-agent communication, raw tool
payloads or behavioral facts into cold conversation history, and retention
implements no activity collector or evaluation report. Completion-query
ownership and the independently supplied extractor are
`project/instrukt/spec/domain/runner`, Behavioral-extraction handoff. An
unavailable extractor is a runtime deferral, not a reverse work prerequisite.

The extraction owner is work's runtime activity
(`project/instrukt/spec/feature/work/runtime-activity`, Completion for thread
retention). On a runtime that offers behavioral activity, a thread whose
exact execution revisions are examined is no longer deferred for want of an
extraction owner.

### Protected threads

Whatever its age or category, a thread is never deleted when:

- a person pinned it;
- a standing responsibility holds it through a current binding, standing runtime
  binding or manual reservation; or
- work associates it with a non-terminal todo, including that todo's recorded
  creator session, role bindings, task-plan writer and execution claim; or
- work records it as the reviewing session (`review_versions.reviewer`) of a
  standing head verdict whose commit is not yet contained in the project's
  canonical branch (`project/instrukt/spec/feature/work/review-conversation`,
  Revision of the verdict; failing closed and keeping the thread protected if
  git cannot answer canonical containment).

Work owns which todos are non-terminal and their recorded session identities
(`project/instrukt/spec/domain/work`). Standing binding ownership is
`project/instrukt/spec/feature/runner/procedure-standing-agent`.
Creator protection uses the neutral recorded session ID; it performs no prose
parsing or relay resolution.

The protection and capture conditions cover every thread affected by a native
deletion, including any children the runtime deletes with a parent. A deletion
whose affected set cannot meet the conditions is deferred. The adapter rechecks
the relevant runtime observation before mutation; a changed observation keeps
the thread for a later pass. The runner never finishes a thread to make it
eligible for retention.

### Bounded maintenance and failures

Each pass attempts a bounded number of deletions, longest quiet first, leaving
the backlog for later passes. Dispatch, event reactions and unrelated commands
do not wait on maintenance. A tick that owns a pass returns its outcome within
its wait; work that cannot fit that wait follows
`sdlc/principle/architectural-defaults`.

An unreadable standing or work protection answer withholds deletion; an
unreadable project inventory withholds that project's deletion. A failed purge
does not count as success. The runtime owns confirmation of deletion and
native cleanup; request acceptance alone does not establish reclaimed disk
space. Unavailability leaves the thread for retry. Unsupported capability and
failed, deferred or completed outcomes remain distinguishable to the operator.

Maintenance adds no agent session, message or event. Pass outcomes stay
ephemeral (`sdlc/policy/state-storage`): kept in memory across passes within a
runner session and emitted via structured logs, with no persisted retention
database or lock file and no persisted pass outcome read by `instrukt status`
or `instrukt events status`.

## Use cases

### UC-TR1: A developer releases finished runtime work while preserving dialogue

```gherkin
Given a developer enabled retention on their computer
And their registered project has finished human–agent dialogue quiet beyond the shared retention window
When maintenance considers that thread
Then the runner selects it for deletion only after history confirms durable capture of its latest dialogue
But the runner keeps it if capture is missing, stale or failed
And the runner keeps it if it is pinned, held by a standing responsibility or associated with open work
And renewed activity keeps it until the quiet window has elapsed again
```

## Known caveats

- A runtime can expose fewer threads than its private store contains. Threads
  outside its retention inventory are outside the sweep.
- Company homes outside registered-project discovery remain outside this sweep;
  company history capture does not authorize widening project discovery.
- Cold conversation history contains no tool output, diffs, reasoning or pure
  A2A communication. Compact behavioral facts belong to a separate extractor
  under its own contract, not a copy of that execution detail in history.
  The history capability preserves dialogue text, not a resumable runtime.
- Native deletion and physical file compaction are different outcomes. Native
  runtime cleanup can release content before its database file shrinks.
- Native provider transcript storage, retention settings and separate cleanup
  are outside this retention capability.

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/domain/runtime](../../domain/runtime.md)
- [project/instrukt/spec/feature/runtime/adapter](../runtime/adapter.md)
- [project/instrukt/spec/feature/runner/history](history.md)
- [project/instrukt/spec/feature/configuration/layered-configuration](../configuration/layered-configuration.md)
