---
description: How evaluation evidence is composed — governed actions recorded at the CLI boundary, session attribution at the runner's start, runtime acts captured in runner maintenance, all kept in the activity store and read through evaluation lenses, the report and thread retention's completion query.
delivered_by: [domain-event-ledger-and-behavioral-evals]
---

# Evaluation Evidence — Design

## Required reads

- [project/instrukt/design/architecture/homes](homes.md)

## Purpose

Evaluation evidence is assembled from several owners: the CLI, where every
command passes; the runner, which starts sessions and runs maintenance; the
runtime, which holds what agents did directly; workspace and publication,
which supply what was there to read. This design names where each piece
enters and who decides what. Work owns the evidence, its store and every
answer read from it (`project/instrukt/spec/domain/work`); the behavior is in
`project/instrukt/spec/feature/work/governed-activity`,
`project/instrukt/spec/feature/work/runtime-activity`,
`project/instrukt/spec/feature/work/eval-query` and
`project/instrukt/spec/feature/work/eval-report`.

## Inputs/Outputs

### What enters the activity store

| Evidence | Enters when | Written by | Decided by |
| --- | --- | --- | --- |
| Governed action | A governed command ends, or is refused at admission | The invoking process, at the CLI composition root, through work's recorder | Work: what counts as governed, what an entry holds. The CLI translates the command path, caller and outcome; it decides nothing |
| Session attribution | The runner starts or wakes a session for a role | Work, through the runner-declared session-attribution interface the CLI wires | Runner supplies the facts it already holds at start; work records them |
| Runtime acts and capture bookkeeping | A runner maintenance pass, on the home for running something at a time | Work, through the runner-declared behavioral-extraction interface the CLI wires | Runner decides when and how much per pass; work decides which acts are kept; the runtime adapter reads its own store |

Nothing else writes the store. The upgrade boundary migrates it
(`project/instrukt/spec/feature/runner/module-installation`).

### What is read from it

| Reader | Reads | Through |
| --- | --- | --- |
| `instrukt eval query <lens>` | The lens over this computer's evidence and work record, plus counts from other computers | Work's lens answers; other computers through the runner's fleet query |
| `instrukt eval report` | The same measures beside delivery outcomes | As for the lenses |
| Thread retention | Whether the exact execution revisions of a loss set are examined | The runner-declared completion query work implements (`project/instrukt/spec/domain/runner`, Behavioral-extraction handoff) |
| Another computer | Counts only; never an entry, a session or workspace list, or a company's evidence | Work's evaluation answer, returned unread by the runner |

### Suppliers

| Supplier | Supplies | Contract |
| --- | --- | --- |
| runtime | The optional non-live behavioral activity capability: compact acts per session with the execution revision examined | `project/instrukt/spec/feature/runtime/adapter` |
| runtime | The caller's session reference, recognized without runtime I/O | `project/instrukt/spec/feature/runtime/adapter`, `caller_identity` |
| configuration | The caller's recorded assignment and admission, including the company boundary on evaluation reads | `project/instrukt/spec/feature/configuration/roles-and-capabilities` |
| publication | The eval fingerprint in force and per published commit; the snippets currently published | `project/instrukt/spec/feature/publication/eval-fingerprint`, `project/instrukt/spec/domain/publication` |
| workspace | Each living workspace with its recorded extractions and storage location, through its typed listing | `project/instrukt/spec/domain/workspace` |
| runner | When capture runs; the session facts at start or wake; the fleet query and membership record | `project/instrukt/spec/domain/runner` |
| company | The home's scope, operator or a company's, read by the runner's evaluation responder and supplied by the CLI to the lenses and report | `project/instrukt/spec/domain/runner`, Fleet query and membership |

## Invariants

- **Recording stays off the work record.** No governed action, attribution or
  capture opens `state/instrukt.db` for writing or takes `state/writer.lock`.
  A governed read stays as free of the work record's writer as it was.
- **No runtime I/O on the command path.** The recorder uses what the CLI has
  already resolved: the caller's session from the environment, its recorded
  assignment, the current eval fingerprint. A model the runtime must be asked
  for is not fetched; it is joined at read time from session attribution or
  from what capture observed for the session.
- **Recording cannot change a command.** The recorder runs after the
  command's own outcome is settled, or after admission refused it, and every
  recorder failure ends as a diagnostic.
- **Capture is maintenance.** It runs only in the runner's maintenance, never
  on a command or a live path, and reads the runtime's store only through the
  runtime's non-live capability.
- **Retention asks; it does not collect.** Thread retention reads the
  completion answer only; it starts no capture and opens no evidence.
- **A company's evidence stays where it is.** It is never in a fleet answer,
  and a company environment asks no other computer: where company answers the
  home's scope as a company's, the runner neither answers evaluation requests
  nor joins the fleet membership record, and the lenses and report cover this
  computer alone, as history's search there joins no shared fleet transport.
- **Lenses state facts.** Counts and precedence are computed; whether they
  depart from doctrine is the reader's judgment
  (`general/principle/intelligence-boundaries`).

## Primary flows

1. An agent runs `instrukt docs get <id>`. The CLI parses, admits and runs it,
   then hands work's recorder the action, the acted-on identity, the outcome
   and the caller facts it holds. The recorder appends one entry in one short
   transaction and the process exits with the command's own status.
2. An agent's command is refused at admission. The CLI hands the recorder the
   refusal and its code before it reports the refusal.
3. The runner starts or wakes a session for a role. Through the
   session-attribution interface it hands work the session, role, selected
   model, project or company and the eval fingerprint in force; work appends
   the attribution.
4. A runner maintenance pass asks work to capture within the pass's bound.
   Work asks the selected runtime's behavioral activity capability for the
   sessions of this home's projects and companies whose execution content
   changed since its last position, keeps the compact acts it selects, the
   model the runtime reports for each session and the project or company of
   the checkout each session belongs to, and records each session's
   examined execution revision with its new position, one short transaction
   per batch.
5. Thread retention asks whether the exact revisions of a loss set are
   examined. Work compares them with the recorded examined revisions and
   answers completed, pending, unsupported, disabled or failed.
6. A developer asks a lens. Work answers from this computer's evidence and
   work record, and from the counts other computers return through the fleet
   query, and states every limitation.

## Failure modes

- **The store is busy beyond the recorder's bound, damaged, or at another
  schema version.** The entry is lost and a diagnostic names why; the command
  is unchanged. `instrukt install --check` reports an older or newer store,
  and evaluation reads refuse it with the same door as other stores.
- **The runtime offers no behavioral activity.** Nothing is captured,
  retention's completion answer is unsupported and keeps the thread, and
  lenses and the report state the limitation for that computer and runtime.
- **Capture fails or falls behind.** The pass's failure goes to structured
  logging and nothing persists it; completion stays pending, so retention
  keeps the thread. Nothing is lost while the runtime still holds it.
- **Another computer answers in an older form.** Its delivery outcomes count
  and its behavior measures are a limitation of the report, never zeros.

## See Also

- `project/instrukt/adr/0007-separate-activity-store-for-evaluation-evidence`
- [project/instrukt/spec/domain/work](../../spec/domain/work.md)
- [project/instrukt/spec/domain/context-map](../../spec/domain/context-map.md)
