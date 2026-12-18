---
eval: true
description: 'Optional specialist plan-drafting procedure for complex or multi-session coordination. Produces a falsifiable implementation-plan from approved intent and optional architecture.'
visibility: local
role: planner
parameters:
  - name: slug
    required: true
---

# Prepare Plan Draft — Procedure

## Required reads

- general
- [sdlc/policy/preparation-artifact-quality](../../../policy/preparation-artifact-quality.md)
- [sdlc/policy/substrate-anchoring](../../../policy/substrate-anchoring.md)
- [sdlc/policy/code-quality](../../../policy/code-quality.md)
- [general/principle/trust-and-guardrails](../../../../general/principle/trust-and-guardrails.md)

## Goal

Optional specialist procedure invoked when coordination, multi-session
resumption, or complex cross-cutting work genuinely earns a formal
`implementation-plan` (on the standard route, the continuing engineering owner
works directly from discovery and thin-slice proof in `<slug>/work` per
`sdlc/procedure/lifecycle/overview`). Load specialist policies
(`sdlc/policy/testing`, `sdlc/policy/quality-predicate-registry`,
`sdlc/policy/no-semantic-validators`, `sdlc/policy/code-quality-practices`,
`sdlc/policy/definition-of-done-lanes`) on demand for the surfaces this work
touches.

### Outcome

Produce a concise, falsifiable `implementation-plan` from the approved intent
artifact (Preconditions 1) and any optional `architecture` artifact and pending
design snippets in `<slug>/work`; or propose/create dependent child work items
when Step 2 finds the work spans multiple independently shippable product
outcomes.

The plan gives clear boundaries, owners, architectural-cost reasoning, and a
first thin-slice proving step without micromanaging implementation details or
imposing binding line-count budgets (`sdlc/policy/preparation-artifact-quality`).

## Preconditions

1. The approved intent artifact resolves — `prd` for a `feature`, `input` for a
   `change` or `bug` (see `sdlc/concept/approved-intent-artifact`). A
   `change` has no PRD by design; `input` is its intent. Every kind retains
   `input`, including a change with a seeded `implementation-plan`; the seed
   is a technical hypothesis rather than an alternate intent authority.
   A feature PRD has human approval before implementation begins.
   Preparation-entry comparison against a human originating conversation applies
   to `input`, not to a derived requirements or plan artifact
   (`sdlc/policy/todo-creation-discipline`).

2. Optional `architecture` is read when present (absence requires no
   `architecture-skipped` stamp).
3. Slug is active (not icebox, not delivered).

## Steps

### Configured runtime operations

Apply these configured action values to the identified assignment and session.

<!-- @config: runtime.message_peer -->

Use `instrukt <command> -h` for individual commands.

First read the sdlc principles that apply to this work, as listed in the `sdlc` domain rendering.

### 1. Read and ground

Apply the artifact-discovery rule from `sdlc/policy/preparation-artifact-quality`
(`instrukt todo artifacts list {slug}`) before assuming the list below is
everything present — read `log` when it exists, and any other artifact this
todo's history left behind that bears on grounding.

Read the full context before writing anything:

- The resolved approved intent artifact. For a feature, read the independently
  reviewed and approved `prd`; for a change or bug, read `input`. Read a
  seeded plan's _Intent & scope_ as a claim to check against that input.

- `instrukt todo artifacts read {slug} architecture` — when present, the delivery
  reasoning; otherwise read the skip reason. Read the pending domain-spec /
  design-doc snippets authored in `<slug>/work` for the actual design content.
- `instrukt todo artifacts read {slug} input` — the authorized basis. For
  feature/change it carries authorized product intent; for bug it carries the
  reported concern rather than an agent-added cause or remedy. A supplied plan or input may remain a technical
  hypothesis, but its unsupported business constraints are not approved scope.
- `instrukt todo artifacts read {slug} diagnosis` — when present (a `bug` carries
  this). It holds the verified, code-grounded root cause — the causal mechanism —
  and nothing more. For a `bug` the plan derives the fix that **removes** that
  cause and the verification that proves it gone, grounded in the root cause and
  the code — reference the diagnosis's root-cause section as the grounding rather
  than re-deriving the cause. Consume it exactly as `architecture` is consumed when
  present; no kind-specific branching beyond reading the artifact. When the root
  implicates a shared contract, its implementation census is the complete starting
  denominator for the plan's technical change surface: every listed implementation
  must be accounted for even when only some require edits.
- `instrukt todo artifacts read {slug} investigation` — when present (a `bug` carries
  this). The evidence substrate behind the diagnosis: reproduction, avenues walked,
  observations. Read it for grounding context; the plan consumes the `diagnosis` root
  cause, not the investigation.
- The codebase: files that will be affected, adjacent patterns, existing implementations
  of similar functionality. Use a filtered `instrukt docs index --areas policy,spec` (add
  `--domain <domain>` to narrow) to surface relevant policies and specs.
- Definition of Done — every plan task must produce output that satisfies DoD gates.

Walk the governing-contracts entry points before drafting begins
(`sdlc/policy/preparation-artifact-quality`). Where an
approved architecture carries the Governing contracts section, the plan
references it; otherwise the plan carries that section itself.


### 1b. Re-entry classification from the factual ledger

Re-entry is the base case for plan drafting — fresh production is the special
case (first time only). Read the factual ledger returned by
`instrukt todo show {slug}` and the orchestrator's brief, then ground the task
in current artifacts, findings, provenance and stamps. No synthetic
dispatch-reason header or token selects behavior.

- **Fresh derivation** — no prior implementation plan exists. Produce one
  from the approved intent artifact and any reviewer-approved architecture.
  Run the full atomicity decision (step 2) and draft (step 3).
- **Seeded derivation** — a supplied implementation plan is present at first
  entry with no prior review. Treat it as the draft basis, not an oracle:
  run grounding (step 1), atomicity (step 2) and blast radius (step 2c), verify
  every task against the code, input and domain specs, and record divergences
  under `sdlc/policy/preparation-artifact-quality`. Reflect doc snippets (step 4b), add
  their references and blast-radius-informed verification, and refine the
  seed in step 3. It never skips grounding; once refined, `todo-orchestrator`
  decides whether to dispatch an optional `plan-reviewer` or proceed directly
  to build entry.
- **Substantive re-derivation** — the current record invalidates the plan's
  grounding. Read the existing plan and examined evidence, re-derive affected
  tasks and preserve unaffected tasks. Distinguish changed code from changed
  upstream artifacts. Skip atomicity and continue at step 4c.
- **Kickback** — read `todo-orchestrator`'s recorded reason in `input`
  first. It names why the build could not execute the plan and how far back
  re-derivation reaches: a localized replan or the feature-spec scenarios it
  binds. Re-ground against that reason as well as code. A materially revised
  human-lineage `input` version receives one fresh read-only comparison at
  preparation entry (`sdlc/policy/todo-creation-discipline`).
- **Revision answering findings** — read `plan-review-findings` alongside
  the existing plan. Apply the validation, disposition and evidence rules of
  `sdlc/procedure/lifecycle/fix-review-findings`, preserving unaffected tasks
  and carrying changed premises through dependent statements. This procedure
  retains artifact writing and advancement. Skip atomicity; continue at 4c.
- **Changed upstream evidence** — compare retained versions with
  `instrukt todo artifacts diff {slug} <artifact> <old-digest> <new-digest>`
  using the plan's provenance and current artifacts. Update tasks grounded in
  changed upstream content and preserve the rest. Skip atomicity; continue
  at 4c.
- **Missing provenance** — read the existing plan and verify each task
  against current input, PRD and architecture as applicable. Update only
  grounding that has actually drifted. Skip atomicity; continue at 4c.

### 1c. Situate the premise in the existing todo landscape (fresh derivation only)

Applies only on fresh derivation, for `change` and `bug` — a
`feature` already does this at intake (`sdlc/procedure/lifecycle/prepare/intake`)
before it ever reaches this phase. Before drafting, compare this premise
against the existing todo landscape: the same collecting discipline intake
applies, pointed at the todo list instead of the domain, and distinct from a
`bug`'s diagnosis (`sdlc/procedure/lifecycle/prepare/diagnose`)
(which retires an exact-defect duplicate earlier in the lifecycle, before this
phase runs) — this step catches broader scope overlap with _unrelated_ todos,
not same-defect duplicates.

**Scan** the active and prepared-unclaimed todos (`instrukt todo list`). Keep it
bounded: that set only — delivered, removed, and iceboxed todos are out of
scope. Read cheap signals first (slug, then `input`), reaching for a
candidate's deeper artifacts only when it looks genuinely related.

**Judge the relation and its direction** — precedence is default, intent is
the override:

- **This premise yields** — redundant with an existing todo. Descope the
  overlapping portion and note the boundary in the plan's _Intent & scope_;
  for a true duplicate of intent, surface it to the human rather than
  silently proceeding or dropping.
- **This premise supersedes** — replaces, broadens, or obsoletes an existing
  todo. Act by that todo's state: a living orchestrator gets a best-effort
  informational message (the configured runtime message instruction) plus a surface to the human;
  a dormant todo gets surfaced and optionally frozen (`instrukt todo freeze`,
  reversible); a todo already claimed and building is halted only on
  certainty — below that bar, surface to the human and let it proceed.
- **Undeclared dependency** — this premise needs another todo's deliverable
  never declared as `after`. Read current prerequisites from
  `instrukt todo show {slug}` and record the edge preserving every still-live
  prerequisite (omitting any already-delivered prerequisite, since `--after`
  replaces the full list and resolves live slugs):
  `instrukt todo update {slug} --after <live-existing>,<dep>` (or `--after {dep}` when none are live).

**Fold the findings into the plan**: overlap into _Intent & scope_, declared
dependencies alongside the edges recorded. This step produces no artifact of
its own — its output is the plan's scope boundary and any recorded `after`
edges.

### 1d. Make no-PRD intent reviewable

For a `change` or `bug`, the plan is the first prepared artifact where intake-
quality scope reasoning can survive. Its _Intent & scope_ section therefore
states:

- the outcome horizon authorized by `input` and, for a bug, sharpened by the
  diagnosed root cause;
- what makes the present outcome coherent in this situation;
- consequential inclusions and exclusions with inspectable premises or named
  assumptions;
- future concerns retained only when they constrain today's design or carry a
  meaningful deferral trigger;
- the observable outcome the plan's tasks must deliver.

Apply the same six open shaping focuses from `sdlc/policy/preparation-artifact-quality`, but never use the
plan to acquire product authority the input does not carry. A discovered
product outcome beyond the authorized horizon returns to the feature intent
path. If delivering the requested `change` itself requires an unresolved
product decision, identify the choice and its consequence, release the
clean attempt with `instrukt todo stamp` and return
that evidence to the `todo-orchestrator` for a kind decision under
`sdlc/procedure/lifecycle/overview` before drafting the plan. Technical
design questions remain with planning. For a bug, betterment may make
the root-cause removal coherent and durable. It adds no adjacent hardening
or capability.

The plan may be technically richer than the input where safe, correct
implementation requires it. It may not turn that technical governance into a
new product or business limit the input does not carry. If
another reasonable implementation could satisfy everything the human said
while omitting or varying a proposed business detail, the detail remains
unspecified and outside _Intent & scope_.

### 1e. Carry a structural decision no reviewed architecture carries

When the plan makes a structural decision that no reviewed architecture
carries — in a `change` or `bug`, or in a `feature` whose architecture was
skipped — it carries the architecture reasoning itself
(`sdlc/policy/preparation-artifact-quality`: a structural decision carries
architecture review): the governing paradigms with every operation callers see
placed in them, the alternatives with the paradigm-native one among them, and
the durable design authored into its snippets through pending carriers naming
this slug, as `sdlc/procedure/lifecycle/prepare/architecture` routes them. A bug
whose `diagnosis` names a prescribing decision that has failed this way before
reopens that decision here, and every plan whose diagnosis names one records
the failure in that design's `Failure modes`.

### 2. Decide whether the todo is atomic

Apply the scope-and-size gate in `sdlc/policy/definition-of-ready` to the
grounded change surface and record the verdict before drafting. That policy owns
the splitting criteria.

**If the work fails the scope/size gate, stop here.** Do not draft a plan for
work that will fail gate validation.

Splitting into multiple children multiplies execution fan-out and delivery order.
Apply the release boundary before filing any child (`general/policy/human-contract`):

- **When `input` or `log` records an origin-settled single-todo decision:**
  keep the work in one delivery with compiling increments and early seam proof
  (`sdlc/policy/definition-of-ready`) unless grounded evidence shows
  single-todo delivery cannot satisfy the gate, in which case stop and return
  that concrete contradiction through the orchestrator.
- **Technical decomposition within settled intent is agent-owned
  (`general/principle/stewardship`):** staging compiling increments inside
  `<slug>/work` or extracting a foundational technical seam (such as a runtime
  adapter capability or shared migration) into a prerequisite child todo while
  preserving the exact authorized outcome and cutover requires no human
  release; group the parent and file the children directly with verbatim
  constraints and origin pointer.
- **Product-scope or cutover splits on a `change` or `bug` (no approved `prd`)
  whose split alters user-visible commitments, delivery priority, or cutover
  behavior without human release:** stop without creating children and return
  the proposed product partition through the orchestrator for human release
  (`general/policy/human-contract`).
- **When grouping children (technical seam split, approved `feature` `prd`, or
  human-released product split):** group the parent and file the children:
  - read the parent's full authorized scope from its resolved intent artifact and any approved architecture context
  - create foundational/prerequisite children first and create each child with `instrukt todo create <child> "<child-content>" --kind <k> --approved --group <slug> [--after <dep>]` (passing `--after <dep>` at creation time for every dependent child so grouping, which adds no dependency edge on its own, never exposes dependent children before their prerequisites deliver), partitioning the parent's existing scope — adding no functional or business scope absent from the parent
  - because creating the first grouped child automatically rewrites pending documentation carriers in the caller's working tree (without committing) and each child's `<child>/work` starts from canonical `main`, do not leave partitioned contracts stranded on the frozen parent's branch or orphaned parent markers on `main`: (a) whenever parent pending carriers are already published on `main` (or whenever publishing partitioned pending carriers ahead), create affected children **held from their first revision** naming the reassignment branch's merge onto `main` and publish the partitioned carriers onto `main` through the written-ahead one-off worktree, independent review, and `instrukt repo submit` path (`sdlc/policy/todo-creation-discipline`, ensuring every published parent marker is reassigned to its exact delivering child so neither orphaned parent markers nor premature foundation folds occur); (b) when parent pending documentation exists only locally (never published on `main`), either publish it ahead through path (a) or carry each child's contract slice in its `input` so that child authors its own pending carriers inside `<child>/work`
  - copy the human's constraints and originating-conversation pointer verbatim into each child's `input` alongside its narrow scope slice (`general/policy/human-contract`); referencing the parent holder never substitutes for carrying the constraints and origin pointer
  - act on a child only once its filing outcome reports it created
  - whenever adding another dependency edge later via `instrukt todo update <child> --after ...`, read current prerequisites from `instrukt todo show <child>` first and pass every still-live prerequisite plus the new edge (`--after <live-existing>,<new-dep>`, omitting already-delivered prerequisites because `--after` replaces the whole list and resolves live slugs)
  - stop treating the parent as directly prepare/work-ready; it is now a structural holder

If the work passes the scope/size gate, continue to plan drafting.

### 2c. Derive the change's blast radius (before drafting)

Follow `sdlc/procedure/blast-radius-discovery` for every file
this plan intends to change. Ground the plan's change surface and test
adjacency in the verified candidate set it produces — if the procedure reports
the Blueprint unavailable, state the gap in the plan and fall back to manual
exploration; a stale answer is still used, with its named range checked as that
procedure describes; never silently skip the step.

For a bug whose diagnosis identifies a shared-contract root, seed discovery also from
the contract owner and every producer, entry path, and consumer in the diagnosis's
implementation census — not only from files already expected to change. Reconcile
the intended change surface against every census entry: name how it uses the single
owner, why it must change, or why its evidence-backed independence leaves it untouched.
The outcome horizon remains the reported bug; widening the technical surface enough
to consolidate the rule into its established owner and adapt existing
consumers is causal completion, not adjacent refactoring. Moving an adjacent
owner's rule into the bug's current context is still scope and ownership creep.

### 2d. Reserve scenario test bindings in preparation

Unless the project opts out under `sdlc/policy/testing`, reserve every
scenario the plan will bind in `<slug>/work` before drafting tasks.
Read each touched spec on main and in `<slug>/work`. Use `instrukt docs index`
and `instrukt docs get` for the todo's pending view. Inspect the inventory
and existing bindings with `instrukt specs coverage`.
Check each proposed binding against on-main claims with
`instrukt specs reserve`. The command reports conflicts. The pending
carrier establishes the claim. Keep markers separate, never nested.

For each scenario the plan will bind:

- **A scenario this todo authors** carries the claim as its own `planned:<slug>`
  block under the feature spec's `## Use cases`; the delivering todo is its binder.
- **An existing live-and-unbound scenario this todo will bind** is claimed by
  wrapping its `### UC-…` block in a `planned-change:<slug>` that restates the
  scenario unchanged; the delivery fold clears the wrap and the test binding becomes
  the permanent record.
- **A scenario held by another todo** cannot be claimed again. Reuse it by
  reference without a second binding or author a distinct scenario. When both
  todos must author the same region, serialize the work through a prerequisite
  using `instrukt todo update` and draft against the owner's approved scenarios.

Only an unbound scenario with no existing claim is free to reserve. Check
explicit `binding_reservations` as well as enclosing markers and whole-file
ownership. Resolve ambiguous claims before proceeding. Plan review checks the
declared bindings against published claims and the todo's pending markers.

Pending markers reach main at delivery. Folding activates the contract and
clears an owned reservation once the candidate carries the attached binding.
The integration gate catches concurrent duplicates across worktrees.

### 2e. Check verification substrate readiness

Compare the surfaces this todo touches or introduces against the project
extension point `project/<project>/spec/verification-substrate` (declared by
`sdlc/procedure/lifecycle/work/verify`) and the archetype matrix in
`sdlc/policy/live-verification`. Resolve the repository's canonical default
branch `<default-branch>` and `<canonical-ref>`, and handle all Git lookups and
ancestry exit codes (`0` = ancestor, `1` = confirmed non-ancestor, other
non-zero = fatal lookup error), using the exact rules in
`sdlc/procedure/lifecycle/work/verify` (tracking `HEAD` symrefs across
`git remote` order, then `init.defaultBranch`, then `main`; fetch
`<default-branch>` from `origin` when `origin` exists and confirm
`git rev-parse --verify "<canonical-ref>^{commit}"`; resolve `$base` via checked
`git merge-base HEAD "<canonical-ref>"` before any `git diff`; check `git log`
exit status before interpreting empty stdout as absent). On any fatal ref or
history lookup failure, never treat a fill or workflow as absent — leave
`<slug>/work` clean, record the diagnostic in `log`, and release the attempt
with `--role-complete`. Return without an `implementation-plan`.

Resolve Layer 1 accurately against `<canonical-ref>`, including on a retained
worktree predating a recently landed bootstrap or substrate extension:

- **Candidate-owned additions, in-body edits, replacements, or retirements:**
  Check `instrukt docs index --target {slug}` and `{slug}`'s changes relative to
  the checked `$base` across both parent and sibling companions
  (`docs/project/spec/verification-substrate.md` and
  `docs/project/spec/verification-substrate.*.md`, including working-tree edits
  or companions in `<slug>/work`, per `general/procedure/doc-snippet-authoring`).
  When matched, read `{slug}`'s candidate view of
  `project/<project>/spec/verification-substrate` (with `--target {slug}`);
  when `{slug}` retires Layer 1 via an empty sibling companion (rendered with an
  empty body) or removes it, treat Layer 1 as absent for `{slug}`, report that
  absence explicitly in the plan, and assess surfaces against the generic
  archetype matrix.
- **Untouched by `{slug}` (published canonical docs):** Confirm published
  project docs include `<canonical-ref>`'s latest commit touching
  `docs/project/spec/verification-substrate.md` by comparing the
  `published commit` in `instrukt docs index --project <project>` against
  `git log -1 --format=%H "<canonical-ref>" -- docs/project/spec/verification-substrate.md`
  (checking exit `0` first; when `<fill-commit>` is non-empty, checking
  `git merge-base --is-ancestor "<fill-commit>" "<published-commit>"` with exit
  `0` = current, exit `1` = confirmed lag, other non-zero = fatal lookup
  failure). When the project has no published commit yet or exit `1` confirms
  detached post-merge publication lags behind `<canonical-ref>` (do not run a
  separate agent sync; canonical publication belongs to the runner and git hooks
  per `sdlc/procedure/lifecycle/integrate`), re-check briefly; if publication
  still lags behind `<canonical-ref>`, do not fall back to the generic archetype
  matrix or draft against a stale fill — leave `<slug>/work` clean (discarding
  any uncommitted scratch edits while preserving legitimate committed
  preparation work), record the published commit versus `<canonical-ref>`'s fill
  commit in `log`, and release the attempt with `--role-complete` before
  returning without a plan. The orchestrator retries once publication catches
  up. Once publication is
  current for that path, read the delivered fill
  `project/<project>/spec/verification-substrate` (without
  `--target`); only when unlisted on current published canonical docs and absent
  from `{slug}`, report the missing fill in the plan and assess surfaces against
  the generic archetype matrix:

- **Standalone verification bootstrap or CI workflow path migration:** When this
  todo's approved `input` IS a standalone verification bootstrap or CI
  verification workflow path migration (`sdlc/policy/live-verification`:
  a standalone CI workflow bootstrap or path migration carries no application
  change), do **not** stop on the missing default-branch workflow.
  Verify the reviewed pending Layer 1 and Layer 2 fills the todo carries
  (`sdlc/policy/todo-creation-discipline` for written-ahead authoring
  and independent review; `general/spec/snippet-authoring-schema`,
  `general/procedure/doc-snippet-authoring`, and
  `sdlc/procedure/verification-bootstrap` for `delivered_by: [{slug}]`
  omitted from `docs/project/index.yaml` while pending, or pending markers and
  companions on edits; if a standalone bootstrap entered without those reviewed
  pending fills, stop and surface the entry-boundary gap in `log` rather than
  planning against unreviewed contracts). Draft `implementation-plan` strictly
  for the implementation work (`sdlc/procedure/verification-bootstrap`'s
  implementation: `verification/` stack, seeders, CI
  workflow exposing the checked-in branch/`pull_request` exact-SHA baseline
  smoke required by `sdlc/procedure/lifecycle/work/verify`, and live
  self-healing probe), adding **no** builder documentation or pending-marker
  tasks (honoring Step 4b), and noting newly delivered fill IDs for post-fold
  `docs/project/index.yaml` `listed` registration and rendering in
  `sdlc/procedure/lifecycle/integrate`.
- **Application delivery facing a missing first-time CI verification workflow:**
  When an application delivery touches a surface resolving to
  `execution_host: ci` and `<canonical-ref>` has no default-branch CI
  verification workflow yet, do not embed first-time CI workflow creation inside
  the application plan (`sdlc/policy/live-verification`: a standalone CI
  workflow bootstrap or path migration carries no application change) and do not draft a stale plan against the
  unbootstrapped repository: leave `<slug>/work` clean (discarding any
  uncommitted scratch edits while preserving legitimate committed preparation
  work), record the missing default-branch workflow in `log`, and release the
  attempt with `--role-complete`. Return without an `implementation-plan`.
  `todo-orchestrator` orders `{slug}` after the standalone prerequisite
  bootstrap todo (`--after` +
  `--unclaim`, `sdlc/procedure/lifecycle/overview`).
- **Existing substrate extension and retained-worktree synchronization:** When
  the default-branch verification workflow already exists on `<canonical-ref>`
  (or the resolved host is `local`):
  - Check `git log -1 --format=%H "<canonical-ref>" -- verification/` (exit `0`
    required) and, when `<stack-commit>` is non-empty,
    `git merge-base --is-ancestor "<stack-commit>" HEAD`: on confirmed
    non-ancestry (exit `1`), include **Task 1: fetch and merge accepted
    `<canonical-ref>` into `<slug>/work`** at the start of `implementation-plan`
    (for either `ci` or `local` hosts) so the admitted `builder` incorporates
    the delivered verification stack and seeders into the candidate commit
    before executing subsequent application or in-scope `verification/` tasks
    (on any exit status other than `0` or `1`, stop with a lookup error as
    above).
  - When the todo adds or alters a live surface, runtime dependency, or seeder
    and the target `verification/` or Layer 1 files are present in `<slug>/work`
    (or `verification/` is brought in by Task 1 above without requiring pre-plan
    Layer 1 pending-marker edits to a file absent from `<slug>/work`), author
    any Layer 1 pending carrier in Step 4b (not as a builder task) and include
    the matching `verification/` implementation task directly in the plan.
  - When the todo requires pre-plan pending Layer 1 documentation edits
    (`general/policy/documentation-discipline`) against a newly landed
    `docs/project/spec/verification-substrate.md` still absent from
    `<slug>/work`, record that substrate extension as a tracked prerequisite
    change todo started from post-bootstrap `<canonical-ref>` (linked via
    `--after` without `--hold`, rather than merging `<canonical-ref>` during
    preparation), and include Task 1 (`merge <canonical-ref>`) once that
    prerequisite delivers so the candidate SHA carries the delivered stack.
  - When an external paid or legal third-party identity lacks both a local
    emulator and an org sandbox credential-pool entry, record the declared
    blind spot upfront.

### 3. Draft the implementation plan

Apply the plan-specific quality rules from the preparation artifact quality
policy. Structure the plan as an ordered task list. Each task must include:

- **What**: the concrete change (file, function, component).
- **Owner**: the bounded context whose rule changes and the architectural layer
  inside that context. For a cross-context interaction, name the published
  command, query, event, or type at the boundary and keep each side's task
  owner-local.
- **Why**: the rationale for the approach. This prevents the builder from taking shortcuts.
  If the plan says "use adapter pattern" but doesn't say why, the builder may inline the
  logic instead. The "why" is the guard against drift.
- **Test evidence** under `sdlc/policy/testing`: name the binding for a scenario the task delivers. For an internal change, name the admitted test and its owner, or why the change warrants no additional test. Apply the project's test-authorship ruling. Do not
  prescribe logger/config/native-shape/private-helper/wiring assertions as
  substitutes for behavior.

- **Referenced files**: exact file paths the grounded plan expects to create or
  modify, listed inside the ` ```referenced-paths ` block below (which is the
  sole code-drift surface the fact provider reads).
- **Referenced paths contract**: author exactly one machine-readable
  ` ```referenced-paths ` fenced block in the plan body, listing every file
  the grounded plan expects the work to create or modify, one path per line. The
  block anticipates the work and is not an allowlist of builder edits
  (`sdlc/policy/preparation-artifact-quality`). This block is the only code
  drift surface the fact provider reads. File paths mentioned in prose may help
  the builder, but they are not a drift contract unless they appear in this
  block.

Apply the structural ratchet (`sdlc/policy/definition-of-done`) to the change path
derived in step 2c. Where a preparatory deepening meets its five conditions —
behavior-preserving, owner-local, contract-preserving, one coherent reviewable
commit, within the todo's cost cap — add it as its own task before the
behavioral task it prepares, anchored to the module it deepens per
`sdlc/policy/substrate-anchoring` and `sdlc/principle/module-depth`. Where it does not, record the deepening candidate and
the reason for deferral in the plan, so deferral processing decides it rather
than losing it. A plan with neither on a change path that carries structural debt
is incomplete.

Verify plan tasks against the domain specs loaded in step 1. Plans that reference
non-existent APIs, wrong schema fields, or incorrect directory structures are
defective — the builder will discover the error at build time, wasting a session.
Plans that place a rule in its caller, adapter, runner, scheduler, shared
utility, or current file location without establishing that context as owner
are also defective, even when the proposed layer is otherwise correct.

**Irreversibility and rollback analysis (repository todos).** Re-evaluate irreversibility against the grounded blast radius and concrete file, storage, and contract changes (never for `kind: task`; `general/principle/intelligence-boundaries`). Record or update the irreversibility classification and grounded basis through `instrukt todo stamp` (see its help for exact flags; `general/policy/command-contract-read`). Whenever the todo is classified irreversible, include explicit mitigation steps, pre-change safeguards, and concrete rollback/recovery procedures in the plan so independent review and build execute and verify them without guesswork (`general/policy/leadership`).

### 3b. Intelligence-boundary check

Per `general/principle/intelligence-boundaries`, scan every task you've drafted
with this question: does the task prescribe code that classifies, scores,
judges, evaluates, or auto-edits content semantics, or a check whose subject is
prose? If yes, that task is intelligence
in the wrong layer — the rule belongs in the agent's briefing, not in code
the agent wraps. Strike the task, or restate it as a briefing change.

Detection patterns to refuse in plan tasks:

- "Build a classifier / scorer / validator / checker for [free-text content]."
- "Add a regex / vocabulary table / word-count threshold that decides whether
  agent output is meaningful / actionable / complete / on-topic."
- "Auto-edit / auto-fix / auto-rewrite agent artifacts to match a structural
  rubric."
- Predicates on natural language: `is_meaningful`, `should_emit`,
  `is_actionable`, `is_ack`, `classify_*` on free text.
- "Test, replay or score [a document / a prompt / a skill]", whether code or
  staged agent sessions would run it.

The defining test: would this task be unnecessary if the agent's briefing
said the right thing? If yes, the task is policy in the wrong layer — fix
the briefing instead.

### 3c. Bug-scope clamp (kind == bug)

A bug plan removes the diagnosed mechanism (`diagnosis#mechanism`) where the
diagnosis places it — the reproducing site and, for a shared-contract root,
every entry in its implementation census — with the smallest change that does
so, plus a scenario-bound regression test unless the project opts out under `sdlc/policy/testing`.
The family census (`diagnosis#family-census`) stays a record in the diagnosis;
its sites outside that boundary are outside the plan, and a family site enters
the lifecycle only on evidence of its own (`sdlc/concept/defect-evidence`,
family site). Except for a structural-ratchet deepening permitted below, every
task traces to removing that mechanism. Guards against causes no diagnosis has established — extra
validation layers, defensive defaults, fallbacks — and adjacent refactors, new
capability, or any scenario beyond the single regression scenario below, are
scope violations to strike before the plan is written, regardless of how
prudent they look. Tracing a task to a scenario or
snippet this same prepare pass authored does not create scope; the `diagnosis`
and the `input` symptom are the only scope authorities for a bug
(`sdlc/policy/definition-of-done-lanes`).

State the operation's observable outcome and relevant effects after the fix
under the diagnosed triggering conditions. If the settled diagnosis cannot
support this outcome, return the gap to diagnosis rather than substituting a
narrower outcome. Record any unresolved part of the
reported concern as undelivered; naming follow-up work does not discharge it.

A structural-ratchet deepening on the bug's direct change path is authorized
HOW when all five ratchet conditions hold (`sdlc/policy/definition-of-done`). Other
structural work the investigation surfaced remains out of scope: record it as a
deferral with its reason; it never rides the fix.

**Regression scenario — the only scenario authoring a bug plan owns.** When the
reported symptom has no matching scenario in the owning feature spec, author
exactly one pending scenario encoding the reported symptom as
`Given / When / Then` — nothing adjacent, nothing speculative. When a scenario already describes that failing situation and its outcomes, use its single binding. A happy-path scenario for the same feature cannot supply a binding for a different failure. When the fix is
a contract-defining declaration with no bindable scenario
(`sdlc/policy/testing`), there is correctly no test and no
scenario.

**Doc reflection for a bug defaults to none — the regression scenario excepted.**
The single regression scenario above is the one snippet addition a bug plan may
carry without further justification. Beyond it, a fix that restores code to the
documented contract has no behavioral delta; record
`doc_impact_none: fix restores documented contract` in step 4b instead of
authoring new contract text. Only when the diagnosed cause is that the
documented contract itself is wrong does any other snippet change enter the
plan — bounded to correcting that contract. For a real occurrence
(`sdlc/concept/defect-evidence`), identify the expected Escape Ratchet
disposition (`sdlc/policy/live-verification`): a `regression-graduated`
regression test/scenario enters the bug plan under the single-regression
exception above, while `trigger-added` (Layer 2) or `substrate-upgraded`
(Layer 1/stack) work for a fix that restores documented behavior is routed to a
tracked follow-up todo cited in `escape-assessment` (preserving
`doc_impact_none`); `todo-orchestrator` persists `escape-assessment` before
finalization.

An ambiguous or stale symptom is resolved by the `diagnosis`; only an ambiguity
in the intended behavior itself is held as one question for the human
(`general/policy/human-contract`) — never resolved by interpretation (Recovery 1
does not apply to a `bug`).

### 4. Architectural-cost check & triggered risk anticipation

Ground the plan's design economy explicitly before finalizing it (without
producing a mandatory 15-row `N/A` table or a binding line-count budget):

- **Smallest working extension & falsifying experiment:** Name the nearest
  existing end-to-end operation in this repository, the precise missing
  capability, every new durable store, protocol, or recovery obligation the
  plan introduces and why the existing owner cannot absorb it, the rejected
  smaller working extension, and the first executable thin-slice experiment
  that proves the hardest seam before broad expansion
  (`sdlc/policy/preparation-artifact-quality`).
- **Reuse & duplication check:** Verify against `referenced-paths` (and any
  diagnosis implementation census) that no task re-derives, mirrors, or
  re-implements logic an existing symbol or project home already provides;
  extract once and reuse.
- **Triggered surface risks:** Briefly note how the plan satisfies only the
  specialist obligations actually triggered by its changed surfaces (tests and
  scenario bindings, security boundaries, config surface, schema forward
  migrations, ADR discipline, or process-change authority). Untriggered
  surfaces need no `N/A` row; never add a task solely to satisfy a checklist.

### 4a. Propose standing-agent event subscriptions

For new standing-agent documentation only, when the events module is on,
propose in the plan which events wake which standing agent. Ground each
proposed subscription in the event contract and the standing role's
responsibility, and name the procedure that carries it. Use the project's
event vocabulary and keep source acquisition with the runner. With events
off, propose no subscriptions. This is a plan proposal, never a question to
the human.

### 4b. Reflect the behavioral delta in doc snippets (mandatory)

Per `sdlc/principle/documentation-first-development`, the prepare
phase authors the pending snippets that describe the work's intended state. A
`change` has no PRD, so this step owns that identification for the no-PRD lane
(and confirms it for a `feature` whose PRD already lists them):

- Identify every doc snippet (spec / principle / policy / concept / ADR) whose
  contract the work's behavioral delta changes or adds.
- Author or update each as a **pending** snippet carrying `delivered_by: [{slug}]`
  — in-context `<!-- planned:{slug} -->` blocks for additions, or a
  `<stem>.{slug}.md` companion for a wholesale rework (see the doc-snippet
  authoring procedure).
- Author no plan task for the snippets. Doc reflection is complete once
  preparation has authored them on `<slug>/work`; independent review validates
  them alongside implementation and the integrator folds them at delivery. The
  builder never takes doc-reflection authoring or pending-marker verification as
  an implementation task. A plan that carries a documentation task — including
  one that only confirms or verifies pending markers — has misplaced
  preparation's own work, and the plan reviewer rejects it.
- If the change genuinely has no documented-behavior impact, record an explicit
  `doc_impact_none: <reason>` note in the plan rather than silently omitting docs.
- If the exact snippet region that must change is enclosed by a declared
  dependency's pending marker, record
  `doc_deferred: <holding-slug> — <inline-snippet-reference>#<section>` in the
  plan and draft the replacement text directly beneath it. The holding slug
  must already be in this todo's `after` set. The snippet reference must use the
  validator-accepted inline form from `general/policy/referencing-doc-snippets`
  (`project/<slug>/<taxonomy>/...` for a project snippet); it becomes referenced-snippet provenance,
  so the holder's fold raises upstream-snippet drift and routes this todo back
  to plan drafting. An undeclared holder is a collision to resolve, not a
  deferral, and no nested marker is authored.
- For a `bug`, apply the doc-reflection default from step 3c: the single
  regression scenario is the one sanctioned snippet addition; beyond it, a fix
  that restores the documented contract records `doc_impact_none` and authors no
  new contract text.

A change that alters documented behavior without a corresponding snippet update
(and without a `doc_impact_none` justification or structurally complete
`doc_deferred` record) is not plan-complete.

### 4c. Validate a revision

Before writing a revised plan, apply the task-composition and changed-premise
rules in `sdlc/policy/preparation-artifact-quality`. Refresh the
architectural-cost check and doc reflection under steps 4 and 4b.

### 5. Write artifacts

If the todo stays one delivery, write (using the approved intent artifact and the optional reviewer-approved architecture — the delivery-reasoning artifact plus the pending design snippets authored in `<slug>/work` — as inputs):

- `instrukt todo artifacts write {slug} implementation-plan <content>` — the full plan with tasks, rationale, and build-time verification (unit/integration tests, static checks, and Layer 1/Layer 2 substrate readiness). Never prescribe `verifier`'s Layer 3 `verification-plan`, oracle selection, credential demands absent from `project/<project>/spec/verification-substrate`, or `BLOCKED` conditions; `verifier` derives Layer 3 dynamically at verification time (`sdlc/policy/live-verification`).
  Each task references the intent criteria it delivers and, for Category A work, the feature-spec scenarios it satisfies (`sdlc/policy/preparation-artifact-quality`).

Do not write grounding fields directly. The work record captures provenance; the fact provider derives grounding
and current worktree facts.

If the todo is grouped under step 2's release boundary (a purely technical seam
split preserving the same authorized outcome, a `feature` with an approved
`prd`, or a product/scope split the human has released):

- Create foundational/prerequisite children first and create each child with `instrukt todo create <child> "<child-content>" --kind <k> --approved --group <slug> [--after <dep>]`, one per independently deliverable slice or foundational seam, passing `--after <dep>` at creation for every dependent child (and preserving every still-live prerequisite — omitting already-delivered ones — whenever calling `instrukt todo update --after <live-existing>,<new>`), and handle parent pending contracts per Step 2 (reassignment onto `main` with affected children created held from first revision whenever parent carriers are published on `main` or written ahead under `sdlc/policy/todo-creation-discipline`, or carried in child `input` only when no parent carriers exist on `main`).
- Treat the parent as a stateless holder once children group-reference it. Its retained input artifact is frozen source material; do not plan follow-up writes against the holder.
- Each child's `input` copies the human's constraints and originating-conversation pointer verbatim (`general/policy/human-contract`) alongside the relevant subset of the parent's intent artifact and reviewer-approved architecture-snippet context.
- Treat only the children as prepare/work targets. The parent is a holder and must not be prepared or worked as an implementation item.

If a `change` or `bug` (no approved `prd`) requires a **product/scope split**
that alters or stages delivered product scope and the human has not released
that split, file no children; return the proposed partition, dependency order,
and scope/size rationale to `todo-orchestrator` for human release per step 2.
(Purely technical seam splits preserving the same authorized outcome are
agent-owned under `general/principle/stewardship` and need no human release.)

### 6. Enforce boundaries

- Deliver exactly the intent of the approved artifact (`prd` for a feature;
  the verified input basis, sharpened by `diagnosis`, for a change/bug) and
  preserve the existing documented and working behavior the change touches —
  scope is bounded (`sdlc/policy/preparation-artifact-quality`). A forced technical
  decision that stays within scope follows established behavior; one that would
  shift product or business scope is surfaced to the human.
- Do not rewrite approved or reviewer-approved upstream artifacts unless the plan is blocked by a genuine
  contradiction in those artifacts.
- Do not change todo status beyond the child dependency links needed for a split.
- If blocked by uncertainty, record the blocker and continue with what is known.

### 7. Final step — complete and return to `todo-orchestrator`

When dispatched as a separate specialist role:

- **Atomic plan written:** stamp role completion
  (`instrukt todo stamp {slug} --role-complete`) and inspect
  `instrukt todo show {slug}`. The dispatching `todo-orchestrator` decides
  whether to dispatch an optional `plan-reviewer` or proceed directly to
  thin-slice proof and implementation.
- **Authorized child grouping executed under step 2 (technical seam split,
  `feature` with approved `prd`, or human-released product split):** stamp
  `instrukt todo stamp {slug} --role-complete` from the clean workspace.
  Report the child slugs and dependency order to `todo-orchestrator`. The
  structural holder has no plan review.
- **Unreleased product/scope split proposal awaiting human release (`change` or
  `bug` without approved `prd` where splitting alters product scope):** record
  the proposed partition, dependency order, and scope/size rationale in `log`
  (`instrukt todo artifacts write {slug} log <content>`). Release the clean
  workspace attempt with `instrukt todo stamp {slug} --role-complete` and
  return without filing children. `todo-orchestrator` presents the partition
  for human release and keeps its claim or places `--hold` while waiting
  (`sdlc/procedure/lifecycle/overview`).

## Outputs

1. Atomic case:
   `instrukt todo artifacts read {slug} implementation-plan`.
2. Authorized grouped case:
   child todos carrying the human's constraints and originating-conversation
   pointer verbatim, dependency links, and a stateless holder row with frozen
   input only.
3. Unreleased product/scope split case (`change` or `bug` where splitting alters
   delivered product scope without human release):
   proposed partition and dependency order returned through `todo-orchestrator`
   for human release, with no children filed.

## Recovery

1. If the intent artifact is ambiguous, note the ambiguity in the plan and derive the most
   likely interpretation where it stays within existing authority, marking it
   `[inferred]`. An ambiguous product or business choice the input does not
   settle is returned as a human-owned decision instead of inferred. For a
   `bug`, ambiguity resolves through the `diagnosis`, or is held for the human
   only when it concerns the intended behavior, never by inference (step 3c).
2. If planning reveals the work is not one coherent delivery under the
   scope-and-size gate (`sdlc/policy/definition-of-ready`), apply step 2's
   release boundary and grouping rules — executing agent-owned technical seam
   splits directly, returning only unreleased product/scope splits on a `change`
   or `bug` for human release, and copying the human's constraints and
   originating-conversation pointer verbatim into every child.
3. If a file referenced in an upstream artifact does not exist, verify whether it should be
   created or whether the upstream artifact is stale.

## Discipline

Reserve every scenario binding in `<slug>/work` before drafting tasks — plan-draft step
2d. Skipping it lets a concurrent prepare bind the same scenario in its own
worktree; the plan-review reservation check exists to catch that late, not to
excuse skipping the reservation early.
