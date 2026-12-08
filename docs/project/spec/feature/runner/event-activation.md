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

<!-- planned-change:github-events-replace-minute-polling -->
| Origin | Source | Runner-facing meaning |
| --- | --- | --- |
| Repository maintenance | Observe remote main with Git on each tick, fetch and fast-forward a clean canonical checkout | Post-merge publishes docs and hands the revision to blueprint; persistent sync refusals, remote defects, and post-merge or maintenance obstructions become maintenance-attention events (`project/instrukt/spec/feature/runner/maintenance-attention`), with no main-ahead event. |
| Workflow | `workflow.finalized` | Finalize-ready work wakes the subscribed standing integrator. |
| Repositories | `git ls-remote` for configured watched upstream refs on each tick | A changed upstream produces `runner.upstream_changed`. |
| Candidate CI | Conditional requests for the active integrate candidate's CI status per SHA, respecting the source poll interval | A completed result produces `runner.ci_completed` and wakes the integrator. When nothing has reported for the candidate and the canonical head carries no status and no check run, the result is `no_ci`. |
| Dependency-update CI | Remote branch heads whose names start with a configured project dependency-update prefix, using the same conditional CI requests | Each failed check run produces `runner.dependency_failing` with its exact branch, head, run identity, name and conclusion. It reaches the subscribed integrator through the same event log, transport and activation path as red-main checks. |
| Canonical CI | Conditional requests for the CI status of remote canonical main's head commit, respecting the source poll interval | When that commit's CI completes red, produce `runner.main_failing` once for that commit and wake the integrator. |
<!-- change:github-events-replace-minute-polling -->
| Origin | Source | Runner-facing meaning |
| --- | --- | --- |
| Repository maintenance | Observe remote main with Git on each tick, fetch and fast-forward a clean canonical checkout | Post-merge publishes docs and hands the revision to blueprint; dirty/diverged checkouts are reported and preserved, with no main-ahead event. |
| Workflow | `workflow.finalized` | Finalize-ready work wakes the subscribed standing integrator. |
| Repositories | `git ls-remote` for configured watched upstream refs on each tick | A changed upstream produces `runner.upstream_changed`. |
| Candidate CI | Conditional requests for the active integrate candidate's CI status, read when Git observation finds a new candidate, when a GitHub change names its commit, and at the sweep | A completed result produces `runner.ci_completed` and wakes the integrator. When nothing has reported for the candidate and the canonical head carries no status and no check run, the result is `no_ci`. |
| Dependency-update CI | Remote branch heads whose names start with a configured project dependency-update prefix, using the same conditional CI requests at the same moments | Each failed check run produces `runner.dependency_failing` with its exact branch, head, run identity, name and conclusion. It reaches the subscribed integrator through the same event log, transport and activation path as red-main checks. |
| Canonical CI | Conditional requests for the CI status of remote canonical main's head commit, at the same moments | When that commit's CI completes red, produce `runner.main_failing` once for that commit and wake the integrator. |
<!-- /planned-change:github-events-replace-minute-polling -->

The active candidate SHA is the fetched `origin/integrate` head not yet
contained in remote canonical main, under the integration-gate contract.
An absent ref or an already promoted head means no candidate is pending.

Fleet attention adds no polled source. Its `runner.attention.*` conditions are
appended by the record change, observation or raise that establishes them
(`project/instrukt/spec/feature/runner/fleet-attention`) and reach the
procedure subscribed to them through the same event log, transport and
activation path.

The project layer selects watched refs with `events.watch: [{remote, ref}]`.
`ci.dependency_branch_prefixes` selects dependency-update branches. Only their
current remote heads are observed; an empty list disables this source. The
runner reports failed runs, including required runs, without deciding whether
their evidence warrants a bug. Integration owns that judgment under
`project/instrukt/spec/feature/workflow/integration-gate`. Repeated observation
of the same branch/head/run/conclusion is idempotent; a new head or failed rerun
is fresh evidence. The source needs the existing Git remote and GitHub observation
credentials, not a webhook or separate failure delivery service.

<!-- planned-change:github-events-replace-minute-polling -->
On a project that opted in to automatic review, the same conditional pass reads
the repository's open pull requests, every page, with a credential scoped to
that read. These pages and their validators are kept in that source's own
store, not in the state database. An owed head produces `runner.review_needed`
for the procedure subscribed to it; which heads are owed, how a request is
repeated and where the pages are kept are owned by
`project/instrukt/spec/feature/runner/pull-request-review`. On such a project
the reviewer bot's review status is not a CI result: the candidate, canonical
and dependency-update CI sources leave it out
(`project/instrukt/spec/feature/workflow/integration-gate`). On a project that
has not opted in, these sources read every status and check run as before.
<!-- change:github-events-replace-minute-polling -->
On a project that opted in to automatic review, the same conditional reads
cover the repository's open pull requests, every page, with a credential
scoped to that read, when a GitHub change names a pull request of the
repository and at the sweep. Where the pages and their validators are kept is
owned by `project/instrukt/spec/feature/runner/pull-request-review`
(Observation validators). An owed head produces `runner.review_needed`
for the procedure subscribed to it; which heads are owed, how a request is
repeated and where the pages are kept are owned by
`project/instrukt/spec/feature/runner/pull-request-review`. On such a project
the reviewer bot's review status is not a CI result: the candidate, canonical
and dependency-update CI sources leave it out
(`project/instrukt/spec/feature/workflow/integration-gate`). On a project that
has not opted in, these sources read every status and check run as before.
<!-- /planned-change:github-events-replace-minute-polling -->

<!-- planned-change:github-events-replace-minute-polling -->
State watching needs no public address; signed webhook sources additionally use the opt-in ingress receiver. Each tick considers watched upstream refs, CI
status per active candidate SHA and the CI status of remote canonical main's
head commit, plus dependency-update branch check runs, subject to the source poll interval. It does not depend on delivery guarantees: a missed
tick is caught by the next tick reading current state.

A project's declared native or GitHub endpoint verifies and relays a signed
request as a cluster event. The request is an event fact in its own right;
repository polling remains an independent source-reconciliation mechanism.
External events carry the ingress computer as source. They activate matching
procedures only on the reacting computer, which is the ingress unless
`ingress.reactions` names another computer, and a home missing there is a
visible failure.

Polling checks only active subjects: a waiting integrate candidate, remote
canonical main's head commit, dependency-update heads, local items on this computer and configured
watched upstreams. All check-run pages are read before classification and failure delivery. Each
page participates in the existing conditional-request cache and source deferral.
API requests reuse
the previous ETag; an unchanged `304` does not consume GitHub rate quota.
Upstream refs use `git ls-remote`, consuming no API quota. Where GitHub sends
`X-Poll-Interval`, the runner never polls that source faster.
<!-- change:github-events-replace-minute-polling -->
A change on GitHub reaches the runner as a signed event through the ingress
receiver. A project's declared native or GitHub endpoint verifies a signed
request and relays it as a cluster event; the project's repository webhook
delivers GitHub's changes to its GitHub endpoint. On every computer that runs the project's sources, the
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

| GitHub event | Subject it names | Sources that read it |
| --- | --- | --- |
| `check_run`, `check_suite`, `status` | The commit | Candidate, canonical and dependency-update CI, where the commit is an active subject; verdict recognition and publication, where it heads an eligible pull request or is the candidate |
| `pull_request` | The pull request | Automatic review's open pull-request observation and a company home's proposal pass; todo reflection, where the pull request is a todo's |
| `pull_request_review`, `pull_request_review_comment`, `pull_request_review_thread` | The pull request | Co-review observation and verdict publication for it; todo reflection, where it is a todo's |
| `issues`, `issue_comment` | The issue, or the pull request the comment is on | Todo reflection, where the issue or pull request is a todo's; co-review observation, where it is an eligible pull request |

Any other event, and an event of a repository other than the project's,
names no subject. A computer reads only the subjects its own sources own:
todo reflection reads only the todos in this computer's record.

A subject the runner's own Git observation finds new — an integrate
candidate, a new head of remote canonical main or of a selected
dependency-update branch, a company home's knowledge-proposal head not yet
opened — is read once when it is found, in a long-lived service and across
bounded ticks alike, because the runner records the head it last read for
each such subject (`project/instrukt/spec/domain/runner`, Change notices and
the sweep). Its later changes arrive as events. A read a round could not
finish stays owed to a later round of the same runner process, after any
wait the outside gate set. A Git-found subject whose head is not yet recorded
is read again by any later round. An owed read lost when its process ends is
caught by the next sweep.

A sweep is the safety net for a missed delivery
(`sdlc/policy/outside-call-cost`). It runs when the runner service starts and
once the sweep cadence has passed since the last sweep, and reads the current
state of every active subject of every source, so it depends on no delivery
guarantee: a missed event is caught by the next sweep. The cadence is the
installation's `runner.sweep`
(`project/instrukt/spec/feature/configuration/layered-configuration`); an
installation without an ingress declares a shorter one and learns GitHub's
changes from the sweep alone. Between sweeps a round reads GitHub for these
sources only for what a notice named or Git observation found new. A project
whose GitHub changes cannot arrive here — it declares no GitHub source, or
this computer's event platform does not run — learns them at the sweep, and
`instrukt events status` names it. Watched upstream refs and remote main are
observed with Git on each tick and consume no API quota.

An event's read and the sweep cover only active subjects: a waiting integrate
candidate, remote canonical main's head commit, dependency-update heads, local
items on this computer and configured watched upstreams. All check-run pages
are read before classification and failure delivery. Each page participates
in the existing conditional-request cache and source deferral, and API
requests reuse the previous ETag. Where GitHub sends `X-Poll-Interval`, the
sweep never reads that source faster.

A round asks GitHub for a project's App credentials and automatic-review
readiness only when it owes that project a GitHub read or write: a notice, a
subject Git observation found new, a read left owed, a write owed by
instrukt's own record, or the sweep. A round that owes nothing makes no
GitHub call, credential issuance included, whether the runner is a
long-lived service or a `tick` process
(`project/instrukt/spec/feature/work/github-apps`, Installation credentials).

Each source's calls are counted per caller, charged and uncharged apart
(`project/instrukt/design/architecture/outside-gate`, Counting calls). Their
cost under `sdlc/policy/outside-call-cost`, where *p* is the number of
check-run pages of a commit and a read is charged only where GitHub answers
other than `304 Not Modified`:

| Source | While nothing changes | Per change | At a sweep, and growth |
| --- | --- | --- | --- |
| Candidate CI | no call | one combined-status read and *p* check-run page reads of the named candidate commit | the same reads for the one active candidate |
| Canonical CI | no call | the same reads of remote canonical main's head commit | the same reads for that one commit |
| Dependency-update CI | no call | the same reads of the named dependency-update head | the same reads for each selected dependency-update head; linear in their number |
| Automatic review's open pull requests | no call | as `project/instrukt/spec/feature/runner/pull-request-review` (Observation) states | as there |
| Todo reflection | no call | as `project/instrukt/spec/feature/work/github-record` (Reading GitHub) states | as there |

A round that reads also spends one credential issuance when its process
holds no live credential (`project/instrukt/spec/feature/work/github-apps`,
Installation credentials). An installation that declares a shorter sweep as
its fallback spends, per subject and per hour, its sweep reads 60/*s* times
for a sweep of every *s* minutes. In a `tick` process that is also one
credential issuance per operation and sweep.
<!-- /planned-change:github-events-replace-minute-polling -->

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

### UC-EA2: A developer's integrator learns of failed dependency checks

```gherkin
Given a developer has selected dependency-update branches for CI observation
And their integrator subscribes to dependency-check failure evidence
When a required check fails on a current selected branch head
Then their integrator receives that exact branch, commit and failed check result
And repeated observation of that same failure creates no duplicate delivery
But unrelated branches and successful or unfinished checks do not produce this failure delivery
```

### UC-EA3: Activate standing procedures automatically on a docs-only repository on a runner-enabled host

```gherkin
Given a developer has configured runner.runtime on their computer and adopted a repository with modules.todos disabled
And a standing procedure subscribes to an event for that repository
When that event is recorded for the repository
Then the runner activates and delivers the event to the subscribed standing agent without requiring a separate events toggle
```

<!-- planned:github-events-replace-minute-polling -->
### UC-EA4: A developer's integrator learns of a GitHub change when GitHub sends it

```gherkin
Given a developer's project receives GitHub's changes through the ingress
And their integrator subscribes to the completion of a candidate's CI
When the candidate's CI completes on GitHub and GitHub sends that change
Then their integrator receives the completed result without waiting for the next sweep
```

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
<!-- /planned:github-events-replace-minute-polling -->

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
