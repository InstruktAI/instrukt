---
description: 'What an orchestrator writes directly (slug state, entry-procedure writes, human-directed process changes) vs delegates.'
visibility: local
---

# Orchestrator Jurisdiction — Policy

## Rules

- **An orchestrator owns its slug's continuity and process state.** It reads the
  factual ledger, maintains the todo's artifacts, stamps, log, and lifecycle
  state, and coordinates any specialist or independent sessions its entry
  procedure calls.
- **Direct engineering ownership follows the entry procedure.** Where an entry
  procedure (such as `sdlc/procedure/lifecycle/overview`) assigns the continuing
  `todo-orchestrator` session direct engineering ownership in `<slug>/work`,
  that session owns discovery, design, early executable proof, implementation,
  testing, and remediation directly inside `<slug>/work` while no child
  workspace attempt is open. Independent final review (`build-reviewer`),
  independent behavioral verification (`verifier`), and promotion to `main`
  (`integrator`) remain strictly separate sessions (`general/principle/verification-independence`).
- **Delegated worker work stays with the worker while its attempt is open.**
  When the orchestrator delegates a specialist or worker round (`builder`,
  `planner`, `architect`, or others) into `<slug>/work`, it never edits the
  worktree during that open attempt; changes to that worker's output either
  return to the worker with evidence and governing addresses
  (`sdlc/procedure/orchestration`) or resume directly with the continuing
  owner once the attempt is cleanly released.
- **Human-directed ad-hoc process changes follow process-change authority.**
  When the human explicitly directs an ad-hoc process change in any
  orchestrator session covered by this policy (`todo-orchestrator`,
  `integrator`, `sdlc-coordinator`), that orchestrator is authorized to author
  it outside its active slug or integration workspace under
  `sdlc/policy/process-change-authority`, leaving the active delivery or
  integration worktree untouched.
- **The active slug is the focus.** Changes elsewhere in the repository belong to
  their own owners and are taken as intended.

## Rationale

Separating design, implementation, and remediation across isolated sessions
hides real implementation cost from the session holding design authority and
turns brownfield discovery into lossy handoffs. Giving one continuing
engineering owner direct custody of `<slug>/work` preserves full technical
context from discovery through remediation, while keeping independent exact-SHA
review, independent verification, and integrator-only `main` intact as hard
separation-of-duties boundaries.

## Scope

- Every session holding an orchestrator role (`todo-orchestrator`, `integrator`,
  `sdlc-coordinator`), in every project.

## Enforcement

- Independent review verifies that commits under the claim remain inside the
  authorized scope and that no writer or orchestrator approves its own build
  review or behavioral verification (`sdlc/procedure/lifecycle/overview`).
- Editing `<slug>/work` while a child workspace attempt is active, or mixing
  an ad-hoc process change into an active delivery worktree, is a scope
  finding.

## Exceptions

- None.

## See Also

- [sdlc/procedure/orchestration](../procedure/orchestration.md)
