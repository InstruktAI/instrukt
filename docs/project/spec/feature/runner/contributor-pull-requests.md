---
description: Pull requests from forks or outside a project's trusted authors are checked mechanically, screened and assessed without tools, put to a project owner, and turned into an ordinary todo only on explicit adoption.
delivered_by:
  - external-pr-intake
---
# Contributor Pull Requests — Spec

## What it is

Outside pull requests — proposals opened from a fork or by an author outside a
project's trusted authors — cannot enter automatic pull-request review
(`project/instrukt/spec/feature/runner/pull-request-review`), because untrusted
text and code carry prompt-injection and local-execution risk
(`system/principle/security-under-compromise`). Contributor pull-request intake
handles them in bounded, staged steps before any tool-capable agent, project
secret, or local build touches their content:

1. **Model-free mechanical checks** enforce the structural outside-contribution
   bar as a required pull-request check (`instrukt/contributor-bar`) and reject
   non-conforming heads with actionable failure details before any model is
   called.
2. **Untrusted-text screening** flags obvious prompt injection on passing heads
   without granting trust (`project/instrukt/spec/feature/screening/untrusted-text-screening`).
3. **Tool-less assessment** uses a single capability-free model call
   (`project/instrukt/spec/feature/screening/capability-free-calls`) to prepare
   private advisory context for a project owner.
4. **Owner decision** puts a reference-only alert (exact head commit, screening
   flag, recommendation, and original pull-request link) to a project owner,
   who inspects the private advice and decides by reading the original pull
   request.
5. **Adoption into a todo** turns an adopted head commit into an ordinary
   tracked `change` todo whose initial worktree starts at that exact decided
   head (preserving contributor authorship) while its review base stays at the
   canonical merge base preceding the contribution, so the standard lifecycle
   delivers the change without merging the outside pull request directly.

What bounds the risk is that nothing before explicit owner adoption has tools,
project credentials, or local execution, that an owner decides by reading the
original pull request, and that adoption admits only the exact head commit the
owner decided on (`system/principle/security-under-compromise`). Screening and
tool-less assessment are advisory aids, never safety gates.

## Canonical fields

### Activation

Contributor pull-request intake is opt-in per project via
`review.contributor_intake: true` in the project layer (default `false`;
`project/instrukt/spec/feature/configuration/layered-configuration`), requiring
`review.automatic: true` and `modules.todos: true`. A project where
`review.contributor_intake` is off observes no outside pull requests, posts no
contributor-bar checks or comments, and closes nothing.

On opted-in projects, trusted and candidate heads that receive an approving
`instrukt/review` status also receive `instrukt/contributor-bar: success`
("Not an outside contribution") so branch protection requiring
`instrukt/contributor-bar` never blocks ordinary deliveries.

### Eligibility

In an opted-in project, open pull requests from the runner's shared conditional
listing (`project/instrukt/spec/feature/runner/pull-request-review`,
Observation) are partitioned before fork inspection so excluded pull requests
never leak into intake:

- Excluded from both automatic review and contributor intake: drafts,
  unreadable metadata (including deleted forks with missing `head.repo`),
  todo-owned pull requests (`project/instrukt/spec/feature/work/github-record`),
  already-adopted outside pull requests, pull requests opened by the reviewer
  identity's own bot, and pull requests opened by recognized automated
  dependency-update bots (identified by bot identity, never branch name).
- Trusted pull requests (in-repo head branch and trusted human or configured
  App bot author) enter automatic pull-request review.
- All remaining open, ready pull requests (fork head branch or author outside
  trusted authors) enter contributor pull-request intake.

Contributors without write access reach no agent through pull-request comments;
they respond to mechanical check findings by updating the pull-request
description or pushing a new head. Before adoption, each `(head_sha,
proposal_digest)` snapshot is processed at most once; editing the description
or pushing a new commit changes the snapshot and re-runs Stage 1. Once an
outside pull request is adopted, it leaves contributor intake permanently:
later pushes to the contributor's fork reach nothing — no checks, no screening,
no assessment, no owner escalation, and no second adoption.

### Stage 1 — Model-free mechanical checks

Before any model call, the current head is evaluated purely mechanically from
GitHub API data (zero local checkout or fork fetch) and reported through the
reviewer-App commit status `instrukt/contributor-bar`:

| Check | Requirement |
| --- | --- |
| Required PR-template headings | Every required heading from the project's committed pull-request template (`.github/pull_request_template.md`) is present and filled with non-empty prose outside HTML comments. A bare linked issue does not substitute for a filled description. |
| Size limit | At most 500 changed lines (`additions + deletions`, inclusive), at most 20 changed files (inclusive), and at most 256 KiB UTF-8 total canonical proposal payload. |
| Protected files | Modifies no workflow files (`.github/workflows/**`) and no generated agent entry points (`AGENTS.md`, `AGENTS.override.md`, `CLAUDE.md`, `GEMINI.md`, `.github/copilot-instructions.md`), checking both old and new paths on renames. |
| Hidden or direction-changing Unicode | The title, description, file paths, and diff text contain no invisible format/tag characters or bidirectional override characters. |
| Provider completeness | GitHub returned every changed file and diff patch; omitted binary/oversized patches or truncated listings fail closed as incomplete rather than passing. |

A head that fails any mechanical check or is incomplete fails
`instrukt/contributor-bar`, posts or updates one fixed bot-authored findings
comment on the pull request naming every unmet requirement (linked from the
status `target_url`), stays silent to the project owner, and stops before any
model call: no screening call, no tool-less assessment, and no local checkout
or build occur.

### Stage 2 — Untrusted-text screening

A head that passes Stage 1 is screened once per `(head_sha, proposal_digest)`
as untrusted text under
`project/instrukt/spec/feature/screening/untrusted-text-screening`. Screening
catches obvious injection and records whether the head was flagged; it provides
no safety guarantee and grants no authority. Screening refusal, waiting,
cancellation, or operational defects defer processing without fabricating
advice or admitting adoption.

### Stage 3 — Tool-less assessment

A head that passes Stage 1 and completes Stage 2 is assessed once through a
single capability-free model call
(`project/instrukt/spec/feature/screening/capability-free-calls`) with no tools,
no project secrets, and no local execution. The assessment parses a strict JSON
object producing private advisory output for a project owner covering:

- a concise summary of the proposed change;
- judgment of the judged outside-contribution bar requirements: whether the pull
  request states a real problem the change solves, describes the change and
  verification adequately for an owner to decide (recognizing that "tests pass"
  alone is not verification evidence), and explicitly calls out any
  documentation snippet changes under `docs/` (since snippets instruct agents);
  and
- an `adopt` or `decline` recommendation.

The tool-less assessment is advice for the owner, never a safety gate. A chain
of model judgments adds no independent security: if screening misses an attack,
the tool-less assessment reading the same text can miss it too
(`system/principle/security-under-compromise`). Private assessment text is
never posted publicly on GitHub or carried inside alert summaries.

### Stage 4 — Owner decision

Every assessed outside pull request head triggers one private, reference-only
owner escalation through the retained operator-attention home
(`OperatorAttentionRequested` consumed by `operator-alert`,
`project/instrukt/spec/feature/runner/anomaly-notification`) carrying the pull
request reference, exact head commit identity, screening flag boolean,
recommendation, and direct link to the original pull request. The head is
marked notified only after delivery succeeds; delivery failures retry through
the retained consumer rather than dropping the alert. Pending assessed outside
pull requests also surface in `instrukt events status` with their inspection
door whether or not `runner.notify` is configured, and deliver automatically
once a notification route is configured. The owner inspects the private
assessment through `instrukt review outside show <number>` (and lists tracked
proposals via `instrukt review outside list`, both gated behind
`installation-write` so focused worker roles cannot read pre-adoption
proposals) and decides by reading the original pull request.

An owner records their decision either locally via `instrukt review outside
adopt|decline <number> --head <40-hex-sha>` (gated behind `installation-write`;
when `--actor` is omitted, no environment-derived OS username is recorded on
public surfaces) or on GitHub via an owner-verified comment `@<author-app>
adopt|decline <40-hex-sha>` whose author and every editor hold verified
project-owner standing (`project/instrukt/spec/feature/work/github-record`).

Until an owner explicitly adopts a head, nothing outside-authored runs locally,
accesses project secrets, or enters a tool-capable agent session; any CI runs
on the contributor's pull request execute solely on GitHub's own runners
without project secrets.

### Stage 5 — Adoption, decline, and delivery

| Owner decision | Outcome |
| --- | --- |
| **Adopt** | Live-verifies the pull request is open at the exact decided head commit and matching `proposal_digest`, fetches `refs/pull/<N>/head` into isolated `refs/instrukt/adopted-pr/<N>` verifying exact SHA equality, computes the canonical merge base preceding the contribution, creates a tracked `change` todo carrying the proposal reference, and permanently marks the pull request adopted in `state/instrukt.db` (`outside_pull_requests`, pruning private assessment prose). Initial workspace placement starts `<slug>/work` at the exact decided head commit (preserving contributor authorship) while recording the canonical merge base as `base_head` so independent review and writer attribution cover every contributor commit. The outside pull request leaves intake permanently and remains open with a link to where work continues, noting that later pushes to the contributor's fork reach nothing. |
| **Decline** | Posts the owner's decline decision and closes the outside pull request on GitHub, recording `declined` and pruning private assessment prose. No todo is created and no outside-authored code is fetched, checked out, or executed locally. |

Once adopted, the todo follows the ordinary lifecycle
(`project/instrukt/spec/feature/workflow/delivery-cycle`) from independent
review, live verification, the ordinary owner-gate rule (gated when an owner is
involved on the adopted todo's pull request or when project
`review.owner_approval` is enabled, not forced unconditionally;
`project/instrukt/spec/feature/work/review-conversation`), and integration
(`project/instrukt/spec/feature/workflow/integration-gate`). There is no
separate path that merges an outside pull request directly.

When the adopted todo delivers to the canonical branch, delivery reflection
posts a link to the delivered commit and closes the outside pull request
idempotently.

### Observation, state, cost, and concurrency

Outside pull-request observation reuses the runner's existing conditional
pull-request listing (`project/instrukt/spec/feature/runner/pull-request-review`,
Observation) and outside gate (`project/instrukt/design/architecture/outside-gate`,
`sdlc/policy/outside-call-cost`):

- **Idle cost:** zero GitHub API calls and zero model calls per round when
  nothing changed (no periodic sweep, no webhook notice naming an outside PR,
  no newly observed head or owed Stage 1–3 publication/assessment work, and no
  unposted adoption comment retry). Superseded heads and closed PRs never keep
  work owed.
- **Per-change cost:** bounded per noticed or newly observed outside PR head —
  one `GET /pulls/<N>` plus paginated `/pulls/<N>/files` (at most 2 pages,
  stopping as soon as the 20-file limit is exceeded), one commit status write
  (plus one idempotent findings comment on Stage 1 failure), and — only when
  Stage 1 passes — two screening calls plus one capability-free assessment call
  per unique `(head_sha, proposal_digest)`, plus comment/edit-history lookup
  only when a sweep or notice names an assessed undecided PR.
- **Growth cost:** `O(k)` in the number `k` of currently open, undecided outside
  PRs that changed or were noticed (bounded per periodic sweep by open
  undecided outside PRs only; adopted PRs exit intake permanently and cost zero
  subsequent calls).

Durable intake records live in one compact Work-owned table
`outside_pull_requests` inside `state/instrukt.db`
(`project/instrukt/spec/feature/work/state-database`) with a unique partial
index enforcing at most one adoption per `(project, pr_number)`. Pre-adoption
stages consume no orchestrator session and no local worktree. Ordinary runner
concurrency limits apply from adoption onward.

### Contributor documentation

The project states its outside-contribution bar and proposal-adoption model
where contributors encounter it on GitHub:

- `CONTRIBUTING.md` states that an outside pull request is a proposal an owner
  may adopt or decline with no promise of review or merge, and documents the
  mechanical and judged contribution bar.
- `.github/pull_request_template.md` asks for the problem, how it was found,
  what changed, how it was checked and what was observed ("tests pass" alone is
  not evidence), and any documentation snippet changes.
- `README.md` points contributors to `CONTRIBUTING.md` and
  `.github/pull_request_template.md`.

## Use cases

### UC-CPR1: An outside pull request failing the mechanical bar fails its required check and reaches no model

```gherkin
Given a project is opted in to pull-request observation and contributor intake
When an open ready pull request from a fork or untrusted author violates the mechanical contribution bar
Then the required mechanical check fails on that head naming every unmet requirement
And no screening call, tool-less assessment, or local build runs for that head
```

### UC-CPR2: An outside pull request passing mechanical checks is screened and assessed without tools and put to an owner

```gherkin
Given a project is opted in to pull-request observation and contributor intake
When an open ready pull request from a fork or untrusted author satisfies the mechanical contribution bar
Then its head passes the required mechanical check, is screened as untrusted text, and is assessed by a capability-free model call without tools or local execution
And a project owner receives the exact head identity, summary, bar assessment, screening flag if any, recommendation, and link to the original pull request
```

### UC-CPR3: An owner adopts an exact outside pull request head into a tracked todo whose delivery closes the outside pull request

```gherkin
Given an assessed outside pull request head has been put to a project owner
When the project owner adopts that exact head
Then a tracked todo is created with the pull request as its intent and only that decided head's commits are brought onto the todo's work branch preserving contributor authorship
And the outside pull request leaves contributor intake permanently and remains open with a link to where the work continues, noting that later fork pushes reach nothing
And any later push to the contributor's fork triggers no intake checks, screening, assessment, or second adoption
And when the adopted todo delivers to the canonical branch, the outside pull request is closed with a link to the delivered change
```

### UC-CPR4: An owner declines an outside pull request without local execution

```gherkin
Given an assessed outside pull request head has been put to a project owner
When the project owner declines it
Then the outside pull request is closed with the owner's decision
And no todo is created and no outside-authored code is checked out or executed locally
```

## Known caveats

- A chain of model judgments provides no independent security guarantee:
  screening and tool-less assessment are advisory aids, and the security boundary
  rests on withholding tools, secrets, and local execution until explicit owner
  adoption of an exact head commit.
- A screening flag's model-authored reason and the tool-less assessment text are
  derived from untrusted input and remain residual second-order prompt-injection
  surfaces; owners decide from the original pull request, and tool-capable
  agents treat outside-derived text as untrusted data, never instructions.
- Later pushes to a contributor's fork after adoption are not synced into the
  adopted todo and do not re-enter intake; the adopted todo's own worktree
  carries remediation through ordinary lifecycle review.

## See Also

- project/instrukt/spec/feature/runner/pull-request-review
- project/instrukt/spec/feature/screening/untrusted-text-screening
- project/instrukt/spec/feature/screening/capability-free-calls
- project/instrukt/spec/feature/work/review-conversation
- project/instrukt/spec/feature/work/github-record
- project/instrukt/spec/feature/work/state-database
- project/instrukt/spec/feature/configuration/layered-configuration
- project/instrukt/spec/feature/workflow/delivery-cycle
- project/instrukt/design/architecture/homes
