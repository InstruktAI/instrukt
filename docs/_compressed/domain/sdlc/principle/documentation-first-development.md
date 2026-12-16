---
source_sha256: 06a9aca61ddd1fb5565d741c2676e5c0967950f564e00e3371c840b479626014
model: claude-fable-5-2
---
- MUST todo author pending docs and implementation in single `<slug>/work` worktree; `--target <slug>` reads pending contract before delivery; integrator folds pending markers into current contract on `main`, clears `binding_reservations` once attached tests present, preserves unrelated current/pending contracts.
## 1. Target retrieval
- MUST worker on slug run `instrukt docs index --target <slug>` for exact owned pending snippets in `<slug>/work` (legacy prepare branch fallback during upgrade); delivered docs current on main.
## 2. Context rewrite
- MUST express rewrite as pending domain contract changes (`sdlc/spec/domain-spec`); previous contract on main until fold; `--target <slug>` surfaces agreed design in `<slug>/work` to planners/builders/build reviewers.
- publication = agreed design, runtime evidence establishes running implementation; old/new implementations must satisfy shared domain spec, cutover when new satisfies same spec.
## 3. Hub and spokes
- feature spec = hub, owner-local business-value prose contract, Gherkin when user goals warrant, points to touched contexts; `docs/project/spec/feature/<context>/<concept-name>.md` under behavioral decision owner, concept not slug; other contexts may index as consumers, not co-owners.
- domain spec = spokes, context language/aggregates/events/design; Use cases section indexes touching feature specs.
- MUST intake process human input as feature need then identify/update affected domain specs; NEVER spokes infer hubs -- domain concepts alone lack business value.
## 3a. Classification
- MUST ask at intent entry whether change alters what any observer experiences; silence = unclassified, never default.
- behavioral = human or agent observable capability (message, screen, CLI, event, structured decision record) -> feature spec at `docs/project/spec/feature/<context>/<concept-name>.md`.
- non-behavioral = refactor/migration/tooling/infrastructure without contract delta -> workflow.artifacts only; feature spec = defect.
- MUST feature contract in prose rules, invariants, refusal conditions, tables; use case only user-goal level: achieved in one sitting by product stakeholder in their words, sized for product-owner release acceptance; stakeholder = person | agent acting for named person, NEVER platform agents coordinating (machinery).
- NEVER use cases for subfunctions (setting value, listing records, refusing invalid input) or internal mechanics; refusal, ordinary outage, failure with recorded occurrence or dangerous path (`sdlc/concept/defect-evidence`) threatening goal = extension of goal use case.
- MAY refine behavioral prose without adding use case; most changes do so -- scenarios below goal level restate mechanics and multiply administration.
## 3b. Names and design placement
- MUST `<concept-name>` derive from durable capability, short noun-shaped, descriptive of what users get, stable across deliveries; NEVER todo slug.
- MUST stop when name equals/contains/rewords slug -> rederive concept | classify non-behavioral and no feature spec.
- MUST ask intent owner if classification unclear, never guess; spurious spec worse than missing one, missing behavioral spec gap naturally filled by next capability delivery.
- pending carriers = delivery association; one delivery may affect multiple snippets, multiple deliveries one snippet subject to authoring ownership/order.
- MUST surviving per-context architectural change (aggregates/events/invariants/internal models) update `docs/project/spec/domain/<context>.md`; cross-cutting change (new context, communication, transport, map, deployment) update `docs/project/design/architecture/*.md`; both if both faces.
- design record = authoritative doc snippet changes established by todo docs; `architecture` workflow.artifact = delivery reasoning/ephemeral tactical decisions (library choice, build sequencing), no design body, never truth; no `architecture` snippet kind.
- PRD = one-delivery scaffolding (MoSCoW, Why, risks), workflow.artifact retires after delivery; NEVER PRD snippet; feature prose/admitted Gherkin and design updates become docs.
## 4. Prepare
- MUST intake author feature snippets directly; architecture author domain/design snippets directly + delivery-reasoning artifact; NEVER design-bearing artifact later migrated.
- MUST intake author business value/prose and Gherkin only for goals admitted by `sdlc/procedure/feature-spec-authoring`; behavioral contract may change without new goal/use case; no separate `test-specs` phase.
- workflow artifacts (PRD, plan, findings, drift analysis, deferrals) = scaffolding in `workflow.artifacts`.
- MUST `todo-orchestrator` route prepare primitives in prose inside `<slug>/work`; outputs pending docs | scaffolding in `workflow.artifacts`; empty primitive skip or clean no doc change (architecture on Gherkin-only enrichment).
## 5. Multi-pillar grouping
- MUST intake proactively group cross-context acceptance scenarios:
### 1.
- MUST identify touched contexts (pillars).
### 2.
- MUST independent slices (typical) create container + per-pillar children via `instrukt todo create <child> "<content>" --kind <k> --group <container>`; each child own feature spec(s) 1:1, no shared spec, own slice PRD workflow.artifact.
### 3.
- MUST children prepare/deliver independently in own `<slug>/work`; own pending spec folds to `main` through `integrate` at child delivery.
### 4.
- MUST slices needing simultaneous landing stay one todo with multiple owner-local feature specs and per-context commits; atomic coordination NEVER shared contract; independence = discriminator.
- grouping = agent intelligence, no human approval gate; partition parent's EXISTING scope only; absent scope = NEW todo not grouped child.
## Tensions
- design churn = authoritative pending snippet review may require revision; phase ownership structural vs post-convergence reflection governed by `sdlc/procedure/lifecycle/prepare/architecture`.
- MUST cross-context pending delivery update multiple owner-local snippets via own pending carriers; NEVER span behavioral/domain ownership due to coordination; cross-cutting design only relationships among owners.
