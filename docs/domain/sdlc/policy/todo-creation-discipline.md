---
eval: true
description: Read before filing or choosing a kind. Decide whether a todo is needed, ground a change in the target project and challenge unsupported requirements at entry.
---

# Todo Creation Discipline — Policy

## Required reads

- [general/policy/documentation-discipline](../../general/policy/documentation-discipline.md)
- [general/policy/human-contract](../../general/policy/human-contract.md)

## Rules

### Configured runtime operations

Apply these configured action values to the identified assignment and session.

<!-- @config: runtime.read_thread -->

<!-- @config: runtime.message_peer -->

<!-- @config: runtime.inspect_thread -->

<!-- @config: runtime.finish_thread -->

### Progress, hold, or retire

- **Keep active work actionable.** Each active todo has an authorized outcome,
  a concrete next contribution, and an owner able to make it. Judge progress
  by changed evidence, artifacts, or outcomes, not by repeated status checks
  or renewed attempts with the same premise.
- **Hold for a specific unblock condition outside the project's todos.**
  Record the condition, who owns satisfying it, and the address of the
  evidence that releases the hold. A delivery outside the project's todos,
  such as a one-off branch merge or a binary rollout, a scheduled gate, or a
  specific decision from its responsible person can qualify. Another todo's
  delivery never does: that wait is a prerequisite (`--after`). Naming an owner
  for hypothetical future evidence does not make that evidence an actionable
  dependency. Whoever satisfies the condition releases the hold or tells the
  project's coordinator, which releases it once it reads the evidence
  (**Coordinator pauses and retirements**).
- **State whether the hold waits on a person.** Every hold is placed with an
  explicit statement that it waits on a person or that it does not
  (`instrukt todo create`, `instrukt todo update`); there is no default, and
  the placer decides it from what releases the hold. A hold waits on a person
  when lifting it takes something only a person can supply: a decision
  `general/policy/human-contract` leaves with the human, an approval, their
  own release of work they had parked, or an act on something agents have no
  access or authority to perform, such as a host operator's installation or a
  credential. It does not when agents can read the releasing evidence and act
  on it themselves: a branch merge, a published release, an upstream fix, a
  completed synchronization, another session's work. A hold that waits on both
  waits on a person. The holds this policy places for a person's answer wait
  on a person: a discrepancy returned to an originating conversation, scope
  waiting on the platform operator's settlement, and a coordinator's pause for
  a settlement.
- **Correct that statement in place.** When a hold's record shows the value
  wrong, the session that placed the hold or the project's coordinator changes
  it with `instrukt todo update`. The hold and its reason stay as recorded. The
  value is never changed by releasing the hold and placing another.
- **Bound investigation by an obtainable next observation.** Missing evidence
  can justify a concrete, bounded acquisition step. When the available inquiry
  is exhausted and no such step or admissible unblock condition remains,
  record the findings and limits and retire the investigation. Hoping that a
  failure recurs or that useful diagnostics arrive someday is not a hold
  condition. A later occurrence is assessed afresh against its actual evidence.
- **Preserve evidence without preserving speculative work.** Retain findings
  and necessary work products through the supported retirement path. An
  exhausted investigation does not become an icebox item or new
  diagnostic project merely to remain available. Additional machinery must
  independently earn its scope against a current authorized need.
- **Keep retirement distinct from success and abandonment.** An unresolved
  item may retire as unresolved; retirement supplies no diagnosis, approval,
  or delivery verdict. Concrete review, remediation, or delivery work already
  owed keeps its owner and gates. Withdrawing a human-owned outcome follows
  `general/policy/human-contract`; lack of a technical path does not confer
  that authority on the agent.
- **Finish resting and terminal orchestrator threads after handoff or terminal
  state.** Once an orchestrator hands a todo off to `integrate`
  (`--finalize-ready` and `--unclaim`), or once a todo reaches a terminal state
  (`delivered` or `withdrawn`), finish its recorded orchestrator thread(s)
  (`todo-owner`, plus any legacy phase-orchestrator bindings) through
  the configured `runtime.finish_thread` action so they stay quiet, readable,
  and wakeable in place (if kicked back or resumed) rather than archived.
  Complete all record writes and handoffs first when self-finishing, converge
  idempotently on already-finished threads (distinguishing an already-finished
  thread from a failed observation), preserve unfinished human or worker
  obligations, never gate finishing on unrelated resource cleanup, and never
  finish standing agents.
- **Reassess a hold when its basis changes.** Resume when its condition is
  satisfied, complete work whose outcome is delivered, and retire work with
  no actionable continuation under these rules. The existing state label is
  evidence to reconcile, never a reason to preserve the state.
- **A hold's reason is a record; it is never restated.** It records why the
  hold was placed, and stays as written, like any record of a past decision.
  A hold is released only when its condition is met or the work is meant to
  move, never to place another: releasing makes the todo dispatchable at once,
  and the runner claims it before a new hold lands.

### Ad hoc work and workspace placement

- **Where repository work is authored is `general/policy/commits`.** When `modules.todos` is `true` in an adopted project, a todo's orchestrator and the workers it dispatches work in the todo's worktree, created when the orchestrator starts; ad hoc work, pending documentation written ahead for a todo included, uses a short-lived one-off worktree whose exact head is reviewed where owed and submitted to the integrator via `instrukt repo submit`, with mechanical runner reclamation removing the submitted worktree and its branches once merged (`general/policy/shared-machine-resources`), and no agent other than the integrator commits on main. When `modules.todos` is `false` or outside an adopted project, no integrator paradigm is enforced on main and independent review routing still applies where owed.

### Unexpected bugs

Agents report unexpected bugs encountered during their work, with observed
behavior and its expected contract under this policy's evidence standard,
through the front door `instrukt bugs report` under `general/procedure/bug-reporting`.
They check existing work and add evidence there when it already owns the defect;
reporting does not authorize widening the active implementation. When main is
red, the integrator judges whether the failure warrants a bug and files it
once, deduplicated, while preserving the existing restoration obligation.

### Before filing

1. Can you finish it here? Do authorized documentation work and bounded
   edits with a known approach directly under `general/policy/commits`.
   If you need no plan, builder or handoff for that edit, file nothing.
2. Is the need already covered? Check existing capabilities and live work
   under `general/procedure/repository-authoring`. Reuse or amend what fits.
3. Which project owns the missing behavior? Establish that before filing.
   If you lack evidence, investigate or ask for the missing fact.
4. What outcome is authorized, for whom and why? What have you added?
   Trace each requirement to its source. Remove unsupported requirements.
   Preserve the origin and explicit constraints. Leave proposed solutions
   out of features and changes. The todo owner investigates and designs.
5. Which kind fits?
   - Feature: the goal is agreed but product choices still need the human.
     Name the open choices.
   - Change: read the target project's current `AGENTS.md` in full. Identify
     the relevant contracts and existing behavior that establish the scope.
     The functional difference must be settled. If you cannot establish
     that, investigate before filing. Missing context alone is no reason
     to file a feature.
   - Defect: use `instrukt bugs report` with the broken contract and evidence.
   - Task: a prepared external action with no repository edits.
6. What must happen first? Use prerequisites for other todos, a hold for a
   concrete outside condition and the icebox for parked ideas. Keep an
   unsettled goal out of active work.

### Decide before creating

- **Pending contracts are written ahead of implementation (and before any
  optional formal plan is drafted).** Who writes them is
  `general/policy/documentation-discipline` (Functionality is doc-driven): the
  creating session when it holds context a handoff would lose, otherwise the
  claimant (`todo-owner`, acting directly as the continuing engineering
  owner — or through optional specialist workers it dispatches — in the todo's
  worktree). A creating session
  writes them as pending carriers naming the todo, in a one-off worktree under
  `general/policy/commits`, commits with `instrukt repo commit --todo <slug>
  --review` (they owe that independent review),
  has the head independently reviewed, submits the head to the integrator via
  `instrukt repo submit` (leaving post-merge worktree and branch cleanup to
  mechanical runner reclamation under `general/policy/shared-machine-resources`),
  and files the todo held, its reason naming that
  branch's merge onto main. The todo's worktree exists only once its
  orchestrator starts work. Review evidence binds the committed revision; the
  author's declaration is not an independent review.
- **Documentation impact remains agent judgment.** The agent identifies the
  required pending contracts or records an explicit `doc_impact_none` basis.
  Neither workflow derivation nor a creation command grades prose or infers
  semantic documentation impact.

- **A todo enters the lifecycle once its outcome has converged.** Contracts
  still to be written or reviewed are preparation work (above) and never delay
  filing. An outcome still forming does not enter the lifecycle.
- **Record intent for both kinds.** In `input`, preserve the outcome,
  affected people, purpose, observable success, constraints and origin
  (`general/policy/human-contract`). Distinguish binding contracts from
  human decisions. Leave implementation, architecture and proposed technology
  to the todo owner's investigation. A provider in use does not make that
  provider a requirement.
- **Choose the starting kind using Before filing.** A feature can capture
  agreed intent and the decisions still open for intake once the project
  is established. It needs no advance solution investigation. For a change,
  the complete current project instructions must already be in context
  verbatim or be read now. Check the relevant rules they point to and the
  closest existing behavior. Cite the evidence that bounds the requested
  difference, without prescribing the solution. If the project context is
  missing, recover it before classifying a change. Technical uncertainty
  alone neither makes a feature nor authorizes a change.
- **Place a filing by what it waits on.** Converged work waiting on another
  todo declares that prerequisite at creation (`instrukt todo create`), and
  leaves the wait on its own when the prerequisite delivers. When updating
  prerequisites later through `instrukt todo update`, preserve every still-live
  prerequisite and omit already-delivered ones (check command help for exact
  flags per `general/policy/command-contract-read`). Converged work waiting on
  a concrete condition outside the project's todos — the merge of a branch
  carrying its written-ahead contracts included — is created held
  (`instrukt todo create`), its reason naming that condition and its hold
  stating whether it waits on a person under the hold rules above, so it is
  held from its first revision.
- **Partition grouped children without losing ordering or pending contracts.**
  When splitting an existing todo into grouped children through
  `instrukt todo create` (which permanently converts the parent into a
  stateless structural holder with frozen source `input`, while each child
  carries its own prepare/work track):
  1. Read the parent's full authorized scope first; each child partitions the
     parent's existing scope without adding functional or business scope absent
     from the parent, and copies the recorded constraints and
     originating-conversation pointer unchanged into its `input`
     (`general/policy/human-contract`).
  2. Create foundational or prerequisite children first and declare every
     dependent child's prerequisite ordering at creation time (grouping adds no
     dependency edge on its own); later prerequisite updates follow the rule
     above.
  3. Reconcile parent pending documentation cleanly before proceeding. Because
     grouping rewrites pending carriers only in the caller's working tree and
     each child's worktree starts from canonical `main`: (a) whenever parent
     pending carriers are already published on `main` (or whenever publishing
     partitioned carriers ahead), create affected children held from their
     first revision naming the reassignment branch's merge onto `main` and
     publish the partitioned carriers onto `main` through the written-ahead
     one-off worktree, independent review, and `instrukt repo submit` path
     above so no parent markers remain orphaned on `main` and no foundation
     delivery folds dependent contracts prematurely; (b) when parent pending
     documentation exists only locally (absent from `main`), either publish it
     ahead via path (a) or carry each child's contract slice in its `input` for
     authoring in `<child>/work`.
- **Run the bounded creation check before every `instrukt todo create`.** It
  is the live-work check of `general/procedure/repository-authoring`: the
  todos with each plausible match's `input`, non-todo worktrees and branches,
  open pull requests and unsettled threads, read-only. A filing runs it as ad
  hoc work does.
- **Use what the check finds.** Do not create a todo when the work is already
  plainly covered. When a small addition belongs in an existing `change`,
  `bug`, or `feature` that has not started build, route it to that todo's live
  claimant for amendment; when the todo is dormant and unclaimed, amend it
  directly in the session that found it. The check and any amendment concern
  live work; parked intent is re-grounded when it is picked up. Do not create a
  sibling merely to bypass artifact authority. A separate todo is warranted when
  the work is independently shippable, substantial in its own right, or the
  related todo is already building or finalizing.
- **Do not infer a platform gap from missing automatic action.** When a report's
  premise is that no role automatically owned the next move, establish which
  agent observed the condition, which existing procedure governed its recovery,
  what that agent attempted, what it changed before retrying, and the exact
  sanctioned step that failed. If the deliberate agent-owned recovery path was
  never attempted, execute or route that path and create no todo. Keep three
  facts distinct: an observation that an action failed, a diagnosis that the
  recipient cannot progress, and evidence that the platform lacks a required
  capability.
- **Apply the same decision across projects.** Verify the target project's
  responsibility and your authority to work there. A different working
  directory alone neither requires a todo nor grants permission to edit.
  Follow `general/policy/documentation-discipline` for cross-project
  documentation. For authorized bounded edits use the target project's
  ad hoc worktree and review route. If a todo is warranted, run creation in
  the owning project. Resolve uncertain ownership before filing or dispatch.


- **Documentation-only work creates no todo.** It executes in context under
  `general/policy/documentation-discipline`; when a snippet enters
  consideration, `general/procedure/doc-snippet-authoring` owns the authoring
  gate.


- **Fix bounded findings in context.** A `change` todo whose work meets the
  bounded-finding criteria of `general/policy/commits` may still take the
  in-context path at prepare entry (`sdlc/procedure/lifecycle/overview`).

- **Use the todo's `log` artifact for a breadcrumb.** A minimal FYI that
  changes neither scope nor a decision does not justify a new todo or a rewrite
  of `input`, `prd`, or `implementation-plan`.
- **Process-layer work follows ordinary agent-owned intake.** A proposed change
  to lifecycle state, gate composition, review lanes, or todo semantics may be
  filed from authorized intent or from applicable principles applied to
  verified substrate. The process contract is authored doc-first during
  preparation and independently reviewed. Escalate only an underlying
  consequence that `general/policy/human-contract` assigns to the human; never
  send the process mechanism itself for human approval.
- **File human-attended work from an eligible originating conversation.** When
  a human is directing the filing in conversation, run `instrukt todo create`
  directly from an eligible session holding that conversation — confirming it
  can both create the todo and amend its own filing in the owning project —
  rather than launching a separate cold thread to file on its behalf; if the
  current session fails that check, follow the filing-ineligibility response in
  `general/policy/human-contract`. Agent-originated work with no human lineage
  is filed directly by its owning agent session as usual.
- **Declare genuine human involvement only on the filing act.** An agent filing
  while a human is present in the conversation uses the creation surface's
  involvement declaration. The recorded value is resolved from the human's
  observed presence, so a declaration made after they have gone records the same
  agent-initiated value that omitting it records, and the filing proceeds either
  way. A session binding, parent todo, or preceding act never supplies the
  filing's value. Use `--human-involved true|false` on `instrukt todo create`; the declaration
  is audit-only and supplies no authorization.

- **Read the questions before writing.** Start with `instrukt todo create`
  using the proposed slug, intent and kind. It shows Before filing without
  writing. Answer against the sources, correct the request or stop, and
  use the completion instruction it prints only if filing is warranted.
  Creation writes the item and its first `input` version together in the
  local record. The runner dispatches eligible work under module enablement,
  pickup policy and the workflow's current obligation; creation supplies no
  approval or completed preparation.

- **A filing exists once its command confirms local creation.** Inspect the
  command outcome before preparing it, writing artifacts or releasing a hold.
  GitHub reflection follows the work-record contract: saved record changes
  are reflected from the local record.

- **Failed integration checks stay with the integrator.** A red candidate
  remains unpromoted; the integrator reads the result and chooses remediation
  under the integration gate. A red canonical branch is reverted through the
  gate before its cause is repaired in separate work. A failure returned to
  a todo carries the check evidence as findings; it is not an automatically
  diagnosed bug or permission for a second filing mechanism.

### Ground every defect claim in evidence

The terms below are defined in `sdlc/concept/defect-evidence`.

- **A worker's observation is decided by the session that governs it.** A
  worker is a session executing one job for a governing session it reports back to: a
  builder, reviewer, verifier, or consulted peer. What it notices
  outside that job reaches the governing session as an observation — what it
  saw, where, and how it came to see it — through the channel its own
  procedure names, or else in its final report. The governing session decides
  each observation under this standard. A build's entries and a verifier's
  pre-existing observations are decided by the continuing engineering owner
  (`todo-owner`) directly (`sdlc/procedure/lifecycle/work/deferrals`): deciding
  them, and creating or filing what this policy admits, happens before
  finalization.

- **A defect contradicts a current contract.** A defect is observed behavior
  that a current contract states otherwise: a snippet without pending
  ownership, or the declared outcome of the surface that misbehaved. Its fix
  restores what that contract says, correcting any lower text that contradicts
  it on the way. A bug report states that contract and how the behavior breaks
  it. Where
  no current contract states the expected behavior, it is not a defect,
  however real the failure. If the behavior is wanted, apply Before filing
  to the request. Otherwise there is nothing to file. Evidence shows what
  happened. The contract shows why it is wrong.
- **A filed defect claim carries its evidence.** A todo whose premise is a
  defect, or a defense against one, cites an occurrence or a dangerous path,
  and is filed by its kind: a defect through
  `general/procedure/bug-reporting`, a defense as the work it is. A claim that can cite neither stays an observation with the
  session that holds it.

- **A bug report keeps what was observed apart from what it concludes.** It
  carries the observations and their addresses first, and any causal account
  apart from them: each transition with its evidence, the alternatives checked,
  and what remains unknown, or the statement that the cause is not established.
  Filing does not require a completed diagnosis. An account that is present lets
  the investigation open its sources and build on what they show
  (`sdlc/procedure/lifecycle/prepare/diagnose`).

- **Every durable todo record honors public-surface privacy from its first
  write.** Keep slugs, titles, `input`, observations, comments, and artifacts
  within the destination's privacy boundary
  (`system/policy/public-surface-privacy`). A filing states the outcome and
  constraints in the filer's words and points to the originating
  conversation; what the human said there is never quoted into it. Account
  for eventual reflection before creating even a held record. Route unsafe disclosures through
  `general/procedure/exposure-response` before filing.

- **What a human asks for themselves is authorized intent, not a defect
  claim.** It is filed by its content under the rest of this policy, and
  preparation recovers it from the creating session and never retires it for
  lacking defect evidence. A human's acknowledgement of an agent's proposal to
  file leaves the claim agent-originated; it still owes evidence.

- **Preparation decides.** The filer establishes that its evidence exists and
  does not classify the claim. Preparation judges it at the entry audit, before
  spending further work, by opening a cited occurrence's address
  and confirming it shows the claimed defect in real use, or by confirming each
  step of a cited dangerous path against current sources: the actor holds that
  access, the surface permits that act, any real-use input is shown, and the
  consequence meets the bar. A claim whose evidence holds is processed; one
  without evidence, or whose evidence fails a check, is retired. Confirming
  cited evidence is preparation's work; supplying evidence the filing lacked is
  not.

### Audit at preparation entry

- **Audit before deriving from `input`.** At preparation entry, read the mechanically
  stamped creation record and the current `input`, establish the owning
  project, repeat the bounded creation check, apply the governing creation and
  process-authority contracts, and confirm that functionality work carries its
  required pending documentation, written by whoever holds the awareness —
  the claimant has it written now when the creating session did not
  (`general/policy/documentation-discipline`). The record establishes the
  filing actor, originating session, observed human involvement and input
  version; it does not prove which sources or queries the creator consulted.

- **Compare human-lineage `input` once at preparation entry.** `input` is the
  intent record for every kind, including work with a supplied plan. For work
  with human lineage, the first non-author claimant compares the filed outcome,
  material constraints, and final direction once through `runtime.read_thread`
  against its authorizing human conversation:
  - normally, the relevant turns of the human's actual originating conversation
    — tracing past any splitting or relaying session, and for a grouped child
    following its recorded origin pointer back to the root human conversation
    (`general/policy/human-contract`); or
  - when `log` records that the current `input` version carries a
    platform-operator settlement via the project's standing coordinator —
    whether a material revision or a confirmation that the existing `input`
    stands unchanged — while that originating conversation remains unreachable,
    the project's standing coordinator thread for the operator-settled scope
    (preserving the original originating-conversation pointer on the todo,
    resuming only the settled and clearly authorized scope, and holding any
    scope still left unresolved).
  Do this read-only as part of entry audit: dispatch no separate outsider
  checker, record no `--intent-checked` stamp, and do not rewrite human-lineage
  `input` on your own authority. **The session receiving the human's decision
  records it** (being human-attended alone supplies no authority): during
  attended intake, unchanged intent leaves `input` unchanged; when the human
  materially refines product intent in that conversation, the attended
  `todo-owner` records the new direction in `input` — retaining prior version
  history, the original originating-conversation provenance and constraints,
  and identifying the authorizing conversation — and `prd-reviewer` verifies
  that newly recorded delta once against the authorizing conversation.
  Unattended claimants still follow the origin-return and verified-settlement
  rules below. Leave conversation content in the runtime:
  write only a concise, publishable summary and release condition into
  work-record fields that external issue tracking or record reflection
  publishes (such as hold reasons, review findings, or `log`), never verbatim
  conversation excerpts or private runtime paths. When the comparison finds a
  concrete discrepancy — an unsupported addition, a dropped restriction,
  a revived rejected direction, a contradiction with what was agreed, or
  a required human decision left open or assumed without authority —
  place a hold on only the affected work with `instrukt todo update`, stated
  as waiting on a person and naming the publishable discrepancy and its release
  condition (a revised `input` from the authorizing settlement when material
  intent changes, or a confirmation in `log` when the existing `input` stands
  unchanged), release any execution claim you hold (`instrukt todo update
  <slug> --unclaim`) once the hold is recorded so settlement restores normal
  pickup, and return the conversation-grounded evidence and a recommended
  resolution to the actual originating conversation through
  `runtime.message_peer`. The actual originating conversation corrects a
  misrecording or resolves any new choice with the human:
  - When that originating session can mutate the todo directly, it writes the
    corrected `input` if material intent changed — or records confirmation in
    `log` if the existing `input` stands unchanged — and releases the hold with
    `instrukt todo update <slug> --release` (or withdraws the todo if the human
    abandoned the outcome). Because the claimant released its claim before
    pausing, the unheld todo is immediately eligible for normal pickup, or the
    origin may wake the retained claimant directly.
  - When that originating session cannot mutate the todo directly — for
    example, on a split child filed by another session or from a session whose
    role grants do not reach that todo — it settles the resolution with the
    human in that originating conversation and notifies the claimant through
    `runtime.message_peer`. The claimant wakes, verifies the human-confirmed
    resolution directly in that originating conversation through
    `runtime.read_thread` (never acting on a peer message alone), records only
    that verified human-confirmed outcome in clean, publishable form into
    `input` if material intent changed — without pasting raw conversation
    excerpts or private runtime paths — or records a publishable confirmation
    in `log` if the existing `input` stands unchanged, or withdraws the todo if
    the human abandoned the outcome, while the hold remains active, never
    altering or inventing intent of its own, then releases the hold
    (`instrukt todo update <slug> --release`) and either resumes with
    `instrukt todo work <slug>` or leaves the unclaimed todo for normal pickup.
  - When the originating conversation is unavailable or unreachable, continue
    what is clearly authorized. For any remaining unresolved human-owned scope,
    place a hold naming the publishable unresolved scope and that release waits
    on platform-operator settlement in the standing coordinator's thread,
    release any execution claim you hold (`instrukt todo update <slug>
    --unclaim`), and route only that unresolved scope with a recommended
    resolution to the project's standing coordinator
    (`sdlc/procedure/lifecycle/coordinate`, `general/principle/origin-routing`).
    Once the operator settles it in the coordinator's thread, any material
    intent change lands in `input` first in clean, publishable form —
    preserving the original originating-conversation pointer on the todo and
    without pasting raw conversation excerpts or private runtime paths, written
    directly by the operator or recorded by the retained claimant after
    verifying the operator's answer in the coordinator's thread through
    `runtime.read_thread` — while the existing `input` stays untouched when
    confirmed unchanged (or the todo is withdrawn when the operator abandons
    the outcome). For either a revised `input` or a confirmed unchanged
    `input`, record a concise, publishable `log` note stating that the current
    `input` version carries the platform operator's settlement via the
    project's standing coordinator; only then is the hold released (by the
    coordinator or by the claimant once it records the update), leaving the
    unclaimed todo eligible for normal pickup or ready for the claimant to
    resume with `instrukt todo work <slug>`. On re-entry, that `log` note tells
    the claimant to verify the operator-settled scope against the project's
    standing coordinator thread (resuming only the covered and clearly
    authorized scope and holding any scope still left unresolved) rather than
    blocking again on the unreachable originating conversation.
  Agent-originated work with no human lineage skips the human-origin comparison.

- **Repair before retiring.** Correct the project, missing documentation,
  dependencies, or other repairable operational omission in place — and for
  agent-originated work without human lineage, its input; a discrepancy in
  human-lineage input returns to the originating conversation rather than being
  rewritten on a downstream agent's own authority. Retire only a confirmed duplicate, an owner that cannot
  be corrected in place,
  process intent defensible from neither authorized intent nor applicable
  principles, a defect claim carrying neither the evidence nor the human
  request that grounds it, an input for which no defensible intent remains, or
  work with no actionable continuation under this policy. A
  human-owned consequence is repaired by returning only that consequence to
  its owner; technical process intent remains agent-owned. Scheduling and
  `hold` state do not decide validity.
- **Re-compare only on a material new `input` version.** Once a human-lineage
  `input` version has cleared preparation entry against its authorizing human
  conversation above, only a material revision to `input` receives a fresh
  read-only comparison on the changed direction under the same
  authorizing-conversation rule (for an attended intake refinement,
  `prd-reviewer` checks that delta once against the authorizing conversation
  without repeating the original entry comparison); revising a derived
  requirement, architecture, or plan leaves the earlier comparison intact.

- **Challenge the scope before designing.** The `todo-owner` independently
  derives the requested behavior from the origin and the governing contracts.
  Check what authorizes each consequential requirement, including anything
  the brief adds without contradicting the request. Apply the discrepancy
  rule above to unsupported scope. Route genuinely open product choices
  to feature intake. A suggested mechanism is a hypothesis.
  Trace the existing capability across the relevant systems and identify
  the gap before choosing an approach. Give a design peer the problem,
  verified constraints and primary sources (`sdlc/policy/peer-invocation`).
  Do not frame the challenge as how to implement a proposed solution.
- **Confirm the route at entry.** The `todo-owner` applies Before filing
  independently, including the project reads for a change, before dispatching
  even a fast-track build. Observable
  behavior determines documentation obligations. Complexity and blast radius
  determine engineering depth. Neither alone calls for product decisions.
  Revisit the kind when preparation exposes a mismatch. A routing correction
  changes no intent and does not repeat a cleared origin comparison. A
  discrepancy in the intent itself follows the origin path above.
- **Perform the kind's deeper landscape judgment at its actual phase.** These
  checks are not equivalent and do not all occur at creation:
  - `feature` — intake reconciles the broader todo landscape before scoping
    (`sdlc/procedure/lifecycle/prepare/intake`).
  - `bug` — the entry audit retires an exact-defect duplicate before
    investigation: another bug todo with the same root symptom, not merely the
    same file or area. The todo that is further along survives; between equals,
    the earliest created, then the lexically first slug. The survivor's `log`
    or live claimant receives any observation it lacks. Plan drafting
    later handles broader overlap (`sdlc/procedure/lifecycle/prepare/plan-draft`).
  - `change` — plan drafting handles broader overlap before planning
    (`sdlc/procedure/lifecycle/prepare/plan-draft`).
  - `task` — only the bounded entry audit exists; deep task-landscape
    reconciliation is not implemented.

### Reconcile a flagged live todo

- **Any observer may flag a policy conflict to a todo's live claimant.** A
  flag is a challenge, never a verdict. The first message is complete: it
  identifies the todo, the source address grounding the concern, the section
  of this policy under challenge, and this reconciliation section. It carries
  addresses, not rewritten instructions or a proposed outcome.

- **Communication precedes a dispatch brake.** When the todo already has a live
  claimant, deliver the complete flag to that claimant first — through the
  session conversation with the configured runtime message instruction — and wait for its response. The response closes the loop:
  it confirms what was understood and reveals whether derived work is already
  contaminated. The claimant normally chooses and records its exit. A log is
  durable evidence after understanding; it is never a substitute for delivering
  the flag.

- **A flag binds only a live claimant.** An unclaimed todo has no message-based
  flag path and consumes no active preparation effort; its next claimant must
  apply the entry audit before deriving from it. The recorded creator is
  audit evidence, not a guarantee that the creator is still reachable.

- **The claimant pauses preparation immediately.** It advances no phase,
  dispatches no new child, and does not act on child output produced for the
  challenged premise until it has analyzed the concern and chosen one of the
  following exits. A child already mid-turn may finish; send it a stop-work
  instruction only when the challenge plainly makes its current work unusable.
  - **Defend.** Point to the grounded creation check and landscape evidence.
    A defense is not a request for the flagger's permission: after sending the
    grounded basis, the claimant resumes preparation. A permitted follow-up
    reopens the pause once.
  - **Hold.** Hold the todo with `instrukt todo update`, stating whether the
    hold waits on a person, to set the todo's automatic dispatch brake, then
    write the flag's source address and the reason the premise may become valid
    later to the todo's `log` artifact. The log retains the reason for parking
    and the reconciliation breadcrumb.
  - **Stand down.** Settle the claimant's preparation children through their
    recorded sessions. Before releasing the claim, make the todo tell the truth
    by holding it with the log entry above, or — for agent-originated work
    without human lineage — amending `input` to carry the reconciliation; a
    discrepancy in human-lineage `input` returns to the originating
    conversation under **Compare human-lineage `input` once at preparation
    entry** above rather than being amended on a downstream agent's own
    authority. Only then run
    `instrukt todo update <slug> --unclaim` and confirm its outcome, then record
    the settled assignments and handoff. Apart from
    finishing completed todo orchestrator threads, the runtime owns session
    ending and cleanup. A bare release is forbidden: it
    returns the suspect premise to the runner with less context and recreates
    the same preparation waste.
  - **Retract.** For work that is truly invalid — including doc-only work,
    process work defensible from neither authorized intent nor applicable
    principles, or a confirmed duplicate — settle the claimant's children, run
    `instrukt todo update <slug> --unclaim` and confirm release, then record the
    child assignments' disposition. Run
    `instrukt todo remove <slug>`. Inspect the command outcome and record;
    a refusal leaves the work unwithdrawn. Removal retains the item and its
    evidence during the work record's recovery window and releases working
    resources. The withdrawing agent removes that slug's pending markers in a doc commit;
    nothing removes them automatically. Record unresolved cleanup rather than
    claiming it complete, and record the lane's handoff. Once removal, handoff,
    and all record writes are confirmed, finish the withdrawn todo's recorded
    orchestrator thread(s) through the configured `runtime.finish_thread`
    action under the terminal-finishing rule above. Apart from finishing
    completed todo orchestrator threads, session ending and cleanup belong to
    the runtime.

- **External hold is the unreachable-claimant fallback.** Only a proven delivery
  failure or other authoritative evidence that the claimant cannot answer —
  never silence or impatience — permits the observer to set `hold` with the
  grounded reason. That hold is only a brake against future dispatch while
  session recovery resolves the claimant; it neither stops the current agent nor
  proves that agent stopped. Route claimant recovery as a separate act. The
  project's coordinator pausing work for a settlement is a separate case,
  governed by **Coordinator pauses and retirements** below.
- **The flagger does not select or negotiate the exit.** Except for the
  unreachable-claimant dispatch brake above, after the complete
  flag, it may send at most one source-grounded, address-only follow-up when a
  defense exposes a specific unresolved contradiction. When that follow-up
  arrives, the claimant pauses again and answers by choosing another exit or
  maintaining its defense. A grounded defense with no follow-up is the only
  conversational settlement; flagger silence leaves nothing pending. For
  every state-changing exit, the flagger reads settlement from the todo
  record: the hold and its log entry, the amended `input`, or removal.
- **Deadlock is held, never routed.** Deadlock exists only when the claimant
  maintains its defense after the permitted follow-up and the flagger still
  cannot reconcile the conflict. The flagger preserves the conflict unresolved,
  states both sides' grounding in its final turn, and goes idle
  (`general/principle/autonomy`); it routes the conflict to no other party and
  never manufactures human ownership for it. Only a surviving decision that
  `general/policy/human-contract` independently assigns to the human is left
  in that idle turn, as one live question. A resolved defense, hold,
  stand-down, or retraction does not become human clerking.

### Withdraw your own filing

- **A filer withdraws its own filing once its premise fails.** When the
  session that filed a todo establishes that its premise does not hold, it
  owns the retraction rather than leaving the live claimant to rediscover it.
  Communicate the evidence through the configured runtime message instruction to the recorded
  claimant and workers; observe their status through the configured runtime status inspection instruction
  and settle their current work before release and removal. A hold brakes
  future dispatch and does not establish that current work stopped. Once the
  claim is released through `instrukt todo update <slug> --unclaim` and release is
  confirmed, record the claimant and worker handoffs, then run
  `instrukt todo remove <slug>` and inspect its outcome. The withdrawing agent
  removes the slug's pending markers in a doc commit; nothing does so
  automatically. Once removal and all record writes are confirmed, finish the
  withdrawn todo's recorded orchestrator thread(s) through the configured
  `runtime.finish_thread` action under the finishing rule above.

- **Only an agent-originated filing is the filer's to withdraw.** A filing that
  carries a request a human made themselves is withdrawn only by that human,
  or on a settlement returned through an origin under **Coordinator pauses and
  retirements** below: abandoning an intended outcome is theirs
  (`general/policy/human-contract`). A human's acknowledgement of the agent's
  proposal to file does not make the filing theirs.

### Coordinator pauses and retirements

The project's standing coordinator (`sdlc/procedure/lifecycle/coordinate`)
acts on todos it does not hold, within these bounds alone.

- **A pause waits for a named settlement.** When work it returned to an origin
  (`general/principle/origin-routing`) must not advance until that origin
  answers, the coordinator sets `hold` on the affected todo, stated as waiting
  on a person, with a reason that names what releases it, and tells the live
  claimant, which stops building on the challenged premise at its next safe
  point. The coordinator releases the
  hold when the settlement is applied. It pauses only the work the settlement
  concerns and never parks work without its release.
- **A stated unblock condition is released once it is met.** A manual hold
  whose reason names a condition outside the project's todos and the address
  of the evidence that releases it is the coordinator's to release, whoever
  placed it. Whenever it is woken, the coordinator reads that address for each
  such hold and releases the hold with `instrukt todo update <slug> --release`
  when the evidence shows the condition met, inspecting the outcome. It
  releases none on age, on a message alone, or on its own judgment that the
  condition stopped mattering, and a hold whose evidence it cannot read stays
  as it is.
- **A hold's statement of who it waits on is corrected once it is wrong.**
  Whether a hold waits on a person is the coordinator's to correct, whoever
  placed the hold. Whenever it is woken, the coordinator reads each hold's
  reason against the value it records and corrects a value that **State
  whether the hold waits on a person** above contradicts. A hold whose reason
  names no readable evidence keeps the value it has.
- **A redundant agent filing is retired by the coordinator.** A todo that
  agents filed and that duplicates another carries no person's request. The
  coordinator writes into the surviving todo's `log` what the redundant filing
  carried that the survivor lacks, with its source, and then withdraws it on
  the path below.
- **A settlement is the origin's record.** A settlement counts when the actual
  originating session of any todo the return concerns — tracing past any
  splitting or relaying session via the origin pointer carried in `input`
  (`general/policy/human-contract`), or the session the todo's creation record
  names when no distinct origin pointer exists — writes the agreed outcome into
  that todo's `log`, or, when that originating session cannot mutate the todo
  directly, confirms it in that originating conversation as verified through
  `runtime.read_thread`. The coordinator checks the version's recorded writer
  or reads that originating conversation directly; a peer message tells it only
  where to look. Where the platform operator is the origin because no
  originating human conversation was reachable, the operator's answer in the
  coordinator's own thread is the settlement. An outcome from any other session
  is no settlement.
- **A settlement is applied as recorded.** The coordinator resumes, changes or
  withdraws each todo the settlement names, one todo or several, including one
  that carries a person's request: the origin is where the people concerned
  decided it. A todo it retires outright, such as one whose requester adopts
  an existing solution, leaves no survivor. Every other affected origin
  receives a closure notice from which its person can still steer.
- **Withdrawal settles running work first.** The coordinator has the live
  claimant settle its running work and release its claim, and confirms the
  release; a claimant that cannot answer has its unreachability established as
  above. Only then does it run `instrukt todo remove <slug>` and inspect the
  outcome, and once removal and all record writes are confirmed, finish the
  withdrawn todo's recorded orchestrator thread(s) through the configured
  `runtime.finish_thread` action under the terminal-finishing rule above. The
  withdrawn todo's pending markers live in its own `<slug>/work` branch and
  leave with it; a marker naming it in another live todo's branch is removed by
  that todo's claimant, to which the coordinator points it.


### Read authorship from the creation record

- **Never infer authorship from account identity.** Read the recorded filing
  actor and originating session together with the input's writer provenance.
  GitHub account identity alone does not identify who authored the work.

## Rationale

Creation is locally atomic; GitHub reflection may finish later without
undoing accepted local work. Inspecting each command's actual outcome keeps
dependent acts from assuming a filing or remote reflection that did not occur.

Keeping an item alive spends attention and invites further work. An unresolved
question alone justifies neither expense. Concrete next contributions and
unblock conditions keep the workflow tied to an achievable outcome; retained
records preserve what was learned without turning uncertainty into permanent
work or speculative infrastructure.

The evidence for a change bounds the outcome while leaving the engineering
investigation with the todo owner. The live-work check catches overlap.
Comparing the record with its origin once at entry catches unsupported
additions, omissions and contradictions before they shape a design brief.
The originating session can resolve discrepancies with the human.
Parked intent is checked against current code and docs at pickup. A revised
plan alone does not reopen the source comparison.

Documentation-only work stays in its live authoring context because a todo
would dispatch a fresh worker that never saw the conversation which made the
content correct. Re-deriving that intent cold destroys the information the
handoff was supposed to preserve; routing it in context avoids the loss rather
than merely saving lifecycle ceremony.


The absence of an automatic actor proves only how the system is arranged. When
the contract assigns recovery to an observing agent, filing automation from
that absence erases the agent's unattempted responsibility and turns a missed
procedure into product scope. Requiring the failed sanctioned step preserves
the difference between an observed symptom and a missing platform capability.

A worker sees one job's slice of the system and cannot judge how a defect is
reached or what it costs; the session governing it holds the wider frame, and
preparation judges a claim independently of the filer's stake in it. The
evidence requirement attaches to the premise rather than the todo kind because
a guard filed as a `change` adds the same conjectural code a bug fix would.

Kind routes the work, and evidence cannot choose it: a real failure proves that
something happened, never that a contract forbids it. The bug lane spends an
diagnosis and its challenge on finding why behavior departs from its contract; when
no contract states the wanted behavior, that diagnosis rediscovers the gap and
the work still needs the contract authored first, as a change does. Naming the
violated contract at filing makes that difference visible before the lane is
entered.

Communication comes before a state brake because only the claimant can report
what it understood and whether its current derivation remains usable. A hold is
still necessary when that feedback path is provably unavailable, but it carries
one narrow fact: future dispatch is paused. It says nothing about the current
agent's state, so recovery remains a separate owned act.

An observer who can name a violation needs a consequence it can trigger, or
naming it changes nothing. A live-claimant flag supplies one at the moment cost
is being incurred: preparation pauses, while the claimant retains judgment over whether
to defend, hold, stand down, or retract. Restricting the flagger to addresses
and one follow-up prevents a challenge from becoming a parallel
orchestration. Holding an unresolved defense where it arose, with only what
the human contract assigns to the human left as a question, keeps every
technical disagreement out of the human's attention without inventing a
channel that may not exist.

The flag serves an observer of someone else's filing. The filer of a disproven
filing holds the reasoning the filing came from; the claimant only derived from
it and cannot judge the withdrawal better. Flagging instead would leave a
session working a premise its author already knows is false.

The message-based flag is deliberately not durable todo state. It protects
actively prepared work, where a claimant exists and effort is being spent.
Unclaimed work is protected by the mandatory entry audit when preparation
next begins.

A failed candidate stays with the standing integrator, which owns the
verification and recovery decision. The work record preserves its evidence;
neither a check result nor an automated filing supplies a diagnosis.

Work that converges across separately commissioned todos is visible to no
claimant; only the project's coordinator sees it. A pause it cannot place
would let a todo keep building what its origin may yet retire, and a
settlement only each claimant could apply would leave superseded work behind.
The coordinator's acts stay bounded to what fleet attention needs: a pause
names its release, the claimant still stops its own work, and withdrawal still
settles running work before release and removal, so a claim never outlives
the work it covers. A person's filing is withdrawn on a settlement because the
people concerned decided it through an origin; the closure notice and the
work record's recovery window keep that decision correctable by every other
person it affected. Only the origin's own record or its conversation read directly through the
runtime can show it decided: messages between agent threads carry no
authenticated sender, while the work record names the session that wrote each
version and reading the originating or coordinator thread directly establishes
what the person decided. A duplicate that agents
filed is the coordinator's to retire because no claimant sees the other
filing and no person's intent rests on it; folding its evidence into the
survivor keeps what it found.

Each placement answers a different question about why work is not moving. A
prerequisite clears itself when the todo it names delivers, so a hold standing
for one waits on someone to remember it. A hold is the only record that keeps
converged work in the lifecycle, paused, with the condition it waits on visible
to everyone reading the work. Contracts still to be written are work, not a
forming outcome: held on the merge of the branch that carries them, the todo
waits visibly on a named condition; unheld, its claimant has them written. Pending carriers on main need no
open worktree: the todo's worktree is created when its orchestrator starts, so
written-ahead work leaves no checkout waiting for a worker. Holding the work as
it is created leaves no moment in which the runner can pick it up unheld. A hold whose
evidence has arrived pauses work that is free to move; the coordinator is the
one standing reader of every todo's hold, and releasing on the evidence the
hold itself names applies the condition as recorded rather than judging it, so
no placer's absence keeps the work waiting.

A hold says that work waits; it does not say on whom. Read as a person's wait
by default, every pause for an upstream release or a branch merge lands in
front of a person who can do nothing about it, and the holds that do need them
are lost among the rest. Read as nobody's wait by default, a decision only
they can make stops reaching them. So the placer states it, with no default,
at the moment it knows what releases the hold. The statement is a judgment
about the reason, and a reason outlives its placer: the coordinator, already
the standing reader of every hold, corrects it in place, because releasing a
hold to place a corrected one hands the todo to the runner in between.

## Scope

All todo creation and preparation, every kind, every human or agent creator,
every observer that flags a live claimant, every filer that withdraws its own
filing, and the project's coordinator when it pauses or retires work under
this policy.

## Enforcement

- A todo created without the bounded check, in the wrong owning project, for
  plainly duplicate or amendable work, for in-context work, or for process work
  with no defensible intent or principled basis violates this policy.
- A filing by a session whose job carries no filing, or a defect claim filed
  without cited evidence, violates this policy; preparation and independent review catch it. Preparation
  judges a filed claim only by the evidence it carries, never by who filed it.
- A prepare claimant that derives from `input` before the entry audit, or
  continues preparation after receiving a flag and before reconciliation,
  violates this policy.
- A flagger that supplies remediation content, chooses the claimant's exit,
  continues beyond one grounded follow-up, or carries a resolved case or an
  unresolved technical deadlock to the human violates this policy. A filer
  withdrawing its own agent-originated filing is not a flagger.
- A filer that leaves its own disproven filing in preparation, or withdraws a
  filing that carries a human's request, violates this policy.
- Parking a flagged todo on hold (`instrukt todo update`) without the
  associated todo-log explanation is incomplete reconciliation.
- Reviewers apply **Coordinator pauses and retirements** to the coordinator's
  holds, releases, log writes and withdrawals as the work record shows them. A
  coordinator acting within it is not a flagger.
- Reviewers and peers reading a filing session apply **Place a filing by what
  it waits on** to the placement it chose. The project's coordinator, reading a
  hold under `sdlc/concept/coordination-cases`, points a hold whose reason
  names another todo's delivery back to the session that recorded it.
- Reviewers and peers reading a hold apply **State whether the hold waits on
  a person** to the value it records, and the project's coordinator reads it
  under `sdlc/concept/coordination-cases`.

## Exceptions

- `task` receives the bounded creation and entry audits with no carve-out. It
  has no kind-specific deep landscape reconciliation today; do not imply that
  one ran. See `sdlc/spec/todo-kind-task`.
