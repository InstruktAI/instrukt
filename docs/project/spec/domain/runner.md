---
description: Module-aware work dispatch, event activation, session capabilities, task timing and anomaly reporting without a consumer daemon, with opt-in signed ingress.
visibility: internal
---
# Runner — Spec

## What it is

The runner bounded context connects eligible work, received events and due
times to agent sessions through the runtime context's adapter boundary
(`project/instrukt/spec/domain/runtime`). It owns dispatch, keyed start
orchestration, operational session inspection, event-source translation and
time eligibility, including anomaly reporting. It executes the enabled modules'
work in one process, entered through `instrukt run` or `instrukt tick` and
woken by the OS scheduler. The long-lived `instrukt run` also hosts, through
hosting the company context implements, that context's thin protocol connectors
and the runner's shared keyed-concurrency JetStream consumer
(`company-conversations` on `INSTRUKT_CONVERSATIONS`,
`project/instrukt/spec/domain/company`); scheduled `tick` does not. It has no
consumer daemon beside the runner; with a company's connector declared, an
owned service keeps `instrukt run` itself running alongside the local NATS
server.


A separate opt-in loopback receiver on the designated ingress computer
stores webhook deliveries unread for the reacting computer and accepts MCP
sign-in returns, public help-desk verification clicks (`/hooks/inbound/helpdesk/verify/<token>`), and
conversation requests.
The work context owns work content, artifacts and stamps. Workflow owns
authorization and derived workflow state.


## Ubiquitous language

**Feedback observation**
: One untrusted plain-text submission. Repeated wording can come from
  independent observations.

**Curation batch**
: The bounded set of feedback deliveries taken together at a nightly wake.
  Only its screened safe members can enter a curation assignment.

**Local edge build**
: A host's own build of a Linux CI verified canonical `InstruktAI/instrukt`
  `main` commit. Its identity is `<version>+local.<sha40>` with the workspace
  version and the full lowercase hexadecimal commit ID. A published edge
  build uses `project/instrukt/spec/domain/distribution`'s identity.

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


**Webhook delivery**
: One request a sender posted to an address of the webhook form, stored as
  received. It is unverified and no event.

**External fact**
: An event the reacting computer publishes from a webhook delivery it verified
  against the home the delivery's address names; its source is the ingress
  computer and its subject an inbound source.



**Reacting computer**
: The one computer that verifies webhook deliveries and activates procedures for
  external facts: the computer `ingress.reactions` names, or the ingress when it
  names none.


**Activating computer**
: Where an event's procedures activate: the emitting computer for its own
  events, the reacting computer for external facts.

**Session binding**
: Work’s runtime and session id per todo and role, read and written by the
  runner through work’s interface; standing-agent bindings belong to runner.

**Runtime adapter**
: The vendor-neutral boundary owned by the runtime context
  (`project/instrukt/spec/domain/runtime`) and injected into runner by the CLI
  composition root. Runner invokes its universal live spine and optional
  capabilities without importing any concrete runtime adapter crate; its
  recognized native session is the key to work/standing assignment lookup, not
  a role supplied by the caller.

**Singleton key**
: The standing procedure, exact home and optional subject identity carried as an
  object key, separate from display title. Its authoritative database binding
  captures each generation and fixed native launch identity. Exact-key ownership
  admits one starter or deliverer at a time.

**Due task**
: An authorized task whose next occurrence is time-eligible. Without a
  schedule its one occurrence is due immediately.

**Catch-up**
: A task's decision to execute once or skip occurrences missed while the
  runner was unavailable.

**Wake-up**
: An outside invocation that gives instrukt an opportunity to consider time
  and available work; it is not a task-specific scheduler decision.

**Anomaly**
: A failure requiring attention that waits in no agent thread.


**Sign-in**
: Browser authorization by the account whose login an MCP call needs.
  The computer that started the sign-in claims the browser return from
  the receiver through the cluster messaging endpoint.

**Login owner**
: The machine operator in the issuing home, a company itself, or a person
  identified by their canonical email address within a particular company.


**Signed-in login**
: The authorization the runner keeps and renews for one login owner and
  one server. A client registration can serve many login owners.

**Issuer proof**
: How a sign-in's return must show which authorization server issued its
  code, decided once when the sign-in starts and never changed by a return:
  the return names its issuer (RFC 9207 `iss`), the operator accepted a return
  that names none, or the return is a signed return.

**Signed return**
: A sign-in's return that carries, in the browser address's fragment, an
  OpenID Connect ID token the provider signed for that sign-in's nonce, its
  client and its code; it is verified before the code is exchanged
  (`project/instrukt/spec/feature/runner/mcp-access`).


**Review request**
: The runner's fact `runner.review_needed`: a commit owed a review on
  instrukt's own initiative, answered by a standing reviewer
  (`project/instrukt/spec/feature/runner/pull-request-review`).


**Author ask**
: The runner's event `runner.review_decision_needed` to the authoring session
  of an uncovered commit in the active integration candidate, asking it to
  decide whether the commit owes review; deduplicated once per project, commit
  and session through the event log and NATS JetStream
  (`project/instrukt/spec/feature/runner/pull-request-review`, Asking a held
  candidate's authors).

**Proposal handoff**
: The runner's fact `runner.proposal_approved`: in a company home, an open
  pull request whose current head is an admitted proposal
  (`project/instrukt/spec/domain/company`) holds an approving verdict, and the
  company's standing integrator is woken to integrate that exact head.

**Worktree submission**
: A computer-local record created by `instrukt repo submit` naming an ad-hoc
  linked worktree's project, branch, exact `HEAD` commit, canonicalized path,
  optional submitting session and fresh submission identity, paired with the
  local fact `runner.worktree_submitted` that wakes the project's standing
  integrator (`project/instrukt/spec/feature/runner/worktree-submission`).

**Host-resource admission**
: The runner's decision for a wake on whether this computer can take new
  unattended work. A ceiling contributes a reason to defer pickup. Only
  when every ceiling permits pickup can the runner proceed.

**Disk pressure episode**
: One installation's continuous shortage across its monitored volumes,
  from the first confirmed breach through recovery of the whole set
  (`project/instrukt/spec/feature/runner/host-resource-admission`).

**Maintenance obstruction**
: A stuck state of the computer's mechanical upkeep in one upkeep area of one
  project or of the installation, identified by its stuck-state identity and
  recorded as an `instrukt.upkeep.<area>.stalled` fact; its resolution is the
  same family's `recovered` fact
  (`project/instrukt/spec/feature/runner/maintenance-attention`).

**Stuck-state identity**
: The digest of the facts that keep a maintenance obstruction stuck and decide
  whether it can be cleared without loss, excluding facts that move without
  changing either, such as an advance of remote main.

**Computer fleet**
: The computers that share one cluster NATS endpoint, each named by its instrukt
  computer identity. The identity belongs to an instrukt home, so two homes on
  one machine are two computers of the computer fleet. It is not a project's
  fleet, its active todos and the sessions working them, which fleet attention
  concerns (`project/instrukt/spec/feature/runner/fleet-attention`).

**Fleet membership record**
: The computer fleet's one record of its members on the cluster NATS endpoint: per member,
  its computer identity, when it was last seen, and its advertised compatibility
  metadata (running version, release channel, wire protocol version, and
  supported capability set).

**Fleet member**
: A computer of the computer fleet whose runner, `instrukt run` or
  `instrukt tick`, keeps its entry on the fleet membership record; it stays a
  member while it is offline.

**Fleet query**
: The runner's bounded request/reply over the cluster NATS endpoint between computers of
  the computer fleet: one request to each computer asked, all answers awaited
  together under one deadline, and for every computer asked either its answer
  or why there is none.

**Query kind**
: One consumer's requests and answers on the fleet query, travelling apart from
  every other kind's: merged history search, and the evaluation report's
  computer answers.

**Wire protocol version**
: The positive integer identifying the runner's shared cluster wire protocol
  series for fleet queries and compatibility negotiation. Changes within a
  series are additive; a non-additive change increments the version and fails
  closed across the boundary.

**Fleet capability**
: A bounded, opaque identifier advertised by a fleet member to declare support
  for a shared wire behavior. Optional capabilities are safe for unaware peers
  to ignore; required coordination capabilities must be mutually supported and
  otherwise fail closed.

**Compatibility refusal**
: The runner's fail-closed fleet query outcome when peers sit on incompatible
  wire protocol versions, a target peer lacks a required coordination
  capability, or a target peer's compatibility metadata is unreadable for a
  capability-gated interaction. Where protocol versions or missing capabilities
  establish which side is behind, the refusal names the outdated side (local
  computer or remote peer) and carries only safe, non-sensitive diagnostic
  context.

## Ownership boundary



- **Owns:** Per-computer history extraction/search and merged history queries
  (consuming runtime's non-live `ColdTextSource` for retained conversation text
  extraction and `RuntimeDeclaration`'s static legacy-history normalizer hook
  for legacy record normalization); module-aware runner execution; todo dispatch policy;
  procedure activation from events; NATS delivery of author-decision events for
  held integration candidates; operational session inspection, keyed start
  orchestration, and session reuse behavior; unattended event/approval delivery
  and runner-owned execution observation; time eligibility and missed-run
  decisions; anomaly-notification routing; resolving a session's assignment from
  work's, its own and the company context's facts; agents' access to declared
  MCP servers (which declarations a caller sees and the login a call carries),
  people's sign-ins to them and the logins kept from them; the meaning and
  writes of its tables in the state database (the event log, request validators,
  watched-ref observations, executions, authoritative object bindings and
  generation history, pending delivery targets and per-key locks, held task
  failures and the last wake-up, MCP client registrations, signed-in logins and
  their generations, and pending sign-ins and their waiting calls), whose schema
  is published in `project/instrukt/spec/feature/work/state-database`; the
  history store with its file, lock and migrations, holding retained history,
  source positions and import progress
  (`project/instrukt/spec/feature/runner/history`); encrypted home backup and
  guarded restore, its local bookkeeping and staleness-notification stores, its
  staleness threshold and local standing query, and convergence of the owned
  daily home backup timer (`project/instrukt/spec/feature/runner/home-backup`,
  `project/instrukt/spec/feature/runner/module-installation`); the runner's
  per-worker failure files (`state/runner-workers/` and
  `state/computer-fleet.json`) and its wake-loop state files
  (`state/runner-skipped-wake.json` and `state/runner-admission.json`).

- **Does not own:** The vendor-neutral runtime adapter boundary, concrete
  runtime adapters, runtime capability declarations, and T3 wire/compatibility
  contracts, owned by runtime (`project/instrukt/spec/domain/runtime`); work
  content, approval, workflow derivation or step completion evidence, owned by
  work and workflow; configuration storage and interpolation, owned by
  configuration; subscription document validation and delivery, owned by docs
  and publication; pushed-revision graph generation, owned by blueprint;
  session lifecycle, input delivery, restart, revival, handover, live
  transcripts and lifecycle cleanup, owned by the external runtime; connectors,
  conversations, explicit replies, curated working status, active-turn speaker
  resolution, the conversation tables, and company hosting / containers, owned
  by company (`project/instrukt/spec/domain/company`). Events, schedules and
  dispatch decisions are the runner's own; a runtime's task, schedule or event
  features are not used, and no live runner path reads a runtime's private
  database.
- **Published contracts:** `instrukt run`, `instrukt tick`, the runtime-neutral
  operational `instrukt sessions list` surface,
  `instrukt history extract|search|show`,
  `instrukt ticks status`, `instrukt mcp list|list-tools|call|sign-in|sign-out`,
  `instrukt backup run|list|restore`,
  `instrukt fleet members`, `instrukt fleet check-removal`, the local-only
  home backup standing query (core-declared, CLI-wired for publication), the
  sign-in return path, and wake-up, runner-service, and daily home backup timer
  registration by `instrukt install`; instrukt-owned start semantic-key
  discovery, keyed-start and present-idle rollover orchestration, and database
  locking; the hosting and the conversation assignment lookup that the company
  context implements and the CLI wires. Every operational sessions command
  accepts `--json`.
  Agents use configured native operations in their own conversation and
  record native child attempts through work. The adapter starts only without
  an agent or for an explicit native-capability gap. Native delegation returns
  shared workspace evidence. The unified `todo-owner` and its native shared children
  use one `<slug>/work` worktree and branch, with one workspace role admitted at a time
  and atomic completion/release through the work and workflow contracts. Events include
  `runner.upstream_changed`, `runner.branch_submitted`,
  `runner.ci_completed`, `runner.dependency_update_waiting`, `runner.main_failing` and
  `workflow.finalized`.
- **Allowed dependencies:** runtime supplies the vendor-neutral
  `RuntimeAdapter` universal live spine, structured active/recent turn
  observations, and declared optional progressive capabilities
  (`project/instrukt/spec/domain/runtime`,
  `project/instrukt/spec/feature/runtime/adapter`) through `instrukt-runtime`,
  without importing any concrete adapter crate; blueprint
  supplies its release-owned tool lifecycle to module installation;
  configuration supplies effective machine and project settings and company
  homes; publication supplies project checkout paths; docs supplies subscribed
  procedures; workspace supplies the durable
  `~/.instrukt/workspaces/` tree and `state/workspace.lock` for home backup and
  guarded live-home restore; work supplies records and session identity, and the state
  database's file, writer lock and migrations; workflow supplies assignments;
  company supplies conversation hosting and conversation assignments; GitHub
  supplies external observations. These relationships are specified in the
  context map position below.
- **Implementation roots:** `instrukt-runner` realizes this context, shared by
  `todos`, `events` and `history`, and depends on `instrukt-runtime`,
  `instrukt-core`, `instrukt-blueprint` and `instrukt-outside` (never
  `instrukt-runtime-t3`). `instrukt-todos` depends on `instrukt-runner`;
  `instrukt-cli` wires these crates and the concrete runtime adapter together.

The runner also owns in-guest jailed procedure execution
(`project/instrukt/spec/feature/runner/procedure-isolation`): refusing jailed
procedures on the general unjailed runtime, running one networkless container
per `(company, procedure)` backed by Pi over API keys with ordered failover,
terminating provider HTTP authentication inside the guest Provider Gateway
(enforcing `provider.data_collection: "deny"` on OpenRouter), enforcing
procedure `jail.tools` allowlists and verified customer identity binding inside
the shell-free guest Command Proxy, recording durable conversation/step/audit
rows and deduplicated failure episodes (`OperatorAttentionRequested`) in
`state/instrukt.db`, publishing live activity events on bounded local NATS
JetStream (`INSTRUKT_JAILED_ACTIVITY`), and exposing `instrukt jail` plus the
`jailed_runtime` summary in `instrukt events status`.

The runner also owns maintenance attention: which facts of its upkeep, and of
the upkeep outcomes publication, repository, work and the company context
report to it, are maintenance obstructions, their stuck-state identities and
the `instrukt.upkeep.*` families (Maintenance attention). The underlying facts
stay their owners'.

The runner binds an interactive MCP call to its login owner from the
selected declaration and the caller's effective view
(`project/instrukt/spec/feature/runner/mcp-access`). A machine declaration
in a company view can only be open. Absence of a speaker in that view
never selects the operator.


The login owner and server together identify the login, its renewal claim
and its cancellation generation. In the runner's state rows the empty
company and person pair denotes the operator. A company itself has a valid,
nonempty company slug and an empty person, and a company speaker has that slug
and a nonempty address. A company's own login also records the account it was
accepted for, since its owner does not name one. The same owner and
server identify the login for credential encryption
(`project/instrukt/spec/feature/work/state-database`). A pending sign-in
binds its state digest to this owner and server. Sharing a return address
shares neither a login nor authority to cancel one. A return can complete
only the original, still current sign-in for that owner, resource,
registration and generation.

Only a speaker's sign-in has waiting calls. A speaker's sign-in has a message
destination, and a company's own has one when its link is sent to a member. For
the operator and for a company itself the initiating command returns and ends.
The runner's maintenance pass completes every company sign-in without a waiting
call, and a subsequent request for the operator's login or the company's own can
claim its return through the existing ingress path. Each invocation authorizes and executes only its own request.
The pending sign-in retains the proof needed to finish authorization,
without retaining the link or a tool invocation to replay.


Fleet attention is the runner's: which facts of a project's active work are
attention conditions, the `runner.attention.*` vocabulary, each condition's
occurrence identity, a project's attention episode, the fleet-attention
contract work calls inside its record transactions, and the raise through
`instrukt events raise`
(`project/instrukt/spec/feature/runner/fleet-attention`). Each underlying fact
stays with its owner: work passes the facts of its own record changes, and the
runner decides which of them are conditions and appends their events.

The runner also owns the fleet query, the fleet membership record, and
cross-version fleet compatibility on the cluster NATS endpoint
(`project/instrukt/spec/feature/runner/computer-fleet-compatibility`): how a
request reaches each computer asked and its answer comes back, the deadline,
what the query observes when a computer has no answer or refuses on wire
incompatibility, the responders and the tick drain that carry each query kind's
requests on the computers that kind's owner says answer, who is on the record
with each member's last-seen time and advertised compatibility metadata, and
whether live advertised fleet capabilities permit retiring a shared wire
compatibility behavior (Fleet query and membership, below). Its published
contracts there are `instrukt fleet members`, `instrukt fleet check-removal`,
the fleet query, membership read, and capability-removal evaluation it offers
its in-process consumers, and the evaluation-answer interface it declares for
work, implemented by work and wired by the CLI. It does not own release channel
vocabulary or machine channel configuration (owned by configuration and
distribution), what a kind's requests, payload format versions, and answers
mean, which computers answer a kind, or how a consumer words a missing or
refused answer on its own surface: for merged history search these are
history's (`project/instrukt/spec/feature/runner/history`), and for the
evaluation report — including its kind-local answer format version, covered
computers, and pooling — work's
(`project/instrukt/spec/feature/work/eval-report`).


The runner also owns worktree reclamation: that and when the disk todo
worktrees hold is reclaimed on a computer, the removal of a project's declared
regenerable output, and the reporting of what stays owed. Its published
contract there is `instrukt repo reclaim`. It does not own a todo worktree's
standing, owned by workflow; the attempt lock and the release of a delivered
todo's worktree and work branch, owned by work; or the declaration of
regenerable output and its validation, owned by configuration
(`project/instrukt/spec/feature/runner/worktree-reclamation`).

The runner also owns ad-hoc worktree submission and its mechanical reclamation:
recording submitted ad-hoc linked worktrees through `instrukt repo submit` in
its runner-owned `worktree_submissions` table inside `state/instrukt.db`
atomically with `runner.worktree_submitted` in `events` under
`state/writer.lock`, announcing unconfirmed local facts immediately after
commit to the local NATS JetStream endpoint (`INSTRUKT_LOCAL`), reclaiming
declared regenerable output from waiting clean idle submitted ad-hoc
worktrees, releasing merged ad-hoc worktrees and their branches under
non-blocking `state/worktree-release.lock` via `instrukt-core::git` primitives,
and retiring settled post-merge submissions via conditional deletion in
`state/instrukt.db` (`project/instrukt/spec/feature/runner/worktree-submission`,
`project/instrukt/spec/feature/runner/worktree-reclamation`). Its published
contract there is `instrukt repo submit` (sharing the `repo` namespace beside
`instrukt repo reclaim` and repository's `instrukt repo commit`). It does not
own todo workspace or branch ownership (owned by work and queried through the
runner-declared `TodoWorkspaceOwnership` interface), live active-turn
observation (owned by runtime behind `RuntimeAdapter::worktree_activity`),
review verdicts or integration admission (owned by work and workflow), or the
declaration of regenerable output (owned by configuration).

The runner owns retention selection and the reporting of its deletion outcomes
through `project/instrukt/spec/feature/runner/thread-retention`. It consumes runtime's
guarded purge contract, work's protected-session answer and company's dialogue
membership answer. History owns dialogue admission and capture confirmation.
The pre-deletion behavioral-extraction answer is supplied through the separate
retention handoff below; retention owns neither its collector nor its stores.

The runner also owns encrypted home backup and guarded restore for a computer's
instrukt home (`project/instrukt/spec/feature/runner/home-backup`), which also
carries `~/.instrukt/` when moving a single-company guest between host boxes
(`project/instrukt/design/architecture/company-hosting`). It does not own
global `backup` configuration schema or entry validation (configuration), workspace lifecycle
or metadata envelopes (workspace, `project/instrukt/spec/domain/workspace`), or
`instrukt status` rendering (publication).

The runner also owns channel-gated self-update, post-install convergence and
health assessment, breaking-release hold and local platform-event handoff
(`instrukt.installation.release_held`), checkout-free platform-home standing
execution (`~/.instrukt/platform/`), local update bookkeeping
(`state/self-update.json` and `state/self-update.lock`), and the local-only,
lock-free `SelfUpdateStanding` query consumed by publication's `instrukt status`
(`project/instrukt/spec/feature/runner/self-update`,
`project/instrukt/spec/feature/runner/procedure-standing-agent`). It does not
own global `channel` configuration schema, layer rules, or validation
(configuration), release pipeline publication or asset format (distribution),
`instrukt status` rendering (publication), or the standing
`installation-inspector` procedure's breaking-upgrade choreography (`general`
maintenance procedures, `general/principle/intelligence-boundaries`).

The runner also owns the local speech-to-text server on macOS: while a company
home on the computer declares a connector, installation places its program and
model, keeps it running under an owned unit, checks and repairs it, withdraws
it when that demand ends, and writes the global layer's `llm.transcription`
entry naming it through configuration's revision-checked patch
(`project/instrukt/spec/feature/runner/module-installation`, Local
speech-to-text server). It does not own `llm.transcription`'s schema or
validation (configuration) or what a voice message becomes (company,
`project/instrukt/spec/feature/company/message-attachments`).

The runner also owns carrying a company's knowledge proposals to review and
integration, and what of them reaches the operator, in a company home
admitted for automatic review. Its review observation's fetch of a company
home prunes remote-tracking branches the remote no longer holds. On each
review observation's tick it considers only the heads of the home's
remote-tracking branches, never a branch that exists only on the computer,
and asks the company context's proposal lookups
(`project/instrukt/spec/domain/company`):

- **Opens pull requests.** For each such head that company admits as a
  recorded local proposal, is not contained in the remote-tracking canonical
  branch, and that no pull request, open or closed, has as its head, the
  runner has work's GitHub boundary open a pull request for its branch, as the
  identity the `company-agent` role selects. The pull request is then reviewed
  as every eligible pull request is.
- **Hands off.** When an open eligible pull request's current head is admitted
  by the company context for its author kind (recorded local proposal for a
  configured App bot, or trusted human pull request for a trusted human
  GitHub author), holds an approving verdict that work answers is current and
  covers the canonical branch, and is not contained in the remote-tracking
  canonical branch, the runner emits `runner.proposal_approved`.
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
- **On a proposal pass.** The review observation of a company home asks it once
  when at least one admitted proposal branch is checked (an unrecorded head in
  `read_heads`, a pull-request notice, an owed proposal pass, or a sweep) and
  skips it on rounds where no proposal branch is checked.
  - **Met:** pull requests are opened as above.
  - **Unmet:** only the opening of proposal pull requests is withheld, with a
    warning naming the finding and its door, and the checked proposal heads are
    recorded in `read_heads`; readiness is asked again when a proposal branch is
    next checked under the triggers above.
  - **GitHub cannot be asked:** only the opening is withheld for that pass,
    the source's cause is recorded and a warning is logged, as for automatic
    review's readiness; the proposal pass stays owed and the next round asks
    again.

Automatic review of the home's other pull requests, the handoff of heads
already approved and CI observation never wait on this credential. An opening
GitHub or the runtime cannot answer falls under
`project/instrukt/spec/feature/runner/pull-request-review`, Availability: a
warning is logged and the next tick tries again. An opening GitHub refuses
while the credential is met is a defect of the part: a warning carries GitHub's
answer, as the review pass warns of its own failures. Neither writes any
state. The verdict is work's,
and what the integrator does with the head is workflow's integrator's.

`runner.autostart` uses the explicit `{enabled, prep, work}` mapping owned by
`project/instrukt/spec/feature/configuration/layered-configuration`, available
in both configuration layers and controlling todos only. `runner.notify` is
global-only. Project-layer `events.watch: [{remote, ref}]` selects refs checked
each tick.

## Canonical fields

### Cold dialogue maintenance

History's core admits dialogue using runtime-owned structured provenance and
company-owned membership, through the contracts of
`project/instrukt/spec/domain/runtime` and
`project/instrukt/spec/domain/company`. It supplies the company membership
revision with each extraction. Direct human inputs and their agent replies
are selected by native message/turn identity; automated notifications and
autonomous exchanges do not become dialogue merely by sharing a qualifying
thread. Unestablished provenance admits no new automated content and supplies
no evidence for destructive migration.

The upgrade boundary (`instrukt install` and live `instrukt backup restore`,
`project/instrukt/spec/feature/runner/module-installation`) is the sole writer
of schema migrations on an existing older `state/history.db`, running
backup-first under `state/history.lock` and immediately reclaiming space that
schema migration freed. The history maintenance executor is the sole ongoing
writer of retained dialogue, source positions, capture confirmations,
maintenance outcomes, bounded resumable dialogue-selection pruning
(`history_selection_move`) and post-pruning or resumed reclamation, and creates
an absent store at the current schema; it never migrates an existing store at
an earlier schema version. A periodic pass runs independently of live dispatch,
input delivery and notifications; the long-lived runner supervises it, and
scheduled ticks run bounded due work without requiring the long-lived runner.
Each batch has a bounded source read, released before the local history
transaction. Cancellation and budget expiry leave committed progress available
to the next pass. Cadence and batch limits are code-owned maintenance
parameters, not per-thread configuration.

Explicit extraction (`instrukt history extract`) runs the maintenance drain
directly under `state/history.lock` and returns the completed extraction
outcome synchronously with no durable request store or receipt protocol.
Search, lookup and capture queries are read-only. Two refusal doors stay
distinct:

- **Earlier schema version (or an interrupted write's rollback journal on a
  snapshot read):** refused immediately before waiting for the store's lock by
  every non-boundary reader and writer — search, lookup, explicit extraction,
  capture queries, maintenance and host-side company search — directing to
  `instrukt install` (owner-side `instrukt install` for a hosted company).
- **Current schema with unfinished dialogue-selection pruning or pending
  reclamation:** reported by search, lookup and host-side company search with
  the owner-maintenance door (`instrukt history extract`), without migrating or
  compacting on read; explicit `instrukt history extract` executes that
  pruning and reclamation synchronously under `state/history.lock`.

History commands and hosted-home reads classify their home opening under the
CLI opening contract (`project/instrukt/spec/feature/configuration/owned-files`):
`search`, `show` and hosted company handles open with `Opening::Quiet`
(refusing older machine-owned configuration and behind stores, reading stores
via native SQLite `SQLITE_OPEN_READ_ONLY` + `PRAGMA query_only = ON` without
taking writer locks or migrating); `extract` and private `maintain` enter with
`Opening::Quiet` so a disabled module refuses without touching files or locks,
and transition to `Opening::Write` only once admitted with `modules.history`
on. None of these commands suppresses the history tracing destination (outside
`strict_inspection`), so extraction and private maintenance emit contracted
operation summaries and failure diagnostics without conversation content while
read-only store and home inspection performs no writes or migrations (SQLite
may create or reuse its transient `-shm`/`-wal` sidecar files when opening a
WAL database read-only). Retention execution reads likewise use
`Opening::Quiet`, whereas diagnostic `events status` keeps its caller's
`Opening::Diagnostic`. This writer and opening separation follows
`sdlc/policy/state-storage`.

### Capture confirmation

A capture is keyed by home, source incarnation and native conversation. Its
covered state consists of the runtime's opaque dialogue revision and the
history selection revision, including the company's membership revision where
applicable. A revision is not a timestamp or an incremental source cursor.
Only the transaction committing a complete stable conversation read, its
selected dialogue and its index can record current durable capture. Partial
pages, streaming content and pending hydration record no completed revision.
A changed source or selection revision makes the earlier capture stale.

The capture query is local and read-only and returns current, absent,
incomplete, stale, disabled or failed with its covered identity and revision.
It performs no extraction. Legacy retained content survives independently of
capture currency; preservation of that content never manufactures permission
to delete a newly observed source revision.

### Behavioral-extraction handoff

Retention declares a narrow read-only completion query, wired by the CLI to
the extraction owner. The request names the exact home, runtime source
incarnation, every native conversation whose content can be lost and its
runtime-owned execution revision. The answer is either durable completion for
that exact set of revisions, pending, unavailable, disabled, unsupported or
failed. The owner can report completion with no facts only after examining
that revision; a missing implementation or store is not an empty successful
extraction. Retention consumes the answer without opening an activity store,
choosing facts, running a collector or creating extraction work itself.

Only matching durable completion releases this handoff. Every other answer,
including absent CLI wiring, defers deletion with its cause while keeping the
runtime content. A changed execution revision requires a new completion
answer. This handoff covers dialogue and background-only threads alike and
is independent of cold-dialogue capture. It carries neither conversation text
nor raw execution payloads. Its implementation can be supplied independently
after retention's seam exists; unavailability is a runtime deferral, not a
reverse prerequisite in the work graph.

Work's runtime activity implements this interface
(`project/instrukt/spec/feature/work/runtime-activity`). The same interface
carries capture: the runner's bounded periodic maintenance, served by the
shared wake-up like history maintenance, asks work to capture within the
pass's bound, and work reads the selected runtime's optional behavioral
activity capability and keeps what it selects. The runner decides only when a
pass runs and how much it may do; a failed pass is logged, persists nothing,
and leaves completion pending, as retention keeps its own pass outcomes. Without a selected runtime
offering the capability, no pass runs and completion answers unsupported.

When the runner starts or wakes a session for a role, it hands work that
session's attribution — the session, role, selected model and version,
project or company, and the eval fingerprint in force — through a
session-attribution interface the runner declares, work implements and the
CLI wires, outside every runner transaction. A failed attribution is a
diagnostic; it never holds or fails the start.

### Deletion identity and native reconciliation

Retention's core evaluates the complete runtime-reported loss set, using
`project/instrukt/spec/feature/runner/thread-retention` for selection. A set
outside the admitted inventory, an unreadable protection owner or any member
without sufficient evidence defers the whole native operation. Immediately
before submission it refreshes work and standing protection, company
membership, capture and extraction answers, then asks runtime to revalidate
the observed set. It holds no work, history or company transaction across that
request. A changed set or revision returns to selection.

Retention records nothing of its own before the external command. It submits
under the command identity runtime derives from the observed loss set
(`project/instrukt/spec/domain/runtime`), so an unchanged observation always
yields the same command. The runtime's own record of that command, written
with the native effect, is the durable evidence of whether it was accepted,
rejected or never received. Every pass derives eligibility afresh from the
owners' current answers; an earlier observation or submission is never a
grant. An uncertain submission is settled on a later pass from runtime state:
a root runtime reports deleted by a retention command is that deletion; a root
still present is selected again, and when its observation is unchanged its
submission replays the native result instead of causing a second effect. A
root deleted by no retention command is reported as externally absent, not as
a retention success or evidence that capture or extraction occurred.

Request acceptance, native deletion and native content-cleanup completion are
separate states. Before admitting new deletion, each pass reads through
runtime the retention-issued deletions whose native cleanup has not completed
and reports them. A deleted tombstone with native dependency-delayed cleanup
is deleted with cleanup pending, not reclaimed storage. Cleanup failure stays
visible without re-deleting the thread. Within a running runner session, a root
the previous pass reported with cleanup pending is tracked in memory and
reported via structured logs once runtime confirms completion. The executor
admits only bounded work and defers new commands while runtime reports its
bound of retention-issued deletions with cleanup outstanding, or cannot say
how many there are.

### Cold maintenance state

`state/history.db` is the sole cold-maintenance SQLite store
(`sdlc/policy/state-storage`). It has one home scope, owner-only permissions,
refusal of store/sidecar symlinks, a bounded lock wait and declaration to the
backup-first upgrade boundary
(`project/instrukt/spec/feature/runner/module-installation`) for lock-free
copy-free inspection (`instrukt install --check`) and backup-first schema
migration (`instrukt install` and live `instrukt backup restore`). A brand-new
absent store is created at the current schema by its writer; an existing store
at an earlier schema version is refused by every non-boundary reader and writer
directing to `instrukt install` before waiting for its lock. Company stores
move with the company home; a host reader never upgrades or migrates them.
Thread-retention pass outcomes stay ephemeral (in-memory during a runner
session and emitted via structured logs) with no persisted database or lock
file, and explicit history extraction runs synchronously without a persisted
request store.

| State | Nature and loss cost | Writer and write isolation | Lifecycle |
| --- | --- | --- | --- |
| `state/history.db` and `state/history.lock` | Authoritative dialogue and capture confirmations; loss can destroy the last dialogue copy. Source positions are external bookkeeping; their loss repeats source reads. The FTS index is derived from retained dialogue alone. | Upgrade boundary for schema migration and schema-freed reclamation on an existing older store; runner history maintenance and synchronous `instrukt history extract` for creation when absent, ongoing capture, dialogue-selection pruning and post-pruning/resumed reclamation. All serialize under `state/history.lock`, separate from work. | Dialogue outlives runtime expiry. Capture records follow retained conversation identities. Schema migrations run backup-first at the upgrade boundary; dialogue-selection pruning removes only positively established A2A in maintenance and records pending reclamation atomically; reclamation resumes under this lock. |

SQLite schema migration (`user_version` forward steps and reclamation of space
those steps freed) runs only at the upgrade boundary under `state/history.lock`
after the pre-migration backup. Dialogue-selection A2A pruning runs in history
maintenance in bounded resumable batches (`history_selection_move`) using
retained structured evidence and company's historical membership answer, never
disappearance from the source. Unknown and imported human history stays.
Selection, retained texts, index changes and reclamation progress commit
together; native runtime stores remain read-only. Post-pruning or resumed
compaction holds only the history unit and runs in maintenance, outside caller
waits. No history path opens the state database or uses work's writer lock.

Host search obtains company-scoped locations opened with `Opening::Quiet`
through company's host catalog and opens each store via native SQLite
read-only access from the state-store infrastructure
(`Store::read(StoreAccess::ReadOnly)` under bounded concurrency and time
budgets, wrapping compound reads in a read transaction). It applies the
store's uniform schema admission rules before querying — reporting an older
schema or pending rollback journal (`SQLITE_READONLY_ROLLBACK`) with the
owner-side `instrukt install` door, a newer or below-baseline schema with its
upgrade/unsupported door, and a current-schema store with unfinished
dialogue-selection pruning or pending reclamation with the owner-maintenance
door — performs no in-memory or on-disk migration, and opens no writing
history path. It processes companies individually under a bounded resource and
caller budget, reporting unavailable, incompatible or over-budget stores
separately. Read-only access uses `SQLITE_OPEN_READ_ONLY` + `PRAGMA query_only
= ON` (never immutable mode on a changing live database), so SQLite may create
or reuse transient `-shm`/`-wal` sidecar files without modifying durable
database state.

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
- **Invariants:** Execution follows the enabled modules and whether
  `runner.runtime` (or receive-only ingress) activates events. Todo pickup mode
  controls todos only; event activation runs automatically on runner-enabled
  hosts independently of `modules.todos` and todo pickup mode. One process
  handles those active responsibilities. It runs only with the prerequisites it
  admitted at its start or at a later wake
  (`sdlc/principle/design-fundamentals`, Fail Fast); a long-lived runner part
  that depends on a service outside instrukt retries transient outages until
  that service returns (`project/instrukt/design/architecture/outside-gate`).
- **Identifier:** The invocation itself; no new durable invocation identifier
  is established by this contract.
- **Lifecycle:** Begins at a runner entry point and ends when that invocation
  exits. One runner lock per machine, `~/.instrukt/state/runner.lock`,
  serializes invocations; a tick exits at once while `instrukt run` holds it.
  The last wake-up is a row of the state database.

#### Host-resource admission within a wake

The invocation owns one synchronous decision shared by all projects.
Every wake evaluates it even without eligible work or available models.
It applies to fresh automatic pickup where workflow assigns the work
phase, including fresh task occurrences and work eligible after a hold
release. Deferral precedes claiming work or reserving a start. Preparation,
deliberate entry, mention handover, reconciliation of existing reservations,
running sessions and independent upkeep and event processing retain their
own eligibility rules. No hold, claim release or change to autostart settings
represents resource pressure
(`project/instrukt/spec/feature/runner/work-dispatch`).

Disk admission takes its thresholds from
`project/instrukt/spec/domain/configuration`. Each pass includes the home
and every registered checkout present as a directory, independent of
project configuration or module admission. A confirmed absent checkout or
one replaced by a non-directory is reported locally and skipped, just as
in project admission. Its registration alone cannot block pickup or
recovery. A returning directory participates in the next sample.

The runner measures unprivileged available bytes once per distinct device.
On a low reading it asks reclamation for relief and samples the whole set
again. A confirmed low volume after relief suffices to open an episode
(`project/instrukt/spec/feature/runner/host-resource-admission`).

Failure to inspect the home, establish which checkouts exist or measure
a monitored device leaves evidence incomplete. The runner reports the
affected root and cause locally, defers new work and retries on the next
wake. Uncertainty alone neither opens nor clears an episode. An unreadable
standing or failed transition write likewise leaves pickup deferred.
A committed transition needs no transport acknowledgement to take effect.
Samples and the decision expire with the wake (`sdlc/policy/state-storage`).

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
- **Contains:** The optional schedule, missed-run policy and occurrence under
  consideration. Work supplies the record and retains firing evidence.
- **Invariants:** The runner owns time eligibility and catch-up. It combines
  them with workflow's authorization and dependency decision and the pickup
  controls. The runtime wakes the recorded preparer in place.
- **Identifier:** The task and occurrence identify a run. Every run of the
  approved plan addresses the same native conversation.
- **Lifecycle:** Pickup reserves a due occurrence once. An unresolved
  delivery or firing blocks later occurrences. Only recurrence supplies
  another occurrence after success. The OS supplies generic wake-ups.

#### Worktree submission

- **Root entity:** A computer-local ad-hoc worktree submission.
- **Contains:** `project`, canonicalized `worktree` path, fresh 32-character
  lowercase hex `submission_id`, `branch`, exact `head` commit SHA, optional
  submitting `session`, and `submitted_at` (RFC 3339 UTC).
- **Invariants:** Admits only linked worktrees of an ordinary registered
  project — never the primary checkout, never an unregistered repository, never
  a company home repository (`company_repository: true` in `instrukt.yaml`,
  not directory path prefix or caller session;
  `project/instrukt/spec/domain/company`, where only admitted knowledge
  proposals enter automated integration via `runner.proposal_approved`;
  `project/instrukt/policy/standing-agent-freedom`), and
  never a todo-owned worktree (`project/instrukt/spec/domain/work`, queried
  unconditionally regardless of invocation working directory or transient
  `todos` configuration findings) — on a non-canonical local branch (never
  detached `HEAD`), with a clean working tree and resolvable `HEAD`. Performs
  no git push, no review-verdict check, no CI check, and no branch-name
  policing (`general/principle/intelligence-boundaries`,
  `general/principle/trust-and-guardrails`). Re-submitting from the same
  `(project, worktree)` supersedes the active submission row in place with a
  fresh `submission_id` in the same transaction that appends
  `runner.worktree_submitted` to `events`. Retiring a settled post-merge
  submission deletes only the row matching `(project, worktree, submission_id)`
  so a concurrent newer re-submission is never clobbered.
- **Identifier:** Keyed by `(project, worktree)` for the current active slot;
  each admitted submission carries a unique `submission_id`.
- **Lifecycle:** Created by interactive `instrukt repo submit` in one
  `state/instrukt.db` transaction together with `runner.worktree_submitted` in
  `events` (`project/instrukt/design/architecture/homes`,
  `project/instrukt/spec/feature/runner/event-transport`), followed immediately
  post-commit by `transport::announce` outside `state/writer.lock`. Retired by
  background runner reclamation once post-merge worktree, local-branch, and
  `origin`-branch cleanup has no owed retry remaining by deleting the matching
  `(project, worktree, submission_id)` row in `state/instrukt.db` under
  `worktree-release` → `writer` lock order. Historical submissions remain in
  `events` as operational accounting.

`worktree_submissions` in `state/instrukt.db` is durable state
(`sdlc/policy/state-storage`, `project/instrukt/spec/feature/work/state-database`):

| Aspect | Declaration |
| --- | --- |
| Nature | Authoritative computer-local record of active submitted ad-hoc worktrees awaiting integration or post-merge reclamation. |
| Owner | The runner (runner table in `state/instrukt.db`, schema migration 48). |
| Loss cost | Pending submitted ad-hoc worktrees lose automatic waiting-output reclamation and post-merge cleanup until re-submitted with `instrukt repo submit`; no git history, commit, work record, or already-published event is lost. |
| Medium | Table `worktree_submissions` in `state/instrukt.db` (SQLite WAL, `synchronous = FULL`), inheriting the backup-first upgrade boundary (`instrukt install`, `instrukt backup restore`), home backup, and native read-only non-migrating reader contract without a separate SQLite store. |
| Write isolation | Shares `state/writer.lock` with `events` so `instrukt repo submit` commits the submission fact and `runner.worktree_submitted` in one atomic transaction (`project/instrukt/design/architecture/homes`). Both reclamation passes use non-blocking `state/worktree-release.lock` outside `state/writer.lock`. The pressure pass may reclaim waiting output under the invocation’s `state/runner.lock` before taking the runtime dispatch lock. Deferred release stays outside `state/runner.lock`. Only its conditional retirement takes `state/writer.lock` briefly in `worktree-release` → `writer` order (`project/instrukt/spec/feature/work/state-database`). |
| Scope | One home (`~/.instrukt`). |
| Durability | Persisted across invocations, crashes, and restarts until superseded or retired on post-merge settlement. |
| Bound and retirement | Strictly bounded to currently active submitted ad-hoc worktrees on this computer (one row per `(project, worktree)`); re-submissions replace in place and settled post-merge rows are deleted conditionally on `(project, worktree, submission_id)`, keeping current state apart from history in `events`. |

### Events and conversations

Two paths bring the outside world to agents over the shared local NATS
JetStream spine, and their streams never cross. Domain events carry facts on
`INSTRUKT_LOCAL` and `INSTRUKT_EVENTS`: signed webhooks and observed state
become events, published procedures subscribe to them, and standing agents
answer in the home the event names. Company conversations carry a person
talking to a company's agent over the structurally isolated local stream
`INSTRUKT_CONVERSATIONS` (`instrukt.local.conversations`) and belong to the
company context (`project/instrukt/spec/domain/company`). A connector emits no
domain event into `INSTRUKT_LOCAL` or `events`, and `procedure-activation`
never attaches to `INSTRUKT_CONVERSATIONS`, so no subscribed procedure
(including wildcard `*`) is ever activated by a conversation message, and no
domain event reaches a conversation session
(`project/instrukt/spec/feature/company/conversations`,
`project/instrukt/spec/feature/runner/event-transport`).

A conversation turn's files travel with the turn's text, in memory, on every
path that delivers that text, and on no other. Keyed start takes them with the
assignment it is called with, beside the request, and hands them to the
runtime's start both on the first try and when it replays the request it
captured. They are never part of that captured request, a retired generation
or any other runner state, so the captured request stays the launch input a
retry replays unchanged. A successor generation and a rollover start from the
conversation assignment alone and carry no turn files; a turn's text and files
reach a successor only through a send, which carries that turn's files
(`project/instrukt/spec/domain/company`,
`project/instrukt/spec/feature/company/message-attachments`).


#### Product feedback intake and handoff

Runner owns the submission protocol, cluster intake and batch disposition
for `project/instrukt/spec/feature/runner/product-feedback`. The external
representation is a UTF-8 JSON object with exactly one string field,
`text`. Preserve the original value. Reject duplicate or extra fields,
blank text, and excess encoded body or decoded text before publication.
The sender uses the same bounds. When authenticated, the credential travels
only as an Authorization bearer token. No redirects, retries or response
body forwarding occur. A successful HTTP status closes the sender's wait.
An interrupted exchange can leave acceptance unknown
(`sdlc/policy/state-storage`).

One disjoint cluster subject carries observations to a work-queue stream.
The broker's stream incarnation and sequence identify each observation.
Capacity refuses a new append without evicting older work. Acknowledgement
removes a delivery and the age bound retires even unsettled deliveries.
Only a positive acknowledgement of storage in the intended stream permits
acceptance. The receiver never substitutes its local endpoint
(`project/instrukt/principle/one-home-per-concern`).

The single durable pull reader takes a bounded snapshot of available work
without waiting for arrivals. The capacity fits one curation opening.
Revalidate the envelope at consumption. Every observation needs a conclusive
decision from `project/instrukt/spec/domain/screening`. An unsafe decision
excludes both the observation and the screening reason. A missing decision
or interrupted pass leaves the batch unsettled
(`system/policy/information-boundaries`).

An empty safe set settles a fully judged batch immediately. Otherwise the
handoff is the accepted, placement-verified opening of the exact safe set
under `project/instrukt/spec/feature/runner/session-continuity`. The start
key identifies the ordered safe set within its stream incarnation. A retry
of that set reuses the binding. A changed set gets its own start and can
repeat an observation after partial acknowledgement. The broker alone
tracks unsettled observations (`sdlc/policy/state-storage`).

Only after handoff may the reader acknowledge each member of the judged
batch, including exclusions. Digest completion and operator alert delivery
are independent of settlement.

#### Conversation intake through ingress

The receiver serves bounded requests on a distinct path under the public
edge of `project/instrukt/spec/feature/runner/single-ingress-webhook-termination`.
It resolves one current route (`project/instrukt/spec/domain/configuration`)
and asks the company context to verify and translate the request.
Rejected or ignored requests end there. Only addressed messages proceed.
Intake neither consults event reaction placement nor activates a procedure.

On the declaring computer the destination is local. For a remote destination,
the receiver makes one expiring Core NATS request on the existing cluster
connection to that computer's route. Request and reply subjects lie outside
the fleet and event streams. Broker permissions restrict both directions.
Only the paired endpoints can open the authenticated, encrypted payloads,
even if another subscriber receives them. Each binds direction, route, destination,
expiry and a fresh request identity. Neither is retained. The long-lived
runner answers only for its own current route. The receiving side checks
the binding through the company interface before publishing to the local conversation
stream in either case (`project/instrukt/spec/domain/company`).

Only confirmed local retention, including a recognized repeat, earns
acceptance. A missing responder, timeout, uncertain result or unavailable
stream leaves retry with the provider. No other computer takes over.
Intake bounds concurrent work and waiting independently of other receiver
paths (`sdlc/principle/architectural-defaults`, `sdlc/policy/security-awareness`).

For push connector kinds declaring subscription-handshake support (such as
WhatsApp), the same route accepts bodyless `GET` verification handshakes and
returns the verified challenge verbatim as `200 text/plain; charset=utf-8`
with `Cache-Control: no-store` without logging query parameters, while
continuing to return `405` to `GET` on non-handshake kinds (such as Teams).
For push kinds declaring company-held verification secrets, only guest-local
routes (`computer == ingress.computer`) are admitted; intake resolves solely
the declared verification-secret subset (never posting credentials). Multi-item
push deliveries validate and encode the entire batch before publishing the
first message and return `200` only after every message in the batch is
durably retained or recognized as a duplicate
(`project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework`,
`project/instrukt/spec/feature/company/whatsapp-conversations`).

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

`instrukt run` hosts independent durable consumers on the shared consumer
runtime supporting two delivery modes
(`project/instrukt/spec/feature/runner/event-consumers`):

- **Serialized (`max_ack_pending: 1`)** for domain event consumers
  (`procedure-activation`, `review-delivery`, `operator-alert`,
  `change-notices`), which `instrukt tick` also drains in bounded
  pending-then-new passes when `instrukt run` is absent (`change-notices` is
  drained from the cluster stream before sources run on a tick).
- **Keyed-concurrency (bounded `max_ack_pending > 1`)** for
  `company-conversations` on `INSTRUKT_CONVERSATIONS` (hosted by `instrukt run`
  only, never `instrukt tick`), executing distinct binding keys concurrently
  while serializing active work per key in an in-memory per-key queue with
  `AckKind::Progress` heartbeats (never burning `max_deliver` with busy-key
  `Nak`). A failed attempt returns `AckKind::Nak(Some(delay))` and releases
  the key's active slot immediately so newer ready messages for that key
  proceed ahead of the deferred retry.

Declaring any company connector demands the local NATS server (`nats.local`)
and prepares `INSTRUKT_CONVERSATIONS`, `INSTRUKT_LOCAL_DLQ`,
`INSTRUKT_ADVISORIES`, and `company-conversations` independently of
`modules.events`, and `instrukt events status` inspects that consumer whenever
connectors are declared. One consumer's slow handler or unreachable endpoint
does not block unrelated readers or local work. SQLite writer-lock ownership
is limited to local write sections; network waits and reactions run outside it.

A1's local event log remains the one local record. NATS JetStream owns delivery
bookkeeping: positions, bounded replay, attempts, dropping a repeated event ID
for seven days, and setting aside what keeps failing. Existing local event rows
retain retryable publication status and coordinates so a committed fact is
published later with its original ID. This supplies no separate outbox/inbox service and
no accepted ingress buffering during a cluster outage.

Every cluster-scoped runner capability — cluster event transport, computer fleet
membership and queries, merged history search, and MCP sign-in returns — shares
the runner's single cluster NATS client boundary supplied with configuration's
typed endpoint transport classification (`project/instrukt/spec/domain/configuration`,
`project/instrukt/spec/feature/runner/event-transport`). When `nats.cluster.url`
declares explicit TLS-first transport (`tls://<host>:<port>`), the runner
establishes TLS immediately on TCP connect before reading any NATS protocol
greeting, sends SNI and verifies the server certificate chain and hostname
against system root certificates, ignores backend-advertised server-discovery
addresses on the TLS-first cluster connection, authenticates inside the TLS
tunnel with this computer's own NKey signing key, and fails closed with no
plaintext downgrade and no silent fallback to the local NATS server. The local
loopback endpoint (`nats.local.url`) remains plain and isolated on its own
independent connection slot so cluster verification, authentication, or
connectivity failures leave local event streams, local company conversations,
and unrelated local work unaffected while surfacing visibly without secret
disclosure across `instrukt install`, `instrukt install --check`, `instrukt
events status`, and cluster operations
(`project/instrukt/spec/feature/runner/module-installation`,
`sdlc/policy/security-awareness`).

### Mechanical canonical checkout maintenance

Each tick observes and fetches canonical main before dispatch for considered
projects. A canonical project checkout on canonical main behind observed remote
main with no tracked or staged changes is fast-forwarded to the observed commit
(`git merge --ff-only --no-overwrite-ignore`), leaving non-colliding untracked
files untouched on disk; post-merge publishes documentation and hands the
revision to enabled blueprint. A checkout with tracked or staged changes,
untracked or ignored files that `git merge --ff-only --no-overwrite-ignore`
refuses to overwrite, a non-canonical branch, or diverged history is preserved
untouched, and a later tick retries. This is mechanical runner work,
independent of event enablement and without a GitHub API call or a main-ahead
event.

Observing remote main is one attempt through the outside gate per wake, keyed
by the project's canonical remote
(`project/instrukt/design/architecture/outside-gate`). Its service rules judge
an observation or fetch that exceeded its bound, could not resolve the remote's
host or connect to it, or carried an HTTP `429` or `5xx` answer from the remote
as temporarily unavailable at the remote's scope, reading Git's diagnostics in
the C locale; every other failure is a defect. A refusal, and a defect in
observing remote main, is a maintenance obstruction of the checkout area
(Maintenance attention); a temporary unavailability is waited out under the
outside gate and is never an obstruction, however long it lasts.

### Mechanical worktree reclamation

Before pickup, host-resource admission can request one bounded output-only
reclamation pass; its eligibility, safeguards and release boundaries follow
`project/instrukt/spec/feature/runner/worktree-reclamation`.

On each invocation, after its dispatch and event work, the runner reclaims
worktree disk across every considered project (`todos` or `events` switched
on; registered projects with both off are not considered and add no wake-up
demand) under `project/instrukt/spec/feature/runner/worktree-reclamation`.
This work starts no session; reclamation that stays owed for a cause retrying
cannot clear is a maintenance obstruction of the reclamation area
(Maintenance attention), and reclamation emits no other event:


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
  of todo enablement or admission, reading active submissions lock-free from
  `worktree_submissions` in `state/instrukt.db` and retiring settled post-merge
  submissions via conditional single-row deletion in `state/instrukt.db`.
  Todo-owned worktrees and branches (`project/instrukt/spec/domain/work`,
  queried unconditionally) and unsubmitted checkouts stay untouched.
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
    observed `Idle` via `runtime`'s optional `worktree_activity` capability
    (`Capability::WorktreeActivity`, re-checking immediately before renaming
    each admitted path out, and failing closed on `Active`, unsupported
    capability — reported distinctly from transient failure — or observation
    error; confirmed archived or purged/absent sessions are non-active and do
    not block).
  - **Merged ad-hoc worktree and branch release:** Runs in deferred work for
    every considered project (regardless of `regenerable` or todo enablement),
    outside `state/runner.lock` and `state/writer.lock`, serialized across
    concurrent runner invocations by non-blocking `state/worktree-release.lock`
    (shared with todo withdrawal and delivered-todo release) and reusing shared mechanical
    Git release operations in strict staged-output sweep → worktree → local
    branch → `origin` remote branch → retirement order. No pre-effect durable
    intent record or git ref marker is written: git state and the filesystem
    alone determine what remains owed on retry. When remote canonical main
    contains the submitted `head`:
    1. **Staged-output sweep and hold-back (gates release and retirement):**
       Sweep staged waiting-output directories in the worktree's parent
       directory matching the stable `(project, canonicalized worktree path)`
       identity (a confirmed-absent parent directory has no staged output to
       sweep). Whenever staged output for that worktree identity remains
       undeleted, or an existing parent directory could not be read in full,
       hold back the entire post-merge release and keep the
       `worktree_submissions` row active and owed for retry — regardless of
       whether the worktree itself is present, absent, moved, switched, or
       detached — so staged output is never orphaned (matching delivered-todo
       release's hold-back guard).
    2. **Worktree release (runs only once step 1 holds nothing back; gates all
       branch cleanup):** Query `owns_worktree` (`project/instrukt/spec/domain/work`).
       An ownership read error fails closed without touching the worktree or
       any local or `origin` branch and keeps post-merge cleanup owed for
       retry. If the worktree is confirmed todo-owned (`owns_worktree == true`)
       or is the primary checkout, leave it untouched (never entering ad-hoc
       removal; todo-owned worktrees stay exclusively under `workflow` and
       `work`) and settle step 2. Otherwise look up the worktree in
       `git worktree list --porcelain` using canonicalized path comparison,
       first at its deterministic move-aside staging location beside the
       worktree (keyed by the stable worktree identity and distinct from
       delivered-todo and regenerable-output staging locations), then at the
       recorded worktree path. A folder listed at the staging location is one an
       earlier invocation moved aside and did not finish: while it is detached
       or on the submitted branch at a commit the submitted `head` contains,
       its removal or restoration resumes. When its commit is the submitted
       `head`, a worktree at the recorded path is one the runtime recreated for
       the conversation: leave it untouched and settle step 2. When its commit
       is older, the recorded path holds the submitted worktree, which is
       released next. If neither path is listed, or if the worktree listed at
       the recorded path moved to newer commits, switched to another branch, or
       became detached, leave it untouched and settle step 2. Otherwise (still
       on the submitted branch at the merged `head`), remove it via
       deterministic move-aside / detach / recheck / remove /
       restore-on-failure only if unlocked, clean, and observed `Idle` via
       `runtime`'s optional `worktree_activity` capability (failing closed and
       keeping cleanup owed for retry on locked, dirty, `Active`, missing
       capability — reported distinctly from transient failure — observation
       error, or transient removal failure). Only a folder in staging is
       detached, so a detached worktree at the recorded path is always one its
       user detached. Detaching frees the submitted branch for the runtime
       during the recheck and the removal; a worktree git lists at the recorded
       path by then makes activity there no reason to hold the folder. The
       folder is removed only while it is still at the commit it was detached
       from. Restoring puts it back on its branch, then at its path, only while
       the branch points at the folder's commit and is checked out nowhere else
       and the path is free; otherwise it stays in staging and cleanup stays
       owed.
    3. **Local branch deletion (runs only once step 2 is settled; gates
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
    4. **Remote branch deletion on `origin` (runs only once step 2 is settled
       and the local branch is deleted or absent):** When an `origin`
       remote-tracking ref exists for the submitted branch, inspect `origin`'s
       live branch tip. Remote operations target the fully qualified submitted
       branch reference and run without requesting credentials or other
       terminal input. If the branch is already absent on `origin`, prune its
       stale tracking ref and settle. If the live tip holds commits beyond the
       submitted `head`, leave `origin` untouched and settle. Otherwise delete
       the remote branch only with a lease requiring its live tip to remain
       equal to the inspected tip. A transient remote-operation or tracking-ref
       pruning failure keeps cleanup owed for retry.
    5. **Retirement:** Once no staged-output sweep, worktree, local-branch, or
       `origin`-branch cleanup remains owed, delete the matching `(project,
       worktree, submission_id)` row from `worktree_submissions` in
       `state/instrukt.db` under `worktree-release` → `writer` lock order.

### Maintenance attention

Maintenance attention records obstructions under
`project/instrukt/spec/feature/runner/maintenance-attention` when
`runner.runtime` is configured. Disk pressure also needs its local standing
on a computer running todo pickup without event transport. Its transitions
are recorded on runner wakes independently of transport admission.
Publication and delivery follow
`project/instrukt/spec/feature/runner/event-transport`.

**Upkeep areas.** Each area is one lifecycle family,
`instrukt.upkeep.<area>.stalled` and `instrukt.upkeep.<area>.recovered`, with
one subject per project or per installation:

| Area | Observed where | Counts as stuck | Waits, never stuck | Stuck-state identity |
| --- | --- | --- | --- | --- |
| `checkout` | The canonical checkout step of each wake, per considered project | A refusal: tracked or staged local changes (`local_changes`), not on the canonical branch (`wrong_branch`), a canonical branch that is not an ancestor of remote main (`diverged`), or a failed fast-forward (`fast_forward_failed`, carrying Git's redacted refusal including colliding untracked or ignored files refused by `git merge --ff-only --no-overwrite-ignore`); or a failure to observe remote main that the outside gate's judgment of the Git remote finds no temporary unavailability | A temporary unavailability of the remote, however long it lasts | The refusal kind and the local head, with the changed paths and whether remote main holds exactly their local content for local changes, the checked-out branch and whether the checkout is clean for a misplaced checkout, the local commits remote main lacks for diverged history, and the redacted remote-independent Git refusal text (which names any colliding files) for a failed fast-forward |
| `publication` | After the canonical checkout step, per considered project | The published commit differs from the head of the checkout's canonical branch while no sync a hook run started is running: the latest one failed, timed out, was not started or succeeded without reaching that head, or none was started | A sync still running | The latest hook-started sync's outcome and exit code, or that none was started |
| `graph_handoff` | After the canonical checkout step, per considered project with blueprint active | The latest post-merge or post-rewrite run failed to hand the revision to graph generation | — | The failed handoff |
| `reclamation` | At the end of one whole reclamation pass, per considered project | A worktree or branch stays owed because it holds uncommitted changes, is locked, has a declared regenerable path that is tracked, not ignored, a Git directory or behind a link, or the runtime cannot report worktree activity at all | A session active in the worktree, another pass holding the release lock, a transient Git, remote, runtime or record failure, and canonical main being unobservable | The set of owed items with their causes |
| `proposals` | The company home's review pass | A proposal identity whose readiness is unmet, a proposal whose pull request GitHub refused to open, or a proposal whose handoff failed | GitHub cannot be asked | The set of blocked proposals with their causes |
| `review_readiness` | The GitHub pass of each project opted in to automatic review | Readiness unmet | GitHub cannot be asked | Unmet readiness |
| `backup` | Each wake, from the local home backup standing query | A failed latest run, staleness past the backup staleness threshold, or unreadable backup bookkeeping | Backup unconfigured or never yet attempted | The standing |
| `self_update` | Each wake, from the self-update standing query, whose failed stage stands only while it holds (Self-update, *A recorded failure stands only while it holds*) | The standing reports a failed stage: a poll the channel refused, an install (download and verification included), a convergence or a post-install assessment | A poll the release channel answered as temporarily unavailable, however long that lasts; a convergence pending; never yet checked | The failed stage and the active release |

The installation area `disk_headroom` takes its observation from host-resource
admission. An open episode uses the recovery mark on every monitored
volume, including after reclamation and across restarts. The stuck-state
digest identifies the ceiling alone. Changes in readings, thresholds,
directory estimates or which devices are low leave that identity intact.

An area not observed in a wake — its project not considered, its pass not run,
its outside system temporarily unavailable, a sync still running — changes
nothing: an open obstruction stays open and none is opened, however long the
unavailability lasts, and no record of when it started is kept. Upkeep retries
mechanically whether or not an obstruction is open.

**Open state comes from the event log.** The newest `stalled` or `recovered`
fact of an area's family for the subject, among this computer's own
emissions, is the area's last published standing; no table records it. Each
wake compares what it observed with that fact:

| Last published | Observed | Appended |
| --- | --- | --- |
| none, or `recovered` | not stuck | nothing |
| none, or `recovered` | stuck | `stalled` |
| `stalled` | stuck, same stuck-state identity | nothing |
| `stalled` | stuck, another stuck-state identity | `stalled` |
| `stalled` | not stuck | `recovered` |

A `stalled` fact's occurrence identity derives from its type, subject,
stuck-state identity and the occurrence identity of the fact it follows
(none for the first); a `recovered` fact's from its type, subject and the
`stalled` fact it ends. Repeating a round, restarting the runner and two
rounds racing therefore append one fact, a return to an earlier stuck state
after a change is a new fact, and a recurrence after recovery is new. The
comparison reads without the writer lock and appends only on a transition,
through the event log's recording path in a short transaction of its own,
then announces it. Each wake's cost is two indexed reads per area and
subject (the newest fact of each type), independent of how many facts the
log holds.

**Placement and scope.** Upkeep facts are local: they are published on this
computer's local stream and activate only here, so another computer's
checkouts never reach this computer's agents. Project areas carry the
project's origin, a company home's repository included, and subject
`project:<slug>`; installation areas carry origin none and subject
`install:<computer>/instrukt`. Payloads, delivery and occurrence identities
are declared under Domain events emitted and Event-platform facts emitted.

**State.** The local event log in `state/instrukt.db` owns the durable
transition history. Its type and origin index supplies the latest standing
without a history scan. Host-resource admission uses the previous disk
standing to select the applicable threshold for fresh measurements.
Other upkeep areas have no bearing on pickup. Maintenance attention never
places a todo hold (`sdlc/policy/state-storage`).

### Mechanical thread retention

Retention maintenance executes the selection, handoff and reconciliation
contracts above and
`project/instrukt/spec/feature/runner/thread-retention`. Passes run after
dispatch without holding the runner, runtime-dispatch, work or history lock,
with no retention database or retention lock file: `instrukt run` serializes
passes in process on its single retention worker, and `instrukt tick` spawns
retention maintenance only when the runner lock was uncontended.

A pass observes bounded work, reads the retention-issued deletions runtime
still reports with cleanup outstanding before admitting new deletion and
returns at its maintenance budget. Accepted native cleanup continues under the
runtime's lifecycle and is observed on later passes. Per-thread, project and
pass deferrals and failures stay ephemeral — kept in memory across passes
within a runner session for cause-change reporting and emitted via structured
logs; status reports only whether retention is enabled and reads no persisted
retention outcome. An off capability, unknown eligibility, extraction deferral,
capture failure, uncertain command, confirmed deletion and pending native
cleanup remain distinct.

Retention runs where the runner already runs; it adds no event, agent
session or independent daemon. Periodic history demand is owned by
`project/instrukt/spec/feature/runner/module-installation`.

### Fleet query and membership

The fleet query carries a request of one query kind to each computer a consumer
asks, over the cluster NATS endpoint configured on the asking computer
(`project/instrukt/spec/feature/runner/module-installation`, Local NATS
server), and waits for all their answers together. A consumer asks with a
deadline of at most 120 seconds; the wait ends when every computer asked has
answered or the deadline passes, whichever comes first, and no timeout of the
connection ends it sooner. A consumer that supplies the membership record it
read and its own current time does not wait that long for a computer that is
away: one whose entry was last written more than five minutes before that
time, while a running member writes it at least once a minute. Such a computer
is asked like any other and its answer counts whenever it arrives within the
wait, but it holds the wait up for no more than the query's first ten seconds:
after them the wait ends as soon as every computer that is not away has
answered. A computer whose last-seen time is unknown or
later than the asking computer's time, or that has no entry, is not taken to
be away. Each kind travels on its own per-computer queue, so
a computer meets only the requests of the kinds it answers, and a build that
does not know a kind never takes one of its requests. A request waits on the
cluster endpoint until its computer takes it, also when that computer is not
running when it is sent, and lives 120 seconds; a computer that finds it
expired leaves it unanswered. Each request names a reply place of its own,
random and of the kind's form, and a computer answers only to such a place; a
request it cannot read, of a form it does not know, whose compatibility header
is malformed or naming another place is left unanswered and logged on that
computer. Expiry and reply-place validation come before any compatibility
check and before anything is sent to the reply place. The cluster endpoint
holds a request until it is taken or its lifetime ends and never stores an
answer: an answer reaches only a consumer waiting at its reply place. Nothing
of a kind's data is kept beyond that.

Within wire protocol version 1, a request that requires no coordination
capability travels in the flat baseline request form, which needs no membership
lookup for a query kind that does not consult the membership record; readers
ignore unfamiliar optional fields and optional capabilities
(`sdlc/policy/backward-compatibility-hygiene`). A request at another wire
protocol version, or one requiring a coordination capability, travels in a
structured compatibility form whose reply place, expiry, compatibility header
and kind payload all sit inside it, none of them at the flat form's top level.
The compatibility header travels in the request body; the request's transport
headers carry none of it. When a compatibility-aware responder takes an
unexpired request naming a valid reply place whose wire protocol version
differs from its own (a flat baseline request included, once its own version
is later than 1) or that requires a capability this computer does not support,
it refuses fail closed before the kind's handler runs, sends a bounded,
non-sensitive runner compatibility refusal to that reply place, and logs the
detailed diagnostics on that computer.

For capability-gated queries, and for consumers that supply a live membership
view, the runner evaluates known peer compatibility before a request is sent;
a runner compatibility refusal arriving at a reply place is decoded at the
fleet query boundary before kind decoding, while ordinary failure answers from
compatible peers pass through unchanged
(`project/instrukt/spec/feature/runner/computer-fleet-compatibility`). A
capability-gated query targeting a peer whose compatibility metadata is
unreadable fails closed without attributing either side as outdated. All
peer-supplied wire strings are length- and character-bounded at decode time,
and cross-peer refusal diagnostics remain strictly non-sensitive
(`sdlc/policy/security-awareness`).

Every computer that writes brings the fleet query's request stream and the
membership record's bucket on the cluster endpoint to its own configuration of
them, so that configuration is a shared wire surface like the request and
entry forms: within a wire protocol version it does not change.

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
- **Away:** no answer before the wait ended, and the computer was away when it
  was asked.
- **Incompatible protocol or missing required capability:** the runner refused
  the interaction fail closed, carrying the safe diagnostic context and, where
  protocol versions or missing capabilities determine it, whether the local
  computer or the remote peer is outdated (and any missing required
  capabilities); an unreadable peer compatibility entry fails closed without
  attributing either side as outdated.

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
  In a company environment — a home whose scope, as company answers it
  through the interface history's fleet search already reads, is a company's —
  neither `instrukt run` nor `instrukt tick` answers evaluation requests,
  keeps an entry on the fleet membership record or connects to the cluster
  endpoint for evaluation, as history's search there joins no shared fleet
  transport (`project/instrukt/spec/feature/work/eval-query`, Computers and
  companies).

Every runner invocation on a computer with a cluster NATS endpoint configured
keeps that computer's entry on the fleet membership record: `instrukt tick`
on each invocation that is not refused for a running `instrukt run`, and
`instrukt run` when its evaluation responder starts and at least once a minute
while it runs. A computer writes only its own entry, recording its last-seen
time alongside its compiled release identity (`BUILD_VERSION`, including
`<version>+edge.<sha12>` on `edge` builds), its resolved global release channel
(`Configuration::release_channel`: `edge` or `stable`, defaulting to `stable`,
refreshed dynamically in `instrukt run` when admitted global configuration
changes), wire protocol version and code-owned supported capability set. A
member that stops running stays on the record with its last written entry;
nothing removes an entry. A consumer reads the whole record. Reading it only
reads: it creates and changes nothing on the cluster endpoint, neither the
request stream, the bucket nor a durable consumer, and a record whose bucket
does not exist yet reads as empty. Decoding degrades per member and never fails
the read of other members: an entry naming no computer identity is counted as
unidentified; last-seen time decodes as a timestamp or unknown; compatibility
metadata decodes independently as advertised (preserving peer channel and
unfamiliar capability identifiers opaquely within safe string bounds and
ignoring unfamiliar fields), legacy-absent (when the entry carries none of the
compatibility fields), or unreadable (when the entry is malformed or any
compatibility field is invalid, incomplete, or out of bounds, never collapsing
into legacy-absent). A read tells the store being unreachable apart from the
store refusing the read.

Live capability-removal readiness is derived on read from the fleet membership
record under `project/instrukt/spec/feature/runner/computer-fleet-compatibility`,
evaluating all blocking conditions in one pass without consulting version
strings.

Operators and agents inspect live fleet membership through
`instrukt fleet members [--json]` and evaluate capability-removal readiness
through `instrukt fleet check-removal <capability> [--json]`. Both are strict
read-only inspection commands: they take no local lock, create no state or
identity file, need no configured `runner.runtime`, and read the fleet membership
record over the configured cluster NATS endpoint with this computer's key,
needing no permission beyond what installation checks for the fleet query
(`project/instrukt/spec/feature/runner/module-installation`). They are
admitted as machine-wide installation reads before any project-layer
configuration load
(`project/instrukt/spec/feature/configuration/roles-and-capabilities`).
`instrukt fleet members` writes its membership report (including per-member
degraded or unidentified entries) and exits `0` once the record is read, and
fails with one `instrukt:` stderr line and exit status `1` when no cluster
NATS endpoint is configured or usable or when the store is unreachable or
refuses the read; `instrukt fleet check-removal` writes its assessment and any
blocking conditions (including an unconfigured, unusable, unreachable, or
refusing cluster store) with no trailing `instrukt:` stderr line, exiting `0`
when removal is safe and `1` when unsafe, with invalid capability syntax
rejected as a usage error (`project/instrukt/design/architecture/overview`).
On a home whose machine-owned configuration an earlier release left behind,
both are ordinary reads
(`project/instrukt/spec/feature/configuration/owned-files`): each refuses
before reading the record, with one `instrukt:` stderr line naming the file,
its version and the `instrukt install` door, and exit status `1`. That
refusal is not about the cluster store: `instrukt fleet members` does not
present it as an unusable endpoint, and `instrukt fleet check-removal` writes
no assessment and reports no blocking condition for it.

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


The fleet query's uses of the cluster store — the history responder, `instrukt run`'s evaluation
responder, `instrukt tick`'s fleet step, membership writes and the evaluation
report's asking — write nothing into the state database: the transport they
use keeps no reachability record, and whether the store can be reached
shows in their failure files instead: `state/computer-fleet.json`, and the
history responder's under the runner's workers. A state database older than this build's
schema is refused, directing to `instrukt install`, as every read of an older
database is (`project/instrukt/spec/feature/work/state-database`). They never
wait on, or hold, the writer lock that work commands wait on
(`sdlc/policy/state-storage`, Write isolation). Events, the fleet query,
history and sign-in returns reach NATS.
Whether the cluster endpoint serves the fleet query for this computer's key
is checked where the connection enters, at installation
(`project/instrukt/spec/feature/runner/module-installation`).


The fleet membership record is durable state (`sdlc/policy/state-storage`):

| Aspect | Declaration |
| --- | --- |
| Nature | Authoritative: the only record of which computers have been fleet members, when each was last seen, and each member's last advertised compatibility metadata (running version, release channel, wire protocol version, and supported capability set). |
| Owner | The runner; each computer's runner writes its own entry and no other. |
| Loss cost | A member running `instrukt run` writes its entry (last-seen time and compatibility metadata) again within a minute; a member that only ticks writes it again at its next tick, whenever its scheduling runs it. A member that is not running is missing from reports covering the whole computer fleet and from capability-removal checks until it runs again; an empty record keeps removal unsafe. No evaluation data, stated intent or external effect is lost. |
| Medium | One key-value bucket on the cluster NATS endpoint, the only store the computer fleet shares, one key per member and only its latest value kept; each write sets one key in one operation. |
| Write isolation | Writers set separate keys and wait on no one; readers create and change nothing on the endpoint; the record shares the cluster endpoint with requests but no subject. |
| Scope | The cluster. |
| Durability | As the cluster NATS server persists its JetStream store on disk. |
| Bound and retirement | One bounded entry (a few hundred bytes, capped at decode) per computer identity that ever ran a runner with a cluster endpoint; a re-created identity adds an entry. Entries are not retired. |


### Questions between a developer's computers

A question asks one computer of the developer to act on what it holds and to
say what came of it, such as a command on a todo from the computer it runs on
(`project/instrukt/spec/feature/work/todos`). It travels over the cluster NATS
endpoint beside the fleet query and differs from it in two ways: the answer may
follow a change, and the messaging server vouches for who asks and who answers.

- Each subject names both computers. The server grants a computer's key only
  the subjects that name it as the one asking or answering, and only those
  addressed to it for listening. A key without this grant, as a company
  environment's, neither reaches a computer nor learns of one.
- Before a computer asks or answers anything, it tries whether the server lets
  it speak under another name or hear what is meant for another one. While it
  does, the computer takes no part, and `instrukt fleet computers` says so.
- A key that may manage the server's streams can have the server itself pass on
  a message under any name. Every computer of the developer needs that right for
  its events. No key of a company environment holds it.
- Nothing is kept on the endpoint. A question reaches a computer that listens
  at that moment. When none does, the server tells the asker at once that the
  question reached no one, and the asker does not wait for an answer. Without
  an answer in time from one that listens, the asker reports the outcome as
  unconfirmed, never as refused.
- The exchange carries what the owner of the operation defined and does not
  repeat a question by itself. Repeating one safely is that owner's rule.

Besides those commands, a home computer asks four things of a build computer
(`project/instrukt/spec/feature/runner/build-computers`). Each can be asked
again without a second effect.


- What it says of itself: its name, whether it is a build computer, and any
  projects it is fetching or could not fetch, with their causes.
- Whether it takes a todo of a project, naming the project's GitHub repository
  (`owner/name`, from `github.repository` or the remote its default branch
  tracks) as an optional field. A build computer that lacks the project's
  published code makes sure of the named repository through its runtime,
  publishes a finished clone through the existing publication path, and declines
  meanwhile without holding up the asker's five-second window — also when a
  person chose that computer; a project without a GitHub repository is declined
  for lacking the code. A computer that takes the todo answers with where its
  runtime starts the session and the model that session runs on, chosen there
  because accounts are that computer's. One that does not names the reason.

- That the runtime it named is its own. The home computer has just signed in
  there. The build computer answers with a digest of each sign-in its runtime
  lists, together with the names of both computers. Only the computer signed in
  to knows the sign-in, and an answer meant for one asker shows another nothing.
  Without that proof no session starts there.
- That a todo runs there from now on, before its session starts. The build
  computer fetches the project's code and keeps only which computer holds the
  todo's record.



A build computer asks its developer's other computers what they have of a
project's todos: some, only the project, or nothing. The answer also says
whether that computer keeps lists for the others, which a build computer and
one that only receives events do not. Only such an answer can establish that no
list exists.

Work's commands on a list carry that their sender is a build computer, and the
home computer does not ask back: the answer would be the same computer's word.
A computer answers one question at a time, so it asks nothing of the asker
while it answers. Before a command on the list is sent, the sender asks whether
the home computer is there. Without an answer the command was never sent, and
nothing was recorded.


### Home backup and guarded restore

`instrukt backup run`, `instrukt backup list`, and `instrukt backup restore`
execute as one-shot CLI invocations speaking provider-neutral S3-compatible
object storage directly through an established S3 client with bounded retries
and plain upload framing, never routed through `instrukt-outside`
(`project/instrukt/design/architecture/outside-gate`,
`project/instrukt/spec/feature/runner/home-backup`).

- **Snapshot confinement and streaming staging:** `instrukt backup run`
  serializes on `state/backup.lock` without taking `state/writer.lock` or
  `state/runner.lock`. Runner confines its own backup roots and snapshot
  inputs, company homes' `company.yaml` among them, pruning excluded trees before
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

Home backup consumes workspace's published storage root as opaque files,
including retained removals, under its existing snapshot contract
(`project/instrukt/spec/feature/runner/home-backup`). It interprets no workspace
metadata and runs no expiry. Snapshot collection and archive streaming use
runner's existing confinement and failure handling without holding the
workspace mutation lock across collection, streaming or remote I/O. Live-home
restore adds workspace's mutation lock to its fixed exclusion set before
destination swaps (`project/instrukt/spec/domain/workspace`).

### Channel-gated self-update

The runner executes channel-gated self-update on periodic wakes (`instrukt tick`
and `instrukt run`) without requiring inbound webhook ingress, an `events`
listener, a local `instrukt` git checkout, or a local Rust toolchain
(`project/instrukt/spec/feature/runner/self-update`,
`project/instrukt/design/architecture/homes`):

- **Wake-up integration and lock isolation:** Self-update runs outside
  `state/runner.lock` and `state/writer.lock` (after `instrukt tick` releases
  `state/runner.lock`, and in a bounded deferred background pass in
  `instrukt run`, matching worktree reclamation), serialized per home by
  non-blocking `state/self-update.lock`. Plain non-runner CLI installations
  without `runner.runtime` (and not receive-only ingress), with global
  `modules.history: false` and no enabled projects or company connectors,
  retain `TickMode::NoDemand`; default installations (global `modules.history`
  on) and hosts with `runner.runtime`, project `modules.todos`, or company
  connectors inherit the existing shared minute wake-up or runner service
  (`project/instrukt/spec/feature/runner/module-installation`).
- **Deployment-authority binary guard:** Under
  `project/instrukt/policy/deployment-authority`, self-update resolves its
  target executable from `$INSTRUKT_INSTALL_DIR/instrukt` when set, else the
  canonicalized path of the currently executing binary (refusing symlink or
  directory targets). When compiled as `BuildIdentity::Development` or running
  under an isolated development home (`home.is_development()`), self-update is
  inactive unless targeting an explicitly isolated `INSTRUKT_INSTALL_DIR`
  strictly outside `$HOME/.local/bin`, `$XDG_BIN_HOME`, and `$HOME/.instrukt`
  (and never targeting the live `$HOME/.instrukt` home), guaranteeing a
  development build never overwrites the live installed binary or live home.
- **Direct GitHub Releases polling and rate-limit discipline:** Using the
  machine's admitted global `channel` (`Configuration::release_channel`) and
  `github.api_url` (`project/instrukt/spec/domain/configuration`), the runner
  polls `InstruktAI/instrukt` directly with unauthenticated conditional HTTPS
  requests (`If-None-Match` carrying the persisted ETag scoped to
  `(channel, api_url)`, `Accept: application/vnd.github+json`,
  `X-GitHub-Api-Version: 2022-11-28`, `User-Agent: instrukt/<BUILD_VERSION>`):
  - On `stable`: `GET {api_url}/repos/InstruktAI/instrukt/releases?per_page=100`,
    filtering to non-draft, non-prerelease valid `v<major>.<minor>.<patch>`
    SemVer tags that carry both `SHA256SUMS` and an uploaded archive for this
    host's target. Pagination stops as soon as a page yields a ready published
    release for this host's target (bounded at `MAX_STABLE_PAGES = 10`,
    metered, and URL-confined).
    - **Stable polling cost** (`sdlc/policy/outside-call-cost`): because
      `stable` polling is unauthenticated, GitHub REST API counts every
      request — including `304 Not Modified` — against the 60-request/hour
      unauthenticated allowance (`ChargeRule::GitHubUnauthenticated` charges
      every status; GitHub exempts `304` only on authenticated requests). When
      idle and page 1 carries a host-target release, each due poll sends 1
      charged conditional `GET /releases?per_page=100` (`If-None-Match` ->
      `304 Not Modified`, avoiding response-body transfer while costing 1
      charged request), bounded by `MIN_POLL_CADENCE` (300 s, at most 12
      charged requests per hour per computer) and server `Retry-After` /
      `x-ratelimit-reset` / `X-Poll-Interval`. Per change on page 1 (new
      release or macOS join), the poll makes 1 charged `200` list request plus
      at most 1 `SHA256SUMS` download and 1 archive download (release-asset
      downloads, not REST API calls) when an update is admitted. Growth is
      `O(1)` (1 charged list request per due poll, preserving page-1 ETag) with
      total historical releases whenever any of the newest 100 releases carries
      the host target; only while all newest `100 * k` releases lack the host
      target does a due poll follow `Link: rel="next"` onto later pages up to
      `MAX_STABLE_PAGES` (10), withholding page-1's ETag only while
      `pages_fetched > 1` (at most `k <= 10` charged list requests per due poll
      until a host-target release appears on page 1 again).
  - On `edge`: `GET {api_url}/repos/InstruktAI/instrukt/releases/tags/edge`,
    requiring non-draft tag `edge` and reading its `SHA256SUMS` asset (the
    single authoritative manifest of the current `edge` build per
    `project/instrukt/spec/domain/distribution`). A transient `404` on
    `SHA256SUMS` during an upstream `edge` refresh is treated as temporary
    unavailability and retried on the next due poll.
  - Minimum poll cadence is enforced by `MIN_POLL_CADENCE` in
    `crates/instrukt-runner/src/self_update/_poll.rs` and persisted as
    `next_poll_at` in `state/self-update.json` (reset immediately when `channel`
    or `api_url` changes). Server rate-limit and backoff headers (`Retry-After`,
    `x-ratelimit-reset` when `x-ratelimit-remaining == 0`, `X-Poll-Interval`)
    advance `next_poll_at` across short-lived `instrukt tick` invocations, and
    long-lived `instrukt run` additionally routes polls through the host's
    `instrukt-outside::Gate` (key `("github-releases", "self-update", channel)`)
    for once-per-episode outage reporting
    (`project/instrukt/design/architecture/outside-gate`).
- **Admission, monotonicity, and idempotency:**
  - Between published builds on `edge`, keep the SemVer core floor, distinct
    identity, bounded replay history and same-core manifest timestamp floor.
    Only a published install advances the published history and timestamp.
  - For any comparison involving a local build, order the full commits by
    ancestry on canonical `main`. Resolve a published build from the exact
    target entry in `SHA256SUMS`. Its short ID must resolve unambiguously
    in canonical history. The `edge` tag cannot identify what is published:
    targets can stand at different commits, and a refresh moves the tag before
    the manifest. An active stable build on a machine switched to `edge`
    is anchored by its release tag. Keep the SemVer core floor throughout.
  - A publication at the active local commit or a descendant takes priority,
    even if `main` has advanced again. An ancestor leaves the local binary
    in place. This comparison still works through the canonical repository's
    remote commit comparison when the checkout or toolchain has gone.
    An unresolved identity, incomplete history or incomparable revisions
    authorize no replacement that depends on that proof. Retry incomplete
    evidence at the next due pass. Asset time, version and SHA text order
    cannot establish descent.
  - After allowing for rejoining, a local candidate must strictly descend
    from both the active and current published builds. An unchanged release
    response does not imply an unchanged `main`. Reuse a conditional result
    only for a settled comparison that still applies. Never acknowledge a
    deferred publication as installed. A local failure leaves an eligible
    publication first in line on the next due pass.
  - On `stable`: after filtering to published releases that carry both
    `SHA256SUMS` and an uploaded archive for this host's target, by true SemVer
    ordering against the active binary's SemVer core, the runner selects the
    highest strictly newer compatible release within the active compatibility
    series (patch within `0.x.*` while `major == 0`; same major from `1.0`
    onward) and, independently, the highest strictly newer breaking release
    crossing that series (`major == 0` with higher `minor` or `major >= 1`;
    `major >= 1` with higher `major`). Releases lacking this host's target are
    ignored for both auto-update and breaking-release holds until that target
    joins. When both exist, the compatible release still applies while the
    breaking release is held. Older or equal releases (including after an
    `edge` → `stable` channel switch while active SemVer equals or exceeds the
    latest `stable` release) produce no reinstall and no downgrade
    (`sdlc/policy/backward-compatibility-hygiene`).
  - On `edge` local builds: the compiled numeric SemVer core is the greater of
    the checkout's workspace version and the highest canonical `v<version>`
    release tag reachable from the pinned commit, fetched alongside canonical
    `main` in the same private Git fetch, keeping local and published `edge`
    builds aligned with numbered releases without writing `Cargo.toml` on
    `main`.
- **Preparing a local candidate** (`project/instrukt/policy/deployment-authority`,
  `general/policy/shared-machine-resources`):
  - A local install requires `edge`, an adopted checkout of this repository
    and a working host Rust toolchain. Only the installed runner operating
    on the live home can prepare a live install.
    Registration and adoption establish eligibility. The runner obtains
    the commit from canonical remote `refs/heads/main` independently of the
    checkout's branch, index, working files, tracking refs and Git settings.
    Checkout maintenance stays separate.
  - Checkout eligibility distinguishes an absent or unrelated registration
    (published-only), a present matching checkout whose required hooks are
    absent, outdated, shadowed, misplaced, unparseable, damaged, or
    non-executable (hooks blocked), and an unreadable matching checkout. Scanning scans every
    admitted project: any eligible matching checkout wins; otherwise a known
    hook obstruction takes precedence over an unreadable secondary checkout.
    When a host has no Rust toolchain, a hook-blocked checkout still remains
    cleanly published-only. When Rust is present, the hook obstruction is
    recorded as a local `install` failure naming the affected hooks, their
    condition, and the repair remedy (including `instrukt hooks install`,
    marker repair, shell syntax repair, execute permission, or reviewing and
    committing version-controlled `core.hooksPath` hooks as applicable, without
    absolute paths or hook file contents), performing zero canonical Git
    calls, keeping published `edge` fallback eligible, preserving any existing
    failed-local-revision bookmark without adding a hook bookmark, and
    preserving any active `converge` or `assessment` failure in standing.
    Post-build revalidation also persists the local `install` obstruction when
    discarding a staged candidate whose checkout lost hook eligibility during
    the build.
  - With an isolated home and an explicit isolated install directory
    admitted by the deployment guard, the same pass can build and
    replace a development binary there. It compares against the installed
    target's reported identity when present. The running binary still
    reports its own compiled version. A development build or isolated home
    can neither request live build authority nor replace a live target.
  - The shared minute wake-up remains available throughout a local build
    (`project/instrukt/spec/feature/runner/task-timing`). After dispatch and
    runner lock release, a tick that may build hands the whole due update
    pass to one finite maintenance process. The tick waits only for bounded
    startup, never for Git acquisition, compilation or convergence
    in that process. The process survives the wake job's exit on launchd,
    systemd and cron. It has no schedule and runs no other wake work.
    `instrukt run` keeps its existing deferred pass. A running maintenance
    worker yields to a live `instrukt run` or service at entry and right
    before binary replacement, discarding any staged candidate so the live
    process remains sole owner of its replacement.
  - The executing pass takes `state/self-update.lock` without waiting,
    checks current admission and due time again, then owns both sources
    through assessment or service handoff. A busy pass skips only update
    work. Later wakes still dispatch and no revision is queued. A failed
    start leaves published updates eligible and surfaces the obstruction
    without running a local build inline. Launch success is no evidence
    of installation. The existing update standing reports the result.
  - The next pass samples the newest tip. New descendants do not invalidate
    work in progress. A candidate that leaves canonical history, loses
    eligibility or ceases to be newer before replacement is discarded.
  - Source, dependencies and build outputs use a private temporary
    directory outside the live home, install directory and developer
    checkout. Runner owns this scratch for one attempt. Loss costs a fresh
    build. Reserve room above the machine floor and monitor it throughout.
    Refuse or stop work on insufficient or unknown headroom. Reap children
    and remove scratch on exit. After interruption reclaim only abandoned
    runner staging under the self-update lock.
  - Resolve Git, Cargo, rustc and the linker on the trusted host path.
    Before fetching source for a new build, confirm the latest `ci.yml`
    push run on canonical `main` completed successfully for the exact tip.
    Missing, incomplete or non-green evidence defers local work to a later
    due pass without bookmarking a build failure. Keep published fallback
    eligible. A malformed CI response surfaces as a local install
    obstruction when no published update applies. If the fetched tip
    differs, defer it for its own CI check.
  - A missing Rust toolchain leaves the host on published updates. If
    another required tool is unavailable, report the unmet prerequisite
    as a local preflight refusal, keep the active binary and continue
    published admission. Recheck availability on subsequent due passes.
  - Build the installable binary from the clean pinned sources with locked
    dependencies. Run no local test suite or doctests. Keep live
    credentials, hooks, user build overrides and checkout outputs out of
    the build. Verify the resulting regular executable against the expected
    local identity before the shared atomic replacement and convergence.
  - A disk skip or failed build is an `install` obstruction
    with a bounded, redacted reason identifying the failed step. An
    unchanged publication alone cannot clear an outstanding local failure.
    A healthy replacement or a pass establishing that no update is owed
    ends the obstruction. Temporary outside unavailability follows the
    outside gate.
  - Runner records one failed local revision and obstruction kind with
    the existing per-home install result in `state/self-update.json`.
    This is external bookkeeping under `sdlc/policy/state-storage`. Losing
    it permits one cold attempt. Reading an older record drops a retired
    host-test bookmark and preserves build failures. An unchanged failed
    build waits for a different canonical tip. A preflight refusal is reconsidered
    through cheap local checks, with no source or dependency fetch while
    blocked. A disk stop during a build requires additional headroom
    beyond that attempt's starting budget before trying the same tip.
  - A due pass still checks for a changed tip and a published release
    across restarts. Neither an unchanged validator nor a failed local
    revision suppresses an eligible publication. A different tip supersedes
    the bookmark. Retire it when the tip is covered or local updates cease
    to apply. An intervening publication behind the failed tip does not
    make the same cold build due again.
- **Edge update call costs** (`sdlc/policy/outside-call-cost`,
  `project/instrukt/design/architecture/outside-gate`). Count per home.
  Charge unauthenticated reads even on a 304. Busy and not-due passes
  add zero calls. A worker replaces the tick as caller for its pass.
  For an unchanged channel and API URL, let *n* be
  `ceil(1 hour / MIN_POLL_CADENCE)`.
  - **Release poll.** Each due poll costs one metadata request and one
    manifest download on a full release answer. A settled 304 costs one
    request total. At most *n* regular polls run per hour. A selected
    publication adds one target archive. A long build rechecks at most
    once if due, using the same budget. Neither projects nor commits
    multiply these reads.
  - **Remote ancestry.** Zero on an unchanged settled response. Each
    publication needing remote proof costs one main ref read and at most two
    comparisons, the first of which also resolves the published commit from its
    short ID. Equality skips the corresponding comparison. Each asks for a page
    without the changed files, so an answer stays small however far apart the
    commits are. Cost grows with publications needing proof, independent
    of the distance between commits. Incomplete evidence can incur this
    cost again on a later due poll.
  - **Linux CI.** At most one metered workflow-runs read per due pass
    evaluating a new tip. No pagination or per-project requests.
  - **Canonical Git.** At most one tip query per eligible due pass, zero
    extra when shared. At idle this is at most *n* queries per hour. One
    admitted attempt adds one main fetch, at most one stable tag fetch,
    one final tip query and at most one delta fetch if main advanced.
    Charge each discovery and protocol request. Over Git HTTP v2 a tip
    query normally costs two requests and a fetch adds one request per
    negotiation round to those two. Transfer grows with history and
    missing objects. Superseded intermediate tips add no attempts.
  - **Host dependencies.** Zero while idle or skipping a failed tip.
    One cold acquisition per attempted revision uses a private Cargo
    home for dependency fetch and offline compilation. For the sparse registry budget one
    configuration read per index opened, one read per requested crate
    index entry and one download per missing package version. Count
    repeats and failed sends as well. Cost grows with the locked
    dependencies fetched for the host, independent of adopted projects.
    Compilation uses the acquired dependencies offline.
- **Native verified atomic binary installation:** Rather than downloading or
  executing an unverified remote shell script, the runner executes the
  verification contract of
  `project/instrukt/spec/feature/distribution/release-installer` directly in
  Rust: verifies host target support, enforces HTTPS-only asset URLs (permitting
  loopback `http` only when `github.api_url` targets loopback), downloads
  `SHA256SUMS` and the target `.tar.gz` archive under their bounded byte limits
  (`MAX_CHECKSUMS_BYTES` and `MAX_ARCHIVE_BYTES` in
  `crates/instrukt-runner/src/self_update/`) into a
  private `0700` staging directory `state/.self-update-staging-XXXXXX`,
  verifies the exact single `SHA256SUMS` line with `sha2::Sha256`, inspects
  archive members and types before extraction (rejecting links, traversal, and
  unexpected entries), unpacks and executes `<staged>/instrukt --version` to
  confirm runnability and exact identity match, stages a `0755` fsynced temp
  file in the target binary's directory, and atomically renames it over
  `<target_dir>/instrukt`. Any failure through this step removes staging, leaves
  the previously active binary untouched and running, records `last_outcome:
  "failed"` / `failure_stage: "install"` with redacted `last_error`, and raises
  a deduplicated non-session anomaly via `runner.notify`.
- **Service convergence and deterministic local health assessment:**
  Immediately after atomic binary replacement, the runner persists
  `pending_convergence` (`target_release`, `installed_at`, `stage: "converge"`)
  and `assessment: "pending"` in `state/self-update.json` so the newly installed
  binary performs backup-first home migrations and converges units/services
  (`project/instrukt/policy/deployment-authority`,
  `project/instrukt/spec/feature/runner/module-installation`):
  - **Outside an owned runner service (`instrukt tick` and non-service
    `instrukt run`):** the runner invokes `<target_binary> install` with the
    active `INSTRUKT_HOME` and, once convergence succeeds, immediately runs
    deterministic local post-install health assessment.
  - **Inside an owned `instrukt run --service`:** the runner never invokes an
    unconditional `stop(desired)` (`launchctl unload` / `systemctl --user
    disable --now`) against its own service unit mid-convergence. Instead, it
    invokes `<target_binary> install --self-update-from-service` (an internal
    `Opening::Boundary` mode of `instrukt install`), which executes the full
    backup-first home upgrade (`installation::upgrade` across global config and
    all module stores) and converges every demanded resource (`nats`, `backup`,
    `runtime_projects`, `wake-up`, `receiver`, `fleet_permissions`,
    `boot_prerequisite`) while reconciling `runner_service` without stopping or
    disabling the active unit:
    - When the runner service definition is unchanged and no other service
      manager holds it, `runner_service` marks the unit `Reused` without
      unloading or stopping it.
    - When the runner service definition changed on systemd and no other service
      manager holds it, `runner_service` writes the updated unit file and runs
      `systemctl --user daemon-reload` and `systemctl --user enable <unit>` (never
      `disable --now`) so the subsequent restart launches under the reloaded unit.
    - When the runner service plist definition changed on launchd, or another
      service manager holds the unit, `runner_service` performs no destructive
      unload and instead reports an unmet finding naming `instrukt install` so
      remaining convergence steps finish cleanly.
    - On successful convergence, the runner advances `pending_convergence.stage`
      to `"assess"` and signals `instrukt run --service`'s main loop for a
      graceful self-update exit (stopping in-process workers and releasing
      `state/runner.lock` while the unit stays loaded and enabled). The service
      manager (`KeepAlive=true` on launchd, `Restart=always` on systemd)
      automatically starts `<target_binary> run --service` onto the new binary.
    - On convergence failure (or unmet findings), the runner records
      `last_outcome: "failed"`, `failure_stage: "converge"`,
      `assessment: "unhealthy"`, and redacted `last_error`, clears
      `pending_convergence`, raises a deduplicated `runner.notify` anomaly,
      preserves any `backups/pre-migrate-*` and the `instrukt install` repair
      door without automatic binary or migration rollback, and still performs a
      graceful exit so the service manager launches `<target_binary> run
      --service` without entering a convergence loop.
    - When the restarted `<target_binary> run --service` starts up and observes
      `pending_convergence` matching `BUILD_VERSION`, it completes only the
      remaining stage without re-triggering an unconditional self-stop: when
      `stage == "assess"`, it runs only deterministic local post-install health
      assessment (never re-invoking `instrukt install`); when
      `stage == "converge"` (after an unexpected crash before convergence
      completed), it invokes `<target_binary> install --self-update-from-service`
      once, runs deterministic local post-install health assessment, and clears
      `pending_convergence` on either outcome.
  - **Deterministic local post-install health assessment:** executes
    `<target_binary> --version` identity match, read-only `<target_binary>
    install --check` returning zero unmet findings, and current-schema global
    config load — without requiring an agent runtime or enabled `events` —
    recording `last_outcome: "ok"`, `assessment: "healthy"`,
    `assessed_release`, `last_assessed_at`, `last_success_at`, clearing
    `pending_convergence`, and clearing any superseded `held_release`. A
    convergence or assessment failure records `last_outcome: "failed"`
    (`failure_stage: "converge"` or `"assessment"`), `assessment: "unhealthy"`,
    and redacted `last_error`, clears `pending_convergence`, preserves any
    `backups/pre-migrate-*` and the `instrukt install` repair door without
    automatic binary or migration rollback, and raises a deduplicated
    non-session anomaly via `runner.notify`.
- **A recorded failure stands only while it holds:** the failed stage in
  `state/self-update.json` is what the self-update standing reports, so it is
  ended by the upkeep that shows that stage proceeds again, never by an
  unrelated success. A `poll` failure ends at the next poll the channel
  answers (up to date or offering a release). An `install` failure ends at the
  next poll that finds the active release up to date, or a later install that
  is assessed healthy. A `converge` or `assessment` failure ends only at a
  healthy assessment: while one stands, each due pass first runs the
  deterministic local health assessment against the active release — so the
  operator's repair through `instrukt install` is seen at the next due pass —
  and a poll that settles up to date never ends it. Ending a failure records
  `last_outcome: "ok"` and clears `failure_stage` and `last_error`; a healthy
  re-assessment also records `assessment: "healthy"`, `assessed_release` and
  `last_assessed_at`. An unhealthy re-assessment changes nothing recorded and
  raises no further anomaly.
- **Breaking `stable` release hold and platform-event handoff:** A breaking
  `stable` release is never auto-installed. The runner records `held_release`
  (`version`, `tag`, `release_url`, `detected_at`) in `state/self-update.json`
  and appends `instrukt.installation.release_held` to the local event log
  (`DbEventLog` in `state/instrukt.db`, `EventScope::Local`, once per
  `(active_release, held_release)` pair) so a runner-enabled host publishes it
  to `INSTRUKT_LOCAL` and activates any matching local platform standing
  procedure. Whenever no local standing procedure activates to handle the hold
  — because `runner.runtime` is not configured, because this computer only
  receives (`global.receives_only(home)` holds), or because no active published
  `SubscriptionHome::Platform` procedure in `GlobalIndex` matches
  `instrukt.installation.release_held` (including an absent or unreadable
  publication index) — the runner raises a deduplicated non-session anomaly via
  `runner.notify` (once per `(active_release, held_release)` pair) naming the
  held release tag, `instrukt status`, and the manual upgrade door. The hold
  clears automatically once `BUILD_VERSION` reaches or exceeds
  `held_release.version`.
- **Checkout-free platform execution home:** Platform-home standing procedures
  (`SubscriptionHome::Platform`, `exact_home == "platform"`) execute in the
  machine-local directory `<INSTRUKT_HOME>/platform/` (`0700`, symlink-confined
  under `INSTRUKT_HOME`) with no project slug and no company context, requiring
  no registered local `instrukt` git checkout
  (`project/instrukt/spec/feature/runner/procedure-standing-agent`). When
  `runner.runtime` is configured and this computer activates standing
  procedures (excluding receive-only ingress computers where
  `global.receives_only(home)` holds, per
  `project/instrukt/spec/feature/runner/module-installation`), `instrukt
  install` checks `Feature::StandingAgents` and demands the platform execution
  root's runtime project (creating `<INSTRUKT_HOME>/platform/` when absent, or
  reporting it unmet under `install --check`); receive-only ingress computers
  demand neither `Feature::StandingAgents` nor a platform runtime project. When
  `runner.runtime` is configured (or this computer is a receive-only ingress)
  and no adopted project or company home contributes project-level events
  demand, `instrukt install` records global platform `events` demand so local
  NATS and the shared minute wake-up converge on checkout-free hosts.
- **Local update standing query (`runner → publication`):** Runner implements
  the core-declared `SelfUpdateStanding` trait, reading global `channel`,
  compiled `BUILD_VERSION`, and `state/self-update.json` lock-free without
  remote calls or file mutations, returning `UpdateStanding` (`channel`,
  `active_release`, `standing`, `assessment`, `held_release`, timestamps,
  `failure_stage`, redacted `last_error`) or structured
  `UpdateStandingError { path, reason }` when local bookkeeping is unreadable,
  symlinked, malformed, or from a newer schema. `instrukt events status` also
  surfaces active held-release or self-update failures with their repair doors.

`state/self-update.json`, `state/self-update.lock`,
`state/.self-update-staging-*`, and `platform/` are declared under
`sdlc/policy/state-storage` (and excluded from home backup snapshots, with
`state/self-update.lock` registered in live-home `instrukt backup restore`'s
fixed lock set):

| State | Nature and loss cost | Writer and write isolation | Lifecycle |
| --- | --- | --- | --- |
| `state/self-update.json` | External bookkeeping (GitHub Releases ETag, `(channel, api_url)` ETag scope, `next_poll_at`, bounded recent `applied_edge_identities`, `last_applied_asset_updated_at`, `held_release`, `held_event_emitted_for`, `notified_held_release`, `notified_failure_episode`, optional failed-local-revision bookmark) and authoritative local operational state for the latest self-update/convergence/assessment pass (`pending_convergence` with `target_release`, `installed_at`, `stage`). Loss resets ETag/cooldown (one unconditional poll), drops the failed-local-revision bookmark (permits one cold attempt), hides standing until next wake, and may repeat at most one deduplicated `instrukt.installation.release_held` emission or anomaly notification; no binary, work record, or config is lost. | Single writer (`runner` self-update) serialized by non-blocking `state/self-update.lock`; readers (`instrukt status`, `instrukt events status`) read lock-free via atomic rename; never acquires `state/writer.lock` or `state/runner.lock`. | Per-home (`INSTRUKT_HOME`), bounded single-record atomic `0600` JSON (retaining `MAX_APPLIED_EDGE_IDENTITIES` recent edge identities per `crates/instrukt-runner/src/self_update/_state.rs`) with symlink refusal; overwritten in place, never grows, excluded from home backups. |
| `state/self-update.lock` | Transient advisory lock file; re-created on next self-update pass. | Exclusive non-blocking lock held by runner self-update; also acquired non-blocking in live-home `instrukt backup restore`'s fixed lock set. | Per-home, excluded from home backups. |
| `state/.self-update-staging-*` | Transient private download and archive-verification staging; nothing lost. | Created and removed by runner self-update under `state/self-update.lock`. | Per-home `0700` temp directory, removed unconditionally on attempt exit, excluded from home backups. |
| `platform/` | Authoritative machine-local execution root for `SubscriptionHome::Platform` standing agents; re-created empty on next activation or `instrukt install`. | Created `0700` symlink-confined under `INSTRUKT_HOME` by `instrukt install` and `standing::checkout`. | Per-home, outside home backups, independent of any local `instrukt` git checkout. |


### Runner background state


Background worker failure files and the run loop's wake-loop state files live
outside the state database so no interactive command ever waits behind
background writers on `state/writer.lock` (`sdlc/policy/state-storage`).


Each failing worker outside `computer-fleet` (`history-extraction`,
`history-search`, `readiness`, deferred consumer source transitions and
keyed-start findings) keeps its current failure in
`state/runner-workers/<id>.json` (`{worker, failure, since}`, where `<id>` is
the deterministic digest of `worker`), written whole beside its previous version
and renamed over it with symlink refusal, preserving `since` across updates and
removed on recovery, shutdown or feature disable. `instrukt events status` reads
`state/runner-workers/` alongside `state/computer-fleet.json` without taking any
lock, skipping concurrent removals (`NotFound`) and surfacing any unreadable
`.json` file as a worker failure rather than health. When an admitted
generation changes the `nats` settings, a hosted runner replaces its event
readers: it waits up to one second for the previous readers to stop, records
"waiting for previous readers to stop" as the runner's consumer-transition
worker failure while they have not, and keeps other wake-up work running until a
later wake replaces them.

| Aspect | Declaration |
| --- | --- |
| Nature | Authoritative for `since` (when the active failure streak began) and current operational status of each worker. |
| Owner | The runner; each worker owns its own file (`state/runner-workers/<id>.json` or `state/computer-fleet.json`). |
| Loss cost | Nothing beyond resetting `since`: the next failing pass records the failure again; no work, intent or external effect is lost. |
| Medium | One atomic JSON state file per worker under `state/runner-workers/` (and `state/computer-fleet.json`), written via temp-file + fsync + rename. |
| Write isolation | One file per worker; fixed workers have one writer at a time (`state/runner.lock`), keyed-start findings serialize per key under `runtime-key-<hash>.lock` for in-guard starts, under `state/runner.lock` for standing delivery findings, and under the target input lock for delivery-project verification (with atomic write-and-rename preventing corruption on any concurrent access); readers take no lock; none acquires `state/writer.lock`. |
| Scope | One home (`~/.instrukt`). |
| Durability | Persisted across restarts while failing so `since` and status survive until recovery; removed on success, shutdown or disable. |
| Bound and retirement | Zero files while healthy; one ~250-byte file per currently failing worker or start key, removed when that worker or key recovers. |

The run loop keeps its last skipped wake in `state/runner-skipped-wake.json`
(`{at, cause}`) and its last configuration admission outcome in
`state/runner-admission.json` (`{at, outcome}`, where `outcome` is `replaced`
or `kept`). Each file is written whole beside its previous version and renamed
over it with symlink refusal; the next non-skipped wake removes
`state/runner-skipped-wake.json` with symlink refusal (treating absence as a
no-op). `instrukt events status` reads both files without taking any lock or
creating files, refusing symbolic links and surfacing unreadable or corrupt
files as errors rather than healthy state.

`state/runner-skipped-wake.json` is durable operational state
(`sdlc/policy/state-storage`):

| Aspect | Declaration |
| --- | --- |
| Nature | Authoritative operational state for the run loop's last skipped wake (timestamp and cause). |
| Owner | The runner (`instrukt run`'s main wake loop). |
| Loss cost | Losing it hides the last skipped wake in `instrukt events status` until the next skipped wake; the next non-skipped wake removes it anyway. No work, intent, or external effect is lost. |
| Medium | One bounded atomic JSON state file (`state/runner-skipped-wake.json`, `< 1 KiB`), written whole via temp-file + fsync + rename with symlink refusal. |
| Write isolation | Single writer (`instrukt run`'s main wake loop, serialized across processes by `state/runner.lock`); readers take no lock; `state/writer.lock` is never acquired. |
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
| Write isolation | Single writer (`instrukt run`'s main wake loop, serialized across processes by `state/runner.lock`); readers take no lock; `state/writer.lock` is never acquired. |
| Scope | One home (`~/.instrukt`). |
| Durability | Persisted across wakes and restarts until overwritten on the next startup or wake admission. |
| Bound and retirement | At most one ~100-byte file, overwritten in place on startup and every wake; never grows; excluded from home backups. |


### Change notices and the sweep

<!-- planned-change:github-messages-acted-on-at-once -->
The change-notice reader is one of the runner's retained consumers on every
computer whose event platform runs. It selects the external facts of
projects from the cluster stream on every computer, not only on the reacting
one, and interprets those a GitHub-verified source relayed through the shared
GitHub normalization. For each it notes the subject the document names, for
the project's sources on this computer
(`project/instrukt/spec/feature/runner/event-activation`). It reads nothing
from GitHub and starts nothing. A source takes the notices of its subjects at
its next round and reads each subject once. The reader runs on the shared
consumer runtime (`project/instrukt/spec/feature/runner/event-consumers`) and
acknowledges each notice once it has noted the subject. A read a round could
not finish stays owed in the runner process and is made at a later round,
after any wait the outside gate set. An owed read that a process ending
loses is caught by the next sweep. For a subject Git observation found, it is
caught by that subject's unrecorded head instead.
<!-- change:github-messages-acted-on-at-once -->
The change-notice reader is one of the runner's retained consumers on every
computer whose event platform runs. It selects the external facts of
projects from the cluster stream on every computer, not only on the reacting
one, and interprets those a GitHub-verified source relayed through the shared
GitHub normalization. For each it notes the subject the document names, for
the project's sources on this computer
(`project/instrukt/spec/feature/runner/event-activation`), and wakes the
long-lived runner service through the shared wake-up channel whenever an
actionable change or `ping` arrives. The runner service coalesces bursts over
a short fixed batch window with a minimum gap between early rounds and runs
an early wake without blocking on another invocation's dispatch lock. The
reader itself reads nothing from GitHub and starts nothing. A source takes
the notices of its subjects at its round and reads each subject once. The
reader runs on the shared consumer runtime
(`project/instrukt/spec/feature/runner/event-consumers`) and acknowledges each
notice once it has noted the subject. A read a round could not finish stays
owed in the runner process and is made at a later round, after any wait the
outside gate set. An owed read that a process ending loses is caught by the
next sweep. For a subject Git observation found, it is caught by that
subject's unrecorded head instead.

On a project declaring a GitHub webhook source with `ingress.url` configured,
the runner verifies at service start, at each sweep, and on `github.ping`
that an active repository webhook at GitHub targets this project's address
and events under `Operation::Webhooks`, keeping only the matched hook's
minimal metadata and conditional ETag under `webhook:` (`WEBHOOK_PREFIX`) in
`request_validators`. While confirmed connected, the project skips minute
awaited reads and, on the reacting computer alone, the runner service checks
GitHub's conditional delivery list every five minutes (or every round while
draining a backlog, backing off on failing probes) and triggers redelivery
for failed deliveries grouped by `guid`.
<!-- /planned-change:github-messages-acted-on-at-once -->

A subject the runner's own Git observation turns into a GitHub read is found
new when Git shows it at a head other than the one its read heads record
names. Those subjects are the integrate candidate, remote canonical main's
head, each selected dependency-update branch, and each company
knowledge-proposal branch. The record is written once the subject's read — or,
for a company knowledge proposal, its opening or an unmet readiness check —
has finished. A bounded tick therefore reads nothing again that an earlier
tick already read.

<!-- planned-change:github-messages-acted-on-at-once -->
What the runner service asks about at every round while a next step waits for
it, and when that ends, is declared in
`project/instrukt/spec/feature/runner/event-activation` (Awaited reads). Its
plan is made from records that exist: the cached answers say whether a
subject still waits, and its read-heads row says since when. What GitHub's
answers say of waiting and of the allowance holds those reads back through
the outside gate, per repository owner.
<!-- change:github-messages-acted-on-at-once -->
For an unconnected project, what the runner service asks about at every round
while a next step waits for it, and when that ends, is declared in
`project/instrukt/spec/feature/runner/event-activation` (Awaited reads); a
connected project skips those awaited reads between sweeps. Its plan is made
from records that exist: the cached answers say whether a subject still
waits, and its read-heads row says since when. What GitHub's answers say of
waiting and of the allowance holds those reads back through the outside gate,
per repository owner.
<!-- /planned-change:github-messages-acted-on-at-once -->

| Aspect | Declaration |
| --- | --- |
| Notices | Transient: held in the runner process until the round that reads their subjects, and acknowledged to the stream once noted. A bounded tick reads the stream before its sources, so its notices are read in the same tick. A notice whose read the tick could not finish is caught by the next sweep. |
| Read heads | External bookkeeping: per project and Git-observed subject, the head the runner last finished reading GitHub for (or, for a knowledge proposal, opening or checking readiness as unmet) and the moment it first did, kept in `state/instrukt.db` and written in one short transaction after that read, off the network. Owner: the runner. Loss costs one conditional read per subject, and for a proposal one lookup or readiness check. Scope: one home. Bound: one row per subject Git observation currently finds; a row is removed when observation no longer finds its subject (candidate promoted or replaced, branch deleted, proposal merged or closed). |
| Last sweep | External bookkeeping: the moment of this computer's last completed sweep, kept beside the last wake-up in `state/instrukt.db`, so a sweep runs once the cadence has passed since it, whichever invocation runs it. Loss costs one sweep. Scope: one home. |
| Cadence | `runner.sweep`, global only (`project/instrukt/spec/feature/configuration/layered-configuration`). |


### Refused webhook deliveries

The reacting computer records each webhook delivery it refuses
(`project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework`,
Refusals and retries).

| Aspect | Declaration |
| --- | --- |
| Nature | Authoritative operational state: per address and reason, how many deliveries were refused and when the latest arrived. Nothing else holds it, since the delivery itself is removed. |
| Owner | The runner, on the reacting computer. |
| Medium | `state/instrukt.db`, one row per address and reason and one for the rest, added to in one short transaction per batch, off the network and before the batch is settled. |
| Loss | The developer no longer sees earlier refusals. An interruption before settlement can count a delivery twice. |
| Scope | One home. |
| Bound | A fixed number of addresses. Beyond it the oldest rows are folded into the rest, those of unknown homes and undeclared sources first. |


### Outside call count

The runner keeps what this home's processes spent on outside services: the
counts the outside gate hands over
(`project/instrukt/design/architecture/outside-gate`, Counting calls), and
which allowance a service said is nearing its end in which window. It shows
the count in `instrukt status` and notifies a nearing allowance as an anomaly
on its wake (`project/instrukt/spec/feature/runner/anomaly-notification`),
once per allowance and window, naming the service, the caller whose call
received the answer, and the callers that spent most of that allowance in its
window. Every process hands its counts over through the runner's published
count contract and never writes the record otherwise.

MCP tool operations and connector alerts spend no calls while idle.
Each tool operation pays for session setup, one request per catalog page
or one tool call, and any stream opens and session teardown. Count only
requests sent, including authentication and any replay after renewal.
Cost grows with requested operations and pages, independent
of the number of unused servers
(`project/instrukt/spec/feature/runner/mcp-access`).

Each alert delivery attempt pays for the connector requests to resolve
and reach its configured destination (`project/instrukt/spec/domain/company`).
Cost grows with delivered parts, resolution pages and attempts. Repeating
a recorded episode adds no delivery attempt. The caller counts include
requests sent on failed attempts (`sdlc/policy/outside-call-cost`).

| Aspect | Declaration |
| --- | --- |
| Nature | Authoritative: which caller spent what is held nowhere else; the service knows only its own totals per allowance. |
| Owner | The runner; every process writes through its count contract. |
| Loss cost | The evidence of who spent an allowance in the lost hours. The service's stated allowance still raises attention. |
| Medium | `state/instrukt.db`, one row per hour, service, scope, resource, caller and charged or not, added to in one short transaction per hand-over; the allowance marks beside it. |
| Scope | One home. |
| Bound and retirement | Hours older than seven days are pruned when counts are handed over; allowance marks of ended windows are pruned with them. |

### Event naming and producer declarations

Existing vocabulary is retained explicitly: `runner.upstream_changed` →
`runner.upstream_changed`,
`runner.ci_completed` → `runner.ci_completed`, `runner.main_failing` →
`runner.main_failing`, `runner.dependency_update_waiting` (replacing legacy
`runner.dependency_failing`; `sdlc/procedure/lifecycle/integrate` retains both
subscriptions during rollout),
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

Watched upstream refs are read with `git ls-remote` on each tick. The CI of
an integrate candidate, of canonical main's head and of a configured
dependency-update branch head is read with conditional requests when Git
observation finds that commit new, when a signed GitHub event names it, and
at the sweep. Events, the sweep and their cost follow
`project/instrukt/spec/feature/runner/event-activation`. A missed delivery is
caught by the next sweep. Signed native and GitHub requests also enter as
ordinary cluster events; the sweep remains source reconciliation, with its
own authoritative state.

| Event | Emitted when | Payload | Idempotency key | Consumer |
| --- | --- | --- | --- | --- |
| `runner.upstream_changed` | A watched upstream ref changes | Project, remote, ref, observed revision | Project, remote, ref, revision | `sdlc/procedure/upstream-watch` |
| `runner.branch_submitted` | A watched remote integration branch (`events.watch` with `purpose: integration`) appears or moves to a head not yet contained in remote canonical main | Project, remote, ref, observed revision | Project, remote, ref, revision | Workflow's subscribed integrator, which verifies exact-parent provenance and composes the head alone through the integration gate; the event authorizes nothing by itself |
| `runner.ci_completed` | The integrate candidate's CI result completes, or the project has no CI | Project, candidate SHA, CI result (`success`, `failure` or `no_ci`) | Project, candidate SHA, CI result, scoped by the latest `runner.candidate_held` occurrence ID for `(project, candidate)` when one exists (emitting once per hold release while suppressing repeat ticks) | Workflow's subscribed integrator |
| `runner.dependency_update_waiting` | A configured dependency-update branch head is `failing` (red CI with no running check runs, including failed commit statuses), `held` (open non-draft PR carries `needs-agent` with green CI, or nothing reported at sweep), or `stalled` (at sweep only, open non-draft PR neither failing nor held for at least 7 days) | Project, branch, head SHA, optional pull request number, reason (`failing`, `held`, or `stalled`), and sorted failed check runs/statuses (`kind`, `id`, `name`, `conclusion`) | `failing`: project, branch, head, reason and sorted failures including run/status IDs; `held`: project, branch, head and reason; `stalled`: project, branch, pull request number and reason | Workflow's subscribed integrator, settling open dependency updates under its procedure |
| `runner.main_failing` | The CI of remote canonical main's head commit completes red; a red result on a commit that is no longer the head is not observed, as the head's own CI covers the combined state | Project, failing head commit | Project, head commit: a commit's red result is reported once, and a new head is observed afresh | Workflow's subscribed integrator, woken to restore the canonical branch (revert first, repair as separate work); the event authorizes nothing by itself |

`runner.review_needed` is a state: a newer request for the same subject takes
the place of an older one that delivery has not selected for handover. Its subject is
the pull request, or the integration branch for a candidate; the commit stays
in data.

| Event | Emitted when | Payload | Idempotency key | Consumer |
| --- | --- | --- | --- | --- |
| `runner.review_needed` | On a project that opted in to automatic review, a commit is owed a review and has no live request: it is the current head of an eligible pull request with no recognised verdict, or workflow finds that the active integration candidate owes one | Project, the exact commit, the pinned base commit its review starts from, and the request's number for that commit; for a pull request also its number, head branch and base branch | Project, commit, request number | The procedure subscribed to it under its own published declaration; the runner guarantees the subject, the data and the placement (`project/instrukt/spec/feature/runner/pull-request-review`) |

`runner.review_decision_needed` is an occurrence on the runner's NATS event
spine:

| Event | Emitted when | Payload | Idempotency key | Consumer |
| --- | --- | --- | --- | --- |
| `runner.review_decision_needed` | A held integration candidate has an uncovered commit whose authoring session is held by the runtime | Project, candidate commit, uncovered commit, authoring session | Project, commit, session | Retained NATS `review-delivery` consumer (delivering once to the authoring session) |

`runner.review_input_received` and `runner.review_successor_needed` are
occurrences on the runner's NATS event spine with subject
`pull_request:<project>/<number>` carrying coordinates only (never raw forge
comment text; `project/instrukt/spec/feature/work/review-conversation`,
`project/instrukt/spec/feature/runner/pull-request-review`):

| Event | Emitted when | Payload | Idempotency key | Consumer |
| --- | --- | --- | --- | --- |
| `runner.review_input_received` | Admitted pull-request co-review input reaches a pull request whose target reviewer session is `Held` by `SessionPresence` | Project, pull request, head, base, optional todo slug, `comment_key`, `surface_kind`, `thread_key`, optional `diff_path`/`diff_line`, `target_session` | Project, pull request, `comment_key` | Retained NATS `review-delivery` consumer alone (delivering once to `target_session` via `runtime_inputs`, never subscribed by procedures) |
| `runner.review_successor_needed` | Admitted pull-request co-review input reaches a reviewed pull request whose recording reviewer session is confirmed `NotHeld` (absent, archived or misplaced) by `SessionPresence` | Project, pull request, head, base, optional todo slug, `comment_key`, `surface_kind`, `thread_key`, optional `diff_path`/`diff_line`, `original_session` | Project, pull request, `comment_key` | `sdlc/procedure/lifecycle/work/review-commits` (`commit-reviewer`, keyed by `pull_request:<project>/<number>` under `session-continuity`) |

`runner.candidate_held` is an occurrence with the integration branch,
`repository_ref:<project>/origin/integrate`, as its subject.

| Event | Emitted when | Payload | Idempotency key | Consumer |
| --- | --- | --- | --- | --- |
| `runner.candidate_held` | Workflow finds the active integration candidate held (`project/instrukt/spec/feature/workflow/integration-gate`) — either for commits held by a revised change request or unsatisfied pull-request owner gate (on every project, regardless of `review.automatic`), or for uncovered commits once every named session is answered (on a project opted in to `review.automatic`) | Project, candidate commit, uncovered commits with author-decision standing, and gate-held commits with their hold cause (`revised_changes_requested` or `owner_gate`) | Project, candidate commit, and hold fingerprint (so a post-green or post-derivation gate hold wakes the integrator even after an earlier report) | Workflow's subscribed integrator, told which candidate is held and why; the event authorizes nothing by itself (`project/instrukt/spec/feature/runner/pull-request-review`) |

`runner.proposal_approved` is a state: a newer head of the same pull request
takes the place of an older one that delivery has not selected for handover.
Its subject is the pull request, `pull_request:<project>/<number>`; the head
commit stays in data.

| Event | Emitted when | Payload | Idempotency key | Consumer |
| --- | --- | --- | --- | --- |
| `runner.proposal_approved` | In a company home admitted for automatic review, an open eligible pull request's current head is admitted by the company context for its author kind (`project/instrukt/spec/domain/company`), holds an approving verdict work answers is current and covers the canonical branch, and is not contained in the remote-tracking canonical branch | Project, the pull request's number, head branch and base branch, the exact head commit and the pinned base its verdict was admitted against | Project, head commit | Workflow's subscribed integrator, which composes that exact head into a candidate; the event authorizes nothing by itself |

`runner.worktree_submitted` is a state: a newer submission for the same branch
takes the place of an older one that delivery has not selected for handover.
Its subject is the local branch ref,
`repository_ref:<project>/refs/heads/<branch>`; the head commit, worktree
path, optional submitting session, and submission identity stay in data.

| Event | Emitted when | Payload | Idempotency key | Consumer |
| --- | --- | --- | --- | --- |
| `runner.worktree_submitted` | `instrukt repo submit` admits a clean non-todo, non-company-home linked worktree on a non-canonical branch of an ordinary registered project and persists its submission record | Project, branch, exact `head` commit, canonicalized `worktree` path, nullable `session`, and `submission_id` (with `session` as related reference when present) | Project, `submission_id`: a deliberate re-submission of the same `head` wakes the integrator afresh, while undelivered duplicates on the same branch coalesce via state supersession and transport retries retain the same ID | Workflow's subscribed integrator, which assesses review coverage and composes the head into a candidate; the event authorizes nothing by itself |

Fleet attention's conditions are occurrences in their project origin (with a
todo subject, the project's canonical main ref for
`runner.attention.main_advanced`, or the session for
`runner.attention.adhoc_turn_ended`); which facts count, and from what point, is
`project/instrukt/spec/feature/runner/fleet-attention`'s.

| Event | Emitted when | Payload | Idempotency key | Consumer |
| --- | --- | --- | --- | --- |
| `runner.attention.execution_stalled` | The runner records that the session holding a todo's execution claim stopped, failed or is gone and its recovery did not move the work, or a start for the todo found no model in the order available | Project, todo, session when one existed, the workflow state observed, and whether the session stopped, failed, was gone or never started | Project, todo, session or the start's model order, workflow state | The procedure subscribed to fleet attention in the project |
| `runner.attention.input_waiting` | The runner observes the session holding a todo's execution claim begin a wait for input while the todo is neither held nor waiting on a person, as work decides both | Project, todo, session, workflow state | Project, todo, session and that session's wait number on the todo | The procedure subscribed to fleet attention in the project |
| `runner.attention.hold_placed` | A change made on this computer places a dispatch hold on a todo, from any source | Project, todo, the hold's source, reason and time | Project, todo, the hold's placement time and source | The procedure subscribed to fleet attention in the project |
| `runner.attention.hold_released` | A change made on this computer removes a todo's dispatch hold, by release, replacement, group joining or label | Project, todo, the released hold's source and placement time | Project, todo, the released hold's placement time and source | The procedure subscribed to fleet attention in the project |
| `runner.attention.attempts_failing` | A role's attempt on a todo fails where an earlier attempt of that role on that todo already failed | Project, todo, the todo's identity, role, attempt, failure reason | Project, todo, the todo's identity, role, attempt | The procedure subscribed to fleet attention in the project |
| `runner.attention.fleet_quiet` | While the project's attention episode is open, its last active todo that is unheld and not a structural holder leaves active work or is held | Project, the todo whose change closed the episode | Project, the event that opened the episode | The procedure subscribed to fleet attention in the project |
| `runner.attention.main_advanced` | The runner fast-forwards the project's canonical main branch to a newer remote commit while the project has at least one active manual dispatch hold | Project, previous local main commit, and new canonical main commit | Project, new canonical main commit | The procedure subscribed to fleet attention in the project |
| `runner.attention.raised` | An agent raises a condition about active todos of the project it works in | Project, the todos named, the obligation at stake; the raising session as the caller reference | One identity per raise | The procedure subscribed to fleet attention in the project |
| `runner.attention.adhoc_turn_ended` | An eligible ad hoc session turn ran and ended (normal completion, failure, or interruption; excluding pre-start cancellations) in an ordinary registered project, locally or forwarded over the vouched peer exchange from a linked computer of the developer's fleet to the project's home computer | Project, originating computer machine ID, optional originating runtime environment ID and computer label, runtime-scoped session reference, and ended turn ID (`computer` as related reference) | Project, originating computer, session, turn | The procedure subscribed to fleet attention in the project on its home computer |

Operator attention travels through the retained `operator-alert` consumer on
the local stream by default, and on the cluster stream (`INSTRUKT_EVENTS`) when
emitted on a build computer without its own `runner.notify` route so the home
computer delivers it. Delivery, computer attribution, and episode identity
follow `project/instrukt/spec/feature/runner/anomaly-notification`.

| Event | Producer and subject | Origin and facts |
| --- | --- | --- |
| `runner.operator_attention_needed` | A bound standing procedure signals a wait or the runner observes one. The subject is the session. | The standing home supplies the origin. The fact carries the session, role, home, episode, summary and available procedure, run, link and optional emitting runtime computer name. |
| `instrukt.operator.attention_requested` | An explicit alert outside a bound standing procedure concerns the calling session, or the emitting computer when there is no session. | The recorded home supplies the origin when available. Otherwise the origin is none. The fact carries the episode and summary, with session, role, home, run, link and optional emitting runtime computer name only as available. |
| `runner.operator_anomaly_reported` | A build computer without its own `runner.notify` route reports an unattended runner anomaly for home-computer delivery. The subject is the emitting computer. | The origin is none. The fact carries the bounded anomaly reference, optional validated deep link and optional emitting runtime computer name without free-text summaries. Excluded from procedure activation (`project/instrukt/spec/feature/runner/procedure-subscription-routing`). |

The two declarations share the standing alert's occurrence key for a session.
A change of binding during an episode cannot turn a repeat into a new alert.
A computer subject uses a distinct key space. Both declarations participate
in same-run suppression when a session and run are known
(`project/instrukt/spec/feature/runner/event-envelope`).

The hold, repeated-failure and episode-end types are appended through the
fleet-attention contract in the transaction of work's record change. A stopped
execution's type is appended in the transaction that records the unrecovered
stop, a wait's in the transaction that records the wait, and an exhausted
start's in a transaction of its own; `runner.attention.main_advanced` once
canonical main fast-forwards while an active manual hold exists;
`runner.attention.raised` when the raise
is admitted; `runner.attention.adhoc_turn_ended` on the project's home computer
once the runtime's thread-change watch or catch-up confirms an eligible ad hoc
turn ended (opening an attention episode only while runnable todo work remains).

The project upkeep families of Maintenance attention are platform lifecycle
families (`project/instrukt/spec/feature/runner/event-envelope`): each declares
`stalled` (failing) and `recovered` (ok), both `delivery_kind: state`, version
`1`, with project origin `project:<slug>`, subject `project:<slug>`,
`home_owner: unresolved`, local publication scope, and no related reference.
Every `stalled` fact carries `project` and the opaque `stuck_state`; every
`recovered` fact carries `project` and the `stuck_state` it ends. Failure text
is redacted and file contents never travel (`sdlc/policy/security-awareness`).

| Event | Emitted when | Payload beside `project` and `stuck_state` | Occurrence identity | Consumer |
| --- | --- | --- | --- | --- |
| `instrukt.upkeep.checkout.stalled` | The checkout area is stuck with a stuck-state identity other than the last published | `refusal` (`local_changes`, `wrong_branch`, `diverged`, `fast_forward_failed` or `remote_unobservable`), `branch` (the canonical branch), nullable `checked_out`, nullable `local_head`, nullable `remote_main`, `changed_paths` (array), nullable boolean `remote_holds_changes`, nullable boolean `clean`, `unique_commits` (array), nullable `failure` | Type, subject, stuck-state identity and the occurrence identity of the family's previous fact for the subject | The project's subscribed integrator |
| `instrukt.upkeep.publication.stalled` | The publication area is stuck with a stuck-state identity other than the last published | `revision` (the canonical branch head), nullable `published`, `outcome` (`failed`, `timed_out`, `not_started`, `succeeded` or `none`), nullable integer `exit_code`, nullable `failure` | As for checkout | The project's subscribed integrator |
| `instrukt.upkeep.graph_handoff.stalled` | The graph-handoff area is stuck with a stuck-state identity other than the last published | `revision`, `failure` | As for checkout | The project's subscribed integrator |
| `instrukt.upkeep.reclamation.stalled` | The reclamation area is stuck with a stuck-state identity other than the last published | `owed` (array of objects naming the worktree or branch and the cause) | As for checkout | The project's subscribed integrator |
| `instrukt.upkeep.proposals.stalled` | The proposals area of a company home is stuck with a stuck-state identity other than the last published | `blocked` (array of objects naming the proposal branch or pull request, the cause — `readiness_unmet`, `opening_refused` or `handoff_failed` — and the redacted finding) | As for checkout | The company home's subscribed integrator |
| `instrukt.upkeep.review_readiness.stalled` | The review-readiness area is stuck and was not last published stuck | `finding` | As for checkout | The project's subscribed integrator |
| `instrukt.upkeep.<area>.recovered` | An area last published `stalled` is observed not stuck | — | Type, subject and the occurrence identity of the `stalled` fact it ends | The project's subscribed integrator |


### Event-platform facts emitted

For `instrukt.system.event.dead_lettered`, subject is the failing stream entry,
origin is none, and data declares string fields `attempt_count`, `consumer`,
`consumer_id`, `dlq_destination`, `failing_stage`, `original_entry_id` and
`original_stream`. It reports a parked act, not a failing lifecycle state.

For `instrukt.system.event.lost`, subject is the stream range a reader could no
longer read, origin is none, and data declares string fields `consumer`,
`stream`, `first_lost` and `last_lost`: the stream sequences discarded before
the reader reached them. It reports a recorded loss, not a handled event.
No signal/correlation or runtime-lifecycle producer is added by this declaration.

For `instrukt.installation.release_held`, `delivery_kind` is `state`, `version`
is `1`, subject is `install:<computer>/instrukt` (`ReferenceKind::Install`),
origin is `none` (`EventHome::None`, matching `SubscriptionHome::Platform` on
the emitting computer only via `EventScope::Local` / `INSTRUKT_LOCAL`), related
references carry `release:InstruktAI/instrukt/<held_tag>`
(`ReferenceKind::Release`), and `data` declares string fields `channel`,
`active_release`, `held_release`, `held_tag`, `repository`, and nullable string
field `release_url`. Its deterministic occurrence identity derives from
`("instrukt.installation.release_held", computer, active_release, held_release)`
so repeated polls for the same held release emit once while a newer breaking
release supersedes an undelivered older hold on the same installation subject.
It activates the local standing `installation-inspector` procedure where
published and `events` is enabled; the event authorizes nothing by itself.

The local installation family `instrukt.upkeep.disk_headroom` uses the
installation subject and origin below, state delivery and the predecessor
chain of Maintenance attention. Its `stalled` fact carries `stuck_state`,
`floor_bytes`, `available_bytes` and `volume` for the least available
confirmed low device, plus `directories` and `partial`. Byte counts are
nonnegative integers. The volume names the device and a monitored root
on it, even when sizing fails. Each entry in the bounded `directories`
ranking pairs a `label` for an owned directory or project root on that
device with its estimated `size_bytes`. The `partial` flag covers incomplete
or unavailable results. The `recovered` fact carries the `stuck_state` it ends.

The home and its owned directories have fixed labels; project references
identify each registered directory on its device independently of registry
order. Neither the fact nor its deliveries carry project names, paths, file
contents, secrets or raw errors (`system/policy/information-boundaries`,
`sdlc/policy/security-awareness`); local `instrukt events status` resolves
those references on the emitting computer
(`project/instrukt/spec/feature/runner/module-installation`).

The retained `operator-alert` consumer delivers the open stall — locally on the
emitting computer, or on the home computer when emitted on a build computer
without its own `runner.notify` route
(`project/instrukt/spec/feature/runner/anomaly-notification`); recovery is
silent. Both types are excluded from procedure activation
(`project/instrukt/spec/feature/runner/procedure-subscription-routing`).

The installation upkeep families of Maintenance attention,
`instrukt.upkeep.backup.*`, `instrukt.upkeep.self_update.*`, and
`instrukt.upkeep.host_pressure.*`, are platform
lifecycle families declaring `stalled` and `recovered`, both
`delivery_kind: state`, version `1`, origin `none`, subject
`install:<computer>/instrukt` (`ReferenceKind::Install`) and local publication
scope, so they match platform-home subscriptions on the emitting computer
only. Their occurrence identities derive as the project families' do. A
`stalled` fact carries `stuck_state` and, for backup, `standing` (`failed`,
`stale` or `bookkeeping_unreadable`), boolean `stale`, nullable `last_success`
and nullable redacted `failure`; for self-update, `stage` (`poll`, `install`,
`converge` or `assessment`), `active_release` and redacted `failure`; for
host pressure, non-empty `strains` (`processor`, `memory`) and RFC 3339
timestamp `since` when continuous `severe` pressure began (with a constant
per-ceiling `stuck_state` so shifts between processor and memory stay one
episode). A `recovered` fact carries the `stuck_state` it ends.
They
activate the local standing `installation-inspector` where published; operator
notification of backup and self-update conditions stays as
`project/instrukt/spec/feature/runner/anomaly-notification` states, while host
pressure routes to the inspector alone (which alerts the operator only when it
cannot resolve the overload).


For `instrukt.agents.reconfigured`, what a role starts on in a home changed
(`project/instrukt/spec/feature/configuration/agent-selection`).
`delivery_kind` is `state` and `version` is `1`. The subject is the
configuration entry, `configuration:agents/<role>`, or
`configuration:company/<name>/agents/<role>` for a company home, which is then
the origin; otherwise the origin is none. `data` declares the string field
`role`, with `default` for every role without a list of its own. The event
carries neither the choices nor what changed in them: a consumer reads what
applies now. It is published to the emitting computer alone and appended in
the transaction that records the new choices, with an occurrence identity
derived from the type, the computer, the subject and that moment, so a return
to earlier choices is a new occurrence. The retained `agents-reconfigured`
consumer moves the role's sessions
(`project/instrukt/spec/feature/runner/session-continuity`). A further event
about roles takes its own type under `instrukt.agents`, which a consumer can
select as a whole.



For `instrukt.agents.exhausted` and `instrukt.agents.restored`, an account
sessions run on is out of quota, or has quota again
(`project/instrukt/spec/feature/configuration/agent-selection`). Both have
`delivery_kind: state`, version `1`, origin none and one subject: `account:<profile>`,
or `account:<profile>/<model>` for one model of it. `data` declares the string
`profile` and the nullable string `model`. The exhausted event adds
`resets_at`, when the first of it is expected to have quota again, and the
string `cause`. They are published to the emitting computer alone and appended
in the transaction that changes the mark, or records the wake-up at which one
has lapsed. That transaction compares the marks with the last event of each
subject, so the event log is the only record of what was announced. The
occurrence identity derives from the type, the computer, the subject and that
moment. An exhausted event for one run names the run's session as related, and
its identity derives from the account, the session and the run, so the same
run is announced once. The retained `agents-reconfigured` consumer takes both
(`project/instrukt/spec/feature/runner/session-continuity`).


### Domain events consumed


| Event | Producer | Payload | Idempotency key | Reaction |
| --- | --- | --- | --- | --- |
| `workflow.finalized` | work’s finalize-ready stamp, expressing workflow’s handoff | Project, todo, finalized revision | Project, todo, finalized revision | Wake the subscribed standing integrator for finalize-ready work |
| A project's external fact from a GitHub-verified source (`<domain>.<event>`, inbound-source subject) | The reacting computer, from a GitHub delivery it verified | The delivered GitHub document | The publication claim | The change-notice reader notes the subject the document names for the project's sources on this computer (Change notices and the sweep) |


The local event log preserves source facts and retryable publication with stable
occurrence IDs. Each consumer's durable reader on the stream owns its progress;
a reaction's accepted outcome comes before its acknowledgement. Replay and
duplicate protection are bounded, and
handlers reconcile their subject against current state. Runtime session observations supply the five
semantic states; they do not expand the first-build event vocabulary or replace
record-backed completion.

## Event subjects and origins

The source events above concern a watched ref, a main revision or an
integrate candidate in their project origin. The event declarations define
their typed subjects (`project/instrukt/spec/feature/runner/event-envelope`).
`instrukt.system.event.dead_lettered` concerns the failing stream entry and
`instrukt.system.event.lost` the lost stream range; neither has an origin, as
declared in Canonical fields.

The `runner.attention.*` events concern a todo in its project origin, apart
from the canonical ref for a main advance. A condition between todos names
the others as related references. A raise includes its caller session only
when present (`project/instrukt/spec/feature/runner/fleet-attention`).

`instrukt.installation.release_held` concerns this computer's installation
(`install:<computer>/instrukt`) with `origin: none` (`EventScope::Local`,
matching platform-home standing procedures on this computer alone) and names
the held release (`release:InstruktAI/instrukt/<held_tag>`) as a related
reference.

The project `instrukt.upkeep.*` families concern the project's upkeep in that
area, `project:<slug>`, in the project's origin; the installation families
concern this computer's installation, `install:<computer>/instrukt`, with
`origin: none`. Both are local to the emitting computer.

## Use cases

- **Product feedback** — `project/instrukt/spec/feature/runner/product-feedback` — submit an observation, accept it at ingress and hand screened observations to a curation thread.

- **History** — [project/instrukt/spec/feature/runner/history](../feature/runner/history.md) — local extraction via runtime's non-live `ColdTextSource` and merged search across computers.
- **Work dispatch** — `project/instrukt/spec/feature/runner/work-dispatch`
  — choose automatic or deliberate pickup of eligible work.
- **Host-resource admission** — [project/instrukt/spec/feature/runner/host-resource-admission](../feature/runner/host-resource-admission.md)
  — protect disk headroom while unattended work waits for capacity.
- **Session continuity** — `project/instrukt/spec/feature/runner/session-continuity`
  — keyed start orchestration, session reuse, five-state observation, refusing
  a feature the chosen runtime cannot carry, and native delegation with
  record-backed attempts over the runtime context's adapter boundary
  (`project/instrukt/spec/domain/runtime`). Archive search and agent-owned
  session ending are retired goals.
- **Event activation** — `project/instrukt/spec/feature/runner/event-activation`
  — learn about upstream changes before deciding to reconcile a fork.
- **Task timing** — `project/instrukt/spec/feature/runner/task-timing`
  — arrange future work and recover missed recurring occurrences.
- **Anomaly notification** — `project/instrukt/spec/feature/runner/anomaly-notification`
  — notice unattended failures while keeping questions in their threads.
- **MCP access** — [project/instrukt/spec/feature/runner/mcp-access](../feature/runner/mcp-access.md)
  — load a server's tools on demand under the right login. The operator
  receives a sign-in link on the command surface. A company speaker
  receives it privately and can get the result in the same turn.

- **Pull-request review** — [project/instrukt/spec/feature/runner/pull-request-review](../feature/runner/pull-request-review.md)
  — have trusted authors' pull-request heads reviewed independently without anyone asking.




- **Event facts and producer declarations** — `project/instrukt/spec/feature/runner/event-envelope`.
- **Discover declared event shapes** — `project/instrukt/spec/feature/runner/event-discovery`.
- **Scoped transport and publication recovery** — `project/instrukt/spec/feature/runner/event-transport`.
- **Independent retained reactions** — `project/instrukt/spec/feature/runner/event-consumers`.
- **Signed project and company sources** — `project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework`.
- **Single cluster intake** — `project/instrukt/spec/feature/runner/single-ingress-webhook-termination`.

- **Outbound tunnel ingress** — [project/instrukt/spec/feature/runner/outbound-tunnel-ingress](../feature/runner/outbound-tunnel-ingress.md) — per-company outbound-only Cloudflare Tunnel provisioning, fail-closed loopback routing, revocation, and guest tunnel health visibility without inbound ports.
- **GitHub provider translation** — `project/instrukt/spec/feature/runner/github-webhook-normalization`.
- **Enablement-driven infrastructure** — `project/instrukt/spec/feature/runner/module-installation`.
- **Continuing procedure responsibility** — `project/instrukt/spec/feature/runner/procedure-standing-agent`.
- **Eligible durable event handoff** — `project/instrukt/spec/feature/runner/procedure-event-delivery`.
- **Published subscriptions and durable activation acceptance** — `project/instrukt/spec/feature/runner/procedure-subscription-routing`.

- **Fleet attention** — `project/instrukt/spec/feature/runner/fleet-attention`
  — have stuck, converging or conflicting work across a project's todos attended to without watching its sessions.

- **Maintenance attention** — [project/instrukt/spec/feature/runner/maintenance-attention](../feature/runner/maintenance-attention.md)
  — have stuck upkeep of a computer's repositories and installation attended to once per stuck state without reading logs.

- **Worktree reclamation** — [project/instrukt/spec/feature/runner/worktree-reclamation](../feature/runner/worktree-reclamation.md)
  — get the disk idle and delivered todo worktrees hold back without anyone running a deletion command, and reclaim one's own worktree during work.

- **Worktree submission** — [project/instrukt/spec/feature/runner/worktree-submission](../feature/runner/worktree-submission.md)
  — record an ad-hoc linked worktree for integration and mechanical post-merge reclamation and wake the standing integrator with `runner.worktree_submitted`.

- **Thread retention** — [project/instrukt/spec/feature/runner/thread-retention](../feature/runner/thread-retention.md)
  — have long-quiet finished threads leave the thread list without anyone archiving them.

- **Home backup** — [project/instrukt/spec/feature/runner/home-backup](../feature/runner/home-backup.md)
  — encrypted nightly offsite backup and guarded restore of an instrukt home to provider-neutral S3-compatible object storage.
- **Computer fleet compatibility** — [project/instrukt/spec/feature/runner/computer-fleet-compatibility](../feature/runner/computer-fleet-compatibility.md)
  — cross-version cluster interoperability across skewed channels: peer compatibility advertisement, tolerant additive wire evolution, live capability-gated retirement, and fail-closed breaking protocol boundaries.

- **Self-update** — [project/instrukt/spec/feature/runner/self-update](../feature/runner/self-update.md)
  — direct channel-gated release polling, verified atomic binary replacement, service convergence and local post-install health assessment, breaking-release hold with local platform-event handoff, and local update standing query.

## Governing designs and decisions

- `project/instrukt/design/architecture/overview` — module boundaries
  and the CLI's execution shape.

- `project/instrukt/adr/0008-signed-return-on-jsonwebtoken-and-direct-dynamic-registration`
  — why the MCP sign-in's signed return is verified on `jsonwebtoken` with a
  runner-owned OpenID Connect claim layer and its dynamic registration is a
  direct RFC 7591 request, rather than adopting `openidconnect`.

- `project/instrukt/adr/0014-verify-webhooks-where-their-home-is`
  — why the reacting computer verifies a webhook delivery that the ingress
  stored unread, rather than the ingress verifying it or the sender waiting for
  the verdict.

## Context map position

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| runtime → runner | Customer / Supplier | Universal live adapter spine (its start taking a keyed start's in-memory turn files beside the captured request), structured active/recent turn observations with zero live runtime-database reads, declared optional progressive capabilities, and each runtime's declared turn-file limits (`project/instrukt/spec/domain/runtime`, `project/instrukt/spec/feature/runtime/adapter`) |
| configuration → runner | Customer / Supplier | Runtime mapping, module switches, runner settings, and company homes with their settings and secrets |
| workflow → runner | Customer / Supplier; Published language | Computed state, transitions and finalize-ready event used for dispatch |
| work → runner | Customer / Supplier | Work reads and command-contract writes: claims and reflection flushes, last-fired stamps, automatic holds, expired-record purge and per-role session bindings |
| runner → work | Customer / Supplier | Event-log append used when the finalize-ready stamp records `workflow.finalized` |
| docs → runner | Customer / Supplier | Procedures and their event subscriptions |
| publication → runner | Customer / Supplier | Project checkout paths recorded in publication state |
| work → runner | Customer / Supplier | The state database's file, writer lock and migrations, holding the runner's tables |
| company → runner | Customer / Supplier | Thin connector hosting, keyed conversation message handler for runner's shared consumer runtime in `instrukt run`, upgrade-boundary watermark seeding, and the conversation assignment lookup, declared by runner and implemented by company (`project/instrukt/spec/domain/company`); a connector's direct message to one person, which MCP sign-in sends its links through |
| runner → company | Customer / Supplier | Local NATS JetStream conversation publication handle (`INSTRUKT_CONVERSATIONS`), shared keyed-concurrency consumer runtime (`company-conversations`), keyed start (which hands an opening turn's in-memory files to the runtime start on its first try and its replay, never persisting them) and present-idle rollover orchestration, identity envelopes and the state database handle |
| runner → workflow | Published language | `runner.ci_completed` wakes the integrator to assess candidates; `runner.main_failing` wakes it to restore a failing canonical branch; `runner.dependency_update_waiting` wakes it to settle open dependency updates |

Learning GitHub's changes as events and counting outside calls add these
crossings:

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| configuration → runner | Customer / Supplier | Admitted global-only `runner.sweep` (a duration of at least one minute, default `30m`), read through Configuration's typed read (`project/instrukt/spec/domain/configuration`) |
| runner → work | Customer / Supplier | Reflection's inbound pass opened for a sweep or with the issue and pull-request numbers GitHub change notices named since the last round, work mapping them to its todos (`project/instrukt/spec/feature/runner/event-activation`) |
| runner → work, company, screening | Customer / Supplier | The runner's published outside-call count contract, through which every process hands the counts of its call meter to the runner's record at the end of each pass and when a one-shot command ends (`project/instrukt/design/architecture/outside-gate`, Counting calls) |
| runner → publication | Customer / Supplier | Local-only, lock-free outside-call count standing query (per service and scope, the calls of the last hour and day charged and uncharged apart, every caller that spent a service's allowance, most spent first, and any allowance nearing its end, or unreadable-state `path` and `reason`), declared by core and wired by the CLI (`project/instrukt/spec/feature/publication/instrukt-status`) |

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
| workflow → runner | Customer / Supplier | Whether a claimed todo is held and whether it waits on a person, carried by the existing assignment and read when a claimed session's input wait is observed |

Maintenance attention adds these crossings
(`project/instrukt/spec/feature/runner/maintenance-attention`):

| Supplier → customer | Relationship | Contract crossing the boundary |
| --- | --- | --- |
| publication → runner | Customer / Supplier | A project's published commit, read from publication state beside its checkout path |
| repository → runner | Customer / Supplier | Each hook's last run in a repository — the outcome of the sync it started and of its graph handoff — through the hook-status query behind `instrukt hooks status` |
| work → runner | Customer / Supplier | Through its GitHub boundary, the proposal pull-request lookup and opening answer that GitHub cannot be asked apart from a refusal, as the proposal credential's readiness does |
| runner → workflow | Published language | The project `instrukt.upkeep.*` families wake the project's integrator, a company home's included; they authorize nothing by themselves |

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
session it reached and pinned base; it supplies workflow with whether the
selected runtime holds a named session (composed over runtime's `read_state`
and project verification with runner's delivery-eligibility policy). For a held
candidate it sends each author ask through its input delivery and tells the
integrator with `runner.candidate_held`
(`project/instrukt/spec/domain/context-map`).




The event-source boundary and S3 storage adapter form runner's
**Anti-corruption layer (ACL)** translating external observations and remote
backup operations. The runtime adapter ACL belongs to the runtime bounded
context (`project/instrukt/spec/domain/runtime`); runner consumes its neutral
trait without importing any concrete adapter crate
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

For ad-hoc worktree submission and reclamation, work supplies the read-only,
lock-free `TodoWorkspaceOwnership` query wired unconditionally by the CLI
(`project/instrukt/spec/domain/work`), runtime supplies the optional
`worktree_activity` capability (`Capability::WorktreeActivity`, failing closed
on unsupported capability or observation error,
`project/instrukt/spec/domain/runtime`),
`instrukt-core::git` supplies the shared mechanical worktree-and-branch release
primitives, and the runner routes `runner.worktree_submitted` to an ordinary
project's standing integrator (`project/instrukt/spec/domain/context-map`).

For cold maintenance and retention the runner composes the supplier contracts
in `project/instrukt/spec/domain/context-map`: configuration admission,
runtime observations and guarded deletion, work's protected-session snapshot,
company's historical membership and hosted-home catalog, and the independent
behavioral-extraction completion answer. No supplier's policy moves into the
runner or into another supplier.

For home backup, configuration supplies admitted global `backup` settings
(withheld alone when invalid), runner's S3-compatible storage adapter forms an anti-corruption layer over
provider-neutral S3 APIs, and runner supplies publication's `instrukt status`
with the local-only, lock-free `HomeBackupStanding` query behind an interface
core declares and the CLI wires (`project/instrukt/spec/domain/context-map`).

For home backup of living workspaces, workspace supplies the durable
`~/.instrukt/workspaces/` tree and `state/workspace.lock`
(`project/instrukt/spec/domain/context-map`,
`project/instrukt/spec/domain/workspace`).

<!-- planned-change:github-messages-acted-on-at-once -->
For GitHub todo mentions, workflow supplies `WorkflowMentionStanding` over
local state so reflection and dispatch distinguish non-waking states from
todos in their orchestrator's hands; runner publishes its unified
conditional-request validator contract (`RequestValidators` over
`request_validators`, isolating both `surface:` (`SURFACE_PREFIX`, covering
both mention and co-review surface reads under disjoint consumer scopes) and
`review:` (`REVIEW_PREFIX`) namespaces from CI polling via literal prefix
exclusion) for work's per-surface mention ETags, lifecycle pruning, and review
observation/recognition conditional responses; work hands
admitted, HTML-stripped and safety-screened mentions to runner during the tick;
runner wakes or rolls over a bound orchestrator waiting at
`waiting_for_human_approval` when needed and delivers each mention alone in its
own runtime turn through `runtime_inputs` (`kind = 'github_mention'`,
`[Instrukt GitHub Context]` + `[GitHub Mention]` envelopes under a recorded
`dispatch_command_id` reused across uncertain-send retries and freshly minted
with a rotated envelope boundary on interrupted-turn replays or
previously-rejected command receipts); and runner supplies `instrukt todo stamp`
with both the active-turn provenance query (`read_state_within` +
`active_turn.input_id`) and the lock-free handover-existence check
(`is_mention_handed_over` over `runtime_inputs`, `kind = 'github_mention' AND (state IN ('accepted', 'entered') OR accepted_at IS NOT NULL OR entered_run IS NOT NULL)`) for owner-only GitHub gate admission
(including earlier-cited mentions without a separate receipt table) and
`Human statement in a session` blocking during GitHub-mention turns
(`project/instrukt/spec/domain/context-map`).
<!-- change:github-messages-acted-on-at-once -->
For GitHub todo mentions, workflow supplies `WorkflowMentionStanding` over
local state so reflection and dispatch distinguish non-waking states from
todos in their orchestrator's hands; runner publishes its unified
conditional-request validator contract (`RequestValidators` over
`request_validators`, isolating `surface:` (`SURFACE_PREFIX`, covering
both mention and co-review surface reads under disjoint consumer scopes),
`review:` (`REVIEW_PREFIX`), and `webhook:` (`WEBHOOK_PREFIX`, covering
repository webhook connection proof and delivery-list conditional validators)
namespaces from CI polling via literal prefix
exclusion) for work's per-surface mention ETags, lifecycle pruning, and review
observation/recognition conditional responses; work hands
admitted, HTML-stripped and safety-screened mentions to runner during the tick;
runner wakes or rolls over a bound orchestrator waiting at
`waiting_for_human_approval` when needed and delivers each mention alone in its
own runtime turn through `runtime_inputs` (`kind = 'github_mention'`,
`[Instrukt GitHub Context]` + `[GitHub Mention]` envelopes under a recorded
`dispatch_command_id` reused across uncertain-send retries and freshly minted
with a rotated envelope boundary on interrupted-turn replays or
previously-rejected command receipts); and runner supplies `instrukt todo stamp`
with both the active-turn provenance query (`read_state_within` +
`active_turn.input_id`) and the lock-free handover-existence check
(`is_mention_handed_over` over `runtime_inputs`, `kind = 'github_mention' AND (state IN ('accepted', 'entered') OR accepted_at IS NOT NULL OR entered_run IS NOT NULL)`) for owner-only GitHub gate admission
(including earlier-cited mentions without a separate receipt table) and
`Human statement in a session` blocking during GitHub-mention turns
(`project/instrukt/spec/domain/context-map`).
<!-- /planned-change:github-messages-acted-on-at-once -->

For channel-gated self-update, configuration supplies the computer's resolved
global-only `channel` (`edge` | `stable`, defaulting to `stable`), global
`github.api_url`, and the shipped `installation-inspector` standing role;
distribution's GitHub Releases contract supplies the verified two-channel
release assets and `SHA256SUMS`; and runner supplies publication's
`instrukt status` with the local-only, lock-free `SelfUpdateStanding` query
behind a core-declared, CLI-wired interface
(`project/instrukt/spec/domain/context-map`).

**Screening → runner** (customer/supplier). Runner requests an in-memory
verdict per observation through the CLI-wired port to
`project/instrukt/spec/domain/screening`. Configuration supplies the
admitted feedback inputs (`project/instrukt/spec/domain/configuration`).

## Known caveats

- The target delivery contract requires durable acceptance, bounded batch
  selection, procedure-first briefing and untrusted activation provenance. Its
  realization uses the selected runtime's supported input boundary. Missing
  steering degrades ASAP attention to queued input or idle entry without a
  validation finding. Runner automation never settles a standing runtime
  thread; a standing procedure may self-settle when parked dormant
  (`general/procedure/event-handling/overview`), and a settled one stays
  reachable (`project/instrukt/spec/feature/runner/procedure-standing-agent`).
- A people registry, person homes, voice and memory, tmux/TUI/chiptunes/person chips,
  one-time layout migrations, experiment matching, dsh upgrades,
  harness-install management and session/work-record migration are outside
  instrukt. Moving a todo between computers is not supported: the runner picks
  up only the todos of its own computer's work record, and GitHub carries no
  copy of a todo for another computer to take up.
- There is no incident-alert subsystem; module infrastructure checks, anomaly
  notification, the log bug hunter, and the standing `installation-inspector`
  role (activated locally on `instrukt.installation.release_held`) cover
  unattended failures and breaking `stable` release upgrades.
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
