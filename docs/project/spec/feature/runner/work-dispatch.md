---
description: Module-aware runner execution and automatic or manual todo dispatch without a separate consumer daemon.
visibility: internal
---
# Work Dispatch — Spec

## What it is

The runner connects available work to agent sessions. A developer adopting
instrukt chooses when todos are picked up while retaining independent event
reactivity. The runner executes the work of enabled modules in one process.

## Canonical fields

### Execution contract

`instrukt run` and `instrukt tick` are entry points to the runner. The OS
scheduler supplies wake-ups. The runner has no consumer daemon beside it and no
separate state service; with a company's connector declared, an owned service keeps
`instrukt run` running
(`project/instrukt/spec/feature/runner/module-installation`). Enabled project webhook sources use the independent loopback ingress
receiver under `project/instrukt/spec/feature/runner/single-ingress-webhook-termination`;
that narrow intake outlives runner invocations and exposes no session-control API.
The runner's local state is the state database
(`project/instrukt/spec/feature/work/state-database`), written by
whichever instrukt process holds the writer lock for a local write transaction.
Network waits and reactions run outside that lock. A running process can read
events and react to them; the scheduled tick supplies time-based wake-ups.
These are execution forms of the
same runner, not separate services per module.

**Admitted configuration.** The runner works from one admitted generation of its
configuration: the machine layer, `agents.yaml`, each company home's document with
the secrets its connector references resolved, and each considered project's layer,
validated together. Adopted projects' `instrukt.yaml` and company homes'
`company.yaml` and `instrukt.yaml` are admitted exclusively from the committed
canonical default branch, never from uncommitted working-tree edits or
symbolic links on disk; machine-local `~/.instrukt/instrukt.yaml`,
`~/.instrukt/agents.yaml`, and all `secrets.env` files remain read from disk. It is built when `run` or `tick` starts — an invalid machine
layer or `agents.yaml` refuses the start, with the finding — and again at every
wake. A valid result replaces the current generation for every part of the runner at
once; an invalid one leaves the current generation in force and its findings are
reported in `instrukt events status`. A project layer with a finding against a
module withholds only that module's own work: with a `modules.todos` finding (for
example, a project whose code is not on GitHub) the project gets no todo dispatch.
Whether the runner considers the project, and its canonical checkout
synchronization (the `main` fast-forward that feeds the blueprint), still follow
its switches; its other work is unaffected.
A machine layer whose retention window the selected runtime cannot carry is
admitted with thread retention withheld, as
`project/instrukt/spec/feature/configuration/layered-configuration` decides.
No part
of the runner reads those files on its own
(`sdlc/principle/design-fundamentals`, Fail Fast: prerequisites are checked
where they enter; nothing running handles a missing one).

Company connections and the keyed conversation consumer follow the admitted
generation as it changes. Adding a connector starts it, changing its settings or
tokens renews its connection, and withdrawing it ends that connection. The
connector checks its provider permissions before taking member questions, and
withholds connectors whose local prerequisites (including global `nats`) are
unmet under `project/instrukt/spec/feature/configuration/company-homes`.


**Parts that depend on a service outside instrukt.** The keyed conversation
consumer (on the local NATS endpoint and the selected runtime adapter), the
connectors (on the provider and the local NATS endpoint), the event readers (on
the messaging endpoints) and history's extraction (on the selected runtime's
non-live cold text source) and query responder (on the cluster NATS endpoint)
each retry inside themselves until their service returns, and report their
state in `instrukt events status`; a part never ends the runner because its
service is away. A wake that cannot take the runtime-dispatch lock within its wait
is skipped and the next wake tries again; `instrukt events status` shows the last
skipped wake with its time and cause until a wake that is not skipped. The run
loop records its last configuration admission outcome and last skipped wake
outside the state database (`project/instrukt/spec/domain/runner`, Runner
background state), so wake-loop updates never wait on `state/writer.lock`. Lock
waits are measured on the clock that measures the limits of started programs
(`project/instrukt/spec/feature/configuration/layered-configuration`). The
runner ends only when it cannot start: no home, the runner lock held by another
runner, a state database it cannot open or one newer than it knows
(`project/instrukt/design/architecture/outside-gate`: transient outside outages
are retried while code defects are fixed in code).


| Capability | Runner responsibility |
| --- | --- |
| `core` | Always available; documentation, configuration and publication do not require background work. |
| `todos` enabled | Start eligible todo orchestrators through the compiled adapter; they delegate workers natively. |
| `events` (`runner.runtime` configured) | Always active on runner-enabled hosts; resolve event subscriptions and start or wake standing agents independently of todo pickup mode and `modules.todos`. |
| `blueprint` enabled | Its pushed-revision generation follows its own hook contract; enabling it does not create another runner. |

One runner lock per machine, `~/.instrukt/state/runner.lock`, serializes
invocations. A tick exits at once while `instrukt run` holds the lock. Publication state supplies each project's
checkout path beside its published commit; on a runner-enabled host (`runner.runtime` configured), the runner considers every adopted project (including `modules.todos: false` repositories), and on a machine without `runner.runtime` it considers only projects whose effective configuration enables `todos`, without a separate registry. A project whose code is not on GitHub
gets no todo pickup: todos need the project's code on GitHub
(`project/instrukt/spec/feature/work/github-record`).
Pickup considers the todos of this computer's work record. Before starting a
session for a todo, the runner commits a claim on it in that record; the
claim needs no answer from GitHub, so an unreachable GitHub delays the
claim's reflection and never the session.

A claim is held by a computer, identified by the id created once in
`~/.instrukt/state/machine-id`. Like the rest of the home it is re-creatable;
deleting it orphans this computer's live claims until they are released. On that
computer the holder is a session bound to the todo, or the session that claimed
it through `instrukt todo work`; any other caller is refused as "claimed
elsewhere". After the claim, `instrukt todo update <slug> --unclaim` releases
it. The dispatcher records the handoff and retains conversations needed for
later rounds or human questions. The runtime owns session ending and cleanup;
which finished threads are archived, and when, is the runner's thread
retention (`project/instrukt/spec/feature/runner/thread-retention`).
Every tick is the single path that talks to GitHub for work-record reflection.
Its inbound reads cover the reflected issues and pull requests a GitHub change
named since the last round, and every live one at the sweep
(`project/instrukt/spec/feature/work/github-record`, Reading GitHub). Before
pickup it reads those inbound human controls (`on-hold` hold-label actions, owner-only
`needs-sign-off` sign-off label removals, and addressed GitHub mentions on
reflected issues and pull requests, consulting local `workflow` and `runner`
standing for fixed-reply state selection and invoking
`instrukt-screening::is_safe` outside every lock), runs pickup,
enqueues admitted mentions into `runtime_inputs` (waking or rolling over a
bound orchestrator waiting at `waiting_for_human_approval` when needed) so work
commits its surface and thread cursors once retained, flushes pending
work-record reflection after pickup, and delivers queued inputs in the same
wake. Ordinary `todo` commands never flush reflection and never acquire
`reflection.lock`; only the orchestrator's explicit GitHub-mention commands
(`instrukt todo reply` and `instrukt todo stamp --github-comment`) perform
their own targeted GitHub calls outside both `reflection.lock` and
`state/writer.lock`. Lock order is always reflection → writer. Local readers
take neither lock.

### Enablement and infrastructure

What each enabled module, declared source and declared connector installs is
owned by `project/instrukt/spec/feature/runner/module-installation`. Core
installs none, and local finalize-ready recording needs no messaging endpoint.

The configuration agent changes desired settings through revision-checked config
commands, invokes `instrukt install`, and verifies `instrukt install --check`
with `ticks status` and, for events, `events status`. Config writes and ordinary
publication install nothing. Disabling stops that module's admissions on the
next effective-config evaluation; explicit convergence withdraws only unneeded
instrukt-owned units across all projects, retaining data and pending work.
A receiver or wake-up another enabled project needs stays installed.

### Canonical checkout synchronization

Before dispatch on each tick, the runner observes and fetches remote canonical
main and fast-forwards a clean canonical project checkout when it is behind.
Its post-merge hook publishes docs and hands the revision to enabled blueprint.
Dirty, misplaced or diverged checkouts are preserved untouched — no force, stash
or branch switch is used — and persistent refusals or remote observation defects
become maintenance obstructions (`project/instrukt/spec/feature/runner/maintenance-attention`).
The operation runs for considered todo/event projects
with events independently switchable and consumes no GitHub API quota.
Every new phase branch starts only after a fresh origin fetch, from origin/main;
local main is never its base. An outstanding runner.main_failing event wakes
the integrator for the existing revert-first obligation, and creates no new
runner admission predicate or todo hold.

### Todo pickup

`runner.autostart` controls todos only, using the explicit `{enabled, prep, work}`
mapping owned by `project/instrukt/spec/feature/configuration/layered-configuration`,
set globally and overridable in a project. These settings do not enable or disable
standing-agent event activation or automatic pull-request
review (`review.automatic`).

<!-- planned-change:restore-task-continuity -->
`runner.autostart.enabled: false` stops all automatic todo pickup across both
`prep` and `work`. When `runner.autostart.enabled: true`, `runner.autostart.prep`
governs automatic pickup into preparation (subject to holds, prerequisites and
approvals), and `runner.autostart.work` governs entry into build/implementation
and scheduled task execution — both on fresh runner pickup and inside a
continuing `todo-orchestrator` transitioning from preparation to build. When
preparation completes (or build entry is attempted) while `runner.autostart.work`
is disabled for the todo's kind, `instrukt` places an automatic build-entry hold
on the prepared todo and releases its execution claim so work stops cleanly.
Holds and `runner.autostart` remain orthogonal: an explicit hold stops a todo in
any phase, and releasing a hold (including an automatic build-entry hold, via
CLI `--release` or removing the GitHub `on-hold` label) lets the next eligible
phase proceed on pickup while `runner.autostart.enabled` is true.
<!-- change:restore-task-continuity -->
`runner.autostart.enabled: false` stops all automatic todo pickup across both
`prep` and `work`. When `runner.autostart.enabled: true`, `runner.autostart.prep`
governs automatic pickup into preparation (subject to holds, prerequisites and
approvals), and `runner.autostart.work` governs entry into build/implementation
and task execution. A disabled task gate defers pickup. For repository work
the gate also applies inside a continuing orchestrator. When repository
preparation completes (or build entry is attempted) while `runner.autostart.work`
is disabled for the todo's kind, `instrukt` places an automatic build-entry hold
on the prepared todo and releases its execution claim so work stops cleanly.
Holds and `runner.autostart` remain orthogonal: an explicit hold stops a todo in
any phase, and releasing a hold (including an automatic build-entry hold, via
CLI `--release` or removing the GitHub `on-hold` label) lets the next eligible
phase proceed on pickup while `runner.autostart.enabled` is true.
<!-- /planned-change:restore-task-continuity -->

<!-- planned-change:restore-task-continuity -->
In automatic mode the runner dispatches eligible work: for a todo's lane it
starts the procedure that declares the flavor's `orchestrator` role (`todo-orchestrator`,
`project/instrukt/spec/feature/workflow/workflow-definition`), and that
session holds the claim and routes primitives in prose from the factual ledger.
In manual mode a todo awaits deliberate dispatch. Unclaimed active todos waiting
on human approval (`waiting_for_human_approval`) remain suppressed from
unmentioned re-dispatch, EXCEPT when an admitted GitHub mention arrives for
that todo's bound orchestrator: the runner re-claims the todo, reuses or rolls
over its bound orchestrator through keyed succession, and hands the mention
over through `runtime_inputs`. Unclaimed todos with a standing
`--finalize-ready` handoff (`finalize_handoff_pending`) remain suppressed from
re-dispatch and receive code's fixed finalized reply on mention instead of
waking an orchestrator. The workflow supplies eligibility and assignment facts;
the runner does not replace workflow facts with a second state machine. A
project executes through either instrukt's workflow engine or another engine,
never both.
<!-- change:restore-task-continuity -->
In automatic mode the runner dispatches eligible work: for an orchestrator lane it
starts the procedure that declares the flavor's `orchestrator` role (`todo-orchestrator`,
`project/instrukt/spec/feature/workflow/workflow-definition`), and that
session holds the claim and routes primitives in prose from the factual ledger.
In manual mode a todo awaits deliberate dispatch. Unclaimed active todos waiting
on human approval (`waiting_for_human_approval`) remain suppressed from
unmentioned re-dispatch, EXCEPT when an admitted GitHub mention arrives for
that todo's bound orchestrator: the runner re-claims the todo, reuses or rolls
over its bound orchestrator through keyed succession, and hands the mention
over through `runtime_inputs`. Unclaimed todos with a standing
`--finalize-ready` handoff (`finalize_handoff_pending`) remain suppressed from
re-dispatch and receive code's fixed finalized reply on mention instead of
waking an orchestrator. The workflow supplies eligibility and assignment facts;
the runner does not replace workflow facts with a second state machine. A
project executes through either instrukt's workflow engine or another engine,
never both.
<!-- /planned-change:restore-task-continuity -->

<!-- planned-change:restore-task-continuity -->
Time determines whether an authorized task is due; due status does not replace
the todo pickup policy. Task timing belongs to
`project/instrukt/spec/feature/runner/task-timing`.
<!-- change:restore-task-continuity -->
Task execution uses the work phase of pickup. Workflow supplies the
authorized plan and dependency standing. The runner applies
`project/instrukt/spec/feature/runner/task-timing` and asks work to reserve
that occurrence for its recorded preparer. Recheck eligibility at delivery,
including after a retry. Preserve foreign claims, holds and live attempts.
A pending runner claim can resume only its own reservation. Neither approval
attention nor a GitHub mention authorizes a firing.
<!-- /planned-change:restore-task-continuity -->

### Agent selection

Dispatch takes the effective candidates for the procedure's role from
`project/instrukt/spec/feature/configuration/agent-selection`. The same
order and restrictions govern fresh runner starts and native assignments,
including retries authorized by a confirmed no-start. Each fresh selection
begins with the first candidate. No-start evidence alone excludes no
candidate. The same choice can win again, including after capacity returns.
Skip unavailable or degraded choices until expiry and report the reasons.
instrukt's own starts use the selected runtime's local readiness snapshot, kept
current in the background (`project/instrukt/spec/feature/runtime/adapter`,
`project/instrukt/spec/feature/runtime/t3`),
to check installation, enablement, login, reported models and quota windows; a
failed or slow refresh never refuses a start, and the runtime's own refusal at
the start is the signal. Runner
starts and native assignment facts carry the resolved profile, kind, provider instance, model, effort and options.
A runner start hands them to the selected runtime's native launch with its effort translated to
the provider's native option, exactly as native delegation does; a start whose
options the selected model does not accept is refused before creation with the
reason (`project/instrukt/spec/feature/runtime/adapter`,
`project/instrukt/spec/feature/runtime/t3`). An
agent-driven `t3 thread start` passes `--provider` and `--model`; effort/options
have no flag there and remain explicit start evidence.
Ambiguous starts and failed sends preserve the original request for recovery.
When the runner exhausts its choices before a new invocation, it retires
only its freshly reserved unbound attempt, retains no-start evidence,
releases its own claim and reports an anomaly without setting a hold.
Absence alone never retires an uncertain request. Existing worker
reservations follow `project/instrukt/spec/feature/work/todos`.

### Dispatch evidence

<!-- planned-change:restore-task-continuity -->
The runner starts or reuses lane orchestrators and due tasks through the adapter
selected by `runner.runtime`. Event activation, keyed singleton discovery and
instrukt event/approval delivery use that same selection.
<!-- change:restore-task-continuity -->
The runner starts or reuses lane orchestrators through the selected
runtime. A task occurrence continues the plan writer through the same
adapter, without candidate selection or a session start. An already
approved task follows this path on upgrade using its retained evidence.
If the preparer cannot be established, surface the obstruction under
`project/instrukt/spec/feature/runner/session-continuity`.
Event activation, keyed singleton discovery and event or approval delivery
use the selected runtime too.
<!-- /planned-change:restore-task-continuity -->

instrukt derives the single todo branch `<slug>/work`; T3 creates and owns its
worktree. A repository todo starts with `t3 thread start <project> - --worktree
origin/main --branch <slug>/work --title <key>` (continuing from
`origin/<slug>/work` on another computer). Creation refuses an existing local `<slug>/work` branch.
Recorded native placement is verified before binding. `kind: task` creates no
git worktree.

The orchestrator delegates workers through `runtime.dispatch` with shared
isolation. Repository workers inherit `todo-orchestrator`'s `<slug>/work`
worktree (`task-preparer` runs as a worktree-less child attempt on `kind: task`).
Reserve before native dispatch and bind the native id and matching placement
before work. One outstanding workspace/child attempt is the interference lock.
Completion and release commit together; the next role reviews or writes the
current shared todo head. The orchestrator coordinates only and keeps that
worktree clean between roles.

<!-- planned-change:restore-task-continuity -->
The runtime owns native parent linkage and results. Ambiguous child starts stay
outstanding for recovery from native task evidence. Tick and run never observe
children, compose their ending notices or turn stamps/verdicts into dispatch events.
<!-- change:restore-task-continuity -->
The runtime owns native parent linkage and results. Ambiguous child starts
stay outstanding for recovery from native task evidence. Tick and run do
not observe child attempts or compose ending notices. After preparation
ends, a new task occurrence can address that same conversation in its
capacity as the task's preparer.
<!-- /planned-change:restore-task-continuity -->

### Deliberate pickup and switched-off modules

<!-- planned-change:restore-task-continuity -->
With `runner.autostart.enabled` false, a session picks up work deliberately with
`instrukt todo work <slug>`, which records the claim as automatic dispatch does.
Deliberate work entry ensures the `<slug>/work` branch and uses configured
`runtime.start_thread` to place its orchestrator in the todo's one managed
worktree, or wakes its existing bound orchestrator; invoking the record command
from an unrelated checkout does not place a workspace. A due task keeps its own
task execution placement.
<!-- change:restore-task-continuity -->
With `runner.autostart.enabled` false, a session picks up work deliberately with
`instrukt todo work <slug>`, which records the claim as automatic dispatch does.
Deliberate repository work entry ensures the `<slug>/work` branch and uses configured
`runtime.start_thread` to place its orchestrator in the todo's one managed
worktree, or wakes its existing bound orchestrator; invoking the record command
from an unrelated checkout does not place a workspace. Deliberate task pickup cannot redirect a run
to the invoking session or bypass its occurrence and approval checks.
<!-- /planned-change:restore-task-continuity -->

Once the work record passes this computer's unassigned claim to a resuming
recorded orchestrator (`project/instrukt/spec/feature/work/dependencies-and-holds`),
the runner dispatches that todo no further, and a reservation it already made
resolves to that retained conversation.

A command of a switched-off module refuses and names the door: `todo` names
`modules.todos`; `sessions` refuses only when `runner.runtime` is not
configured, project-only `modules.todos` is off (locally and across published
projects), and no company home declares a connector, naming `runner.runtime`,
`modules.todos`, and a company connector. Conversation demand, a company home's
declared connector (`project/instrukt/spec/feature/company/conversations`),
admits `sessions` as well, to list the sessions conversations start and resolve
their starts; it does not admit `tick`. `tick` also serves history maintenance
and configured retention: it refuses only when `runner.runtime` is not
configured, todos and history are off, and `runner.purge_finished_after` is not
configured, naming `runner.runtime`, `modules.todos`, `modules.history`, and
that setting. `run` serves runner events, those modules, configured retention
and conversations: it refuses only when `runner.runtime` is not configured,
todos and history are off, retention is not configured and there is no
conversation demand, naming `runner.runtime`, `modules.todos`,
`modules.history`, the retention setting and the connector declaration.
`install` and `ticks status` always work; `eval report` needs no switch and
reports only the records it can access: this computer's and those of the
computers that answer it (`project/instrukt/spec/feature/work/eval-report`).

## Use cases

### UC-RD1: Delegate todo pickup at the project's chosen pace

```gherkin
Scenario Outline: Choose how development work is picked up
  Given a developer has adopted instrukt in a project with eligible development work
  And the developer has chosen <pickup> pickup for that project
  When the runner considers that work
  Then the work <outcome>

  Examples:
    | pickup     | outcome                                  |
    | automatic  | is dispatched to an agent                |
    | deliberate | awaits the developer's deliberate start  |
```

### UC-RD2: A developer is told how to enable the runner

```gherkin
Given a developer has no runner.runtime configured, work tracking and history switched off, and no company has declared a connector
When they ask the runner to run, to wake up, or to start a session
Then the command refuses and names what would enable it
But when a company declares a connector
Then the runner runs with work tracking and runner.runtime unconfigured
```

### UC-RD3: A developer's todos are picked up while their project's event responses are not admitted

```gherkin
Given a developer has configured runner.runtime and switched on automatic pickup for their project on a computer where the event transport has not yet been installed
When their project has a todo ready for pickup
Then the todo is picked up
And the developer sees in status that the project's event responses are not admitted, with the installation door they need
```


### UC-RD4: A developer sees runner admission and skipped-wake updates while local work writes are in progress

```gherkin
Given a developer has a running runner on their computer while a local work write is in progress
When the runner evaluates configuration on a wake, skips a wake while dispatch is busy, and completes the next unblocked wake
Then the runner's configuration admission outcome and skipped-wake status update without waiting for the local work write to finish
And the developer inspecting runner status sees the updated admission outcome, the skipped wake while it stands, and no skipped wake after the unblocked wake, with inspection making no local changes
```

### UC-RD5: Automatically hold prepared work at build entry when work autostart is disabled and resume on release

```gherkin
Given a developer enables automatic pickup for preparation while disabling automatic build pickup for a work kind
When the runner picks up a new todo of that kind and preparation completes
Then the todo is prepared and automatically placed on hold with its execution claim released
And the runner does not start build while that hold stands
When the hold is released
Then the runner picks up the prepared todo into build
```

### UC-RD6: Stop all automatic todo pickup with the master autostart switch

```gherkin
Given a developer disables the master automatic pickup switch while phase and kind switches remain enabled
When the runner considers eligible preparation and build todos
Then no todo is picked up automatically in either preparation or build
```

### UC-RD7: Wake a bound orchestrator waiting at a human approval gate when an admitted GitHub mention arrives

```gherkin
Given an active, unheld todo has a bound orchestrator waiting unclaimed at a human approval gate
When a runner tick observes no GitHub mention for that todo
Then the runner does not re-dispatch the orchestrator
When an admitted GitHub mention arrives on that todo's reflected issue or pull request
Then the runner re-claims the todo, reuses or rolls over its bound orchestrator and hands the mention over through the input log
But when the todo is finalized awaiting merge and receives a GitHub mention
Then no orchestrator is woken
```

### UC-RD8: Admit only committed default-branch configuration for adopted projects

```gherkin
Given a developer has an adopted project with a committed configuration on its default branch
When the developer makes an uncommitted or invalid edit to that file in the working tree
Then the runner ignores the uncommitted edit and continues from the committed default-branch configuration
When the developer commits a valid configuration change to the default branch
Then the runner admits the committed change on its next evaluation
But when the default branch commits a symbolic link in place of the configuration file
Then the runner refuses admission for that file without reading through the link
```


## Known caveats

- Re-creating a deleted orchestrator while its todo worktree remains requires
  safe worktree removal first or the runtime's existing-worktree start where
  available (T3 MCP); T3's CLI cannot bind it. Waking a settled retained thread
  uses its existing workspace.
- T3's host CLI cannot express effort/options, so an agent-driven `t3 thread
  start` runs at T3's default effort; runner starts and native delegation
  receive them as resolved facts.

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/runtime/adapter](../runtime/adapter.md)
- [project/instrukt/spec/feature/runtime/t3](../runtime/t3.md)
- [project/instrukt/spec/feature/runner/session-continuity](session-continuity.md)
- [project/instrukt/spec/feature/runner/task-timing](task-timing.md)
- [project/instrukt/spec/feature/workflow/delivery-cycle](../workflow/delivery-cycle.md)
- [project/instrukt/spec/feature/runner/module-installation](module-installation.md)
