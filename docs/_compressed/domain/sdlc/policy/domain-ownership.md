---
source_sha256: 32e99840d43ee03ccb39b831c205926a1a150e7dbc52a018c894459adcb24ae8
model: gpt-6.2-sol
---
- MUST assign every domain decision, behavior, invariant, state model, vocabulary term, operational prerequisite and act establishing it (incl. one-time readiness/migration) exactly one bounded-context owner -- domain meaning and reason to change establish owner, not entry point, caller, adapter, scheduler, runtime host, storage, todo boundary, file proximity or existing placement.
- MUST define rule once behind owner's published contract; consumers MAY invoke, translate, observe or cache preserving source of truth; NEVER restate, specialize, validate, default or recover rule to create second decision point.
- MUST consumer feature/domain specs state only owned decisions (request, payload, surface display), cite owner by id for each owner-decided outcome; observation through consumer surface earns no use case, paragraph or variant (`general/policy/snippet-value-contract`, Consumer restatement).
- ownership = whose rule; architectural layer = how owner exposes/executes; independent coordinates, neither compensates for wrong other; core/handler cannot implement another context rule, owning adapter/infrastructure cannot implement domain policy.
- MAY coordinate multi-context work, MUST keep changes local to each owner; crossings via explicit commands, queries, events or published types; coordinating flow/cross-cutting design owns relationship, none of participating domain behavior.
- MUST consume existing adjacent capability contract even if insufficient; separately scope required change to capability | deliberately redraw context map and both affected domain specs before implementation; authorization may approve re-scope, never ownership leakage.
- deployment units, daemon workers, shared infrastructure, utilities, framework extensions = mechanics only; hosting/reuse confers no domain authority; adjacent code/patterns = evidence, never authority for wrong placement.
- MUST resolve contexts, relationship and public contract before implementation if no single owner can be named.
- scope = all production behavior, durable state, domain contracts, feature/domain specs, architecture, plans and reviews in sdlc.
- MUST architecture identify owner and layer of each changed behavior/invariant/state model and contract at every crossing; plans partition by owner and reference owning domain spec per task.
- MUST builders stop and return wrong-owner plan/architecture, never implement and defer cleanup.
- feature/domain spec review = predicate decided elsewhere is duplicate owner policy; close by removal | one-sentence owner pointer, never elaboration (`sdlc/policy/preparation-artifact-quality`, Evidence does not reallocate ownership).
- Critical = duplicated domain decision | direct access bypassing owner contract | wrong-context behavior.
- MUST enforce mechanically where possible via types, package visibility, import rules, storage APIs; semantic ownership = reviewer judgment, never prose scanner/path heuristic.
- exceptions = none; deliberate boundary redraw changes contract, not exception.
