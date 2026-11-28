---
description: Module-aware work dispatch, event activation, session capabilities, task timing and anomaly reporting without a consumer daemon, with opt-in signed ingress.
visibility: public
---
# Runner — Spec

## What it is

The runner bounded context connects eligible work, received events and due
times to agent sessions. It owns dispatch, the runtime adapter, operational
session inspection, event-source translation and time
eligibility, including anomaly reporting. It executes the enabled modules' work
in one process, entered through `instrukt run` or `instrukt tick` and woken by
the OS scheduler. The long-lived `instrukt run` also hosts, through hosting the
company context implements, that context's connectors and connected-conversation
answer relay (`project/instrukt/spec/domain/company`); scheduled `tick` does
not. It has no consumer daemon beside the runner;
with a company's connector declared, an owned service keeps `instrukt run`
itself running.
A separate opt-in loopback webhook receiver accepts signed external events,
and the returns of people's sign-ins to MCP servers, on the designated ingress
computer. The work context owns work content, artifacts
and stamps; workflow owns authorization and derived workflow state.

## Ubiquitous language

**Runner invocation**
: One execution that performs the available work of enabled modules.

**Todo pickup**
: Dispatch of eligible recorded work, governed by automatic or manual mode
  and per-kind autostart.

**Standing agent**
: An agent assigned a procedure that answers subscribed events.

**Subscription**
: Procedure frontmatter identifying the instrukt events that activate its
  responsibility.

**Event source**
: A capability that obtains an outside or runtime occurrence and translates
  it into instrukt's event vocabulary.

**External fact**
: An event the ingress receiver publishes from a verified signed delivery;
  its source is the ingress computer and its subject an inbound source.

**Reacting computer**
: The one computer that activates procedures for external facts: the computer
  `ingress.reactions` names, or the ingress when it names none.

**Activating computer**
: Where an event's procedures activate: the emitting computer for its own
  events, the reacting computer for external facts.

**Session binding**
: Work’s runtime and session id per todo and role, read and written by the
  runner through work’s interface; standing-agent bindings belong to runner.

**Runtime adapter**
: A Rust trait implemented in code, selected explicitly by global
`runner.runtime`. T3 is shipped first over authenticated native keyed-launch RPC, native-ID CLI reads and native thread stream. The
adapter translates start-or-wake, start, send, state and conversation reads,
recognises caller identity without runtime I/O,
and reports optional capabilities. Its recognized native session is the key to
work/standing assignment lookup, not a role supplied by the caller.
Native agent-operation prose is supplied by configuration and rendered through `@config`, independently of this adapter.

**Singleton key**
: The standing procedure, exact home and optional subject identity carried as an
  object key, separate from display title. Its authoritative database binding
  captures each generation and fixed native launch identity. Exact-key ownership
  admits one starter or deliverer at a time.

**Due task**
: A prepared, authorized task whose recorded schedule makes it eligible for
  execution at the observed time.

**Catch-up**
: A task's decision to execute once or skip occurrences missed while the
  runner was unavailable.

**Wake-up**
: An outside invocation that gives instrukt an opportunity to consider time
  and available work; it is not a task-specific scheduler decision.

**Anomaly**
: A failure requiring attention that waits in no agent thread.

**Sign-in**
: A speaker's one-time authorization, in their own browser, of instrukt's
  calls to an MCP server under their own login; started by the first call
  that needs it and completed through the receiver's sign-in return.

**Signed-in login**
: The login a sign-in yields, kept per company, person and server in the
  state database and renewed by instrukt until it ends.


**Review request**
: The runner's fact `runner.review_needed`: a commit owed a review on
  instrukt's own initiative, answered by a standing reviewer
  (`project/instrukt/spec/feature/runner/pull-request-review`).

**Requested review**
: An independent review of an exact committed worktree head that an authoring
  session asks for with `instrukt review start`, naming coordinates only; the
  runner renders the reviewer's assignment, starts a requested reviewer on it
  or wakes the existing reviewer of record (for a re-review, a dispute or an
  idle head reviewer), and returns each verdict recorded for the head to the
  session that asked. It is no review request and emits no event
  (`project/instrukt/spec/feature/runner/requested-review`).

**Author ask**
: The runner's notice to the authoring session of an uncovered commit in the
  active integration candidate, asking it to decide whether the commit owes
  review; sent through the session's input delivery and recorded per commit
  and session. It is no review request
  (`project/instrukt/spec/feature/runner/pull-request-review`, Asking a held
  candidate's authors).

**Proposal handoff**
: The runner's fact `runner.proposal_approved`: in a company home, an open
  pull request whose current head is an admitted proposal
  (`project/instrukt/spec/domain/company`) holds an approving verdict, and the
  company's standing integrator is woken to integrate that exact head.

<!-- planned:ad-hoc-worktree-submission -->
**Worktree submission**
: A computer-local record created by `instrukt repo submit` naming an ad-hoc
  linked worktree's project, branch, exact `HEAD` commit, canonicalized path,
  optional submitting session and fresh submission identity, paired with the
  local fact `runner.worktree_submitted` that wakes the project's standing
  integrator (`project/instrukt/spec/feature/runner/worktree-submission`).
<!-- /planned:ad-hoc-worktree-submission -->

**Computer fleet**
: The computers that share one cluster Redis, each named by its instrukt
  computer identity. The identity belongs to an instrukt home, so two homes on
  one machine are two computers of the computer fleet. It is not a project's
  fleet, its active todos and the sessions working them, which fleet attention
  concerns (`project/instrukt/spec/feature/runner/fleet-attention`).

**Fleet membership record**
: The computer fleet's one record of its members in cluster Redis: per member,
  its computer identity and when it was last seen.

**Fleet member**
: A computer of the computer fleet whose runner, `instrukt run` or
  `instrukt tick`, keeps its entry on the fleet membership record; it stays a
  member while it is offline.

**Fleet query**
: The runner's bounded request/reply over cluster Redis between computers of
  the computer fleet: one request to each computer asked, all answers awaited
  together under one deadline, and for every computer asked either its answer
  or why there is none.

**Query kind**
: One consumer's requests and answers on the fleet query, travelling apart from
  every other kind's: merged history search, and the evaluation report's
  computer answers.

## Ownership boundary



- **Owns:** Per-computer history extraction/search and merged history queries;
  module-aware runner execution; todo dispatch policy; procedure
  activation from events; the admission, rendering, start and wake of
  requested reviews and the return of their verdicts to the sessions that
  asked; the runtime-adapter trait, operational session inspection and session reuse behavior;
  runtime capability translation;
  unattended event/approval delivery and runner-owned execution observation; time
  eligibility and missed-run decisions; anomaly-notification routing; the
  container each company's sessions run in on a host, its state, its tools,
  its shared defaults and the export and import of its irreplaceable state; resolving
  a session's assignment from work's, its own and the company context's facts;
  agents'
  access to declared MCP servers (which declarations a caller sees and the
  login a call carries), people's sign-ins to them and the logins kept from
  them; the
  meaning and writes of its tables in the state database (the
  event log, consumer cursors and handled marks, request validators,
  watched-ref observations, executions, authoritative object bindings and generation history, pending delivery targets and per-key locks,
  held task failures and the last wake-up, MCP client registrations, signed-in logins and their generations, and pending sign-ins and their waiting calls), whose schema is published in
  `project/instrukt/spec/feature/work/state-database`; the history store with
  its file, lock and migrations, holding retained history, source positions and
  import progress (`project/instrukt/spec/feature/runner/history`); the
  requested-review store with its file, lock and migrations, holding the
  admitted asks (`project/instrukt/spec/feature/runner/requested-review`);
  encrypted home backup and guarded restore, its local bookkeeping and
  staleness-notification stores, its staleness threshold and local standing
  query, and convergence of the owned daily home backup timer
  (`project/instrukt/spec/feature/runner/home-backup`,
  `project/instrukt/spec/feature/runner/module-installation`); the
  runner's per-worker failure files (`state/runner-workers/` and
  `state/computer-fleet.json`), its wake-loop state files
  (`state/runner-skipped-wake.json` and `state/runner-admission.json`), and its
  per-Redis reachability store (`state/redis-reachability.db` and
  `state/redis-reachability.lock`).

- **Does not own:** Work content, approval, workflow derivation or step
  completion evidence, owned by work and workflow;
  configuration storage and interpolation, owned by configuration;
  subscription document validation and delivery, owned by docs and publication; pushed-revision graph generation, owned by
  blueprint;
  session lifecycle, input delivery, restart, revival, handover,
  live transcripts and lifecycle cleanup, owned by the runtime, which also
  performs the archives thread retention decides; connectors,
  conversations, the speaker of a conversation turn and the conversation tables,
  owned by company (`project/instrukt/spec/domain/company`); instrukt's
  extracted searchable history is a separate contract. instrukt calls only the adapter's
  released primitives. Events, schedules and dispatch decisions are the
  runner's own; a runtime's task, schedule or event features are not used.
- **Published contracts:** `instrukt run`, `instrukt tick`, the runtime-neutral
  operational `instrukt sessions list` surface,
  `instrukt history extract|search|show`,
  `instrukt ticks status`, `instrukt mcp list|list-tools|call|sign-out`,
  `instrukt review start`, `instrukt backup run|list|restore`, the local-only
  home backup standing query (core-declared, CLI-wired for publication), the
  sign-in return path, and wake-up, runner-service, and daily home backup timer
  registration by `instrukt install`;
  structured adapter operations, semantic-state observation, optional bounded native conversation
  reads and explicit delivery/assignment evidence capabilities, linked-thread
  streams and optional notification; instrukt-owned start semantic-key discovery
  and database locking; the hosting and the conversation assignment lookup that
  the company context implements and the CLI wires. Every operational sessions
  command accepts `--json`.
  Agents use configured native operations in their own conversation and
  record native child attempts through work. The adapter starts only without
  an agent or for an explicit native-capability gap. Native delegation returns
  shared workspace evidence. The unified `todo-orchestrator` and its native shared children
  use one `<slug>/work` worktree and branch, with one workspace role admitted at a time
  and atomic completion/release through the work and workflow contracts. Events include
  `runner.upstream_changed`,
  `runner.ci_completed`, `runner.dependency_failing`, `runner.main_failing` and
  `workflow.finalized`.
- **Allowed dependencies:** blueprint supplies its release-owned tool lifecycle to module installation; configuration supplies effective machine and
  project settings and company homes; publication supplies project checkout paths; docs supplies subscribed procedures; work
  supplies records and session identity, and the state database's file,
  writer lock and migrations; workflow supplies assignments; company supplies
  conversation hosting and conversation assignments; the runtime and
  GitHub supply execution and external observations. These
  relationships are specified in the context map position below.
- **Implementation roots:** `instrukt-runner` realizes this context, shared by
  `todos`, `events` and `history`, and depends on `instrukt-core` and `instrukt-blueprint`. `instrukt-todos`
  depends on `instrukt-runner`; `instrukt-cli` wires these crates together.

Fleet attention is the runner's: which facts of a project's active work are
attention conditions, the `runner.attention.*` vocabulary, each condition's
occurrence identity, a project's attention episode, the fleet-attention
contract work calls inside its record transactions, and the raise through
`instrukt events raise`
(`project/instrukt/spec/feature/runner/fleet-attention`). Each underlying fact
stays with its owner: work passes the facts of its own record changes, and the
runner decides which of them are conditions and appends their events.

The runner also owns the fleet query and the fleet membership record: how a
request reaches each computer asked and its answer comes back, the deadline,
what the query observes when a computer has no answer, the responders and the
tick drain that carry each query kind's requests on the computers that kind's
owner says answer, and who is on the record and when each member was last seen
(Fleet query and membership, below). Its published contracts there are the
fleet query and the membership read it offers its in-process consumers, and the
evaluation-answer interface it declares for work, implemented by work and wired
by the CLI. It does not own what a kind's requests and answers mean, which
computers answer a kind, or how a consumer words a missing answer: for merged
history search these are history's
(`project/instrukt/spec/feature/runner/history`), and for the evaluation
report, with which computers a report covers and how their answers pool,
work's (`project/instrukt/spec/feature/work/eval-report`).


The runner also owns worktree reclamation: that and when the disk todo
worktrees hold is reclaimed on a computer, the removal of a project's declared
regenerable output, and the reporting of what stays owed. Its published
contract there is `instrukt repo reclaim`. It does not own a todo worktree's
standing, owned by workflow; the attempt lock and the release of a delivered
todo's worktree and work branch, owned by work; or the declaration of
regenerable output and its validation, owned by configuration
(`project/instrukt/spec/feature/runner/worktree-reclamation`).

<!-- planned:ad-hoc-worktree-submission -->
The runner also owns ad-hoc worktree submission and its mechanical reclamation:
recording submitted ad-hoc linked worktrees through `instrukt repo submit` in
its computer-local submission store (`state/worktree-submissions.db` under
`state/worktree-submissions.lock`), appending `runner.worktree_submitted` to
the local event log, retiring settled post-merge submissions in its separate
retirement store (`state/worktree-retirements.db` under
`state/worktree-retirements.lock`), reclaiming declared regenerable output from
waiting clean idle submitted ad-hoc worktrees, and releasing merged ad-hoc
worktrees and their branches under `state/ad-hoc-release.lock` via
`instrukt-core::git` primitives (`project/instrukt/spec/feature/runner/worktree-submission`,
`project/instrukt/spec/feature/runner/worktree-reclamation`). Its published
contract there is `instrukt repo submit` (sharing the `repo` namespace beside
`instrukt repo reclaim` and repository's `instrukt repo commit`). It does not
own todo workspace or branch ownership (owned by work and queried through the
runner-declared `TodoWorkspaceOwnership` interface), review verdicts or
integration admission (owned by work and workflow), or the declaration of
regenerable output (owned by configuration).
<!-- /planned:ad-hoc-worktree-submission -->

The runner also owns thread retention: which finished runtime threads of the
registered projects on a computer are archived, and when, under the computer's
retention window. The selected runtime performs each archive through the
adapter and owns everything else in the thread's lifecycle. It does not own
whether a todo has reached a terminal outcome, owned by work, or the window's
admitted value and its validation, owned by configuration
(`project/instrukt/spec/feature/runner/thread-retention`).

The runner also owns encrypted home backup and guarded restore for a computer's
instrukt home (`project/instrukt/spec/feature/runner/home-backup`), distinct
from runner's single-company container export and import
(`project/instrukt/spec/feature/company/company-containers`). It does not own
global `backup` configuration schema, entry validation, or company-home
settings resolution and forward conversion (configuration), or `instrukt status`
rendering (publication).

The runner also owns carrying a company's knowledge proposals to review and
integration, and what of them reaches the operator, in a company home
admitted for automatic review. Its review observation's fetch of a company
home prunes remote-tracking branches the remote no longer holds. On each
review observation's tick it considers only the heads of the home's
remote-tracking branches, never a branch that exists only on the computer,
and asks the company context's proposal lookups
(`project/instrukt/spec/domain/company`):

- **Opens pull requests.** For each such head that is an admitted proposal,
  is not contained in the remote-tracking canonical branch, and that no pull
  request, open or closed, has as its head, the runner has work's GitHub
  boundary open a pull request for its branch, as the identity the
  `company-agent` role selects. The pull request is then reviewed as every
  eligible pull request is.
- **Hands off.** When an open pull request's current head is an admitted
  proposal, holds an approving verdict that work answers is current and covers
  the canonical branch, and is not contained in the remote-tracking canonical
  branch, the runner emits `runner.proposal_approved`.
- **Reports.** `instrukt events status` lists, with their doors, the
  unestablished entries the company context names and a proposal store whose
  condition is not usable, derived through the company context's snapshot
  lookups each time it runs. The runner raises each as an anomaly through
  `project/instrukt/spec/feature/runner/anomaly-notification` as that
  contract stands, once per running process.

Opening proposal pull requests, and nothing else, needs the proposal
pull-request credential, whose readiness work answers as it answers automatic
review's: met, unmet with a finding, or GitHub cannot be asked
(`project/instrukt/spec/domain/work`). It is asked as automatic review's is:

- **At entry.** `instrukt install` and `instrukt install --check` ask it for
  each company home admitted for automatic review, beside automatic review's
  readiness, and report an unmet answer or one GitHub cannot give as a finding
  with its repair door
  (`project/instrukt/spec/feature/runner/module-installation`).
- **On each pass.** The review observation of a company home asks it once.
  - **Met:** pull requests are opened as above.
  - **Unmet:** only the opening of proposal pull requests is withheld, with a
    warning naming the finding and its door.
  - **GitHub cannot be asked:** only the opening is withheld for that pass,
    the source's cause is recorded and a warning is logged, as for automatic
    review's readiness; the next tick asks again.

Automatic review of the home's other pull requests, the handoff of heads
already approved and CI observation never wait on this credential. An opening
GitHub or the runtime cannot answer falls under
`project/instrukt/spec/feature/runner/pull-request-review`, Availability: a
warning is logged and the next tick tries again. An opening GitHub refuses
while the credential is met is a defect of the part: a warning carries GitHub's
answer, as the review pass warns of its own failures. Neither writes any
state. The verdict is work's,
and what the integrator does with the head is workflow's integrator's.

`runner.autostart` is a boolean or a map `{<kind>: bool}`, available in both
configuration layers and controlling todos only. `runner.notify` is global-only.
Project-layer `events.watch: [{remote, ref}]` selects refs checked each tick.

## Canonical fields

### Role-bearing assignments

The runner records effective role and exact home/placement in its standing and
scheduled assignments; work owns todo-role attempts. The shared admission
boundary consumes these facts under
`project/instrukt/spec/feature/configuration/roles-and-capabilities`. An omitted
subscription role resolves to `event-handler`; unknown explicit role mappings
use `default`. Role grants and help do not depend on todo enablement. Class does
not replace claim, phase or single-writer object checks, and a standing
responsibility is distinct from its configured role class.

### Aggregates

#### Runner invocation

- **Root entity:** The current invocation.
- **Contains:** Effective module enablement and todo pickup policy, and the
  work selected for dispatch during that execution.
- **Invariants:** Execution follows the enabled modules. Todo pickup mode
  controls todos only; event activation remains independently switchable.
  One process handles those enabled responsibilities. It runs only with the
  prerequisites it admitted at its start or at a later wake
  (`sdlc/principle/design-fundamentals`, Fail Fast); a long-lived runner part
  that depends on a service outside instrukt retries transient outages until
  that service returns (`project/instrukt/design/architecture/outside-gate`).
- **Identifier:** The invocation itself; no new durable invocation identifier
  is established by this contract.
- **Lifecycle:** Begins at a runner entry point and ends when that invocation
  exits. One runner lock per machine, `~/.instrukt/state/runner.lock`,
  serializes invocations; a tick exits at once while `instrukt run` holds it.
  The last wake-up is a row of the state database.

#### Standing-agent session binding

- **Root entity:** The continuing responsibility's runtime binding.
- **Contains:** Canonical procedure, exact home, subject when identity is subject,
  and the configured runtime's session identity.
- **Invariants:** Activation acceptance is distinct from runtime resolution and
  event delivery. Retained owner-native identity restores a missing binding
  under exact-key ownership; native status determines reuse or succession. Domain
  completion requires its owning work record's evidence. Conversation links are
  a separate runner-owned aggregate.
- **Identifier:** Procedure and exact home, plus subject when declared; todo-role
  bindings remain work-owned. The adapter key carries the exact home and optional subject;
  confirmed successors retain separate generation keys.
- **Lifecycle:** A3 owns serialized discovery/start-or-wake, pending fixed targets
  and ambiguous-start recovery. List/send failure leaves work pending and starts
  no replacement. A bound session the runtime reports absent gets a successor
  generation, with or without a subject; an archived one gets none
  (`project/instrukt/spec/feature/runner/session-continuity`: only absence
  proves an actor gone). The standing-agent and procedure-event-delivery contracts own continuing
  home/subject responsibility and eligible event delivery; routing itself resolves no session.

#### Event activation

- **Root entity:** An event's activation of a subscribed responsibility.
- **Contains:** The event's meaning and the subscribed procedure it selects.
- **Invariants:** Subscriptions use instrukt's vocabulary. Event enablement
  determines activation independently of todo pickup. An upstream event is
  not authorization to reconcile the fork.
- **Identifier:** Activation acceptance is keyed by occurrence ID, canonical procedure and exact home. Continuing responsibility identity includes procedure/home and subject when declared; runtime resolution belongs to A3/S6.
- **Lifecycle:** A source supplies a fact; one independent matcher durably accepts
  keyed activations from the current published index. Runtime execution follows
  that acceptance through A3/S6. Local publication, transport progress, activation
  acceptance and procedure delivery are distinct completion boundaries; handlers
  reconcile domain effects idempotently.

#### Task timing

- **Root entity:** The task's timing decision.
- **Contains:** Its recorded schedule, missed-run policy and the occurrence
  being considered. The task record itself belongs to work.
- **Invariants:** Instrukt decides due times and catch-up; an outside scheduler
  supplies a generic wake-up. Authorization and todo pickup remain separate
  eligibility conditions.
- **Identifier:** The task and its scheduled occurrence; last-fired accounting is a stamp on the task record. An in-flight task
  is not fired again; failed dispatch counts as not fired.
- **Lifecycle:** Preparation supplies the task schedule; wake-ups evaluate
  due work. A recurring schedule supplies later occurrences without per-task
  external scheduler registration.

<!-- planned:ad-hoc-worktree-submission -->
#### Worktree submission

- **Root entity:** A computer-local ad-hoc worktree submission.
- **Contains:** `project`, canonicalized `worktree` path, fresh 32-character
  lowercase hex `submission_id`, `branch`, exact `head` commit SHA, optional
  submitting `session`, emission state (pending vs. active), and `submitted_at`
  (RFC 3339 UTC).
- **Invariants:** Admits only linked worktrees of an ordinary registered
  project — never the primary checkout, never an unregistered repository, never
  a company home repository (`project/instrukt/spec/domain/company`, where only
  admitted knowledge proposals enter automated integration via
  `runner.proposal_approved`), never a company-bound session
  (`project/instrukt/spec/feature/configuration/roles-and-capabilities`), and
  never a todo-owned worktree (`project/instrukt/spec/domain/work`, queried
  unconditionally regardless of invocation working directory or transient
  `todos` configuration findings) — on a non-canonical local branch (never
  detached `HEAD`), with a clean working tree and resolvable `HEAD`. Performs
  no git push, no review-verdict check, no CI check, and no branch-name
  policing (`general/principle/intelligence-boundaries`,
  `general/principle/trust-and-guardrails`). Re-submitting from the same
  `(project, worktree)` replaces the active submission in place with a fresh
  `submission_id` once the new event is durably appended. Active submissions
  are emitted rows in `state/worktree-submissions.db` whose `(project,
  worktree, submission_id)` is absent from `state/worktree-retirements.db`, so
  background retirement of an older `submission_id` can never overwrite or drop
  a concurrent newer submission without sharing a write lock
  (`sdlc/policy/state-storage`).
- **Identifier:** Keyed by `(project, worktree)` for the current active slot;
  each admitted submission carries a unique `submission_id`.
- **Lifecycle:** Interactive `instrukt repo submit` writes a pending
  (non-active) submission row to `state/worktree-submissions.db` under
  `state/worktree-submissions.lock` (preserving any prior active submission for
  that worktree), releases that lock, appends `runner.worktree_submitted` to
  `state/instrukt.db`'s `events` table under `state/writer.lock`, releases
  `state/writer.lock`, and then under `state/worktree-submissions.lock` either
  promotes the pending row to active (superseding any prior active row) on
  success or deletes the pending row if the event append failed — so a failed
  append emits no event and arms no unemitted submission for reclamation.
  Retired by background runner reclamation once post-merge worktree,
  local-branch, and `origin`-branch cleanup has no owed retry remaining by
  writing `(project, worktree, submission_id, retired_at)` to
  `state/worktree-retirements.db` under `state/worktree-retirements.lock`.
  Interactive `submit` opportunistically prunes already-retired rows from
  `worktree-submissions.db` (reading `worktree-retirements.db` lock-free), and
  background reclamation prunes stale retirement rows no longer present in
  `worktree-submissions.db` (reading `worktree-submissions.db` lock-free).

`state/worktree-submissions.db` is durable state (`sdlc/policy/state-storage`):

| Aspect | Declaration |
| --- | --- |
| Nature | Authoritative computer-local record of submitted ad-hoc worktrees awaiting integration or post-merge reclamation. |
| Owner | The runner (`instrukt repo submit` is its sole writer). |
| Loss cost | Pending submitted ad-hoc worktrees lose automatic waiting-output reclamation and post-merge cleanup until re-submitted with `instrukt repo submit`; no git history, commit, or work record is lost. |
| Medium | Dedicated SQLite store (`state/worktree-submissions.db`, WAL mode, `synchronous = FULL`, explicit `schema_version`), discovered automatically by home backup's `state/*.db` snapshot scan. |
| Write isolation | Interactive writers serialize on `state/worktree-submissions.lock`; background reclamation reads emitted rows lock-free without migrating on disk; never nested with `state/writer.lock`, `state/worktree-retirements.lock`, or `state/ad-hoc-release.lock`; `state/worktree-submissions.lock` is registered in live-home restore's fixed lock set. |
| Scope | One home (`~/.instrukt`). |
| Durability | Persisted across invocations, crashes, and restarts until retired and pruned. |
| Bound and retirement | Bounded by concurrently active submitted ad-hoc worktrees on this computer (typically single digits to dozens); superseded active rows replace in place on `(project, worktree)`, aborted pending rows are removed immediately, and retired rows are pruned opportunistically on subsequent writes. |

`state/worktree-retirements.db` is durable state (`sdlc/policy/state-storage`):

| Aspect | Declaration |
| --- | --- |
| Nature | Authoritative computer-local retirement tombstones separating background reclamation writes from interactive submission writes. |
| Owner | The runner (background worktree reclamation is its sole writer). |
| Loss cost | Unpruned rows in `worktree-submissions.db` are re-evaluated on the next reclamation pass; already-absent worktrees and branches retire again idempotently with no data loss or external harm. |
| Medium | Dedicated SQLite store (`state/worktree-retirements.db`, WAL mode, `synchronous = FULL`, explicit `schema_version`), discovered automatically by home backup's `state/*.db` snapshot scan. |
| Write isolation | Background reclamation serializes on `state/worktree-retirements.lock`; interactive `submit` reads lock-free without migrating on disk; never nested with `state/worktree-submissions.lock`, `state/ad-hoc-release.lock`, or `state/writer.lock`; `state/worktree-retirements.lock` and `state/ad-hoc-release.lock` are registered in live-home restore's fixed lock set. |
| Scope | One home (`~/.instrukt`). |
| Durability | Persisted across invocations, crashes, and restarts until the matching `(project, worktree, submission_id)` is pruned from `worktree-submissions.db`. |
| Bound and retirement | Bounded by retired-but-not-yet-pruned rows in `worktree-submissions.db`; stale retirement rows whose `(project, worktree, submission_id)` is no longer in `worktree-submissions.db` are pruned on each retirement write. |
<!-- /planned:ad-hoc-worktree-submission -->

### Events and conversations

Two paths bring the outside world to agents, and they never cross. Events carry
facts: signed webhooks and observed state become events, published procedures
subscribe to them, and standing agents answer in the home the event names.
Conversations carry a person talking to a company's agent and belong to the
company context (`project/instrukt/spec/domain/company`). A connector emits no
event and activates no subscribed
procedure: the conversation's session starts from the company-assistance procedure
(`project/instrukt/spec/feature/company/conversations`), and an event never
reaches a conversation session.

### Event-platform boundary

Event facts retain the complete project, company, person, none and unknown origin
vocabulary. Executable homes are registered projects, company homes
(`project/instrukt/spec/feature/configuration/company-homes`) and the platform;
person resolution is an explicit unsupported capability, never a conversion to
another home. Unknown origin activates nothing. None selects a platform
responsibility. Only the activating computer activates a matching procedure:
a computer's own events activate where they are emitted, external facts on the
reacting computer (`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`). A missing project checkout or company home on
the activating computer fails visibly without forwarding.

Published general/domain procedures reach every home of their declared kind:
one published procedure runs in each company's own home, wherever its publishing
project is checked out.
A project-local subscribed procedure reaches only that project's origin.

`instrukt run` hosts independent event readers. `instrukt tick` gives each a
bounded pending-then-new drain, retaining Redis groups between invocations.
A scheduled-only computer reacts to retained instrukt events on its next wake,
within stream retention.
One consumer's slow handler or unavailable Redis does not block unrelated readers
or local work. SQLite writer-lock ownership is limited to local write sections;
network waits and reactions run outside it.

A1's local event log and local settled cursors remain. Redis owns transport
positions and bounded replay; SQLite occurrence marks protect a logical consumer
against the same event ID for seven days. Existing local event rows retain
retryable publication status and coordinates so a committed fact is published
later with its original ID. This supplies no separate outbox/inbox service and
no accepted ingress buffering during a cluster outage.

### Mechanical canonical checkout maintenance

Each tick observes and fetches canonical main before dispatch for considered
projects. A clean canonical project checkout behind it is fast-forwarded to
the observed commit; post-merge publishes documentation and hands the revision
to enabled blueprint. A dirty, misplaced or diverged checkout is reported and
preserved, and a later tick retries. This is mechanical runner work, independent
of event enablement and without a GitHub API call or a main-ahead event.

### Mechanical worktree reclamation

<!-- planned-change:ad-hoc-worktree-submission -->
On each invocation, after its dispatch and event work, the runner reclaims the
disk todo worktrees hold on its computer, for each considered project whose
work tracking is admitted there. It removes the project's declared regenerable
output from the worktrees workflow reports idle, and has work release the
worktree and work branch of each delivered todo. `instrukt repo reclaim` gives
a session working a todo the same removal in its own worktree; it is the
runner's command in the `repo` namespace, beside repository's commit
composition (`project/instrukt/spec/domain/repository`). The contract is
`project/instrukt/spec/feature/runner/worktree-reclamation`: this work starts
no session, emits no event and keeps no state of its own. It reaches only the
worktrees the work record assigns to todos; every other checkout stays with
its creator.
<!-- change:ad-hoc-worktree-submission -->
On each invocation, after its dispatch and event work, the runner reclaims
worktree disk across every considered project (`todos` or `events` switched
on; registered projects with both off are not considered and add no wake-up
demand) under `project/instrukt/spec/feature/runner/worktree-reclamation`.
This work starts no session and emits no event:

- **Todo worktrees (gated by admitted work tracking):** For each considered
  project whose work tracking is admitted, the runner removes the project's
  declared regenerable output from the worktrees workflow reports idle, and
  has work release the worktree and work branch of each delivered todo, keeping
  no reclamation state of its own for todo worktrees. `instrukt repo reclaim`
  gives a session working a todo the same removal in its own worktree; it is
  the runner's command in the `repo` namespace, beside `instrukt repo submit`
  and repository's commit composition
  (`project/instrukt/spec/domain/repository`).
- **Submitted ad-hoc worktrees (all considered projects, including `events`-only):**
  Ad-hoc submission reclamation runs for every considered project independent
  of todo enablement or admission, reading active (emitted) submissions
  lock-free from `state/worktree-submissions.db` minus
  `state/worktree-retirements.db` and retiring settled post-merge submissions
  in `state/worktree-retirements.db`. Todo-owned worktrees and branches
  (`project/instrukt/spec/domain/work`, queried unconditionally) and
  unsubmitted checkouts stay untouched.
  - **Stable staging, orphan sweep, and hold-back:** Waiting-output staging
    reuses the same real-directory, git-ignored, atomic-rename staging
    discipline as idle todo worktrees, keying each ad-hoc staging directory,
    orphan sweep match, and post-merge hold-back guard by a deterministic
    worktree identity derived from `(project, canonicalized worktree path)` —
    never by the ephemeral per-submission `submission_id` — so re-submitting
    the same worktree neither orphans earlier staged output nor defeats the
    hold-back guard while staged output beside it remains undeleted.
  - **Waiting ad-hoc output reclamation:** Gated by admitted non-empty
    `regenerable` paths, independent of todo enablement. If remote canonical
    main cannot be observed (missing remote-tracking canonical main ref or git
    error), reclamation fails closed — neither staging waiting output nor
    entering post-merge release or retirement. While remote canonical main does
    not contain the submitted `head`, the runner verifies (using canonicalized
    porcelain worktree lookup) that the worktree is registered and non-primary,
    is not todo-owned (failing closed on an ownership read error), still has
    the submitted branch checked out at the submitted `head`, is clean, and is
    observed `Idle` via the runtime adapter's `worktree_activity` (re-checking
    `worktree_activity` immediately before renaming each admitted path out, and
    failing closed on `Active` or observation error).
  - **Merged ad-hoc worktree and branch release:** Runs in deferred work for
    every considered project (regardless of `regenerable` or todo enablement),
    serialized across concurrent runner invocations by non-blocking
    `state/ad-hoc-release.lock` (parallel to `state/delivered-release.lock`)
    and reusing `instrukt-core::git`'s shared mechanical release primitives in
    strict worktree → local branch → `origin` remote branch order. When remote
    canonical main contains the submitted `head`:
    1. **Worktree release (gates all branch cleanup):** Look up the worktree in
       `git worktree list --porcelain` using canonicalized path comparison
       across both the recorded worktree path and its deterministic move-aside
       staging location beside the worktree (keyed by the stable worktree
       identity and distinct from delivered-todo and regenerable-output staging
       locations) so a crash between move-aside and removal resumes removal or
       restoration rather than misclassifying the worktree as absent. If
       neither path is listed, or if the listed worktree moved to newer
       commits, switched to another branch, or became detached, leave it
       untouched and settle step 1. Otherwise (still on the submitted branch at
       the merged `head`), remove it via deterministic move-aside / recheck /
       remove / restore-on-failure only if non-primary, not todo-owned (failing
       closed and keeping owed retry on an ownership read error), not held back
       by undeleted staging output, unlocked, clean, and observed `Idle` via
       `worktree_activity` (failing closed on `Active` or observation error).
    2. **Local branch deletion (runs only once step 1 is settled; gates
       `origin` cleanup):** When the local submitted branch still exists, check
       that it is non-canonical, checked out in no worktree, not owned by a
       todo (`project/instrukt/spec/domain/work`), and holds no commits beyond
       the submitted `head`. An ownership read error fails closed without
       touching local or `origin` branches and keeps cleanup owed for retry. If
       the local branch is owned by a todo, checked out in any worktree, or
       holds commits beyond the submitted `head`, leave both the local branch
       and any `origin` remote branch (and its tracking ref) untouched and
       settle branch cleanup with no retry owed. Otherwise delete it atomically
       via compare-and-swap (`git update-ref -d refs/heads/<branch> <tip>`),
       keeping cleanup owed for retry on transient deletion failure.
    3. **Remote branch deletion on `origin` (runs only once step 1 is settled
       and the local branch is deleted or absent):** When a
       `refs/remotes/origin/<branch>` tracking ref exists, perform remote git
       operations non-interactively (`git::run_remote`, `GIT_TERMINAL_PROMPT=0`)
       with fully qualified `refs/heads/<branch>` refspecs: inspect `origin`'s
       live tip, prune the stale tracking ref if already absent on `origin`,
       leave `origin` untouched and settle if `origin`'s tip holds commits
       beyond the submitted `head`, or lease-delete via
       `git push --force-with-lease=refs/heads/<branch>:<tip> origin --delete
       refs/heads/<branch>` when `origin`'s tip holds no commits beyond the
       submitted `head` (keeping cleanup owed for retry on transient remote or
       prune failure).
    4. **Retirement:** Once no worktree, local-branch, or `origin`-branch
       cleanup remains owed, record `(project, worktree, submission_id,
       retired_at)` in `state/worktree-retirements.db` under
       `state/worktree-retirements.lock` and prune stale retirement rows no
       longer present in `state/worktree-submissions.db`.
<!-- /planned-change:ad-hoc-worktree-submission -->

### Mechanical thread retention

While the computer's retention window is set, each runner invocation, after
its dispatch and event work, archives finished runtime threads of every
registered project whose checkout is on the computer, whatever modules that
project switches on. The contract is
`project/instrukt/spec/feature/runner/thread-retention`.

A pass reads, for each such project, the finished threads the selected runtime
lists for it through the adapter's finished-thread listing
(`project/instrukt/spec/feature/runner/session-continuity`). It keeps every thread a standing responsibility holds — the
session of its current binding, of its standing runtime binding, or of its
manual reservation, observed or bound — and every thread work associates with
one of the project's todos without a terminal outcome. When the standing
bindings or work's answers cannot be read, the pass archives nothing. A
project whose listing or whose work answer cannot be read in a pass is left
whole for a later pass: nothing is archived on a partial answer. Of the
remaining eligible threads across projects, the pass attempts the longest
quiet first, up to its bound on archive attempts whatever their outcome, each
archived only while the adapter finds the observation it was chosen from still
holds.

No pickup, event reaction or other command waits on a pass; only the
`instrukt tick` that runs one returns after it. In `instrukt run` it
runs on a thread of its own, started after a wake once the one an earlier wake
started has ended; in `instrukt tick` it runs after the tick has released the
runner and runtime-invocation locks, before the tick returns. Passes that
overlap converge. A pass
keeps no durable state: it reads the window from the admitted configuration
and eligibility from the runtime, work and the runner's standing bindings
every time. Each archive is a structured log event. A failed archive, a
finished thread whose latest activity the runtime does not report, a project
left for later and a pass that archived nothing for want of an answer
are logged with their cause when that cause appears or changes for its thread,
project or pass, as worktree reclamation reports what stays owed
(`project/instrukt/spec/feature/runner/worktree-reclamation`).

Retention runs where the runner already runs: the window adds no wake-up
demand (`project/instrukt/spec/feature/runner/module-installation`).

### Fleet query and membership

The fleet query carries a request of one query kind to each computer a consumer
asks, over the cluster connection configured on the asking computer, and waits
for all their answers together. A consumer asks with a deadline of at most 120
seconds; the wait ends when every computer asked has answered or the deadline
passes, whichever comes first. For the evaluation kind, the connection that
carries the wait does not time out before the deadline, whatever the cluster
connection's own timeout. Each kind travels on its own per-computer queue, so
a computer meets only the requests of the kinds it answers, and a build that
does not know a kind never takes one of its requests. A request lives 120
seconds; a computer that finds it expired leaves it unanswered. Each request
names a reply place of its own, random and of the kind's form, and a computer
answers only to such a place; a request it cannot read, of a form it does not
know or naming another place is left unanswered and logged on that computer.
Cluster Redis holds requests and answers for their lifetime and keeps nothing
of a kind's data beyond it.

A query that cannot start tells its consumer so, for the whole query and
before any computer is asked: no cluster connection is configured on the
asking computer, or the configured one cannot be used. Once started, the
consumer receives, for every computer asked, the answer as it arrived or what
the query observed instead:

- **The store could not be reached** when the query began.
- **The request could not be delivered:** the store refused it, or failed
  while it was sent.
- **The store failed while the answer was awaited.**
- **No answer before the wait ended.**

The asking computer is never asked through the store: a consumer that covers it
reads its own part locally. Reading an answer is the consumer's, and so is the
wording a consumer gives each of these outcomes; an answer the consumer cannot
read is the consumer's own reason.

The runner hosts each kind's answering on the computers that kind's owner says
answer:

- **History kind:** the long-lived `instrukt run`, on history's responder, as
  `project/instrukt/spec/feature/runner/history` states.
- **Evaluation kind:** wherever `project/instrukt/spec/feature/work/eval-report`
  says a computer answers. `instrukt run` answers on a responder of its own,
  apart from history's, so neither kind's answer waits for the other's.
  `instrukt tick` answers, before the rest of its wake, every unexpired request
  waiting for it when it starts, so a computer woken by the minute wake-up
  answers within the request's life. The answer is work's: the runner obtains
  it through the evaluation-answer interface and returns it as work gave it.
  Answering writes no report.

Every runner invocation on a computer with a cluster connection configured
keeps that computer's entry on the fleet membership record: `instrukt tick`
on each invocation that is not refused for a running `instrukt run`, and
`instrukt run` when its evaluation responder starts and at least once a minute
while it runs. A computer writes only its own entry. A member that stops
running stays on the record with when it was last seen; nothing removes an
entry. A consumer reads the whole record. An entry that names no computer
identity, or whose last-seen time cannot be read, is returned as such and
never fails the read. A read tells the store being unreachable apart from the
store refusing the read.

A responder or membership write that cannot reach the cluster store retries:
`instrukt run`'s responder in its own thread, and `instrukt tick` at its next
wake, running the rest of its wake meanwhile
(`project/instrukt/design/architecture/outside-gate`). While the failure lasts it is
recorded, with when it began, in the computer fleet's failure file
`state/computer-fleet.json`; a changed failure keeps the time it began, the
next success removes the file, a configured cluster connection that cannot be
used is recorded the same way, and the file is removed when no cluster
connection is configured. A failure to write or remove the file is logged and
leaves what the writer has recorded as it was, so the next outcome writes it
again; it is never taken as a recorded success. `instrukt events status`
reports the file as it reports the runner's other workers, under the name
`computer-fleet`, and reports a file it cannot read as that worker's failure. The file is written whole beside its previous
version and renamed over it, by `instrukt run`'s responder or by
`instrukt tick`'s fleet step, which the runner lock never lets run at once;
readers take no lock. It is current state the runner owns for this home, and
losing it costs nothing: the next attempt records the failure again.


The evaluation kind's uses of the cluster store — `instrukt run`'s evaluation
responder, `instrukt tick`'s fleet step, membership writes and the evaluation
report's asking — write nothing into the state database: the transport they
use keeps no reachability record, and whether the store can be reached
shows in `state/computer-fleet.json` instead. The one exception is an answer read from a
state database older than this build's schema, which first brings it to the
current schema once under the writer lock, as every read of an older database
does (`project/instrukt/spec/feature/work/state-database`). Beyond that they
never wait on, or hold, the writer lock that work commands wait on
(`sdlc/policy/state-storage`, Write isolation). Background event transport,
inbound webhook relay and the history-search responder keep each logical Redis's
one reachability record in `state/redis-reachability.db`, outside the state
database and its writer lock, logging loss and return once per transition
(`project/instrukt/spec/feature/runner/event-transport`); interactive paths
(`instrukt history search`, `instrukt mcp`, `instrukt install`, `instrukt eval`
and synchronous OAuth/OIDC callbacks) record no reachability so they never
contend on `state/redis-reachability.lock`.
Whether the cluster user permits the fleet query is checked where the
connection enters, at installation
(`project/instrukt/spec/feature/runner/module-installation`).


The fleet membership record is durable state (`sdlc/policy/state-storage`):

| Aspect | Declaration |
| --- | --- |
| Nature | Authoritative: the only record of which computers have been fleet members and when each was last seen. |
| Owner | The runner; each computer's runner writes its own entry and no other. |
| Loss cost | A member running `instrukt run` writes its entry again within a minute; a member that only ticks writes it again at its next tick, whenever its scheduling runs it. A member that is not running is missing from reports covering the whole computer fleet until it runs again. No evaluation data, stated intent or external effect is lost. |
| Medium | One hash in cluster Redis, the only store the computer fleet shares, one field per member; each write sets one field in one command. |
| Write isolation | Writers set separate fields and wait on no one; the record shares the cluster store with requests and answers but no key. |
| Scope | The cluster. |
| Durability | As the cluster store persists its data: instrukt's own Redis persists it, an operator-supplied one as its operator configures. |
| Bound and retirement | One entry of a few dozen bytes per computer identity that ever ran a runner with a cluster connection; a re-created identity adds an entry. Entries are not retired. |

### Home backup and guarded restore

`instrukt backup run`, `instrukt backup list`, and `instrukt backup restore`
execute as one-shot CLI invocations speaking provider-neutral S3-compatible
object storage directly through an established S3 client with bounded retries
and plain upload framing, never routed through `instrukt-outside`
(`project/instrukt/design/architecture/outside-gate`,
`project/instrukt/spec/feature/runner/home-backup`).

- **Snapshot confinement and streaming staging:** `instrukt backup run`
  serializes on `state/backup.lock` without taking `state/writer.lock` or
  `state/runner.lock`. Before snapshot collection, runner delegates company
  settings resolution and forward conversion to configuration (which enforces
  symlink confinement on its own company documents,
  `project/instrukt/spec/domain/configuration`). Runner confines its own backup
  roots and post-conversion snapshot inputs, pruning excluded trees before
  descent (including regenerable `companies/<name>/.instrukt/schemas/`,
  `state/.backup-staging-*`, `state/.backup-restore-staging-*`,
  `state/.backup-restore-rollback-*`, and local backup bookkeeping files) and
  refusing any visited escaping or unresolvable symlink fail-closed; symlinks
  are never archived as symlink entries. Each discovered SQLite store is
  snapshotted through core's reusable online-backup primitive into owner-only
  staging, verified, streamed immediately into the compressed `age`-encrypted
  archive, and unlinked before the next database is snapshotted. Pre-staging
  headroom is enforced against the shared-machine free-space floor
  (`general/policy/shared-machine-resources`) and staging is removed
  unconditionally on exit.
- **Publication, post-validation, and bookkeeping errors:** Staged upload,
  exact-size verification, in-region single-object or multipart server-side
  promotion, validation marking, and per-machine retention pruning follow
  `project/instrukt/spec/feature/runner/home-backup`. Runner also cleans stale
  remote staging objects and incomplete multipart uploads scoped strictly to
  this computer's namespace. Once `_validated/<key>` is written,
  `state/backup-state.json` records the published generation and success
  timestamp even if subsequent staging deletion, retention pruning, or orphan
  cleanup fails, while still recording the post-validation error, invoking
  `runner.notify`, and exiting non-zero. On any failed backup run, a failure
  writing `state/backup-state.json` never suppresses `runner.notify` and
  surfaces alongside the primary failure.
- **Guarded restore:** Restore enforces headroom across every filesystem
  written during staging and swap, stages on the same filesystem as each target
  subtree (handling mountpoint targets and symlinked `INSTRUKT_HOME` or
  `state/` layouts without cross-device rename failures), rejects unsafe tar
  paths and every non-regular/non-directory entry type, and verifies every
  restored SQLite store before touching the destination. Canonicalizing
  `--into` against active `INSTRUKT_HOME` prevents bypassing the live-home lock
  guard. Before acquiring any live-home lock or mutating the destination,
  restore enforces full component-by-component symlink confinement (rejecting
  symlinks at every component including the leaf) below the resolved
  destination root, resolved `state/` directory, and each company folder.
  Live-home restore verifies confinement on every fixed and dynamically
  discovered lock path before opening or creating it, then acquires
  non-blocking exclusive locks across all fixed home, company, and known-issues
  locks (creating absent fixed locks) and all dynamically discovered active
  home locks in deterministic order, holding them across the entire swap. After
  locks are held and before swap mutations or permission changes, restore
  enforces the same leaf-inclusive confinement on every restored destination
  path and its SQLite sidecars. During swap, replaced destination files are
  moved to same-filesystem rollback staging before renaming staged files into
  place, and pre-existing SQLite sidecars (`-wal`, `-shm`, `-journal`) are
  moved into that same-filesystem rollback staging after each main database's
  atomic rename succeeds (never unlinked mid-swap) so rollback restores both
  replaced databases and their matching sidecars intact; rollback staging and
  its moved sidecars are deleted only after the entire swap commits. Any
  mid-swap failure rolls back already-moved entries and sidecars from
  same-filesystem rollback staging; if rollback fails, restore reports the
  partial state and names the repeat-restore recovery door. Overwrite
  confirmation without `--yes` reads the controlling terminal when standard
  input carries the decryption identity and fails closed non-interactively.
- **Standing, staleness, alerting, and daily timer:** Runner owns the
  staleness threshold of `36 hours` past the last successful backup timestamp
  (or past the first recorded attempt timestamp when no backup has succeeded
  yet), evaluated whenever global `backup` is configured (whether admitted or
  withheld) and independently of the latest attempt's outcome. The local-only,
  lock-free standing query reads global backup configuration and
  `state/backup-state.json` without remote calls, returning standing or a
  structured `(path, reason)` error. Failure and staleness notifications follow
  `project/instrukt/spec/feature/runner/anomaly-notification`: failed runs
  notify directly; `instrukt tick` and `instrukt run` deduplicate staleness
  notifications under `state/runner.lock` via
  `state/backup-staleness-notified.json` keyed by episode anchor, recording the
  mark before invoking `runner.notify`. In `instrukt tick` and `instrukt run`,
  an unreadable or newer-schema `state/backup-state.json` logs a warning
  without aborting unrelated runner work and triggers no fabricated staleness
  notification, and an unreadable or unwritable deduplication mark logs a
  warning and skips notification rather than looping. `instrukt events status`
  reads backup standing independently of project/company admission, surfacing
  both active failure and staleness (and unreadable bookkeeping errors with
  path and reason) without either masking the other. Owned daily timer
  convergence and withdrawal follow
  `project/instrukt/spec/feature/runner/module-installation`.


### Runner background state


Background worker failure files, the run loop's wake-loop state files, and the
per-Redis reachability store live outside the state database so no interactive
command ever waits behind background writers on `state/writer.lock` or
`state/redis-reachability.lock` (`sdlc/policy/state-storage`).


Each failing worker outside `computer-fleet` (`history-extraction`,
`history-search`, `readiness`, deferred consumer source transitions and
keyed-start findings) keeps its current failure in
`state/runner-workers/<id>.json` (`{worker, failure, since}`, where `<id>` is
the deterministic digest of `worker`), written whole beside its previous version
and renamed over it with symlink refusal, preserving `since` across updates and
removed on recovery, shutdown or feature disable. `instrukt events status` reads
`state/runner-workers/` alongside `state/computer-fleet.json` without taking any
lock, skipping concurrent removals (`NotFound`) and surfacing any unreadable
`.json` file as a worker failure rather than health. Existing rows left in an
older state database's `runner_workers` table move forward into
`state/runner-workers/` preserving their original failure text and `since`
before the table is dropped, and read-only inspection of an older database
keeps those active rows visible without writing to disk
(`project/instrukt/spec/feature/work/state-database`). Deferred consumer source
transitions synchronize handover timeout recording and post-commit clearing per
`project/instrukt/spec/feature/runner/event-transport`.

| Aspect | Declaration |
| --- | --- |
| Nature | Authoritative for `since` (when the active failure streak began) and current operational status of each worker. |
| Owner | The runner; each worker owns its own file (`state/runner-workers/<id>.json` or `state/computer-fleet.json`). |
| Loss cost | Nothing beyond resetting `since`: the next failing pass records the failure again; no work, intent or external effect is lost. |
| Medium | One atomic JSON state file per worker under `state/runner-workers/` (and `state/computer-fleet.json`), written via temp-file + fsync + rename. |
| Write isolation | One file per worker; fixed workers have one writer at a time (`state/runner.lock`), keyed-start findings serialize per key under `runtime-key-<hash>.lock` for in-guard starts (including `instrukt review start`), under `state/runner.lock` for standing delivery findings, and under the target input lock for delivery-project verification (with atomic write-and-rename preventing corruption on any concurrent access), and consumer source transitions serialize under their per-consumer status lock; readers take no lock; none acquires `state/writer.lock` outside the one-time legacy table removal. |
| Scope | One home (`~/.instrukt`). |
| Durability | Persisted across restarts while failing so `since` and status survive until recovery; removed on success, shutdown or disable. |
| Bound and retirement | Zero files while healthy; one ~250-byte file per currently failing worker or start key, removed when that worker or key recovers. |

Background Redis writers (`instrukt run`, `instrukt tick` and `instrukt webhooks
serve`'s inbound webhook relay) keep each logical Redis source's last observed
reachability in `state/redis-reachability.db` (SQLite, WAL mode), keyed by the
endpoint identity digest, with `state/redis-reachability.lock` as its exclusive
write-isolation unit. Steady-state commands perform a lock-free WAL read and
return immediately when reachability is unchanged. On a transition or missing
row, background writers serialize on `state/redis-reachability.lock`, re-read
under the lock, upsert the row and emit `redis_reachable` or
`redis_unreachable` once. Interactive paths (`instrukt history search`,
`instrukt eval`, `instrukt mcp`, `instrukt install` and synchronous OAuth/OIDC
ingress callbacks) use unrecorded transport and never write this store or wait
on its lock. Existing rows left in an older state database's
`redis_reachability` table move forward into `state/redis-reachability.db`
before the legacy table is dropped, preserving transition continuity across
upgrade (`project/instrukt/spec/feature/work/state-database`). On each runner
wake or tick, entries for endpoints no longer in the admitted Redis
configuration are retired while preserving every configured endpoint's
transition state.

| Aspect | Declaration |
| --- | --- |
| Nature | External bookkeeping: last observed reachability of a logical Redis endpoint for once-per-transition logging (`project/instrukt/spec/feature/runner/event-transport`). |
| Owner | The runner's transport `Endpoint`. |
| Loss cost | At most one repeated `redis_reachable` or `redis_unreachable` log entry on the next background Redis command; no work, event, cursor or external effect is lost. |
| Medium | Dedicated SQLite store (`state/redis-reachability.db`, WAL mode) with exclusive advisory lock (`state/redis-reachability.lock`), matching its multi-process background writers (`instrukt run`/`tick` and webhook ingress relay). |
| Write isolation | Background writers only serialize on `state/redis-reachability.lock` on transitions and retirement; steady-state reads take no lock and perform no write; interactive commands never write or lock it; `state/writer.lock` is never acquired outside the one-time legacy table removal. |
| Scope | One home (`~/.instrukt`). |
| Durability | Persisted across restarts and invocations (`instrukt run`, `instrukt tick`, `instrukt webhooks serve`) so repeated passes do not repeat transition logs. |
| Bound and retirement | Bounded by the currently configured logical Redis endpoints (typically 1–2 rows; 0 when unconfigured), transiently plus any superseded endpoint until the next runner wake or tick retires unconfigured rows while keeping current endpoints' transition state. |


The run loop keeps its last skipped wake in `state/runner-skipped-wake.json`
(`{at, cause}`) and its last configuration admission outcome in
`state/runner-admission.json` (`{at, outcome}`, where `outcome` is `replaced`
or `kept`). Each file is written whole beside its previous version and renamed
over it with symlink refusal; the next non-skipped wake removes
`state/runner-skipped-wake.json` with symlink refusal (treating absence as a
no-op). `instrukt events status` reads both files without taking any lock or
creating files, refusing symbolic links and surfacing unreadable or corrupt
files as errors rather than healthy state. Existing rows left in an older state
database's `runner_skipped_wake` and `runner_admission` tables move forward
into `state/runner-skipped-wake.json` and `state/runner-admission.json` without
overwriting newer files before both legacy tables are dropped, and read-only
inspection of an older database keeps those legacy rows visible without writing
to disk (`project/instrukt/spec/feature/work/state-database`).

`state/runner-skipped-wake.json` is durable operational state
(`sdlc/policy/state-storage`):

| Aspect | Declaration |
| --- | --- |
| Nature | Authoritative operational state for the run loop's last skipped wake (timestamp and cause). |
| Owner | The runner (`instrukt run`'s main wake loop). |
| Loss cost | Losing it hides the last skipped wake in `instrukt events status` until the next skipped wake; the next non-skipped wake removes it anyway. No work, intent, or external effect is lost. |
| Medium | One bounded atomic JSON state file (`state/runner-skipped-wake.json`, `< 1 KiB`), written whole via temp-file + fsync + rename with symlink refusal. |
| Write isolation | Single writer (`instrukt run`'s main wake loop, serialized across processes by `state/runner.lock`); readers take no lock; `state/writer.lock` is never acquired outside the one-time legacy table removal. |
| Scope | One home (`~/.instrukt`). |
| Durability | Persisted across wakes and restarts until the next non-skipped wake clears it. |
| Bound and retirement | Absent while wakes succeed; at most one ~200-byte file while the latest wake was skipped, removed on the next non-skipped wake; excluded from home backups. |

`state/runner-admission.json` is durable operational state
(`sdlc/policy/state-storage`):

| Aspect | Declaration |
| --- | --- |
| Nature | Authoritative operational state for what the running `instrukt run` last did with admitted configuration (`at` and `outcome`: `replaced` or `kept`). |
| Owner | The runner (`instrukt run`'s main wake loop). |
| Loss cost | Losing it leaves `admission.runner` null in `instrukt events status` until the next runner wake overwrites it. No work, intent, configuration generation, or external effect is lost. |
| Medium | One bounded atomic JSON state file (`state/runner-admission.json`, `< 256 B`), written whole via temp-file + fsync + rename with symlink refusal. |
| Write isolation | Single writer (`instrukt run`'s main wake loop, serialized across processes by `state/runner.lock`); readers take no lock; `state/writer.lock` is never acquired outside the one-time legacy table removal. |
| Scope | One home (`~/.instrukt`). |
| Durability | Persisted across wakes and restarts until overwritten on the next startup or wake admission. |
| Bound and retirement | At most one ~100-byte file, overwritten in place on startup and every wake; never grows; excluded from home backups. |


### Event naming and producer declarations

Existing vocabulary is retained explicitly: `runner.upstream_changed` →
`runner.upstream_changed`,
`runner.ci_completed` → `runner.ci_completed`, `runner.main_failing` →
`runner.main_failing`, `runner.dependency_failing` → `runner.dependency_failing`,
and `workflow.finalized` → `workflow.finalized`.
The producing contexts remain owners of these facts; subscriptions keep
these names. Event-platform types use `instrukt.*`.
No compatibility alias or second occurrence is emitted.

The canonical received boundary is the open event envelope, not a closed enum
of these facts. Runner declarations use project origin;
upstream changes name the watched ref of the project's remote and main-failing
names the project's main, each as a repository ref with the observed revision
in its data, so a newer observation of the same ref takes the place of an
undelivered older one; CI completion names the candidate commit (including the
`no_ci` observation). Finalize-ready uses project origin and a todo subject. The existing occurrence-key columns
below determine stable IDs, including producer type, independently of payload
serialization. Producer declarations expose the existing payloads as typed data.

### Domain events emitted

The first build reads watched upstream refs with `git ls-remote` and uses
conditional requests for integrate candidates, canonical main and configured dependency-update branch heads.
Polling follows the cost contract in
`project/instrukt/spec/feature/runner/event-activation`. Missed
ticks are caught by the next state read. Signed native and GitHub requests also enter as ordinary cluster events; polling remains source reconciliation, with its own authoritative state.

| Event | Emitted when | Payload | Idempotency key | Consumer |
| --- | --- | --- | --- | --- |
| `runner.upstream_changed` | A watched upstream ref changes | Project, remote, ref, observed revision | Project, remote, ref, revision | `sdlc/procedure/upstream-watch` |
| `runner.ci_completed` | The integrate candidate's CI result completes, or the project has no CI | Project, candidate SHA, CI result (`success`, `failure` or `no_ci`) | Project, candidate SHA, CI result | Workflow's subscribed integrator |
| `runner.dependency_failing` | A check run on a current configured dependency-update head fails | Project, branch, head SHA, check run ID/name/conclusion | Project, branch, head, run ID and conclusion | Workflow's subscribed integrator, assessing and deduplicating bug work under its procedure |
| `runner.main_failing` | The CI of remote canonical main's head commit completes red; a red result on a commit that is no longer the head is not observed, as the head's own CI covers the combined state | Project, failing head commit | Project, head commit: a commit's red result is reported once, and a new head is observed afresh | Workflow's subscribed integrator, woken to restore the canonical branch (revert first, repair as separate work); the event authorizes nothing by itself |

`runner.review_needed` is a state: a newer request for the same subject takes
the place of an older one that delivery has not selected for handover. Its subject is
the pull request, or the integration branch for a candidate; the commit stays
in data.

| Event | Emitted when | Payload | Idempotency key | Consumer |
| --- | --- | --- | --- | --- |
| `runner.review_needed` | On a project that opted in to automatic review, a commit is owed a review and has no live request: it is the current head of an eligible pull request with no recognised verdict, or workflow finds that the active integration candidate owes one | Project, the exact commit, the pinned base commit its review starts from, and the request's number for that commit; for a pull request also its number, head branch and base branch | Project, commit, request number | The procedure subscribed to it under its own published declaration; the runner guarantees the subject, the data and the placement (`project/instrukt/spec/feature/runner/pull-request-review`) |

`runner.candidate_held` is an occurrence with the integration branch,
`repository_ref:<project>/origin/integrate`, as its subject.

| Event | Emitted when | Payload | Idempotency key | Consumer |
| --- | --- | --- | --- | --- |
| `runner.candidate_held` | On a project that opted in to automatic review, workflow finds the active integration candidate held (`project/instrukt/spec/feature/workflow/integration-gate`) and the runtime has answered for every session its uncovered commits name | Project, candidate commit, and each uncovered commit with the sessions it names and whether each was asked or no author of ours can decide for it | Project, candidate commit: a candidate is reported held once | Workflow's subscribed integrator, told which candidate waits on whose decisions; the event authorizes nothing by itself (`project/instrukt/spec/feature/runner/pull-request-review`, Asking a held candidate's authors) |

`runner.proposal_approved` is a state: a newer head of the same pull request
takes the place of an older one that delivery has not selected for handover.
Its subject is the pull request, `pull_request:<project>/<number>`; the head
commit stays in data.

| Event | Emitted when | Payload | Idempotency key | Consumer |
| --- | --- | --- | --- | --- |
| `runner.proposal_approved` | In a company home admitted for automatic review, an open pull request's current head is an admitted proposal, holds an approving verdict work answers is current and covers the canonical branch, and is not contained in the remote-tracking canonical branch | Project, the pull request's number, head branch and base branch, the exact head commit and the pinned base its verdict was admitted against | Project, head commit | Workflow's subscribed integrator, which composes that exact head into a candidate; the event authorizes nothing by itself |

<!-- planned:ad-hoc-worktree-submission -->
`runner.worktree_submitted` is a state: a newer submission for the same branch
takes the place of an older one that delivery has not selected for handover.
Its subject is the local branch ref,
`repository_ref:<project>/refs/heads/<branch>`; the head commit, worktree
path, optional submitting session, and submission identity stay in data.

| Event | Emitted when | Payload | Idempotency key | Consumer |
| --- | --- | --- | --- | --- |
| `runner.worktree_submitted` | `instrukt repo submit` admits a clean non-todo, non-company-home linked worktree on a non-canonical branch of an ordinary registered project and persists its submission record | Project, branch, exact `head` commit, canonicalized `worktree` path, nullable `session`, and `submission_id` (with `session` as related reference when present) | Project, `submission_id`: a deliberate re-submission of the same `head` wakes the integrator afresh, while undelivered duplicates on the same branch coalesce via state supersession and transport retries retain the same ID | Workflow's subscribed integrator, which assesses review coverage and composes the head into a candidate; the event authorizes nothing by itself |
<!-- /planned:ad-hoc-worktree-submission -->

Fleet attention's conditions are occurrences with a todo subject in their
project origin; which facts count, and from what point, is
`project/instrukt/spec/feature/runner/fleet-attention`'s.

| Event | Emitted when | Payload | Idempotency key | Consumer |
| --- | --- | --- | --- | --- |
| `runner.attention.execution_stalled` | The runner records that the session holding a todo's execution claim stopped, failed or is gone and its recovery did not move the work, or a start for the todo found no model in the order available | Project, todo, session when one existed, the workflow state observed, and whether the session stopped, failed, was gone or never started | Project, todo, session or the start's model order, workflow state | The procedure subscribed to fleet attention in the project |
| `runner.attention.input_waiting` | The runner observes the session holding a todo's execution claim begin a wait for input while work does not hold the todo waiting on a person | Project, todo, session, workflow state | Project, todo, session and that session's wait number on the todo | The procedure subscribed to fleet attention in the project |
| `runner.attention.hold_placed` | A change made on this computer places a dispatch hold on a todo, from any source | Project, todo, the hold's source, reason and time | Project, todo, the hold's placement time and source | The procedure subscribed to fleet attention in the project |
| `runner.attention.hold_released` | A change made on this computer removes a todo's dispatch hold, by release, replacement, group joining or label | Project, todo, the released hold's source and placement time | Project, todo, the released hold's placement time and source | The procedure subscribed to fleet attention in the project |
| `runner.attention.attempts_failing` | A role's attempt on a todo fails where an earlier attempt of that role on that todo already failed | Project, todo, the todo's identity, role, attempt, failure reason | Project, todo, the todo's identity, role, attempt | The procedure subscribed to fleet attention in the project |
| `runner.attention.fleet_quiet` | While the project's attention episode is open, its last active todo that is unheld and not a structural holder leaves active work or is held | Project, the todo whose change closed the episode | Project, the event that opened the episode | The procedure subscribed to fleet attention in the project |
| `runner.attention.raised` | An agent raises a condition about active todos of the project it works in | Project, the todos named, the obligation at stake; the raising session as the caller reference | One identity per raise | The procedure subscribed to fleet attention in the project |

The hold, repeated-failure and episode-end types are appended through the
fleet-attention contract in the transaction of work's record change. A stopped
execution's type is appended in the transaction that records the unrecovered
stop, a wait's in the transaction that records the wait, and an exhausted
start's in a transaction of its own; `runner.attention.raised` when the raise
is admitted.


### Event-platform facts emitted

For `instrukt.system.event.dead_lettered`, subject is the failing stream entry,
origin is none, and data declares string fields `attempt_count`, `consumer`,
`consumer_id`, `dlq_destination`, `failing_stage`, `original_entry_id` and
`original_stream`. It reports a parked act, not a failing lifecycle state.
No signal/correlation or runtime-lifecycle producer is added by this declaration.

### Domain events consumed

| Event | Producer | Payload | Idempotency key | Reaction |
| --- | --- | --- | --- | --- |
| `workflow.finalized` | work’s finalize-ready stamp, expressing workflow’s handoff | Project, todo, finalized revision | Project, todo, finalized revision | Wake the subscribed standing integrator for finalize-ready work |

The local event log preserves source facts and retryable publication with stable
occurrence IDs. Scoped Redis groups own transport progress; settled SQLite
cursors retain local accounting. A consumer's occurrence mark commits with its
accepted outcome before ACK. Replay and duplicate protection are bounded, and
handlers reconcile their subject against current state. Runtime session observations supply the five
semantic states; they do not expand the first-build event vocabulary or replace
record-backed completion.

## Event subjects and origins

The source events above concern a watched ref, a main revision or an
integrate candidate in their project origin. The event declarations define
their typed subjects (`project/instrukt/spec/feature/runner/event-envelope`).
`instrukt.system.event.dead_lettered` concerns the failing stream entry and
has no origin, as declared in Canonical fields.

The `runner.attention.*` events concern a todo in its project origin; a
condition between todos names the others, and a raise its raising session, as
related references.

## Use cases

- **T3 dependency compatibility** — [project/instrukt/spec/feature/runner/t3-contract](../feature/runner/t3-contract.md) — deterministic real-release checks, test-double agreement and nightly warning.

- **History** — [project/instrukt/spec/feature/runner/history](../feature/runner/history.md) — local extraction from T3 and merged search across computers.
- **Work dispatch** — `project/instrukt/spec/feature/runner/work-dispatch`
  — choose automatic or deliberate pickup of eligible work.
- **Session continuity** — `project/instrukt/spec/feature/runner/session-continuity`
  — session reuse, five-state observation, working on T3 Code once it is
  chosen, refusing a feature the chosen runtime cannot carry, and native
  delegation with record-backed attempts. Archive search and agent-owned
  session ending are retired goals.
- **Event activation** — `project/instrukt/spec/feature/runner/event-activation`
  — learn about upstream changes before deciding to reconcile a fork.
- **Task timing** — `project/instrukt/spec/feature/runner/task-timing`
  — arrange future work and recover missed recurring occurrences.
- **Anomaly notification** — `project/instrukt/spec/feature/runner/anomaly-notification`
  — notice unattended failures while keeping questions in their threads.
- **MCP access** — [project/instrukt/spec/feature/runner/mcp-access](../feature/runner/mcp-access.md)
  — use a declared server's tools under the right login and load them only when needed; sign in once, in your own browser, and be answered in the same turn.
- **Company containers** — [project/instrukt/spec/feature/company/company-containers](../feature/company/company-containers.md)
  — run each company apart from the others and from the host, keep its logins and conversations through a replaced container, update its tools without a new image and export and import it.

- **Pull-request review** — [project/instrukt/spec/feature/runner/pull-request-review](../feature/runner/pull-request-review.md)
  — have trusted authors' pull-request heads reviewed independently without anyone asking.


- **Requested review** — [project/instrukt/spec/feature/runner/requested-review](../feature/runner/requested-review.md)
  — have an exact committed worktree head reviewed independently on an assignment instrukt rendered from its coordinates.


- **Event facts and producer declarations** — `project/instrukt/spec/feature/runner/event-envelope`.
- **Discover declared event shapes** — `project/instrukt/spec/feature/runner/event-discovery`.
- **Scoped transport and publication recovery** — `project/instrukt/spec/feature/runner/event-transport`.
- **Independent retained reactions** — `project/instrukt/spec/feature/runner/event-consumers`.
- **Signed project and company sources** — `project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework`.
- **Single cluster intake** — `project/instrukt/spec/feature/runner/single-ingress-webhook-termination`.
- **GitHub provider translation** — `project/instrukt/spec/feature/runner/github-webhook-normalization`.
- **Enablement-driven infrastructure** — `project/instrukt/spec/feature/runner/module-installation`.
- **Continuing procedure responsibility** — `project/instrukt/spec/feature/runner/procedure-standing-agent`.
- **Eligible durable event handoff** — `project/instrukt/spec/feature/runner/procedure-event-delivery`.
- **Published subscriptions and durable activation acceptance** — `project/instrukt/spec/feature/runner/procedure-subscription-routing`.

- **Fleet attention** — `project/instrukt/spec/feature/runner/fleet-attention`
  — have stuck, converging or conflicting work across a project's todos attended to without watching its sessions.

- **Worktree reclamation** — [project/instrukt/spec/feature/runner/worktree-reclamation](../feature/runner/worktree-reclamation.md)
  — get the disk idle and delivered todo worktrees hold back without anyone running a deletion command, and reclaim one's own worktree during work.

<!-- planned:ad-hoc-worktree-submission -->
- **Worktree submission** — [project/instrukt/spec/feature/runner/worktree-submission](../feature/runner/worktree-submission.md)
  — record an ad-hoc linked worktree for integration and mechanical post-merge reclamation and wake the standing integrator with `runner.worktree_submitted`.
<!-- /planned:ad-hoc-worktree-submission -->

- **Thread retention** — [project/instrukt/spec/feature/runner/thread-retention](../feature/runner/thread-retention.md)
  — have long-quiet finished threads leave the thread list without anyone archiving them.

- **Home backup** — [project/instrukt/spec/feature/runner/home-backup](../feature/runner/home-backup.md)
  — encrypted nightly offsite backup and guarded restore of an instrukt home to provider-neutral S3-compatible object storage.

## Governing designs and decisions

- `project/instrukt/design/architecture/overview` — module boundaries
  and the CLI's execution shape.

## Context map position

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| configuration → runner | Customer / Supplier | Runtime mapping, module switches, runner settings, and company homes with their settings and secrets |
| workflow → runner | Customer / Supplier; Published language | Computed state, transitions and finalize-ready event used for dispatch |
| work → runner | Customer / Supplier | Work reads and command-contract writes: claims and reflection flushes, last-fired stamps, automatic holds, expired-record purge and per-role session bindings |
| runner → work | Customer / Supplier | Event-log append used when the finalize-ready stamp records `workflow.finalized` |
| docs → runner | Customer / Supplier | Procedures and their event subscriptions |
| publication → runner | Customer / Supplier | Project checkout paths recorded in publication state |
| work → runner | Customer / Supplier | The state database's file, writer lock and migrations, holding the runner's tables |
| company → runner | Customer / Supplier | Conversation hosting in `instrukt run` and the conversation assignment lookup, declared by runner and implemented by company (`project/instrukt/spec/domain/company`); a connector's direct message to one person, which MCP sign-in sends its links through |
| runner → company | Customer / Supplier | Runtime adapter, native conversation source and turn relay, keyed start, identity envelopes and the state database handle |
| runner → workflow | Published language | `runner.ci_completed` wakes the integrator to assess candidates; `runner.main_failing` wakes it to restore a failing canonical branch; `runner.dependency_failing` wakes it to assess failed dependency updates |

Carrying a company's knowledge proposals adds these crossings:

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| company → runner | Customer / Supplier | The proposal lookups runner declares and company implements: whether a head is an admitted proposal, the unestablished entries on remote-tracking branches and the store's condition |
| work → runner | Customer / Supplier | Through its GitHub boundary, the proposal pull-request credential's readiness (met, unmet with a finding, or GitHub cannot be asked), whether any pull request has a commit as its head, and opening a pull request for a branch under the proposal pull-request credential |
| runner → workflow | Published language | `runner.proposal_approved` wakes the company's integrator to integrate an approved admitted proposal's exact head |

Fleet attention adds these crossings
(`project/instrukt/spec/feature/runner/fleet-attention`):

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| runner → work | Customer / Supplier | The fleet-attention contract, called inside work's transaction for each change it makes on this computer to a todo's status, hold or attempts, with that change's facts |
| work → runner | Customer / Supplier | A project's active todos with their status and holds, read when a raise is admitted and when a runner-observed condition opens an episode |
| workflow → runner | Customer / Supplier | Whether a claimed todo waits on a person, carried by the existing assignment and read when a claimed session's input wait is observed |

The evaluation report across computers adds these crossings
(`project/instrukt/spec/feature/work/eval-report`):

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| runner → work | Customer / Supplier | The fleet query, carrying the evaluation report's request to the computers it covers and returning each answer or why there is none, and the fleet membership record, read by the report on the asking computer |
| work → runner | Customer / Supplier | This computer's answer to an evaluation request, through the evaluation-answer interface the runner declares, work implements and the CLI wires; the runner's responder returns it unread |

For automatic review the runner asks its suppliers and derives none of their
answers: work says whether a pull request is a todo's, whether a commit carries
a verdict and whether both identities are ready, and workflow says whether the
active candidate's content is covered and, for a held candidate, which
uncovered commits wait on which session's decision and whether the candidate
owes its own review. Through work's command contract the
runner records or withdraws a derived approval and has outstanding verdicts published,
handing over the eligible pull requests it observed at each head. It supplies
work with a commit's review requests, each with its number, standing, the
session it reached and pinned base, with the input that opened the turn a
session has in progress when it offers a revision, and with a named session's
conversation; it supplies workflow with whether the selected runtime holds a
named session. For a held candidate it sends each author ask through its input
delivery and tells the integrator with `runner.candidate_held`
(`project/instrukt/spec/domain/context-map`).


For a requested review the runner asks work whether the head's verdict stands
here, with the session that recorded its current version, or was handed off,
with the export that handed it off, for the pinned base work admits its
verdict against and, for a re-review, for the commit of that project whose
standing verdict has a version with the prior report's digest; it reads the
commit's review requests from its own delivery records.
It starts the requested reviewer through the runtime adapter under its own
start key, or wakes the existing reviewer of record under its start key; work
admits that reviewer's verdict like any other and hands each version it records
to the runner, which queues a verdict notice for each session that asked
(`project/instrukt/spec/feature/runner/requested-review`).


The runtime adapter and the event-source boundary form an
**Anti-corruption layer (ACL)** translating session operations and external
observations. These are
external boundaries, not additional bounded contexts. The runtime side is a Rust
trait and code implementations; T3 is the first, over authenticated native keyed-launch RPC, native-ID CLI reads and
read-scoped `subscribeThread` stream. The explicit
configuration name selects the implementation
(`project/instrukt/spec/feature/runner/session-continuity`).

Event activation carries the exact home and optional subject through this seam.
The adapter realizes ASAP or only-at-entry intent with steering, queued input
or idle entry under procedure-event-delivery. Runtime lifecycle and child-ending parent attention remain
runtime-owned. Instrukt delivers its own events/approvals under session-continuity;
stamps remain work-record evidence. Native instruction prose is resolved from
configuration through `@config`; it is never an adapter command template.

Todo dispatch reads work and workflow through runner-declared interfaces,
implemented by the todos crate and wired by the CLI. Work’s command contract
covers every runner mutation: recording execution claims, flushing pending
reflection and reading people's controls on ticks, writing last-fired stamps,
setting automatic holds, purging expired retained records, and reading and
writing per-role session bindings. Work owns validation and persistence of
those writes, and what a tick's reflection publishes.

For worktree reclamation the runner asks its suppliers and derives none of
their answers: configuration supplies the project's admitted declaration of
regenerable output, workflow each todo worktree's standing and what a
delivered todo still owes, and work the section of its record in which no
role attempt opens, together with the release of a delivered todo's worktree
and work branch (`project/instrukt/spec/domain/context-map`).

<!-- planned:ad-hoc-worktree-submission -->
For ad-hoc worktree submission and reclamation, work supplies the read-only,
lock-free `TodoWorkspaceOwnership` query wired unconditionally by the CLI
(`project/instrukt/spec/domain/work`), the runtime adapter supplies
`worktree_activity` (failing closed when active-turn state cannot be observed),
`instrukt-core::git` supplies the shared mechanical worktree-and-branch release
primitives, and the runner routes `runner.worktree_submitted` to an ordinary
project's standing integrator (`project/instrukt/spec/domain/context-map`).
<!-- /planned:ad-hoc-worktree-submission -->

For thread retention the runner asks its suppliers and derives none of their
answers: configuration supplies the computer's admitted retention window, and
work the native sessions bound to, or holding the execution claim of, a
project's todos that have not reached a terminal outcome. The runtime adapter lists finished threads and archives them
(`project/instrukt/spec/domain/context-map`).

For home backup, configuration supplies admitted global `backup` settings
(withheld alone when invalid) and company-home settings forward conversion,
runner's S3-compatible storage adapter forms an anti-corruption layer over
provider-neutral S3 APIs, and runner supplies publication's `instrukt status`
with the local-only, lock-free `HomeBackupStanding` query behind an interface
core declares and the CLI wires (`project/instrukt/spec/domain/context-map`).

## Known caveats

- The target delivery contract requires durable acceptance, bounded batch
  selection, procedure-first briefing and untrusted activation provenance. Its
  realization uses the selected runtime's supported input boundary. Missing
  steering degrades ASAP attention to queued input or idle entry without a
  validation finding. Runner automation never settles a standing T3 thread; a
  standing procedure may self-settle when parked dormant
  (`general/procedure/event-handling/overview`), and a settled one stays
  reachable (`project/instrukt/spec/feature/runner/procedure-standing-agent`).
- A people registry, person homes, voice and memory, tmux/TUI/chiptunes/person chips,
  one-time layout migrations, experiment matching, dsh upgrades,
  harness-install management and session/work-record migration are outside
  instrukt. Moving a todo between computers is not supported: the runner picks
  up only the todos of its own computer's work record, and GitHub carries no
  copy of a todo for another computer to take up.
- There is no installation inspector or incident-alert subsystem. Module
  infrastructure checks retain their existing contract; anomaly notification
  and the log bug hunter cover unattended failures.
- Event reactions activate agents under their declared roles. Script-run
  event actions and event-bound maintenance are outside scope. Path-based
  post-commit follow-ups use git hooks, including existing sync hooks.
- A project's fleet coordinator is the standing agent of its subscribed
  procedure in that project, one per computer that works the project.
  Runtime lifecycle remains runtime-owned.


- UC-HR1 is retired: machine maintenance is outside instrukt; its id is not reused.
- UC-HR2 is retired: machine maintenance is outside instrukt; its id is not reused.
- UC-HR3 is retired: machine maintenance is outside instrukt; its id is not reused.
- UC-HR4 is retired: machine maintenance is outside instrukt; its id is not reused.
- Other caveats are recorded in the feature specs.
