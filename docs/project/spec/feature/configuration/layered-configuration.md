---
description: '`instrukt.yaml` in a global and a project layer, and a company home''s own document — which key lives where, how the layers combine, validation, schema versions and migration.'
---

# Layered Configuration — Spec

## What it is

`instrukt.yaml` uses one schema read in two layers,
like git's user and repository configuration. The global layer
(`~/.instrukt/instrukt.yaml`) holds a machine's defaults and what only the
machine may decide; the project layer (`instrukt.yaml` at the repository root)
holds what the project declares, and overrides the global layer where a key
may live in both. Validation knows, per key, which layer it may live in.
Each layer carries the `schema_version` of its own kind's schema, and older
documents are migrated.
Conversion retains supported existing settings. Omitted dependency-update branch selection follows
`DEFAULT_DEPENDENCY_BRANCH_PREFIX` in configuration's schema declaration
(`crates/instrukt-core/src/config/_schema.rs`).

## Canonical fields

`runner.runtime` chooses a compiled adapter. Dispatch preferences are checked
against the selected runtime's native and adapter capabilities, never executable
configuration. Agent-native instructions are configuration prose rendered at read time;
they are not adapter command templates.

### History enablement

`modules.history` is a global-only boolean and defaults on; project layers
cannot declare or override it. Operational enablement is owned by
`project/instrukt/spec/feature/runner/history`; infrastructure demand is owned
by `project/instrukt/spec/feature/runner/module-installation`.

### Todos enablement

`modules.todos` is a project-only boolean. Inside an adopted project repository
it defaults on (`modules.todos: false` opts a project out, such as for company
homes, docs-only repos, or non-SDLC repos); outside an adopted project it is
off, and the global layer cannot declare it. Whenever `modules.todos` is active
for a project, blueprint is enabled automatically (no separate
`modules.blueprint` toggle exists; repositories with `modules.todos: false`
keep blueprint off).

Whenever `modules.todos` is active in an adopted project, valid global
`llm.screening` is required with every entry's `api_key` reference resolved
from the machine's protected secrets. An absent, invalid, or secret-missing
`llm.screening` produces a cross-setting validation finding at `modules.todos`
(`TodosNeedScreening`) naming the configuration and secrets doors
(`sdlc/principle/design-fundamentals`, Fail Fast).


On a build computer this holds only for a project whose todos it keeps itself
(`project/instrukt/spec/feature/runner/build-computers`): what reaches another
computer's list is screened there.


- `config validate` (project and global) and `instrukt install --check` report
  the finding without changing anything.
- `config patch` refuses a project write that enables `modules.todos` without
  valid global `llm.screening`, and refuses a global write that removes or
  breaks `llm.screening` while `modules.todos` is active in any published
  project checkout. Patching an unrelated key on a layer where the finding
  already stood (or patching `llm.screening` into compliance, or setting
  `modules.todos: false`) is not blocked by the pre-existing finding.
- Loaded runner admission withholds only `todos` admission
  (`AdmittedProject::todos = false` on affected projects) while leaving
  unrelated capabilities (events, `history`, `company`, `backup`, `review`)
  running; `instrukt todo` commands refuse naming the finding and door.

### Destructive runtime retention

`runner.purge_finished_after` is global-only. Purging stays off until the
operator explicitly sets a duration. The retention policy admits every
representable positive whole-unit duration in the published global schema
grammar, down to a single second. The schema describes the grammar with a
pattern and declares the disabled default. Validation also checks that the
span fits the supported time range.

One setting covers both human dialogue and background-only work. There are
no category-specific overrides. Configuration owns conversion of earlier
settings (`project/instrukt/spec/domain/configuration`). The runner applies
the window and determines eligibility under
`project/instrukt/spec/feature/runner/thread-retention`.

An enabled setting requires compiled guarded-purge support, distinct from
archive support. Configuration admission does not certify an installed server;
`project/instrukt/spec/domain/runtime` owns that separate compatibility check.
History enablement remains independent. No maintenance cadence, capture status
or behavioral-extraction completion is a retention configuration value.

### Event enablement

Event transport and standing procedure activation are always active whenever
`runner.runtime` is configured in the global layer (and intake/publication are
active on a dedicated receive-only ingress computer where `ingress.computer`
names this machine and `ingress.reactions` names another). There is no
`modules.events` configuration toggle. On plain non-runner CLI machines without
`runner.runtime` configured (and not acting as a receive-only ingress),
subscriptions remain in published documentation and produce no activation, and
neither NATS nor background runner services are required. A nonempty valid
`webhooks:` map in a project layer or a company home adds receiver demand only
on the designated ingress computer while events are active there; an empty map
adds no receiver demand. `webhooks:` and `events.watch:` remain strictly opt-in
with zero overhead when absent and never silently activate a runner on a
non-runner machine. Installation and withdrawal are owned by
`project/instrukt/spec/feature/runner/module-installation`; these schema rules
install nothing.

### Product feedback

The global `feedback` mapping keeps the following choices independent.
Omitting the mapping enables nothing. Project layers and company homes
cannot supply it. Only the machine owner chooses the recipient of an
observation (`system/policy/information-boundaries`).

- `feedback.destination` selects the sender destination described in
  `project/instrukt/spec/feature/runner/product-feedback`. A custom address
  is an absolute HTTPS URL with a host and optional port, path and query.
  User information and fragments are invalid. Treat the address as a
  literal, independent of the current checkout and caller.
- `feedback.secret` and `feedback.receiver.secret` are separate optional
  machine secret references under
  `project/instrukt/spec/feature/configuration/owned-files`. An enabled
  part requires its declared secret to resolve to a nonempty bearer token.
  A missing or malformed value is a finding at the reference. Only removal
  of the receiver reference selects unauthenticated intake.
- `feedback.receiver.enabled` enables intake only on the designated ingress.
  `feedback.curation.enabled` enables the nightly pass only on the explicitly
  named reacting computer. Both switches default to disabled. Either opt-in
  requires distinct ingress and reactions identities and a configured
  TLS-first cluster endpoint. The general reactions default remains available
  to other uses. The operator keeps the cluster store off ingress and the
  reacting computer free of public listeners.
- Curation additionally requires admitted screening, a selected runtime and
  an explicit operator notification route. The operator supplies a runtime
  with usable thread links and a route to the platform administrator
  (`project/instrukt/spec/feature/runner/anomaly-notification`).

Validation and edits check the effective combination. A sender alone
requires none of the collector's infrastructure. An invalid collector
setting cannot redirect a sender or withdraw an unrelated inbound route
(`sdlc/principle/design-fundamentals`).

### Automatic review enablement

`review.automatic` is a boolean allowed in the project layer only and defaults
off. On, it opts that project in to automatic independent review: the runner
observes its pull requests and the integration candidate carries the review
status (`project/instrukt/spec/feature/runner/pull-request-review`,
`project/instrukt/spec/feature/workflow/integration-gate`). A global value is a
finding: no machine setting opts a repository in. The setting is independent of
`modules.todos`.

Each of these is a finding at `review.automatic`, in plain words naming what is
missing:

- `runner.runtime` is not configured in the machine's global layer, since a
  review request is delivered as an event on a runner-enabled host;
- the project's code is not on GitHub
  (`project/instrukt/spec/feature/work/github-record`);
- the active published set for the project does not route
  `runner.review_needed` to `sdlc/procedure/lifecycle/work/review-commits` and
  to nothing else: that procedure is active in the set, subscribes by that
  exact type and declares the `commit-reviewer` role, the role whose App
  publishes the verdict, and it is the only procedure subscribed to the type
  (`project/instrukt/spec/feature/runner/procedure-subscription-routing`,
  `project/instrukt/spec/feature/work/github-apps`). A pattern that merely
  matches the type, another procedure in its place whatever role it declares,
  that procedure under another role, and a second subscribed procedure each
  leave the finding standing;
- work's readiness for automatic review reports an unmet finding for the
  project identity or the reviewer identity on the repository
  (`project/instrukt/spec/feature/work/github-apps`).

`config patch` refuses a write that would switch it on with such a finding,
under its revision check and whole-document validation
(`project/instrukt/spec/feature/configuration/configuration-editing`).
`config validate` and `install --check` report it without changing anything
(`project/instrukt/spec/feature/runner/module-installation`). A project layer
that arrives with it through a commit is not admitted for automatic review on
that computer; its other capabilities are unaffected. The readiness findings need
GitHub; while GitHub cannot be asked, admission waits and retries rather than
refusing or admitting.

### Owner-review setting

`review.owner_approval` is a boolean allowed in the project layer only and
defaults off (`false`). On, every pull request covered by
`project/instrukt/spec/feature/work/review-conversation` (both todo pull
requests and pull requests under automatic review) is owner-gated from its
first review, requiring a project owner's approval (given on that head or
carried by the independent reviewer) before that head carries instrukt's
approving review status or reaches the canonical branch
(`project/instrukt/spec/feature/workflow/integration-gate`).

The key lives under the forge-agnostic `review:` map beside `review.automatic`
(never under `github:`), is independent of both `review.automatic` and
`modules.todos`, and introduces no extra readiness findings of its own. A
global value or non-boolean value is a validation finding at
`review.owner_approval`: `config patch` refuses it and `config validate`
reports it without changing anything. The setting governs final pull-request
approval only: preparation reviews, change-requesting rounds and commits
outside a pull request are unaffected.

### Contributor pull-request intake setting

`review.contributor_intake` is a boolean allowed in the project layer only and
defaults off (`false`). On, the project opts in to staged contributor
pull-request intake (`project/instrukt/spec/feature/runner/contributor-pull-requests`).
It requires `review.automatic: true` and `modules.todos: true`; missing
prerequisites report a validation finding at `review.contributor_intake` and
withhold contributor intake without disabling automatic pull-request review.

### Regenerable output declaration

`regenerable` is a list of paths allowed in the project layer only; absent or
empty, the project declares nothing. Each entry names one location inside a
checkout of the project, relative to the checkout's root, that the project
rebuilds from its committed sources. Worktree reclamation is its only reader
and owns what a removal does
(`project/instrukt/spec/feature/runner/worktree-reclamation`). The key holds
locations and never a command: a project layer decides nothing that runs on
the machine.

An entry is a finding at `regenerable`, naming the entry, when it is empty or
absolute, steps to a parent directory, names the checkout's root itself, or
names the repository's `.git` or a location under it. A global value is a
finding.

`config patch` refuses a write that would introduce such an entry, under its
revision check and whole-document validation
(`project/instrukt/spec/feature/configuration/configuration-editing`).
`config validate` reports it without changing anything. A project layer that
arrives with it through a commit is not admitted for reclaiming declared
output on that computer; the project's other capabilities are unaffected. Installation inspection reports
the withheld reclamation
(`project/instrukt/spec/feature/runner/module-installation`), and no declared
output is removed without an admitted declaration; the release of a delivered
todo's worktree does not depend on it
(`project/instrukt/spec/feature/runner/worktree-reclamation`).

### Home backup configuration

`backup` is allowed in the global layer only; a project layer or company home
never configures machine backup (`project/instrukt/spec/feature/runner/home-backup`).
When absent, home backup is unconfigured and creates no scheduling or alerting
demand.

When present, `backup` declares:

- **Required:**
  - `endpoint` — S3-compatible endpoint URL: an `https` URL (or loopback
    `http` for local verification, as in
    `project/instrukt/spec/feature/runner/mcp-access`) with no embedded
    credentials or userinfo (`sdlc/policy/security-awareness`);
  - `region` — non-empty S3 region name;
  - `bucket` — non-empty target bucket name;
  - `access_key_id` and `secret_access_key` — exact `${NAME}` secret references
    resolved exclusively from the selected home's protected `secrets.env`
    (`project/instrukt/spec/feature/configuration/owned-files`); literal
    credentials are findings and expanded values are never disclosed in reads
    or diagnostics;
  - `age_recipient` — valid public `age` recipient string for client-side
    encryption.
- **Optional:**
  - `prefix` — optional key prefix (no path-traversal segments) under which
    each computer stores its machine-ID namespace; omitted stores
    `<machine-id>/...` at the bucket root;
  - `keep` — positive integer generation retention count (default `14`);
  - `time` — daily local schedule time in `HH:MM` 24-hour form (default
    declared by the global schema).

`backup.age_recipient` accepts either a hybrid post-quantum `age` recipient (`age1pq1...`, preferred for new configurations) or a classic X25519 recipient (`age1...`, retained for compatibility with existing backup configurations), rejecting private keys and unsupported recipient types (`sdlc/policy/security-awareness`, `sdlc/policy/backward-compatibility-hygiene`).

A `backup` declaration in a project layer or company home, a missing required
field, an invalid `endpoint`, `region`, `bucket`, or `prefix`, a literal
credential instead of a `${NAME}` reference, a missing, blank, unreadable, or
insufficiently protected secret value for `access_key_id` or
`secret_access_key` in `~/.instrukt/secrets.env` (naming the key, reference,
and `instrukt secrets set` door without disclosing values), an invalid `age`
recipient, an invalid schedule time, a non-positive retention count, or an
unknown subkey is a validation finding at `backup` naming the offending key
(`sdlc/principle/design-fundamentals`, Fail Fast: prerequisites are checked
where configuration enters). `config patch` refuses a write that introduces such a
finding; `config validate --global`, `config validate`, and
`config validate --company <name>` report it in their respective documents
without changing anything.

An invalid `backup` declaration in a loaded global layer withholds only home
backup admission on that computer: backup commands refuse with the finding and
its configuration door, installation inspection reports the withheld backup
timer without withdrawing an existing owned unit
(`project/instrukt/spec/feature/runner/module-installation`), and every other
capability the global layer admits runs unchanged.

### LLM endpoint configuration

`llm` is a global-only mapping keyed by internal purpose, starting with
`llm.screening` (`project/instrukt/spec/domain/screening`), so future internal
LLM callers can add their own `llm.<purpose>` entries beside it while sharing
provider secrets in `~/.instrukt/secrets.env`. A project layer or company home
never configures `llm`. When absent, `llm.screening` is unconfigured.

When present, a capability-free purpose under `llm` (such as `llm.screening`
and future capability-free callers under
`project/instrukt/spec/feature/screening/capability-free-calls`) declares a
non-empty ordered list of endpoint mappings tried in declared failover order
(a single endpoint is a one-entry list). Each endpoint mapping declares:

- **Required:**
  - `url` — base address of an OpenAI-compatible chat-completions service: an
    `https` URL, or a loopback `http` URL (`localhost`, `127.0.0.0/8`, `::1`),
    with no embedded credentials, query or fragment — rejecting malformed
    addresses, embedded credentials and non-loopback plaintext `http` endpoints
    whether or not `api_key` is set (`sdlc/policy/security-awareness`, reusing
    `admitted_address` as in `project/instrukt/spec/feature/runner/mcp-access`);
  - `model` — non-empty model identifier served by the endpoint. Bring a plain
    model with no built-in search or browsing; instrukt performs no runtime
    check on which model is configured, and a model that searches on its own is
    outside the capability-free guarantee.
- **Optional:**
  - `api_key` — exact `${NAME}` secret reference resolved exclusively from
    `~/.instrukt/secrets.env`
    (`project/instrukt/spec/feature/configuration/owned-files`), shareable
    across entries and `llm.*` purposes; omitted for local endpoints needing no
    key; literal credentials on any entry are findings and expanded values are
    never disclosed in reads or diagnostics;
  - `timeout` — positive whole seconds within the `llm.screening.timeout`
    bounds and default declared by the global configuration schema
    (`instrukt config schema --global llm.screening`), bounding one HTTP
    request try against that endpoint.

An `llm` declaration in a project layer or company home, an unknown purpose key
under `llm`, a non-list value (such as a bare endpoint mapping), an empty
endpoint list (`[]`), a non-mapping list element, an unknown subkey, a missing
`url` or `model`, an invalid `url`, a literal `api_key` instead of a `${NAME}`
reference, or an out-of-range `timeout` on any entry is a validation finding at
`llm` naming the offending key or entry (never disclosing embedded credentials
or secret values; literal `api_key` values and embedded URL credentials,
queries or fragments are redacted across every entry before display or
diagnostics). `config patch` refuses a write introducing such a finding;
`config validate --global`, `config validate` and `config validate --company
<name>` report it without changing anything.

An invalid `llm.screening` declaration in a loaded global layer (including a
non-list value, an empty list, or any entry with an invalid field or an
unresolved or blank optional `api_key` secret in `~/.instrukt/secrets.env`)
withholds screening admission as a whole and — where `modules.todos` is
effectively on — produces the `modules.todos` cross-setting finding withholding
`todos` admission as well: capability-free calls, `instrukt is-safe`, and
`modules.todos` refuse naming the cause and configuration/secrets door without
disclosing secret or embedded credential material, while every other capability
the global layer admits runs unchanged.

`llm.transcription` (`project/instrukt/spec/feature/company/message-attachments`)
declares a single endpoint mapping with the same endpoint fields and validation
rules as an entry of `llm.screening`, with `url` the base address of an
OpenAI-compatible audio transcription service, `model` a speech-to-text model
that service serves, and `timeout` within the bounds and default the global
configuration schema declares for it
(`instrukt config schema --global llm.transcription`). On macOS, while a
company home on the computer declares a connector, installation owns and writes
`llm.transcription` pointing at the local speech-to-text server
(`project/instrukt/spec/feature/runner/module-installation`, Local
speech-to-text server); elsewhere people declare it when they bring an
endpoint. A non-mapping value, an unknown subkey under `llm.transcription`, a
missing or invalid field, a literal `api_key` or an out-of-range `timeout` is
the same finding at `llm`. When absent, transcription is unconfigured and voice
messages reach agents as ones that could not be transcribed. An invalid
`llm.transcription` in a loaded global layer (including an unresolved or blank
`api_key` secret) withholds transcription alone, with the same effect as
absence; screening, `modules.todos` and company conversations run unchanged.

Inside an isolated company guest
(`project/instrukt/design/architecture/company-hosting`) loopback is the
guest's own, so a speech-to-text service running on the host box is reachable
only at an `https` address.

### Machine release channel configuration

The machine's release channel is allowed in the global layer only; a project
layer or company home never decides or overrides a machine's release channel
(`project/instrukt/policy/deployment-authority`,
`project/instrukt/spec/feature/runner/self-update`).

- Accepted values are `edge` and `stable`. A publication schedule adds no
  channel (`project/instrukt/spec/domain/distribution`).
- When omitted in the global layer, the effective release channel defaults to
  `stable`.
- Any other channel value in the global layer, or any release-channel
  declaration in a project layer or company home, is a validation finding
  (`sdlc/principle/design-fundamentals`, Fail Fast): `config patch` refuses a
  write introducing it, and `config validate` reports it without changing
  anything.
- The admitted effective channel is exposed to runner self-update
  (`project/instrukt/spec/feature/runner/self-update`) and fleet membership
  advertisement
  (`project/instrukt/spec/feature/runner/computer-fleet-compatibility`).

### Guest-mode installation setting

`installation.guest` is an optional global-only boolean defaulting to `false`
(additive on the current global schema with no schema version bump). Standard
host installations omit it (zero flags required) and publish all domains,
including domains declaring `publish: host`. A bootstrapped company VM sets
`installation.guest: true` once in `~/.instrukt/instrukt.yaml` so publication
and release-carried installation (`instrukt sync`, `instrukt install`,
`instrukt install --check`, and `instrukt init` claims preview) persistently
exclude `publish: host` domains
(`project/instrukt/spec/feature/publication/docs-repositories`). The setting
governs documentation publication alone and introduces no CLI or runner role
refusal (`project/instrukt/policy/standing-agent-freedom`).

A non-boolean value for `installation.guest`, or an `installation` declaration
in a project layer or company home, is a validation finding: `config patch`
refuses writes introducing it and `config validate` reports it without changing
anything.

### Irreversible work sign-off

`workflow.irreversible_sign_off` is a boolean permitted in both the global and
project layers (`Rule::Both`, `Shape::Bool`). Its machine-global default is
`false` (off). The project layer omits it by default so a project inherits the
machine default unless it explicitly overrides the setting in `instrukt.yaml`.
When effectively `true`, active non-task todos classified as irreversible must
receive a current human irreversibility sign-off before entering build or
finalization (`project/instrukt/spec/feature/workflow/irreversible-work-sign-off`).
Configuration exposes the effective boolean through
`Configuration::workflow_irreversible_sign_off`. Older global and project
documents without this key convert forward losslessly without modifying
unrelated settings, and the generated editor schema declares the key.

### Layer rules

<!-- planned-change:scoped-bearer-webhooks -->
| Key | Layer | Meaning owned by |
| --- | --- | --- |
| `schema_version` | each document | configuration |
| `agents.<name>.git_author` | global only | commit composition |
| `backup` (required `endpoint`, `region`, `bucket`, `access_key_id`, `secret_access_key`, `age_recipient`; optional `prefix`, `keep`, `time`) | global only | runner home backup |
| `modules: {blueprint, todos, events, history}` (booleans; history defaults on; todos defaults on for adopted project repositories and off outside one; blueprint and events default off; core has no switch) | both (project overrides global; either overrides defaults) | each module |
| `ci.dependency_branch_prefixes` (list of nonempty strings; `[]` disables dependency-branch observation) | project only | runner CI observation |
| `events.watch: [{remote, ref}]` | project only | runner |
| `webhooks.<domain>` | project layer or company home; required `secret`, optional `previous_secret` references, `verify` (native default, github, hmac-sha256), generic `header`, exclusive `name_from` or `name` | runner intake |
| `company` | company home only; equals the home folder's name | configuration |
| `members.<member>` (`name`, `email`, `credentials.<tool>` references) | company home only | configuration stores and validates; runner resolves a speaker's tool logins |
| `profiles` (ordered list of profile names the machine's `agents.yaml` declares) | company home only | configuration validates the names; agent selection uses the order for sessions in that home |
| `connectors.<name>` (required non-blank `handle`, optional non-blank `purpose`, optional `kind` defaulting to `<name>`, optional `role` defaulting to `company-agent`, optional `admit` (`members` \| `admins_only` \| `public_visitors`), optional `session_scope` (`conversation` \| `company`), plus the provider fields that `kind` declares; `slack`'s are in `project/instrukt/spec/feature/company/slack-connector`, `teams`'s in `project/instrukt/spec/feature/company/teams-conversations`, `telegram`'s in `project/instrukt/spec/feature/company/telegram-conversations`, `website`'s in `project/instrukt/spec/feature/company/embedded-chat`, and `whatsapp`'s in `project/instrukt/spec/feature/company/whatsapp-conversations`) | company home only | company conversations |
| `mcp_clients.<name>` | Global only. Both machine and company servers can reference a host client by name in `sign_in.client_ref`. | `project/instrukt/spec/feature/runner/mcp-access` |
| `mcp.<name>` | Global or company. A global server can omit authentication, reference a static `login` or declare `sign_in` with a required host `client_ref` and optional `mode`, `scopes` and `accept_return_without_issuer`. Only a company can set `speaker_login`, `credential`, `sign_in.client` or `sign_in.identity`. A company declaration replaces the machine declaration of the same name in that home. | `project/instrukt/spec/feature/runner/mcp-access` |
| `ingress.computer`, `ingress.port`, `ingress.reactions`, `ingress.url` | global only; stable existing machine ID of the ingress, loopback port, stable existing machine ID of the computer that reacts to external facts (default: the ingress), and the public `https` address at which the operator's edge forwards the receiver's paths | runner intake and MCP sign-in |
| `nats` (optional `local.url`, a `nats://` address on the loopback address with a port, and `seed`, a `${NAME}` reference into `~/.instrukt/secrets.env`, both written by installation on first install, the address with `local.owned: true`, which marks the server as installation's own; a `local.url` without that mark names an operator-supplied server installation reuses unchanged; optional `cluster.url`, a `nats://` address with a host and port naming the cluster endpoint, the local endpoint when left out) | global only; written by installation wherever a module needs messaging; a `local.url` or `cluster.url` an operator sets ahead of it is kept | runner installation (`project/instrukt/spec/feature/runner/module-installation`, Local NATS server) |
| `llm.screening` (under top-level `llm` map; non-empty ordered failover list of endpoint mappings, each with required `url` — `https` or loopback `http`, never with embedded credentials, query or fragment — and `model`, optional `${NAME}` `api_key` into `~/.instrukt/secrets.env`, and optional `timeout` bounded and defaulted by the global configuration schema; bring a plain model with no built-in search or browsing) | global only | screening (`project/instrukt/spec/domain/screening`) |
| `llm.transcription` (under top-level `llm` map; single endpoint mapping with the same endpoint fields and rules as an entry of `llm.screening`, naming an OpenAI-compatible audio transcription service and a speech-to-text model; optional `timeout` bounded and defaulted by the global configuration schema) | global only | company conversations (`project/instrukt/spec/feature/company/message-attachments`) |
| `ticks` | global only | the runner |
| `blueprint.engine` | both; the project overrides, but may only name a shipped adapter; the command form is global only | the `blueprint` module |
| `runner.notify` | global only | the runner |
| `runner.sweep` | global only | runner event sources (`project/instrukt/spec/feature/runner/event-activation`) |
| `runner.runtime` (compiled adapter name registered via `RuntimeDeclaration`; unset selects the default compiled adapter) | global only | runtime |
| `runner.purge_finished_after` (shared destructive-retention window) | global only | configuration admission; runner retention policy |
| `runtimes.<name>` (agent-action instruction values) | global only; complete value set below | configuration and the agent consuming the rendered instruction |
| `runner.autostart` (mapping `{enabled, prep: {enabled, feature, change, bug, task}, work: {enabled, feature, change, bug, task}}`, every leaf boolean, no extra keys) | both; the project overrides | runner and work build-entry gate |
| `runner.max_active_todos` (positive whole number) | both; the project overrides | the runner |
| `project` | project only | docs and publication |
| `requires` (modules the flavor needs) | project only | publication |
| `board` (GitHub project `<owner>/<number>`; automatically set up and repaired with views) | project only | the `todos` module |
| `github.apps` (App/bot public identities and protected private-key references), `github.project_app` (fallback App reference) | global only | work GitHub boundary; configuration stores and validates declarations |
| `github.approvers` (GitHub logins) | project only | work |
| `github.repository` (`owner/repo`; default derived from the remote the default branch tracks) | project only | work, runner |
| `github.api_url` (default `https://api.github.com`) | global only | work, workflow, runner |
| `review.automatic` (boolean, default `false`) | project only | runner automatic pull-request review and integration gate |
| `review.owner_approval` (boolean, default `false`; independent of `review.automatic` and `modules.todos`) | project only | work review conversation and workflow integration gate (`project/instrukt/spec/feature/work/review-conversation`) |
| `workflow.domain` (published domain name, default `sdlc`; a domain published from some project's `docs/domain/<x>/`) | project only | workflow |
| `channel` (`edge` \| `stable`, default `stable`; no third `nightly` channel) | global only | runner self-update and fleet membership advertisement (`project/instrukt/spec/feature/runner/self-update`, `project/instrukt/spec/feature/runner/computer-fleet-compatibility`) |
<!-- change:scoped-bearer-webhooks -->
| Key | Layer | Meaning owned by |
| --- | --- | --- |
| `schema_version` | each document | configuration |
| `agents.<name>.git_author` | global only | commit composition |
| `backup` (required `endpoint`, `region`, `bucket`, `access_key_id`, `secret_access_key`, `age_recipient`; optional `prefix`, `keep`, `time`) | global only | runner home backup |
| `modules: {blueprint, todos, events, history}` (booleans; history defaults on; todos defaults on for adopted project repositories and off outside one; blueprint and events default off; core has no switch) | both (project overrides global; either overrides defaults) | each module |
| `ci.dependency_branch_prefixes` (list of nonempty strings; `[]` disables dependency-branch observation) | project only | runner CI observation |
| `events.watch: [{remote, ref}]` | project only | runner |
| `webhooks.<domain>` | project layer or company home; required `secret`, optional `previous_secret` references, `verify` (native default, github, hmac-sha256, bearer), generic `header` (`hmac-sha256` only), exclusive `name_from` or `name` (`name` required for `bearer`) | runner intake |
| `company` | company home only; equals the home folder's name | configuration |
| `members.<member>` (`name`, `email`, `credentials.<tool>` references) | company home only | configuration stores and validates; runner resolves a speaker's tool logins |
| `profiles` (ordered list of profile names the machine's `agents.yaml` declares) | company home only | configuration validates the names; agent selection uses the order for sessions in that home |
| `connectors.<name>` (required non-blank `handle`, optional non-blank `purpose`, optional `kind` defaulting to `<name>`, optional `role` defaulting to `company-agent`, optional `admit` (`members` \| `admins_only` \| `public_visitors`), optional `session_scope` (`conversation` \| `company`), plus the provider fields that `kind` declares; `slack`'s are in `project/instrukt/spec/feature/company/slack-connector`, `teams`'s in `project/instrukt/spec/feature/company/teams-conversations`, `telegram`'s in `project/instrukt/spec/feature/company/telegram-conversations`, `website`'s in `project/instrukt/spec/feature/company/embedded-chat`, and `whatsapp`'s in `project/instrukt/spec/feature/company/whatsapp-conversations`) | company home only | company conversations |
| `mcp_clients.<name>` | Global only. Both machine and company servers can reference a host client by name in `sign_in.client_ref`. | `project/instrukt/spec/feature/runner/mcp-access` |
| `mcp.<name>` | Global or company. A global server can omit authentication, reference a static `login` or declare `sign_in` with a required host `client_ref` and optional `mode`, `scopes` and `accept_return_without_issuer`. Only a company can set `speaker_login`, `credential`, `sign_in.client` or `sign_in.identity`. A company declaration replaces the machine declaration of the same name in that home. | `project/instrukt/spec/feature/runner/mcp-access` |
| `ingress.computer`, `ingress.port`, `ingress.reactions`, `ingress.url` | global only; stable existing machine ID of the ingress, loopback port, stable existing machine ID of the computer that reacts to external facts (default: the ingress), and the public `https` address at which the operator's edge forwards the receiver's paths | runner intake and MCP sign-in |
| `nats` (optional `local.url`, a `nats://` address on the loopback address with a port, and `seed`, a `${NAME}` reference into `~/.instrukt/secrets.env`, both written by installation on first install, the address with `local.owned: true`, which marks the server as installation's own; a `local.url` without that mark names an operator-supplied server installation reuses unchanged; optional `cluster.url`, a `nats://` address with a host and port naming the cluster endpoint, the local endpoint when left out) | global only; written by installation wherever a module needs messaging; a `local.url` or `cluster.url` an operator sets ahead of it is kept | runner installation (`project/instrukt/spec/feature/runner/module-installation`, Local NATS server) |
| `llm.screening` (under top-level `llm` map; non-empty ordered failover list of endpoint mappings, each with required `url` — `https` or loopback `http`, never with embedded credentials, query or fragment — and `model`, optional `${NAME}` `api_key` into `~/.instrukt/secrets.env`, and optional `timeout` bounded and defaulted by the global configuration schema; bring a plain model with no built-in search or browsing) | global only | screening (`project/instrukt/spec/domain/screening`) |
| `llm.transcription` (under top-level `llm` map; single endpoint mapping with the same endpoint fields and rules as an entry of `llm.screening`, naming an OpenAI-compatible audio transcription service and a speech-to-text model; optional `timeout` bounded and defaulted by the global configuration schema) | global only | company conversations (`project/instrukt/spec/feature/company/message-attachments`) |
| `ticks` | global only | the runner |
| `blueprint.engine` | both; the project overrides, but may only name a shipped adapter; the command form is global only | the `blueprint` module |
| `runner.notify` | global only | the runner |
| `runner.sweep` | global only | runner event sources (`project/instrukt/spec/feature/runner/event-activation`) |
| `runner.runtime` (compiled adapter name registered via `RuntimeDeclaration`; unset selects the default compiled adapter) | global only | runtime |
| `runner.purge_finished_after` (shared destructive-retention window) | global only | configuration admission; runner retention policy |
| `runtimes.<name>` (agent-action instruction values) | global only; complete value set below | configuration and the agent consuming the rendered instruction |
| `runner.autostart` (mapping `{enabled, prep: {enabled, feature, change, bug, task}, work: {enabled, feature, change, bug, task}}`, every leaf boolean, no extra keys) | both; the project overrides | runner and work build-entry gate |
| `runner.max_active_todos` (positive whole number) | both; the project overrides | the runner |
| `project` | project only | docs and publication |
| `requires` (modules the flavor needs) | project only | publication |
| `board` (GitHub project `<owner>/<number>`; automatically set up and repaired with views) | project only | the `todos` module |
| `github.apps` (App/bot public identities and protected private-key references), `github.project_app` (fallback App reference) | global only | work GitHub boundary; configuration stores and validates declarations |
| `github.approvers` (GitHub logins) | project only | work |
| `github.repository` (`owner/repo`; default derived from the remote the default branch tracks) | project only | work, runner |
| `github.api_url` (default `https://api.github.com`) | global only | work, workflow, runner |
| `review.automatic` (boolean, default `false`) | project only | runner automatic pull-request review and integration gate |
| `review.owner_approval` (boolean, default `false`; independent of `review.automatic` and `modules.todos`) | project only | work review conversation and workflow integration gate (`project/instrukt/spec/feature/work/review-conversation`) |
| `workflow.domain` (published domain name, default `sdlc`; a domain published from some project's `docs/domain/<x>/`) | project only | workflow |
| `channel` (`edge` \| `stable`, default `stable`; no third `nightly` channel) | global only | runner self-update and fleet membership advertisement (`project/instrukt/spec/feature/runner/self-update`, `project/instrukt/spec/feature/runner/computer-fleet-compatibility`) |
<!-- /planned-change:scoped-bearer-webhooks -->

Each `events.watch` entry accepts an optional `purpose` (`upstream`, default, or
`integration`). Entries with `purpose: integration` require a branch ref under
`refs/heads/` and route unmerged branch heads to the standing integrator via
`runner.branch_submitted` (`project/instrukt/spec/feature/runner/event-activation`).


`runner.build_computer` (boolean) is global only and read by the runner. It
decides whether this computer runs todos of the developer's other computers
(`project/instrukt/spec/feature/runner/build-computers`). A project cannot
switch it on. Its default is `false`. `true` is a finding in a company's
environment, in a company guest, and where it cannot be told whose environment
it is.


`runner.disk_headroom_floor` is global only. Set it in positive whole GiB.
Omission selects the global schema's default. The recovery margin is fixed.
Configuration rejects a value if either threshold exceeds the byte range
in `project/instrukt/spec/domain/configuration`. The admitted thresholds
apply to `project/instrukt/spec/feature/runner/host-resource-admission`
independently of backup settings.

`email` (required `host`, `port`, `username`, `${NAME}` `password` resolved
strictly from the company home's `secrets.env`, and `from`; optional `tls:
starttls | implicit` defaulting to `starttls`, and optional `reply_to`) is
**company home only** (`project/instrukt/spec/feature/configuration/company-homes`,
`project/instrukt/spec/feature/company/mail-delivery`). Company settings schema
version `9` adds `email` while reading older supported company documents in
memory without rewriting them. Invalid `email` settings or an unresolved
`email.password` withhold outbound email admission alone while leaving unrelated
company connectors, MCP servers, and procedures admitted.

`github.org` (the login of a GitHub organisation) is global only. It names the
organisation that owns the company home repositories this computer adds, and
what it may hold is stated with company home generation
(`project/instrukt/spec/feature/configuration/company-homes`, Generation).

`company_repository` (boolean, default off) is project only. On, it declares
the repository a company's: its documentation is the company's knowledge, read
and rendered as a company's
(`project/instrukt/spec/feature/configuration/company-homes`, The home;
`project/instrukt/spec/feature/publication/agent-entrypoints`, What makes a
repository a company home).

`company_name` (one line of text that is not blank) is project only and
valid only beside `company_repository: true`. With a `project` of the form
`company-<key>`, it declares the repository's company identity: the company's
key and the name people write the company by
(`project/instrukt/spec/domain/configuration`, The company identity). A
company repository without a company identity has a `NoCompanyIdentity` finding
naming the missing or invalid identity key (`project` or `company_name`),
repaired by an `instrukt config patch` of the project layer:
`instrukt config validate` reports it, a patch that would leave it is refused,
and a layer that arrives with it withholds only that home's event responses
without withholding its other capabilities
(`project/instrukt/spec/feature/runner/work-dispatch`, Admitted configuration),
since prerequisites are checked where they enter
(`sdlc/principle/design-fundamentals`, Fail Fast).

`timezone` (optional IANA timezone identifier, such as `Europe/Lisbon`) and
`procedures` (optional map of slug-keyed company procedure entries carrying
`procedure`, at least one of `schedule` or `subscriptions`, optional
`catch_up: once | skip` when `schedule` is present, optional
`enabled: true | false`, and optional `role`) are company home only
(`company.yaml`); declaring either key in the global or project layer is a
validation finding, and invalid values are rejected by configuration validation
and refused by `instrukt config patch`
(`sdlc/principle/design-fundamentals`, Fail Fast). Omitting `timezone` leaves
the company home on the host computer's local timezone; scheduled procedure
evaluation and company-scoped event activation consume the admitted values from
the committed default branch
(`project/instrukt/spec/feature/configuration/company-homes`, Timezone and
Company procedures; `project/instrukt/spec/feature/runner/task-timing`,
Scheduled procedures;
`project/instrukt/spec/feature/runner/procedure-subscription-routing`).

`jailed_runtime` (company home only, introduced in company schema v10; additive
forward conversion from v7/v8/v9) declares a company's ordered `candidates` list
of API-key provider/model entries (`provider`, `model`, `${NAME}` `api_key`
resolved strictly from that company's protected `secrets.env`, optional
`base_url`), optional `image`, and optional trusted guest `cli_tools`
definitions (`executable`, optional `customer_env`, `reject_customer_flags`,
`allowed_flags`) consumed by stranger-facing jailed procedures
(`project/instrukt/spec/feature/runner/procedure-isolation`). Declaring
`jailed_runtime` outside `company.yaml`, supplying a literal API key, or
listing an unsupported provider or relative executable path is a validation
finding.

`helpdesk` (company home only, introduced in company schema v11 and extended
for visitor assistance in company schema v12; additive forward conversion from
v7–v11) configures per-company public help-desk settings: optional
`assistant_name`, `owner_name`, `daily_message_cap` (positive integer, default
`20` automated jailed turns per canonical verified email per UTC day across
channels), `quiet_window` (default `30m`), `verification_ttl` (default `30m`),
`procedure` (default `company/procedure/public-help-desk`), `handover`
(either `{connector, target}` referencing a declared internal `slack` or
`teams` connector — never `public_visitors`, WhatsApp, or Telegram — or
`{email}` for transactional SMTP delivery), optional `customer_lookup`
(`{server, tool, email_arg}` referencing a declared company MCP server with
company service `login` rather than interactive member sign-in), and tiered
`helpdesk.retention` windows: optional `conversations` (default `90d`,
inactivity window after last conversation activity), optional `tool_steps`
(default `30d`, must not exceed `conversations`), and optional `verified_links`
(default `180d`, independent retention window for verified-channel links).
Each duration uses the whole-unit duration grammar (`[1-9][0-9]*[smhdw]`, finite
spans only). Connectors declaring `admit: public_visitors` may also declare an
optional per-connector `procedure` override and require valid `jailed_runtime`,
valid outbound `email`, valid `helpdesk`, and a delivered published jailed
procedure in company reach; missing or invalid prerequisites withhold only
public visitor assistance fail-closed without rejecting unrelated company
capabilities (`project/instrukt/spec/feature/company/visitor-assistance`,
`project/instrukt/spec/feature/runner/procedure-isolation`).

Runtime choice is global-only: a cloned repository does not decide which runtime
executes on the machine. Procedures run checks as the project documents them;
there is no project-layer `actions` key. CI required checks remain the merge gate.

### Event configuration values and cross-computer agreement

A `nats` declaration is required on runner-enabled hosts (where `runner.runtime`
is configured) and receive-only ingress hosts: events travel over the local
NATS server and the cluster endpoint `nats.cluster.url` names, which identifies
one shared server; absence of the cluster endpoint uses the local server
visibly. An unavailable configured endpoint is not absence. Installation writes
the declaration wherever a runner-enabled host or module needs messaging
(`project/instrukt/spec/feature/runner/module-installation`, Local NATS
server); a command that needs the endpoints before installation has written it
names `instrukt install` as the fix. instrukt uses no Redis: a global layer
that still declares `redis` has an unknown-key finding at `redis`. Approvers
are not configured: a project layer that still declares `approvals` has an
unknown-key finding at `approvals`. Credentials remain references and expanded
values are masked in reads and findings.

The global messaging declaration also admits an explicit TLS-first cluster
endpoint for connecting to a remote cluster server behind TLS termination,
while continuing to accept existing plain cluster declarations and
single-computer declarations with no cluster endpoint. The local server
remains loopback-only and plain, and messaging settings remain global-only.
A malformed, credential-bearing, or unsupported cluster endpoint declaration,
or any messaging declaration in a project layer or company home, is a
validation finding that `config validate` reports and `config patch` refuses
without disclosing secret values (`sdlc/principle/design-fundamentals`, Fail
Fast).

While `runner.runtime` is configured (or the computer is a receive-only ingress)
and the machine layer has no `nats` declaration yet, `config validate` and
`config patch` permit recording desired `runner.runtime` configuration before
`instrukt install` writes `nats`; `install --check` reports the unmet local NATS
dependency, and runner admission withholds only event transport and activation
with an `EventsNeedTransport` finding at `nats` naming `instrukt install`,
leaving todos, history, backup, and company connectors running unaffected.

A company home declaring `connectors:` likewise requires a global `nats`
declaration for local conversation transport
(`project/instrukt/spec/feature/configuration/company-homes`, What a company's
connector needs): unlike `modules.events`, `instrukt config patch --company <name>`
permits declaring a connector before `instrukt install` writes `nats` so
company onboarding never deadlocks, while `instrukt config validate --company <name>`
and `instrukt install --check` report missing `nats` with the `instrukt install`
repair door and runner configuration admission withholds the company's
connectors without affecting unrelated modules or non-runner commands.

`ingress.computer` is the existing stable instrukt machine ID. `ingress.reactions`
names, by the same kind of ID, the one computer that activates procedures for
external facts; left out, the ingress reacts (`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`). All participating
machine global layers agree on both IDs and the cluster NATS server;
URL spellings may differ when they reach the same server. `ingress.port` is a valid TCP port shared only
by the ingress receiver and local edge. The bind host is fixed loopback.
`ingress.url` is an `https` address with a host, an optional port and no
credentials, path, query or fragment; the edge forwards `/hooks/inbound` below it to the
receiver, and a sign-in's return address is built from it
(`project/instrukt/spec/feature/runner/mcp-access`). All participating
computers agree on it as on `ingress.computer`. The local NATS server's
address, the key's seed, runtime and ticks settings stay local.
`instrukt events status` shows each computer's own machine ID and both IDs as
that computer reads them (`project/instrukt/spec/feature/runner/module-installation`);
agreement is established when the computers are configured
(`project/instrukt/spec/feature/configuration/configuration-skill`), and a
computer validates only its own settings. No shared
configuration layer exists, and no key routes facts per project, per home or to
a project's owner computer.

Global `ingress.conversations` pairs each inbound conversation route with
the destination and provider registration in
`project/instrukt/spec/domain/configuration`. Its target selects a home for
that request only. Event reaction placement is independent. A connector
that opens its own connection requires no route.

Global-only `ingress.tunnel` configures a designated computer's native
outbound-only Cloudflare Tunnel service
(`project/instrukt/spec/feature/runner/outbound-tunnel-ingress`):

- `ingress.tunnel.token` (required): exact `${NAME}` reference resolved from
  the machine's owner-only `~/.instrukt/secrets.env` (never a literal value;
  literal values are rejected by validation and redacted in effective display).
- `ingress.tunnel.metrics_port` (optional): non-zero loopback (`127.0.0.1`)
  port for `cloudflared` readiness checks (`GET /ready`).

`ingress.tunnel` requires `ingress.computer`, `ingress.port` (TCP port
`1..=65535`, matching `--receiver-port` on `instrukt ingress provision`,
default `8787`), and a strictly `https://` `ingress.url` without credentials,
path, query, or fragment. A finding under `ingress.tunnel` withholds tunnel
admission alone while leaving unrelated machine capabilities and modules
admitted.

Project identities and checkouts and company homes needed for activation must
exist on the activating computer: the emitting computer for its own events, the
reacting computer for external facts. The ingress needs each declaring home's
source declaration; it needs a home's procedures only when it is also the
reacting computer. A project source's signing values needed on ingress resolve
from the one owner-only machine-local
`~/.instrukt/secrets.env`; a company source's resolve from its home's own
secrets file (`project/instrukt/spec/feature/configuration/company-homes`). Source secret fields
are exact raw `${NAME}` references; the same file also supplies the NATS key's
seed and all other instrukt secrets on every entry path. Project `.env` and process
environment supply no fallback. The protected read/write contract is
`project/instrukt/spec/feature/configuration/owned-files`. A declared previous secret follows the same
rules as current. Configuration reads preserve references and never expand
source signing material. Source edits apply at the next request. The domain key selects
the declaring home's `/hooks/inbound/<kind>/<slug>/<domain>` and the emitted type prefix; it is
never taken from a body field. Sources use native `{name, payload}`, a payload
field through `name_from`, fixed `name`, or GitHub normalization through
`verify: github`, as defined by the inbound framework.

Invalid domains, unknown verification schemes, conflicting name sources, misplaced keys, malformed references, and unreadable ingress
values are findings. Unknown
keys remain findings; no direction or `sources` subkey is accepted. The typed
configuration also generates editor schemas. Schema validation itself starts
no receiver, NATS server or scheduler; infrastructure convergence belongs to
`project/instrukt/spec/feature/runner/module-installation`.

### Enablement and installation demand

What the enabled settings of adopted projects and company homes install on a
computer is owned by
`project/instrukt/spec/feature/runner/module-installation`. `ticks: on` permits
the shared minute wake-up only while that demand needs it.

A revision-checked patch records desired enablement, never successful setup.
The configuration agent follows it with `instrukt install` to converge dependencies
and `instrukt install --check` to verify them. Disable stops workload admission;
explicit convergence removes only owned units with no remaining enabled demand,
retaining data and foreign services. No new
installer toggle, shared configuration layer or runtime detection is added.

### Runtime choice

The developer chooses global `runner.runtime` by compiled adapter name
validated against the `RuntimeDeclaration` catalog installed once by the CLI at
startup (`project/instrukt/spec/domain/runtime`); an unknown name is a
validation finding, and calling runtime resolution with no declarations
installed fails closed with a configuration error. An unset value selects the
default compiled runtime registered by the CLI. No runtime is detected from
installed tools or from a caller inside a runtime's session.

`runtimes` is a map keyed by runtime name. Each entry holds the named nonempty
agent-action instruction values below. `runner.runtime` selects that entry;
`runtime.<name>` resolves its value at read time. Names and inputs are
runtime-neutral. The entry supplies its native instruction or a concrete
fallback supported and permitted by that runtime. The consuming doc, action,
template or skill references only `@config: runtime.<name>`; it embeds neither
native tool calls nor fallback commands. Instrukt executes none of this prose.
No command/agent verb kind or agent-action exit-status router exists.

### Agent-action values

| Value under `runtimes.<runtime>` | What its instruction conveys |
| --- | --- |
| `prepare_workspace` | Prepare or reuse the current conversation's isolated workspace for the supplied project, non-canonical branch, base revision and continuing task. Preserve existing work, report the runtime-recognized repository/checkout, branch and head, and confirm them after a transition or resume. Current-conversation preparation and separately addressed startup are distinct operations. |
| `open_pull_request` | Open or reuse a PR from the prepared workspace for the supplied repository, source branch, exact head, target branch, title and body. Confirm the resulting PR identity and repository/head/base against those inputs. This supplies no review approval, CI verdict or promotion authority. |
| `dispatch` | Delegate this agent's worker using the supplied brief, role, attempt, semantic key, display title and preferences with shared isolation in the parent's recorded workspace. Return native child identity and matching workspace/branch/head evidence; retain native parent linkage. |
| `message_child` | Send a bounded follow-up, findings, review continuation or recovery to this parent's identified child within its outstanding attempt, or the brief of a newly reserved attempt already bound to that child, using the native continuation behavior when idle. |
| `message_peer` | Send the supplied substantive text to an addressed peer/coordinator conversation, preserving the target and source attribution. |
| `read_thread` | Read an identified conversation's relevant messages and attribution; state extent, pagination and unavailable evidence. This is not history search. |
| `inspect_thread` | Inspect an identified thread or own child/task's state/result, distinguishing unavailable observation, input wait, failure and confirmed absence. A scheduled reply check is permitted inspection of a running child. |
| `schedule_check` | Set, update or clear this agent's one scheduled reply check (`general/procedure/ai-to-ai-operations`) through the runtime's scheduler, at the deadline or interval the agent supplies, carrying its own identity so a later run can clear it. |
| `look_around` | Discover current conversations in the supplied project/scope, including native search over current threads' metadata and message text, and settled threads where supported. It releases no archive/history search service. |
| `list_projects` | List the projects the runtime knows on this computer whose repository instrukt has adopted (`project/instrukt/spec/domain/repository`, Adoption), each with its root and the slug its project layer names, which is the identity instrukt's commands accept for it, `instrukt docs index --project <slug>` included. Projects the runtime knows that are not adopted are left out. Listing writes nothing and reads no other computer. |
| `steer` | Deliver current direction at the target's supported safe input boundary while its turn and children continue; state queued/entry degradation when native interjection is absent. |
| `start_thread` | Start a separately addressed conversation with its supplied project, semantic key, display title, initialized brief and placement. Repository todos use a single `<slug>/work` worktree; tasks create no git worktree. A worker uses `dispatch`. |
| `cancel_child` | Stop this parent's identified child under its existing mandate, retaining its work/evidence and distinguishing accepted cancellation from completion. |
| `finish_thread` | Dormantly settle an addressed conversation, or this agent's own conversation where the runtime supports it, so it stays wakeable in place with full context: a resting conversation, or the orchestrator thread of a todo that was delivered or withdrawn. Retain open obligations, forbid external agents and runner automation from settling a standing agent (a standing procedure may self-settle when parked dormant), and apply self-settling at its supported turn boundary. |
| `switch_model` | Set the model and options this agent's own conversation runs on from its next turn to the target the agent supplies. The running turn keeps its model and the conversation keeps its context. No other conversation and no role's configured candidates change. A runtime with no such operation says so, and the conversation keeps the model it has. |
| `discover_environments` | Discover connected computers/environments, their project locations, access and task capabilities; keep runtime addresses distinct from instrukt machine IDs. |
| `connect_environment` | Request the runtime's native connection/authentication flow for a named missing computer; report unresolved access as a prerequisite without inventing an address. |
| `dispatch_remote` | Assign a local brief and report destination to an explicitly addressed connected environment, under its project and permissions; follow native completion evidence and retain partial results. |

Each entry supplies the complete set, including a clear unsupported/prerequisite
instruction where neither a native counterpart nor a supported fallback
exists. An unsupported instruction grants no capability. Unknown names, empty
values and project-layer entries are findings. A missing selected entry or value
fails `@config` lookup visibly. Native-capability availability and unattended
adapter availability remain distinct typed facts; no code infers them from prose.
All agent-action instructions, including fallback routes and runtime-specific
worktree constraints, are configuration data. The shipped entry is a data
resource parsed by configuration, not Rust string constants or tool-selection
branches. Changing one of these values changes what a future read renders;
it never reconfigures an existing initialized standing assignment.

### Shipped T3 entry values

The following table specifies the instruction text carried by the `t3` entry.
Only the configuration entry carries the runtime-specific execution wording;
agent-facing consumers retrieve the value through its alias.

| Value | T3 entry instruction |
| --- | --- |
| `prepare_workspace` | One ad hoc request spanning repositories already configured together can use separate worktrees in this conversation's task folder. Each repository retains its own instructions, checks, review and submission. The project folder selection stays unchanged. Work outside that workspace follows `dispatch`. |
| `dispatch` | Use native delegated-task dispatch with shared isolation from this conversation, preserving its recorded workspace. A repository todo shares one `<slug>/work` worktree; all repository children inherit `todo-owner`'s workspace (`kind: task` creates no git worktree). Use the supplied brief, semantic key, title and role-attempt facts. Include the role/attempt identity in the child brief and require it to await confirmed instrukt binding before workspace changes, record writes or stamps. Retain the native child/task id and matching workspace/branch/head evidence for instrukt binding. Follow native completion delivery. Work that belongs to another project on this computer starts as a thread in that project, through `t3_thread_launch` with its `projectId`, and `notifyOnCompletion` when its result is needed; a request to delegate to another project is a request for that thread (Known caveats). |
| `message_child` | Message or continue the identified child natively, as the `message_child` contract above requires: a follow-up within an outstanding attempt stays under that role/attempt, and a newly reserved attempt is bound to the child through instrukt before its brief is sent. The native wording is owned by the shipped T3 runtime declaration, `crates/instrukt-runtime-t3/shipped/t3.yaml`. |
| `message_peer` | Use native thread messaging for the supplied peer/coordinator thread id and text. Preserve its identity and the message's attribution. |
| `read_thread` | Read the identified thread with native thread-read operations, including the relevant message range and attribution. Report pagination or unavailable evidence; read no archive/history service. |
| `inspect_thread` | Read the identified thread or own delegated task through T3's native status/result operation, as the `inspect_thread` contract above requires, following native completion/wake rules and handling a finished child's outcome in the same turn because reading it marks its result delivered in T3. The native wording is owned by the shipped T3 runtime declaration, `crates/instrukt-runtime-t3/shipped/t3.yaml`. |
| `schedule_check` | Set, update or clear the check with native scheduled tasks bound to this thread and running in its own session, as the `schedule_check` contract above requires. The native wording is owned by the shipped T3 runtime declaration, `crates/instrukt-runtime-t3/shipped/t3.yaml`. |
| `look_around` | List current threads and search them natively over titles, metadata and message text, as the `look_around` contract above requires, stating the runtime's child-visibility and search limits. The native wording is owned by the shipped T3 runtime declaration, `crates/instrukt-runtime-t3/shipped/t3.yaml`. |
| `list_projects` | List this computer's registered projects natively and filter to adopted instrukt repositories with their root paths and project slugs, writing nothing and querying no linked environment, as the `list_projects` contract above requires. The native wording is owned by the shipped T3 runtime declaration, `crates/instrukt-runtime-t3/shipped/t3.yaml`. |
| `steer` | Use native thread/child input with its supported steering mode. Preserve the running turn and children. For a target that queues rather than interjects, hand over now for its next supported turn. |
| `start_thread` | Use supplied placement.selection profile/kind/instance/model/effort/options for native startup where supported. The host CLI passes --provider and --model and records its effort/options flag gap. For a repository todo, start `t3 thread start <project> - --worktree origin/main --branch <slug>/work --title <display-title>` (on another computer use `--worktree origin/<slug>/work --branch <slug>/work`). instrukt derives these names; creation refuses an existing local branch. Native shared children inherit `<slug>/work`. After deliberate native startup, enter `instrukt todo work <slug> --placement-evidence <file\|->` containing native session, key, title, recorded worktree, branch, head and source; shell cwd alone is not placement evidence. Wake a settled retained orchestrator in place. The CLI cannot attach an existing worktree to a replacement thread; resolve that placement or use native MCP existing-worktree start. While `modules.todos` is enabled in an adopted project, ad hoc work uses its own one-off worktree and only the integrator writes main. |
| `cancel_child` | Use native delegated-task cancellation for the supplied own-child task id, preserving its branch, workspace and unfinished evidence. Read the returned cancellation state before deciding its remaining work. |
| `finish_thread` | Preserve unfinished obligations. External agents and runner automation never settle a standing agent; a standing procedure may self-settle when parked dormant with no pending work, and other threads, including a resting conversation and a delivered or withdrawn todo's orchestrator thread, use native settling, which applies when the current turn ends. A settled standing thread stays reachable and wakes in place on a message. |
| `switch_model` | Read and set this thread's model selection natively, as the `switch_model` contract above requires: the setting applies when the thread's next turn starts, and a refused call or unavailable target leaves the thread on its current model. The native wording is owned by the shipped T3 runtime declaration, `crates/instrukt-runtime-t3/shipped/t3.yaml`. |
| `discover_environments` | Use the connection's native linked-environment discovery. Match participating computers to observed environment ids and registered project paths, keeping instrukt machine IDs distinct. Report missing mappings and access. |
| `connect_environment` | Use native environment linking with the named computer as its hint and follow the connection's authentication flow. Report any unresolved operator prerequisite. |
| `dispatch_remote` | Use the connection's native task operation explicitly targeting the identified linked environment and registered project. Supply the local configuration brief, skill package location/text and report destination; preserve local permission limits. Follow its completion instructions and compare returned verification across computers, retaining partial success. |

Selection and entry values stay global; a project cannot replace either. A
shipped entry is supplied by its compiled runtime's `RuntimeDeclaration` and
never chooses the runtime on the developer's behalf. Unattended adapter
operations run through `runtime`'s adapter boundary independently of these
agent values; caller-identity recognition remains an environment-only code
operation (`project/instrukt/spec/feature/runtime/adapter`).

Feature enablement is checked strictly against the selected runtime's installed
`RuntimeDeclaration` capabilities (`project/instrukt/spec/feature/runtime/adapter`).
Without a selected runtime, enabling runtime-dependent features is refused with
that reason. A missing capability refuses and names the runtime and capability.
Configuration reads and documentation remain usable without a runtime.

### Agent preferences and availability

Model selection is role-keyed configuration in `~/.instrukt/agents.yaml`,
independent of these layers and of procedure content. A procedure's `role`
selects the ordered candidates defined under
`project/instrukt/spec/feature/configuration/agent-selection`. That same role map
carries `class`, scoped `can` grants with named `bundles`, and `github_app` under
`project/instrukt/spec/feature/configuration/roles-and-capabilities`. The
machine-global App inventory and fallback identity follow
`project/instrukt/spec/feature/work/github-apps`; keys resolve only through the
protected secrets file. Neither model preferences nor project configuration
selects a bot actor.

### Locating the layers

- Installed instrukt uses `~/.instrukt/instrukt.yaml` for the global layer, including
  in ordinary project worktrees. The repository development wrapper uses its
  isolated home under `project/instrukt/spec/feature/configuration/owned-files`.
- The project layer is the `instrukt.yaml` at the root of the repository
  containing the working directory. Outside a repository, or in one without
  that file, there is no project layer.
- A company home's document is the `company.yaml` in
  `~/.instrukt/companies/<name>/`, addressed with `--company <name>`. The
  `instrukt.yaml` at the root of the home's repository is that repository's
  project layer, like every project's.

### Company home documents

A company home's `company.yaml` is a committed document of its own beside the
two layers (`project/instrukt/spec/feature/configuration/company-homes`). It
carries `schema_version`, `company` and the keys the layer rules permit in a
company home; any other key there is a finding naming the key. It combines with
no layer: a read with `--company <name>` answers from that document alone. It
is validated, patched, revision-checked and migrated like a committed
repository document: writing verbs and `pre-commit` convert an older valid
document in the checkout, and every read-only path converts it in memory
without writing to disk
(`project/instrukt/spec/feature/configuration/owned-files`).

### Effective configuration

A read without `--global` answers from the effective configuration: the
global layer with the project layer's keys applied over it, key by key. A read
with `--global` answers from the global layer alone. Writes address one layer
(`project/instrukt/spec/feature/configuration/configuration-editing`).

### Validation

`instrukt config validate` checks the project layer, or the global layer with
`--global`. Findings:

- a key in a layer that does not permit it, naming the key and its layer;
- a value of the wrong type or outside its allowed values;
- a missing `schema_version`;
- `ingress.reactions` set while `ingress.computer` is not;
- a feature switched on whose required capabilities the chosen adapter's
  `RuntimeDeclaration` lacks, or switched on while `runner.runtime` names no
  compiled adapter, naming each missing capability and the selected runtime
  (`project/instrukt/spec/feature/runtime/adapter`). A write that would switch
  such a feature on is refused with the same naming. Events on a computer that
  is the ingress and not the reacting computer need no runtime: receiving and
  publishing need no agent;
- in a project, `modules.todos` on in the effective configuration while the
  project's code is not on GitHub, saying in plain words that todos need the
  project's code on GitHub
  (`project/instrukt/spec/feature/work/github-record`). A write to the
  project layer that would switch todos on there is refused with the same
  reason.
- `runner.purge_finished_after` enabled while the selected runtime's compiled
  declaration lacks guarded purge support, naming the runtime and missing
  capability (`project/instrukt/spec/domain/runtime`). A write enabling that
  setting, or selecting such a runtime while enabled, is refused with the same
  finding; or
- a malformed purge window, naming the setting and expected grammar, or a
  span outside the representable range, naming the setting and range failure.

The compiled-capability finding withholds only thread retention: wherever the
machine layer is admitted, a layer whose only findings are that capability
finding is admitted with purge off, the finding is reported, and everything
else runs unchanged. Other findings at `runner.purge_finished_after`, including
malformed or unrepresentable durations, remain ordinary machine-layer
findings. An unavailable or incompatible installed realization is a runtime
operation result, not a claim that configuration validation proved purge safe.

Every finding names the document and key; the exit status is non-zero when
there is at least one finding. Validation judges the document as written;
references are checked for unresolved keys and cycles without executing commands.

### A machine layer that cannot be loaded

The machine layer cannot be loaded when it cannot be read, is not YAML, is not
a mapping, or its `schema_version` is missing or newer than this instrukt
knows. Then every command fails with exit status 1 and one line naming the
file, the reason and `instrukt config validate --global`; that command fails
with the file's own problem and where it is. A layer that loads is never
judged again by the commands that read it: its validation findings, an
unknown key among them, are `instrukt config validate`'s, and stop no other
command, except where a feature's own admission-withholding rule applies (such
as an invalid `backup` declaration withholding only home backup).

### Schema versions and migration

- Every document carries `schema_version`. The global layer, the project layer
  and a company home's document each version their own shape: each kind has
  its own current schema version and its own forward conversion, and `init`
  writes its kind's current version. A change to one kind's shape raises only
  that kind's version, so documents of the other kinds stay current as written
  (`sdlc/policy/backward-compatibility-hygiene`: a shape read across a
  multi-version fleet moves once its slowest reader has caught up).
- An older document converts with its settings preserved. Which path
  converts it follows `project/instrukt/spec/feature/configuration/owned-files`:
  the machine's global layer only at the upgrade boundary, every other path
  but the diagnostic reads refusing it with the `instrukt install` door;
  committed repository documents (`instrukt.yaml` and a company repository's
  `company.yaml`) in memory on read-only paths, and persisted in the checkout
  by `instrukt config` writing verbs and in `pre-commit`.
- A document already at its kind's current version is left untouched.

The global schema's forward conversion consumes and removes the retired
`runner.archive_finished_after` key. Both absent/off and previously enabled
archive windows convert to purge off. A previously enabled archive window
produces an upgrade diagnostic directing the operator to configure destructive
retention explicitly; a visibility preference does not authorize deletion.
All unrelated settings are preserved. Conversion persists on disk only at the
upgrade boundary (`instrukt install` and live `instrukt backup restore`,
`project/instrukt/spec/feature/configuration/owned-files`) and runs in memory on
diagnostic reads (`instrukt config validate`), surfacing the explicit-enablement
diagnostic on both while ordinary reads and scheduled ticks refuse an older
global document directing to `instrukt install`; it changes neither per-thread
state nor runtime content. Only the global schema advances for this setting
change; project and company documents retain their own versions.

The global and project schemas' forward conversion (version constants owned by
`GLOBAL_SCHEMA_VERSION` and `PROJECT_SCHEMA_VERSION` in
`crates/instrukt-core/src/config/_schema.rs`, with forward conversion steps in
`crates/instrukt-core/src/config/_migrate.rs`) consolidates and cleans
`modules.*` in one step without error, preserving every other setting:

- Global migration strips `modules.events`, `modules.blueprint`, and
  `modules.todos` (whether `true` or `false`), preserving `modules.history` and
  pruning an emptied `modules` mapping.
- Project migration strips `modules.events`, `modules.blueprint`, and
  `modules.history` (whether `true` or `false`) and any `events` or `blueprint`
  entries under `requires`, preserving `modules.todos` and pruning an emptied
  `modules` mapping or `requires` list.
- On current global and project schemas, retired `modules.events` and
  `modules.blueprint` fail validation and atomic configuration writes as unknown
  keys (`requires` entries naming them fail as invalid values), global
  `modules.todos` fails as not permitted in the global layer, and project
  `modules.history` fails as not permitted in the project layer.

The global schema's forward conversion (advancing `GLOBAL_SCHEMA_VERSION` in
`crates/instrukt-core/src/config/_schema.rs`, with the conversion step in
`crates/instrukt-core/src/config/_migrate.rs`; project and company schema
versions are unchanged) wraps any legacy single-endpoint mapping under a
capability-free `llm.<purpose>` (such as `llm.screening`) into a one-entry
ordered list in one lossless step, preserving every field and every unrelated
setting (`sdlc/policy/backward-compatibility-hygiene`). Conversion persists on
disk only at the upgrade boundary (`instrukt install` and live `instrukt backup
restore`, `project/instrukt/spec/feature/configuration/owned-files`) and runs
in memory on diagnostic reads (`instrukt config validate`). On the current
global schema, a bare single-endpoint mapping for a capability-free
`llm.<purpose>` fails validation and atomic configuration writes as an invalid
value.

The global schema's forward conversion (advancing `GLOBAL_SCHEMA_VERSION` in
`crates/instrukt-core/src/config/_schema.rs`, with the conversion step in
`crates/instrukt-core/src/config/_migrate.rs`; project and company schema
versions are unchanged) strips the retired `ingress.tunnel.image` key when
present while preserving `ingress.tunnel.token`, `ingress.tunnel.metrics_port`,
and every unrelated setting (`sdlc/policy/backward-compatibility-hygiene`). On
the current global schema, `ingress.tunnel.image` fails validation and atomic
configuration writes as an unknown key.

### Environment

`INSTRUKT_NOW=<RFC 3339>` overrides the clock, for verification and
diagnosis. While it is set, every command takes it as the current time in
place of the system clock — for retention windows, schedules and due times,
and the times it records. It is read once, where the command constructs its
clock. It is never silent: while it is set, every command prints
`instrukt: clock overridden to <value>` to stderr. A value that is not RFC 3339
refuses the command; it never falls back to the system clock.

`INSTRUKT_NOW=@<path>` takes the time from a file instead. The file holds one
RFC 3339 time and is read again each time the command asks for the time, so a
verification can move the clock while a command runs. A file that is missing
or holds no RFC 3339 time when the command starts
refuses the command. One that becomes unreadable later keeps time running from the
last valid reading, advanced by elapsed monotonic time since that reading.
File-clock readings never move backward during the invocation.
When a valid file reading resumes, the clock uses the later of that value and
the last observed time. The invocation warns once when the file becomes
unreadable. Stderr failure does not interrupt a clock reading. Both fixed and
file overrides affect domain timestamps, retention windows, schedule eligibility
and due times only. All live subprocess, pipe/I/O and lock elapsed-time limits
use monotonic real time regardless of the override.

### External state declarations

External names default to occurrence. A `webhooks.<domain>` source may
set `state: [<name>, …]` and `subject_from: <dotted-payload-field>`. Names omit
the domain prefix and follow the ordinary event-name grammar. State names
require a nonempty subject field declaration. After signature verification,
the field is read from the normalized payload and must be a nonempty string
or number. Its UTF-8 percent-encoded value qualifies the source's ordinary
`inbound_source:<domain>:<kind>:<slug>` subject. Missing or invalid values
produce a client error with no relay. Other names remain occurrences. Ingress
records `inbound_delivery: state` as producer metadata independently of payload
text. Pending-state replacement is owned by procedure-event-delivery.
### Static skill values

The runtime-action vocabulary remains owned here. The shipped generic skill
value set covers that vocabulary; its isolated resolver and missing-key
behavior are `project/instrukt/spec/feature/configuration/interpolation`.
It creates no user configuration key, layer or runtime-selection fallback.

## Use cases

### UC-CL1: A developer overrides a machine default for one project

```gherkin
Given a developer's machine sets a default for a setting that projects may override
And one of their projects sets its own value for that setting
When an agent acting for the developer reads the setting inside that project
Then it receives the project's value
When it reads the setting inside another project that sets nothing
Then it receives the machine's default
```

### UC-CL2: A developer clones a project that tries to decide what runs on their machine

```gherkin
Given a developer clones a project whose configuration chooses the machine runtime
When the developer validates the project's configuration
Then the declaration is reported as not permitted in a project
And reading the runtime choice inside that project still answers the machine's own
```

### UC-CL3: A developer keeps working after upgrading instrukt

```gherkin
Given a developer's machine configuration was written by an older instrukt whose schema this one brings forward
When they upgrade instrukt and validate the configuration
Then validation passes while noting that instrukt install converts the machine's configuration
When they then run instrukt install
Then their configuration is at the current schema with every supported setting kept
And reading configuration and running a scheduled tick work as before
```

### UC-CL4: An older instrukt refuses configuration written by a newer one

```gherkin
Given a developer's configuration was written by a newer instrukt than the one they run
When they read, change or validate that configuration
Then each command refuses and says how to bring instrukt up to date
And the configuration is unchanged
```

### Configuration value shapes

| Key | Type / allowed values | Default |
| --- | --- | --- |
| `ticks` | `on` or `off` | `on` (installation registers one wake-up only with enabled project demand; `off` selects operator scheduling). |
| `backup` | global-only mapping with required `endpoint` (`https` URL, or loopback `http`, without credentials), `region`, `bucket`, `access_key_id` and `secret_access_key` (`${NAME}` references resolving to non-blank values in `~/.instrukt/secrets.env`), `age_recipient` (public `age` recipient); optional `prefix`, `keep` (positive integer), `time` (`HH:MM` 24-hour local time) | absent (unconfigured); when present, `keep` defaults to `14`, `prefix` defaults to empty, and `time` follows the published global schema default (`instrukt config schema --global`). |
| `runner.runtime` | compiled runtime adapter name registered via `RuntimeDeclaration` | absent; the default compiled adapter |
| `runner.notify` | command string or `off` | the selected runtime’s notification capability when unset |
| `runner.sweep` | a duration in the published global schema grammar, at least one minute: how long after its last sweep the runner sweeps its GitHub sources again. An installation no GitHub event can reach declares a shorter one. | `30m` |
| `runner.autostart` | strict mapping (`additionalProperties: false`) with optional boolean `enabled` and optional phase mappings `prep` and `work`, each holding optional booleans `enabled`, `feature`, `change`, `bug` and `task` (`additionalProperties: false`). | global: `enabled: false`, `prep` and `work` `enabled` and all four kinds `true`; project: absent (inherits global; explicit project fields override global). |
| `runner.max_active_todos` | positive whole number: optional limit on how many of a project's todos are worked on at once on this computer (`project/instrukt/spec/feature/runner/work-dispatch`). When omitted from both layers there is no limit and the runtime's pressure reading alone decides whether another todo starts. A project whose work is proven too heavy declares a temporary brake here; a global number still applies to every project without its own. | absent (no limit). |
| `runner.purge_finished_after` | `off` or a positive duration in the published global schema grammar satisfying configuration's retention policy | off until explicit destructive-retention configuration, as the global schema declares (`project/instrukt/spec/domain/configuration`). |
| `agents.<name>.git_author` | git author identity string (name and email) | absent; an agent commit without it is refused |
| `board` | GitHub project reference `<owner>/<number>` | automatically set up and repaired with its views when todos is enabled; absence triggers setup rather than opt-out. |
| `blueprint.engine` | shipped adapter name (either layer) or command string (global layer only; in the project layer a finding, ignored like project-layer `runner.runtime`) | the shipped adapter |
| `workflow.irreversible_sign_off` | boolean (`true` or `false`) | global: `false`; project: absent (inherits global; explicit project value overrides global). |
| `schema_version` | schema version number written by init | current schema version; the first is `1`. |

### UC-CL5: Configure external state in its owning source

```gherkin
Given a developer configures external state names for one project source
When their declaration supplies the subject field and valid names
Then configuration retains that source declaration
But a state declaration without its subject field is refused with a finding
```

### UC-CL6: Obtain agent actions from the chosen runtime's configuration

```gherkin
Given a developer chose T3 and customized its agent-action values globally
When an agent retrieves a procedure using those instructions
Then its dispatch, child follow-up, peer message, conversation read, status inspection, listing and steering instructions come from that entry
And instrukt executes none of that prose
But a cloned project cannot replace the machine's agent-action values
```

### UC-CL7: Keep a runner operating when its clock file disappears

### UC-CL8: Obtain the thread finishing instruction from the machine's runtime entry

```gherkin
Given a developer chose T3 as this machine's runtime
When an agent retrieves a procedure that renders the thread finishing action
Then the finishing action resolves from the machine's T3 entry as native settling, for a resting conversation and for a finished todo's orchestrator alike
And a global override replaces the machine's finishing instruction while a project-layer override is refused
And a global override of an action the runtime entry does not define is refused
And reading those directives starts or modifies no runtime session
```

### UC-CL9: A project's declared regenerable output cannot reach outside its checkout

```gherkin
Given a developer's project declares the output it rebuilds from its sources
When the developer validates the project's configuration
Then the declaration is accepted
But when the declaration names a location outside the project's checkout
Then validation reports that entry
And the project is not admitted for reclaiming that output on the computer
```

### UC-CL10: Configure machine home backup globally with protected credentials

```gherkin
Given an operator configures encrypted offsite home backup in the machine's global configuration with a secure credential-free endpoint, secret references whose non-blank values exist in the machine's protected secrets file, and a valid public encryption recipient
When the operator validates or writes the global configuration
Then the backup declaration is accepted and secret values remain undisclosed
But when a project configuration or company home declares home backup, or the global declaration uses an insecure or credential-bearing endpoint, embeds literal credentials, references missing or blank secrets, or supplies an invalid recipient, schedule time, bucket, region, prefix or retention count
Then validation reports the offending setting and configuration writes refuse it
```

### UC-CL11: Configure separate preparation and work autostart controls across configuration layers

```gherkin
Given a developer configures automatic todo pickup with separate preparation and work controls across the global and project layers
When the developer inspects the effective configuration and the published editor schema
Then project settings override global settings while omitted work kinds default to enabled under their phase gate
And the editor schema declares every valid phase and kind option with no extra keys allowed
```

### UC-CL12: Reject retired or unknown automatic pickup settings on current configuration

```gherkin
Given a developer has a current-schema configuration document carrying a retired boolean form or an unknown setting under automatic pickup
When the developer validates or writes that configuration
Then validation reports the offending setting and configuration writes refuse it
```

### UC-CL13: Forward-migrate legacy automatic pickup configuration to explicit phase and kind controls (retired)

### UC-CL14: Configure the machine's release channel globally

```gherkin
Given an operator manages a computer's global machine configuration
When they configure the machine's release channel as edge or stable, or omit it
Then configuration accepts the declaration and resolves omitted values to stable
But when they supply an unsupported channel value (such as nightly) or declare a release channel in a project layer or company home
Then validation reports the offending declaration and configuration writes refuse it
```

### UC-CL15: Require valid global screening configuration whenever todos are enabled

```gherkin
Given an adopted project configuration has modules.todos enabled
When global llm.screening is absent, invalid, or references a missing or blank api_key secret
Then configuration validation reports a finding at modules.todos naming llm.screening
And admitted project configuration withholds todos while leaving unrelated capabilities admitted
And configuration patching refuses enabling project modules.todos without valid llm.screening or breaking global llm.screening while any adopted project has todos on
But patching llm.screening into validity or setting project modules.todos to false is accepted
```

### UC-CL16: Enforce single-layer module ownership and reject retired modules.* keys on current schemas

```gherkin
Given a current-schema global or project configuration declares modules.events or modules.blueprint
When the configuration is validated or written
Then configuration validation reports an unknown key and configuration writes refuse it
And when a current-schema global configuration declares modules.todos or a current-schema project configuration declares modules.history
Then configuration validation reports not permitted in layer and configuration writes refuse it
```

### UC-CL17: Declare an explicit TLS-first remote cluster messaging endpoint globally

```gherkin
Given an operator configures a computer's global messaging settings for a remote cluster server behind TLS termination
When the operator declares an explicit TLS-first cluster endpoint and validates or writes the global configuration
Then configuration accepts the declaration while continuing to accept existing plain cluster declarations and single-computer setups without a cluster endpoint
But when a project layer or company home declares messaging settings, or the global cluster endpoint declaration is malformed, carries embedded credentials, or requests an unsupported transport
Then validation reports the offending setting and configuration writes refuse it
```

### UC-CL18: Configure an ordered failover list of capability-free model endpoints globally

```gherkin
Given an operator manages a computer's global configuration for capability-free model calls
When the operator declares a non-empty ordered list of valid OpenAI-compatible endpoints and validates or writes the global configuration
Then configuration accepts and admits the endpoints in their declared order
But when the declaration is not a list, is an empty list, contains an invalid endpoint entry or unresolved secret reference, or is placed in a project layer or company home
Then validation reports the offending declaration without disclosing credentials, configuration writes refuse it, and admission for that purpose is withheld
```

### UC-CL19: Mark a bootstrapped company guest installation globally

```gherkin
Given an operator or VM bootstrapper configures a computer's global machine configuration
When they omit installation.guest or set it to a boolean value
Then configuration accepts the declaration and resolves omitted values to false
But when they supply a non-boolean value or declare installation.guest in a project layer or company home
Then validation reports the offending declaration and configuration writes refuse it
```

## Known caveats

- An unknown key is a validation finding. There is no `publishes` key: what a
  project publishes follows from its `docs/system/` and `docs/domain/<x>/`
  positions, and a leftover `publishes` is an unknown key, never migrated.
- The project layer carries the `yaml-language-server` modeline naming its
  editor schema; it is a comment and never a setting
  (`project/instrukt/spec/feature/publication/editor-schemas`).
- An older machine global document is refused, directing to `instrukt install`,
  on every path but the upgrade boundary and the diagnostic reads; committed
  repository documents (`instrukt.yaml` and `company.yaml`) are read converted
  in memory. All commands refuse a newer schema version. For a committed
  repository document they print the
  command that installs the current instrukt,
  `curl -fsSL https://github.com/InstruktAI/instrukt/releases/latest/download/install.sh | sh`.
  A machine layer of a newer schema cannot be loaded: every command names
  `instrukt config validate --global`, which prints the same installer command.
- Unresolved and cyclic references are validation findings.
- `requires` naming a switched-off module is a validation finding.
- Runtime capability metadata belongs to the shipped integration; adapter
  behavior requires code. Agent instruction prose remains configuration.
  Arbitrary executable runtime command templates are not supported.
- T3 Code's `delegate_task` starts a child only in the current project on the
  same computer, and T3's own instructions keep "delegate" apart from starting
  a thread. The cross-project rule in the T3 `dispatch` value answers both and
  is temporary: remove it, here and in the shipped value, once a released T3
  Code lets `delegate_task` target another local project
  (pingdotgg/t3code#30329).

- `switch_model` changes a conversation's model in the runtime only. instrukt
  records no such change: the selection it recorded for the conversation or its
  attempt stays as it was. A session instrukt runs for a role takes the role's
  choice again at the next change of that role's choices
  (`project/instrukt/spec/feature/runner/session-continuity`).


## See Also

- [project/instrukt/spec/domain/configuration](../../domain/configuration.md)
- [project/instrukt/spec/feature/configuration/configuration-editing](configuration-editing.md)
- [project/instrukt/spec/feature/configuration/interpolation](interpolation.md)
- [project/instrukt/spec/feature/runner/module-installation](../runner/module-installation.md)
