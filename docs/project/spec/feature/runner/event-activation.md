---
description: Runtime-independent procedure subscriptions, external event sources and the fork-upstream response example.
visibility: internal
---
# Event Activation — Spec

## What it is

Event activation makes every adopted project's and company home's standing
agents responsive to changes whenever `runner.runtime` is configured on the
computer. A developer adopting instrukt can learn what changed upstream without
a CI pipeline driving the response.

## Canonical fields

### Subscription contract

The owning routing contract is
`project/instrukt/spec/feature/runner/procedure-subscription-routing`. Docs validates
the declaration and publication supplies its resolved facts and reach through
the generated index. The matcher is one independent retained consumer, with
per-procedure acceptance keys rather than another reader or SQLite scan for each
procedure. General/domain and project-local subscription reach follow that
contract. Pending declarations stay inactive; event-source data selects no route.


Procedure frontmatter carries subscriptions. They travel with the
documentation even when events are disabled. The runner reads an event, resolves matching published subscriptions and durably accepts keyed activations. The runtime adapter owns the subsequent start or wake.

Event activation is always active for every adopted project (including
repositories with `modules.todos: false`) and company home whenever
`runner.runtime` is configured in the global layer; on plain non-runner CLI
machines without `runner.runtime` configured, existing subscriptions remain in
published documentation and stay inert. `events.watch` is an opt-in project
watch list with zero overhead when undeclared. Todo pickup settings do not
govern these activations.

Procedures subscribe to instrukt's vocabulary. Event-source adapters translate
native deliveries; procedures do not subscribe directly to one runtime's native
vocabulary. The runtime adapter receives the resulting assignment; event-source
translation remains independent of session execution.

Event activation works with the procedure's declared role independently of
workflow role-list membership and todo enablement. Reactions are agent-based;
script-run event actions and event-bound maintenance are outside scope.
Path-based post-commit follow-ups use git hooks, including sync hooks.

### Sources and reactions

The source names and canonical envelopes follow the runner domain's explicit naming
map. Their canonical envelopes carry a stable occurrence ID, project
origin and typed subject; external source payloads remain open domain facts.

| Origin | Source | Runner-facing meaning |
| --- | --- | --- |
| Repository maintenance | Observe remote main with Git on each tick, fetch and fast-forward a canonical checkout without tracked, staged, or colliding local changes (`project/instrukt/spec/domain/runner`) | Post-merge publishes docs and hands the revision to blueprint; checkouts with blocking local changes or diverged history are reported and preserved, with no main-ahead event. |
| Workflow | `workflow.finalized` | Finalize-ready work wakes the subscribed standing integrator. |
| Repositories | `git ls-remote` for configured watched refs (`events.watch`) on each tick | A changed `upstream` ref (default `purpose`) produces `runner.upstream_changed` after its first observation; an `integration` branch ref (`purpose: integration`, under `refs/heads/`) produces `runner.branch_submitted` on its first observation and each subsequent head not yet contained in remote canonical main, clearing its stored observation quietly when absent. |
| Candidate CI | Conditional reads of the active candidate's statuses, check runs and the canonical branch's required checks when Git finds a new candidate, a GitHub change names its commit, a round awaits its result (Awaited reads) or a sweep runs | The runner wakes the integrator with `runner.ci_completed` for a completed result under `project/instrukt/spec/feature/workflow/integration-gate` (Candidate and verification). |
| Dependency-update observation | Remote branch heads whose names start with a configured project dependency-update prefix (`ci.dependency_branch_prefixes`), combining conditional CI status/check-run reads with the shared conditional open pull-request listing | Produces state event `runner.dependency_update_waiting` (subject `repository_ref:<project>/refs/heads/<branch>`) when a selected dependency head is `failing` (red with no running check runs, including failed commit statuses as well as check runs), `held` (open non-draft repository PR carries the `needs-agent` label with green CI, or nothing reported at sweep), or `stalled` (at sweep only, open non-draft repository PR neither failing nor held open at least 7 days). Reaches the subscribed integrator through the same event log, transport and activation path as red-main checks. |
| Canonical CI | Conditional requests for the CI status of remote canonical main's head commit, at the same moments | When that commit's CI completes red, produce `runner.main_failing` once for that commit and wake the integrator. |

The active candidate SHA is the fetched `origin/integrate` head not yet
contained in remote canonical main, under the integration-gate contract.
An absent ref or an already promoted head means no candidate is pending.

Fleet attention adds no polled source. Its `runner.attention.*` conditions are
appended by the record change, observation or raise that establishes them
(`project/instrukt/spec/feature/runner/fleet-attention`) and reach the
procedure subscribed to them through the same event log, transport and
activation path.

The project layer selects watched refs with `events.watch: [{remote, ref, purpose}]` (optional `purpose`: `upstream` by default, or `integration` requiring a branch ref under `refs/heads/`).
`ci.dependency_branch_prefixes` selects dependency-update branches (defaulting
to `["renovate/"]`). Only their current remote heads are observed; an empty
list disables this source. The runner emits `runner.dependency_update_waiting`
as a state event per branch (`repository_ref:<project>/refs/heads/<branch>`) so
a newer head after a rebase supersedes older undelivered activations for the
same branch:

- **`failing`:** the commit's CI is red (any failed check run or failed commit
  status) and no check run is still running, skipping commits whose matching
  open repository pull request is a draft. Works both with and without an open
  pull request. Includes the sorted list of failed check runs and commit
  statuses (`kind`, `id`, `name`, `conclusion`) and the matching pull request
  number when present. Repeated
  observation of the same head and failed run/status set is idempotent; a new
  head or a failed rerun on the unchanged head is fresh evidence.
- **`held`:** an open, non-draft pull request in the project's repository
  matching `(branch, head)` carries the `needs-agent` label (case-insensitive)
  and its commit CI is green (including release-age statuses such as
  `renovate/stability-days` having succeeded), or reports nothing at the sweep
  on repositories without CI. Evaluated on both CI-then-label and
  label-then-CI orders against cached state without extra GitHub requests.
- **`stalled`:** evaluated at the sweep only, for an open, non-draft pull
  request in the project's repository matching `(branch, head)` that is neither
  `failing` nor `held` and whose `created_at` is at least 7 days before the
  sweep. Its occurrence identity keys on `(project, branch, pull_request,
  "stalled")` so rebases do not repeat the stall wake.

Integration owns how waiting updates are settled under
`project/instrukt/spec/feature/workflow/integration-gate`. Open pull requests
for dependency-update observation share the conditional `review:pulls:page:*`
listing cache with automatic review (`project/instrukt/spec/feature/runner/pull-request-review`),
read at most once per round. When automatic review is disabled or unmet and
selected dependency branches exist, the listing uses read-only
`Operation::ReviewRead` (`pull_requests: read`, `issues: read`, and
`contents: read`, keeping `Operation::Observe` unchanged); if that read is
unauthorized or fails, dependency-branch CI failure detection still proceeds. The source needs no webhook or separate
failure delivery service.

<!-- planned-change:github-messages-acted-on-at-once -->
On a project that opted in to automatic review, the same conditional reads
cover the repository's open pull requests, every page, with a credential
scoped to that read, at every round of the runner service (Awaited reads),
when a GitHub change names a pull request of the repository and at the
sweep. Where the pages and their validators are kept is
owned by `project/instrukt/spec/feature/runner/pull-request-review`
(Observation validators). An owed head produces `runner.review_needed`
for the procedure subscribed to it; which heads are owed, how a request is
repeated and where the pages are kept are owned by
`project/instrukt/spec/feature/runner/pull-request-review`. On such a project
the reviewer bot's review status is not a CI result: the candidate, canonical
and dependency-update CI sources leave it out
(`project/instrukt/spec/feature/workflow/integration-gate`). On a project that
has not opted in, these sources read every status and check run as before.
<!-- change:github-messages-acted-on-at-once -->
On a project that opted in to automatic review, the same conditional reads
cover the repository's open pull requests, every page, with a credential
scoped to that read, at every round of the runner service while the project
is not connected by its webhook (Awaited reads), when a GitHub change names
a pull request of the repository and at the sweep. Connected projects skip
minute awaited open-pull-request reads between sweeps and rely on their
GitHub webhook and lost-delivery recovery. Where the pages and their
validators are kept is owned by
`project/instrukt/spec/feature/runner/pull-request-review` (Observation
validators). An owed head produces `runner.review_needed` for the procedure
subscribed to it; which heads are owed, how a request is repeated and where
the pages are kept are owned by
`project/instrukt/spec/feature/runner/pull-request-review`. On such a project
the reviewer bot's review status is not a CI result: the candidate, canonical
and dependency-update CI sources leave it out
(`project/instrukt/spec/feature/workflow/integration-gate`). On a project that
has not opted in, these sources read every status and check run as before.
<!-- /planned-change:github-messages-acted-on-at-once -->


<!-- planned-change:github-messages-acted-on-at-once -->
A change on GitHub reaches the runner as a signed event through the ingress
receiver. The ingress stores the delivery, and the reacting computer verifies it
against the project's declared native or GitHub source and publishes a cluster
event; the project's repository webhook delivers GitHub's changes to its GitHub
address. On every computer that runs the project's sources, the
runner's change-notice reader takes the event as a notice of the subject it
names, and the source that owns that subject reads the subject's current
state at its next round; several notices of one subject before that round
make one read. The event only says where to look: what is read is the
subject's current state on GitHub, so a repeated, reordered or stale delivery
changes nothing. The request remains an event fact in its own right for the
procedures subscribed to it. External events carry the ingress computer as
source. They activate matching procedures only on the reacting computer,
which is the ingress unless `ingress.reactions` names another computer, and a
home missing there is a visible failure.
<!-- change:github-messages-acted-on-at-once -->
A change on GitHub reaches the runner as a signed event through the ingress
receiver. The ingress stores the delivery, and the reacting computer verifies it
against the project's declared native or GitHub source and publishes a cluster
event; the project's repository webhook delivers GitHub's changes to its GitHub
address. On every computer that runs the project's sources, the
runner's change-notice reader takes the event as a notice of the subject it
names and wakes the long-lived runner service immediately for actionable
changes (completed check runs and check suites, non-pending commit statuses,
pull request, review, and issue changes), coalescing bursts arriving within
a short fixed batch window and spacing consecutive early rounds so a busy
check run produces charged requests in the order of one reading per round.
Intermediate in-progress notices (`check_run` or `check_suite` not yet
completed, or `status` pending) are still noted for the next round without
triggering an early wake so a rerun clears stale cached results. Several
notices of one subject before the round runs make one read. A notice that
arrives while a round is already running waits until that round finishes. The
event only says where to look: what is read is the subject's current state on
GitHub, so a repeated, reordered or stale delivery changes nothing. The
request remains an event fact in its own right for the procedures subscribed
to it. External events carry the ingress computer as source. They activate
matching procedures only on the reacting computer, which is the ingress unless
`ingress.reactions` names another computer, and a home missing there is a
visible failure.
<!-- /planned-change:github-messages-acted-on-at-once -->


| GitHub event | Subject it names | Sources that read it |
| --- | --- | --- |
| `check_run`, `check_suite`, `status` | The commit | Candidate, canonical and dependency-update CI, where the commit is an active subject; verdict recognition and publication, where it heads an eligible pull request or is the candidate |
| `pull_request` | The pull request | Automatic review's open pull-request observation, dependency-update observation (when selected dependency branches exist), and a company home's proposal pass; todo reflection, where the pull request is a todo's |
| `pull_request_review`, `pull_request_review_comment`, `pull_request_review_thread` | The pull request | Co-review observation and verdict publication for it; todo reflection, where it is a todo's |
| `issues`, `issue_comment` | The issue, or the pull request the comment is on | Todo reflection, where the issue or pull request is a todo's; co-review observation, where it is an eligible pull request |

Any other event, and an event of a repository other than the project's,
names no subject. A computer reads only the subjects its own sources own:
todo reflection reads only the todos in this computer's record.

<!-- planned-change:github-messages-acted-on-at-once -->
A subject the runner's own Git observation finds new — an integrate
candidate, a new head of remote canonical main or of a selected
dependency-update branch, a company home's knowledge-proposal head not yet
opened — is read once when it is found, in a long-lived service and across
bounded ticks alike, because the runner records the head it last read for
each such subject (`project/instrukt/spec/domain/runner`, Change notices and
the sweep). Its later changes arrive as events, and the ones a next step
waits for are also asked about (Awaited reads). A read a round could not
finish stays owed to a later round of the same runner process, after any
wait the outside gate set. A Git-found subject whose head is not yet recorded
is read again by any later round. An owed read lost when its process ends is
caught by the next sweep.
<!-- change:github-messages-acted-on-at-once -->
A subject the runner's own Git observation finds new — an integrate
candidate, a new head of remote canonical main or of a selected
dependency-update branch, a company home's knowledge-proposal head not yet
opened — is read once when it is found, in a long-lived service and across
bounded ticks alike, because the runner records the head it last read for
each such subject (`project/instrukt/spec/domain/runner`, Change notices and
the sweep). Its later changes arrive as events (acted on immediately with
lost-delivery recovery for a connected project), while on an unconnected
project the ones a next step waits for are also asked about at every round
(Awaited reads). A read a round could not finish stays owed to a later round
of the same runner process, after any wait the outside gate set. A Git-found
subject whose head is not yet recorded is read again by any later round. An
owed read lost when its process ends is caught by the next sweep.
<!-- /planned-change:github-messages-acted-on-at-once -->

<!-- planned:github-messages-acted-on-at-once -->
#### Connected projects and lost-delivery recovery

A project is treated as **connected** to GitHub by its webhook on a computer
only when all of the following hold:

1. Events are active on this computer.
2. The project declares a `verify: github` webhook source under
   `webhooks.<domain>`.
3. `ingress.url` is configured in the global layer.
4. GitHub confirms, under the project App's `repository_hooks: write`
   permission (`Operation::Webhooks`), an active repository webhook whose
   target URL matches `<ingress.url>/hooks/inbound/project/<slug>/<domain>`
   and whose subscribed events cover all nine events instrukt reads (or `*`).

The webhook list is checked conditionally (`If-None-Match`, uncharged `304`
when unchanged) at runner service start, at each sweep, and when a verified
`github.ping` event arrives for the project; only the matched hook's minimal
metadata is stored beside its validator under `webhook:` in
`request_validators` (never other webhooks' URLs). Without this evidence —
whether no source is declared, `ingress.url` is unset, the project App lacks
`repository_hooks: write`, or no active matching webhook covers the nine
events — the project is not connected and keeps its awaited reads. A `404`
during delivery recovery drops the cached connection proof immediately so
awaited reads resume until the next sweep confirms a replacement hook.

On the reacting computer alone, the long-lived runner service checks GitHub's
webhook delivery list (`GET /repos/{owner}/{repo}/hooks/{hook_id}/deliveries`,
conditional `If-None-Match` returning `304` uncharged while unchanged) for
each connected project every five minutes — and every round while draining a
confirmed failure backlog — stepping back on `awaited_gate_key` when the
allowance runs low or GitHub asks to wait. Deliveries are grouped by their
stable `guid` (`X-GitHub-Delivery`): a `guid` is resolved once any attempt
succeeded (`2xx`) or failed with permanent `413`, and unresolved otherwise.
When failures are present and the ingress is not yet confirmed accepting, the
runner sends one probe redelivery
(`POST /repos/{owner}/{repo}/hooks/{hook_id}/deliveries/{id}/attempts`),
backing off from five to thirty minutes while probes fail; once a probe
succeeds, remaining unresolved deliveries within GitHub's delivery retention
window are redelivered oldest-first in bounded batches per round. Duplicate
deliveries remain harmless because publication claims deduplicate on
`X-GitHub-Delivery` for seven days. When the reacting computer itself is
switched off, deliveries queue in `INSTRUKT_INBOUND` until it returns and
other computers learn changes at the half-hour sweep.
<!-- /planned:github-messages-acted-on-at-once -->

#### Awaited reads

<!-- planned-change:github-messages-acted-on-at-once -->
At every round, about once a minute, the runner service also asks GitHub for
what a next step is waiting for, whether or not GitHub's events can arrive
here. It asks about these three subjects and no others:
<!-- change:github-messages-acted-on-at-once -->
For any project that is not connected to GitHub by a confirmed active webhook
(above), the runner service asks GitHub at every round, about once a minute,
for what a next step is waiting for. A connected project makes no awaited
reads at its minute rounds; the regular minute round itself continues for
non-GitHub work such as Git observation, task timing, and todo pickup. For
unconnected projects, it asks about these three subjects and no others:
<!-- /planned-change:github-messages-acted-on-at-once -->

| Awaited | Asked about while | Until at most |
| --- | --- | --- |
| The active candidate's CI | It has no result (`project/instrukt/spec/feature/workflow/integration-gate`, Candidate and verification) and only an answer from GitHub can give it one, its review status included | Six hours after the runner first read that commit, the longest a job on a GitHub-hosted runner may run ([limits](https://docs.github.com/en/actions/reference/limits)) |
| Remote canonical main's CI | Its head commit has no CI result: checks are unfinished, or none has reported | One hour after the runner first read that commit |
| The open pull-request listing | The project observes it here: for automatic review, or because a selected dependency-update branch exists | No end; it is one request per 100 open pull requests |

A candidate still without a result after its six hours most likely waits for
a required check that never starts. From then on it is read only when a
GitHub change names it and at the sweep. `instrukt events status` names every
candidate that waits for a result: the commit, since when it waits, and how
often it is still asked about.

An awaited read costs nothing while nothing changes, and gives way to all
other work:

- It is the source's ordinary conditional read. A subject that a notice
  names, that Git observation found new, or that is still owed in the same
  round is read once, so an event makes it earlier and never adds a read.
- It steps back first. Once GitHub asks any source of the same repository
  owner to wait, or an answer says that a fifth or less of the allowance
  remains, no awaited read of that owner's repositories is made until the
  moment GitHub named. Reads that are owed, and everything a person asked
  for, continue under their own waits.
- It is never owed. One that failed is asked again by the next round that
  still awaits its subject. One that GitHub refused is left to the next
  sweep, because only a repair can change the answer.
- It belongs to the runner service. GitHub's validators hold for the
  credential they were answered to, and a `tick` process starts without one,
  so each of its reads would be charged. A `tick` leaves awaited subjects to
  the notices, its Git observation and the sweep.

<!-- planned-change:github-messages-acted-on-at-once -->
A sweep is the safety net for a missed delivery
(`sdlc/policy/outside-call-cost`). It runs when the runner service starts and
once the sweep cadence has passed since the last sweep, and reads the current
state of every active subject of every source, so it depends on no delivery
guarantee: a missed event is caught by the next sweep. The cadence is the
installation's `runner.sweep`
(`project/instrukt/spec/feature/configuration/layered-configuration`); an
installation without an ingress may declare a shorter one. Between sweeps a
round reads GitHub for these sources only for what a notice named, what Git
observation found new and what is awaited. A project whose GitHub changes
cannot arrive here — it declares no GitHub source, or this computer's event
platform does not run — learns them only by asking: the awaited subjects at
the next round of the runner service, and everything else, such as an edited
issue or a review comment, at the sweep. `instrukt events status` names each
such project in a sentence a person understands, with the reason and how long
a change of either kind can take to be noticed. Watched upstream refs and remote main are
observed with Git on each tick and consume no API quota.
<!-- change:github-messages-acted-on-at-once -->
A sweep is the safety net for a missed delivery
(`sdlc/policy/outside-call-cost`). It runs when the runner service starts and
once the sweep cadence has passed since the last sweep, and reads the current
state of every active subject of every source, so it depends on no delivery
guarantee: a missed event is caught by the next sweep. The cadence is the
installation's `runner.sweep`
(`project/instrukt/spec/feature/configuration/layered-configuration`); an
installation without an ingress may declare a shorter one. Between sweeps a
round reads GitHub for these sources only for what a notice named, what Git
observation found new, the conditional webhook delivery-list check of a
connected project on the reacting computer, and — for projects without a
confirmed webhook connection — what is awaited. A project without a confirmed
webhook connection (events do not run here, no GitHub webhook source is
declared, `ingress.url` is unset, the project App lacks webhook permission,
or no active matching repository webhook covering the nine events is
confirmed) keeps its awaited reads and learns changes by asking: the awaited
subjects at the next round of the runner service, and everything else at the
sweep. `instrukt events status` names each such project in a sentence a
person understands, with the specific reason and how long a change of either
kind can take to be noticed, and reports waiting candidates according to
whether their project is connected (driven by webhooks and the sweep) or
polled every minute. Watched upstream refs and remote main are
observed with Git on each tick and consume no API quota.
<!-- /planned-change:github-messages-acted-on-at-once -->

An event's read and the sweep cover only active subjects: a waiting integrate
candidate, remote canonical main's head commit, dependency-update heads, local
items on this computer and configured watched upstreams. All check-run pages
are read before classification and failure delivery. Each page participates
in the existing conditional-request cache and the runner process's outside-gate
source wait, and API requests reuse the previous ETag. Where GitHub sends
`X-Poll-Interval`, the runner process never reads that source faster.

A round asks GitHub for a project's App credentials and automatic-review
readiness only when it owes that project a GitHub read or write: a notice, a
subject Git observation found new, a read left owed, an awaited read, a write
owed by instrukt's own record, or the sweep. A round that owes nothing makes no
GitHub call, credential issuance included, whether the runner is a
long-lived service or a `tick` process
(`project/instrukt/spec/feature/work/github-apps`, Installation credentials).

Each source's calls are counted per caller, charged and uncharged apart
(`project/instrukt/design/architecture/outside-gate`, Counting calls). Their
cost under `sdlc/policy/outside-call-cost`, where *p* is the number of
check-run pages of a commit and a read is charged only where GitHub answers
other than `304 Not Modified`:

<!-- planned-change:github-messages-acted-on-at-once -->
| Source | While nothing changes | Per change | At a sweep, and growth |
| --- | --- | --- | --- |
| Candidate CI | no call once it has its result; while awaited, the reads of its next column each round, uncharged | the candidate's status and check-run pages, one canonical branch read, every page of active rules for that branch and one lookup per distinct App needed to verify a required status's source | the same reads for the one active candidate, with branch requirements and each needed App read once per round |
| Canonical CI | no call once its checks have finished; while awaited, the reads of its next column each round, uncharged | status pages and *p* check-run pages for the canonical head | the same reads for that one commit |
| Dependency-update observation | the shared open pull-request listing each round, uncharged | status pages and *p* check-run pages for the named dependency-update head, plus the shared conditional open pull-request listing (1 request per 100 open PRs, shared with automatic review when enabled and skipped when no selected dependency branch exists) | the same reads for each selected dependency-update head (linear in their number) plus one shared conditional open pull-request listing (ceil(open PRs / 100)) |
| Automatic review's open pull requests | the shared open pull-request listing each round, uncharged | as `project/instrukt/spec/feature/runner/pull-request-review` (Observation) states | as there |
| Todo reflection | no call | as `project/instrukt/spec/feature/work/github-record` (Reading GitHub) states | as there |
<!-- change:github-messages-acted-on-at-once -->
| Source | While nothing changes | Per change | At a sweep, and growth |
| --- | --- | --- | --- |
| Candidate CI | no call on a connected project; on an unconnected project, no call once it has its result and uncharged while awaited | the candidate's status and check-run pages, one canonical branch read, every page of active rules for that branch and one lookup per distinct App needed to verify a required status's source | the same reads for the one active candidate, with branch requirements and each needed App read once per round |
| Canonical CI | no call on a connected project; on an unconnected project, no call once its checks have finished and uncharged while awaited | status pages and *p* check-run pages for the canonical head | the same reads for that one commit |
| Dependency-update observation | no call on a connected project; on an unconnected project, the shared open pull-request listing each round, uncharged | status pages and *p* check-run pages for the named dependency-update head, plus the shared conditional open pull-request listing (1 request per 100 open PRs, shared with automatic review when enabled and skipped when no selected dependency branch exists) | the same reads for each selected dependency-update head (linear in their number) plus one shared conditional open pull-request listing (ceil(open PRs / 100)) |
| Automatic review's open pull requests | no call on a connected project; on an unconnected project, the shared open pull-request listing each round, uncharged | as `project/instrukt/spec/feature/runner/pull-request-review` (Observation) states | as there |
| Webhook connection & recovery (`runner.webhooks`) | on the reacting computer, one conditional delivery-list check every five minutes (uncharged `304`, charged once on hourly credential renewal; cold start before a clean watermark walks up to 10 pages of 100 deliveries back to the 72-hour horizon, with follow-on pages uncached and charged); on other computers, no call between sweeps | on the reacting computer, 1 to 10 delivery-list pages (100 deliveries per page, stopping at the clean watermark or 72-hour horizon; follow-on pages 2–10 uncached and charged) whenever deliveries changed since the previous five-minute check, or once per minute while actively probing or draining a multi-batch backlog (up to 50 redeliveries per round), plus one `POST` per failed delivery redelivered (exponentially backed off from 5 to 30 minutes while probes fail) | one conditional repository hook listing per project declaring a GitHub webhook source (plus the delivery-list check on the reacting computer); linear in connected projects, outage backlog depth (capped at 10 pages per scan), and failed deliveries |
| Todo reflection | no call | as `project/instrukt/spec/feature/work/github-record` (Reading GitHub) states | as there |
<!-- /planned-change:github-messages-acted-on-at-once -->

Reading the canonical branch's rules requires repository metadata read
access on the CI observation credential. The candidate's status listing
identifies each reporter. A source restriction that a check run already
satisfies needs no App lookup. Cached reevaluation makes no outside call.

GitHub does not charge an authorized conditional request it answers `304`
([conditional requests](https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api#use-conditional-requests-if-appropriate)).
A validator holds for the credential it was answered to, so the first read of
each subject after a credential is renewed is charged, unchanged or not. At a
round between sweeps that concerns the awaited subjects alone: once an hour,
each of their pages.

A round that reads also spends one credential issuance when its process
holds no live credential (`project/instrukt/spec/feature/work/github-apps`,
Installation credentials). An installation that declares a shorter sweep as
its fallback spends, per subject and per hour, its sweep reads 60/*s* times
for a sweep of every *s* minutes. In a `tick` process that is also one
credential issuance per operation and sweep.

State watching is source acquisition. Standing agents still
wake on the resulting event; they do not repeatedly inspect repositories to
discover whether anything changed. Time-based task due logic belongs to
`project/instrukt/spec/feature/runner/task-timing`.

### Fork-upstream response

When a watched upstream ref changes, its subscribed standing agent is activated.

The shipped `sdlc/procedure/upstream-watch` subscribes a standing agent to
`runner.upstream_changed` and owns assessment, admission, routing and reporting
of the upstream response, including preservation of local modifications for a
fork reconciliation.

Human questions stay in the responding agent's thread, as governed by
`project/instrukt/spec/feature/runner/anomaly-notification`.

### Delivery and restart boundary

An event names work to reconsider; the current work record remains the source
of workflow progress. A turn-completion event cannot stand in for a step's
artifact and stamp. Session observation follows
`project/instrukt/spec/feature/runner/session-continuity`.

Local event records survive restarts in A1's SQLite store. Publication to the
scope's messaging endpoint is a separate effect, retried from the same local row
with the same occurrence ID and recorded publication coordinates. Each
consumer's durable reader on the stream keeps its per-computer progress.
Successful handling is acknowledged after its outcome is accepted. Duplicate
protection lasts seven days; retained stream replay is independently bounded.
Handlers reconcile their subject idempotently after interrupted acceptance.

Conditional-request validators are kept in the state database per project
and request, so a later invocation asks only for what changed, beside each
watched ref's last observed revision.

Delivery acceptance and runtime execution are separate completion boundaries.
The target contract retains procedure-first briefing, untrusted event provenance,
bounded batch selection and eligible delivery boundaries, with settings fixed
for a session including continuation after human settling of a standing thread. The owning contracts are
`project/instrukt/spec/feature/runner/procedure-standing-agent` and
`project/instrukt/spec/feature/runner/procedure-event-delivery`. Runtime realization
uses the selected adapter's capabilities;
routing itself starts no session. `run` hosts independent readers; `tick` drains
pending then new entries within a bounded invocation. Scheduled-only execution
reacts at the next wake while retained entries remain available.

A3's adapter owns per-key runtime discovery and ambiguous-start recovery under
`project/instrukt/spec/feature/runner/session-continuity`: a failed listing or
send leaves work pending and starts no replacement, and an uncertain start is
reconciled by key or explicit resolution. The delivery contract distinguishes runtime acceptance from entry consumption
and domain completion. ASAP uses steering when available and otherwise queued
input or idle entry; only-at-entry waits for idle. Missing steering is no finding.
Procedure-event-delivery owns selection, combining and untrusted data framing.

## Use cases

### UC-EA1

### UC-EA2: A developer's integrator learns of failing dependency updates

```gherkin
Given a developer has selected dependency-update branches for observation
And their integrator subscribes to waiting dependency updates
When a check run or commit status fails on a current selected branch head and no check runs are still running
Then their integrator receives one state event for that branch naming the commit, optional pull request, reason `failing`, and every failed check run or status with its run identity
And repeated observation of that same failed run set creates no duplicate delivery
And a failed rerun on the unchanged head reaches the integrator as fresh evidence
And a newer failing head on the same branch supersedes an undelivered older activation
But unrelated branches, draft pull requests, and heads with checks still running do not produce a `failing` delivery
```

### UC-EA3: Activate standing procedures automatically on a docs-only repository on a runner-enabled host

```gherkin
Given a developer has configured runner.runtime on their computer and adopted a repository with modules.todos disabled
And a standing procedure subscribes to an event for that repository
When that event is recorded for the repository
Then the runner activates and delivers the event to the subscribed standing agent without requiring a separate events toggle
```

<!-- planned-change:github-messages-acted-on-at-once -->
### UC-EA4: A developer's integrator learns of a GitHub change when GitHub sends it

```gherkin
Given a developer's project receives GitHub's changes through the ingress
And their integrator subscribes to the completion of a candidate's CI
When the candidate's CI completes on GitHub and GitHub sends that change
Then their integrator receives the completed result without waiting for the next sweep
```
<!-- change:github-messages-acted-on-at-once -->
### UC-EA4: A developer's integrator learns of a GitHub change when GitHub sends it

```gherkin
Given a developer's project is connected to GitHub by a confirmed active webhook through the ingress
And their integrator subscribes to the completion of a candidate's CI
When rounds pass while the candidate's CI is still running
Then the connected project makes no awaited reads at its minute rounds
When the candidate's CI completes on GitHub and GitHub sends that change
Then their integrator receives the completed result within seconds without waiting for the next minute round or sweep
And bursts of check-run messages arriving together are coalesced into bounded readings
```
<!-- /planned-change:github-messages-acted-on-at-once -->

### UC-EA5: An operator's GitHub allowance is not spent while nothing changes

```gherkin
Given an operator's installation receives GitHub's changes through the ingress
And nothing changes on GitHub in what instrukt reads there
When the runner wakes between two sweeps
Then it makes no call that GitHub charges against the installation's allowance
```

### UC-EA6: A change whose event never arrived is caught by the next sweep

```gherkin
Given a developer's project receives GitHub's changes through the ingress
And GitHub's event for a candidate's completed CI never arrives
When the next sweep runs
Then their integrator receives the completed result
```

### UC-EA7: An operator without an ingress learns GitHub's changes from the sweep they declared

```gherkin
Given an operator's installation has no ingress and declares a faster sweep
When a candidate's CI completes on GitHub
Then their integrator receives the completed result within that declared sweep's interval
But an installation that declares no faster sweep keeps the slow safety sweep
```

### UC-EA8: A developer's integrator learns of held and stalled dependency pull requests without disturbing automerging updates

```gherkin
Given a developer has selected dependency-update branches for observation
And their integrator subscribes to waiting dependency updates
When an open non-draft dependency pull request carries the `needs-agent` label and its checks pass
Then their integrator receives one state event for that branch naming the pull request, commit and reason `held`, whether the label or the passing checks arrived first
When an open non-draft dependency pull request without that label stays open for at least seven days without failing
Then at the sweep their integrator receives one state event for that branch naming the pull request and reason `stalled` once across rebases
But a green unlabelled dependency pull request younger than seven days produces no event so the bot can automerge it
And an unauthorized pull-request listing read does not block dependency-branch failure detection
```

### UC-EA9: A developer's integrator learns of a watched remote integration branch on first appearance and refresh

```gherkin
Given a developer has configured an integration watch under events.watch for a remote branch under refs/heads/
And their integrator subscribes to runner.branch_submitted
When that remote branch appears with a commit not yet contained in remote canonical main
Then their integrator receives one state event naming the project, remote, ref and revision on first observation
And repeated ticks observing that same head produce no duplicate delivery
When the remote branch advances to a newer unmerged commit
Then their integrator receives the updated state event for that newer revision
But while the remote branch is absent or points to a commit already contained in remote canonical main, no runner.branch_submitted event is emitted
And deleting and later recreating the branch with a new unmerged commit wakes the integrator again
```

### UC-EA10: A developer's integrator learns an awaited result within minutes without GitHub sending it

```gherkin
Given a developer's project whose GitHub changes cannot reach their runner service
And their integrator subscribes to the completion of a candidate's CI
When rounds pass in which the candidate's CI is still running
Then the runner asks about it without a call that GitHub charges
When the candidate's CI completes on GitHub
Then their integrator receives the completed result at the next round without waiting for the next sweep
```

<!-- planned:github-messages-acted-on-at-once -->
### UC-EA11: A connected project recovers GitHub messages lost while the ingress was unreachable

```gherkin
Given a developer's project is connected to GitHub by a confirmed active webhook with webhook recovery permission
And the ingress was unreachable while GitHub attempted webhook deliveries
When the ingress becomes reachable again and the reacting computer checks GitHub's delivery list
Then failed deliveries are redelivered without the developer intervening and without charging requests while the delivery list is unchanged
And already-succeeded deliveries and permanently oversized deliveries are not redelivered
```
<!-- /planned:github-messages-acted-on-at-once -->

## Known caveats

- Person origins and references travel intact, but resolving a person home is
  unsupported and fails visibly. Unknown never means none.
- Runtime delivery equivalence remains subject to the S6/A3 feasibility gate. Native fixed-key launch replay preserves creation identity; a lost send acknowledgment still requires owner idempotency.

## See Also

- [project/instrukt/spec/feature/runner/session-continuity](session-continuity.md)
- [project/instrukt/spec/feature/runtime/adapter](../runtime/adapter.md)
- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/work/state-database](../work/state-database.md)
- [project/instrukt/spec/feature/runner/event-transport](event-transport.md)
- [project/instrukt/spec/feature/runner/procedure-standing-agent](procedure-standing-agent.md)
- [project/instrukt/spec/feature/runner/procedure-event-delivery](procedure-event-delivery.md)
