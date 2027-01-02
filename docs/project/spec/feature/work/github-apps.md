---
description: Role-selected GitHub App bot identities, protected keys and installation tokens for visible bot authorship and independent native reviews.
binding_reservations:
  UC-GA2: github-human-agent-reflection
---
# GitHub Apps — Spec

## What it is

instrukt writes to GitHub as configured GitHub Apps. The bot is visible on
issues, their artifacts, bugs, board updates, pull requests and reviews.
Authoring and review use separate bots, so GitHub's native prohibition on
author self-approval does not prevent independent review. Account lineage is
distinct from who did the work (`general/concept/lineage-vs-authorship`).

## Canonical fields

### App inventory and role selection

The machine-global `instrukt.yaml` declares `github.apps`, a map of public App
profiles, and `github.project_app`, the project-identity profile reference.
Each profile records `app_id`, `slug`, `bot: {id, node_id, login}` (the stable
bot account identity), and `private_key` (a protected secret reference). The key
reference is `${NAME}` into the protected machine-local secrets file, never
the key itself, a repository-selected path or an environment fallback.
Configuration validates shapes, distinct App/bot identities and all references;
the GitHub boundary verifies the configured actor against GitHub.


The actual recorded session role selects `roles.<role>.github_app` in
`~/.instrukt/agents.yaml`. An omitted mapping uses `github.project_app`,
including an unknown role resolved through `default`. The GitHub actor is
independent of model selection and command arguments. Background issue,
artifact, bug and board maintenance uses the project identity. Role-driven pull
request authoring and reviews use the selected role identity. Human work
performed directly on GitHub keeps its human identity; instrukt's issue and
board maintenance still uses the project App. This contract changes no human
login/account association or runtime permission mode.


| Profile reference | Shipped identity | Responsibility |
| --- | --- | --- |
| `project` | `instruktai[bot]` | Issues, their artifacts, bugs, the board, code's fixed mention replies and safety-screening escalation notices; roles without a specific mapping. |
| `author` | `instruktai-author[bot]` | Authoring roles, their pull requests, bot-authored commits, and `todo-owner` replies to admitted GitHub mentions on issues, pull-request conversations and pull-request review threads (`issues: write`, `contents: write`, `pull_requests: write`). |
| `reviewer` | `instruktai-reviewer[bot]` | Reviewer roles, their native GitHub reviews, pull-request co-review replies (`pull_requests: write`, `issues: write`), and `instrukt/review` commit statuses when automatic review is enabled (`statuses: write`). |

The shipped role compositions live in the shipped `agents.yaml` defaults under
`project/instrukt/spec/feature/configuration/roles-and-capabilities`. An
independent reviewer uses a different App/bot from the pull request author;
using a different session of the same App does not satisfy GitHub's native
restriction. Review stamps retain their own independence and exact-evidence
requirements; different bots alone do not prove review occurred.

### Configuration skill and installation

The configuration skill reuses the three Apps on an
installation that already has them, verifying their configured identity and
repository installation instead of creating duplicates. On other installations
it guides creation and installation of the three Apps and records their actual
public identities; globally unique slugs can differ from the shipped names.
It writes private keys only through `instrukt secrets set`, into
`~/.instrukt/secrets.env` under the owned-files contract. No key or token is
carried in a configuration report, repo file or assignment brief.

An App is created, and its installation accepted, with every permission its
operations use. GitHub adds `metadata: read` to each by itself.

<!-- planned-change:github-messages-acted-on-at-once -->
| App | Repository permissions | Organization permissions |
| --- | --- | --- |
| `project` | `issues: write`, `contents: read`, `pull_requests: read`, `checks: read`, `statuses: read`; also `administration: write` where instrukt creates company repositories, and `pull_requests: write` where it opens knowledge proposals on them as this App, which the `company-agent` role selects as shipped | `organization_projects: write` |
| `author` | `contents: write`, `pull_requests: write`, `issues: write` | |
| `reviewer` | `pull_requests: write`, `issues: write`, `contents: read`, `statuses: write` | |

Setup verifies the App installation reaches the project's repository and has
the permissions required by the operation: issues and artifacts
(`Operation::Record`: `issues: write`, `contents: read`,
`pull_requests: read`), the board (`Operation::Board`:
`organization_projects: write`, `issues: read`), code/pull-request authoring
and orchestrator mention replies (`Operation::Author`: `contents: write`,
`pull_requests: write`, `issues: write`), or reviews/check observation as
applicable. Missing installation, permissions (including missing
`issues: write` on the author App) or an API capability remains an explicit
incomplete setup with its repair door.
<!-- change:github-messages-acted-on-at-once -->
| App | Repository permissions | Organization permissions |
| --- | --- | --- |
| `project` | `issues: write`, `contents: read`, `pull_requests: read`, `checks: read`, `statuses: read`, `repository_hooks: write` (labeled **Webhooks: Read and write** in GitHub App settings, for confirming repository webhooks and redelivering failed webhook deliveries; GitHub offers no narrower write scope, so this permission also allows creating and editing repository webhooks); also `administration: write` where instrukt creates company repositories, and `pull_requests: write` where it opens knowledge proposals on them as this App, which the `company-agent` role selects as shipped | `organization_projects: write` |
| `author` | `contents: write`, `pull_requests: write`, `issues: write` | |
| `reviewer` | `pull_requests: write`, `issues: write`, `contents: read`, `statuses: write` | |

Setup verifies the App installation reaches the project's repository and has
the permissions required by the operation: issues and artifacts
(`Operation::Record`: `issues: write`, `contents: read`,
`pull_requests: read`), the board (`Operation::Board`:
`organization_projects: write`, `issues: read`), webhook connection proof and
failed-delivery recovery (`Operation::Webhooks`: `repository_hooks: write`,
kept separate from `Operation::Observe` so projects without this grant still
observe CI and fall back to awaited reads), code/pull-request authoring
and orchestrator mention replies (`Operation::Author`: `contents: write`,
`pull_requests: write`, `issues: write`), or reviews/check observation as
applicable. Missing installation, permissions (including missing
`issues: write` on the author App) or an API capability remains an explicit
incomplete setup with its repair door.
<!-- /planned-change:github-messages-acted-on-at-once -->
No personal token or `gh` login is silently substituted for the selected App.

### Installation credentials

The shared GitHub boundary resolves the chosen App's key from the protected
file on interactive and scheduled paths alike. It authenticates as that App
with a signed JWT, discovers/verifies its installation for the target
repository, and requests an installation access token with the required
repository and permission scope. It verifies returned identity, repository
access, permissions and usable expiry before use. Tokens expire and are
renewed from the same App identity; renewal is not a switch of actor.
A board operation's credential carries the installation's permission for
organization projects and, for the one repository whose issues the board shows,
the right to read them. GitHub answers a credential without that right that a
private repository's issue does not exist.

Private keys remain protected-file material. Issued tokens are short-lived
in-memory credentials, never persisted in records, runtime assignment evidence,
git remotes, logs or configuration. An instrukt-owned child needing GitHub
credentials receives only the bounded installation credential for that
operation, never the App key. Raw agent `gh`/git use remains with the runtime
permission and credential integration; this does not add a general secret
export command or a permission gate for those external tools.

A process keeps an issued credential, and the installation it was issued
for, until the credential nears its expiry or an answer shows it no longer
serves: a refused credential, a suspended or missing installation, or
permissions that no longer cover the operation. A pass issues nothing again
that the process still holds, and asking for a credential for an operation
never discards one still live. The calls issuance spends are therefore made
once per credential's life and per installation change, not per pass. A
round asks for credentials, and for automatic-review or proposal readiness,
only for a project to which it owes a GitHub read or write
(`project/instrukt/spec/feature/runner/event-activation`). A round that owes
nothing issues nothing, in a long-lived service and in a `tick` process
alike.

Cost under `sdlc/policy/outside-call-cost`:

- **Idle:** no call.
- **Per issuance:** at most five charged calls. These are the App identity,
  the repository's installation, the installation access token, the
  installation's repositories and the bot's viewer identity.
- **When issuance happens:** once per operation and repository whenever a
  process that owes a read or write holds no live credential. That is at most
  once an hour per long-lived process, and at each such round in a `tick`
  process.
- **Growth:** linear in the repositories and operations that have something
  owed.


Absent keys, an unavailable installation, identity/scope mismatch or failed
issuance leaves the GitHub operation visibly pending/refused with a secret-safe
cause. During one todo's reflection, a failure of the App its pull request,
review or board update selects is local to that todo when that App's credential
cannot be issued because of a setup or identity mismatch or GitHub refuses that
App's request, or when the reviewer App's verified bot is the pull request's
author. A failed issuance of the project credential every reflection request
shares, an issuance GitHub throttles, may be throttling or cannot serve, a rate
limit, an unreachable GitHub and GitHub refusing an issued credential are
command-wide. What a failure stops depends on the operation it interrupts:

- Issue, artifact, pull request and review reflection: a command-wide failure
  stops the command's remaining GitHub requests; a local failure keeps the
  todo's remaining reflection in that pass pending with the cause, and the pass
  continues with the next todo.
- Board setup at the start of a reflection pass that touches the board
  (`project/instrukt/spec/feature/work/github-record`): when it cannot obtain
  the board account's credential or the board, board updates stay pending with
  the cause;
  a rate limit stops the command's remaining GitHub requests, and any other
  cause leaves the rest of reflection running.
- A todo's board update: its failure is kept for that update's own retry; a
  rate limit or an unreachable GitHub stops the command's remaining GitHub
  requests, and any other failure, an App setup mismatch or refusal and a
  refused credential included, lets the pass continue.

Rate limits retain their retry boundary: GitHub's `Retry-After` delay, counted
from when the throttled answer is received, or without one its reset, and the
later of the two when no requests remain. A secondary limit GitHub reports in the
errors of a successful GraphQL answer without a `Retry-After` waits a minute from
receipt instead of the reset, unless no requests remain. An HTTP 403 or 429
refusal is judged by its headers alone, never by its body: a 429, or a 403 with no
requests remaining or a `Retry-After`, is a rate limit with the boundary its
headers name, and any other 403 stays a refusal. Locally accepted
work and its pending reflection survive; no credential failure is reported as
remote success or as proof that an ambiguous write had no effect. Reflection's
existing retry-convergence rules remain in force
(`project/instrukt/spec/feature/work/github-record`).


### Read-only reflection readiness

Work verifies the project App, protected key, repository installation,
issue and account-board permission scopes, expiry and stable bot identities.
It reads repository issues, existing issue artifacts when an issue is available,
and the configured board or its account's project listing. Newer pages containing
only pull requests do not exclude older issues from artifact readiness checks.
Unavailable access or reflection capabilities are unmet findings with the
configuration repair door.
Read-only readiness creates no issues, artifacts, boards, fields or views.
It establishes declared write permissions and available read surfaces; it cannot
prove a future remote write, or artifact access on an empty repository, without
performing a mutation.

### Commit authorship

The App boundary supplies verified bot actor facts; commit-author resolution,
precedence and refusal belong to
`project/instrukt/spec/feature/repository/attributed-commit`.

### Review verdict on the reviewed commit

A verdict of an automatically started pull-request review
(`project/instrukt/spec/feature/runner/pull-request-review`) is published by the
reviewer bot in two places:

| Verdict | Pull-request review | Review status on the reviewed commit |
| --- | --- | --- |
| Approve | Approving review | Success |
| Needs work | Change-requesting review carrying the findings | Failure |

The status is named `instrukt/review`. It names the exact commit that was
reviewed; a later head never inherits it. The reviewer bot is the status's only
publisher; a status of the same name from another identity is not a verdict.
The reviewer identity is the App the `commit-reviewer` role selects.

The verdict is a judgment of the commit; the pull-request review is its
delivery to one pull request. Every eligible pull request whose current head is
that commit receives its own review of the one verdict, and the commit receives
one status. The status belongs to the commit and admits it wherever it is
proposed, so a verdict is a judgment of the whole range its pinned base fixes
(Admission of review evidence, Range). The status and the reviews are all that
instrukt publishes of a review; the evidence stays in work's stores (Review
evidence storage).

### Review evidence

Work keeps three kinds of review evidence for exact commits that no todo's
record carries. A head verdict and a derived approval are a commit's verdict;
an exemption is not.

| Evidence | Records | Recorded by |
| --- | --- | --- |
| Head verdict | An independent review's outcome for one commit: the commit, the pinned base the review started from and whether that base lies on the canonical branch, the verdict, the complete report, the reviewing session, the review request it answers when it answers one, and which of the reviewed commits name no authoring session. | The reviewing session, with `instrukt review record`. |
| Exemption | The decision that a commit owes no independent review under `general/policy/commits`, with its stated basis, the session that declared it when one resolves, and whether the commit names an authoring session. | The commit's author: when committing, with `instrukt repo commit --exempt` (`project/instrukt/spec/feature/repository/attributed-commit`, Review routing), or afterwards with `instrukt review exempt`. |
| Derived approval | Workflow's finding that an integration candidate's content is covered (`project/instrukt/spec/feature/workflow/integration-gate`), with the canonical head it was derived against and every covering item. | The runner's tick, through work's command contract. No agent command records one. |

| Command | Contract |
| --- | --- |
| `instrukt review record --head <sha> --base <sha> --verdict approve\|needs_work --report <file\|->` | Records the calling reviewing session's head verdict of the commits after the base up to the head. |
| `instrukt review exempt --commit <sha> --basis <text>` | Records an exemption for a commit the canonical branch does not contain yet. |
| `instrukt review show <sha>` | What this computer holds for the commit: its head verdict with its versions and with whether it stands here, was handed off by an export or was set aside by an import; its exemption and its derived approval, or a derived approval the tick withdrew with the commit found uncovered; each of these with its pinned base and where it was recorded; every publication with its state and the cause of an outstanding or refused one; and a verdict recognised as already published where this computer holds none. |
| `instrukt review export --to <file>` | Hands the project's review evidence that stands on this computer off into one file (Evidence when the serving computer changes). |
| `instrukt review import <file> [--standing imported\|held]` | Takes in an export (Evidence when the serving computer changes). |
| `instrukt review read --pull <number> [--comment <comment-key>]` | Live-reads admitted co-review input on a pull request (one addressed item or all pending co-review inputs) through work's forge boundary under the project identity's read-only review scope (`Operation::ReviewRead`: `pull_requests: read`, `issues: read`, `contents: read`), enforcing writer/edit-history, bot-exclusion, HTML-comment-stripping and context-screening admission without writing state (`project/instrukt/spec/feature/work/review-conversation`). |
| `instrukt review reply --pull <number> [--comment <comment-key>] --body <text> [--ask-owner]` | Posts the reviewer's reply in-thread (when `--comment` is supplied) or a top-level pull-request conversation owner question (when `--ask-owner` is supplied without `--comment`) as the reviewer App (`Operation::ReviewReply`: `pull_requests: write`, `issues: write`, never human credentials) without recording a verdict version; `--ask-owner` records an `owner_asked` hold in `review_gates`. Admitted only for a resolved native session whose assigned role selects the configured reviewer App (refusing non-reviewer roles regardless of role class), satisfies independence from the pull request's commits and (for a todo PR) the todo's claimant, driver and commit writers, satisfies revision order when a verdict stands on the head, and — whenever `--comment` is supplied or `--ask-owner` is absent — targets an addressed co-review item/thread belonging to PR `<number>` (`project/instrukt/spec/feature/work/review-conversation`). |
| `instrukt review owner-approve --pull <number> --head <sha> (--comment <comment-key> \| --carry-from <prior-head>)` | Records an owner's verbal approval on their own pull request or carries an existing owner approval from `<prior-head>` to `<sha>` while keeping the original owner's attribution (`review_owner_approvals`). Admitted only for a resolved native session satisfying the same reviewer-App role, independence, and revision-order invariants as `instrukt review reply` (and, for `--carry-from`, holding a current approving verdict on `<sha>`). For `--comment`, work live-verifies on GitHub under `Operation::ReviewRead` (outside `state/writer.lock`) that `<comment-key>` belongs to PR `<number>`, addressed the reviewer under `review-conversation` (handle mention after HTML-comment stripping, native PR review, inline diff comment, or reply in a reviewer-bot thread), is owner-only non-bot across its author and every GraphQL `userContentEdits` editor, and was authored by the pull request's author. |

The first verdict admitted for a commit settles its review. A later version
exists only as a revision — when the reviewer judges its own findings again (as
in an author dispute with no new commit) or when pull-request co-review changes
its report or verdict while the canonical branch does not contain the commit
(`project/instrukt/spec/feature/work/review-conversation`). Answers,
explanations and rejected co-review points use `instrukt review reply` and
record no new version; an identical revision carrying the same verdict and
report digest as the current version is refused. The latest version is current
and earlier ones are kept as history.

A head verdict's versions are numbered from one in the order they are
recorded, and `instrukt review show` names each by its number.

The session that recorded the current version of a commit's verdict that
stands here is that commit's reviewer of record. Work answers it with the
commit's verdict, and `instrukt review show` names it. A verdict this computer
handed off or set aside has no reviewer of record here. A revision whose
verdict equals the current one is admitted on the same terms as one that
changes it (Admission of review evidence, Settlement). A reviewer records each
dispute it judges as a revision
(`sdlc/procedure/lifecycle/work/review-commits`).

A verdict and an exemption are separate facts of a commit. Recording, importing
or publishing one never replaces, hides or retires the other, and work's answer
on a commit reports both.

A head verdict is its reviewer's. Whether the review was requested, when it
took place and whether the project has opted in decide nothing about its
admission. Recording needs no opt-in; publication does (Verdict publication).

### Admission of review evidence

| Fact | Rule |
| --- | --- |
| Repository | `--head` names the full SHA of a commit held by the project repository. |
| Reviewer | The calling session resolves to a native session and records its own verdict directly. |
| Range | The first verdict pins the request's recorded base, or the head's merge base with the canonical branch. Revisions keep that pinned base. `--base` accepts the pinned base or an ancestor. A pinned base outside the canonical branch is recorded as non-covering. |
| Independence | The reviewing session must differ from every authoring session named by a `Session:` trailer in the pinned range. The refusal lists matching commits. |
| Settlement | The first verdict establishes the settlement. A locally handed-off settlement, a revision of a commit already contained in the canonical branch, or a no-op revision matching the current verdict and report digest is refused. While the canonical branch does not contain the commit, the session that recorded the current version may revise it; another independent reviewing session may revise it only when the runner's session-presence check confirms the prior recording session is `NotHeld` (absent, archived or misplaced), failing closed on `Held` or `CannotSay` (`project/instrukt/spec/feature/work/review-conversation`, Revision of the verdict). |
| Report | A non-empty report is retained whole with its digest. |


For a project whose todos another computer keeps, a verdict or exemption given
on a build computer is admitted there, under these rules, once the commit
arrived (`project/instrukt/spec/feature/runner/worktree-submission`, From a
build computer). Whether an earlier reviewer is still there is asked of the
runtime on both computers. The same verdict or exemption offered again by its
own session is the one that stands.


A first verdict can record the number of the request already associated with
the reviewing session. Request standing and live runtime activity do not
control recording. A revision becomes current when the write commits.
Earlier versions remain readable.

A commit without a `Session:` trailer names no session, and that is its true
state (`general/concept/lineage-vs-authorship`). Work refuses nothing on that
and reads nothing into it: the verdict records such a commit as naming no
authoring session, and counts like any other verdict. Independence from
whoever wrote such a commit is the reviewing procedure's own duty and is not a
fact work established.

The caller names no pull request and no request. Where a verdict is delivered
follows from which eligible pull requests have the commit as their current
head, as the runner observed them. A verdict stays recordable for its exact
commit after the pull request has moved on; it is that commit's and no
other's.

`instrukt review exempt` admits an exemption for a commit in the project's
repository that the canonical branch does not contain. When the commit names an
authoring session, only that session's exemption is admitted and the refusal
names that session. When the commit names none, the exemption is admitted as
the caller's declaration and recorded with the declaring session, when one
resolves, and with the fact that the commit names no session; work neither
refuses it for that nor supplies an author. An exemption counts in coverage
derivation (`project/instrukt/spec/feature/workflow/integration-gate`), both for
an integration candidate and for an eligible pull-request head
(`project/instrukt/spec/feature/runner/pull-request-review`). When every commit
an eligible pull-request head adds to the canonical branch is covered and no
gate holds block it, work records a derived approval and publishes the
`instrukt/review` `success` commit status and approving pull-request review just
as for a covered candidate; an uncovered exemption alone gives a commit no
review status. The commit command
hands an author's no-review choice to this same admission once the commit
exists, as that caller's exemption; it is admitted, refused and recorded
exactly as `instrukt review exempt` would be, in the same store under the same
lock.

A derived approval is admitted only for a fetched integration head or eligible
pull-request head while the
canonical branch does not contain it, and only with the coverage finding it
rests on. Until GitHub shows it as the commit's review status an integration
candidate's derived approval stands only
while that finding does: workflow derives the candidate's coverage again on
each tick before anything of the approval is written
(`project/instrukt/spec/feature/workflow/integration-gate`).

| Workflow finds again | The derived approval GitHub does not show yet |
| --- | --- |
| Every commit covered | Is published, with the coverage of this finding. |
| A commit not covered | Is withdrawn. The tick records the withdrawal with the commit found uncovered, and the candidate carries no verdict. |
| Nothing, the repository being unable to answer | Stays recorded and unpublished in that tick. |

A derived approval that GitHub shows as the commit's status is withdrawn only
when workflow finds the candidate held by a revised change-requesting verdict
or an unsatisfied pull-request owner gate
(`project/instrukt/spec/feature/workflow/integration-gate`, A revised or
owner-gated head); work then records the withdrawal and publishes the matching
`failure` (for a revised change request) or `pending` (for an owner gate)
`instrukt/review` status over the earlier `success` status.

### Verdict publication

Evidence is recorded before anything of it is published, and recording does
not wait for GitHub. Publication is the tick's, on a computer the project is
admitted on for automatic review
(`project/instrukt/spec/feature/configuration/layered-configuration`), whether or not that project's todos module is on. It
publishes the current verdict of each commit this computer holds evidence for:
the current version of the head verdict that stands here, or its derived
approval. An uncovered exemption publishes nothing, a verdict this computer handed off
or set aside is not published from it, and a candidate's derived approval that GitHub
does not show yet is published only by a tick that found its coverage again
(Admission of review evidence).

A version is named by the digest of its report, and a derived approval by the
digest of its coverage. Each verdict also has its moment, which says when it
was decided and never when it was published. A head verdict is decided when
it is recorded, and decided again when an import keeps or makes it the
commit's verdict over another one. Its moment is later than the moment of the
verdict it was decided over.

| Decided by | The moment of the version |
| --- | --- |
| Its recording | The moment it was recorded. For a revision recorded at a moment that is not later than that of the version it replaces, the first moment after that one. |
| An import that keeps or makes its verdict the commit's and sets another one aside (Evidence when the serving computer changes) | Unchanged where it is already later than the moment of the current version of the verdict set aside. Otherwise the moment of the import, or the first moment after that other one where the import's is not later. |
| An import that brings the same version with a later moment | That later moment: the version was decided again where the file was written. |

The moments of a commit's head verdicts thus keep the order in which they
became current, across the versions of a verdict and across a verdict and one
an import set aside for it, whatever the clocks of the computers that held
them read. An import gives no version an earlier moment, moves the moment of
no other version and changes nothing else of one: when and where a version
was recorded stay with it, and `instrukt review show` gives both beside its
moment. A derived approval's moment is the moment the tick recorded the
coverage it is published with. The moment is kept with the verdict and
travels with it through an export and an import, and a publication carries
the moment its verdict has when it is written. The status carries the name
and the moment in its description, and the review carries both at the head of
its body, ahead of the report or the coverage.

| Destination | Owed while |
| --- | --- |
| The review status on the commit | GitHub has the commit in the project's repository, and the reviewer bot's newest status named `instrukt/review` on it does not have the current verdict's state together with its name and moment, or links no review although a pull request holds the reviewer bot's review of the current verdict. |
| A pull-request review on each eligible pull request whose current head is the commit | The runner observes that pull request eligible at that head, and the reviewer bot's latest review of exactly that commit on that pull request does not have the current verdict's native state together with its name and moment in the body. |

The status links the review. Its target address is the address GitHub gives
the reviewer bot's review that carries the current verdict, on the
lowest-numbered pull request that holds one. A tick writes a head verdict's
reviews before its status, so a commit that heads an eligible pull request
receives one status with the link. A status never waits for a review: while no
pull request holds one it is written without a link, and it is written once
more, with the link, when the first review of the current verdict exists. Of a
derived approval the status is written first, and a pull request receives its
review only once GitHub shows that status: nothing of a derived approval is on
GitHub before the status that admits its commit.

Each destination follows the current verdict. What a destination shows is the
reviewer bot's newest status on the commit and its latest review of the commit
on the pull request, never an earlier one. A revision is therefore published
over an earlier version of the same commit, also when it reverses it and when
it makes an earlier outcome current again: a verdict that returns after
another one was published is written as a new review. A verdict whose moment
an import moved is published again with that moment, over what GitHub shows
of it with the earlier one and over what it shows of the verdict set aside.
A status or a review
GitHub no longer shows is written again from the evidence; and a destination
whose latest already shows the current verdict is not written again, so a
publication repeated after an interruption leaves no duplicate. What GitHub
shows is recognised by the reviewer bot's verified identity. Nothing is
reviewed again to complete a publication.

When an approved head belongs to an owner-gated pull request
(`project/instrukt/spec/feature/work/review-conversation`, Owner gate and
Owner-review setting) and holds no owner approval in `review_owner_approvals`
(direct or carried), work still publishes the reviewer bot's pull-request
review showing its verdict, but withholds `success` on the commit's
`instrukt/review` status by publishing `pending` (carrying the verdict's name
and moment with an awaiting-owner-approval description) — including over a
`success` status published earlier before an owner became involved. Once an
owner approves that head or the reviewer carries an owner's approval to it, the
next publication pass publishes `success`. Likewise, when a candidate's derived
approval is withdrawn for a revised change request or an unsatisfied owner
gate, work publishes `failure` (carrying the revision-hold marker) or `pending`
(carrying the owner-gate hold marker) respectively on `instrukt/review` for the
candidate commit over the earlier `success` status.

Idempotent status matching checks the exact desired `(state, description
marker, target_url)` — including `pending` — so an already-current `pending` or
withdrawn-candidate status is not re-posted on later ticks; meanwhile,
recognition on a computer holding no local evidence continues to recognise only
`success` and `failure` statuses as verdicts (never treating `pending` as a
decided verdict).

Which commits are published follows from the evidence held, not from what the
runner observes: a commit that heads no pull request any more still receives
its status. Evidence of a commit GitHub does not have yet waits, and that is
no failure.

What a pull request receives follows the kind of verdict its head has.

| Verdict of the head | Pull-request review |
| --- | --- |
| Head verdict | Approving, or change-requesting, and carrying the report with its findings. A report longer than a review body holds is carried up to that length and marked as shortened; `instrukt review show` gives it whole. |
| Derived approval | Approving, carrying the coverage: every covering item with the reference to its evidence. No review of the candidate commit took place, and none is started for the pull request. |

A covering item is referenced by the evidence its producer keeps, as
workflow's finding names it.

| Covering item | Reference |
| --- | --- |
| A head approved by a head verdict | The commit, the reviewing session and the digest of the approving version's report. |
| A finalized commit approved in its todo's record | The todo, the build-review approval bound to that exact commit and its report's digest, and the todo's pull request when that approval was reflected there as a review (`project/instrukt/spec/feature/work/github-record`). |
| A reviewed preparation head approved in its todo's record | The todo, that approval bound to the exact commit and its report's digest (`project/instrukt/spec/feature/work/stamps`). No pull-request review exists for it and none is cited. |
| An exempted commit | The commit, the exemption's basis and who declared it. |
| A reproduced merge, documentation fold, revert or rendering of the repository's agent material | The commits it was reproduced from, named as reproduced. |

Every eligible pull request at a commit thus receives its own native review
from the commit's one verdict: the pull request a request was addressed to and
every other alike. One that becomes eligible at that head later is owed it
then, and so is one that was closed or made a draft before its review was
written and is eligible at the same head again.

Publication and recognition operate directly through `octocrab`. Publication
knows what it wrote from its own record: once GitHub accepts a status or a
review, work records what that destination now shows of which verdict (state,
name, moment and, for a status, the review it links) beside the commit's
evidence. A destination is owed, as the table above says, where the current
verdict differs from that record, and is written then without reading GitHub
first. Publication reads a destination, with conditional HTTP requests
(`If-None-Match`) backed by `state/instrukt.db`'s `request_validators` table,
only where it has no record of it, where a GitHub change naming the commit or
its pull request or the sweep reports that someone else changed it
(`project/instrukt/spec/feature/runner/event-activation`), or to settle a
write whose outcome it does not know. Nothing is recorded before GitHub
accepts a write, so publication keeps no pre-effect mirror
(`sdlc/policy/state-storage`). Transient GitHub errors log a warning and the
destination stays owed to the next round; permanent 4xx refusals on one
destination log a warning and proceed to other destinations. Rare
crash-window duplicates between GitHub accepting a write and its record are
tolerated. A destination becomes owed by a change in work's own record, such
as a verdict recorded or revised or an owner approval. It is then written at
the next round from the eligible pull requests the review pass last observed
(`project/instrukt/spec/feature/runner/pull-request-review`), without waiting
for a GitHub change or the sweep.

Cost under `sdlc/policy/outside-call-cost`:

- **Idle:** no call.
- **Per owed destination:** one charged write (a commit status or a review)
  and no read.
- **Per destination with no record, or that someone else changed:** one
  conditional read of its statuses or reviews.
- **At a sweep:** one conditional read per eligible head and pull request,
  charged only where it changed.
- **Growth:** linear in the eligible heads and pull requests.

A computer that holds no evidence for an eligible head recognises the verdict
the reviewer bot published last for that commit via those same conditional
`octocrab` reads, made at the sweep or when a GitHub change names the commit or
a pull request at it. On a non-sweep round, for any eligible head that no GitHub
change names, recognition reuses the cached `request_validators` responses
without issuing a GitHub request. In both cases, recognition returns recognised
commits in memory for that pass without persisting a separate local recognition
mirror, and observation skips review for those commits.

| Read | Counts when |
| --- | --- |
| The reviewer bot's newest `instrukt/review` status on the commit | Its state is success or failure and its description carries a verdict's name and moment. |
| The review that status links, read by its own address | Its author is the reviewer bot, it is a review of exactly that commit in the project's repository, its native state is approving or change-requesting, and its body carries a verdict's name and moment. |
| The reviewer bot's latest review of exactly that commit on each eligible pull request the runner observes at that head, which is the one GitHub lists last there | The same as for the linked review. |

The recognised verdict is the one decided last among those these reads give:
its state, its name and its moment. Which was decided last is read from the
moments the publications carry and from nothing else. The date GitHub gives a
status or a review is the date of that delivery: a verdict delivered again, to
a further pull request or as a status written once more, is dated anew and was
not decided again, so GitHub's dates order no two verdicts. Publications that
carry one name and one moment carry one verdict. Of two verdicts the one with
the later moment was decided last. Where two moments are equal and the names
differ, the verdict that reports failure or requests changes counts as the
later, and between two of one state the one whose name sorts last. The order
follows from what the publications carry alone, so every tick recognises the
same verdict, whichever pull requests received it and in whatever order.

The linked review is read where it was written, whatever became of its pull
request: one that was closed without merging still gives it. A head with a
recognised verdict carries the reviewer identity's verdict and is asked for no
review, also when the status alone carries it.

Recognition keeps the verdict's state, name and moment and, where a review
that counts carries that name and moment, that review's body. Each destination
then follows the recognised verdict as it follows a current one. The status is
owed while the reviewer bot's newest one does not show that state, name and
moment, or links no review although a review that counts carries them, and is
written with them, linking such a review. An eligible pull request at that
head whose latest review by the reviewer bot of the commit does not show them
is owed a review of that state carrying that body as it was read. What
recognition writes repeats a verdict and decides none: it carries the
recognised name and moment unchanged and is given no moment of its own, and
the date GitHub gives it is the date of its delivery. A publication that
stopped between a review and its status is completed this way, a further pull
request at the head receives the same verdict with the same findings, and no
destination is written with a verdict decided earlier than the last one these
reads give, however lately the earlier one was delivered. The commit is judged
once.

Where no review that counts carries the recognised name and moment, this
computer has no report to deliver. It writes no review, the pull requests keep
what they show beside the commit's status, and `instrukt review show` gives
the review as owed and not deliverable from this computer.

Recognition is no evidence: it earns no candidate coverage and admits no
revision. What it writes repeats the reviewer bot's own latest publication and
judges nothing. A status or a review that does not count recognises nothing,
and a head with none that counts is owed its review.

### Review evidence storage

All authoritative local review evidence lives in `state/instrukt.db` under
`state/writer.lock` using short WAL transactions (never held across Git, GitHub
or runtime I/O), and readers take no lock
(`project/instrukt/spec/feature/work/state-database`,
`sdlc/policy/state-storage`):

| Tables in `state/instrukt.db` | Holds |
| --- | --- |
| `review_settlements`, `review_versions` | Head verdicts recorded on or imported to this computer, each with its versions, reports, moments, and standing (`stands`, `handed_off`, or `set_aside`). |
| `review_exemptions` | Per-commit exemptions recorded by `instrukt review exempt` or `instrukt repo commit`. |
| `review_derived_approvals` | Derived approvals recorded by the tick or imported, together with any withdrawal (`withdrawn_at`, `uncovered`). |
| `review_gates`, `review_owner_approvals`, `review_pull_heads` | Authoritative pull-request owner-gate holds (`owner_asked` / `owner_involved`), owner approvals (native review, verbal approval on owner's own PR, or reviewer-carried approval), and unmerged pull-request-to-head associations, all exported and imported with review evidence (`project/instrukt/spec/feature/work/state-database`). |
| `github_surface_cursors` | External bookkeeping for monotonic GitHub comment/review surface cursors (disjoint `mention:…` and `review:…` scopes; not exported; rebuilt on conditional cold re-read). |

No `state/review.db`, `state/review-publication.db`, or dedicated `.lock` files
exist. Conditional ETag validators for GitHub publication and recognition reads
live in `state/instrukt.db`'s `request_validators` table and are pruned alongside
retired evidence history.

Evidence is current for as long as it can still admit something: a standing
head verdict while the canonical branch does not contain the commit; an
exemption while the canonical branch does not contain the commit and a branch
still reaches it; a derived approval while its candidate is the integration
head and it was not withdrawn. Everything else is history (replaced versions,
withdrawn derived approvals, handed-off or set-aside verdicts, merged-commit
evidence, unreachable exemptions) and is retired after the retention period.

### Evidence when the serving computer changes

Review evidence belongs to one computer's `state/instrukt.db`. GitHub carries
the two publications and no evidence, so review evidence reaches another
computer through `instrukt review export` and `instrukt review import` alone.

| Command | Contract |
| --- | --- |
| `instrukt review export --to <file>` | Writes one snapshot of the project's review evidence that stands on this computer: the current version of every head verdict that stands here, as it was recorded and with its moment; every current exemption; and every derived approval in `review_derived_approvals` that was not withdrawn; with what is not yet published and what concerns commits GitHub does not have. It reads and commits the hand-off in `state/instrukt.db` under `state/writer.lock`, so a recording command falls wholly before the snapshot or wholly after it. The file declares the digest of its content. It is complete on disk before the hand-off is committed, and with that commit the exported verdicts are handed off. |
| `instrukt review import <file>` | Takes in an export into `state/instrukt.db` under `state/writer.lock`, commit by commit. A file whose content does not match the digest it declares is refused whole. It removes nothing the importing computer holds. |
| `instrukt review import <file> --standing imported\|held` | The same, and states which verdict stands for every commit of which the file and this computer hold two different ones. |

A handed-off verdict is history on the exporting computer. That computer
publishes nothing further of it and admits no further version for its commit;
the refusal names the export and its door, which is recording on the computer
that imported the file, or importing here a file that carries the commit's
verdict. Evidence recorded after the snapshot is not part of it. A later
export carries what stands then: no verdict an earlier export handed off and
none an import set aside, so a file holds at most one verdict of a commit, the
one that stood where the file was written. From the hand-off until the file is
imported its verdicts stand on no computer. The file is imported on the
computer that serves next, or on the one that wrote it, where they stand
again.

An import takes the file's verdict of each commit and reads the verdict of
that commit that stands here.

| The file's verdict of a commit | This computer | Result |
| --- | --- | --- |
| Any | No verdict of the commit stands here: it holds none, or the one it holds was handed off | The file's verdict stands here. |
| The version that is current here: the same verdict with the same report digest | A verdict of the commit stands here | Nothing changes, except that the standing version takes the file's moment where that is the later one. |
| Another verdict or another report | A verdict of the commit stands here | Two verdicts of one commit. Without `--standing` the import is refused whole: nothing changes, and the refusal names every such commit and that option. With `--standing imported` the file's verdict stands here and the one held is set aside. With `--standing held` the one held keeps standing and the file's is set aside. |

An exemption or a derived approval in a file is added where none is held for
that commit; where one is held, nothing changes. A verdict and an exemption of
one commit never replace each other.

Which verdict stands is the importing operator's statement of which computer's
record the project was served from. Work chooses between no two reviews, and
no import changes a commit's current verdict without that statement. The
statement holds for the import it is made at. The same file imported again
with the same statement changes nothing further.

An import at which one verdict is set aside for another decides the commit's
verdict again. From that import on, the current version of the verdict that
stands here has a later moment than the current version of the one set aside
(Verdict publication). Both moments are read in the transaction that sets the
verdict aside: the file's from the file and the held one's from the evidence
store. Where the standing verdict's moment moved, its destinations are owed
with the new one, and what is published after the import is recognised ahead
of everything that was published of the verdict set aside, by this computer
and by one that holds no evidence. A standing verdict that already had the
later moment keeps it, and a destination that shows it is not written again.

A verdict that was set aside is kept as history: its versions and reports, its
reviewing session, where and when each was recorded, and the import and
statement that set it aside. `instrukt review show` gives it beside the one
that stands. It publishes nothing, earns no coverage, admits no revision and
is carried by no export.

Imported evidence is the importing computer's from then on. It keeps its
reviewing session and where and when it was recorded, counts like evidence
recorded there, and has every destination of its current verdicts outstanding
until GitHub is found to show them or they are written. Evidence of a commit
the importing repository does not hold is kept and is published once GitHub
has the commit.

Neither command needs the project to be opted in or waits for GitHub. Both
read and write Work's review tables (`review_settlements`, `review_versions`,
`review_exemptions`, and `review_derived_approvals`) in `state/instrukt.db`
under `state/writer.lock` in short WAL transactions.

A computer that starts serving a project without an import holds no evidence.
It recognises what the reviewer bot already published on eligible heads
(Verdict publication) and asks for every other owed head.

### Readiness for automatic review

An opted-in project needs two scoped installation credentials. No other
credential changes.

| Credential | Identity | Permissions | Used for |
| --- | --- | --- | --- |
| Review observation (`Operation::ReviewObserve`) | The project identity | Read access to pull requests and contents; write access to issues | The tick's pull-request listing, co-review observation (comments, reviews, edit history, collaborator permissions), and project-App fixed non-collaborator and screening replies on pull-request conversations (also covers `Operation::ReviewRead`). |
| Review publication (`Operation::ReviewPublish`) | The reviewer identity | Write access to pull requests, issues, and commit statuses | The review status, pull-request reviews, pull-request conversation and inline review-thread replies (`Operation::ReviewReply`), and the reads that recognise what GitHub already shows. |

Work verifies each by requesting the credential with exactly those
permissions. A missing installation or permission is an unmet finding naming
the App, the repository, the missing permission and the configuration repair
door. Verification writes no state. Where readiness is consulted belongs to
`project/instrukt/spec/feature/configuration/layered-configuration`. The credentials that observe CI and that reflect build
reviews are unchanged: a project that has not opted in needs none of these
permissions.

### Company repositories

Adding a company whose repository does not exist yet
(`project/instrukt/spec/feature/configuration/company-homes`, Generation)
needs one more credential of the project identity, under its installation on
the owning organisation:

| Credential | Identity | Permissions | Used for |
| --- | --- | --- | --- |
| Company repository creation | The project identity | Write access to repository administration | Creating the company's private repository, making its GitHub administrator an administrator of it and setting its default branch. |

Work verifies it by requesting the credential with exactly that permission
before anything is created. A missing installation on the organisation or a
missing permission refuses the addition, naming the App, the organisation,
the permission and the configuration repair door, and nothing is created. An
App is given access to each repository it creates, so the created repository
is in the project identity's installation from then on, whichever
repositories that installation selects. Whether a login is an organisation or
a personal account is read from what GitHub shows of it publicly and needs no
credential. Adding a company whose repository exists uses no credential of
the project identity: nothing on GitHub is changed.

Making the company's GitHub administrator an administrator of the repository
adds them with administrator permission. GitHub adds a member of the owning
organisation at once; anyone else receives an invitation from GitHub, and
holds administrator access once they accept it.

A company repository admitted for automatic review needs one more
credential for its knowledge proposals:

| Credential | Identity | Permissions | Used for |
| --- | --- | --- | --- |
| Proposal pull requests | The identity the `company-agent` role selects | Write access to pull requests, read access to contents | Opening a knowledge proposal's pull request. |

Work answers its readiness as it answers automatic review's, by requesting
the credential with exactly those permissions: met; unmet, a finding naming
the App, the repository, the missing permission and the configuration repair
door; or GitHub cannot be asked. It is a readiness of its own, apart from
automatic review's, and it is never the reviewer identity. Verification
writes no state. What an unmet or unaskable answer withholds is the runner's
(`project/instrukt/spec/feature/runner/pull-request-review`, Knowledge
proposals in a company home).

## Use cases

### UC-GA1: See bot authorship and receive an independent native review

```gherkin
Given a developer has configured distinct project, author and reviewer Apps
When an author role opens its implementation pull request and a reviewer role approves it
Then GitHub shows the author bot and the different reviewer bot
And issue and board maintenance shows the project bot
```

### UC-GA2: Recover reflected work written by the configured bots

### UC-GA3: See an automatic review's verdict where GitHub can enforce it

```gherkin
Given a developer's pull request head has been reviewed automatically
When the reviewer's verdict is published
Then the pull request shows the reviewer bot's approving or change-requesting review with its findings
And the reviewed commit carries the reviewer bot's matching success or failure review status
But a later head of that pull request carries no status from that verdict
```

## Known caveats

- GitHub App installation/permission availability and provider artifact/board
  capabilities still bound remote work; token issuance supplies no missing API.
- Human approval attribution remains the approvals contract. App configuration
  does not grant a bot permission to speak for an authorized human.

- Review evidence exists only on the computer that recorded or imported it. A
  computer that is lost, or loses its home, without an export takes with it
  what it had not published: the computer that serves next has an owed head
  reviewed again, an exemption has to be recorded again, and an approval
  GitHub already shows stays the newest it shows although a later needs-work
  version existed.
- Evidence recorded on a computer the project is not admitted on is published
  by no one until that computer is admitted or the evidence is exported and
  imported where the project is served.
- A head verdict's report is published on every pull request its commit heads
  and is readable by everyone who can read the repository.
- A review status GitHub no longer shows is written again by the computer that
  holds the commit's evidence. A computer that holds none cannot restore it.
- A verdict recognised as already published is no evidence, and the head earns
  no candidate coverage on a computer that holds none. Recognition reads the
  reviewer bot's newest status, the review it links and the reviews on the
  pull requests observed at the head. A review on a pull request that is
  closed and that the status does not link is found by no read, so a later
  verdict that reached GitHub only there is not recognised.
- A verdict that the status alone carries is recognised without its report, as
  for a head reviewed before any eligible pull request had it. A computer
  without the evidence does not have the head reviewed again and writes no
  review for it: its pull requests show the commit's status and no findings
  until the evidence is imported.
- Recognition orders published verdicts by the moments they carry. Within one
  verdict that is the order of its versions, and between a verdict and one an
  import set aside for it that is the choice. Two verdicts that neither a
  revision nor an import put in order, two verdicts of one commit that no
  import has met together or a head verdict and a derived approval, carry
  moments read from the clocks of the computers that recorded them, and their
  order is as true as those clocks agree. Of two verdicts of one moment the
  order is not known, and the refusing one is taken as the later.
- A choice between two verdicts reaches GitHub with the publications that
  follow the import. Until the importing computer has written them, GitHub
  orders the two as before the import, and a computer that is lost in between
  takes the choice with it. The choice is kept with the verdict that was set
  aside and travels in no export: another computer that meets the two states
  it for itself.
- An export file is the only copy of its verdicts that can stand anywhere.
  A file lost before it is imported leaves them handed off on the computer
  that wrote it, where `instrukt review show` gives them for the retention
  period. The computer that serves next recognises what was published of them
  and has every other owed head reviewed again.
- Work keeps no account of where a handed-off verdict went. An earlier file
  imported on a computer that has since handed the commit's verdict on makes
  the file's version stand there, beside whatever stands where the verdict
  was handed to. Which file is the latest is the importing operator's
  knowledge. The two are met as two verdicts of one commit when a file of one
  computer reaches the other.
- A handed-off verdict is kept for the retention period. After it the
  exporting computer holds nothing of the commit and admits a verdict for it
  as for any commit that has none.
- A derived approval is derived again until GitHub shows it as the commit's
  status. A covering head's verdict that changes after the derivation of the
  tick that publishes it, or after the status is shown, withdraws nothing: the
  candidate keeps its approving status.
- A withdrawal of a derived approval, with the commit found uncovered, is
  given by `instrukt review show` on the computer whose tick recorded it and
  for the retention period. No later derivation gives it again, and it is in
  no export: a computer that serves next derives the candidate's coverage for
  itself and holds no account of an earlier withdrawal.
- While a candidate's needs-work verdict is admitted and its failure status
  not yet published, GitHub still shows the earlier approving status and would
  accept the push; the candidate's failed result is what holds it back
  (`project/instrukt/spec/feature/workflow/integration-gate`).
- A verdict whose pinned base does not lie on the canonical branch covers
  nothing on the canonical branch.
- Work verifies a reviewer's independence only against the sessions the
  reviewed commits name. For a commit that names none it verifies nothing about
  its author.

## See Also

- [project/instrukt/spec/domain/work](../../domain/work.md)
- [project/instrukt/spec/feature/configuration/roles-and-capabilities](../configuration/roles-and-capabilities.md)
- [project/instrukt/spec/feature/configuration/configuration-skill](../configuration/configuration-skill.md)
- [project/instrukt/spec/feature/configuration/owned-files](../configuration/owned-files.md)
- [project/instrukt/spec/feature/work/github-record](github-record.md)
- [project/instrukt/spec/feature/repository/attributed-commit](../repository/attributed-commit.md)
- [general/concept/lineage-vs-authorship](../../../../domain/general/concept/lineage-vs-authorship.md)
- https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-an-installation-access-token-for-a-github-app
- https://github.com/actions/create-github-app-token — GitHub's reference token issuance and bot commit-author example.

- https://docs.github.com/en/rest/commits/statuses — the newest-first listing, and the description and target address a status carries.
- https://docs.github.com/en/rest/pulls/reviews — the listing in submission order, a review read by its own address, and the submission date GitHub sets at each delivery, which no request can set.
