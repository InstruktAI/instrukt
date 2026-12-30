---
description: The standing integrator verifies an exact candidate before advancing the canonical branch and restores a failing canonical branch before repairing its cause.
---
# Integration Gate — Spec

## What it is

A developer's finalized work reaches the canonical branch through a verified
integration candidate. The standing integrator owns candidate composition,
failure interpretation, promotion and recovery. GitHub supplies CI results
and branch protection; the integrator supplies the decisions. instrukt
itself never moves the canonical branch: it wakes the integrator with each
exact candidate and that candidate's own result, and keeps review verdicts
readable. Promotion, failure judgment, revert-first recovery and separate
repair are the integrator's obligations under its procedure, guarded by
branch protection.

## Canonical fields

### Candidate and verification

The finalized candidate is the workspace commit identified by the exact-SHA
approval, verification disposition and `--finalize-ready` stamp defined in
`project/instrukt/spec/feature/workflow/delivery-cycle`.

<!-- planned-change:release-through-shared-workflow -->
In ordinary project repositories (never in a company home, where only an
admitted proposal handed off via `runner.proposal_approved` enters automated
review and integration under `project/instrukt/spec/domain/company`),
submitted ad-hoc worktree heads (`runner.worktree_submitted`,
`project/instrukt/spec/feature/runner/worktree-submission`) also enter the
standing integrator's candidate composition alongside finalized todo commits,
naming the exact submitted commit and branch. They remain subject to the same
review-coverage, CI, and canonical-branch admission rules below: submitting a
worktree wakes the integrator and grants no bypass of independent review
coverage, required checks, or company-home proposal admission.
<!-- change:release-through-shared-workflow -->
In ordinary project repositories (never in a company home, where only an
admitted proposal handed off via `runner.proposal_approved` enters automated
review and integration under `project/instrukt/spec/domain/company`),
submitted ad-hoc worktree heads (`runner.worktree_submitted`,
`project/instrukt/spec/feature/runner/worktree-submission`) and watched remote
integration branches (`runner.branch_submitted`,
`project/instrukt/spec/feature/runner/event-activation`) also enter the
standing integrator's candidate composition alongside finalized todo commits,
naming the exact submitted commit and ref. They remain subject to the same
review-coverage, CI, and canonical-branch admission rules below: submitting a
worktree or pushing a watched integration branch wakes the integrator and
grants no bypass of independent review coverage, required checks, or
company-home proposal admission. An automated branch commit carries no
authoring session, so it owes independent review without exemption and is
composed alone as a direct child of canonical main (never rebased or merged
onto later commits).
<!-- /planned-change:release-through-shared-workflow -->

The active candidate is the fetched `origin/integrate` head while it is not
already contained in remote canonical main. An absent integrate ref or a head
already contained in remote main means no candidate is pending. A failed or
unverified candidate remains active until the integrator promotes it or
replaces it with a repaired candidate. Candidate observation uses these refs,
not a separate candidate registry.

The integrator starts CI through the project's configured trigger. Publishing
the candidate ref alone does not imply a run: a project whose candidate checks
require a pull request needs a PR with that exact head against its canonical
branch. The PR's source branch may differ from `integrate`; the observed ref
and the PR must identify the same candidate commit. The runner reads the active integrate
candidate’s GitHub CI status as its candidate CI source reads it
(`project/instrukt/spec/feature/runner/event-activation`, Sources and
reactions) and emits
`runner.ci_completed`. That event wakes the standing integrator and identifies
the candidate commit and check outcome. Promotion applies to
exactly the verified commit; a different commit does not inherit that result.

Checks belong to a commit, not to the pull request that started them. A
finalized commit that is already a fast-forward of remote canonical main, needs
no documentation fold or merge, and already carries every required green check
is a verified candidate. Publishing it to `origin/integrate` has the runner
judge those results and its review coverage as for any candidate, and it needs
no pull request of its own. A check that reported under a name the canonical
branch does not require, as this repository's checks on a todo's own pull
request do (`project/instrukt/policy/testing`), leaves the requirement open.

The candidate's own statuses and check runs are judged against the checks
GitHub requires on the canonical branch. A required result belongs to that
exact candidate and, where GitHub specifies a source, to that source.
A check on the canonical head cannot satisfy a candidate requirement.

- **Red** follows any failed status or check run, even while another result
  is missing.
- **Green** requires at least one CI result, successful statuses and all
  check runs completed with success, neutral or skipped conclusions. Every
  required CI check needs a successful status or a successful or neutral
  run. A skipped run supplies no evidence that a required check ran.
- **Pending** covers unfinished checks, missing required results and
  requirements that cannot be established. None of these completes CI.
- **`no_ci`** applies only under Project without CI below.

On projects with automatic review, the reviewer bot's review status belongs
to the review gate even when the canonical branch requires it. That status
alone leaves the project eligible for `no_ci`. The candidate still waits
for review. The first applicable row decides its result from work's answer
(`project/instrukt/spec/feature/work/github-apps`, Admission of review
evidence) and the review status on that commit.

| Work's answer on the candidate commit, and its review status | The candidate's result |
| --- | --- |
| The commit's current verdict with work is needs work, or the candidate is held by a revised change request | `failure`, whatever review status the commit still carries. |
| The candidate is held by an owner gate, or the commit carries no review status or a `pending` review status | Pending. |
| The review status is a failure | `failure`. |
| The review status is `success` | The CI result. |

On a project that has **not** opted in to `review.automatic`, candidate
gate-hold evaluation still runs locally from `state/instrukt.db` and git
whenever an active integration candidate exists (without requiring an
`instrukt/review` commit status, automatic-review readiness, or GitHub API
calls): a candidate held by a revised change request yields `failure`, a
candidate held by an unsatisfied pull-request owner gate stays pending, and any
other candidate takes its CI result unchanged.

A status the reviewer bot published for an earlier version of the verdict
therefore completes no result that the current verdict withholds. From the
tick that finds needs work current, the result is a failure, before GitHub
shows the failure status. A result that was reported complete before the
verdict changed is held as A revised or owner-gated head states. On a project
that has not opted in, classification reads every status and check run as
before, a review status published earlier included.

CI evidence applies to the exact commit reported in the result.

### Review coverage of a candidate

On a project that opted in to automatic review, each tick that observes an
active candidate with no verdict of its own and no review request selected
or handed over derives whether the content the candidate adds to the canonical branch is
covered. The same coverage derivation and gate-hold check also evaluate eligible
pull-request heads carrying no verdict (`project/instrukt/spec/feature/runner/pull-request-review`),
recording and publishing a derived approval when every added commit is covered
without gate holds (and falling through to normal pull-request review without
emitting candidate holds or author asks when uncovered). A candidate whose derived approval GitHub does not show yet as its
review status is derived again in the same way on each tick, before anything
of that approval is published. A verdict the candidate commit already holds, as when it was reviewed
as a pull request's head, is its verdict here as well when work recorded it
as covering the canonical branch
(`project/instrukt/spec/feature/work/github-apps`, Admission of review
evidence, Range). Coverage applies the
review-currency derivation of
`project/instrukt/spec/feature/workflow/artifact-currency` to the candidate: it
takes every commit the candidate contains and the canonical branch does not,
whichever parent brought it in, and each of them must be one of these.

| Commit the candidate adds | Covered when | Evidence |
| --- | --- | --- |
| Part of an approved head | The candidate contains a head that holds a current independent approval of everything it adds to the canonical branch, and the commit is that head or one it contains. A head that merely contains an approved commit is not an approved head. | An independent approval bound to that exact commit in a todo's record: a finalized commit's build-review approval (`project/instrukt/spec/feature/workflow/delivery-cycle`), or the approval of a reviewed preparation head with its report, which the record keeps readable (`project/instrukt/spec/feature/work/stamps`, Historical preparation-head stamps). For any other head, work's current evidence for that commit is an approving head verdict that covers the canonical branch (`project/instrukt/spec/feature/work/github-apps`). |
| A merge git reproduces | Its tree is what git's own merge of its parents produces. | Reproduced from its parents. |
| A documentation fold | Its tree is what folding one delivery's pending documentation produces from its parent's tree, and that delivery's approved head is incorporated below it in this candidate. | The fold reproduced for that delivery (`project/instrukt/spec/feature/docs/pending-documentation`, Delivery fold). |
| A revert of the failing delivery | The canonical head the candidate is based on is one the runner observed red, and the commit undoes only what that head's own promotion added: its tree is what git's own revert of one commit that promotion added produces from its parent's tree, or it is exactly the tree the canonical branch had before that promotion. | The runner's red observation of that head; work's evidence of that head as a candidate, which names the canonical head it was promoted from; the revert reproduced. |
| A rendering of the repository's agent material | In a company home, its tree is what rendering the repository's agent material from its parent's tree produces. | The rendering reproduced from its parent by publication's one rendering operation (`project/instrukt/spec/domain/publication`). |
| A commit its author exempted | Work holds an exemption for it. | Work's exemption record (`project/instrukt/spec/feature/work/github-apps`). |

Approval of a head that is not a todo's is work's answer on that commit's
current evidence and nothing else
(`project/instrukt/spec/feature/work/github-apps`, Review evidence). The review
status a commit carries on GitHub is no input to coverage, and neither is a
verdict work only recognised as published. When the head was reviewed decides
nothing: a review that finished before its head was incorporated, or before
the project opted in, covers the head once work holds its verdict. The approval
is of that exact commit, and anything the candidate adds beyond it is judged by
its own row.

An approval in a todo's record covers the exact commit it names and no other:
a head that changed after its approval, and one whose approval a later verdict
replaced, is not an approved head.

The commits a red head's promotion added are the first-parent commits after
the canonical head it was promoted from, up to that head. Where work holds no
evidence of the red head as a candidate, that extent is not known and no
commit is covered as a revert. A revert that reaches further back than that
promotion, or a tree some earlier point of the canonical branch once had,
removes deliveries the red observation says nothing about and is not covered
this way.

| Finding | What follows |
| --- | --- |
| Every commit is covered | Work records a derived approval with the canonical head and every covering item, each named with the kind of evidence it rests on and where that evidence is kept, and publishes it (`project/instrukt/spec/feature/work/github-apps`). A derived approval recorded earlier that GitHub does not show yet is published with this finding's coverage. The candidate owes no review, and a request for it that is still queued ends. |
| A commit is not covered | The candidate is held. A derived approval recorded earlier that GitHub does not show yet is withdrawn through work and publishes nothing. Each commit not covered whose authoring session can decide is asked of that session once: ask for the independent review of its head, or record why it owes none (`general/policy/commits`). The integrator is told once that the candidate is held, for which commits and whose decisions. While the runtime cannot be asked, nothing is asked or started on that account; the ask is retried and the runtime's state reported (`project/instrukt/design/architecture/outside-gate`). A commit that names no authoring session, or one the runtime answers it does not hold or holds archived or deleted, has no author of ours who can decide. Only when no commit left uncovered has an author of ours who can decide does the runner ask for an independent review of the exact candidate (`project/instrukt/spec/feature/runner/pull-request-review`, Candidate requests), and that review's verdict is the candidate's review status. |
| The repository cannot answer | Nothing is recorded, withdrawn, published or asked; the next tick derives again. |

A derived approval thus reaches GitHub only from a finding of the tick that
publishes it: a covering head whose approval a needs-work version replaced
gives the candidate no first approving status. Once GitHub shows the status,
a later version of a covering head holds the candidate as A revised or
owner-gated head states.

A candidate is never approved on its covered part alone, and a different
candidate commit is derived afresh. Whether a commit owes review stays its
author's decision under `general/policy/commits`: a reviewed head and an
exemption are that decision on record. A commit that carries neither goes back
to its author, so nothing reaches the canonical branch because its author
forgot to decide, and while an author of ours can decide, no review of it
starts that the author did not ask for.

Reproduction compares trees and judges no content
(`general/principle/intelligence-boundaries`): a commit either equals what
instrukt computes from its parents or it is not covered by reproduction.

### A revised or owner-gated head

A commit the canonical branch does not contain is held back while either of
these stands
(`project/instrukt/spec/feature/work/review-conversation`):

| Cause | Released when the candidate contains |
| --- | --- |
| Its current verdict is a change request a revision recorded (Revision of the verdict). | A later head that contains the commit and was approved after the revision. |
| A pull request that adds it is owner-gated (Owner gate). | A head of that pull request that contains the commit and that an owner approved, or to which the reviewer carried an owner's approval. |

No candidate that adds a held-back commit is promoted, whatever else in Review
coverage of a candidate covers it, an exemption or a review of the candidate
included. This holds also when the candidate's result was already reported
complete or its derived approval already shows on GitHub. The integrator is
told once that the candidate is held, for which commit and for which cause.
Neither cause asks the commit's author to decide or starts a review of the
candidate: a revision's findings reach the author as its verdict's owner
publishes them, and a todo's work returns to address them under
`project/instrukt/spec/feature/workflow/delivery-cycle`; an owner-gated commit
waits for an owner. A commit that reaches a candidate through no pull request is
never owner-gated, and the owner-review setting changes nothing else in this
gate.

Candidate gate-hold derivation evaluates every commit added by the active
candidate (`commits(candidate) \ commits(origin/<default>)`) locally before
short-circuiting on a settled derived approval or checking coverage rows:

- **Owner-gate commit ancestry and release:** for every active owner-gated pull
  request `P` (recorded in `review_gates` or governed by project
  `review.owner_approval: true`), workflow expands every unmerged recorded head
  `H` of `P` in authoritative `review_pull_heads` into its added commit set
  `commits(H) \ commits(origin/<default>)` (failing closed as `CannotAnswer` if
  git cannot resolve `H`). Every candidate-added commit `c` in that set is held
  by `OwnerGate(P, c)` unless the candidate contains a head `H_ok` recorded in
  `review_owner_approvals` for `(project, P)` such that `H_ok` is an ancestor
  of or equal to the candidate and `c` is an ancestor of or equal to `H_ok`.
- **Revised change-request release:** every candidate-added commit `c` whose
  current verdict is a revised change request (on a head verdict or a todo
  `build_review` stamp) is held by `RevisedChangesRequested(c)` unless the
  candidate contains a later head `H_later` (`c` is a strict ancestor of
  `H_later`) holding a current independent approving verdict recorded strictly
  after the revision.
- **Independent of `review.automatic`:** both hold checks run locally on every
  project with an active `origin/integrate` candidate (whether `review.automatic`
  is on or off); uncovered-commit derivation, author asks, and candidate
  reviews remain scoped to projects opted in to `review.automatic`.

### Canonical-branch guard

For a project with CI, GitHub branch protection requires the applicable green
status checks on the candidate commit before a push can advance the canonical
branch. A missing or failing required result supplies no admission. This is
an integrity guard in addition to the integrator's judgment.

Where the repository owner also requires the review status from the reviewer
bot, the same push needs that status on the candidate commit. Requiring it is
the owner's administration act
(`project/instrukt/spec/feature/runner/pull-request-review`).

GitHub checks the status the commit carries, which is the last verdict the
reviewer bot published. After a needs-work version was admitted and until its
failure status is published, an approving status published before still
satisfies this guard, and GitHub would accept the push. What holds the
candidate back in that interval is its result, which is a failure once needs
work is current (Candidate and verification); the status changes only when
the current verdict is published
(`project/instrukt/spec/feature/work/github-apps`, Admission of review
evidence).

The canonical-branch push promotes the exact candidate without creating an
untested merge commit. That push is also the publication boundary observed by
the enabled code-graph capability; this context neither generates a graph nor
uses graph freshness as an integration check.

### Project without CI

A candidate with nothing reported qualifies for `no_ci` only when the
canonical branch requires no CI checks and its head carries no CI status or
check run. Otherwise the candidate waits for its own results.

A `no_ci` result identifies the exact candidate and the absence of CI
evidence. Local verification outcomes apply to the commit tested.

### A company home's candidate

A company candidate's source model, entrypoint rendering and reproduction use
the ordinary company model supplied by publication
(`project/instrukt/spec/feature/publication/domain-plugin`).

Every company candidate carries the root `AGENTS.md` rendered only from its
company-owned ordinary project sources. Company-base is not included in local
candidate entrypoints or their reproduction. The integrator renders and checks that
entrypoint before candidate verification. Skills and catalog publication remain
the reviewed CI writer's responsibility under `general/policy/commits`; the
integrator neither renders nor requires a new skill rendering in its candidate.

A refused or non-reproducible entrypoint leaves the candidate unpromoted under
the existing remediation routes. For a company home without CI,
`instrukt docs render --check` on the exact candidate supplies the local
rendering evidence. Exact-head independent review and candidate gates apply
uniformly to every company proposal arriving through `runner.proposal_approved`
— whether from a recorded local proposal or a trusted human pull request
(`project/instrukt/spec/domain/company`,
`project/instrukt/spec/feature/runner/pull-request-review`). The standing
integrator remains the sole writer of the company's canonical branch,
composing the approved head, rendering and checking root `AGENTS.md`,
verifying CI or the local check, and fast-forwarding the canonical branch;
instrukt itself never moves the canonical branch directly. Proposal admission
is the company context's answer (`project/instrukt/spec/domain/company`),
including its explicit root rendered entrypoint case; changing company source
format adds no proposal authority. The commit that carries the rendering is
covered by reproduction (Review coverage of a candidate) and owes no review of
its own, as a mechanical change owes none (`general/policy/commits`).

### Recovery of a red canonical branch

If the canonical branch becomes red despite admission, the integrator reverts
the offending delivery first. The revert passes through `integrate` like
any change to main; its CI is the fast path back. It restores the usable shared baseline before
repairing the cause in a separate todo, and keeps subsequent deliveries from
building on the known-red baseline. The integrator judges whether the failure
warrants a bug, deduplicates against existing work and files it once when
warranted; the runner never turns every red check into a bug automatically.

On a project that requires the review status, a candidate that reverts the
failing delivery of a red canonical head is covered by reproduction and carries
the status without waiting for a review (Review coverage of a candidate). Which
delivery to revert remains the integrator's judgment; a recovery that removes
more than the red head's own promotion added is not covered by reproduction,
and the integrator, as its author, decides whether it owes review like the
author of any other commit.

When the integrator cannot restore the baseline, the condition is an anomaly
that can require notification. Ordinary approval and new-intent requests
remain in the responsible agent's thread. The runner owns whether and how an
anomaly is notified; the integration gate reports the unresolved failure.

### Dependency updates

`runner.dependency_update_waiting` (and legacy `runner.dependency_failing`
during fleet rollout) reaches the standing integrator through the same event
path as `runner.main_failing`, naming the dependency branch, commit, optional
pull request, reason (`failing`, `held`, or `stalled`), and any failed check
runs or commit statuses. Observation is owned by
`project/instrukt/spec/feature/runner/event-activation`; this context owns the
settlement. The integrator inspects the open dependency set together, routes
specialized groups declared in `project/<slug>/spec/dependency-update-focus` to
their project procedures, clears shared root causes first, evaluates resolved
dependency diffs beyond passing checks, settles each update (merging with
independent review, repairing/replacing within bounded scope, filing or reusing
a todo and closing the pull request, or closing with reason), and leaves
healthy non-breaking updates for the bot to automerge. Dependency-branch
failures do not imply red main or trigger a revert of main.

### Mechanical canonical-checkout synchronization

On each tick, before dispatch, the runner observes remote main with Git and
fetches the observed commits without a GitHub API call. When remote main is
ahead, it fast-forwards the clean project checkout's local main to that exact
commit with `git merge --ff-only --no-overwrite-ignore`. The existing post-merge
hook publishes documentation and, whenever `modules.todos` is enabled
(blueprint implicitly active), hands the revision to blueprint. This runs for
considered projects whenever `modules.todos` is enabled or the host has
`runner.runtime` configured. Equal heads require no merge. Dirty checkouts, a
checkout on another branch, non-fast-forward history and remote observation
defects are preserved untouched — no checkout is forced, switched, stashed or
discarded — and persistent obstructions wake the project's standing integrator
through `project/instrukt/spec/feature/runner/maintenance-attention`. A later
tick retries. Routine synchronization stays with the runner; the integrator
promotes remote main and clears only provably zero-loss checkout obstructions,
preserving unique work for the host operator.

`runner.main_failing` wakes the integrator for revert-first recovery. The
existing recovery obligation keeps subsequent deliveries from building on the
known-red baseline; work-dispatch defines no outstanding-event admission check
or automatic hold. Mechanical synchronization and new phase-base fetching add
no red-main hold and do not interpret the event as a second gate.

## Use cases

### UC-IG1: A developer's integrator learns each candidate's own verification result

```gherkin
Given a developer has finalized work ready for integration
When the work is finalized
Then the integrator is woken to integrate it
When its candidate's CI completes
Then the integrator is woken with that exact candidate and its result
And while the candidate's CI is still running, nobody is woken for it
When a red candidate is replaced by a repaired one
Then the integrator is woken with the repaired candidate's own result
But when the project has no CI
Then the integrator is woken with the exact candidate and told the project has no CI
```
### UC-IG2: A revert is verified as its own candidate

```gherkin
Given a developer's project verifies its canonical branch with CI
When the CI of the canonical branch's latest commit reports a failure
Then the integrator is woken with that exact commit and its failure
When a revert of the failing delivery is pushed for integration
Then the integrator is woken with the revert's own verification result
And the failing result of the reverted delivery is never reported for the revert
```

### UC-IG3: Discover direct-main commits (retired)

Retired: main has a single writer and no direct-main authoring pickup.

### UC-IG4: Read contracts another computer has integrated

```gherkin
Given another computer's integrator has pushed reviewed and verified documentation to canonical main
And this computer's published project checkout still has the previous main
When this computer's runner ticks
Then it fetches and fast-forwards the clean canonical checkout
And the post-merge hook publishes the new documentation for this computer's agents
But a dirty checkout or non-fast-forward history is reported and preserved for retry
```

### UC-IG5: Build after preparation contracts are published (retired)

Repository todos share one `<slug>/work` worktree.

### UC-IG6: A developer gets open dependency updates settled without watching every bot PR

```gherkin
Given a developer has open dependency-update waiting evidence (`failing`, `held`, or `stalled`) for their integrator
When their integrator settles the open dependency updates
Then it routes focus-declared groups to their project procedure, clears shared causes, merges sound held updates or bounded repairs with independent review, and files or reuses a todo for larger work while leaving healthy non-breaking updates to automerge
```

### UC-IG7: A developer's agent decides whether its commit owes review

```gherkin
Given a developer's project has opted in to automatic review
And their agent committed a change it judged to owe no review and declared why when committing
And every other commit integrated with it has an agent of theirs that can decide for it
When the change reaches integration
Then it is integrated without a review being started for it
But when a commit reaches integration with neither a review nor a declared decision
Then it is held back and the agent that authored it is asked to decide
And no automatic review starts while that agent can still decide
```

### UC-IG8: A developer's revised review keeps a commit off the canonical branch

```gherkin
Given a developer's commit was approved by its reviewer and is part of an integration candidate the canonical branch does not contain
When co-review on its pull request revises its verdict to a change request
Then the candidate does not reach the canonical branch, also when its result was already reported complete
And the integrator is told the candidate is held
But when a later head that contains the commit is approved after the revision
Then a candidate containing that head is judged by its coverage as before
```

### UC-IG9: A developer's integrator waits for missing required checks

```gherkin
Given a developer's canonical branch requires CI checks
And only unrelated checks have run on the integration candidate
When all those checks pass
Then the developer's integrator receives no CI completion for that candidate
```

## Known caveats

- When the canonical branch requires no CI checks and its head has none,
  a candidate introducing CI can be judged `no_ci` before its checks report.
  Local verification applies in that case. Once CI reports on the canonical
  branch, a red result is reported as a failing canonical branch
  (`runner.main_failing`).

## See Also

- [general/principle/trust-and-guardrails](../../../../domain/general/principle/trust-and-guardrails.md) — admission protects the shared work object.
- [general/principle/intelligence-boundaries](../../../../domain/general/principle/intelligence-boundaries.md) — the integrator interprets failures and selects remediation.
- [project/instrukt/spec/domain/workflow](../../domain/workflow.md)
