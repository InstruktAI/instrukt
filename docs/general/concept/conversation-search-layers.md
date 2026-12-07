---
description: Three conversation search layers separate business conversations, temporary active work, and long-term human–agent dialogue.
---
# Conversation Search Layers — Concept

## What

Conversation search follows the purpose and owner of the conversation rather
than putting every available message into one archive.

| Layer | Material | Search surface | Retention purpose |
| --- | --- | --- | --- |
| Business conversations | Human-to-human discussion and company channels | The business chat application's connectors | The application remains the source of record; channel history is not duplicated into the cold dialogue archive. |
| Active work | Human and agent inputs to agents, delegated tasks, subagents, automated runs, tool traces and diffs | The active runtime's search | A temporary hot window supports current work; finished, quiet work becomes eligible for runtime cleanup under its retention contract. |
| Human–agent dialogue | Direct dialogue, human coaching of otherwise automated work, and the agent's handling of a human request in a connected conversation | A cold text-only history store | Multi-year sense-making retains the human exchange after the runtime's hot work is gone. |

Pure agent-to-agent work belongs to the active-work layer. A human entering an
automated conversation to coach it makes that conversation relevant to the
dialogue layer. Retaining how an agent handled a connected business request
does not turn the business application's surrounding channel history into
cold dialogue.

These layers describe search responsibility independently of a runtime,
project, storage engine or chat provider. A system's feature contracts own
selection evidence, capture guarantees, isolation and cleanup conditions.

An agent searches the active-work layer through the configured runtime
action below, and the human–agent dialogue layer with
`instrukt history search` where the history module is on.

<!-- @config: runtime.look_around -->

## Why

The layers answer different questions: what people said in the business,
what current work did, and what a person and an agent learned together.
Separating them keeps operational noise out of long-term sense-making,
avoids maintaining a second business-chat archive, and lets a runtime release
heavy temporary work without losing the human dialogue worth keeping.
