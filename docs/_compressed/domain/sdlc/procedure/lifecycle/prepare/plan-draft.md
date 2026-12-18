---
source_sha256: cecec4b8724c39322ed6bf0ba510a3130c9a7221832bfcc8f2680b6ae3280f35
model: gpt-6.3-astra
---
- goal = focused plan phase within own wider prepare lifecycle; derive builder-executable/no-guess, review-aware/no-surprise `implementation-plan` from approved intent and optional reviewer-approved `architecture` (delivery reasoning plus pending domain-spec/design-doc snippets in `<slug>/work`) | dependent child split when not coherent atomic delivery per step 2 (`sdlc/policy/definition-of-ready`).

## Preconditions

1. approved intent resolves (`sdlc/concept/approved-intent-artifact`): `prd` for `feature`, with current independent review and human approval; `input` for `change` or `bug` (change has no PRD by design); every kind retains `input` incl seeded `implementation-plan`, seed = technical hypothesis not intent authority; human-origin entry comparison applies to `input` not derived requirements/plan (`sdlc/policy/todo-creation-discipline`).
2. `architecture` reviewer-approved | explicitly skipped.
3. slug active (not icebox/delivered).

## Steps

- MUST apply configured values to identified assignment/session.

<!-- @config: runtime.message_peer -->

- MUST use `instrukt <command> -h` for individual commands; first read applicable principles listed in `sdlc` domain rendering.

### 1. Read and ground

- MUST discover artifacts per `sdlc/policy/preparation-artifact-quality` (`instrukt todo artifacts list {slug}`), read existing `log` and all other grounding-relevant historical artifacts, before writing.
- MUST read resolved approved intent: independently reviewed/approved `prd` for feature, `input` for change/bug; seeded plan's Intent & scope = claim to check against input.
- MUST read `instrukt todo artifacts read {slug} architecture` if present, else skip reason; actual design content in pending domain-spec/design-doc snippets in `<slug>/work`.
- MUST read `instrukt todo artifacts read {slug} input`: authorized product intent feature/change, reported concern not agent-added cause/remedy for bug; supplied plan/input technical hypotheses allowed, unsupported business constraints not approved.
- MUST read `instrukt todo artifacts read {slug} diagnosis` when present (bug carries it); verified code-grounded root cause/causal mechanism only; derive fix removing cause and verification proving gone from diagnosis root-cause section and code, not re-derive; consume like architecture, no further kind-specific branching for reading; shared-contract root implementation census = complete starting denominator, account for every entry even if no edit.
- MUST read `instrukt todo artifacts read {slug} investigation` when present (bug carries it) for evidence substrate (repro, avenues walked, observations), plan consumes diagnosis not investigation.
- MUST read affected code, adjacent patterns/similar implementations; filtered `instrukt docs index --areas policy,spec` (+ `--domain <domain>` to narrow); every task output satisfies DoD gates.
- MUST walk governing-contract entrypoints before drafting (`sdlc/policy/preparation-artifact-quality`); reference approved architecture's Governing contracts section if present, otherwise plan supplies it.

### 1b. Re-entry classification

- re-entry = base case, fresh first time only; MUST read factual ledger `instrukt todo show {slug}` and orchestrator brief, ground in current artifacts/findings/provenance/stamps; no synthetic dispatch-reason header/token selects behavior.
- fresh (no prior plan) -> approved intent + optional approved architecture, full step 2 atomicity and step 3 draft.
- seeded (supplied plan first entry, no prior review) -> draft basis not oracle; steps 1, 2, 2c; verify every task vs code/input/domain specs, record divergences per `sdlc/policy/preparation-artifact-quality`; step 4b snippets/references/blast-radius verification, refine seed step 3; no skipping grounding or review.
- substantive re-derivation (record invalidates grounding) -> read existing plan/evidence, rederive affected tasks/preserve unaffected, distinguish changed code vs upstream artifacts, skip atomicity -> 4c.
- kickback -> read `todo-orchestrator` recorded reason in `input` first (why build failed, localized replan vs bound feature-spec scenarios); re-ground reason+code; materially revised human-lineage input one fresh read-only entry comparison (`sdlc/policy/todo-creation-discipline`).
- findings revision -> read `plan-review-findings` with plan, apply validation/disposition/evidence rules of `sdlc/procedure/lifecycle/fix-review-findings`, preserve unaffected tasks/carry changed premises through dependents; this procedure retains writing/advancement; skip atomicity -> 4c.
- changed upstream evidence -> `instrukt todo artifacts diff {slug} <artifact> <old-digest> <new-digest>` using provenance/current artifacts, update affected tasks/preserve rest; skip atomicity -> 4c.
- missing provenance -> read plan, verify each task vs current input/PRD/architecture as applicable; update only actual drift; skip atomicity -> 4c.

### 1c. Situate premise in todo landscape

- MUST fresh derivation only for `change`/`bug`, feature already intake (`sdlc/procedure/lifecycle/prepare/intake`); broader unrelated overlap not same-defect duplicate (retired earlier in `sdlc/procedure/lifecycle/prepare/diagnose`).
- MUST scan only active and prepared-unclaimed todos (`instrukt todo list`), exclude delivered/removed/icebox; slug then `input`, deeper artifacts only genuinely related.
- direction = precedence default, intent overrides.
- premise yields -> descope overlap, note boundary Intent & scope; true intent duplicate surface human not silent continuation/drop.
- premise supersedes (replaces/broadens/obsoletes) -> living orchestrator best-effort informational configured runtime message + human surface; dormant surface and MAY freeze (`instrukt todo freeze`, reversible); claimed building halt only on certainty, otherwise surface and let proceed.
- undeclared dependency -> `instrukt todo update {slug} --after {dep}`.
- MUST fold overlap into Intent & scope, dependencies alongside recorded edges; no separate artifact, output scope boundary and `after` edges.

### 1d. Make no-PRD intent reviewable

- MUST change/bug Intent & scope state input-authorized outcome horizon (bug sharpened by diagnosis), coherence now, consequential inclusions/exclusions with inspectable premises or named assumptions, future concerns only constraining today's design or meaningful deferral trigger, observable task outcome.
- MUST apply six open shaping focuses of `sdlc/policy/preparation-artifact-quality`; never acquire product authority from plan; beyond authorized horizon -> feature intent path; requested `change` itself requires unresolved product decision -> MUST identify choice + consequence, release clean attempt via `instrukt todo stamp`, return evidence to `todo-orchestrator` for kind decision per `sdlc/procedure/lifecycle/overview` before drafting plan; technical design stays with planning; bug betterment only coherent durable root-cause removal, not adjacent hardening/capability.
- MAY enrich technical implementation for safety/correctness, not add product/business limits; if another reasonable implementation meets all human intent while varying/omitting business detail, leave unspecified and outside Intent & scope.

### 1e. Structural decision absent reviewed architecture

- MUST carry architecture reasoning in plan for structural decision not in reviewed architecture (change/bug, feature skipped architecture) per `sdlc/policy/preparation-artifact-quality`: governing paradigms placing every caller-visible operation, alternatives incl paradigm-native, durable design pending carriers naming slug per `sdlc/procedure/lifecycle/prepare/architecture`; bug diagnosis prescribing decision previously failed -> reopen here, every such diagnosis -> record failure in design's `Failure modes`.

### 2. Atomicity

- MUST apply scope/size gate `sdlc/policy/definition-of-ready` to grounded surface, record verdict before drafting; fail -> stop, no plan; pass -> continue.
- MUST `input` | `log` records origin-settled single-todo decision -> keep one `implementation-plan` with durable task/phase boundaries (`sdlc/policy/definition-of-ready`), unless grounded evidence shows single delivery cannot satisfy gate -> stop/return concrete contradiction through orchestrator.
- MUST apply split release boundary (`general/policy/human-contract`) before children: `change`/`bug` without approved PRD and no human release in origin conversation -> stop without filing, return proposed slices/dependency order/why not coherent delivery via orchestrator for human release.
- MUST feature approved `prd` | human-released split -> group parent: read full authorized scope and approved architecture context; each independently deliverable child via `instrukt todo create <child> "<child-content>" --kind <k> --approved --group <slug>`, partition only parent's scope, no added functional/business scope; each child `input` copies human constraints and origin-conversation pointer verbatim alongside narrow scope (parent reference never substitutes); act only after confirmed local filing; dependencies via `instrukt todo update <child> --after <dep>`; parent now structural stateless holder, frozen input source, no follow-up writes/direct prepare/work; only children prepare/work targets.

### 2c. Blast radius before drafting

- MUST follow `sdlc/procedure/blast-radius-discovery` for every intended changed file, ground surface/test adjacency in verified candidates; Blueprint unavailable -> name gap in plan/manual exploration; stale answer still use with named range checked per procedure; never silently skip.
- MUST shared-contract bug also seed owner and every producer/entry path/consumer in diagnosis implementation census, not just expected edited files; reconcile every entry (how uses single owner | why change | evidence-backed independence leaves untouched); horizon reported bug, consolidate rule into established owner/adapt existing consumers = causal completion, moving adjacent owner's rule into bug context = scope/ownership creep.

### 2d. Reserve scenario test bindings before tasks

- MUST unless project opts out under `sdlc/policy/testing` reserve every scenario to bind in `<slug>/work` before drafting tasks; read each touched spec on main and in `<slug>/work`, use `instrukt docs index` and `instrukt docs get` for todo's pending view, inspect inventory and bindings via `instrukt specs coverage`.
- MUST check each proposed binding against on-main claims via `instrukt specs reserve` (reports conflicts); pending carrier establishes reservation, never nest markers.
- authored scenario -> own `planned:<slug>` block under `## Use cases`, delivering todo binder.
- existing live unbound -> wrap scenario UC heading block (three hashes, space, UC- then ellipsis) in `planned-change:<slug>` unchanged; fold clears wrap, test binding permanent record.
- MUST never claim another todo's scenario; reuse by reference without second binding | author distinct scenario; both author same region -> serialize through prerequisite via `instrukt todo update`, draft against owner's approved scenarios.
- free to reserve = only unbound unclaimed scenario; MUST check `binding_reservations`, enclosing markers and whole-file ownership; resolve ambiguity before proceeding. Plan review checks declared bindings against published claims and todo's pending markers.
- delivery = pending markers reach main; fold activates contract and clears owned reservation once candidate has attached binding; integration gate catches cross-worktree duplicates.

### 2e. Verification substrate readiness

- MUST compare touched/new surfaces vs `project/<project>/spec/verification-substrate` extension (`sdlc/procedure/lifecycle/work/verify`) and `sdlc/policy/live-verification` archetype matrix.
- MUST resolve `<default-branch>` and `<canonical-ref>` per verify exact rules (tracking `HEAD` symrefs in `git remote` order, then `init.defaultBranch`, then `main`; fetch `<default-branch>` from `origin` if exists, confirm `git rev-parse --verify "<canonical-ref>^{commit}"`; checked `git merge-base HEAD "<canonical-ref>"` -> `$base` before `git diff`; check `git log` status before empty stdout = absent); ancestry exit `0` ancestor, `1` confirmed non-ancestor, other nonzero fatal.
- MUST fatal ref/history lookup never read as absent fill/workflow; leave `<slug>/work` clean, diagnostic in `log`, release `--role-complete`, return no `implementation-plan`.
- MUST resolve Layer 1 against canonical including retained pre-bootstrap/extension worktrees: candidate-owned additions/in-body edits/replacements/retirements -> check `instrukt docs index --target {slug}` and `{slug}` changes vs checked `$base` across `docs/project/spec/verification-substrate.md`, `docs/project/spec/verification-substrate.*.md` incl working-tree changes/companions (`general/procedure/doc-snippet-authoring`); matched -> read candidate `project/<project>/spec/verification-substrate` with `--target {slug}`; empty sibling retirement (empty rendered body) | removal -> Layer 1 absent for candidate, explicit plan absence + generic matrix.
- MUST untouched by candidate -> verify published canonical includes latest canonical commit touching `docs/project/spec/verification-substrate.md`: compare `published commit` in `instrukt docs index --project <project>` with `git log -1 --format=%H "<canonical-ref>" -- docs/project/spec/verification-substrate.md` (exit `0` first); nonempty `<fill-commit>` -> `git merge-base --is-ancestor "<fill-commit>" "<published-commit>"` exit `0` current, `1` confirmed lag, other fatal.
- MUST no published commit | confirmed detached post-merge lag -> briefly recheck; NEVER separate agent sync (runner/git hooks canonical publication per `sdlc/procedure/lifecycle/integrate`); still lag -> no generic fallback/stale plan, clean `<slug>/work` discard uncommitted scratch preserve legitimate committed prep, `log` published commit vs canonical fill commit, release `--role-complete`, return no plan; orchestrator retries after publication catches up.
- MUST current published path -> read delivered `project/<project>/spec/verification-substrate` without `--target`; only if unlisted in current docs AND absent candidate report missing fill and use generic matrix.
- MUST approved `input` standalone verification bootstrap | CI workflow path migration -> no application change (`sdlc/policy/live-verification`), do NOT stop on missing default-branch workflow; verify reviewed pending Layer 1/2 fills per `sdlc/policy/todo-creation-discipline` written-ahead/review and `general/spec/snippet-authoring-schema`, `general/procedure/doc-snippet-authoring`, `sdlc/procedure/verification-bootstrap`: `delivered_by: [{slug}]` omitted from `docs/project/index.yaml` while pending, edits use markers/companions; standalone bootstrap missing reviewed fills -> stop/log entry-boundary gap, no unreviewed contract planning.
- MUST standalone plan implementation only per `sdlc/procedure/verification-bootstrap`: `verification/` stack/seeders/CI workflow checked-in branch/`pull_request` exact-SHA baseline smoke per `sdlc/procedure/lifecycle/work/verify`, live self-healing probe; no builder docs/marker tasks; note newly delivered fill IDs for post-fold `docs/project/index.yaml` `listed` registration/rendering in `sdlc/procedure/lifecycle/integrate`.
- MUST app delivery with surface `execution_host: ci` and no CI workflow on canonical -> no first-time CI embedded or stale plan; clean `<slug>/work` (discard scratch, preserve committed prep), `log` missing workflow, release `--role-complete`, return no plan; `todo-orchestrator` places after standalone prerequisite bootstrap (`--after` + `--unclaim`, `sdlc/procedure/lifecycle/overview`).
- MUST if CI workflow exists on canonical | host `local` check `git log -1 --format=%H "<canonical-ref>" -- verification/` exit `0`; nonempty `<stack-commit>` -> `git merge-base --is-ancestor "<stack-commit>" HEAD`; exit `1` -> Task 1 fetch and merge accepted `<canonical-ref>` into `<slug>/work` first in `implementation-plan` for either `ci` or `local`, admitted `builder` incorporates delivered stack/seeders in candidate commit before application/in-scope verification tasks; status other than `0`/`1` fatal as above.
- MUST live surface/runtime dependency/seeder added/altered AND target `verification/` or Layer 1 files present in worktree (or Task 1 brings verification without needing pre-plan Layer 1 edit to absent file) -> author any Layer 1 carrier step 4b not builder, matching verification implementation task in plan.
- MUST pre-plan pending Layer 1 edit required (`general/policy/documentation-discipline`) against newly landed `docs/project/spec/verification-substrate.md` absent from retained worktree -> tracked substrate extension prerequisite change starting post-bootstrap canonical, `--after` without `--hold`, NEVER merge canonical during preparation; Task 1 (`merge <canonical-ref>`) after prerequisite delivery so candidate SHA carries delivered stack.
- MUST external paid/legal third-party identity lacks both local emulator and org sandbox credential-pool entry -> declare blind spot upfront.

### 3. Draft plan

- MUST apply plan quality policy, ordered task list: What = concrete file/function/component change; Owner = bounded context owning rule + layer, cross-context name published command/query/event/type and owner-local tasks; Why = approach rationale guards shortcuts; Test evidence under `sdlc/policy/testing` = binding for delivered scenario | admitted internal test + owner or reason for no additional test; project opt-out applies, no logger/config/native-shape/private-helper/wiring assertion substitutes; Referenced files = exact expected create/modify paths.
- MUST exactly one machine-readable ` ```referenced-paths ` fenced block in plan body, all expected create/modify paths one per line; anticipates, not builder allowlist; sole code-drift surface fact provider reads, prose paths not drift contract (`sdlc/policy/preparation-artifact-quality`).
- MUST structural ratchet (`sdlc/policy/definition-of-done`) on step 2c change path: preparatory deepening meeting all five (behavior-preserving, owner-local, contract-preserving, one coherent reviewable commit, within cost cap) -> own task before behavioral task, anchored to deepened module (`sdlc/policy/substrate-anchoring`, `sdlc/principle/module-depth`); otherwise record candidate/reason for deferral processing; debt path with neither incomplete.
- MUST verify tasks vs step 1 domain specs; nonexistent API/wrong schema field/path defective; rule in caller/adapter/runner/scheduler/shared utility/current file without established context ownership defective even correct layer.
- MUST for repository todos (NEVER `kind: task`) re-evaluate irreversibility against grounded blast radius and concrete file/storage/contract changes (`general/principle/intelligence-boundaries`), record/update irreversibility classification and grounded basis via `instrukt todo stamp` (help for exact flags; `general/policy/command-contract-read`); classified irreversible -> include explicit mitigation steps, pre-change safeguards and concrete rollback/recovery procedures in plan (`general/policy/leadership`).

### 3b. Intelligence boundary

- MUST scan every task per `general/principle/intelligence-boundaries`; code classifying/scoring/judging/evaluating/auto-editing content semantics or checking prose -> strike | restate briefing change; refuse free-text classifier/scorer/validator/checker, regex/vocabulary/count threshold deciding meaningful/actionable/complete/on-topic, auto-rewrite to rubric, free-text predicates `is_meaningful`, `should_emit`, `is_actionable`, `is_ack`, `classify_*`, test/replay/score doc/prompt/skill by code or staged agents; if right briefing makes task unnecessary, fix briefing not code.

### 3c. Bug scope clamp (kind == bug)

- MUST remove `diagnosis#mechanism` where diagnosed (reproducing site + shared-contract implementation census) with smallest change, scenario-bound regression unless project opts out per `sdlc/policy/testing`; `diagnosis#family-census` remains diagnosis record, outside-boundary family sites excluded unless own evidence (`sdlc/concept/defect-evidence`, family site).
- MUST every task trace to mechanism removal except permitted structural deepening; strike guards for undiagnosed causes (extra validation, defensive defaults/fallbacks), adjacent refactors, new capability or scenarios beyond single regression; same-prepare authored snippet/scenario grants no scope; diagnosis and input symptom sole bug scope authorities (`sdlc/policy/definition-of-done-lanes`).
- MUST state post-fix operation observable outcome/effects under diagnosed triggers; unsupported by settled diagnosis -> return gap to diagnosis not narrower outcome; unresolved reported concern recorded undelivered, follow-up name no discharge.
- MAY structural ratchet direct-path deepening only all five conditions (`sdlc/policy/definition-of-done`); other structural work out of scope, deferral with reason.
- regression scenario = ONLY bug scenario authoring: no matching owning feature-spec scenario -> exactly one pending `Given / When / Then` encoding reported symptom, nothing adjacent/speculative; matching failing situation and outcomes -> use existing single binding; happy path cannot bind different failure; contract-defining declaration with no bindable scenario (`sdlc/policy/testing`) -> no test/scenario.
- bug doc reflection = none except single regression; restoring documented contract -> `doc_impact_none: fix restores documented contract` step 4b, no new contract text; only diagnosed wrong documented contract permits other snippet change bounded to correction.
- MUST real occurrence (`sdlc/concept/defect-evidence`) name expected Escape Ratchet disposition (`sdlc/policy/live-verification`): `regression-graduated` regression under single-regression exception; `trigger-added` Layer 2 | `substrate-upgraded` Layer 1/stack for restoration fix -> tracked follow-up cited in `escape-assessment` preserving `doc_impact_none`; `todo-orchestrator` persists assessment before finalization.
- MUST ambiguous/stale symptom resolve via diagnosis; only intended-behavior ambiguity held as one human question (`general/policy/human-contract`), never infer (Recovery 1 inference not bug).

### 4. Anticipate review lanes

- MUST DoD-driven review awareness per preparation quality: complete report one line every lane in `sdlc/policy/definition-of-done-lanes`, triggered/how satisfied | `N/A`/reason; silence no coverage; N/A full compliance, never add work just to tick lane.
- MUST deliverable lanes tests/security/docs/config/browser/UI/ADR name task and artifact (docs via 4b); tests line governing project contract and relevant tasks' test evidence.
- MUST no-artifact lanes `code` Duplication, `paradigm` Component reuse, `simplify` check own `referenced-paths`, no task re-derives/mirrors/reimplements existing cited symbol; shared logic extract once/task then others call; duplicating symbol defect fix before plan complete; diagnosis census verdict every entry not just chosen paths; `simplify` also smallest alternative achieving same outcome via existing paths (`sdlc/policy/substrate-anchoring`), name it and reason each extra task/file/mechanism.
- MUST size budget from smallest alternative: net production lines, every new durable state/storage file/dependency tied to criterion served; line decomposition builder's choice; separate test lines budget vs bound use cases; budget binds build (`sdlc/policy/preparation-artifact-quality`).

### 4a. Standing-agent event subscriptions

- MUST only new standing-agent docs AND events module on -> propose which events wake which agent, ground event contract/role responsibility/name carrying procedure; project's event vocabulary, source acquisition runner; events off no subscriptions; proposal never human question.

### 4b. Behavioral delta doc reflection (mandatory)

- MUST preparation author pending intended-state snippets per `sdlc/principle/documentation-first-development`; identify every changed/new contract spec/principle/policy/concept/ADR (change no PRD this step owns identification; feature confirms PRD list).
- MUST author/update pending with `delivered_by: [{slug}]`: `<!-- planned:{slug} -->` additions | `<stem>.{slug}.md` companion wholesale rework, doc-snippet authoring procedure; reflection complete when authored on `<slug>/work`, independent review alongside implementation, integrator folds at delivery.
- NEVER plan builder doc-reflection tasks incl pending-marker confirmation/verification; misplaced preparation work, reviewer rejects.
- MUST genuinely no documented-behavior impact -> explicit `doc_impact_none: <reason>`, not silence.
- MUST exact region enclosed by declared dependency marker -> record doc_deferred with format `doc_deferred: <holding-slug>` followed by space, U+2014, space, `<inline-snippet-reference>#<section>` and replacement text directly beneath; holder already in `after`; validator-accepted inline ref per `general/policy/referencing-doc-snippets` (`project/<slug>/<taxonomy>/...`); becomes referenced-snippet provenance, holder fold raises upstream-snippet drift/routes back to drafting; undeclared holder collision resolve not deferral, no nested marker.
- MUST bug doc default step 3c; behavioral delta without snippet update | justified doc_impact_none | structurally complete doc_deferred = incomplete (needs at least one of these).

### 4c. Validate revision

- MUST apply task-composition/changed-premise rules `sdlc/policy/preparation-artifact-quality` before revised plan; refresh complete lanes and docs (4,4b).

### 5. Write artifacts

- MUST atomic -> `instrukt todo artifacts write {slug} implementation-plan <content>` full tasks/rationale/build-time verification (unit/integration tests, static checks, Layer 1/2 readiness) from approved intent + optional reviewed architecture reasoning/pending design in `<slug>/work`; NEVER prescribe `verifier` Layer 3 `verification-plan`, oracle, unprovisioned credential demands absent from `project/<project>/spec/verification-substrate`, or `BLOCKED` conditions (`sdlc/policy/live-verification`); each task references delivered intent criteria and Category A feature-spec scenarios (`sdlc/policy/preparation-artifact-quality`).
- NEVER write grounding fields directly; work record provenance, fact provider grounding/current worktree facts.
- MUST grouping per step 2 release boundary only: create independent children, parent frozen-input stateless holder, no further writes/prepare/work to parent; child inputs verbatim human constraints/origin pointer and relevant intent slice/approved architecture-snippet context; unreleased change/bug return partition/order/rationale to `todo-orchestrator`, no filing.

### 6. Boundaries

- MUST deliver exactly approved intent (`prd` feature, verified input sharpened by `diagnosis` change/bug), preserve touched existing documented/working behavior (`sdlc/policy/preparation-artifact-quality`); forced in-scope technical decision follows established behavior, product/business shift to human.
- NEVER rewrite approved/reviewer-approved upstream unless genuine contradiction blocks plan; never change status beyond child dependency links; uncertainty -> record blocker and continue known work.

### 7. Complete and return to todo-orchestrator

- atomic -> `instrukt todo stamp {slug} --role-complete`, inspect `instrukt todo show {slug}`; dispatcher `todo-orchestrator` reads `instrukt todo show {slug} --json`, dispatches independent `plan-reviewer`; review complete current `plan-review-findings` + `plan_review` verdict stamp; approval -> orchestrator advances build; `needs_work` -> here with findings for fix/evidence-backed rejection/rederivation per 1b.
- released grouping -> stamp `instrukt todo stamp {slug} --role-complete` from clean workspace; report children/order to `todo-orchestrator`; holder no plan review.
- unreleased split -> log proposed partition/orders/scope-size rationale (`instrukt todo artifacts write {slug} log <content>`), clean attempt release via `instrukt todo stamp {slug} --role-complete`, return no children; `todo-orchestrator` presents for human release and retains claim | places `--hold` while waiting (`sdlc/procedure/lifecycle/overview`).

## Outputs

1. atomic = `instrukt todo artifacts read {slug} implementation-plan`.
2. released grouping = children verbatim constraints/origin pointer, dependency links, stateless holder frozen input only.
3. unreleased change/bug split = partition/order via `todo-orchestrator` for release, no filed children.

## Recovery

1. MUST ambiguous intent note in plan, likely in-authority interpretation marked `[inferred]`; unresolved product/business choice human-owned, not inferred; bug resolves diagnosis or intended behavior human question, never inference (3c).
2. MUST incoherent delivery under `sdlc/policy/definition-of-ready` apply step 2 release/group rules, unreleased change/bug partition returned, released children verbatim constraints/origin pointer.
3. MUST missing upstream-referenced file check should be created vs upstream stale.
