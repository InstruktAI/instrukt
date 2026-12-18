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
   bar as a required pull-request check and reject non-conforming heads with
   actionable failure details before any model is called.
2. **Untrusted-text screening** flags obvious prompt injection on passing heads
   without granting trust (`project/instrukt/spec/feature/screening/untrusted-text-screening`).
3. **Tool-less assessment** uses a single capability-free model call
   (`project/instrukt/spec/feature/screening/capability-free-calls`) to prepare
   advisory context for a project owner.
4. **Owner decision** puts the summary, bar assessment, screening flag (if any),
   and recommendation for an exact head commit to a project owner, who decides
   by reading the original pull request.
5. **Adoption into a todo** turns an adopted head commit into an ordinary
   tracked todo carrying that exact head's commits (preserving contributor
   authorship) so the standard lifecycle delivers the change without merging
   the outside pull request directly.

What bounds the risk is that nothing before explicit owner adoption has tools,
project credentials, or local execution, that an owner decides by reading the
original pull request, and that adoption admits only the exact head commit the
owner decided on (`system/principle/security-under-compromise`). Screening and
tool-less assessment are advisory aids, never safety gates.

## Canonical fields

### Activation

Contributor pull-request intake operates only on projects opted in to
pull-request observation and contributor intake
(`project/instrukt/spec/feature/runner/pull-request-review`, Observation). A
project not opted in observes no outside pull requests, posts no checks or
comments, and closes nothing.

### Eligibility

In an opted-in project, a pull request enters contributor intake when it is
open, not a draft, not owned by a todo's work lifecycle
(`project/instrukt/spec/feature/work/github-record`), not already adopted into
a todo, not opened by an automated dependency-update bot or the reviewer
identity's own bot, and excluded from automatic pull-request review solely
because its head branch lives in a fork or its author is outside the project's
trusted authors
(`project/instrukt/spec/feature/runner/pull-request-review`, Which heads are
reviewed).

Contributors without write access reach no agent through pull-request comments;
they respond to mechanical check findings by pushing a new head. Before
adoption, each observed head commit is processed at most once through the
pre-adoption stages; a new push is a new head and starts again from Stage 1.
Once an outside pull request is adopted, it leaves contributor intake
permanently: later pushes to the contributor's fork reach nothing — no checks,
no screening, no assessment, no owner escalation, and no second adoption.

### Stage 1 — Model-free mechanical checks

Before any model call, the current head is evaluated purely mechanically against
the project's outside-contribution bar and reported through a required check on
the pull request:

| Check | Requirement |
| --- | --- |
| Required PR-template headings | Every required heading from the project's pull-request template is present and non-empty in the pull-request description. A linked issue does not substitute for a filled description. |
| Size limit | The diff stays within the project's stated outside-contribution size limit. |
| Protected files | The diff modifies no workflow files (`.github/workflows/**`) and no generated agent entry points. |
| Hidden or direction-changing Unicode | The pull-request title, description, and diff contain no invisible format/tag characters or bidirectional override characters. |

A head that fails any mechanical check fails that required check with output
naming every unmet requirement and stops before any model call: no screening
call, no tool-less assessment, and no local checkout or build occur.

### Stage 2 — Untrusted-text screening

A head that passes Stage 1 is screened once as untrusted text under
`project/instrukt/spec/feature/screening/untrusted-text-screening`. Screening
catches obvious injection and records whether the head was flagged; it provides
no safety guarantee and grants no authority.

### Stage 3 — Tool-less assessment

A head that passes Stage 1 and completes Stage 2 is assessed once through a
single capability-free model call
(`project/instrukt/spec/feature/screening/capability-free-calls`) with no tools,
no project secrets, and no local execution. The assessment produces advisory
output for a project owner covering:

- a concise summary of the proposed change;
- judgment of the judged outside-contribution bar requirements: whether the pull
  request states a real problem the change solves, describes the change and
  verification adequately for an owner to decide (recognizing that "tests pass"
  alone is not verification evidence), and explicitly calls out any
  documentation snippet changes (since snippets instruct agents); and
- an adopt or decline recommendation.

The tool-less assessment is advice for the owner, never a safety gate. A chain
of model judgments adds no independent security: if screening misses an attack,
the tool-less assessment reading the same text can miss it too
(`system/principle/security-under-compromise`).

### Stage 4 — Owner decision

Every assessed outside pull request head is put to a project owner with its
exact head commit identity, screening flag (if any), summary, contribution-bar
assessment, recommendation, and a direct link to the original pull request. The
owner decides whether to adopt that exact head or decline by reading the
original pull request.

Until an owner explicitly adopts a head, nothing outside-authored runs locally,
accesses project secrets, or enters a tool-capable agent session; any CI runs
on the contributor's pull request execute solely on GitHub's own runners
without project secrets.

### Stage 5 — Adoption, decline, and delivery

| Owner decision | Outcome |
| --- | --- |
| **Adopt** | Bound strictly to the exact head commit the owner decided on: creates a tracked todo whose `input` carries the pull request as its intent and brings only that exact decided head's commits into the todo's work branch while preserving the contributor's commit authorship. A newer head pushed after the owner's reading is never admitted by that adoption. The outside pull request leaves intake permanently and remains open with a link to where the work continues, noting that later pushes to the contributor's fork reach nothing. |
| **Decline** | Closes the outside pull request with the owner's decision. No todo is created and no outside-authored code is checked out or built locally. |

Once adopted, the todo follows the ordinary lifecycle
(`project/instrukt/spec/feature/workflow/delivery-cycle`) from independent
review, live verification, the ordinary owner-gate rule (gated when an owner is
involved on the adopted todo's pull request or when project
`review.owner_approval` is enabled, not forced unconditionally;
`project/instrukt/spec/feature/work/review-conversation`), and integration
(`project/instrukt/spec/feature/workflow/integration-gate`). There is no
separate path that merges an outside pull request directly.

When the adopted todo delivers to the canonical branch, the outside pull request
is closed with a link to the delivered change.

### Observation, cost, and concurrency

Outside pull-request observation reuses the runner's existing conditional
pull-request listing (`project/instrukt/spec/feature/runner/pull-request-review`,
Observation) and outside gate (`project/instrukt/design/architecture/outside-gate`,
`sdlc/policy/outside-call-cost`). Pre-adoption stages consume no orchestrator
session and no local worktree. Each head is checked, screened, and assessed at
most once; ordinary runner concurrency limits apply from adoption onward.

### Contributor documentation

The project states its outside-contribution bar and proposal-adoption model
where contributors encounter it on GitHub:

- `CONTRIBUTING.md` states that an outside pull request is a proposal an owner
  may adopt or decline with no promise of review or merge, and documents the
  mechanical and judged contribution bar.
- The repository pull-request template asks how the problem was found, how the
  change was checked, and what was observed (noting that "tests pass" alone is
  not evidence).
- `README.md` points contributors to the contributing guide and pull-request
  template.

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
- project/instrukt/spec/feature/workflow/delivery-cycle
- project/instrukt/design/architecture/homes
