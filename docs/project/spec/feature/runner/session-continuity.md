---
description: Runner session orchestration — keyed native bindings, automatic succession, placement verification, runner quota marking and fallback, execution observation, approval attention, todo worktree lifecycle, and operational sessions listing.
visibility: internal
---
# Session Continuity — Spec

## What it is

The runner orchestrates unattended sessions over the runtime-neutral adapter
facade in `project/instrukt/spec/feature/runtime/adapter`: todo orchestrator
pickup, event-driven standing agents, recurring tasks, keyed singleton binding,
event and approval delivery, execution observation, and operational session
listing.

An agent operating in its own conversation uses runtime-native operations via
read-time `@config` instructions; only a capability absent natively uses an
explicit adapter fallback. Native child reports and endings reach the parent
through the runtime without instrukt observing children or composing a second
parent wake. The runtime owns lifecycle, input delivery, restart, revival,
handover, live transcripts, and cleanup; instrukt owns its work facts, durable
bindings, events, schedules, and operational state.

## Canonical fields

### Runner capability requirements

Runner features require the following neutral capabilities from the selected
runtime (`project/instrukt/spec/feature/runtime/adapter`; how global
`runner.runtime` is selected and validated belongs to
`project/instrukt/spec/feature/configuration/layered-configuration`):

| Runner feature | Required runtime capabilities |
| --- | --- |
| Standing agents (`runner.runtime` configured) | `start_or_wake`, `send`, `read_state`, and the delivery/continuation capabilities required by the subscription. Steering is optional; missing steering is a supported degradation, not a validation finding. |
| Todo pickup (`modules.todos`) | Keyed `start`, `send`, `read_state`, `caller_identity`, and the workspace capabilities declared by the workflow's typed `requires` (`project/instrukt/spec/feature/workflow/workflow-definition`). |
| Task execution | `read_state`, verified placement, addressed delivery and input evidence. |
| History extraction (`modules.history`) | Optional cold text source (`project/instrukt/spec/feature/runner/history`); an unsupported runtime reports extraction unavailable without blocking configuration. |
| Thread retention | Optional thread archiving (`finished_threads` and `archive`, `project/instrukt/spec/feature/runner/thread-retention`). |
| Default anomaly notification | Optional `notify`; an explicit `runner.notify` command is independent (`project/instrukt/spec/feature/runner/anomaly-notification`). |


| Runner feature | Required runtime capabilities |
| --- | --- |
| Following a change of a role's choices | Optional `change_selection`; without it every session keeps the selection it has, as A change of a role's choices states. |


| Runner feature | Required runtime capabilities |
| --- | --- |
| Going on when an account runs out | Optional `continue_run`; without it the session moves to its next choice and goes on with its next input. Optional `capacity_watch`; without it a run that ended on its quota is found where the runner reads the session, as An account that runs out states. |



Submitted ad-hoc worktree reclamation consumes `runtime`'s declared optional
`worktree_activity` capability (`Capability::WorktreeActivity`,
`project/instrukt/spec/feature/runtime/adapter`) to check whether any active
turn or pending work runs in a submitted worktree before removing declared
regenerable output or removing a merged worktree
(`project/instrukt/spec/feature/runner/worktree-reclamation`), failing closed
on both unsupported capability (`MissingCapability`, reported with runtime and
missing capability, distinct from transient failure) and transient observation
errors without refusing configuration or module enablement.
`instrukt repo submit` uses `caller_identity` when available to record the
submitting session without refusing a terminal caller that resolves to none
(`project/instrukt/spec/feature/runner/worktree-submission`).

Receiving and publishing external webhook facts require no agent runtime on an
ingress-only computer
(`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`).
Enabling any other runner feature while the selected runtime lacks a required
capability is refused without changing configuration, naming the runtime and
missing capability. A temporarily unreachable runtime is an execution failure,
never a reason to select another adapter or create a replacement session.

### Assignment facts and opening briefs

Standing assignment input retains machine-readable procedure, home, subject,
effective role (declared or `event-handler`), attendance, and interruptibility
facts beside its system-origin loader. Role-aware help and briefing use
`project/instrukt/spec/feature/configuration/roles-and-capabilities`; the
binding's recorded role, home, and placement — never native provider identity —
resolve its scope. Native child reservations retain their dispatcher reference;
later claim changes do not rewrite that relationship. Retained assignments whose
producer recorded no dispatcher migrate to explicit unknown evidence, which
neither refuses legitimate commands nor infers a parent from the current claim.

The native binding is durable authoritative identity; display titles never
rebuild it. Assignment facts retained by the owning domain remain authoritative
through retries and succession. Unknown or contradictory ownership evidence
fails visibly; publication never replaces unknown initialized settings.

The opening brief carries the procedure's closure read, bound parameters,
and supplied briefing text. The runner
binds procedure parameters before dispatch. User text travels as separate
process arguments or standard input, never as executable shell text.

For subscribed procedures, the opening input establishes the assignment before
its separately identified event data. All instrukt-owned delivery kinds —
`event`, `approval`, `github_mention`, `task`, and runner-owned `recovery` — share the one session-wide waiting
slot, delivery intents, delivery-log composition, and input consumption
observation owned by
`project/instrukt/spec/feature/runner/procedure-event-delivery`. Native agent
messages and child reports belong to the runtime and never occupy this
instrukt-owned waiting slot. Recovery here concerns only instrukt-started
orchestrators and task runs. A completed preparation attempt can supply
the address for a run without reopening or watching the child attempt.

### Curation assignment

Each screened feedback batch starts a separate unattended procedure at
the platform execution root. Its semantic key has a distinct feedback
kind and names the exact batch defined by `project/instrukt/spec/domain/runner`.
The runner resolves that kind to the fixed curation procedure, role,
platform home and own session from the captured native binding, including
during startup. Conflicting or incomplete known assignment evidence fails
closed (`project/instrukt/spec/feature/configuration/roles-and-capabilities`).

The captured opening separates trusted procedure instructions from the
screened observations encoded as data. Observation text cannot supply
frame boundaries, launch arguments, titles, identities or grants
(`system/policy/information-boundaries`). The start uses ordinary keyed
acceptance and creates no standing responsibility.

The reacting home keeps one current binding per runtime and exact safe
set, with one bounded opening per generation and one initial input
receipt on acceptance. Growth follows nonempty nightly starts. Retries
reuse the current generation. A successor preserves the retired generation under
`project/instrukt/spec/feature/work/state-database`.

The platform root lies outside the registered-project inventory of
`project/instrukt/spec/feature/runner/thread-retention`. The runtime owns
the conversation. Runner maintenance retires the current local binding,
its captured opening and its initial input together only after the broker
replay window has passed, the owning runtime confirms the native session
absent and no launch or input remains unresolved. A proven unstarted
request can retire on the same terms. Archive, inactivity and observation
failure preserve the assignment because losing it could turn a returning
curator into an unassigned caller (`sdlc/policy/state-storage`).

### Start keys, locks, and human-facing titles

Every instrukt-owned start has a stable semantic object key independent of its
readable title. The runner retains one current binding per object and a history
of retired generations in instrukt-owned durable state. Each generation
captures its fixed native command and thread identities, resolved execution
root, model selection, and launch request before creation; retries replay the
captured request without recomputing it.

A start may carry turn files, held in memory beside its request and never
part of the captured request, a retired generation or any other runner state.
A retry replays the captured request unchanged and hands the runtime the turn
files of the call making it. A successor generation, a rollover and a re-sent
legacy brief carry no turn files; a turn's text and files reach a successor
only through a send, which carries that turn's files.


| Assignment | Semantic key |
| --- | --- |
| Standing procedure | `instrukt:standing:<encoded-procedure>@<encoded-home>[:subject:<encoded-subject>][:generation:<n>]` |
| Runner-owned todo orchestrator | `instrukt:todo:<encoded-project>/<todo-id>:<encoded-role>:<attempt>` |
| Native child assignment | The same role-attempt semantic key supplied to native delegation and retained by work; not an adapter-discovery key. |
| Task occurrence (input identity only) | `instrukt:task:<encoded-project>/<todo-id>:<encoded-occurrence>` |
| Other unattended starts | `instrukt:run:<encoded-project>:<request-id>` |
| Conversation session (per conversation) | `instrukt:conversation:<encoded-company>:<connector>:<encoded-conversation>` |
| Conversation session (company-scoped) | `instrukt:conversation:<encoded-company>:<connector>` |
| Private administrative thread of a conversation session | `instrukt:administration:<encoded-session>` |


For standing keys, the canonical home token is `project:<slug>`,
`company:<name>`, or `platform`; a person token retains its kind and cannot
execute. A subject token is the complete typed reference from the event
envelope. Components are UTF-8 percent-encoded leaving only ASCII letters,
digits, `-`, `_`, `.`, `~` unescaped, with uppercase hex digits. Occurrences
normalize to RFC 3339 UTC with `Z`, omitting a zero fractional part and
trimming trailing fractional zeros; retries and catch-up retain that instant.
Attempts are positive integers increasing per todo and role; request IDs are
generated 32-character lowercase hex identities allocated and persisted before
dispatch. A retry retains its key; an unresolved attempt cannot be bypassed by
allocating another attempt or request ID. Matching is exact, and the execution
scope is independent of optional native project identity.

The `todo-id` is the immutable todo identity, not the mutable slug. A todo
rename keeps its keys and any outstanding startup's captured branch and opening
input; a later same-slug todo has a different identity and cannot collide with
retained earlier keys. A project-slug or procedure-id change requires
reconciliation of outstanding keys and bindings before dispatch under the
changed address. Completed task occurrences retain their key and are never
started again.

Every start or wake claims an exact-key lock and retains OS ownership through
native operations and local acceptance. Short writer transactions persist
identity before creation; none spans runtime I/O. Native delegated children
retain the work-owned reservation and native delegation path without acquiring
a second launcher. Elapsed time never changes the generation.

Every start freezes a readable title without an object-key suffix: `<role> ·
<todo-slug>` for todo roles, procedure name and optional typed subject for
standing procedures, `run ·
<procedure-name>` for ad-hoc runs, and the titles the company context gives a
conversation and its private administrative thread
(`project/instrukt/spec/feature/company/conversations`). Titles are
presentation only; existing native titles are never rewritten by startup or
migration.

### Keyed dispatch, placement verification, and succession

The binding owns native identity; listings serve people and never choose an
actor. Live start and delivery tracking rely on instrukt-owned durable state,
adapter acceptance receipts and idempotency keys where supported, and live
runtime state observation — never on reading a runtime's internal database.
When a pending start's reply is lost, replay reuses the captured native command
and thread identities and opening request without allocating another generation
or sending the opening brief separately.

A standing conversation may prepare its own isolated checkout through
`runtime.prepare_workspace` while retaining its native session and project.
Its responsibility remains bound to that session and home; subsequent event
delivery reuses it and its native workspace. The assignment's home checkout
identifies project authority, not a replacement for native working placement.
After resumption the agent verifies its actual workspace before continuing.
Replacing a closed or misplaced standing thread remains the existing succession
operation; it is distinct from moving the same open conversation.

Task execution stays with the exact native session that wrote the approved
version (`project/instrukt/spec/feature/work/todos`). The succession rules
below exclude task runs, including their recovery and delivery retries.
Verify the selected runtime, identity and project even for a released
child. Settlement leaves a session reachable. Wake it in place at entry,
preserving its title, selection and conversation. While it works or waits
for human input, leave it undisturbed. Recheck unavailable observations.

Missing or conflicting identity, confirmed loss, archive or wrong placement
leaves the work outstanding. Surface the obstruction for recovery through
runner attention, with a session reference when known. Neither a successor
nor a new preparer receives that run. Reconcile any uncertain effects before
resuming in the original conversation.

Every placement runs in the checkout's own runtime project. Whenever the runner
adopts, wakes, succeeds, or delivers input to an instrukt-owned session —
event, approval, recovery, and conversation input
alike, for every binding kind — it compares the
session's native project against the live runtime project rooted at the exact
execution checkout through a read-only lookup (`execution_root` in `check`
mode; comparison never registers a project). The binding's recorded project is
not proof of a match, and a checkout with no live project of its own never
matches. A misplaced session receives no input and is not adopted:

- When reported `input-ready` or `failed`, its owner rolls it over to one
  successor generation in the checkout's own project under the object lock,
  transferring pending work (unconsumed events, active work claims, or
  unanswered conversation messages) and leaving the misplaced session untouched
  as history. A todo successor attaches a retained worktree only when it is a
  registered worktree of the checkout on the captured branch; otherwise it
  starts with fresh worktree placement on its captured base and branch. Input
  delivery and approval attention never roll a session over themselves; their
  pending input waits for the owner's succession, taking the object lock before
  any input lock.
- When reported `running`, `waiting`, `needs-input`, or unobservable, it is left
  undisturbed; work stays pending and operator surfaces name the session and
  checkout, stating that it rolls over once idle or archived.
- A manual reservation never adopts a misplaced session and performs no
  rollover.

Confirmed native archive or deletion (`gone`) with eligible outstanding work
allocates one successor generation under the object lock: standing transfers
only unconsumed events under its existing generation accounting; work validates
eligible active claims and commits its binding/claim, runner acceptance,
opening receipt, and execution tracking atomically; company preserves retained
explicit answers and transfers unanswered messages in order. A released or
ineligible assignment receives no successor. Settled and idle sessions in their
checkout's own project remain reusable and wake on delivery. Observation or
send failures retain their target and never establish terminal presence.
Corrupt or contradictory binding or project evidence fails visibly without
arbitrary adoption.


### Runner quota marking and fallback policy

`project/instrukt/spec/feature/configuration/agent-selection` owns role-keyed
selection in configuration, and the selected runtime adapter supplies
background-refreshed provider readiness and usage-window facts
(`project/instrukt/spec/feature/runtime/adapter`).


An instrukt-owned start selects from the last known readiness facts and never
acquires them on the start path. The runner keeps those facts current in the
background on a wake of its own. A refresh that fails or runs past its limit
retains the last known facts and reports the cause in `instrukt events status`;
it never refuses a start. With no facts known yet, a start proceeds in the
order of its candidates; a runtime refusal at launch is handled as any refused
start. Input reaches an existing keyed session on the selection it has,
without a new-start probe.


The runner walks the effective candidates in the order
`project/instrukt/spec/feature/configuration/agent-selection` gives the start.
A profile restriction covers every occurrence of the account. A model
restriction covers every occurrence of that model on the profile regardless
of effort or settings. The inventory for usage windows is the union of
models referenced by the effective default and all role lists, including
company-only entries, grouped by profile.


A new start or generation selects for the applicable role. Reconciling an
uncertain native start preserves its captured identity and selection, even
after an edit or upgrade. A continued session preserves its identity, and its
selection follows the role (A change of a role's choices).
Recovery never interprets a former task preference as a candidate.
If the role or home cannot be established, or configuration returns no
matching choice for the home, report the cause and keep the work pending.
An empty company selection never falls back to another account.


- Automatic starts skip unavailable and degraded marks until expiry at the
  command clock; an available mark clears the addressed restriction.
- A usage window at 100% restricts the profile's configured models it applies
  to until its reset. Missing resets default to one hour from the snapshot's
  observation time, recording that default.
- A snapshot's windows are applied once, when the snapshot is read; a start
  applies restrictions already in force and never re-applies a reused
  snapshot's windows, so a reused snapshot never renews a lapsed restriction.
- Overlapping exhausted windows use the latest active reset; a reset already
  past has lapsed.
- Applying a snapshot synchronizes the observed quota marks of every profile it
  covers in one transaction: models at a full window are marked and the
  profile's other observed marks are removed. A failed refresh changes no mark.
- Observed quota marks and manual restrictions remain independent: applying a
  snapshot never alters a manual restriction.
- Availability and skip diagnostics retain cause and expiry. Launch-error text
  supplies neither quota evidence nor no-start proof.
- An unstructured launch failure retains its key and captured inputs for
  recovery. Only proven pre-creation rejection or explicit no-start resolution
  permits chain fallback; capacity evidence never proves that startup created
  no session.

Observed execution outcomes also supply capacity evidence, independently of
quota snapshots. The runtime adapter translates a completed run's actual
provider instance and selected model, native run identity and event time.
Neither CLI error text nor agent prose is parsed.
This observation accompanies existing execution inspection and the recording
of a failed native attempt; it adds no polling task or launch-time probe.

The runner retains the newest capacity outcome per runtime, instance and model.
A quota outcome restricts every configured profile using that instance and
model until the reported reset. Without a reset it uses the runner's declared
quota retry interval (`QUOTA_DEFAULT_SECONDS` in
`crates/instrukt-runner/src/agents.rs`), anchored to the failure's event time and
labelled as a retry cooldown. Expiry permits an attempt; it establishes no
provider recovery.
Re-observing an outcome never renews or reinstates its restriction. An observed
successful run that started after the restriction's failure clears that
execution-derived restriction; older successful runs and other failure classes
clear nothing. Its retained event time also prevents older failures being
reinstated after success. Snapshot refreshes and absent quota telemetry never
clear execution-derived restrictions, and neither outcome changes manual
restrictions or independently applicable snapshot restrictions.


Subsequent selections use these restrictions through the existing configured
order. Existing sessions retain their identities and go on as An account that
runs out states; a quota outcome alone neither replaces a worker nor
establishes rejection before creation. A reported reset that does not lie
after the failure is no reset: the retry interval applies.



### A change of a role's choices

When the effective choices of a role change in a home
(`project/instrukt/spec/feature/configuration/agent-selection`), every session
instrukt runs for that role in that home takes the choice a new start of the
role would get there. The session, its conversation and its pending work stay
as they are. The runtime hands the conversation over, to another provider too.

These sessions follow their role:

| Session | Its role |
| --- | --- |
| The current session of a standing responsibility | The role its assignment records. |
| The orchestrator the runner drives a todo with, until the todo is delivered or withdrawn | The role of its attempt. |
| The session that prepared a task and runs it | The role of its preparing attempt. |
| The session of a company conversation | The role its connector starts conversations with. |

A conversation a person started holds no role and is left alone. So is a
worker delegated through the runtime, whose selection its parent gave it, and
a session that wrote a task plan outside a role's attempt.

The change waits for each session in the runner's input log
(`project/instrukt/spec/feature/work/state-database`). It is no message: it
takes no waiting slot, joins no delivery and never reaches the conversation.
Its acceptance starts a delivery at once, which sets the provider instance,
model and options together, whether the session is idle or working, before it
hands any input over. The choice is made at that moment, with the home's
account order, the marks in force and, for a role that checks work, the order
its makers give. A newer change takes the place of one still waiting.

| The runtime's answer | What follows |
| --- | --- |
| The selection is set | The session's binding records it. The runtime decides from which turn it applies. |
| It refuses while the session works, as T3 refuses another provider instance during a run | The session works on with the selection it has. The change is asked again once that run has ended. |
| It fails for another reason, or cannot be observed | The change stays waiting and is asked again at a later delivery. |
| This session can never take the selection, or the runtime lacks `change_selection` | The session keeps its selection. The change is set aside with its cause, and a later change of the role asks anew. |
| The session is archived or gone | The change is dropped. A successor starts on the choices of that moment. |

A waiting change with its last failure, and one set aside, appear in
`instrukt events status`. Setting a selection starts no turn and leaves a
settled session settled. An agent's own `switch_model` stands until the next
change of its role's choices.



### An account that runs out

When an account or one of its models runs out of quota, or has quota again
(`project/instrukt/spec/feature/configuration/agent-selection`), every session
whose role can start on it takes the choice a new start of the role would get
now. The sessions, the wait, the choice and the runtime's answers are those of
A change of a role's choices. A session that already runs on that choice is
left alone. The order of the choices decides alone: a second account of the
same provider is a choice like any other.

A session whose last run ended on its quota also goes on with that run's work.
Instead of setting its selection, the delivery asks the runtime to continue
the run on the new choice (`continue_run`,
`project/instrukt/spec/feature/runtime/adapter`). The conversation gets no
message, and the input the run was started with stays the one it works on: its
delivery, its watch, and what it lets a turn decide hold for the continuation.

| Situation | What follows |
| --- | --- |
| The runtime does not continue the run, since another one has begun or the session was archived | The session's selection is set, as for any other session. |
| The session is settled | Its work is done: its selection is set and nothing is continued. |
| None of the role's choices has quota | The session waits. What is addressed to it stays pending, and it goes on once a choice has quota again. |
| The continued run ends on the next account's quota | The same again, on the choice after it. |
| The session answers a company conversation | Its own delivery continues the turn, within that attempt (`project/instrukt/spec/feature/company/conversations`). |
| The session drives a todo | While that run is still to go on, also in the wake-up in which the quota is back, its execution owes no evidence for it and receives no recovery send. When the runtime does not continue the run, the ordinary recovery applies. |

The runner learns of a run that ended on its quota at once where the runtime
reports them (`capacity_watch`) and the runner runs as a service. It keeps
that report on a thread of its own; when the report breaks off, the next
wake-up starts it again and `instrukt events status` shows why. The report
starts at the present, so each session that drives a todo is read once when it
starts. Independently of it, the runner reads its standing sessions at each
wake-up, a todo's session where it inspects the execution, and a
conversation's where it follows the turn. A runner that only wakes by the
minute reacts within a wake-up.


### Operational sessions surface

`instrukt sessions list [--since <duration> | --all] [--json]` inspects the
runtime sessions instrukt binds to its objects. It lists project sessions with
separate semantic key and display title, state, and available native activity
time with provenance, newest known time first. The default settled-thread
window is configured for settled dormant sessions; active non-settled sessions
and sessions with unknown activity time remain visible regardless of age.
`--since` accepts integer `s`, `m`, `h`, `d`, or `w` durations and is mutually
exclusive with `--all`. Filtering uses only native timestamps whose
adapter-declared meaning supports the activity window; local observation time
never substitutes for native activity, and an invalid supplied timestamp is an
observation error.

Keyed starts replay their captured native command and session identities
automatically; there is no operator start-resolution or deleted-session
replacement command. Manual standing reservations retain the separate
`events bind` contract. Agent-native `run`, `send`, `alive`, `conversation`,
and `link` facades are absent from this surface. Session ending remains
runtime-owned, and extracted history belongs to
`project/instrukt/spec/feature/runner/history`.

### One worktree per todo team

Each repository todo uses one runtime-managed `<slug>/work` worktree and branch
(`kind: task` creates no git worktree). Before creating `<slug>/work`, fetch
`origin` and create the worktree from the canonical remote default branch (or
continue an already-published `origin/<slug>/work` branch without resetting it
to main). A fetch failure leaves startup unperformed with its cause visible.
The orchestrator and its delegated workers share that one worktree; a terminal
successor attaches its verified retained worktree and never starts a
replacement in the project root when a retained worktree is required.

Deliberate entry returns placement and the configured native start instruction;
after startup, `todo work <slug> --placement-evidence <file|->` records the
native session, key, title, worktree, branch, head, and source, verifying that
the caller is that native session in the matching registered tree. Git working
directory alone never binds an orchestrator. A recorded orchestrator resuming
in its own placement needs no placement evidence
(`project/instrukt/spec/feature/work/dependencies-and-holds`).

After confirmed delivery, the runner releases the clean `<slug>/work` worktree
and deletes `<slug>/work` locally and on `origin` on each computer that holds
them (`project/instrukt/spec/feature/runner/worktree-reclamation`). Failure or
dirty/in-use state retains the cleanup obligation and its cause while retaining
session records and review evidence.

### Approval attention, GitHub-mention wake, and execution observation

Applying a local CLI approval decision outside the todo's orchestrator commits
its work-record fact before attempting attention delivery (`approval_attention`,
retaining its existing shape with no new state; retired `/instrukt` reflection
writes no longer enqueue rows here). If the todo's current execution claim
names a live orchestrator session, queue the decision, attribution, and bound
evidence to that session with the as-soon-as-possible intent. A failed liveness
read or send retains a pending notice with its cause; retry rechecks the
current claim, and a released or replaced claim never routes a stale notice to
its former holder. If no live claimant exists, the decision is only a state
update; approval attention neither starts an orchestrator nor publishes a
decision event.

An admitted GitHub mention (`project/instrukt/spec/feature/work/github-record`)
never delivers to a held todo (even when a live session holds the claim). For
an active, unheld todo in its orchestrator's hands:

- **Live bound orchestrator:** enqueues the mention directly into
  `runtime_inputs` (`kind = 'github_mention'`) targeting that session.
- **Bound orchestrator waiting at a human approval gate (`waiting_for_human_approval`,
  unclaimed):** re-claims the todo as the runner, reuses the bound orchestrator
  session when alive or rolls it over to a fresh successor in the todo's
  recorded workspace (`<slug>/work` for repository work; the project checkout
  without a worktree for `kind: task`) through keyed succession when gone, and
  enqueues the mention into `runtime_inputs` (`kind = 'github_mention'`).
- **Active-turn provenance query:** exposes `read_state_within` +
  `active_turn.input_id` lookup against `runtime_inputs` (`dispatch_command_id`
  and `entered_run`) for `instrukt todo stamp` so work deterministically
  distinguishes GitHub-mention turns from local human turns.

Work records retain sessions per todo, role, and attempt. Artifact writers and
stamps retain `<runtime>:<id>` identity, and a step is complete only with its
required artifact and stamp.

A runner-owned execution lasts while its session holds the todo's execution
claim (`project/instrukt/spec/feature/work/dependencies-and-holds`). Release or
transfer of that claim ends the execution at the first observation that sees
it, after which the former session receives no recovery send and raises no
anomaly. While the todo is held
(`project/instrukt/spec/feature/work/dependencies-and-holds`) or waits on a person
(`project/instrukt/spec/feature/work/github-record`), the session owes no
evidence and an ended turn receives no recovery send and raises no anomaly.
While the work record shows a live role attempt of the todo, a workspace or
child attempt neither released nor declared not started, the claim holder owes
no evidence, and an ended turn receives no recovery send and raises no anomaly.
For a todo offered for pickup, the offer itself shows no session holds the
claim. An observation that reads workflow's current assignment
(`project/instrukt/spec/domain/workflow`) takes the claim holder, the hold, the person
wait and the live role attempt from that one assignment and acts on what it
read.

For every other runner-owned execution, a present session ending `input-ready`
without workflow advancement receives one recovery send; a repeated ending
raises an anomaly (`project/instrukt/spec/feature/runner/anomaly-notification`).
Confirmed native archive or deletion with an eligible active assignment other than a task run invokes
the successor and work-claim transaction. Observation failure retries
observation instead. Unrecovered executions remain listed in
`instrukt events status` until workflow state advances.

<!-- planned:run-todos-on-linked-computers -->

### When a watched orchestrator's computer is away

An orchestrator can run on another computer
(`project/instrukt/spec/feature/runner/build-computers`). It is watched as one
here. While its session cannot be read, the runner counts how long the computer
is away, and keeps the count with the watched execution.

- Only the time between two looks close to each other counts, both of which
  found the computer away while this computer reached the shared messaging
  endpoint. A computer that was itself off, or could reach nobody, learned
  nothing of the other.
- Nothing counts while the todo is held or waits on a person.
- A computer is back, and the count starts anew, once it stays reachable for a
  few minutes. A sleeping laptop surfaces for moments, which end no absence.

When the absence is over, the todo's placement ends first, so that nothing the
other computer still sends changes the record or the work branch. Its open
worker attempts are recorded as failed for that reason. The keyed succession
then starts a new orchestrator on this computer without asking the session that
is away, on the todo's work branch from the last commit that arrived. A
succession that broke off is taken up on a later wake and leads to one
successor.

<!-- /planned:run-todos-on-linked-computers -->

### Owned child-command cleanup

Every child command instrukt launches runs in its own process group and is
stopped on success, failure, timeout, and interruption. An absent process group
is already stopped; on macOS, a group that can no longer be signaled after the
child has been reaped counts as cleaned up while preserving the child's result,
and a refused signal without a recorded reap is an error. On SIGINT or SIGTERM,
instrukt forwards the signal to each process group before enforcing the grace
window (`STOP_GRACE` in `crates/instrukt-core/src/process.rs`). This concerns
only instrukt's own child commands, never a runtime's standing session
lifecycle.

## Use cases

### UC-SS1: Share a clarification with a linked collaborator

```gherkin
Given a developer is working with linked conversations
And the configured runtime adapter supports sharing human input between them
When the developer types a clarification in one conversation
Then the clarification reaches the linked conversation identified as the developer's words
```

### UC-SS2

### UC-SS3: A developer has runner pickup into one managed worktree

```gherkin
Given a developer has selected a compiled runtime supporting todo workspaces
When the runner picks up an eligible prepared todo for work
Then instrukt derives the todo branch and starts the orchestrator in that todo's one managed worktree
And instrukt records durable role-attempt bindings attached to that managed worktree and todo branch
And at most one workspace claim is held for that todo at a time
```

### UC-SS4

### UC-SS5: A developer switches on a feature their runtime can carry

```gherkin
Given a developer's selected runtime supports worktree creation, shared native delegation and existing-worktree attachment
When they enable a workflow requiring those workspace capabilities
Then configuration accepts those supported requirements
And an existing phase worktree remains available for native terminal succession
```

### UC-SS6

### UC-SS7

### UC-SS8: Events keep one standing agent through a runtime outage

```gherkin
Given a standing agent already has a keyed runtime conversation
And instrukt retains its durable native binding
When an event arrives while the runtime cannot be observed
Then the event remains pending and no session is started
When the runtime becomes reachable and dispatch is retried
Then instrukt reads the bound native conversation and sends it the event
And a second conversation is not started
```

### UC-SS9: A standing agent receives new work in its existing conversation

```gherkin
Given a standing agent has an existing keyed conversation
When two runner invocations contend to deliver events to that agent
Then only the key lock's owner dispatches at a time
And the events reach the existing conversation, at eligible delivery boundaries when busy
And no additional conversation is started for that key
```

### UC-SS10: Failed delivery retains the standing agent's identity

```gherkin
Given instrukt has found a standing agent's keyed conversation
When sending an event fails
Then the event remains pending for delivery to that same conversation
And no replacement conversation is started
```

### UC-SS11: Recover a created standing agent after its start reply was lost

```gherkin
Given the selected runtime created a standing agent's keyed conversation but instrukt lost the start reply
When the runner resumes and replays the captured native launch
Then it receives the same native session and binds it
And retries unconfirmed event delivery there without creating another conversation
```

### UC-SS12

### UC-SS13: Recover todo orchestrator pickup after its start reply was lost

```gherkin
Given the selected runtime created a developer's todo orchestrator but instrukt lost its start reply
When the runner resumes pickup after a restart
Then it recovers that orchestrator's keyed session without starting another
And replay preserves the same native command/session IDs and phase worktree
```

### UC-SS14: A builder's ending does not cause instrukt child polling or a second parent wake

```gherkin
Given a developer's orchestrator has a bound native builder child
And the orchestrator is idle
When the builder finishes in the runtime
Then instrukt does not poll the child or compose a second ending delivery to the orchestrator
And the recorded attempt remains uncompleted until explicit workflow evidence is stamped
```

### UC-SS15: A busy orchestrator receives no duplicate instrukt waiting-slot entry for a child's result

```gherkin
Given a developer's orchestrator is working while its bound native reviewer child runs
When that child finishes in the runtime
Then no instrukt runtime-input entry or waiting slot is created for that child result
And the recorded role-attempt binding stays intact for inspection
```

### UC-SS16: Native child failure never mutates workflow completion automatically

```gherkin
Given a developer's orchestrator has a bound native child
When native task evidence reports a failure, input wait or confirmed absence
Then instrukt neither polls that child nor produces a parent notice
And no completion stamp or attempt release is inferred in the work record
```

### UC-SS17: Dispatch a later todo that reuses a slug

```gherkin
Given a developer retains runtime sessions for an earlier todo
And a later todo reuses that todo's slug with a different immutable ID
When the later todo dispatches a role or task occurrence
Then its runtime key uses the later todo's immutable ID
And it neither collides with nor adopts the earlier todo's conversation
And renaming the later todo preserves its existing keys
```

### UC-SS18: Wake a settled orchestrator in its retained conversation

```gherkin
Given a developer's orchestrator is settled but remains reachable in the selected runtime
When instrukt delivers an event or approval to its recorded session
Then the runtime starts its next turn and un-settles that conversation
And its native binding selects it without starting another session
```

### UC-SS19: Find recent project conversations with truthful activity evidence

```gherkin
Given a developer's selected runtime exposes active and dormant conversations
When the developer lists sessions within an activity window
Then each result has separate semantic key and display title, state and available activity evidence with provenance
And old dormant sessions with verified activity times are excluded unless all sessions are requested
And active sessions and sessions with unknown activity time remain visible
And local observation time never substitutes for native activity
And the JSON form carries the same facts
```

### UC-SS20: Wake an older standing agent by key

```gherkin
Given a developer's standing agent has been settled longer than the sessions-list window
When a later activation needs that responsibility
Then its durable native-ID binding selects the same conversation independently of title
And the existing conversation wakes without a new session
And the listing window has no part in that decision
```

### UC-SS21

### UC-SS22: A developer who deleted a standing agent's session has the subject's events handled in a new one

```gherkin
Given a developer's procedure keeps a standing agent for a subject
When the developer deletes its session in the runtime and a later event for that subject arrives
Then one successor starts with a new generation and native start key
And it receives only pending and later events
And an archived session with pending work also receives a successor
```

### UC-SS23: A developer keeps using a renamed standing agent

```gherkin
Given a developer renames the bound session of a standing agent
When a later event needs that agent
Then the event reaches the same session by its retained ID within the retained native project
But if the native project changed, the event stays pending and status reports the conflict
```

### UC-SS24: Recover a task whose preparer is unavailable

```gherkin
Given a developer's approved task has an outstanding run
When the runtime confirms that its preparing conversation was deleted
Then the developer can identify the stalled task and its missing conversation
And no other conversation receives the run
```

### UC-SS25

### UC-SS26

### UC-SS27: A handed-off orchestrator's conversation stays settled

```gherkin
Given a developer's orchestrator released its todo and settled its conversation
And another session has since taken that todo up
When the runner next considers the project's work
Then that conversation receives no recovery message and stays settled
And no stopped execution is reported for it
```

### UC-SS28

### UC-SS29: Start and deliver only in the checkout's own runtime project

```gherkin
Given an execution checkout has no runtime project rooted at itself
And an ancestor folder is registered as a runtime project
When the runner starts a session for that checkout
Then a runtime project is registered at the exact checkout
And the session starts in that checkout's project
And no session is started in the ancestor project
When new work arrives for an idle bound session whose project is rooted elsewhere
Then that session receives none of it
And a successor starts in the checkout's own project and receives the work
When new work arrives for a running bound session whose project is rooted elsewhere
Then the work stays pending and that session receives none of it
And the runner reports the session and the checkout, and that the session rolls over once idle
```

### UC-SS30: A developer's todo pickup moves to the checkout's own project when its created orchestrator idles elsewhere

```gherkin
Given the selected runtime created a developer's todo orchestrator but the runner never accepted its start
And that orchestrator's session is idle in a runtime project rooted elsewhere than the checkout
When the runner resumes the pickup
Then a successor orchestrator starts in the checkout's own runtime project, in that todo's managed worktree
And the todo's orchestrator is the successor
And the earlier session receives nothing more
And no failed start is reported for the pickup
```

### UC-SS31: A developer's session waiting on delegated or background work is neither interrupted nor reported stalled

```gherkin
Given a developer's claimed work session finished its own turn without recording completion
And the selected runtime reports that the session is still waiting on delegated or background work
When the runner observes the work while that delegated or background work remains live
Then the session receives no recovery prompt
And the developer sees no stalled-execution alert
And once the delegated or background work finishes with no recorded completion, the runner sends a recovery prompt and reports the work stalled if the recovery turn also ends without completion
```


### UC-SS32: Move the running sessions of a role to its new choice

```gherkin
Given a developer has a standing agent, a todo orchestrator and a company conversation that run on the choices of their roles
And a conversation the developer started themselves
When the developer changes what one of those roles runs on
Then every session of that role continues its own conversation on the new choice
And the sessions of the other roles and the developer's own conversation keep what they run on
And no session is started or replaced
```

### UC-SS33: Let a working session finish before it moves to another provider

```gherkin
Given a developer's session is working on a runtime that refuses another provider during a run
When the developer moves the session's role to another provider
Then the session finishes its run on the provider it has
And once that run has ended the session continues the same conversation on the new provider
```

### UC-SS34: Keep the work going when an account runs out of quota

```gherkin
Given a developer has a session at work on the first of its role's choices
And another of their sessions runs on the same account
When that account runs out of quota during the work
Then the session goes on with that work at once, in the same conversation, on the next choice
And the other session continues its own conversation on the next choice
And both return to the first choice once the account has quota again
```




## Known caveats

- A legacy native admission whose original startup request is unknown remains
  pending after terminal presence until its owner supplies an authorized
  successor assignment; existing worktree attachment never invents its brief.
- An observation that reads the claim holder, the hold and the person wait acts on what
  it read. A release, transfer, hold or person wait landing after that reading is
  taken up by the next observation; a recovery input already recorded can still
  reach a session whose claim was released or whose todo was held or began
  waiting on a person after it was recorded, governed by
  `project/instrukt/spec/feature/runner/procedure-event-delivery`.
- An earlier recovery input that ended unconfirmed raises an anomaly where the
  execution reaches the recovery decision with workflow state unmoved and
  outside a hold and a person wait (`project/instrukt/spec/feature/runner/anomaly-notification`);
  confirmed archive or deletion runs the successor transaction first.

- A session whose runs follow each other without a pause can work on for long
  before it moves to another provider, since each run it starts in between
  refuses the change again.
- A session that made work can move to another vendor while that work is open.
  A checker selected afterwards is ordered by the vendor the session runs on
  then (`project/instrukt/spec/feature/configuration/agent-selection`).


- Searchable history belongs to `project/instrukt/spec/feature/runner/history`,
  and session ending belongs to the runtime.

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/runtime/adapter](../runtime/adapter.md)
- [project/instrukt/spec/feature/work/state-database](../work/state-database.md)
- [project/instrukt/spec/feature/runner/event-activation](event-activation.md)
- [project/instrukt/spec/feature/runner/procedure-standing-agent](procedure-standing-agent.md)
- [project/instrukt/spec/feature/runner/procedure-event-delivery](procedure-event-delivery.md)
- [project/instrukt/spec/feature/runner/work-dispatch](work-dispatch.md)
- [project/instrukt/spec/feature/runner/anomaly-notification](anomaly-notification.md)
- [project/instrukt/spec/feature/runner/history](history.md)
- [project/instrukt/spec/feature/runner/thread-retention](thread-retention.md)
- [project/instrukt/spec/feature/configuration/agent-selection](../configuration/agent-selection.md)
- [project/instrukt/spec/feature/configuration/layered-configuration](../configuration/layered-configuration.md)
- [project/instrukt/spec/feature/configuration/interpolation](../configuration/interpolation.md)
