---
description: Runtime-neutral adapter facade — universal live spine for unattended start, send, live state and turn observation, execution roots, listing, and caller identity, plus declared optional progressive capabilities with zero live runtime-database reads.
visibility: internal
---
# Runtime Adapter — Spec

## What it is

The `runtime` bounded context owns the runtime-neutral adapter facade, neutral
session and capability vocabulary, and caller-identity recognition. Consuming
bounded contexts — `runner`, `company`, `publication`, `configuration`, `work`,
and `workflow` — depend solely on this neutral facade; concrete runtime
adapters live in separate adapter modules wired only at the CLI composition
root so adding another runtime is purely additive and leaves every generic
specification unchanged.

The runtime owns session lifecycle, input delivery, restart, revival, handover,
live transcripts, and cleanup. instrukt owns its work facts, durable bindings,
events, schedules, active-speaker tracking, and delivery bookkeeping.

## Canonical fields

### Universal live spine

Every compiled runtime adapter implements this minimal live boundary using
structured inputs and structured results. A session reference is
`<runtime>:<native-id>`; instrukt invents no replacement session identity.

| Primitive | Contract |
| --- | --- |
| `start` / `start_or_wake` | Takes an execution checkout, durable semantic key, frozen display title, opening brief, optional workspace placement, assignment facts, and optional turn files beside that request, never inside it; returns the existing or newly started session reference and runtime acceptance, separately from domain completion. |
| `send` | Takes a native session reference, structured input, optional turn files, delivery intent (`as soon as possible` or `only at entry`), and optional idempotency command key; returns runtime acceptance separately from entry consumption and turn completion. |
| `read_state` | Takes a scoped native session reference; returns neutral operational state, presence, native project identity, active/latest turn correlation when available, settled metadata, workspace metadata, and native activity timestamp with provenance. |
| `caller_identity` | Takes the selected adapter and caller environment; returns the native session reference and any verified agent identity, or no caller. Performs no runtime I/O. |
| `execution_root` | Takes an execution root path and a mode (`check` or `ensure`); reports whether the selected runtime holds a live project rooted exactly at that root, creating one in `ensure` mode, together with the runtime's own door for adding one. Never selects, alters, or removes an ancestor or descendant project; an unreachable or refusing runtime returns its cause and no answer. |
| `list` | Takes a registered project checkout; returns operator-facing session summaries with native identity, display title, neutral state, and available native activity timestamps with provenance. |
| `thread_link` | Best-effort optional lookup on a native session reference returning an `http`/`https` deep link opening that session in the runtime's UI when available, or `Ok(None)` when absent or unsupported (`project/instrukt/spec/feature/runner/anomaly-notification`). |

For publication, `publishable_thread_link` returns a stable HTTPS address
for exactly the requested session or `None`. The default is `None`. The
adapter supplies an address only when it can establish that the address satisfies
`system/policy/public-surface-privacy`. A missing conversation, an unsafe or
unsupported link, or temporary unavailability yields `None`. A private
notification link alone never qualifies. A contract violation fails the
lookup immediately and visibly at the adapter boundary.

A turn file is a name, a media type and its bytes, held in memory by the
caller; a name and a media type are never blank. A start takes its turn files
beside its request, so a start request a caller captures and replays holds
none. Every adapter declares whether its runtime accepts turn files and, when
it does, the smallest and largest file, the most files one turn takes, the
longest name and media type, and each byte total one turn takes over a named
set of media types. The adapter hands turn files to the runtime's own
attachment surface, which makes each available to the agent as a file of that
turn, and writes them nowhere else. Callers fit their files within the
declared limits; the adapter refuses a file outside them as a permanent
refusal, never a transient failure, and never drops one
(`project/instrukt/spec/domain/runtime`).


### Sessions on linked computers

A runtime can be linked to the runtime of another computer. A start may name
such a place: the linked computer and the project there, in the runtime's own
names. Every live operation on a session then goes to the computer it was
started on, with the contract it has here.

- The adapter learns where a session is from the caller's durable start record.
  A record that cannot be read is an observation error; the session never
  passes for one on this computer.
- A linked computer that cannot be reached is an observation error, never
  `gone`.
- Placement there is verified from what that runtime reports, since the
  repository is on that computer.
- No link opening the session is supplied for it.
- An adapter without this ability reports the missing capability.

### Room for more work

An adapter can report the room its runtime sees on this computer: the graded
pressure level (`none`, `elevated`, or `severe`) on each of processor, memory,
and disk as the runtime grades it over time, an optional timestamp stating when
processor or memory entered `severe` when the runtime tracks it, and how much
processor capacity is idle. The runtime is the only judge. Without a reading
the adapter reports an error, never room.

An adapter can also expose an optional standing pressure watch
(`pressure_watch`), analogous to `capacity_watch`, streaming each grade change
as the runtime reports it until stopped. The default is none. The consumer
decides what follows (`project/instrukt/spec/feature/runner/host-resource-admission`).


### Project cloning

An adapter can bring a repository (`owner/name`) to a finished, registered
project in its runtime's own folder for projects (`ensure_project`, declared as
`Capability::ProjectClone`), returning the runtime's project identity and
folder, returning `None` when the caller asks to stop before completion, or
failing with the cause. Repeating the call never makes a second clone or
project; an adapter without this ability reports the missing capability.



### Neutral state, presence, delivery, and activity vocabulary

- **Operational state:** `running`, `waiting`, `needs-input`, `input-ready`,
  `failed`, and `gone` remain distinct. `running` denotes an actually
  executing, starting, or queued turn; `waiting` denotes a present session with
  no active turn that accepts new input while waiting on external or background
  completion (such as delegated subagents or passive watches). An idle or
  exited process supplies no work outcome; an unrecognised response shape,
  command failure, or unreachable runtime is an observation error, never `gone`
  or success.
- **Presence:** `present`, `archived`, and `absent` distinguish a live or
  settled session from a confirmed archived session and an explicit
  unknown-session response.
- **Delivery realization:** An adapter declares whether `as soon as possible`
  delivery realizes as steering, queue-only, or entry-only. Runtime acceptance
  is transport evidence, distinct from entry consumption and domain completion.
- **Activity timestamps:** Filtering timestamps carry adapter-declared meaning
  and provenance; an unknown timestamp stays explicitly unknown and never
  substitutes local observation time.
- **Native project identity:** Optional metadata distinct from instrukt project
  identity and the scoped session reference.


### Who began a turn, and what was typed into it

- **Opening input:** an observed turn names the input that began it. An input
  that joins the turn later, also one that makes the runtime start the turn
  over, leaves it so. When the runtime's answer no longer shows what began the
  turn, the turn names no input, never the one that joined.
- **Typed inputs:** an active turn also lists, oldest first, what a person
  typed into the session during it and during every turn it continues. The
  runtime's own record of an input's author and origin decides, never the
  text. An input whose record is missing or unknown, that a schedule, another
  session, a linked environment or the runtime itself sent, or that a guest
  wrote, is left out. The list establishes that somebody typed, and says
  nothing of who that is or what they may do.


### Zero live runtime-database reads

All live operational paths — work dispatch, standing-agent activation and input
observation, company conversation delivery and active-speaker verification, MCP
access, knowledge-proposal admission, review admission, and operational session
listing — operate exclusively over the live adapter spine and instrukt-owned
durable state. No live operational path opens or reads a runtime's internal
database.

Any read-only access to a runtime's internal storage is strictly confined to
declared optional non-live capabilities (cold text source, periodic thread
retention and behavioral activity) inside a concrete runtime adapter, never
invoked on live operational paths.

### Declared optional progressive capabilities

Every capability beyond the universal live spine is explicitly declared by an
adapter. An unsupported capability is distinct from a transient runtime
failure: an unsupported operation reports the runtime and missing capability,
while an unavailable runtime leaves work pending for retry. Each consuming
bounded context declares in its own specifications which neutral capabilities
its features require.

| Capability | Neutral contract |
| --- | --- |
| Idempotent start and send keys | Accepts caller-captured command and session identities before creation or dispatch (`dispatch_send` / keyed launch) and exposes live reconciliation of accepted, rejected, or absent attempts without creating a second session or turn. |
| Input consumption observation | Reports through live runtime APIs whether a delivered input entered an active run without reading a runtime's internal database. |
| Quota-aware model selection and readiness | Translates neutral profile, model, effort, and extra options, validates options against runtime-reported model descriptors where available, supplies selection-realization diagnostics, and returns provider readiness and usage-window facts from a background refresh. Optional `capacity_outcome` reports normalized execution success or quota exhaustion attributed to the executed run, provider instance, model, and event time, with a reset time when reported; an adapter without this evidence returns no outcome. Selection order, quota marking, expiry, and fallback policy belong to the consumer (`project/instrukt/spec/feature/runner/session-continuity`, `project/instrukt/spec/feature/configuration/agent-selection`). |
| Configured agent runtimes | Reports enabled agent harness instances, their wire-to-canonical driver identities, and their resolved instruction home directories so publication can write global agent files; an unreachable runtime answers nothing (`project/instrukt/spec/feature/publication/agent-entrypoints`). |
| Workspace isolation (`create_worktree`, `attach_worktree`) | Creates a managed worktree on a specified remote base and branch, attaches a session to a verified existing linked worktree (for an initial launch or a successor), and exposes typed native delegation capability metadata (`project/instrukt/spec/feature/workflow/workflow-definition`). |
| Cold text source | Optional non-live read-only source of conversation text, structured human-authorship/automation provenance and content-freshness evidence, with opaque incremental positions. It excludes operational payloads and automated relay/delegation notifications. Vendor discovery and evidence translation stay in the adapter; dialogue admission and durable capture belong to `project/instrukt/spec/feature/runner/history`. |
| Thread retention / purge | Optional non-live inventory and guarded deletion of finished threads, including exposed child and automated threads. Neutral observations carry finishing time, latest activity, quietness, pin state, structured provenance, live-parent dependence and content freshness. The adapter identifies the native affected set, rechecks observations before mutation, and distinguishes confirmed deletion, already absent, changed, unsupported and failed outcomes. Runner owns retention selection and history owns durable capture (`project/instrukt/spec/feature/runner/thread-retention`, `project/instrukt/spec/feature/runner/history`). |
| Multi-account provider isolation | Optional ability to host multiple isolated model-provider accounts on one shared host so co-located companies run on their own subscriptions (`project/instrukt/spec/feature/configuration/company-homes`). |
| Remote peer-linking | Optional ability for an operator's runtime to link into an isolated per-company Linux guest's runtime over a private authenticated network boundary, and optionally allow a technical company owner to link their own client account scoped strictly to that guest (`project/instrukt/design/architecture/company-hosting`). |

| Capability | Neutral contract |
| --- | --- |
| Worktree activity observation (`worktree_activity`) | Optional live capability (`Capability::WorktreeActivity`, explicitly declared via `supports`; default `RuntimeAdapter::worktree_activity` returns `Err(RuntimeError::MissingCapability)`). Takes a project's registered primary checkout, a canonicalized linked worktree path, and an optional hint session reference (such as a recorded submitting session), and returns typed neutral `WorktreeActivity::Idle` (no present session of the project — including delegated subagent children — holds an active turn, pending input/approval request, or pending background work in that worktree), `WorktreeActivity::Active` (identifying the active session and reason), or `Err(RuntimeError)` distinguishing unsupported capability (`MissingCapability`, naming the runtime and missing capability) from transient observation failures (unreachable runtime, unrecognized status or shape, or command/RPC error). Confirmed `archived` or `absent` sessions (`gone`, including threads deleted by guarded thread purge) are non-active, never an observation error. Operates strictly over live runtime interfaces with zero internal runtime-database reads; consumers call only this typed capability (`project/instrukt/spec/feature/runner/worktree-reclamation`). |

| Capability | Neutral contract |
| --- | --- |
| Behavioral activity (non-live) | Optional non-live read-only source of compact runtime acts. Takes the checkouts of this home's registered projects and companies and an opaque incremental position; returns, for each session of those checkouts whose execution content changed since that position, its session reference, which of the given checkouts it belongs to, the source incarnation, the provider and model the runtime reports for that session, the execution revision it examined — the same revision the purge observation reports for that session — and whether every act in that revision has settled, with each act's native identity, neutral kind (command execution, file change, file search, web search or tool call), compact target, status, a command's exit code and its time; and the next position. A compact target is a command's program, followed by its first argument only when that is a plain word; the paths a file act touched or searched; a tool call's server and tool name; nothing for a web search. No argument text, output, diff, file content, search query, tool input or result, or conversation text crosses this boundary. Which acts are kept, and completion for retention, belong to the consumer (`project/instrukt/spec/feature/work/runtime-activity`). |


| Capability | Neutral contract |
| --- | --- |
| Changing a live session's selection (`change_selection`) | Optional live capability (`Capability::ChangeSelection`; default `RuntimeAdapter::set_selection` returns `Err(RuntimeError::MissingCapability)`). Takes a session reference and a complete selection: provider instance, model and options. Sets them together on the session, keeping its identity and conversation; the runtime decides from which turn they apply and hands the conversation over, between providers too. A selection that this session can never take is `RuntimeError::Refused`. Any other failure, such as a runtime that refuses another provider while a run is active, leaves the session as it was, and the same selection can be set again later. The adapter starts no turn and retries nothing (`project/instrukt/spec/feature/runner/session-continuity`). |

| Capability | Neutral contract |
| --- | --- |
| Continuing a run that ended on its quota (`continue_run`) | Optional live capability (`Capability::ContinueRun`; default `RuntimeAdapter::continue_run` returns `Err(RuntimeError::MissingCapability)`). Takes a session reference, the run and a complete selection. The session runs on the selection from then on and the run's work goes on as a new run, without a message to the conversation. The runtime accepts it only while that run is still the last the session executed, so a run is continued once. An observed turn names the input it was handed and, for a continuation, the input whose work it continues, however many continuations lie between; its opening input is that input's text. Failures read as for `change_selection`. |
<!-- planned-change:coordinate-ad-hoc-turn-endings -->
| Reporting runs that end on their quota (`capacity_watch`) | Optional live report, for every session of the runtime, of each run that ended on its quota, as the session reference and the same outcome `capacity_outcome` gives. It says when it is reporting and whether runs that ended before may have gone unreported. It reports until it is stopped; one that breaks off returns its cause and can be started again. The default is none. The consumer decides what follows (`project/instrukt/spec/feature/runner/session-continuity`). |
<!-- change:coordinate-ad-hoc-turn-endings -->
| Reporting runs that end on their quota and finished turns (`capacity_watch`) | Optional live report, for every session of the runtime, of each run that ended on its quota (as the session reference and the same outcome `capacity_outcome` gives) and each turn that ran and ended (normal completion, failure, or interruption; excluding pre-start cancellations) as the session reference, optional native project identity, run identity, factual outcome, completion timestamp, presence, and whether parent/delegation metadata marks it a delegated child whose parent owns completion. It says when it is reporting and whether runs that ended before may have gone unreported. It reports until it is stopped; one that breaks off returns its cause and can be started again. The default is none. The consumer decides what follows (`project/instrukt/spec/feature/runner/session-continuity`, `project/instrukt/spec/feature/runner/fleet-attention`). |
<!-- /planned-change:coordinate-ad-hoc-turn-endings -->




## Use cases

This specification defines the lower-level runtime-neutral adapter contract and
capability catalog consumed by higher-level bounded contexts; user-facing goals
that exercise these operations live in the consuming feature specifications
(`project/instrukt/spec/feature/runner/session-continuity`,
`project/instrukt/spec/feature/company/conversations`,
`project/instrukt/spec/feature/runner/history`,
`project/instrukt/spec/feature/runner/thread-retention`, and
`project/instrukt/spec/feature/publication/agent-entrypoints`).

## Known caveats

- Concrete transport details, vendor command grammars, and provider-specific
  option mappings belong exclusively to each runtime's own adapter
  specification.
- How global `runner.runtime` is configured and validated belongs to
  `project/instrukt/spec/feature/configuration/layered-configuration`.

## See Also

- [project/instrukt/spec/domain/runtime](../../domain/runtime.md)
- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/runner/session-continuity](../runner/session-continuity.md)
- [project/instrukt/spec/feature/company/conversations](../company/conversations.md)
- [project/instrukt/design/architecture/company-hosting](../../../design/architecture/company-hosting.md)
- [project/instrukt/spec/feature/runner/procedure-event-delivery](../runner/procedure-event-delivery.md)
- [project/instrukt/spec/feature/runner/history](../runner/history.md)
- [project/instrukt/spec/feature/runner/thread-retention](../runner/thread-retention.md)
- [project/instrukt/spec/feature/configuration/agent-selection](../configuration/agent-selection.md)
- [project/instrukt/spec/feature/configuration/layered-configuration](../configuration/layered-configuration.md)
- [project/instrukt/spec/feature/publication/agent-entrypoints](../publication/agent-entrypoints.md)
