---
description: Company homes — a company exists on a computer as the folder `~/.instrukt/companies/<name>/`, the checkout of the company's repository, with its own settings document, its members, its knowledge and its own protected secrets kept out of the repository, addressed with `--company <name>`; no registry, no project ownership and no roles.
---
# Company Homes — Spec

## What it is

A company is a home on a computer: the place where work for that company runs
and where the company's own settings, knowledge and secrets live. The home is
the checkout of the company's repository, at the same location on a computer
and in a container, so the company's documents are in the folder its agents
work in. One computer holds any
number of companies. The folder is the registration: a company exists where
its home folder holds a valid settings document, and it is listed nowhere
else. A project belongs to no company, and a company home carries no roles and
no authorization.

A company's home is generated. An operator declares once, for the computer,
the GitHub organisation that owns company homes; from then on an agent asked
to add a company creates the company's private repository in that
organisation with the one company skeleton every company receives, makes the
company's GitHub administrator an administrator of it, and checks it out as the
company's home. A company whose repository already exists there is one by
contract: adding it to another computer checks that repository out as its home
and changes nothing on GitHub. Nothing about a company is customised: two
companies' homes differ only where each company's identity enters them. A
company's repository is also a project like any other adopted on the computer,
one whose documentation is the company's knowledge alone, so everything an
adopted project receives works for it from the moment its home exists. For
hard OS, filesystem, and credential isolation between companies, each company
runs in its own isolated Linux guest on a host box under
`project/instrukt/design/architecture/company-hosting`.

## Canonical fields

### The home

| Part | Where | Contract |
| --- | --- | --- |
| Home folder | `~/.instrukt/companies/<name>/` | `<name>` is the company's identity on this computer and follows the grammar of a project slug. |
| Settings document | `company.yaml` at the root of the home's repository, committed | Carries `schema_version`, `company: <name>` equal to the folder name, and the company-home keys of `project/instrukt/spec/feature/configuration/layered-configuration`; holds zero raw secrets (all secret values stay `${NAME}` references resolved from gitignored `secrets.env`). |
| Project layer | `instrukt.yaml` at the root of the home's repository, committed | Part of the company skeleton: the home's repository is an adopted project like any other, named `company-<name>`, declaring itself a company's repository and the company identity with `company_name` (`project/instrukt/spec/domain/configuration`), with todos off and automatic review on, under the project layer's rules (`project/instrukt/spec/feature/configuration/layered-configuration`). |
| Secrets file | `secrets.env` in the home folder | The company's own protected secrets, under the protection, write and disclosure rules of `project/instrukt/spec/feature/configuration/owned-files`. |
| Company knowledge | Ordinary company-owned project position and its index | Source grammar and publication follow `project/instrukt/spec/domain/docs` and `project/instrukt/spec/domain/publication`; only the CI company skill consumes the mandatory authored release base from `project/instrukt/spec/feature/publication/company-plugin`. |
| Ignore file | `.gitignore` in the home folder | Keeps the secrets file, `projects/` and the local state instrukt keeps in the home out of the repository while leaving `company.yaml` tracked. |

- A folder under `companies/` without a valid settings document is not a
  company: nothing is served or run for it, and validation names the folder
  and the finding. A settings document whose `company` differs from its folder
  name is such a finding.
- The settings document is read on its own. It is no layer of a project's
  effective configuration, and no project layer selects a company's settings
  document or home.
- What the settings document declares follows the machine's global layer's
  module switches; the settings document carries no module switches. The
  home's project layer switches the repository's modules as every project
  layer does.
- **The settings document has its own name.** A company's settings are read
  only from `company.yaml`. A `company.yaml` that is a symbolic link is
  refused before it is read, naming the path, as `.gitignore` is refused
  below.
- **Committed default-branch admission.** Runner configuration admission reads
  a company home's `company.yaml` and repository `instrukt.yaml` exclusively from
  the committed canonical default branch of the company's repository,
  never from uncommitted working-tree edits or symbolic links on disk;
  `secrets.env` remains machine-local on disk.
- instrukt never deletes a company home.



### Generation

| Part | Contract |
| --- | --- |
| Owning organisation | `github.org` in the machine's global layer names the GitHub organisation that owns every company home repository on this computer. instrukt names no owner of its own. |
| Repository | `company-<name>` in the owning organisation, private, where `<name>` is the company's key. |
| Home | The repository's checkout at `~/.instrukt/companies/<name>/`. |
| Administrator | The company's GitHub administrator, named when the repository is created, is made an administrator of it. |
| Identity | The company's key, the name people write the company by, and its GitHub administrator. Generation takes nothing else. The key and the name enter the skeleton's project layer as the company identity (`project/instrukt/spec/domain/configuration`). |

- **The repository by contract.** Where `company-<name>` does not exist in
  the owning organisation, it is created with the skeleton and the
  administrator. Where it exists, it is a company home repository by
  contract: its content is not inspected, nothing on GitHub is changed, and it
  is checked out as the home.
- **An existing home is never overwritten.** Where the home folder exists,
  adding the company is refused, naming the folder; nothing in it, and nothing
  on GitHub, is changed.

- **One skeleton.** A NEW repository receives the prepared company-owned
  overview through the ordinary project source/index/schema, committed identity,
  initial committed `company.yaml`, ignores (for `secrets.env`, `projects/`,
  and `.instrukt/`) and rendered root entrypoint. Configuration owns the
  prepared overview; repository generation performs identity substitution and
  placement. Shared base instructions stay release-owned, never seeded as
  company copies. Generation writes no skill or catalog and starts no
  publication workflow; those follow `project/instrukt/spec/domain/publication`
  and `project/instrukt/policy/shared-workflows`. Existing creation
  intent/resumption, administrator and GitHub sequencing remain the generation
  contract.
- **Ready when it ends.** Whether the repository was created or checked out
  by contract, the home holds a valid settings document naming the company
  and instrukt's hook sections, and the computer has published it as the
  project its project layer names. It is then a company on the computer and an
  adopted project like any other: a commit made in it carries its rendered
  `AGENTS.md`, and its changes are integrated as every adopted project's
  are. A computer that meets automatic review's prerequisites admits it for
  the home out of the box; on one that does not, the home is added all the
  same, automatic review is withheld there and reported as every project
  layer's is (`project/instrukt/spec/feature/configuration/layered-configuration`,
  `project/instrukt/spec/feature/runner/pull-request-review`).
- **Ordinary company publication.** Company-owned project knowledge follows
  `project/instrukt/spec/feature/publication/project-publication`. The release
  base remains separate read-only source data; configuration grants no extra
  publication claim or cross-company access.
- **From anywhere.** Adding a company works with the same result from any
  working directory on the computer, a company's home included; neither the
  working directory nor a company binding refuses standing or agent sessions
  (`project/instrukt/policy/standing-agent-freedom`). Focused-role admission
  follows `project/instrukt/spec/feature/configuration/roles-and-capabilities`.
- **The organisation is a prerequisite where it is used.** `github.org` is
  optional: a computer that adds no companies is valid without it. Setting it
  to a value that names no GitHub organisation — a personal account, or an
  empty value — is refused, naming the key and the prerequisite, and the
  settings stay as they were. Adding a company on a computer whose `github.org`
  is not declared, or names no organisation, is refused, naming the key and the
  prerequisite; no repository and no home is created.

### Ordinary company source preparation

The company-owned overview prepared for an ordinary project source follows
`project/instrukt/spec/domain/docs`. Its baseline selection belongs to that
project source; shared reading, routing and knowledge-maintenance
instructions come from the authored base defined in
`project/instrukt/spec/feature/publication/company-plugin`.

Preparing those sources changes no generation decision or serving home.
Generation places the ordinary company source through publication's company-output consumer contract; it uses the same
shared base and seeds no independently maintained copy of its instructions.

### What stays out of the repository

The home holds what belongs to one computer and is never committed: the
secrets file (`secrets.env`), the `projects/` folder with the checkouts of
other repositories, and the local state instrukt keeps in the home
(`.instrukt/`). The settings document (`company.yaml`) is committed in the
company's private repository, carrying `${NAME}` references resolved solely
from gitignored `secrets.env` and zero raw secret values
(`project/instrukt/spec/feature/configuration/owned-files`).

- `instrukt config init --company <name>` writes the home's ignore lines for
  `secrets.env`, `projects/`, and `.instrukt/` only, appending each missing
  line and keeping every other line, also in a home that already exists. It
  never adds an ignore line for `company.yaml`. A `.gitignore` that is a
  symbolic link is refused, naming it, before anything is read or written; it
  is replaced by the file itself in the company's repository, and the command
  run again.
- `instrukt config validate --company <name>` reports as a finding, naming
  the path, a secrets file, a `projects/` folder or local state that the
  home's repository tracks or does not ignore, and reports `company.yaml` as
  a finding when the home's repository ignores it or does not track it.

### Addressing

`instrukt config init|get|patch|validate|schema --company <name>` address a
company home's settings document with the verbs of
`project/instrukt/spec/feature/configuration/configuration-editing`. When
`init`, `get`, `patch`, or `validate` with `--company <name>` runs inside a
linked worktree belonging to that company's repository
(`~/.instrukt/companies/<name>/`), it addresses `<worktree>/company.yaml` (and
`validate` renders and checks `AGENTS.md` against that worktree) while still
validating and interpolating `${NAME}` secret references strictly against
`~/.instrukt/companies/<name>/secrets.env` and leaving
`~/.instrukt/companies/<name>/company.yaml` untouched; outside any linked
worktree of that company, it addresses `~/.instrukt/companies/<name>/company.yaml`.
`init --company <name>` creates the home folder and its settings document and
leaves an existing home as it is. `schema --company <name>` shows every key
this document can declare — connectors with each kind's setup, MCP servers,
members, profiles — with its contract. `instrukt secrets set|generate --company
<name>` write that home's secrets file.

### Listing

`instrukt company list [--json]` lists the companies on this computer: each
folder under `~/.instrukt/companies/` that holds a company (The home), sorted
by its key, with its home. It reads only this computer's companies folder,
contacts no other computer or service and writes nothing (including no log file
or store sidecar). Valid older committed `company.yaml` documents are read
converted in memory with nothing written; a folder whose settings document is
absent, unreadable, symlinked, or fails validation after conversion is not
listed as a company (validation names it). A company settings document at a
newer or unsupported schema version is refused naming the upgrade door
(`project/instrukt/spec/feature/configuration/owned-files`). A computer with no
companies lists none and succeeds.

The listing runs from any working directory on the computer. Focused-role
admission follows
`project/instrukt/spec/feature/configuration/roles-and-capabilities`; standing
and agent sessions are not refused by company binding
(`project/instrukt/policy/standing-agent-freedom`).

### Secrets

A `${NAME}` reference in a company home's settings resolves only from that
home's `secrets.env`. The machine's secrets file, another company's file, the
process environment and any `.env` supply no fallback, so two companies use
the same reference name for different values.

### What a company's connector needs

A connector a company declares is admitted on a computer only with what it needs
there. A missing prerequisite withholds the connector and is reported to the
operator. `instrukt config validate --company <name>` reports local
prerequisites. `instrukt events status` reports the runner's
admission findings, including provider permission checks
(`sdlc/principle/design-fundamentals`, Fail Fast: prerequisites are checked at
entry rather than discovered by the running runner):

- a `nats` declaration in the machine's global configuration layer so the local
  NATS server carries the connector's inbound conversation stream
  (`project/instrukt/spec/feature/configuration/layered-configuration`,
  `project/instrukt/spec/feature/runner/module-installation`). To avoid an
  onboarding deadlock (since `instrukt install` writes `nats` once a company
  home declares a connector), `instrukt config patch --company <name>` permits
  declaring a connector before `nats` is written in the global layer;
  `instrukt config validate --company <name>` reports missing global `nats` as
  a local prerequisite finding naming `instrukt install` as the repair door,
  and runner configuration admission withholds the connector with that finding
  without affecting unrelated modules or non-runner commands;
- a valid `role` (default `company-agent`) that is configured in `agents.yaml`
  or declared by a delivered published procedure on that computer, together with
  a delivered published procedure declaring that role (or declaring
  `company-agent` when the role is configured in `agents.yaml` without a
  dedicated procedure of its own) — publishing it is part of setting the company
  up;
- a value in the home's secrets file for each secret the declaration references,
  not blank;
- for a kind receiving public requests, the corresponding registration
  and route under `project/instrukt/spec/domain/configuration`. A conflicting
  route withholds that intake without disabling unrelated connectors.
- the kind's provider readiness check at admission. Its scope depends on
  what the provider can establish before a message arrives
  (`project/instrukt/spec/feature/company/slack-connector`,
  `project/instrukt/spec/feature/company/teams-conversations`).
- for a connector declaring `admit: public_visitors`, the additional
  public-visitor prerequisites (`project/instrukt/spec/feature/company/visitor-assistance`):
  admitted `jailed_runtime`, admitted outbound `email`, valid `helpdesk`
  configuration (including a resolvable `helpdesk.handover` route pointing at an
  internal Slack/Teams connector or transactional email, never WhatsApp or
  Telegram, and any optional `helpdesk.customer_lookup` MCP server reference),
  and a resolvable target jailed procedure (`connectors.<name>.procedure`,
  `helpdesk.procedure`, or default `company/procedure/public-help-desk`). Missing
  or invalid prerequisites withhold only that public-visitor connector without
  disabling sibling internal connectors.
- for a `website` connector (`project/instrukt/spec/feature/company/embedded-chat`),
  canonical lowercase HTTPS `allowed_origins` (`SiteOrigin` format, no port,
  path, trailing slash, or IP literal) and a non-privileged loopback
  `listen_port` (`1024..=65535`) that does not collide with `ingress.port`,
  `ingress.tunnel.metrics_port`, `nats.local.url`, or another connector's
  `listen_port` on the same host. Its public route prefix derives as
  `/chat/<connector-key>=<listen_port>` without a separate declared path field.

Every declared connector also carries a required non-blank `handle` naming the
channel handle people address for that connector (for example `@office` or
`@tech`), and an optional non-blank `purpose` giving a short plain-language
description of what that agent handles. A missing or blank `handle`, or a
blank `purpose`, is a validation finding and is refused on configuration
writes.

A token the provider refuses after admission is the provider's availability, not
a missing prerequisite: the connector retries it and reports it to the operator.

### Members

```yaml
members:
  alex:
    name: Alex Example
    email: alex@example.com
    credentials:
      erpnext: ${ALEX_ERPNEXT_LOGIN}
```

A company's people reach its agent through its connectors, which know them
from their providers (`project/instrukt/spec/feature/company/conversations`).
`members` in the company home's settings holds what a provider cannot supply:
a person's own stored logins for the company's tools. A person working for two
companies is a member entry in each, and nothing links the two. A tool whose
server the company declares with sign-in needs no member entry: the person
signs in themselves, and that login is kept in the computer's state database,
never in the home (`project/instrukt/spec/feature/runner/mcp-access`).

| Field | Contract |
| --- | --- |
| `members.<member>` | The member's key, unique within the company, following the grammar of a project slug. |
| `name` | The person's display name; the key when omitted. |
| `email` | The person's email address. Required. An address is listed by at most one member of the company. |
| `credentials.<tool>` | A `${NAME}` reference into the home's secrets file: the person's own login for that tool. Never a literal value. |

- Two addresses that differ only in case are the same address. An address
  listed by two members, a missing address, a literal credential and an
  unknown field in a member entry are validation findings naming the member
  and the field.
- A member entry carries no role and grants nothing. It does not decide whom
  the agent answers; it says which logins are a person's own. How a speaker's
  entry is found is `project/instrukt/spec/feature/runner/mcp-access`.

### Agent profiles

```yaml
profiles: [northwind-claude, northwind-codex]
```

`profiles` is an ordered list of profile names the machine's `agents.yaml`
declares. For sessions in this home the list confines selection to those accounts
and supplies their priority. The role supplies the model choices under
`project/instrukt/spec/feature/configuration/agent-selection`. On a shared host,
`profiles` binds a company home to its own BYOS provider account through the
runtime's optional multi-account provider isolation capability
(`project/instrukt/spec/feature/runtime/adapter`); inside a dedicated
per-company Linux guest (`project/instrukt/design/architecture/company-hosting`),
the guest's own `agents.yaml` and provider logins belong exclusively to that
company. A company home declares no
profile, provider instance, or credential of its own. A name the machine's
`agents.yaml` does not declare is a validation finding naming the company and
the profile; an empty list is a finding naming the company. A home without
`profiles` uses the machine-wide mapping.

### Timezone

`timezone` is an optional IANA timezone identifier (such as `Europe/Lisbon`) in
`company.yaml` declaring the company's operating timezone for recurring
scheduled procedures (`project/instrukt/spec/feature/runner/task-timing`). A
blank or unrecognized timezone identifier is a validation finding naming
`timezone` and is refused on configuration writes
(`sdlc/principle/design-fundamentals`, Fail Fast). When omitted, scheduled
procedures in that company home follow the host computer's local timezone.
`instrukt config schema --company <name>` declares `timezone`, and runner
admission reads it exclusively from the committed canonical default branch of
the company repository alongside all other `company.yaml` fields.

### Company procedures

`procedures` is an optional mapping in `company.yaml` keyed by a company-unique
slug (`^[a-z0-9][a-z0-9._-]*$`), configuring scheduled and/or company-scoped
event-subscribed procedures that run for this company home independently of
`modules.todos`:

| Field | Contract |
| --- | --- |
| `procedure` | Required canonical snippet ID of a procedure from any published domain (for example `erpnext/procedure/overdue-invoice-digest`) or from this company's own repository (`project/company-<name>/procedure/...`). References to `system/...` or another project/company repository are refused. |
| `schedule` | Optional non-empty five-field cron expression in the grammar owned by `project/instrukt/spec/feature/runner/task-timing`. At least one of `schedule` or `subscriptions` is required on every entry; both may appear together. |
| `subscriptions` | Optional non-empty list of shared validated event type patterns (exact dotted name, whole-segment prefix `.*`, or `*`, `project/instrukt/spec/feature/runner/procedure-subscription-routing`), scoped strictly to this company's own `company:<name>` origin. At least one of `schedule` or `subscriptions` is required on every entry; both may appear together. |
| `catch_up` | Optional missed-run policy: `once` (default when omitted on a scheduled entry) or `skip`. Permitted only when `schedule` is present. |
| `enabled` | Optional boolean, default `true`. `false` pauses both schedule evaluation and company-scoped event subscription matching while preserving the entry's `procedure`, `schedule`, `subscriptions`, `catch_up`, and `role`. |
| `role` | Optional non-blank role name overriding the referenced procedure's declared role (if any) and the standing default `event-handler` (`project/instrukt/spec/feature/configuration/roles-and-capabilities`). |
<!-- planned:company-mail-arrival-events -->
| `identity` | Optional subscription identity for `subscriptions` entries: `home` (default) or `subject` (one isolated session per event subject). Refused on schedule-only entries. |
<!-- /planned:company-mail-arrival-events -->

Unknown entry keys, malformed slugs or snippet IDs, out-of-reach procedure IDs
(`system/...` or another project/company), entries declaring neither `schedule`
nor `subscriptions`, invalid five-field cron expressions, empty or malformed
`subscriptions` patterns, `catch_up` without `schedule`, invalid `catch_up`
values, non-boolean `enabled`, or blank `role` values are validation findings and
are refused on configuration writes (`sdlc/principle/design-fundamentals`, Fail
Fast). Local company validation (`instrukt config validate --company <name>`)
also checks that each declared `procedure` names a delivered published
`procedure` snippet on this computer (reporting a finding naming the missing
procedure when absent, matching connector role-procedure checks). Customizing an
upstream domain routine is done by pointing `procedures.<key>.procedure` to a
company-owned `project/company-<name>/procedure/...` snippet (optionally
extending the upstream procedure through `## Required reads`) without changing
the entry key, schedule, subscriptions, or pause state. Runner admission reads
`procedures` exclusively from the committed canonical default branch of the
company repository.

### Outbound email

`email` is an optional section in `company.yaml` declaring the company's single
outbound SMTP delivery configuration
(`project/instrukt/spec/feature/company/mail-delivery`):

| Field | Contract |
| --- | --- |
| `email.host` | Required non-blank SMTP relay hostname (for example `smtp-relay.brevo.com`). |
| `email.port` | Required valid TCP port number (`1..=65535`, typically `587` for STARTTLS or `465` for implicit TLS). |
| `email.tls` | Optional transport security mode: `starttls` (default) or `implicit`. |
| `email.username` | Required non-blank SMTP login username. |
| `email.password` | Required `${NAME}` secret reference resolved strictly from this company home's `secrets.env` (never a literal value and never resolved from global or another company's secrets). |
| `email.from` | Required valid sender email address (with optional display name) used as the outbound `From` identity. |
| `email.reply_to` | Optional valid reply-to email address. |

- `email` is permitted only in a company home's `company.yaml`; declaring it in
  the global or project configuration layer is a validation finding and is
  refused on configuration writes.
- A missing required field, invalid port or TLS mode, malformed address,
  literal password instead of a `${NAME}` reference, unresolved or blank secret
  in the home's `secrets.env`, or unknown field under `email` is a validation
  finding naming the company and the offending field, and withholds outbound
  email admission alone without affecting unrelated connectors, MCP servers, or
  company procedures.
- `instrukt config schema --company <name> email` prints the `email` schema
  contract, and runner admission reads `email` from the company home's
  committed configuration alongside its local `secrets.env`.

### Jailed customer-facing MCP servers

A company home keeps internal staff MCP servers (`mcp.<service>`, default
`allow_in_jail: false`) separate from any MCP server exposed to stranger-facing
jailed procedures (`mcp.<service>-helpdesk`, declaring explicit
`allow_in_jail: true` with a dedicated read-only service `login` in
`secrets.env`, or an open read-only server). The `mcp` field contract and
validation rules live in `project/instrukt/spec/feature/runner/mcp-access`;
jailed command-proxy enforcement and `_verified_customer_*` identity binding
live in `project/instrukt/spec/feature/runner/procedure-isolation`.

### Inbound email responders

`email_responders` is an optional map in `company.yaml` declaring shared-mailbox
inbound email responders decoupled through declared company MCP servers
(`project/instrukt/spec/feature/company/inbound-mail-answering`):

- Each entry is keyed by a company-unique slug and declares a shared `mailbox`
  address (unique across responders; personal `members.<key>.email` addresses
  are refused), a declared company `mcp.<server>` key with a company service
  `login` (standing alone without requiring `credential`, `speaker_login:
  sign-in`, or `allow_in_jail: true`; interactive `sign-in` and member
  `credential` entries without a company `login` are refused),
  an unconditional hard delivery `mode` (`draft` default, or `send` requiring
  `tools.send`), an independent `review` boolean (defaulting to `true` in
  `send` mode and `false` in `draft` mode), optional `enabled` (default `true`),
  optional `procedure` and `reviewer_procedure` overrides within company reach
  (defaulting to `company/procedure/email-answering` and
  `company/procedure/email-reviewing`), optional `alerts` (internal `slack`/
  `teams` connector + `target`, or transactional `email`; falling back to
  `helpdesk.handover` or company `email`, and withholding the responder when no
  staff alert route exists), and bounded `tools` (`list`, `draft`, optional
  `send`) field mappings.
- Each company using `email_responders` publishes its `public` email answering
  doctrine and example replies section at `docs/project/design/email-answering.md`
  (and/or `docs/project/design/email-answering/*.md`, `visibility: public`,
  snippet ID `project/company-<slug>/design/email-answering[/...]`), which is
  loaded in full on every authoring and review turn. Missing or unreadable
  baseline fails observably rather than producing a baseline-less draft.
- `email_responders` is permitted only in `company.yaml`. Validation findings
  withhold only `email_responders` admission without affecting unrelated
  connectors, MCP servers, or company procedures.

<!-- planned:company-mail-arrival-events -->
### Shared mail arrival inboxes

`inboxes` is an optional map in `company.yaml` declaring push-triggered shared
company inboxes (`project/instrukt/spec/feature/company/mail-arrival-events`):

- Each entry is keyed by a project-slug key and declares `provider`
  (`google_workspace`), a dedicated shared `address` (unique across `inboxes`,
  refusing any `members.<key>.email`), `enabled` (default `false`; enabling an
  inbox requires at least one enabled `procedures.<key>` entry matching
  `company.mail.received`), `webhook` naming a `verify: google-pubsub` entry
  under `webhooks`, `topic`, `client.id`/`client.secret` `${NAME}` secret
  references, and optional `label_ids` (default `["INBOX"]`).
- `inboxes` is permitted only in `company.yaml`. Validation findings withhold
  only `inboxes` admission without affecting unrelated company settings.
<!-- /planned:company-mail-arrival-events -->

## Use cases

### UC-CH1: Add a company to a computer

```gherkin
Given a developer runs work for companies on one computer
When they create a home for another company
Then that company's settings can be read, changed and validated by its name
And the companies already on the computer are unchanged
But a folder whose settings name a different company is reported and is not a company
```

### UC-CH2: Keep each company's secrets in its own home

```gherkin
Given a developer has two companies on one computer whose settings use the same secret name
When each company's settings are resolved
Then each resolves the value recorded in its own home
And neither the machine's secrets nor the other company's supply it
And no output discloses a value
```

### UC-CH3: Give a company's people their own tool logins

```gherkin
Given a developer lists a company's members with their email addresses and their own tool logins
When the company's settings are validated and read
Then each email address belongs to exactly one member
And each member's logins appear as references, never as values
But an address listed by two members is refused naming both
```

### UC-CH4: Keep a company's secrets out of its repository

```gherkin
Given an operator's company home is the checkout of the company's repository
When the operator sets the home up
Then its secrets, its other checkouts and instrukt's local state are ignored by the repository while the company settings document is not ignored
When a commit tracks the secrets file anyway, or leaves the company settings document untracked or ignored
Then validating the company reports each offending file
```

### UC-CH5: Add a company whose home is generated the same as every other

```gherkin
Given an operator has declared the GitHub organisation that owns company homes on their computer
When their agent adds a new company, given its key, its name and its GitHub administrator
Then the organisation holds the company's private repository, named after its key, holding the company skeleton
And the company's GitHub administrator is an administrator of that repository
And the computer holds the company's home as the checkout of that repository, ready as a project like any other with no step taken by hand
And the company's home holds the same skeleton as every other company added this way
But when no organisation is declared, or the declared owner is a personal account
Then no repository and no home is created, and the operator is told the organisation is a prerequisite
But when the company already has a home on the computer
Then nothing of it is changed, and the operator is told the home exists
```
### UC-CH6: Give another computer an existing company's home

```gherkin
Given a company's repository exists in the organisation that owns company homes
And the operator's computer holds no home for that company
When their agent adds the company by its key
Then the computer holds the company's home as the checkout of that repository, ready as a project like any other with no step taken by hand
And nothing of the repository on GitHub is changed
```
### UC-CH7: Declare a company connector's channel handle and purpose

```gherkin
Given an operator configures a messaging connector in a company's settings document
When they supply a non-blank channel handle and an optional plain-language purpose
Then validation and configuration writes accept the connector declaration
But when the channel handle is missing or blank, or the purpose is blank
Then validation reports the offending field and configuration writes refuse it
```

### UC-CH8: See which companies are on a computer

```gherkin
Given an operator runs work for several companies on one computer
When they ask which companies are on the computer
Then they see each company by its key with its home
And nothing on the computer or elsewhere has changed
But a folder that holds no valid company settings is not listed as a company
```

### UC-CH9: Admit a company's committed configuration while leaving local secrets on disk

```gherkin
Given an operator has a company home whose repository commits its settings and project configuration on the default branch alongside local secrets on disk
When an uncommitted or invalid edit sits in the company repository's working tree
Then runner admission ignores the working-tree edit and admits only the committed default-branch configuration with the local secrets on disk
When a new valid company setting is committed to the default branch
Then the runner admits the committed setting on its next evaluation
But when a symbolic link is committed in place of the company's settings document
Then runner admission refuses that document without following the link
```

### UC-CH10: Configure a company's timezone in its settings document

```gherkin
Given an operator configures a company home's settings document
When they declare a valid IANA timezone identifier or omit timezone
Then validation and configuration writes accept the document
But when they supply a blank or unrecognized timezone identifier, or declare timezone in a global or project configuration layer
Then validation reports the offending timezone declaration and configuration writes refuse it
```

### UC-CH11: Configure, pause, and override scheduled company procedures in company settings

```gherkin
Given an operator configures a company home's settings document
When they declare a scheduled procedure entry referencing a delivered domain procedure or the company's own procedure with a valid five-field cron schedule, optional catch_up, optional enabled flag, and optional role
Then validation and configuration writes accept the declaration and patching enabled or procedure updates only the changed field
But when an entry references a system procedure, another project's procedure, a missing published procedure, an invalid cron expression, an invalid catch_up, a non-boolean enabled flag, an unknown key, or is declared in a global or project layer
Then validation reports the offending field and configuration writes refuse it
```

### UC-CH12: Configure, pause, and override company-scoped event-subscribed procedures in company settings

```gherkin
Given an operator configures a company home's settings document
When they declare a procedure entry referencing a delivered domain procedure or the company's own procedure with valid event type subscription patterns alone or alongside a valid cron schedule
Then validation and configuration writes accept the declaration and patching enabled, subscriptions, or procedure updates only the changed field
But when an entry declares neither schedule nor subscriptions, declares catch_up without schedule, or supplies an empty or malformed subscription pattern list
Then validation reports the offending field and configuration writes refuse it
```

### UC-CH13: Configure a company's outbound SMTP email in its settings document

```gherkin
Given an operator configures a company home's settings document
When they declare valid outbound email SMTP host, port, username, sender address, optional reply-to and TLS mode, and a secret reference resolved from that company home's secrets file
Then validation and configuration writes accept and admit the company's outbound email configuration
And changing only the company's email settings and secret swaps the SMTP relay and sender identity without affecting other companies
But when email is declared in a global or project layer, supplies a literal password or unresolved secret reference, omits a required field, or supplies an invalid address, port, TLS mode, or unknown key
Then validation reports the offending field without disclosing secrets, configuration writes refuse it, and only outbound email admission is withheld
```

## Known caveats

- A company agent starts with the committed entrypoint and its assignment.
  Ordinary company-owned project publication and reads follow their
  publication/docs owners without company-base; the settings document is
  committed in the company's repository while secrets and local state remain
  local.
- instrukt reads a company home as it stands. A company's repository is
  created, and its home checked out, when the company is added (Generation);
  from then on the home is kept current as every adopted project's checkout
  is.
- A home folder that exists is never adopted: a home made by hand, or one that
  is not a checkout, stays as it is.
- Multiple company homes on one shared OS user have folder separation only,
  with per-company BYOS account selection via `profiles`. Hard OS and
  filesystem confinement between companies belongs to per-company isolated
  Linux guests (`project/instrukt/design/architecture/company-hosting`), not
  the folders.
- There are no person homes.

## See Also

- [project/instrukt/spec/domain/configuration](../../domain/configuration.md)
- [project/instrukt/design/architecture/company-hosting](../../../design/architecture/company-hosting.md)
- [project/instrukt/spec/feature/configuration/layered-configuration](layered-configuration.md)
- [project/instrukt/spec/feature/configuration/owned-files](owned-files.md)
- [project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework](../runner/inbound-webhook-endpoint-framework.md)
- [project/instrukt/spec/feature/runner/procedure-standing-agent](../runner/procedure-standing-agent.md)
