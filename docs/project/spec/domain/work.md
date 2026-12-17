---
description: Durable project work, evidence, approvals and dependencies within the todos module, and evaluation on every home.
visibility: internal
---
# Work — Spec

## What it is

Work owns the durable record of a project's todos: their intent, kind,
versioned artifacts, stamps, approval attribution, dependencies, group
structure and dispatch holds. It supplies evidence to the workflow engine
within the optional todos module. It owns the record and its GitHub
reflection; workflow owns derivation and execution decisions, the
runner owns dispatch, and the configured runtime owns conversations.

Work also owns evaluation evidence: the governed actions agents and people
take through instrukt, the runner's attribution of the sessions it starts,
and compact runtime acts, kept in the activity store on every home whatever
`modules.todos`, and the lenses and report that read them.

## Ubiquitous language

**Todo**
: A uniquely identified piece of project work with explicit intent and kind.

**Kind**
: The work category selecting its preparation and completion path: feature,
  change, bug or task.

**Artifact**
: Named work evidence with retained content versions and writer provenance.

**Stamp**
: An attributed fact bound to evidence, carrying model identity, version and
  eval fingerprint.

**Approval record**
: An evidence-bound decision attributed to the observed approver; workflow
  owns what its approval gate requires.

**Intent check**
: An optional attributed stamp binding an `input` version digest to its
  checking actor and a supplied conversation reference when present
  (`project/instrukt/spec/feature/work/approvals`).

**Verification disposition**
: A stamp recording what is established about a candidate commit's live
  behavior — pass, fail, blocked, Tier 0 skip or hotfix deferral — bound to
  that commit and its `verification-findings` report; workflow owns who may
  record it and what handoff requires of it.

**Prerequisite**
: Another project todo whose evidence or delivery gates a dependent's pickup.

**Structural holder**
: A group parent outside the independent todo lifecycle, retaining split
  evidence and grouping its children by durable identity. Work records its
  delivery from the project work graph under
  `project/instrukt/spec/feature/work/dependencies-and-holds`. It remains a
  structural holder for workspace ownership even in delivered history.

**Execution claim**
: The item-level claim recorded in this computer's work record before work
  starts — by the runner on automatic dispatch, or by `instrukt todo work` on
  deliberate pickup — exposed as `claim.held`; distinct from per-todo, per-role session bindings.

**Session binding**
: The started session’s runtime and id, recorded per todo and role, distinct
  from the execution claim and reused by the runner.

**Task schedule**
: Optional timing constraint on a task, with a missed-run policy.

**Task preparer**
: The session recorded as the writer of the authorized task-plan version.
  Work keeps this identity across release of preparation and run claims.

**Dispatch hold**
: An attributed pause on automatic pickup, carrying its cause and whether it waits on a
person.

**Reflection**
: The one-way showing of a todo on GitHub — its issue, labels, board card,
  artifacts, work branch and pull request — from the work record, which holds
  the only copy of the todo. Nothing reflected is read back as work state.

**People's control**
: A comment addressing the todo's orchestrator on a todo's reflected issue or
  pull request (handed over once with bounded, HTML-stripped, safety-screened
  thread context, from which the orchestrator records any owner-only approval
  or change request), an `on-hold` label action on its issue, or a project
  owner's removal of the `needs-sign-off` label on its issue, each entering
  the record as that person's attributed change, once.

**Irreversibility classification**
: An attributed stamp recording whether a repository todo crosses a one-way
  door and why (`project/instrukt/spec/feature/work/stamps`); every revision is
  retained in the stamp ledger and workflow reads the latest entry.

**Irreversibility sign-off**
: A human approval stamp binding a classified repository todo's current
  preparation digest, never carried (`project/instrukt/spec/feature/work/approvals`).

**Eval fingerprint**
: The identity of the process-document set in force when evidence is stamped.

**Governed action**
: One invocation of an instrukt command by an agent or a person to do work,
  or its refusal at admission, recorded as evaluation evidence
  (`project/instrukt/spec/feature/work/governed-activity`).

**Session attribution**
: The runner's record of a session it started or woke for a role: its role,
  model, project or company and eval fingerprint. It is no governed action.

**Runtime act**
: A compact fact about something an agent did directly in its runtime,
  captured off the command path
  (`project/instrukt/spec/feature/work/runtime-activity`).

**Examined revision**
: The runtime execution revision of a session up to which capture has kept
  every act; the basis of the behavioral-extraction completion answer.

**Activity store**
: The home's evaluation-evidence database, holding governed actions, session
  attributions, runtime acts and capture bookkeeping, apart from the state
  database.

**Lens**
: A named read-only question over evaluation evidence and the work record
  (`project/instrukt/spec/feature/work/eval-query`).

**Head verdict**
: An independent review's recorded outcome for one exact commit that no todo's
  record carries: a judgment of the commits from its pinned base up to that
  commit, delivered to GitHub as the reviewer bot's review status on it and as
  a review on each pull request it heads.

**Pinned base**
: The commit a review starts from, fixed by instrukt and never chosen by the
  reviewer. A head verdict covers the whole range from it, and covers the
  canonical branch only when its pinned base lies on that branch. A review
  request carries the pinned base the runner selected
  (`project/instrukt/spec/feature/runner/pull-request-review`).

**Exemption**
: The recorded decision that a commit owes no independent review under
  `general/policy/commits`, made by its author. It is a fact of its own beside
  a commit's verdict.

**Derived approval**
: The record that an integration candidate's content is covered, from
  workflow's finding and with no review of its own. Until GitHub shows it as
  the candidate's review status it stands only while that finding is found
  again.

**Revision**
: A later version of a commit's head verdict, recorded by the session that
  recorded the current one.

**Handed-over approval**
: A head verdict its reviewing session returned and did not record, entered by
  another session that states it is that session's standing result and adds
  no judgment of the reviewed change.

**Export**
: One snapshot of the review evidence that stands on a computer for a project,
  written to a file for another computer to import. The exported verdicts are
  handed off: they stand again where the file is imported.

## Ownership boundary

- **Owns:** todo identity and record mutations; artifact versions; stamp
  evidence; approvals and intent-check records; prerequisite and group facts;
  holds; per-role session bindings and task schedules; the work record's only
  copy, in the state database — its file, writer rules, migrations and work
  tables (`project/instrukt/spec/feature/work/state-database`); reflection of
  each todo to GitHub, including publishing a repository todo's work branch
  while it is built and reviewed and the pull request and reviews on it;
  people's controls read from a todo's issue; verified App actors and
  installation credentials at its GitHub boundary; reports derived from that
  record. The GitHub boundary's credential interface is shared through CLI
  wiring with runner and repository consumers, not a reverse core dependency.
- **Does not own:** workflow definitions and next-action derivation, execution
  and integration decisions, runner scheduling and dispatch, runtime thread
  status and conversation storage, or documentation publication. Those
  capabilities consume or supply this context's evidence through their own
  boundaries.
- **Published contracts:** the `instrukt todo` record and artifact surfaces,
  `instrukt todo update <slug> --unclaim` for releasing the execution claim,
  `instrukt todo deliver <slug> --commit <sha>`, `instrukt todo reply <slug> --comment <comment-key>`
  for author-App orchestrator replies on GitHub, `instrukt todo stamp <slug> --build-started`,
  `--finalize-ready`, verdict stamps, verification disposition stamps
  (`--verification`), `--irreversible <true|false> --reason <text>`,
  `--prd-approved` / `--task-approved` / `--irreversible-sign-off` with `--by human
  [--session <runtime:id>]` (refused during GitHub-mention turns), and
  `--prd-approved` / `--task-approved` / `--irreversible-sign-off` /
  `--request-changes <prd|task|irreversibility>` with
  `--github-comment <comment-key>`; evidence read capabilities for workflow, and
  `instrukt eval report`. Workflow-driving subcommands belong to the workflow
  contract even though they share the todo namespace.
- **Allowed dependencies:** configuration supplies project settings; publication supplies
  published eval provenance, and the projects a home publishes with their
  checkout paths, which the evaluation report reads; workflow and runner record evidence through
  work’s mutation contract; runtime supplies session references (`project/instrukt/spec/domain/runtime`);
  GitHub is the required surface reflection writes to and people's controls
  are read from, and holds no copy of the record; the project's git remote
  receives the published work branch; the runner supplies the event-log
  append the finalize-ready stamp uses, the fleet-attention contract its
  status, hold and attempt changes call, and the fleet query and fleet
  membership record the evaluation report covers other computers through.
  Standing-agent event delivery is optional and is not the work record.
- **Implementation roots:** the `instrukt-todos` crate.

Work also owns evaluation evidence and the activity store
(`project/instrukt/design/architecture/evaluation-evidence`): which commands
are governed actions and what their entries hold, session attribution,
which runtime acts are kept, the capture position and examined revisions,
the behavioral-extraction completion answer, and the lenses. Its published
contracts are `instrukt eval query` and `instrukt eval report`, the work
recorder the CLI calls when a governed command ends or is refused, and its
implementations of the runner-declared session-attribution and
behavioral-extraction interfaces. It depends on the runtime's optional
behavioral activity capability, workspace's typed listing, publication's eval
fingerprints and published snippets, configuration's admission, and
company's home scope. None of this needs `modules.todos`.

The GitHub boundary also answers for adding a company
(`project/instrukt/spec/feature/configuration/company-homes`, Generation).
It tells whether a login names an organisation, a personal account or
nothing, from what GitHub shows of it publicly. Under the project identity's
installation on the owning organisation it creates a private repository
there, answering whether GitHub refused because the repository exists, makes
a named account an administrator of it and sets its default branch. Its credential is stated in
`project/instrukt/spec/feature/work/github-apps` (Company repositories).
These are translations of GitHub's model and nothing more: which
repository, when and for whom are configuration's decisions, and the sequence
around them is repository's company home adoption. Configuration and
repository reach them through interfaces core declares and the CLI wires, so
core imports nothing of this crate.

For a company's knowledge proposals the GitHub boundary also answers whether
any pull request of the repository, open or closed, has a commit as its head,
and opens a pull request for a branch into the canonical branch under the
proposal pull-request credential, the identity the `company-agent` role
selects (`project/instrukt/spec/feature/work/github-apps`, Company
repositories).

- **Idempotency:** it opens one only after answering that no open pull
  request of that branch exists. A crash between the two leaves GitHub as the
  record, and a repeated ask opens no second one.
- **Content:** the title is fixed wording naming the branch. The body states
  in fixed words that the change was asked of the company's agent, followed
  by the commits' messages inside a fence longer than any run of backticks in
  them, so nothing in them mentions anyone or renders as markup.
- **Credential:** a readiness of its own for a company repository, apart
  from automatic review's, verified by requesting exactly its permissions
  (`project/instrukt/spec/feature/work/github-apps`, Company repositories).

- **Answers:** the head lookup and the opening each answer their result, that
  GitHub cannot be asked — the outside gate judged the call temporarily
  unavailable, or held it inside a wait — or GitHub's refusal with its
  redacted finding, so a temporary unavailability is never reported as a
  refusal.

When to open one, under which role's identity, and whether a closed pull
request rules a head out, are the runner's decisions.

One-off work retains its reviewed-head report for the integrator; no direct-main notes mechanism exists.

Work also owns review evidence for exact commits that no todo's record
carries: head verdicts, exemptions and derived approvals, their admission,
which of them is current for a commit, their publication as the reviewer
bot's pull-request review and review status, and their transfer to another
computer. `instrukt review record`, `exempt`, `show`, `export` and `import`
are their published contract
(`project/instrukt/spec/feature/work/github-apps`); the exemption an author
chooses when committing reaches the same admission from `instrukt repo commit`,
through the core-declared interface the CLI wires
(`project/instrukt/spec/domain/repository`). Which pull-request heads are
owed a review and which review requests exist is the runner's decision,
whether a candidate's content is covered and what follows an uncovered commit
is workflow's, and how a head is reviewed is its review procedure's.

Work also owns forge-agnostic pull-request co-review state (`review_gates`,
`review_owner_approvals`, `review_pull_heads`, `review_input_cursors` in
`state/instrukt.db`, decoupled from `todos.id` and `reflections`), co-review
input observation and admission at its forge boundary, reviewer-bot in-thread
replies (`instrukt review reply`), live admitted co-review reads (`instrukt
review read`), owner-approval recording and carry (`instrukt review
owner-approve`), owner-gate status withholding (`pending` on `instrukt/review`),
and post-attempt verdict revision admission on both head verdicts and todo
build reviews (`project/instrukt/spec/feature/work/review-conversation`,
`project/instrukt/spec/feature/work/github-apps`,
`project/instrukt/spec/feature/work/stamps`). Work's protected-session snapshot
for thread retention also includes the recording reviewer session
(`review_versions.reviewer`) of every standing head verdict whose commit is not
yet contained in the canonical branch (failing closed if git cannot answer).

Work also answers whether a project's local work record claims a linked
worktree path or a local branch name for any `active`, `iceboxed`, or
`delivered` todo (`removed` todos are terminal and own neither; structural
holders have no lifecycle and own neither), through the runner-declared
`TodoWorkspaceOwnership` interface implemented by `instrukt-todos` and wired
unconditionally by the CLI. Worktree
matching inspects the project's matching `session_bindings.worktree` rows and
compares canonicalized paths (canonicalizing the path, or its longest existing
ancestor plus relative suffix when absent on disk, rather than relying on exact
SQL string equality); branch matching checks `todos.branch` and
`session_bindings.branch`. Both queries use the local state database's uniform
lock-free, non-migrating read contract (`project/instrukt/spec/feature/work/state-database`:
never taking `state/writer.lock`, never migrating on disk or in memory, never
creating files on disk, refusing an older schema directing to `instrukt install`,
and never calling GitHub; a computer with no local state database owns no
worktree or branch).

## Canonical fields

### Assignment and GitHub admission

Work supplies its recorded todo-role attempt, native session and workspace
facts to command admission; the capability contract is
`project/instrukt/spec/feature/configuration/roles-and-capabilities`. Role grants
supply focus and every caller still meets the object's claim, phase and admitted
workspace-writer checks. Admission reads this computer's record and waits on
nothing from GitHub. Configuration supplies App profiles and per-role
selection; work's shared GitHub boundary verifies actors and issues
installation credentials under
`project/instrukt/spec/feature/work/github-apps`.

### Aggregates

#### Todo

- **Root entity:** the todo identified by durable identity; the slug is its
  project-local address.
- **Contains:** recorded intent and version, kind, retained artifact versions,
  evidence-bound stamps, approval and intent-check attribution, hold audit,
  completion evidence, per-role attempt bindings (runtime, native id, semantic key, captured and completed
  heads) and the todo's single `<slug>/work` workspace path retained
  through integration and cleanup, task
  schedule (`at`/`cron`, `catch_up`), and reflected revision.
- **Invariants:** every change, creation included, commits in one
  transaction of the state database; identity survives rename and
  recovery; workflow facts bind the evidence they concern. The detailed
  record lifecycle belongs to
  `project/instrukt/spec/feature/work/todos`, evidence validity to
  `project/instrukt/spec/feature/work/stamps`, and reflection to
  `project/instrukt/spec/feature/work/github-record`.
- **Identifier:** durable identity, scoped to a project, with an unambiguous
  live slug.
- **Lifecycle:** created into active work or the icebox; retained through
  preparation and execution; delivered read-only, withdrawn with recovery, or
  converted into a structural holder before preparation completes.

The Todo keeps the results of showing its kind and outgoing relationships
on its issue. A change to another todo's issue address can leave a link
owing even when the source revision is current. The project work graph
remains the authority for membership and prerequisites.

<!-- planned:outside-pr-intake -->
#### Contribution decision

Work admits an owner decision against a published offer from the runner
(`project/instrukt/spec/domain/runner`). An offer identifies the project
repository, outside pull request and comparison, including the complete
head identity. The project App addresses owners from work's live GitHub
identity boundary. The owner chooses an explicit action bound to that
offer. Work verifies the source comment, all writers and the current
pull request at admission under the owner rule of
`project/instrukt/spec/feature/work/github-record`. Only the current
offer can settle. A screening flag carries no decision authority
(`system/policy/information-boundaries`).

The first admitted decision settles that offer once. Work retains the
source identity, owner attribution, action and comparison. A decline
belongs to that proposal. An adoption binds the outside pull request to
one durable todo identity, even after a rename, another push or repeated
delivery. Work records adoption and creates the change todo with its
intent and immutable Git starting point in one local transaction
(`project/instrukt/spec/feature/work/contribution-adoption`). The work
record separates the contributor's material from the owner's authorization.

For both automatic and deliberate entry, work selects local commit
placement (`project/instrukt/spec/domain/runtime`) with the adopted
head as the starting point. It retains that choice in the reservation
and keeps the Git objects reachable until placement is confirmed.

The source pull request remains distinct from the todo's reflected pull
request, including when both name the same commit. Work reflects the
decision and delivery to the source from its record. Only the todo's own
pull request participates in its review conversation
(`project/instrukt/spec/feature/work/review-conversation`).

Decision facts belong to the project's work record on its owning computer
(`project/instrukt/spec/feature/work/state-database`). Adoption provenance
follows the todo's retention. A decline needs only its current source
identity and attribution until reflected closure. Publication receipts
follow the corresponding subject. GitHub owns the source discussion.
<!-- /planned:outside-pr-intake -->
#### Project work graph

- **Root entity:** a project's set of dependency and group relationships.
- **Contains:** prerequisite edges, structural holders and child memberships.
- **Invariants:** relationships remain project-local and acyclic; grouping and
  dependency checks agree on holder ancestry. Readiness and holder semantics
  belong to `project/instrukt/spec/feature/work/dependencies-and-holds`.
- **Identifier:** project identity; relationships address durable todo identities.
- **Lifecycle:** grows and changes as work is filed, grouped, reordered and
  retired; it preserves the context needed to read retained work.

#### Review evidence

- **Root entity:** the review evidence of one exact commit of a project's
  repository.
- **Contains:** its head verdict with its versions, each with verdict, pinned
  base, report, reviewing session, the request it answers and its moment, and
  with whether it stands on this computer, was handed off by an export or was
  set aside by an import; its exemption; for an integration candidate its
  derived approval with the coverage it rests on; and what this computer last
  wrote of a verdict at each destination on GitHub.
- **Invariants:** evidence is recorded before anything of it is published; a
  verdict names one commit and no other commit inherits it; a verdict covers
  the whole range from a pinned base its reviewer cannot narrow; no reviewed
  commit names the verdict's reviewing session as its author; a commit's
  review is settled by the first verdict admitted for it, and only its
  settling session revises it; a verdict and an exemption of one commit never
  replace each other; each publication follows the current verdict; a
  derived approval is first published as the commit's status, by a tick that
  found its coverage again; a verdict an export carried is handed off where
  it was exported and stands where its file is imported; an import never
  changes which verdict of a commit is current where another one stands
  here, unless its operator states which stands; a current version carries
  its own report and moment and rests on no earlier one; only the reviewer
  identity publishes. Admission, publication,
  storage, transfer and readiness belong to
  `project/instrukt/spec/feature/work/github-apps`.
- **Identifier:** project and commit.
- **Lifecycle:** recorded by the reviewing session, by the commit's author for
  an exemption, or by the runner through work's command contract for a derived
  approval; published by a computer the project is admitted on where the
  current verdict differs from what it last wrote at a destination, or where
  a GitHub change or the sweep shows a destination someone else changed;
  moved to another computer by an export and an import; kept while current and
  retired as history under the same contract.

### Activity store

- **Path:** `~/.instrukt/state/activity.db`, one per home, in WAL journal mode
  with its `-wal` and `-shm` beside it; created at the current schema version
  by the first write that needs it. Owner-only, as the state database.
- **Holds:** governed actions, session attributions, the provider and model
  capture observed for a session, and runtime acts, and the capture
  bookkeeping: per runtime source incarnation its capture position,
  per session its examined revision. Nothing else; no body, argument text,
  output or credential is stored
  (`project/instrukt/spec/feature/work/governed-activity`, Pointers, not
  payloads).
- **Nature and loss cost:** entries and examined revisions are authoritative
  and kept nowhere else; losing them loses that evaluation history, and an
  examined revision lost before retention reads it only keeps the thread
  until capture examines it again. A capture position is external
  bookkeeping: losing it costs reading the runtime's store again, and each act
  is kept once under its native identity.
- **Writing:** work is the one logical writer, in the invoking process for a
  governed action and in the runner for attribution and capture. Each write is
  one short local transaction under the store's own exclusive lock
  `state/activity.lock`, held for that transaction alone and waited for within
  a bound, as `state/history.db` is written under `state/history.lock`; no
  network or runtime I/O runs inside it, and it never takes
  `state/writer.lock` or opens `state/instrukt.db`. Through that lock the
  upgrade boundary's migration and a live-home restore exclude every writer
  (`project/instrukt/spec/feature/runner/home-backup`). A governed action's entry
  that cannot be written within its bound is lost with a diagnostic. Capture
  commits each batch of acts with the examined revisions they establish, and
  commits it durably through a power loss, because retention deletes the
  source on its strength; a governed action's entry survives a process crash
  and may be lost with the newest entries on a power loss.
- **Schema version:** `PRAGMA user_version` with ordered migrations owned by
  work, declared to the upgrade boundary, which alone migrates the store after
  its pre-migration backup
  (`project/instrukt/spec/feature/runner/module-installation`). A writer that
  meets an older or newer store writes nothing and leaves a diagnostic; the
  command it records runs unchanged. Readers take no lock, permit queries
  only, never migrate, and refuse an older store with the `instrukt install`
  door and a newer one with the installer command.
- **Scope:** the home. Entries name the project or company they concern; a
  captured session's is the project or company whose checkout the behavioral
  activity capability matched it to, so a session the runner never started is
  grouped as one it did. A company environment's store holds that company's
  evidence.
- **Bound and retirement:** append-only and immutable. Growth follows activity,
  on a busy computer some thousands of compact rows a day. No entry expires
  automatically; retiring entries is a decision the human has deferred, and
  would prune entries by age, never a capture position or an examined
  revision still current.

### Domain events emitted

Stamp history is durable work evidence, not an event bus. Workflow derives
facts from the record and owns lifecycle signals such as finalize readiness.
The work finalize-ready stamp appends workflow’s `workflow.finalized`
through the runner’s event-log interface. This atomic work mutation retains
the reviewed head; workflow owns the lifecycle vocabulary.

Every change work makes on this computer to a todo's status, hold or attempts
calls the runner's fleet-attention contract inside its own transaction, with
the facts of that change: the todo, its hold before and after, whether it left
active work, a failed attempt with that role's earlier failed attempts, and
whether the project still has an active todo that is unheld and not a
structural holder. Which of those facts are conditions, and their events, are
the runner's (`project/instrukt/spec/feature/runner/fleet-attention`).

### Domain events consumed

Work consumes no events in the first build. People's controls on a todo's
issue enter the record as attributed mutations, each applied once; nothing
else on GitHub changes the record. Workflow results enter as evidence-bound
mutations.

## Event subjects and origins

Work owns no event vocabulary. Its finalize-ready stamp appends workflow's
`workflow.finalized`, concerning the todo in its project origin
(`project/instrukt/spec/domain/workflow`); the fleet-attention events its
record changes lead to are the runner's (`project/instrukt/spec/domain/runner`).

## Use cases

- **known-issue-suppression** — [project/instrukt/spec/feature/work/known-issue-suppression](../feature/work/known-issue-suppression.md) — retained triage prevents repeated log-hunter filings.

- **Todos** — `project/instrukt/spec/feature/work/todos` — record work
  with its kind and recover withdrawn intent and evidence.
<!-- planned:outside-pr-intake -->
- **Contribution adoption** — [project/instrukt/spec/feature/work/contribution-adoption](../feature/work/contribution-adoption.md) — settle an offered proposal and identify its work.
<!-- /planned:outside-pr-intake -->

- **GitHub Apps** — [project/instrukt/spec/feature/work/github-apps](../feature/work/github-apps.md) — role-selected project/author/reviewer bots, installation credentials, bot trust and visible bot authorship.
- **GitHub record** — `project/instrukt/spec/feature/work/github-record`
  — retain local progress through outages, discuss and decide on a todo's
  issue, follow the live pull request and read its reviews, and follow
  reflected delivery evidence.
- **Review conversation** — `project/instrukt/spec/feature/work/review-conversation`
  — co-review a pull request with its independent reviewer, gate its final
  approval on an involved owner and revise its verdict before delivery.
- **Stamps** — `project/instrukt/spec/feature/work/stamps` — retain
  attributed evidence for approval, workflow and evaluation goals.
- **Approvals** — `project/instrukt/spec/feature/work/approvals` —
  authorize reviewed outcomes and record optional attributed intent-check stamps.
- **State database** — `project/instrukt/spec/feature/work/state-database`
  — read the local work record while instrukt writes and keep the last
  completed state through an interrupted write.
- **Dependencies and holds** —
  `project/instrukt/spec/feature/work/dependencies-and-holds` — sequence
  dependent work and pause pickup with an inspectable reason.
- **Evaluation report** — `project/instrukt/spec/feature/work/eval-report`
  — compare delivery outcomes across process and model changes.

- **Governed activity** — `project/instrukt/spec/feature/work/governed-activity`
  — see governed actions from every deployment.
- **Runtime activity** — `project/instrukt/spec/feature/work/runtime-activity`
  — keep an agent's runtime behavior after its thread is deleted.
- **Evaluation query** — `project/instrukt/spec/feature/work/eval-query`
  — ask named lenses over evaluation evidence.

## Governing designs and decisions

The feature contracts above carry this context's settled design. No separate
owning design snippet or decision record is declared.

- `project/instrukt/design/architecture/overview` — the module boundaries and shared publication, retrieval and integration flows.

- `project/instrukt/design/architecture/evaluation-evidence` — where governed
  actions, session attribution and runtime acts enter the activity store and
  who reads them.
- `project/instrukt/adr/0007-separate-activity-store-for-evaluation-evidence`
  — why evaluation evidence has a store of its own.

## Context map position

- **Configuration → work** — customer-supplier. Work consumes project settings.
- **Publication → work** — customer-supplier. Work consumes the fingerprint
  recorded per published commit.
- **Work → workflow** — customer-supplier. Work supplies evidence and relationships;
  workflow interprets them into preparation, execution and integration decisions.
- **Work → runner** — customer-supplier. The runner consumes work readiness and
  records claims and their reflection, flushes pending reflection, writes last-fired
  stamps and automatic holds, purges expired retained records, and updates
  per-role session bindings through work’s command contract.
- **Runner → work** — customer-supplier. The finalize-ready stamp appends
  `workflow.finalized` through the runner's event-log interface, and every
  change to a todo's status, hold or attempts calls the runner's
  fleet-attention contract, each in its record change's own transaction.
- **Work → runner (fleet attention)** — customer-supplier. The runner reads a
  project's active todos with their status and holds when it admits a raise and
  when one of its own observations opens an attention episode.
- **Work → runner (state database)** — customer-supplier. The runner's
  operational tables live in work's state database, under its writer lock and
  migrations; the runner owns their meaning and is their only writer. The
  runner's history store lies outside it, with its own file, lock and
  migrations (`project/instrukt/spec/feature/runner/history`). History does
  not reach the state database.
- **Publication → work (evaluation report)** — customer-supplier. The
  evaluation report reads the projects this home publishes and their checkout
  paths from publication state, on the asking computer and on each answering
  one.
- **Runner → work (fleet evaluation)** — customer-supplier. The evaluation
  report on the asking computer reads the fleet membership record and sends
  its request to the computers it covers through the runner's fleet query,
  receiving each answer or why there is none
  (`project/instrukt/spec/domain/runner`).
- **Work → runner (fleet evaluation)** — customer-supplier. Work answers an
  evaluation request from this computer's own record and publication state
  through the evaluation-answer interface the runner declares and the CLI
  wires; the runner returns the answer unread. What an answer holds, which
  computers a report covers and how answers pool are work's
  (`project/instrukt/spec/feature/work/eval-report`).
- **Work → docs** — customer-supplier. Work supplies pending todo-slug existence
  through the core-declared interface wired by the CLI.
- **Work → repository** — customer-supplier. Work supplies todo existence
  through the core-declared interface wired by the CLI when todos is enabled.

- **Work → runner (automatic review)** — customer-supplier. Work answers whether
  a pull request is a todo's, whether a commit carries a verdict and which
  review evidence is current for it, and whether both identities are ready.
  Through its command contract it records a derived approval, carrying the
  coverage finding the runner read from workflow, withdraws one that a later
  finding no longer covers, and publishes what is outstanding to the pull
  requests the runner observed.
- **Runner → work (automatic review)** — customer-supplier. The runner supplies
  a commit's review requests with their standing and pinned base; work consults
  them when it admits a head verdict.


- **Work → runner (knowledge proposals)** — customer-supplier. Through its
  GitHub boundary work answers the readiness of the proposal pull-request
  credential and whether any pull request has a commit as its head, and opens
  a proposal's pull request under that credential; the runner decides when.


- **Work → workflow (review coverage)** — customer-supplier. Work answers which
  evidence is current for a commit and whether a candidate's derived
  approval is one GitHub does not show yet;
  workflow reads approval of a head that is not a todo's, and exemptions, from
  that answer alone, and reads a candidate's result from it together with the
  review status.

- **Runtime → work** — customer-supplier. Work stores session references from
  `project/instrukt/spec/domain/runtime` without translating native runtime
  mechanics or reading a runtime database. It asks the neutral adapter for
  the publishable address of the session it selects for the issue under
  `project/instrukt/spec/feature/work/github-record`.
- **GitHub** — anti-corruption-layer. Reflection translates work records one
  way into issues, labels, board items, native artifacts, the published work
  branch, its pull request and reviews; the boundary translates people's
  controls on an issue into attributed record mutations. Local operations keep
  their domain model.

- **Work → runner (worktree reclamation)** — customer-supplier. Through its
  command contract work gives the runner two things for
  `project/instrukt/spec/feature/runner/worktree-reclamation`. The first is a
  section of the work record in which no role attempt is open on a todo's
  worktree and none opens: the runner moves regenerable output out of the
  worktree inside it and holds it for nothing else. The second is the release
  of a delivered todo's worktree and work branch
  (`project/instrukt/spec/feature/work/todos`), which work performs when the
  runner asks. Work owns the attempt lock and the release; the runner owns
  when it asks.
- **Work → runner (thread retention)** — customer-supplier. Work publishes a
  local read-only protected-session snapshot for non-terminal todos: every
  recorded creator that is a native session, every role binding regardless of
  attempt standing and every execution-claim session. Its terminal-status
  decision remains work-owned. A missing local record answers empty; an
  unreadable record answers failure. The snapshot uses neutral recorded IDs,
  without rewriting creation provenance or interpreting human lineage. Runner
  refreshes this answer for its retention decision through the interface it
  declares and work implements; it reads no work table directly
  (`project/instrukt/spec/feature/runner/thread-retention`,
  `sdlc/policy/domain-ownership`).

- **Work → runner (ad-hoc worktree submission and reclamation)** —
  customer-supplier. Through the runner-declared `TodoWorkspaceOwnership`
  interface wired unconditionally by the CLI, work answers read-only and
  lock-free whether a worktree path or local branch name belongs to a project's
  todo record under the ownership predicate defined in Ownership boundary
  above. The runner consumes these answers to keep todo-owned workspaces and
  branches out of `instrukt repo submit` and ad-hoc reclamation
  (`project/instrukt/spec/feature/runner/worktree-submission`,
  `project/instrukt/spec/feature/runner/worktree-reclamation`).

- **Runner → work (GitHub change notices)** — customer-supplier. The runner
  opens work's reflection pass either for a sweep or with the GitHub subjects
  its change notices name: issue and pull-request numbers of the project's
  repository (`project/instrukt/spec/feature/runner/event-activation`). Work
  decides which of its todos those subjects are and reads GitHub only for
  them; a number that is none of its todos' is read for nothing. Work's
  GitHub calls are counted through the runner's published count contract
  (`project/instrukt/spec/domain/runner`, Outside call count).

- **Runner → work (GitHub mentions)** — customer-supplier. Runner supplies
  `runner.autostart` and live-orchestrator standing for mention routing, the
  published `RequestValidators` contract (`request_validators`, `mentions:%`
  namespace isolated from CI polling) for GitHub-mention surface ETags and
  lifecycle pruning, and lock-free `runtime_inputs` provenance and
  handover-existence queries (`read_state_within` + `active_turn.input_id`,
  `is_mention_handed_over`) for `instrukt todo stamp --github-comment`. Work
  owns only the single compact `github_mention_cursors` table (per-surface
  monotonic polling watermarks and per-thread context boundaries) in
  `state/instrukt.db` and never writes runner-owned tables directly
  (`project/instrukt/spec/domain/context-map`).

- **Runner → work (session attribution)** — customer-supplier. When the
  runner starts or wakes a session for a role it hands work the session, role,
  selected model, project or company and eval fingerprint through the
  session-attribution interface the runner declares, work implements and the
  CLI wires.
- **Runner → work (behavioral extraction)** — customer-supplier. The runner's
  maintenance decides when capture runs and how much a pass may do, and asks
  work to capture; retention reads work's completion answer. Both cross the
  behavioral-extraction interface the runner declares, work implements and the
  CLI wires (`project/instrukt/spec/domain/runner`, Behavioral-extraction
  handoff).
- **Runtime → work (behavioral activity)** — customer-supplier. Capture reads
  compact acts and examined execution revisions through the runtime's
  optional non-live behavioral activity capability
  (`project/instrukt/spec/feature/runtime/adapter`); work reads no runtime
  database.
- **Workspace → work (evaluation)** — customer-supplier. The `workspaces` lens
  reads each living workspace's recorded extractions and storage location
  through workspace's typed listing; work reads no workspace metadata file.
- **Publication → work (evaluation)** — customer-supplier. The `docs` lens
  reads the snippets currently published through publication's index; the
  eval fingerprint is read as stamps read it.
- **Configuration → work (evaluation)** — customer-supplier. Focused-role
  capability admission of `instrukt eval query` and `instrukt eval report`
  (`project/instrukt/spec/feature/configuration/roles-and-capabilities`).
- **Company → work (evaluation)** — customer-supplier. The home's scope,
  operator or a company's, as company answers it for history's fleet search,
  supplied by the CLI to the evaluation report and lenses; in a company
  environment they ask no other computer and cover this computer alone.
