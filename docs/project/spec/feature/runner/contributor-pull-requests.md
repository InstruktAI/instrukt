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
   bar and reject non-conforming heads with actionable feedback before any model
   is called.
2. **Untrusted-text screening** flags obvious prompt injection on passing heads
   without granting trust (`project/instrukt/spec/feature/screening/untrusted-text-screening`).
3. **Tool-less assessment** uses a single capability-free model call
   (`project/instrukt/spec/feature/screening/capability-free-calls`) to prepare
   advisory context for a project owner.
4. **Owner decision** puts the summary, bar assessment, screening flag (if any),
   and recommendation to a project owner, who decides by reading the original
   pull request.
5. **Adoption into a todo** turns an adopted pull request into an ordinary
   tracked todo carrying its commits (preserving contributor authorship) so the
   standard lifecycle delivers the change without merging the outside pull
   request directly.

What bounds the risk is that nothing before explicit owner adoption has tools,
project credentials, or local execution, and that an owner decides by reading
the original pull request (`system/principle/security-under-compromise`).
Screening and tool-less assessment are advisory aids, never safety gates.

## Canonical fields

### Eligibility

A pull request enters contributor intake when it is open, not a draft, not owned
by a todo's work lifecycle (`project/instrukt/spec/feature/work/github-record`),
not opened by an automated dependency-update bot or the reviewer identity's own
bot, and excluded from automatic pull-request review solely because its head
branch lives in a fork or its author is outside the project's trusted authors
(`project/instrukt/spec/feature/runner/pull-request-review`, Which heads are
reviewed).

Contributors without write access reach no agent through pull-request comments;
they respond to mechanical check findings by pushing a new head. Each observed
head commit is processed at most once through the pre-adoption stages; a new
push is a new head and starts again from Stage 1.

### Stage 1 — Model-free mechanical checks

Before any model call, the current head is evaluated purely mechanically against
the project's outside-contribution bar:

| Check | Requirement |
| --- | --- |
| Required PR-template headings | Every required heading from the project's pull-request template is present and non-empty in the pull-request description. A linked issue does not substitute for a filled description. |
| Size limit | The diff stays within the project's stated outside-contribution size limit. |
| Protected files | The diff modifies no workflow files (`.github/workflows/**`) and no generated agent entry points. |
| Hidden or direction-changing Unicode | The pull-request title, description, and diff contain no invisible format/tag characters or bidirectional override characters. |

A head that fails any mechanical check receives clear feedback naming every
unmet requirement and stops there: no screening call, no tool-less assessment,
no owner escalation, and no local checkout or build occur.

### Stage 2 — Untrusted-text screening

A head that passes Stage 1 is screened once as untrusted text through
`instrukt-screening`
(`project/instrukt/spec/feature/screening/untrusted-text-screening`). Screening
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

Every assessed outside pull request is put to a project owner with its
screening flag (if any), summary, contribution-bar assessment, recommendation,
and a direct link to the original pull request. The owner decides whether to
adopt or decline by reading the original pull request.

Until an owner explicitly adopts the pull request, nothing outside-authored runs
locally, accesses project secrets, or enters a tool-capable agent session; any
CI runs on the contributor's pull request execute solely on GitHub's own runners
without project secrets.

### Stage 5 — Adoption, decline, and delivery

| Owner decision | Outcome |
| --- | --- |
| **Adopt** | Creates a tracked todo whose `input` carries the pull request as its intent and brings the pull request's commits into the todo's work branch while preserving the contributor's commit authorship. The outside pull request remains open with a link to where the work continues, noting that later pushes to the contributor's fork reach nothing. |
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

### UC-CPR1: An outside pull request failing the mechanical bar is told what is missing and reaches no model

```gherkin
Given a project accepts outside pull requests under contributor intake
When an open ready pull request from a fork or untrusted author violates the mechanical contribution bar
Then the pull request receives feedback naming the missing or disallowed items
And no screening call, tool-less assessment, owner escalation, or local build runs for that head
```

### UC-CPR2: An outside pull request passing mechanical checks is screened and assessed without tools and put to an owner

```gherkin
Given a project accepts outside pull requests under contributor intake
When an open ready pull request from a fork or untrusted author satisfies the mechanical contribution bar
Then its head is screened as untrusted text and assessed by a capability-free model call without tools or local execution
And a project owner receives the summary, bar assessment, screening flag if any, recommendation, and link to the original pull request
```

### UC-CPR3: An owner adopts an outside pull request into a tracked todo whose delivery closes the outside pull request

```gherkin
Given an outside pull request has been put to a project owner
When the project owner adopts it
Then a tracked todo is created with the pull request as its intent and its commits brought onto the todo's work branch preserving contributor authorship
And the outside pull request remains open with a link to where the work continues, noting that later fork pushes reach nothing
And when the adopted todo delivers to the canonical branch, the outside pull request is closed with a link to the delivered change
```

### UC-CPR4: An owner declines an outside pull request without local execution

```gherkin
Given an outside pull request has been put to a project owner
When the project owner declines it
Then the outside pull request is closed with the owner's decision
And no todo is created and no outside-authored code is checked out or executed locally
```

## Known caveats

- A chain of model judgments provides no independent security guarantee:
  screening and tool-less assessment are advisory aids, and the security boundary
  rests on withholding tools, secrets, and local execution until explicit owner
  adoption.
- A screening flag's model-authored reason and the tool-less assessment text are
  derived from untrusted input and remain residual second-order prompt-injection
  surfaces; owners decide from the original pull request, and tool-capable
  agents treat outside-derived text as untrusted data, never instructions.
- Later pushes to a contributor's fork after adoption are not synced into the
  adopted todo; the adopted todo's own worktree carries remediation through
  ordinary lifecycle review.

## See Also

- project/instrukt/spec/feature/runner/pull-request-review
- project/instrukt/spec/feature/screening/untrusted-text-screening
- project/instrukt/spec/feature/screening/capability-free-calls
- project/instrukt/spec/feature/work/review-conversation
- project/instrukt/spec/feature/work/github-record
- project/instrukt/spec/feature/workflow/delivery-cycle
- project/instrukt/design/architecture/homes
