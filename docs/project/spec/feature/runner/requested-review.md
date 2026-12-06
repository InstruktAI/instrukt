---
description: An authoring session asks for the independent review of an exact committed worktree head by naming its coordinates only; instrukt starts or wakes the reviewer on an assignment it rendered from them, sends a revised head to the reviewer that recorded the earlier verdict, and returns the verdict to the session that asked.
---
# Requested Review — Spec

## What it is

Committed work that instrukt asks no review for on its own initiative — a
one-off worktree head, a human-directed branch — is reviewed when its authoring
session asks (`general/policy/commits`). A requested review is that ask, made
with `instrukt review start`. The requester names where the candidate is;
instrukt checks the candidate, renders the reviewer's assignment and starts or
wakes the reviewer on it itself. No words of the requester's reach the
reviewer, so the reviewer's mandate is its procedure
(`sdlc/procedure/lifecycle/work/review-commits`) and the candidate, as it is
when instrukt asks for a pull request's review
(`project/instrukt/spec/feature/runner/pull-request-review`).

The loop closes both ways through the runner's shared NATS event spine
(`project/instrukt/design/architecture/homes`). `instrukt review start` admits
the coordinates, resolves the routing subject (`repository_ref:<project>/refs/heads/<branch>`
for an initial review or fresh fallback, or the active standing
`commit-reviewer` responsibility subject holding the earlier verdict's recording
session when tracing `prior_report` or disputing a standing verdict), appends
`runner.review_requested` to `state/instrukt.db`'s event log, and announces it
to NATS immediately. `procedure-activation` routes it to the matching standing
`commit-reviewer` responsibility so re-reviews and disputes reach the continuing
reviewer across branch changes or renames (falling back to a fresh reviewer on
re-review if the earlier reviewer was archived or unavailable, and failing
closed on dispute). When `instrukt review record` commits a verdict version to
`state/instrukt.db`, it appends `runner.review_recorded` in the same
transaction, and the runner's NATS review-delivery consumer hands the event to
every session that requested review of that head.

## Canonical fields

### The command

```sh
instrukt review start --worktree <path> --branch <name> --head <sha> --base <sha> --report <path> \
  [--prior-report <path>] [--disposition <path>] [--source <pointer>]...
```

The ask concerns the project the caller stands in. It records no review
evidence and changes nothing in the repository.

### Coordinates

A requested review is asked for with coordinates. Each names a place or a
commit and carries no text of its own.

| Coordinate | Option | Names | Form | Present |
| --- | --- | --- | --- | --- |
| Worktree | `--worktree` | The checkout that holds the candidate. | An absolute path. | Always |
| Branch | `--branch` | The branch the candidate is on. | A branch name Git accepts. | Always |
| Head | `--head` | The exact candidate commit. | A full commit id. | Always |
| Base | `--base` | The pinned base, the commit the reviewed change starts from. | A full commit id. | Always |
| Report destination | `--report` | Where the reviewer writes its complete report. | An absolute path. | Always |
| Prior report | `--prior-report` | The report of the earlier review. | An absolute path. | On re-review |
| Disposition file | `--disposition` | The author's dispositions of the earlier findings, with their sources (`general/policy/commits`). | An absolute path. | On re-review of an unchanged head |
| Source pointer | `--source` | A source the reviewer reads beside the candidate: a snippet id, or a file at a commit of a repository. Any number of them. | A snippet id, or `repo@commit:path` with a full commit id and a relative path. | Optional |

No value holds a line break or another control character. The ask has no part
that takes narrative, a classification, a constraint, a summary or an
instruction. What an author wants a reviewer to know travels in the commit
bodies of the reviewed range or in the disposition file
(`general/policy/commits`), and the reviewer reads both as its procedure
directs. A source pointer adds to what the reviewer reads and removes nothing
from it (`sdlc/procedure/lifecycle/work/review-commits`).

The pinned base of a requested review is the pinned base work admits the
head's verdict against (`project/instrukt/spec/feature/work/github-apps`). For a head that shares history with the
project's canonical branch and has had no review request, that is its merge
base with the canonical branch, as the review procedure pins a one-off
candidate (`sdlc/procedure/lifecycle/work/review-commits`). The runner reads it
from work and derives none of its own.

### Kinds of ask

| Ask | Names | The head's verdict on this computer |
| --- | --- | --- |
| Review | No prior report, no disposition file | None stands here, and none was handed off. |
| Re-review of a revised head | The prior report, no disposition file | None stands here, and none was handed off. |
| Dispute of findings on an unchanged head | The prior report and the disposition file | It stands here, and its recording session is the active, present session of a standing `commit-reviewer` responsibility for this project (`procedure_responsibilities`). |

The head's verdict here is the head verdict work records for this computer: one
that stands here with the session that recorded its current version, one an
export handed off, or none
(`project/instrukt/spec/feature/work/github-apps`). A head whose verdict was handed off admits no ask of
any kind, because work admits no further version of it here. A derived
approval and a verdict recognised as already published are no head verdict
and decide no kind of ask.

A disposition file without a prior report is refused under Form.

### Admission

A requested review is admitted only when all of these hold. They are facts of
the candidate and of what this computer holds for it, read when the review is
asked for.

<!-- planned-change:retire-modules-events-toggle -->
| Check | Rule | The refusal names |
| --- | --- | --- |
| Form | Every value has the form of its coordinate and the ask is one of the kinds above. | The value and the form its coordinate takes. |
| Placement | The worktree is the project's registered checkout or a linked worktree of it, the named branch is checked out in it, and that branch's head is the named head. The report destination lies outside the worktree, in a directory that exists; a prior report and a disposition file are files that exist. | What the repository or the file system shows instead. |
| Cleanliness | The worktree holds no uncommitted change. | That the worktree is not clean. The door is committing or removing the change. |
| Range | The head is a commit of the repository that shares history with the project's canonical branch, and the named base is the pinned base. | The pinned base, or that the head shares no history with the canonical branch. |
| Review state | The head's verdict on this computer is as its kind of ask requires (Kinds of ask), read from work (`project/instrukt/spec/feature/work/github-apps`). | The verdict that stands, the session that recorded its current version and `instrukt review show`; for a verdict handed off, the export and its door (`project/instrukt/spec/feature/work/github-apps`). |
| Request | The commit has no live review request: none is queued, selected or handed over (`project/instrukt/spec/feature/runner/pull-request-review`). | The request with its standing, and the session that holds it once it was handed over. The door is that request's review, seen with `instrukt review show`. |
| Events | The project enables `modules.events` so `runner.review_requested` and `runner.review_recorded` are delivered by the runner's NATS event spine. | That events are disabled and the door to enable `modules.events`. |
| Procedure | `sdlc/procedure/lifecycle/work/review-commits` is active in the project's published set, declares the `commit-reviewer` role, and subscribes to `runner.review_requested`. | The procedure and what the published set shows instead. |
<!-- change:retire-modules-events-toggle -->
| Check | Rule | The refusal names |
| --- | --- | --- |
| Form | Every value has the form of its coordinate and the ask is one of the kinds above. | The value and the form its coordinate takes. |
| Placement | The worktree is the project's registered checkout or a linked worktree of it, the named branch is checked out in it, and that branch's head is the named head. The report destination lies outside the worktree, in a directory that exists; a prior report and a disposition file are files that exist. | What the repository or the file system shows instead. |
| Cleanliness | The worktree holds no uncommitted change. | That the worktree is not clean. The door is committing or removing the change. |
| Range | The head is a commit of the repository that shares history with the project's canonical branch, and the named base is the pinned base. | The pinned base, or that the head shares no history with the canonical branch. |
| Review state | The head's verdict on this computer is as its kind of ask requires (Kinds of ask), read from work (`project/instrukt/spec/feature/work/github-apps`). | The verdict that stands, the session that recorded its current version and `instrukt review show`; for a verdict handed off, the export and its door (`project/instrukt/spec/feature/work/github-apps`). |
| Request | The commit has no live review request: none is queued, selected or handed over (`project/instrukt/spec/feature/runner/pull-request-review`). | The request with its standing, and the session that holds it once it was handed over. The door is that request's review, seen with `instrukt review show`. |
| Events | The machine configures `runner.runtime` so `runner.review_requested` and `runner.review_recorded` are delivered by the runner's NATS event spine. | That `runner.runtime` is not configured and the door to configure `runner.runtime` and run `instrukt install`. |
| Procedure | `sdlc/procedure/lifecycle/work/review-commits` is active in the project's published set, declares the `commit-reviewer` role, and subscribes to `runner.review_requested`. | The procedure and what the published set shows instead. |
<!-- /planned-change:retire-modules-events-toggle -->

A refused ask starts no reviewer, sends nothing and records nothing.

### Event delivery and standing reviewer routing

An admitted `instrukt review start` appends `runner.review_requested` to
`state/instrukt.db`'s `events` table and announces it immediately to local NATS
(`project/instrukt/spec/feature/runner/event-transport`). No separate
requested-review database or lock file exists.

| Part | Value |
| --- | --- |
| Subject | `repository_ref:<project>/refs/heads/<branch>` for an initial review or fresh fallback; for a re-review naming `prior_report` or a dispute on an unchanged head, the active standing `commit-reviewer` responsibility subject (`procedure_responsibilities.subject`) holding the earlier verdict's recording session, preserving the continuing reviewer across branch changes or renames. |
| Data | `project`, `kind` (`review`, `re_review`, or `dispute`), `worktree`, `branch`, `head`, `base`, `report`, optional `prior_report`, optional `disposition`, `sources`, optional `asker`, optional `routing_subject`, optional `challenged_version`, optional `prior_report_digest`, and optional `disposition_digest`. |
| Occurrence identity | Deterministic digest of `runner.review_requested`, `project`, `head`, `kind`, canonical coordinates, any standing verdict version being challenged (`challenged_version`), and content digests of `prior_report` and `disposition` when present — so retries of the same outstanding ask deduplicate via the event log and NATS JetStream while a subsequent dispute of a newly recorded verdict version (or an amended disposition) at the same file paths emits a distinct occurrence. |

For a re-review naming `--prior-report`, `instrukt review start` traces the
earlier head of the asking project first by the prior report's SHA-256 digest
via Work (`commit_with_report`), and if no standing verdict version matches, by
the latest logged `runner.review_requested` event for the project whose
canonical `report` path equals the canonical `prior_report` path (and whose
head differs from the new head). When that earlier head's verdict stands here
and its recording session holds an active, non-terminal standing
`commit-reviewer` responsibility of the project in `procedure_responsibilities`
confirmed present and not `gone` via `read_state`, `runner.review_requested`
uses that responsibility's `subject` so `procedure-activation` delivers the
re-review to the continuing reviewer even when the fixing head sits on a
different or renamed branch. When reuse is impossible (no earlier head traced,
earlier verdict does not stand, recording session is not an active standing
reviewer of the project, or the runtime reports it archived/gone), the ask logs
the reason and falls back to `repository_ref:<project>/refs/heads/<branch>`,
starting or succeeding to a fresh standing reviewer. For a dispute on an
unchanged head, the recording session of the head's standing verdict must hold
an active, non-terminal standing `commit-reviewer` responsibility of the project
confirmed live via `read_state`; otherwise `Review state` refuses fail-closed
before appending any event.

`procedure-activation` routes `runner.review_requested` to
`sdlc/procedure/lifecycle/work/review-commits` under role `commit-reviewer`
(`subscription_identity: subject`), executing in the project's registered
checkout where the shared `.git` object database holds `base..head`. Standard
standing delivery (`project/instrukt/spec/feature/runner/procedure-event-delivery`)
starts a standing reviewer session on the first ask for a subject, delivers
subsequent re-reviews and disputes to the continuing reviewer session through
`runtime_inputs`, and rolls over automatically to a fresh successor session if
an already-targeted reviewer becomes archived or deleted (`gone`) before
delivery.

### Beside automatic review requests

`instrukt review start` refuses an ask while the commit has a live automatic
`runner.review_needed` request
(`project/instrukt/spec/feature/runner/pull-request-review`). Work admits the
reviewer's verdict under the same head-verdict rules as any other review
(`project/instrukt/spec/feature/work/github-apps`).

### What the requester receives

An admitted ask returns immediately after recording and announcing
`runner.review_requested`. The reply names the event ID, `head`, `base`, `kind`,
resolved routing `subject`, whether the identical ask was already logged
(`repeated`), `report`, `asker` (when resolved), and `instrukt review show
<head>`.

### Returning the outcome

When `instrukt review record` commits a verdict version to `state/instrukt.db`,
it appends `runner.review_recorded` to `events` in the same transaction and
announces it to local NATS. The runner's retained NATS `review-delivery`
consumer handles `runner.review_recorded`, resolves each distinct `(asker,
report)` from logged `runner.review_requested` events for `(project, head)`,
and queues the `runner.review_recorded` event envelope (with fixed report path
and `instrukt review show <head>` facts) into `runtime_inputs` (`kind: event`)
for each asking session. If an asking session is archived or deleted (`gone`)
before delivery, its ungrouped session-addressed input is set aside with that
cause and surfaces in `instrukt events status` under `set_aside`.

## Use cases

### UC-RQ1: A developer's committed work is reviewed from its coordinates alone

```gherkin
Given a developer's agent has committed work on a branch in a clean worktree of the developer's project
When the agent asks for an independent review of that exact head
Then an independent reviewer is started on an assignment that names where the work is and holds nothing the agent wrote
But when the worktree holds uncommitted work or the branch is no longer at the named head
Then the review is not started and the agent is told what differs and how to repair it
```

### UC-RQ2: A developer's agent disputes findings on an unchanged head

```gherkin
Given a developer's agent received a needs-work verdict from the reviewer it asked for
When the agent asks again for the same head, naming the prior report and its dispositions
Then the reviewer that recorded the verdict is woken on an assignment that names those files and holds nothing the agent wrote
But when the agent pushes a fixing commit instead and asks for its review naming the prior report
Then the reviewer that recorded the earlier verdict is woken to review the fixing head, on an assignment that names the new head and the prior report and holds nothing the agent wrote
But when that reviewer's session was archived or deleted
Then a fresh reviewer is started to review the fixing head
```

### UC-RQ3: A developer's pull-request head under automatic review is not reviewed twice

```gherkin
Given a developer's project has opted in to automatic review and a pull request's head has a review request in flight
When the developer's agent asks for an independent review of that head
Then no second reviewer is started and the agent is told which review is in flight and where its verdict will show
```

### UC-RQ4: A developer's agent learns its review's outcome without asking for it

```gherkin
Given a developer's agent asked for the independent review of a head
When the reviewer records its verdict
Then the agent receives the verdict, with where its report is, without checking for it
And when the reviewer later records a revised verdict for that head, the agent receives that one too
```

## Known caveats

- Names inside coordinates — a branch name, a file name, a pointer's path — are
  the requester's and reach the reviewer, whose procedure reads them as
  untrusted data (`sdlc/procedure/lifecycle/work/review-commits`).
- A session can still start a reviewer by other means. Such a review is no
  requested review: nothing checks its assignment, and its verdict is admitted
  under the same rules (`project/instrukt/spec/feature/work/github-apps`).
- The requested reviewer is a native session. Input another session sends it
  through the runtime is not part of its assignment, and its procedure reads it
  as untrusted data.
- A commit that becomes owed under automatic review while its requested
  reviewer works is reviewed twice; the verdict recorded first settles it
  (`project/instrukt/spec/feature/work/github-apps`).
- For a re-review naming `--prior-report`, `instrukt review start` preserves
  the continuing reviewer across branch changes or renames by targeting the
  active standing `commit-reviewer` responsibility subject holding the earlier
  verdict's recording session; if thread retention has archived that session or
  it was not a standing reviewer of the project, the ask falls back to
  `repository_ref:<project>/refs/heads/<branch>` so a fresh standing reviewer
  handles the revised head.
- For a dispute on an unchanged head, `Review state` admission fails closed
  before emitting `runner.review_requested` unless the standing verdict's
  recording session is still the active, present session of a standing
  `commit-reviewer` responsibility for this project (verified via `read_state`),
  naming a revised head as the door so no unrecordable dispute ever starts a
  fresh reviewer.
- Because `runner.review_recorded` appends atomically in the same
  `state/instrukt.db` transaction as the verdict version, recording and event
  emission never diverge on crash.
- A `runner.review_recorded` event reaches the asking session through
  `runtime_inputs` (`kind: event`), which opens that session's next turn when
  idle and waits behind its turn in progress otherwise
  (`project/instrukt/spec/feature/runner/procedure-event-delivery`).

## See Also

- [project/instrukt/spec/feature/runner/pull-request-review](pull-request-review.md)
- [project/instrukt/spec/feature/runtime/adapter](../runtime/adapter.md)
- [project/instrukt/spec/feature/runtime/t3-contract](../runtime/t3-contract.md)
- [project/instrukt/spec/feature/runner/session-continuity](session-continuity.md)
- [project/instrukt/spec/feature/runner/procedure-event-delivery](procedure-event-delivery.md)
- [project/instrukt/spec/feature/runner/thread-retention](thread-retention.md)
- [project/instrukt/spec/feature/work/github-apps](../work/github-apps.md)
- [project/instrukt/spec/feature/configuration/roles-and-capabilities](../configuration/roles-and-capabilities.md)
- [sdlc/procedure/lifecycle/work/review-commits](../../../../domain/sdlc/procedure/lifecycle/work/review-commits.md)
- [general/policy/commits](../../../../general/policy/commits.md)
