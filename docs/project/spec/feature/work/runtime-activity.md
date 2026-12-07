---
description: Compact facts about what agents did directly in their runtime, captured off the command path and kept as evaluation evidence after the runtime deletes the thread.
delivered_by: [domain-event-ledger-and-behavioral-evals]
---

# Runtime Activity — Spec

## What it is

Agents also act outside instrukt: they run commands, change and search files,
search the web and call tools directly in their runtime. Runtime activity is a
compact record of those acts per session, taken after the fact from the
runtime's own durable store and kept as evaluation evidence after the runtime
deletes or compacts the thread. It lets evaluation see sessions that used no
governed tool (`project/instrukt/spec/feature/work/governed-activity`).

Runtime activity holds no dialogue; conversation text belongs to history
(`project/instrukt/spec/feature/runner/history`).

## Canonical fields

### Facts kept

For each runtime act of a supported kind (command execution, file change,
file search, web search, and a tool call to an MCP server or another runtime
tool) one fact states its session, the kind of act, its compact target, how
it ended (status, and the exit code of a command) and when it happened.

| Kind | Compact target |
| --- | --- |
| Command execution | The program and its subcommand |
| File change, file search | The path touched or searched |
| Tool call | The server and tool name |
| Web search | None beyond the kind |

Conversation text, reasoning, command arguments, command output, diffs, file
contents, search queries, and tool inputs and results are never kept.

### Capture off the command path

Capture runs in the background on each computer through the selected
runtime's optional behavioral-activity capability
(`project/instrukt/spec/feature/runtime/adapter`). It never runs on a
command's path and never reads a live session. It covers the sessions the
runtime exposes for this home's projects and companies. Facts once captured
remain after the runtime deletes or compacts its own store.

### Completion for thread retention

Thread retention deletes a runtime thread only after the behavioral-extraction
owner confirms durable completion for the thread's exact current revision
(`project/instrukt/spec/feature/runner/thread-retention`, Behavioral-fact
extraction boundary). Runtime activity is that owner. It confirms completion
once every act of that revision is kept, or once it examined that revision and
found none. Otherwise it answers pending, unsupported, disabled or failed with
the cause. It never confirms a revision it has not examined.

### Runtimes without the capability

On a runtime that offers no behavioral-activity capability nothing is
captured, and evaluation states that limitation for the computer and runtime.
Absent facts are never presented as absent activity.

### Isolation and lifetime

A company's runtime activity belongs to that company; who may read it is
`project/instrukt/spec/feature/work/eval-query`, Computers and companies.
Facts are immutable and kept for the long term; none expires
automatically.

## Use cases

### UC-RA1: A developer keeps an agent's runtime behavior after its thread is deleted

```gherkin
Given an agent session on a runtime that offers behavioral activity ran commands and searched the web
And thread retention has since deleted that thread
When the developer examines the session's runtime activity
Then each command appears with its program, subcommand and exit status
And the web search appears as a web search
And none of the conversation, command output or search text is present
```

## See Also

- [project/instrukt/spec/feature/work/governed-activity](governed-activity.md)
- [project/instrukt/spec/feature/work/eval-query](eval-query.md)
- [project/instrukt/spec/feature/runner/thread-retention](../runner/thread-retention.md)
- [project/instrukt/spec/domain/work](../../domain/work.md)
