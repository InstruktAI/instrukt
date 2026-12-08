---
description: HTML evaluation reports derived from work evidence with model and process-change provenance.
visibility: public
---
# Evaluation Report — Spec

## What it is

A developer examines delivery quality over time using the evidence already in
the work record. Evaluation accompanies recorded work and has no module switch
or opt-out setting. Reporting is an on-demand view of that evidence.

## Canonical fields

### Evidence source

<!-- planned-change:domain-event-ledger-and-behavioral-evals -->
`instrukt eval report` produces HTML from the work record of each computer the
report covers. The report uses recorded evidence rather than a separate eval
log. There is only something to evaluate where
work passes through the record.
<!-- change:domain-event-ledger-and-behavioral-evals -->
`instrukt eval report` produces HTML from the work record, governed activity
(`project/instrukt/spec/feature/work/governed-activity`) and runtime activity
(`project/instrukt/spec/feature/work/runtime-activity`) of each computer the
report covers. The report uses recorded evidence rather than a separate eval
log. Delivery outcomes exist only where work passes through the record;
behavior measures exist wherever agents act.
<!-- /planned-change:domain-event-ledger-and-behavioral-evals -->

<!-- planned-change:domain-event-ledger-and-behavioral-evals -->
`--since <date>` selects the history range. `--out <path>` selects the HTML
destination, defaulting to the current project’s
`.instrukt/eval/index.html`. With no recorded work, the report says
so.
<!-- change:domain-event-ledger-and-behavioral-evals -->
`--since <date>` selects the history range. `--out <path>` selects the HTML
destination, defaulting to the current project’s
`.instrukt/eval/index.html`; outside a project checkout the report needs
`--out`. With no recorded evidence, the report says so.
<!-- /planned-change:domain-event-ledger-and-behavioral-evals -->

<!-- planned-change:domain-event-ledger-and-behavioral-evals -->
One report covers every project known to the publication state of each
contributing computer, grouped by project, with the current project first. A
project recorded on several computers under the same project slug is one
project in the report. Each computer's part of a project's record is read
from that computer's own work record; the report reads nothing from GitHub,
from an agent runtime's own state or from history. Beyond `--since` and
`--out`, the report takes only the computers to narrow it to, named by their
instrukt computer identities.
<!-- change:domain-event-ledger-and-behavioral-evals -->
One report covers every project known to the publication state of each
contributing computer, grouped by project, with the current project first,
and each company whose governed or runtime activity this computer holds,
grouped by company. A
project recorded on several computers under the same project slug is one
project in the report. Each computer's part of a project's record is read
from that computer's own work record, governed activity and runtime activity;
the report reads nothing from GitHub, from an agent runtime's own store or
from history. Beyond `--since` and
`--out`, the report takes only the computers to narrow it to, named by their
instrukt computer identities.
<!-- /planned-change:domain-event-ledger-and-behavioral-evals -->

<!-- planned-change:domain-event-ledger-and-behavioral-evals -->
Model identity, version and eval fingerprint come from the stamps owned by
`project/instrukt/spec/feature/work/stamps`. Report generation does not
invent missing observations or require conversation transcripts.
<!-- change:domain-event-ledger-and-behavioral-evals -->
For delivery outcomes, model identity, version and eval fingerprint come from
the stamps owned by `project/instrukt/spec/feature/work/stamps`; for behavior
measures, from the attribution governed activity records. Report generation
does not invent missing observations or require conversation transcripts.
Who may request a report covering a company is
`project/instrukt/spec/feature/work/eval-query`, Computers and companies.
<!-- /planned-change:domain-event-ledger-and-behavioral-evals -->

### Evaluation windows

The eval fingerprint identifies the doctrine in force when work was done.
Publication computes it and records it per published commit
(`project/instrukt/spec/feature/publication/eval-fingerprint`). Each
stamp copies the current fingerprint when written; recovered stamps therefore
retain their evaluation window without reconstructing a conversation.
A change of fingerprint starts a distinct comparison window. Model and version
remain separate dimensions, so a model change is distinguishable from a
process-document change.

<!-- planned-change:domain-event-ledger-and-behavioral-evals -->
The report aggregates recorded work by project and evaluation window. It
shows the available review verdicts, rounds and findings, returns for repair,
and human intervention over time. Over time means the windows in order, each
with the time of its first and last stamp; the report adds no finer time
buckets. Windows follow time order, not fingerprint identity: a set that
changes and is later restored yields a window for each period, and the
restoration is a process change of its own, annotated with the commit that
restored it. Process changes are annotated with the commits that changed the
eval set; where the order of the recorded fingerprints cannot be established,
the report names no commit and shows the order as unknown. Missing evidence and incomplete history remain visible limitations
on a comparison.
<!-- change:domain-event-ledger-and-behavioral-evals -->
The report aggregates recorded work and activity by project and evaluation
window. Governed activity carries the fingerprint in force, so activity
without stamps forms a window too. It
shows the available review verdicts, rounds and findings, returns for repair,
and human intervention over time. Over time means the windows in order, each
with the time of its first and last stamp or activity entry; the report adds no finer time
buckets. Windows follow time order, not fingerprint identity: a set that
changes and is later restored yields a window for each period, and the
restoration is a process change of its own, annotated with the commit that
restored it. Process changes are annotated with the commits that changed the
eval set; where the order of the recorded fingerprints cannot be established,
the report names no commit and shows the order as unknown. Missing evidence and incomplete history remain visible limitations
on a comparison.
<!-- /planned-change:domain-event-ledger-and-behavioral-evals -->

Human acts stand outside the model dimension: each window has a row of its
own for them. A human approval given with `--session` is attributed to the
human, not to that session's model, and adds no unknown-model limitation.

The flavor’s activatable `sdlc/procedure/eval-report` runs the command, opens
or serves its HTML and explains changes alongside the commit SHAs that changed
the eval set. The report
does not add a statistical acceptance gate to delivery and does not require a
separate logging service.

### Outcome measures

- **Review verdicts and rounds:** the verdict stamps, approving and not
  approving, with one round per verdict. `needs_work` rounds are counted
  here and nowhere else.
- **Findings:** the distinct findings reports that verdicts bind.
- **Returns for repair:** kickbacks plus approvers' change requests. Review
  rounds that end `needs_work` are not counted again here.
- **Human intervention:** stamps marked `human_involved`, human approvals,
  change requests, and acts whose actor is a person or a GitHub actor.

<!-- planned:domain-event-ledger-and-behavioral-evals -->
- **Behavior:** governed actions taken, the share of sessions with runtime
  activity in which no governed action preceded their first runtime act, and
  the refusal and failure rates of governed actions, per model, as
  `project/instrukt/spec/feature/work/eval-query` defines them for its
  `summary` lens. A computer or runtime without runtime activity is a
  limitation of the measures that need it, never a zero.
<!-- /planned:domain-event-ledger-and-behavioral-evals -->

### Computers in a report

A report covers the whole fleet unless computers are named: every computer
on the runner's fleet membership record (`project/instrukt/spec/domain/runner`)
and this one. Naming computers narrows the report to exactly the named ones;
this computer is in a narrowed report only when it is named. With nothing
named, on a computer with no cluster NATS endpoint configured, the report covers
only this computer and needs no cluster endpoint; when the cluster endpoint cannot
be reached at report time, the report covers only this computer and carries
the limitation that the fleet could not be reached. With computers named, the
report covers them in both cases. The report is never refused for either
reason. A report covering only this computer reads as described above, with
its windows in time order and a restored eval set a window of its own.

Requests and answers travel through the runner's bounded fleet query
(`project/instrukt/spec/domain/runner`), which returns each covered computer's
answer or what it observed instead. A computer answers over the cluster endpoint it already has, from
its own work record and publication state, applying the requested range,
whether or not history is switched on there; a covered computer without a
cluster endpoint of its own does not answer.
<!-- planned-change:domain-event-ledger-and-behavioral-evals -->
For each project it counts its outcomes per eval set and model across all of
its stamps under that eval set, counting each todo, review and findings report
once per eval set. Its answer holds only the project slugs, eval sets and
model identities, those measures, the earliest and latest stamp time of each
project, eval set and model, the commits that computer records setting each
eval set, and the limitations it found, each worded as a safe diagnostic
that carries no URL, credential, checkout path or raw error text, the detail
staying in that computer's own logs. No stamp, artifact,
findings report or conversation leaves the computer, and no computer but the
requesting one writes a report. The requesting computer's own limitations read
as in a report covering only this computer.
<!-- change:domain-event-ledger-and-behavioral-evals -->
For each project it counts its outcomes per eval set and model across all of
its stamps under that eval set, counting each todo, review and findings report
once per eval set, and its behavior measures per eval set and model across its
governed and runtime activity under that eval set. Its answer holds only the
project slugs, eval sets and model identities, those measures, the earliest
and latest stamp or activity time of each project, eval set and model, the
commits that computer records setting each eval set, and the limitations it
found, each worded as a safe diagnostic that carries no URL, credential,
checkout path or raw error text, the detail staying in that computer's own
logs. No stamp, artifact, findings report, conversation, governed or runtime
activity entry, or company's evidence leaves the computer, and no computer but
the requesting one writes a report. The requesting computer's own limitations
read as in a report covering only this computer.
<!-- /planned-change:domain-event-ledger-and-behavioral-evals -->

<!-- planned-change:domain-event-ledger-and-behavioral-evals -->
A report covering any other computer pools by eval set, whether or not any
other computer answers. Within each project it shows one window per eval set,
holding the outcomes of every answering computer it covers, this one when it
is covered: the
window spans the earliest to the latest stamp under that eval set across
those computers, its measures add per model and in the human row, and it
names the commits those computers record setting that eval set; where none
records one, the window carries the limitation that the commit setting it is
unknown. A todo's
record is held on one computer only
(`project/instrukt/spec/feature/work/state-database`); no todo, review or
findings report is counted twice. Stamps that copied no eval fingerprint form
one window per project, with the limitation that their process-document set is
unknown. The windows are listed by earliest stamp, and the report names no
process change and no restoration between them; a restored eval set's periods
form its one window. Model and version remain rows within each window, so a
model change stays distinguishable from a process-document change.
<!-- change:domain-event-ledger-and-behavioral-evals -->
A report covering any other computer pools by eval set, whether or not any
other computer answers. Within each project it shows one window per eval set,
holding the outcomes of every answering computer it covers, this one when it
is covered: the
window spans the earliest to the latest stamp or activity time under that
eval set across those computers, its measures add per model and in the human row, and it
names the commits those computers record setting that eval set; where none
records one, the window carries the limitation that the commit setting it is
unknown. A todo's
record is held on one computer only
(`project/instrukt/spec/feature/work/state-database`); no todo, review or
findings report is counted twice. Stamps that copied no eval fingerprint, and
activity recorded without one, form one window per project, with the
limitation that their process-document set is unknown. The windows are listed
by earliest stamp or activity time, and the report names no
process change and no restoration between them; a restored eval set's periods
form its one window. Model and version remain rows within each window, so a
model change stays distinguishable from a process-document change.
<!-- /planned-change:domain-event-ledger-and-behavioral-evals -->

Every computer the report covers appears in it, either among the computers
whose answer it holds or as a limitation of the report with its reason,
whatever made its answer missing or unusable, a named computer included when
no cluster connection is configured here or the cluster store cannot be
reached. One without an answer carries the report's reason for what the
fleet query observed: that the fleet could not be reached, that its request
could not be delivered, that the store failed while its answer was awaited,
that it answered after the wait ends, or that the query was refused as
wire-incompatible
(`project/instrukt/spec/feature/runner/computer-fleet-compatibility`), naming
the outdated side or the missing required capability when the refusal
identifies one; together with when the membership record last saw it where
the record holds it and could be read at report time. One whose answer this
computer cannot read is named as answering in a form it cannot read. Each
limitation a computer reports appears under that computer's identity. The
reason that the fleet could not be reached is given only when no cluster
connection is configured here or the cluster store cannot be reached; when the
store answers but the membership record cannot be read, the report carries
that as a limitation of its own and each named computer without an answer
carries its reason as above. A report covering any other computer waits no longer than
the fleet query's maximum deadline, 120 seconds; a covered computer whose answer has not
arrived by then is named as answering after the wait ends, and the report is
written from the answers it has.

## Use cases

### UC-ER1: Compare delivery quality across process changes

```gherkin
  Given a developer has recorded work spanning different process fingerprints
  When they request an evaluation report
  Then they receive a readable report comparing the available outcomes over time
  And can distinguish process-document changes from changes in the model used
```

### UC-ER2: Compare delivery quality across a developer's computers

```gherkin
  Given a developer records work on several of their computers
  When they request an evaluation report without naming any computer
  Then they receive one report covering every computer of their fleet, giving each project one figure per process-document set pooled from every answering computer
  And the report names the computers whose outcomes it holds
  And can distinguish process-document sets from the models used
  But when one of their computers is offline
  Then the report is still written from the computers that answered
  And it names the offline computer, with when it was last seen, as a limitation of the comparison
```

<!-- planned:domain-event-ledger-and-behavioral-evals -->
### UC-ER3: Compare agent behavior beside delivery outcomes

```gherkin
  Given a developer's agents worked across two process fingerprints on a runtime that offers behavioral activity
  When they request an evaluation report
  Then each window shows, beside its delivery outcomes and per model, the governed actions taken, the share of sessions acting before any governed step and the refusal rate
```
<!-- /planned:domain-event-ledger-and-behavioral-evals -->

## See Also
- [project/instrukt/spec/domain/work](../../domain/work.md)
