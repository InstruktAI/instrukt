---
source_sha256: 87d5be0964a92bba5e7ea21285f410b06d3e4e0a9ad9947b647a0f847533da3a
model: claude-fable-5-2
---
- inputs = any todo starting state (brain dump `input`, existing artifacts), codebase ground truth, adjacent work/project direction from todo list, applicable docs/domain context, human presence from conversation itself.
- MUST have one `todo-orchestrator` route by judgment in prose from factual ledger (`instrukt todo show <slug> --json`); perform intake itself in the conversation the human reaches it in, dispatch only needed focused primitives (`architect`, `planner`) in `<slug>/work`, each doing its own phase work.
- MAY fast-track bounded bugs/small localized changes directly to build and independent review, skipping plan; non-trivial changes/features run appropriate preparation.
- MUST ground each phase in prior output; automation supplies facts, never decides scope, trade-offs or design quality alone.
- intake = `todo-orchestrator` own work, `sdlc/procedure/lifecycle/prepare/intake` -- PO's words reach PRD author directly; interview human Product Owner, elicit PRD template, write `prd`, dispatch its independent review, present for approval; success criteria = observable outcomes in PO language.
- orchestrator starts on model intake needs, steps down once PRD approved | at once for todo without intake (`sdlc/procedure/lifecycle/overview`).
- MUST derive Category A Gherkin (`Given / When / Then`) acceptance scenarios from criteria into feature spec snippet in `<slug>/work`; NEVER Gherkin in PRD or a Gherkin artifact for B/C.
- MUST with no human interview derive intent only from `input`; rich enough -> draft PRD; sparse/ambiguous -> stop against `@input`. Pause at `prd_approved` until human engages.
- architecture = `architect`, `sdlc/procedure/lifecycle/prepare/architecture`; only for structural boundary or durable state change; update structural domain-spec/design-doc snippets plus `architecture` delivery reasoning. MAY record `architecture_skipped` with reason when warranted.
- plan = `planner`, `sdlc/procedure/lifecycle/prepare/plan-draft` -> `implementation-plan`.
- MUST after each primitive read `instrukt todo show {slug} --json`; independently dispatch separate `prd-reviewer`, `architecture-reviewer`, `plan-reviewer` for respective written artifacts; read findings/verdict before routing.
- MUST obtain actual human PRD approval (`prd_approved`, code gate before implementation or finalization for features and any todo carrying `prd`) -- human alone owns intent.
- MUST under prose orchestration use reviewer authority for architecture/plan: `architecture_review` | `plan_review` verdict `approve` -> next primitive or build in same worktree; `needs_work` -> owner remedies then re-review; surface unaddressable blocker.
- MUST re-enter affected phase on human refinement, invalidate downstream approvals: new intent/scope -> intake with delta; design-snippet change -> architecture, invalidate plan approval; task adjustment -> plan.
- MUST on ledger drift in artifact-referenced paths/snippets/dependencies dispatch lean `sdlc/procedure/lifecycle/prepare/drift-analyze` worker to stamp each pending artifact `cosmetic` | `substantive`; substantive -> invalidate affected review/approval and re-derive before continuing.
