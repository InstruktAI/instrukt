---
description: Configurable role classes and scoped capability bundles, resolved from recorded assignments, with focused command enforcement and role-aware help.
---
# Roles and Capabilities — Spec

## What it is

A session carries the role of its recorded assignment. One role entry in
`~/.instrukt/agents.yaml` composes its class, capabilities, model selection and
optional GitHub App identity. Capabilities describe actions on objects, rather
than command allowlists. Focused roles are checked against their grants;
standing and agent roles use grants for awareness. Every caller remains subject
to the object's claim, phase and writer invariants
(`general/principle/trust-and-guardrails`).

## Canonical fields

### Configuration and composition

| Field in `agents.yaml` | Contract |
| --- | --- |
| `roles.<role>.class` | Exactly `focused`, `standing` or `agent`. Class supplies no implicit action grants. |
| `roles.<role>.can` | List of named bundles and explicit scoped grants `{action: <name>, scope: own|any}`; effective grants are their union. |
| `roles.<role>.candidates` | Ordered choices owned by `project/instrukt/spec/feature/configuration/agent-selection`. |
| `roles.<role>.github_app` | Optional configured App reference under `project/instrukt/spec/feature/work/github-apps`; omission uses the project identity. |
| `bundles.<name>` | Named list of explicit scoped grants. Bundles contain grants, not other bundles; composition has no ordering or deny semantics. |
| `default` | Fallback class, grants and model selection: see the shipped role map. An unknown named role uses this entry; its unmapped App identity is the project identity. |

The file contains the existing provider `profiles` beside these fields; there
is one `roles` map, not a parallel capabilities or GitHub role map. Missing
`class` and `can` fields resolve independently from the shipped entry
for a known role. Unknown configured roles inherit those fields from the effective
`default`; missing fields on `default` inherit the shipped default. Explicit
values, including an empty `can` list, win. Explicit malformed/null values are
validation errors, not missing fields. This read-time resolution preserves the
edited file. Shipped named bundle definitions supply omitted definitions needed
by resolved grants; an explicitly configured bundle wins.

The default role of conversation sessions is `company-agent`; a named connector
may declare a different `role` in its company home's `company.yaml`, which is
recorded on the session's `connected_conversations` binding and returned by
caller assignment lookup.

Only `sdlc-coordinator` identifies the standing project coordinator.
In agents schema 5, `coordinator` is an independent custom role. Both keys may occur
in the same file. Each retains its own role name, class, grants and App
reference under the ordinary inheritance rules above. Editing one entry
leaves the other intact.

The schema 4 conflict applies to the source overrides before overlay.
If the source explicitly names both `roles.coordinator` and
`roles.sdlc-coordinator`, conversion refuses it, names both keys and
leaves the source intact until one is removed. A role supplied by the
shipped defaults does not count as a second source entry.

Only `todo-owner` identifies the continuing todo driver role. Existing
`agents.yaml` overrides targeting the retired `roles.todo-orchestrator` key
(including during schema 4 conversion) normalize onto `roles.todo-owner`; a
file explicitly naming both `roles.todo-orchestrator` and `roles.todo-owner`
is refused, naming both keys.

The standing breaking-release maintenance role is `installation-inspector`
(`project/instrukt/spec/feature/runner/self-update`). Its shipped class and
capability grants live in the shipped agents file and may be overridden in
`~/.instrukt/agents.yaml` as any role is.

Every effective entry has a class and grants; model inputs inherit from
`default` as agent-selection specifies. The shipped `default` and
`event-handler` are unrestricted, awareness-only entries. A role absent from
the map keeps its recorded name while using `default`; it is distinguishable
from a session with no role. A roleless human session reaches every action.
Neither fallback removes object checks.

### Action catalog

Action names and each instrukt operation's action/object mapping are owned by
code. This table groups the catalog by capability family. A command's read and
write forms can map to different actions. New command paths declare their
mapping; a missing mapping is a defect, never an unclassified bypass.


In the Events row, the assignment's project and the caller's standing
procedure session describe the objects covered by focused `own` grants.
Standing, general and unassigned callers can signal without either binding
(`project/instrukt/policy/standing-agent-freedom`).

<!-- planned-change:review-by-another-provider -->
| Family | Actions | Objects and current instrukt surface |
| --- | --- | --- |
| Documentation | `docs-read`, `docs-write` | Snippets and documentation workspace: `docs index|get|schema|validate`; `docs fold` mutates the target workspace. |
| Work records | `todo-read`, `todo-write`, `bug-report` | Todos and bugs: `todo-read` is `todo list|show`, `bugs list` and `bugs suppressions`; `todo-write` is create, update, freeze, unfreeze, remove, reactivate and known-issue suppression writes, and creation addresses the containing project; `bug-report` is `bugs report`, with or without `--approved`, and addresses the project the report names (`project/instrukt/spec/feature/work/todos`); at `own` that is the assignment's project. |
| Evidence | `artifact-read`, `artifact-write`, `stamp` | Todo artifacts and stamps: `todo artifacts list|read|diff`, `write`, and `todo stamp`; flag-specific phase/attempt checks remain with work. |
| Orchestration | `todo-orchestration`, `assignment-write`, `integration` | `todo work`; `todo attempt|bind` and attempt failure/no-start resolution; confirmed delivery via `todo deliver`. Native delegation is outside this catalog. |
| Session observation and binding | `session-observe`, `history-read`, `standing-bind` | `sessions list`, extracted history search/read, `events bind` reservation/binding/no-start resolution. These do not add a general session messaging API. |
| Agent availability | `agents-read`, `agents-write` | Runtime/profile/model availability: `agents list|availability`, `agents status`. |
| Configuration | `config-read`, `config-write`, `secrets-write` | `config get|show|validate|schema`, `config init|patch`, protected `secrets set|generate`; agents-file role/bundle edits are configuration writes. Secrets are never exposed by read grants. |
| Repository | `repository-read`, `repository-write`, `code-commit` | `hooks status`; `init`, `hooks install|remove`; `repo commit` in the assigned authoring workspace. Raw git is outside this catalog. |
| Publication | `publication` | `sync` and hook-triggered publication for the selected project and positions; position ownership remains mandatory. |
| Inspection | `code-check`, `eval-read` | `specs coverage|reserve|trace`, `blueprint affected|path|query|explain|status`, `eval report` and `eval query`. Engine queries remain subject to their own interface. |
| Events | `events-read`, `attention-raise`, `operator-alert` | `events list|schema|status`; `attention-raise` is `events raise`, addressing the project the raise belongs to, at `own` the assignment's project (`project/instrukt/spec/feature/runner/fleet-attention`); `operator-alert` is `events alert`, addressing the caller's own standing procedure session (`project/instrukt/spec/feature/runner/anomaly-notification`). Subscription declarations retain their documentation/configuration write boundary. |
| Tool servers | `mcp-access` | `mcp list|list-tools|call|clients|discover|check-ingress|sign-in|sign-out`: the servers the caller's scope shows and calls to their tools, under `project/instrukt/spec/feature/runner/mcp-access`. Which login a call carries is decided there, never by this grant. `own` reaches the servers of the assignment's own company (plus machine-wide open servers that company's sessions see) when bound to a company, or machine-wide servers (without naming any company) when bound to the platform; focused project-only assignments do not own authenticated machine-wide servers. `any` lifts that restriction and changes nothing in which servers the caller sees, which company it may name or which login a call carries. |
| Company conversations | `company-reply` | `company reply`, `company status`, `company message`, `company scheduled list`, `company scheduled cancel`, `company members`, and `company channels`: send an explicit reply, set curated working status, send or schedule direct outreach, list or cancel native scheduled messages, or list full workspace members or reachable joined channels for the caller's active company connector binding (`project/instrukt/spec/feature/company/conversations`). `own` reaches the caller's own bound company and connector (its bound conversation for `company reply` under `session_scope: conversation`, any admitted conversation on that `(company, connector)` for `company reply` under `session_scope: company`, strictly the active addressed turn's admitted conversation for `company status`, full workspace members of that `(company, connector)` for `company members`, reachable joined channels of that `(company, connector)` for `company channels`, and scheduled or immediate outreach on that `(company, connector)` for `company message` and `company scheduled list|cancel`); object checks always require an active company conversation binding (and an active addressed turn for `company status`) and never cross companies or connectors. |
| Screening | `safety-check` | `is-safe`: stateless untrusted-text safety check using global `llm.screening` (`project/instrukt/spec/domain/screening`). |
| Installation and runner | `installation-read`, `installation-write`, `runner-execute` | `ticks status`, `install --check`, `fleet members`, `fleet check-removal`; `install` convergence/withdrawal; `run`, `tick`, hook workers, blueprint workers and the internal webhook receiver execute their declared work. Internal entry paths retain object checks and receive no caller-selected role bypass. |
<!-- change:review-by-another-provider -->
| Family | Actions | Objects and current instrukt surface |
| --- | --- | --- |
| Documentation | `docs-read`, `docs-write` | Snippets and documentation workspace: `docs index|get|schema|validate`; `docs fold` mutates the target workspace. |
| Work records | `todo-read`, `todo-write`, `bug-report` | Todos and bugs: `todo-read` is `todo list|show`, `bugs list` and `bugs suppressions`; `todo-write` is create, update, freeze, unfreeze, remove, reactivate and known-issue suppression writes, and creation addresses the containing project; `bug-report` is `bugs report`, with or without `--approved`, and addresses the project the report names (`project/instrukt/spec/feature/work/todos`); at `own` that is the assignment's project. |
| Evidence | `artifact-read`, `artifact-write`, `stamp` | Todo artifacts and stamps: `todo artifacts list|read|diff`, `write`, and `todo stamp`; flag-specific phase/attempt checks remain with work. |
| Orchestration | `todo-orchestration`, `assignment-write`, `integration` | `todo work`; `todo attempt|bind` and attempt failure/no-start resolution; confirmed delivery via `todo deliver`. Native delegation is outside this catalog. |
| Session observation and binding | `session-observe`, `history-read`, `standing-bind` | `sessions list`, extracted history search/read, `events bind` reservation/binding/no-start resolution. These do not add a general session messaging API. |
| Agent availability | `agents-read`, `agents-write` | Runtime/profile/model availability: `agents list|availability|select`, `agents status`. |
| Configuration | `config-read`, `config-write`, `secrets-write` | `config get|show|validate|schema`, `config init|patch`, protected `secrets set|generate`; agents-file role/bundle edits are configuration writes. Secrets are never exposed by read grants. |
| Repository | `repository-read`, `repository-write`, `code-commit` | `hooks status`; `init`, `hooks install|remove`; `repo commit` in the assigned authoring workspace. Raw git is outside this catalog. |
| Publication | `publication` | `sync` and hook-triggered publication for the selected project and positions; position ownership remains mandatory. |
| Inspection | `code-check`, `eval-read` | `specs coverage|reserve|trace`, `blueprint affected|path|query|explain|status`, `eval report` and `eval query`. Engine queries remain subject to their own interface. |
| Events | `events-read`, `attention-raise`, `operator-alert` | `events list|schema|status`; `attention-raise` is `events raise`, addressing the project the raise belongs to, at `own` the assignment's project (`project/instrukt/spec/feature/runner/fleet-attention`); `operator-alert` is `events alert`, addressing the caller's own standing procedure session (`project/instrukt/spec/feature/runner/anomaly-notification`). Subscription declarations retain their documentation/configuration write boundary. |
| Tool servers | `mcp-access` | `mcp list|list-tools|call|clients|discover|check-ingress|sign-in|sign-out`: the servers the caller's scope shows and calls to their tools, under `project/instrukt/spec/feature/runner/mcp-access`. Which login a call carries is decided there, never by this grant. `own` reaches the servers of the assignment's own company (plus machine-wide open servers that company's sessions see) when bound to a company, or machine-wide servers (without naming any company) when bound to the platform; focused project-only assignments do not own authenticated machine-wide servers. `any` lifts that restriction and changes nothing in which servers the caller sees, which company it may name or which login a call carries. |
| Company conversations | `company-reply` | `company reply`, `company status`, `company message`, `company scheduled list`, `company scheduled cancel`, `company members`, and `company channels`: send an explicit reply, set curated working status, send or schedule direct outreach, list or cancel native scheduled messages, or list full workspace members or reachable joined channels for the caller's active company connector binding (`project/instrukt/spec/feature/company/conversations`). `own` reaches the caller's own bound company and connector (its bound conversation for `company reply` under `session_scope: conversation`, any admitted conversation on that `(company, connector)` for `company reply` under `session_scope: company`, strictly the active addressed turn's admitted conversation for `company status`, full workspace members of that `(company, connector)` for `company members`, reachable joined channels of that `(company, connector)` for `company channels`, and scheduled or immediate outreach on that `(company, connector)` for `company message` and `company scheduled list|cancel`); object checks always require an active company conversation binding (and an active addressed turn for `company status`) and never cross companies or connectors. |
| Screening | `safety-check` | `is-safe`: stateless untrusted-text safety check using global `llm.screening` (`project/instrukt/spec/domain/screening`). |
| Installation and runner | `installation-read`, `installation-write`, `runner-execute` | `ticks status`, `install --check`, `fleet members`, `fleet check-removal`; `install` convergence/withdrawal; `run`, `tick`, hook workers, blueprint workers and the internal webhook receiver execute their declared work. Internal entry paths retain object checks and receive no caller-selected role bypass. |
<!-- /planned-change:review-by-another-provider -->


Review evidence and pull-request co-review belong to the Evidence family:
`instrukt review record`, `instrukt review exempt`, `instrukt review reply` and
`instrukt review owner-approve` are `stamp`, and `instrukt review show` and
`instrukt review read` are `artifact-read`, addressing the review evidence and
pull-request co-review surface of the project the caller stands in. The shipped
`review` bundle carries `stamp` at `own` (and `read` carries `artifact-read` at
`any`), so `build-reviewer` and `commit-reviewer` reach these commands without
a new action or bundle; what a caller may read, reply to or record is decided
by work's own admission invariants, which bind every caller alike regardless of
role class (`project/instrukt/spec/feature/work/github-apps`,
`project/instrukt/spec/feature/work/review-conversation`) — restricting
`instrukt review reply` and `instrukt review owner-approve` to independent
reviewer sessions whose resolved role selects the configured reviewer App
(refusing authoring, orchestrator and integrator roles). For a post-attempt
co-review revision of a todo's build verdict (`instrukt todo stamp <slug>
--verdict ... --phase build_review --commit <sha>` and its updated
`review-findings` artifact), object admission admits both the todo's original
`build-reviewer` (after its attempt released) and a woken `commit-reviewer`
successor for that pull request within that project, subject to work's
revision-order and independence invariants
(`project/instrukt/spec/feature/work/stamps`). `instrukt review export` and
`instrukt review import` move a computer's review evidence for a project and
are `installation-write`, addressing this computer's installation
(`project/instrukt/spec/feature/work/github-apps`).

`instrukt repo commit --exempt` is `code-commit`: the exemption it records
is the commit's own, declared in the commit act by the session the commit
names, and the evidence's admission invariants decide whether it is admitted,
for every caller alike (`project/instrukt/spec/feature/work/github-apps`).
Recording an exemption for a commit already made is `instrukt review exempt`,
which is `stamp`.

`instrukt repo reclaim` belongs to the Repository family: it is `code-commit`,
so the roles that commit in a todo's worktree are the roles that reclaim it.
Its object is the workspace the caller's assignment records, wherever the
caller stands: `own` reaches it for every caller whose assignment records
one. The grant reaches the command; which session may reclaim at a given
moment is decided by the worktree's own writer admission, which binds every
caller alike (`project/instrukt/spec/feature/runner/worktree-reclamation`).

`instrukt repo submit` likewise belongs to the Repository family: it is
`code-commit`, addressing the caller's current worktree (just as `instrukt
repo commit` does), so `own` reaches it in a workspace the caller's assignment
records and roleless ad-hoc sessions (with or without a runtime session ID)
are admitted subject to the command's own workspace invariants. Standing and
agent sessions are not refused by company binding
(`project/instrukt/policy/standing-agent-freedom`); whether the current
directory is an eligible non-todo, non-company-repository linked worktree on a
non-canonical branch with a clean tree is decided by
`project/instrukt/spec/feature/runner/worktree-submission` and
`project/instrukt/spec/domain/runner`, which bind every caller alike.

`instrukt init --company <key>` belongs to the Repository family: it is
`repository-write`, and its object is the company's home, a machine-wide
object, so only `any` reaches it for `focused` roles; standing and agent
sessions are not refused by company binding
(`project/instrukt/policy/standing-agent-freedom`,
`project/instrukt/spec/feature/configuration/company-homes`, Generation).

`instrukt company list` belongs to the Configuration family: it is
`config-read`, and its object is the computer's companies directory, a
machine-wide object, so only `any` reaches it for `focused` roles; standing
and agent sessions are not refused by company binding
(`project/instrukt/policy/standing-agent-freedom`,
`project/instrukt/spec/feature/configuration/company-homes`, Listing).

`instrukt docs units`, `instrukt docs budget` and `instrukt docs render --check`
belong to the Documentation family as `docs-read`. Their object is the checkout
the caller stands in. The budget check is read-only, repository-local and
untraced; its offline input and output contract is publication's
(`project/instrukt/spec/feature/publication/compressed-units`). Writing
`instrukt docs render` is `docs-write`. Skill plumbing follows Publication
commands below.

Scope is always authored as `own` or `any`. `any` reaches every object the
action addresses and adds no exemption to that object's invariants. `own`
reaches only objects bound by the recorded assignment. For machine-wide
objects, `own` is empty unless that machine-wide configuration or installation
responsibility is explicitly part of the recorded assignment; being in a
project does not own the machine.

`instrukt hooks run`, the call in each of instrukt's hook sections
(`project/instrukt/spec/feature/repository/hook-sections`), belongs to the
Repository family: it is `code-commit`, addressing the working tree the hook
runs in, so `own` reaches it in the workspace the caller's assignment records.
The detached `hooks worker` a post-hook starts remains `runner-execute`, and
the sync it runs remains `publication`.

`instrukt backup` belongs to the Installation and runner family, addressing
this computer's installation (a machine-wide object reached only by `any` for
`focused` roles): `instrukt backup list` is `installation-read`, and
`instrukt backup run` and `instrukt backup restore` are `installation-write`,
matching `instrukt review export` and `instrukt review import`; standing and
agent sessions are not refused by company binding
(`project/instrukt/policy/standing-agent-freedom`,
`project/instrukt/spec/feature/runner/home-backup`).

`instrukt ingress provision` and `instrukt ingress revoke` belong to the
Installation and runner family as `installation-write` (a machine-wide
operator object reached only by `any` for `focused` roles; standing and agent
sessions are not refused by company binding), and each invocation is recorded
as governed activity (`project/instrukt/spec/feature/work/governed-activity`,
`project/instrukt/spec/feature/runner/outbound-tunnel-ingress`).

`instrukt workspace` belongs to the Workspaces family
(`project/instrukt/spec/feature/workspace/living-workspaces`):
`instrukt workspace list` and `instrukt workspace show` are `workspace-read`,
and `instrukt workspace init`, `instrukt workspace update`,
`instrukt workspace record`, `instrukt workspace rm`, and
`instrukt workspace restore` are `workspace-write`. A project-scoped workspace (`project/<slug>/<name>`)
addresses that project, so `own` reaches the project bound by the caller's
recorded assignment and `any` reaches any project's workspaces; a global
workspace (`global/<name>`) is a machine-wide object reached only by `any`
(being assigned to a project does not own the machine). The shipped `read`
bundle carries `workspace-read` at `any`, the shipped `worker` bundle carries
`workspace-write` at `own`, and `all` carries both at `any`. Enforcement
applies only to `focused` roles; standing and agent sessions are not refused by
company binding (`project/instrukt/policy/standing-agent-freedom`).

`instrukt is-safe` belongs to the Screening family: it is `safety-check`,
using the computer's global `llm.screening` settings for a
stateless read-only check that requires no project or repository context. The
shipped `read` and `all` bundles carry `{action: safety-check, scope: any}`,
so every shipped role that reads — focused roles and company conversations
among them — can screen untrusted text before reading it
(`project/instrukt/spec/domain/screening`).

`instrukt todo reply <slug> --comment <comment-key>` belongs to the Work
orchestration family as `todo-orchestration` (`Action::TodoOrchestration`),
addressing the caller's own bound todo (the `orchestrate` bundle carries it;
focused workers without `orchestrate` are refused it, and work's command
boundary further restricts posting to an active bound `todo-owner`
answering a comment on that todo's reflected issue or pull request as the
author App). `instrukt todo stamp <slug> --prd-approved|--task-approved|--request-changes <gate> --github-comment <comment-key>`
uses the existing `stamp` action (`Action::Stamp`), subject to work's
owner-only GitHub-mention turn and cited-comment admission invariants
(`project/instrukt/spec/feature/work/approvals`,
`project/instrukt/spec/feature/work/github-record`).

Only a `focused` caller needs an effective grant to alert or raise.
The respective `any` grants remove the object limits of `own`. An absent
grant or an unmet focused scope stops the command before it records or
publishes a signal.

The signal and its target follow
`project/instrukt/spec/feature/runner/anomaly-notification` and
`project/instrukt/spec/feature/runner/fleet-attention`.

### Product feedback permissions

`feedback-submit` is the machine-wide action for `instrukt feedback`.
The shipped default, company assistant, standing and platform agent surfaces
include it. Focused coding assignments have no submission grant, including
through a shared worker bundle. Effective focused grants must exclude this
action even after bundle expansion. This keeps repository workers from
posting outside their assignment (`sdlc/policy/security-awareness`).
Standing and agent grants retain their awareness semantics
(`project/instrukt/policy/standing-agent-freedom`).

The curation procedure declares `feedback-curator`. Its shipped focused
role reads the procedure and requests operator attention for its own
digest through `operator-alert` at own scope. Only the reference-only
form in `project/instrukt/spec/feature/runner/anomaly-notification`
is in scope for this focused assignment. The assignment comes from
the platform start in `project/instrukt/spec/feature/runner/session-continuity`.
Model choice follows `project/instrukt/spec/feature/configuration/agent-selection`.

### Caller and object resolution

The selected runtime adapter recognizes the native caller and maps its
environment to a native session reference `<runtime>:<native-id>`
(`project/instrukt/spec/feature/runtime/adapter`). The environment identifies
the session, not its role. Role, todo and scope come from that session's
recorded binding, never an environment role variable, a `--role` target
argument, the current directory, a display title or git author.

For work sessions, work's `session_bindings` and attempt evidence supply the
project, durable todo identity, role, lane, attempt, worktree and branch. Native
children bind through the existing reserved attempt and matching native session
and workspace evidence. A prepare driver retains its recorded placement; a work
driver and its admitted child use the recorded shared todo workspace. An
`own` grant on todo evidence names that todo; on repository or documentation
mutation it names the assignment's recorded workspace. Rename follows durable
todo identity. Merely inspecting another todo never binds it.

For a subscribed responsibility, runner's standing assignment/generation supplies
the canonical procedure, exact subscription home, optional subject and own
thread. Project scope resolves to that recorded project home; platform scope
resolves to the recorded platform responsibility, not all projects. The
subject does not imply a todo claim. The own-thread object is the caller's
recorded native session. Scheduled and other
instrukt starts retain their role and placement in their existing assignment
evidence. No second session registry or login identity is introduced.

A recognized session with no instrukt assignment is roleless; an unreadable,
contradictory or partially lost known assignment is a resolution failure, not a
roleless fallback. Recovery names the affected binding/attempt or standing key.
When one native session is reused across sequential attempts of the same
project, todo, role and worker class, an active unreleased attempt supersedes
earlier released attempts and released history resolves to the highest attempt;
contradictory binding facts or attempts spanning different active assignments
or scopes remain resolution failures.
Assignment facts remain fixed for that assignment; reading another procedure
inline changes none. Current role configuration supplies its grants and model
preferences; configuration edits do not rewrite an assignment's recorded role,
todo, home or placement.

On a home an earlier release left behind, every command resolves its
caller's assignment from the older state as found
(`project/instrukt/spec/feature/work/state-database`) and reads the machine's
configuration for it converted in memory, migrating nothing, so a known
assignment stays known. The upgrade boundary (`instrukt install` and
`instrukt backup restore`,
`project/instrukt/spec/feature/runner/module-installation`) admits or refuses
its caller by that assignment's grants, as on a
current home, before it backs anything up or migrates anything. Role-aware
help lists what the assignment permits, and the diagnostic reads are admitted
by its grants and report the older home
(`project/instrukt/spec/feature/configuration/owned-files`). Any other command
whose admission or work reads the older state or an older machine document
refuses with the `instrukt install` door, whatever its grants.

### Shipped bundles and role entries

`crates/instrukt-core/src/config/shipped/agents.yaml` is the single source of
truth for the shipped named bundles, role entries, classes, grant compositions,
GitHub App references, and model candidates (editable in
`~/.instrukt/agents.yaml` and inspectable via `instrukt agents list`). Its
entries cover every role declared by instrukt's shipped procedures, the
`company-agent` role the runner gives a conversation session
(`project/instrukt/spec/feature/company/conversations`), and the reserved
`default` and `event-handler` fallbacks. Model choices
follow `project/instrukt/spec/feature/configuration/agent-selection`; `github_app`
names only the GitHub identity reference, never model selection.

A company connector may declare `role: technical-coordinator`; its sessions
then start from `general/procedure/technical-coordinator`, the procedure
declaring that role, rather than from company assistance. Its shipped entry in
`crates/instrukt-core/src/config/shipped/agents.yaml` includes configuration
write awareness (`configure`) so its role-aware help and briefings surface
`instrukt config`. Because a company
conversation binding carries no bound project or todo, `own`-scoped work-record
grants do not match a target project on their own; as a `standing` role, the
session carries its grants as declared focus and relies on object-level checks
rather than focused-class command refusals.

A company's agent reports defects of the system it works through
(`general/procedure/bug-reporting`) into the project that owns the defect on its
computer, which its own assignment never binds; `report` therefore reaches any
project at `any`. It is the company agent's only work-record write: it holds no
`todo-write`, so it creates, changes and withdraws no other todo. What a
report files is the work context's
(`project/instrukt/spec/feature/work/todos`).

`sdlc-coordinator` is the standing role of a project's fleet coordination. Its
`own` scope is the project home of its standing assignment. Its
fleet-attention grants (`project/instrukt/spec/feature/runner/fleet-attention`)
are `read`, reaching the events and records a condition names; `record`,
reaching that project's todos with the holds, dependencies and withdrawals that
answer a condition; and `orchestrate`, reaching that project's sessions.
`report` files a defect of the system it works through into the project that
owns the defect, as it does for a company's agent.

The shipped bundles in the agents file declare which roles receive
`attention-raise` and `operator-alert`. The usual command surface those
grants describe for a standing or general agent is guidance.

A subscribed procedure with no explicit `role` receives `event-handler` at
entry and in its resolved publication metadata. The author can declare a role
and configure it as `focused` with narrower grants. Workflow role membership
applies only to workflow-dispatched procedures; a handler works independently
of todos and never needs an artificial workflow role entry.

### Enforcement, help and validation

The CLI resolves the caller and target action/object before admitting its
operation. A `focused` role needs a matching effective grant. Failure changes
no target and names the role, action and object scope plus the sanctioned
reporting path: return the required action to the dispatcher in the role's
own output/artifact. A dispatcher can perform it or change the assignment
through normal configuration/admission; a caller cannot widen its own role
by supplying target arguments. An object refusal instead names the actual
door: the holding claim, admitted attempt/phase or writer path.

For `standing` and `agent`, grants shape the help and initialized briefing;
they do not refuse an otherwise valid action outside the usual surface. The
shipped event-handler and default show the complete surface. A focused role's
help shows only permitted commands/forms, their action and scope, with object
constraints named. Briefs carry the resolved role, class, grants and assignment
scope. Help and execution use the same code-owned action mapping. Every class
and the roleless caller still pass claim, phase, shared-workspace admission,
publication ownership and single-writer-on-main checks.

Configuration validation rejects unknown classes, action names, bundle names,
scopes and malformed grants; it reports configured role entries that no
installed procedure declares. `default` and the implicit `event-handler` are
reserved fallback entries and `company-agent` is the role the runner gives
conversation sessions; none of the three is an undeclared-procedure finding. Configuration
inspection shows the effective class, expanded grants, selection and App
reference without secrets. Procedure names remain open: an unconfigured
declared role uses `default` rather than being rejected as an unknown role.
### Publication commands

Hidden skill plumbing uses the existing repository-local docs-write action in
every mode. Ordinary company-project discovery and reading retain the existing
docs-read action and object checks, without an embedded-base read surface.
Hiding help grants nothing. Neither operation changes role grants, company
speaker admission, assignment scope or source ownership
(`project/instrukt/spec/domain/configuration`).

## Use cases

### UC-RCAP1: Delegate focused work with an inspectable command scope

```gherkin
Given a developer delegates a todo to a focused role with scoped bundle grants
When its bound session reads instrukt help and records its assigned work
Then help shows the permitted surface and the assigned writes are admitted
But a command outside those grants is refused before mutation with its reporting path
And a command against another live claim still meets the object's claim gate
```

### UC-RCAP2: Publish an event responsibility without configuring a new role

```gherkin
Given a developer publishes a subscribed procedure without an explicit role
When an event activates it with todos off
Then its assignment uses event-handler with unrestricted awareness capabilities
And an unknown explicit role uses default with its recorded role name preserved
When the developer declares and configures a focused handler role
Then new assignments enforce that role's grants
```

### UC-RCAP3: A company's agent may report defects and change no other work

```gherkin
Given a company's agent in a conversation
When it reads what it may do
Then reporting a defect into any project on its computer and reading which defects are already reported are among its actions
And creating, changing or withdrawing any other work is not
```

### UC-RCAP4: A focused author's hook runs are admitted in its own workspace

```gherkin
Given a focused author holding code-commit at own, bound to its assigned worktree, with instrukt's hooks installed
When it commits there
Then the hook runs its commit triggers are admitted
But a hook run it starts outside its assigned worktree is refused before it runs, with its reporting path
```

### UC-RCAP5: The upgrade boundary admits its caller by the caller's own grants on a home an earlier release left behind

```gherkin
Given a home whose state and machine configuration an earlier release left behind, with assignments recorded for agents' sessions
When a focused agent whose role lacks installation-write runs instrukt install
Then it is refused by its grants, as on a current home, and nothing is backed up or migrated
And the refusal does not direct it to run instrukt install
When a focused agent whose role holds installation-write runs instrukt install
Then it is admitted, as on a current home
When a focused agent asks for help or runs instrukt config validate
Then its help lists only what its own role permits, and the validation is admitted by that role's grants, as on a current home
```

### UC-RCAP6: Admit a focused platform role to machine-wide MCP servers under own scope without exposing company servers

```gherkin
Given the operator assigns a focused platform-scoped role granted scoped MCP access at own
When that platform session invokes MCP access for machine-wide servers without naming a company
Then the invocation is admitted
But when that platform session attempts to target a company's MCP servers
Then the invocation is refused before reaching any company declaration
And when a focused project-scoped role holding only own MCP access invokes MCP access
Then the invocation is refused with its reporting path
```

## Known caveats

- Capabilities cover instrukt commands only. File edits, raw git, `gh` and
  native runtime tools remain governed by the runtime's permission mode.
  Per-role runtime permission mode is unspecified.
- This contract adds no agent-to-agent discussion design or session-authority
  hierarchy. Native conversation operations retain their existing contracts.
- `company-agent` is a `standing` role, so its grants shape its help and
  briefing and refuse nothing: an instrukt command outside `read`, `tools` and
  `report` is held back by its procedure
  (`company/procedure/assistance`), not refused by this layer.
- A `focused` role without `code-commit`, such as a reviewer, is refused the
  hook run a commit of its own triggers, and that commit is made without what
  instrukt generates. Every shipped `focused` role that commits holds
  `code-commit` through `worker`.

## See Also

- [project/instrukt/spec/domain/configuration](../../domain/configuration.md)
- [project/instrukt/spec/feature/configuration/agent-selection](agent-selection.md)
- [project/instrukt/spec/feature/work/github-apps](../work/github-apps.md)
- [project/instrukt/spec/feature/work/state-database](../work/state-database.md)
- [project/instrukt/spec/feature/runner/procedure-standing-agent](../runner/procedure-standing-agent.md)
- [general/principle/trust-and-guardrails](../../../../domain/general/principle/trust-and-guardrails.md)
