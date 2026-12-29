---
eval: true
description: 'Shared CI workflows, fast and delivery checks, security coverage and cost, third-party access and pinned dependencies.'
---

# CI Pipeline Conventions — Policy

## Rules

### The two-tier button contract

- Every repo's Makefile exposes the **agent loop**: `lint`, `format`, `test`,
  `install` — fast by design, safe to run on every change. The project
  documents these commands in its project docs, and procedures run those checks.
  Required CI checks remain the merge gate.
- Every repo with heavy verification adds the mandatory **delivery lane**:
  `make e2e` — the suites too slow for the agent loop (browser smoke tests
  for sites, integration harnesses for services, release-grade test runs).
  CI is its only routine caller.
- CI composition is therefore universal and repo-blind: fast job runs
  `make lint test`, gate job runs `make e2e`, deploy runs after both.
- Frontend repos implement the Makefile as a thin shim delegating to their
  `package.json` scripts (see the frontend production baseline's button set);
  the Makefile stays the single cross-language interface.
- **Tier semantics.** `test` is the in-process functional suite — the agent
  loop, run on every change; a separate `test-functional` target must not
  exist, because `test` already means functional. `e2e` exercises the built
  or deployed shape through real interfaces and gates delivery. For sites,
  the smoke suite is the `e2e` implementation; the visual snapshot suite is
  a local instrument (platform-keyed baselines) and never a CI tier. Repos
  may add private targets (`test-agents`, `coverage`, …) freely — the
  contract mandates the two shared buttons, it does not forbid more.

### Cost across a delivery

- Each project sets a time budget for `make test` beside its check commands.
  State the reference environment, what is warm and how to measure elapsed
  time. Use representative timings. Count setup the command repeats, including
  work hidden in fixtures. When a change takes the loop over budget, fix the
  cost or move the expensive proof intact to the delivery gate. Raising the
  budget to fit a slow check weakens the control (`sdlc/policy/process-change-authority`).
- When changing a suite, its setup or its triggers, trace one affected change
  through development, review, live verification and integration. Account for
  expensive starts as well as test time, including separate jobs on the same
  inputs. Use recorded timings where available. Identify estimates and check
  them against the first applicable run.
- Run each heavy suite once at the gate for the candidate it protects. Each
  further run needs a distinct reason, such as a changed candidate, a failed
  attempt, a different platform or an upgrade from existing state. During
  development a focused reproduction or experiment may need the real service.
  Choose the smallest setup that can answer that question. Independent live
  verification keeps its own required evidence (`sdlc/policy/live-verification`).
- Use existing successful evidence when the receiving gate accepts its source
  and the repository, exact revision, integration base, inputs, environment
  and required scope match. Show what ran, what was reused and what was
  inapplicable, with the reason. Uncertain impact selects the full applicable
  suite. If any condition fails, run the check. Changes to required
  coverage or when it blocks follow `sdlc/policy/process-change-authority`.

### Shared workflows

- **CI has a shared home.** Generic pipeline logic lives in a shared workflows
  repository and is consumed from there. `InstruktAI/workflows` is the public
  reference for shared CI built on the button contract. A project looks in its
  organisation's shared repository before writing pipeline logic of its own.
- **Within one organisation, projects compose.** A project's own workflow files
  are the plumbing: they decide when CI runs, which permissions it holds and
  which inputs and secrets it passes on, and they take the generic work from the
  organisation's shared repository at a released version. A project may run its
  own jobs alongside or after the shared ones; that is composition, not
  duplication.
- **Divergence is deliberate and visible.** The default is the shared workflow
  as it is. When it does not fit, the improvement belongs in the shared
  repository, where every consumer gains it. A local variant is sometimes
  justified — an urgent fix, an experiment, an improvement on its way upstream —
  and is then declared as a divergence, with its reason and its way back.
- **Some pipelines belong to their project.** Where the logic expresses the
  project's own domain rather than the craft of CI — a deployment target that is
  itself what the pipeline operates, a release process no other project shares —
  the project owns that YAML outright. The test is whose knowledge the logic
  encodes.
- **Shared workflows keep their callers working.** A change aims to stay
  compatible with the projects already consuming it; a change that cannot ships
  as a new release that callers adopt deliberately. Only the shared repository's
  release process moves a release reference.
- **Across organisations, references do not move.** Another organisation's
  workflows and actions are consumed pinned to a reviewed full commit, and each
  update arrives as a reviewed change, which an automated review may carry. A
  shared workflows repository pins every third-party action it calls in the same
  way, so that a consumer's pin to it holds all the way down.
- **Pin by default; fork for a reason.** Forking another organisation's shared
  repository is justified when the project needs behaviour that does not belong
  upstream, when its organisation admits CI code only from inside the
  organisation, or when it must not depend on the upstream repository's
  continued existence. A fork made to propose a change upstream is a
  contribution, and consumption returns to the pinned upstream once the change
  lands. A fork becomes that organisation's own shared repository, maintained
  deliberately.
- **Hand over only what is needed.** A shared workflow receives the secrets and
  permissions its job requires, never all of them by default.

### Outside artifacts

- **An outside service is shared.** A pipeline downloads a pinned tool, server
  or package from an outside service once. It keeps it with the pipeline
  system's own cache step, keyed on the pin, and downloads only when that
  cache is empty. That one step is all it takes.

### Security checks

- Start from the risk and the evidence already supplied by the host and shared
  workflows. Prefer maintained, community-supported free or open-source tools
  where they meet the need. Justify additional checks by distinct coverage
  or independent protection. Compare licensing and service terms, access to
  code and results, upkeep, false positives and measured delivery delay.
  Estimate unknown costs explicitly and verify them in use.
- Check relevant changes promptly. Where the subject changes independently
  of the repository, such as new advisories for unchanged dependencies,
  provide recurring assessment or a maintained alert source. Name who reads
  and acts on it. Use the existing shared workflow and review rules above.
- Make the evaluated scope visible. Distinguish an executed check from a
  deliberate skip and expose the selection reason. An aggregate pass alone
  cannot establish that a scan ran. An applicable required check remains
  unmet if it did not run or lacks current evidence. Preserve the existing review of
  control relaxations (`sdlc/policy/process-change-authority`).
- Treat a scanner and its reporting service as recipients
  (`system/policy/information-boundaries`). Protect logs, summaries and
  artifacts at first write (`system/policy/public-surface-privacy`).
  Use synthetic business data in public CI fixtures. Scan the actual
  revision or artifact covered by the claim.

## Rationale

Advisories can change while a lockfile stays still. A free tool can also add
queue time, another recipient or repeated investigation of the same alert.

`make test` must stay fast or agents stop running it; heavy suites must gate
releases or regressions ship. Two named tiers keep both true and give CI one
standardized entry across every language and flavor.

A test can spend most of its time installing a release. A short mission can
spend most of its time creating sites. Looking at the cost of the whole
delivery exposes both, even when each individual job finishes quickly.

Pipeline logic copied into each project drifts, and a fix made in one copy
reaches none of the others; a shared home makes every improvement everyone's.
A blanket ban on local variants would push urgent fixes and experiments into
unacknowledged copies, so divergence is allowed and made visible instead, which
keeps the way back open. Logic that encodes one project's domain gains nothing
from sharing and would make the shared repository carry knowledge it does not
own.

One change to a shared workflow reaches every project consuming it at once,
including projects that never asked for it. Keeping changes compatible, and
shipping the ones that cannot be as a release callers adopt deliberately, keeps
a change made for one project from breaking unrelated projects without warning.

A shared workflow runs inside its caller, with the caller's token and every
secret passed to it, so whoever can move a reference controls code running on
those secrets. Within an organisation that publisher is the organisation
itself, and the release process guarding its references is the safeguard.
Across organisations the publisher is a stranger, and a tag or branch can be
moved to other code at any time; a reviewed full commit is the only reference
that cannot. Pinning keeps upstream improvements reachable at the cost of
reviewing each update, while a fork trades that review for maintaining a copy,
which is why a fork needs a reason of its own.

## Scope

All repos with CI, all flavors. The `e2e` target is mandatory wherever a
delivery gate exists (every deployed site and service); pure libraries and
scripts may omit it.

## Enforcement

- A deployed repo whose CI does not run `make e2e` (or whose Makefile lacks
  the target) fails review.
- Composition and divergence are judged by the paradigm-fit lane's
  existing-path check (`sdlc/policy/definition-of-done-lanes`).
- The security lane judges security check coverage, references, secrets
  and permissions, including those handed across organisations.
- A pipeline that downloads the same pinned artifact on every run fails
  review. So does anything built for this beyond that one cache step.

## Exceptions

- The shared workflows repository owns its own YAML outright.

## See Also

- [sdlc/design/project-toolchain](../design/project-toolchain.md) — the documented project checks this extends.
- [sdlc/policy/frontend-production-baseline](frontend-production-baseline.md) — the frontend script buttons behind the shim.
