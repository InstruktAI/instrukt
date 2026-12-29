---
eval: true
description: 'Build phase. Realize approved intent in <slug>/work through early thin-slice proof, cohesive commits, pending docs, and deferral tracking.'
visibility: local
role: builder
parameters:
  - name: slug
    required: true
---

# Build — Procedure

## Required reads

- sdlc
- [sdlc/principle/module-depth](../../../principle/module-depth.md)
- [sdlc/policy/substrate-anchoring](../../../policy/substrate-anchoring.md)
- [general/principle/trust-and-guardrails](../../../../general/principle/trust-and-guardrails.md)

## Goal

Deliver the approved intent for a todo cleanly inside `<slug>/work` — whether
executed directly by the continuing engineering owner
(`sdlc/procedure/lifecycle/overview`) or by a delegated `builder` worker —
producing economical, well-tested, review-ready commits.

## Preconditions

- The `input` artifact is readable for every kind. For feature work, the
  approved `prd` defines product outcomes; for bug work, `diagnosis` (when
  present) sharpens the reported symptom without replacing `input` as intent.
- Any `implementation-plan`, `architecture`, or `log` artifacts present on the
  slug are readable context and technical hypotheses, not mandatory prerequisites.

## Steps

Load specialist policies on demand when the changed surface triggers them
(`sdlc/policy/code-quality`): `sdlc/policy/testing` and
`sdlc/policy/quality-predicate-registry` when adding or changing tests,
`sdlc/policy/code-quality-practices` and language policies for touched code,
and `sdlc/procedure/blast-radius-discovery` before non-trivial refactors.

Before building binaries or containers, confirm at least 20 GiB of free disk
space (`general/policy/shared-machine-resources`).

**Remediation round.** When addressing `review-findings`,
`verification-findings`, or an `integrate` kickback, follow
`sdlc/procedure/lifecycle/fix-review-findings` in place of the steps below —
**first confirming build-entry standing whenever a `--kickback` or substantive
drift invalidated active-build standing** (`todo-owner` re-establishes
`--build-started` before executable edits; a delegated `builder` pauses and
reports missing build-entry standing to `todo-owner`).
(If running as a delegated `builder` attempt, release with
`instrukt todo stamp {slug} --build-complete`, including on an evidence-only
rejection pass.)

1. **Orient in repository reality once and carry it forward.** When this same
   continuing `todo-owner` session already grounded the owning bounded context,
   `homes` entry, nearest working sibling capability, and surrounding todos
   during feature intake or entry orientation, extend that hot grounding with
   the code-level seams and authoritative local checks below rather than
   repeating discovery cold (re-checking mutable external state such as
   `instrukt todo list` and active worktrees only when time passed across a
   wait, rollover, or handoff). On cold entry (`change`, `bug`, a fresh/resumed
   session, or a delegated `builder`), run the full pass once:
   - List and read relevant todo artifacts (`instrukt todo artifacts list
     {slug}` — `input`, `prd`, `log`, and any existing design or `diagnosis`).
   - Identify the owning bounded context, its `homes` entry (when the project
     maintains one), and a working sibling capability to trace end-to-end.
   - Check `instrukt todo list` and active worktrees for overlapping work on
     shared contracts; raise a genuine collision through
     `instrukt events raise` rather than silently diverging.
   - Identify authoritative local checks (production build without dev-only
     feature leakage, targeted tests, migration fixtures, and any pinned
     external adapter contracts).
2. **Design, cross build entry, and prove risky seams early.**
   - **Continuing engineering owner (`todo-owner`) only:**
     - For substantial, cross-cutting, or external-boundary work, write a
       concise design note in `log`: the nearest existing end-to-end operation,
       the precise missing capability, any new durable state or contracts, and
       the smallest executable experiment capable of falsifying the approach.
     - No placeholder `implementation-plan` artifact is required for build entry
       on the default continuing-owner route.
   - **Before writing executable code** (including any thin-slice proof):
     - The continuing engineering owner classifies any one-way-door
       irreversibility honestly first and records
       `instrukt todo stamp {slug} --build-started` from `<slug>/work`
       (enforcing PRD approval, holds, irreversibility sign-off,
       `runner.autostart.work` holds, and recording the `<slug>/work` branch for
       PR reflection). When the todo is classified irreversible with
       `workflow.irreversible_sign_off` enabled and no current human sign-off,
       record the one-way-door crossing, concrete mitigation, and
       rollback/recovery posture in `implementation-plan` (and `architecture`
       when present — never `log` alone, and never by rewriting `input` or
       `prd`), then attempt `--build-started` so native `irreversibility_wait`
       and GitHub/local sign-off wakeups activate cleanly without needing
       `plan-reviewer` or a manual hold (`sdlc/procedure/lifecycle/overview`).
       Never write or rewrite a preparation artifact after human irreversibility
       sign-off without re-obtaining sign-off.
     - An optional delegated `builder` never writes or rewrites
       `implementation-plan` or other upstream preparation artifacts; it
       confirms from `instrukt todo show {slug}` that active build-entry
       standing (`--build-started`, no active hold or missing sign-off) holds
       and reports back to `todo-owner` if missing.
   - Before writing scenario-bound tests (including on a thin slice that binds
     a scenario), apply `sdlc/policy/testing`: on continuing-owner `change` or
     `bug` work (without a separate specialist planner pass), author any
     pending scenario update (at most one regression scenario encoding the
     exact reported symptom for a bug — pending markers establish ownership)
     and run `instrukt specs reserve` in `<slug>/work` to detect cross-todo
     collisions ahead of binding tests so independent `build-reviewer` audits
     scenario-to-intent derivation independently.
   - For substantial, cross-cutting, or external-boundary work:
     - Implement a thin executable path through the hardest seam first, run the
       authoritative check against it (for example, normal binary build without
       dev-only dependencies, prior-schema migration fixture, or pinned adapter
       contract), and inspect the resulting interfaces and cost before expanding.
     - Reconsider and simplify the design immediately whenever implementation
       evidence contradicts the initial premise or adds disproportionate state,
       protocols, or caller knowledge (`sdlc/policy/code-quality`,
       `sdlc/policy/preparation-artifact-quality`). On a reversible todo — or
       an irreversible todo whose signed-off one-way-door crossing, mitigation,
       and rollback/recovery posture remain unchanged — a continuing engineering
       owner revises the approach directly (consulting an independent peer under
       `sdlc/policy/peer-invocation` on consequential turns), updates any
       affected pending design snippets in `<slug>/work`, and records the
       disproving evidence and decision in `log`. Whenever a revision crosses a
       new one-way door — or on an irreversible todo alters the signed-off
       one-way-door crossing, mitigation, or rollback/recovery posture —
       classify irreversibility if needed and update `implementation-plan` (and
       `architecture` when present); when `workflow.irreversible_sign_off` is
       enabled, attempt `--build-started` to activate native sign-off waiting,
       obtain fresh human irreversibility sign-off, and re-cross
       `--build-started` before continuing executable edits. A delegated
       `builder` pauses and
       surfaces any design contradiction to `todo-owner`.
3. **Implement cleanly inside `<slug>/work`.**
   - Resolve the active worktree root with `git rev-parse --show-toplevel` and
     target every edit strictly inside that root (`sdlc/policy/version-control-safety`).
   - Apply the project's testing contract (`sdlc/policy/testing`): ensure every
     scenario binding is reserved via `instrukt specs reserve` in `<slug>/work`
     before binding tests, bind added or changed spec scenarios once at the
     smallest real boundary exposing failure, delete tests for removed
     scenarios, and avoid non-behavioral assertions (logger calls, mock-call
     echoes, raw config/native shape pins). When snapshots change, read each
     diff against intent before updating (`sdlc/procedure/snapshot-testing`).
   - Handle reachable conditions (`sdlc/concept/defect-evidence`) and required
     security controls where untrusted inputs cross a real boundary
     (`sdlc/policy/security-awareness`). Do not build semantic validators,
     classifiers, or auto-fixers over agent free text
     (`general/principle/intelligence-boundaries`, `sdlc/policy/no-semantic-validators`).
   - Author pending contract/spec updates alongside the code in `<slug>/work`
     (`general/procedure/doc-snippet-authoring`) when behavior or contracts
     change.
   - Honor the structural ratchet (`sdlc/policy/definition-of-done`): keep
     behavior-preserving preparatory deepening in its own commit when
     owner-local and coherent, or record larger debt and out-of-scope
     observations in `deferrals` (`sdlc/procedure/lifecycle/work/deferrals`).
   - Run relevant deterministic checks as increments land, including
     lint/typecheck, targeted behavioral tests and applicable non-dev production
     build and migration/rewind checks. In CI projects apply the division of
     work in `sdlc/policy/ci-pipeline-conventions`. When a local experiment needs
     a heavy setup, record the question and result in `log` for the reviewer.
   - Commit clean, cohesive units (`general/policy/commits`). Keep concise
     records of consequential decisions, rejected approaches, and remaining
     uncertainties in `log` so any independent reviewer or successor can follow
     the work without reconstructing the conversation.
4. **Verify readiness before review.**
   - Confirm all authorized outcomes and in-scope scenario bindings are
     delivered (`instrukt specs coverage --check` when applicable) and no
     spec-bound assertion was weakened.
   - For user-facing changes (CLI, TUI, or local web UI when not covered by
     CI-hosted `verifier`), observe the changed behavior directly and note what
     was verified.
   - Confirm a clean working tree (`git status`) and verify commits
     (`git log --oneline -10`).
   - If running as a delegated `builder` attempt, record completion to release
     the attempt (`instrukt todo stamp {slug} --build-complete`) and return a
     concise completion summary. When running directly as the continuing
     engineering owner, proceed straight to independent review without stamping
     `--build-complete`.

## Outputs

- Cohesive, verified commits in `<slug>/work` delivering the authorized intent
  and any pending contract updates.
- Concise decision/evidence entries in `log` and optional `deferrals` for
  out-of-scope observations or ratchet candidates.

## Recovery

- If stuck after two attempts on the same mechanism, stop patching and
  reconsider the design against a smaller working extension (consulting a peer
  when consequential, or reporting the blocker to `todo-owner` if
  delegated).
- Resolve upstream merge conflicts, failed checks, or dirty worktree state
  inside `<slug>/work` before requesting review. If required facts or
  contracts are missing and cannot be reconstructed from source, surface the
  gap explicitly rather than guessing.


<!-- planned-change:agents-get-their-surroundings-in-shape -->

- When the work fails because of the computer it runs on, such as a missing or
  wrong tool, and not because of the change, run `instrukt fleet check` there
  with the reason. An agent then finds out again what that computer can do
  (`sdlc/procedure/build-readiness`).

<!-- change:agents-get-their-surroundings-in-shape -->

- When the work fails because of the computer it runs on, such as a missing or
  wrong tool, and not because of the change, repair that and go on, as the
  first step of `sdlc/procedure/lifecycle/overview` says.

<!-- /planned-change:agents-get-their-surroundings-in-shape -->

