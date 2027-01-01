---
description: The configuration bounded context — `instrukt.yaml` in a global and a project layer, company homes with their own document and secrets, per-key layer rules, schema versions and migration, `instrukt config get|patch|init|validate`, interpolation and runtime selection.
---

# Configuration — Spec

## What it is

The configuration context owns the layered `instrukt.yaml`, role-keyed
`agents.yaml` and protected machine-local secrets. `instrukt.yaml` uses one
schema, read in two layers on git's model of a user file and a repository file. The global layer
(`~/.instrukt/instrukt.yaml`) holds a machine's defaults and the settings only a
machine may decide; the project layer (`instrukt.yaml` at a repository's root)
holds what a project declares and its overrides. A company home
(`~/.instrukt/companies/<name>/`) holds a company's own settings document and
secrets. The context decides which key
may live in which layer, validates documents, migrates older schema versions,
edits documents safely under concurrent change, and answers values with
interpolation — including the caller identity recognised by the explicitly
selected runtime adapter. It owns no behavior the keys configure: each key's
meaning belongs to the context or module that reads it.

## Ubiquitous language

**Layer**
: One `instrukt.yaml` document: the **global layer** of the machine or the
**project layer** of a repository.

**Company home**
: The folder `~/.instrukt/companies/<name>/` whose committed settings document
(`company.yaml`) and machine-local secrets file (`secrets.env`) make a company
exist on the machine. It is the checkout of the company's private repository,
which holds the company's knowledge and committed `company.yaml`, while
`secrets.env`, `projects/`, and `.instrukt/` stay out of that repository. Its
document is read on its own and is no layer.

**Company repository**
: A repository whose project layer declares `company_repository`: the
company's repository, `company-<name>` in the owning organisation, whose
documentation is the company's knowledge. It is a project like any other in
every other respect.

**Company identity**
: The company a company repository belongs to, declared in its committed
project layer: the key its `project` carries after `company-`, and the name
people write the company by, `company_name`.

**Owning organisation**
: The GitHub organisation the global key `github.org` names, which owns every
company repository the computer adds.

**Member**
: A person's entry in a company home: a key, a display name, their email
address and references to their own stored tool logins. An entry gives a
person logins; it does not decide whom the company's agent answers. A login a
person signs in for is kept by the runner, not in the entry.

**Effective configuration**
: The global layer with the project layer applied over it, for a caller
standing in a project; the global layer alone elsewhere.

**Layer rule**
: Which layer a key may live in: global-only, project-only, or both (the
project overriding).

**Schema version**
: The `schema_version` every layer document carries, naming the version of its
own kind's schema — the global layer's, the project layer's or a company
home's — that it was written against.

**Migration**
: Rewriting a document of an older schema version into its kind's current one,
preserving its settings.

**Revision**
: An opaque digest of a layer document's content, used to refuse a patch made
against a document that has changed since it was read.

**Merge patch**
: A partial document applied to a layer: mappings merge key by key, a null
removes a key, any other value replaces.

**Interpolation**
: Expanding a value's references when it is read: `{other.key}`, `${VAR}`, and
the derived `runtime.session_id` and selected `runtime.<operation>`.

**Selected runtime**
: The compiled runtime adapter chosen by global `runner.runtime`, validated
against the runtime declarations (`RuntimeDeclaration`) installed once by the
CLI at startup (`project/instrukt/spec/domain/runtime`). Absent, it is the
default compiled runtime registered by the CLI; an unknown name or absent
runtime registration fails closed as a finding or error. No runtime is detected
from installed tools or the caller's environment.

**Caller identity**
: The selected adapter's recognition of the current native session. It may
be absent outside that runtime and does not change runtime selection.

**Project slug**
: The `project` key of a project layer; the identity of the project's
`docs/project/` documentation (ids `project/<slug>/…`) and of its index entries.

## Ownership boundary

- **Owns** — the `instrukt.yaml` schema (including global-only `backup`
  settings, entry validation, lossless forward schema migration, and
  withheld-only admission when a loaded global `backup` declaration has
  findings, `project/instrukt/spec/feature/configuration/layered-configuration`),
  `agents.yaml` role/class/scoped-grant,
  bundle and model-selection shapes and validation; GitHub App public profile
  and role-reference configuration; machine-local protected secrets and owned-file migration;
  company homes, their settings documents and their own protected secrets
  (`project/instrukt/spec/feature/configuration/company-homes`), enforcing
  symlink confinement across company settings resolution;
  a company home's `connectors:` map and its validation against the connector
  declarations the binary carries, which the CLI installs once when it starts,
  before any configuration is read (a document read without them finds no
  connector kind supported), together with the local connector prerequisites
  (including the global `nats` declaration required at validation and runner
  admission while permitting `instrukt config patch --company` to declare a
  connector before `instrukt install` writes `nats`); layer rules; validation
  of a layer
  document (including cross-setting `modules.todos` validation requiring valid
  global `llm.screening` and resolved optional `api_key` secret);
  global `llm.transcription` admission (withheld alone when invalid, keeping
  `llm.screening`, `modules.todos`, and company conversations unaffected);
  company-only `email` outbound SMTP configuration and company-home
  `secrets.env` password resolution (`EmailAdmission`, withheld alone when
  invalid or unresolved so unrelated connectors, MCP, and procedures remain
  admitted, keeping `email.password` out of connector secret maps and redacting
  any literal value on read);
  schema versions and migration; the effective configuration;
  revisions and safe patching; interpolation (keeping `backup` secret references
  as stored references and redacting non-reference credentials); validation of
  the runtime choice, agent-action instruction entries and derived caller identity.
  Code owns the action catalog and operation mappings (including machine-wide
  backup actions, `workspace-read`/`workspace-write` workspace actions with
  global `any`-only scoping, and company-session refusal on backup, company
  init, and workspace commands,
  `project/instrukt/spec/feature/configuration/roles-and-capabilities`);
  configuration owns the composed grants, with admission consuming owner-supplied
  assignment facts.
- **Does not own** — what any key does: docs and publication read
  `project`; repository decides when publication runs and its commit
  composition reads adapter caller identity and `agents.<name>.git_author` and decides the
  commit author and trailers, including the selected App bot author for bound
  bot roles; the GitHub boundary owns installation-token issuance and actor
  verification; the fields each connector kind's declaration takes are
  declared by its connector (`project/instrukt/spec/domain/company`);
  blueprint, work, workflow, runner and company read the
  keys and module switches governing their capabilities; the flavor's
  procedures run the checks the project documents. Configuration owns its
  documents' conversion and the order they convert in. A machine-owned document
  (the global layer) converts only when the upgrade boundary invokes that
  operation; every other path refuses an older one, directing to
  `instrukt install`, except the diagnostic reads, which read it converted in
  memory (`project/instrukt/spec/feature/configuration/owned-files`). Committed
  repository configuration documents (a project layer `instrukt.yaml` and a
  company home's committed `company.yaml`) convert in memory on read, and in a
  commit or checkout writing command.
<!-- planned-change:exclude-company-procedures-from-unreferenced-notices -->
- **Published contracts** — `instrukt config get [<path>] [--global]`,
  `instrukt config patch --revision <rev> [--global]`,
  `instrukt config init [--global]`, `instrukt config validate [--global]`,
  each also addressing a company home with `--company <name>`, and `get` and
  `patch` addressing the agents file with `--agents`;
  `instrukt company list [--json]` (operator-scoped local company listing
  sharing the `company` CLI namespace) and its typed library read
  (`list_companies` over `company_homes`,
  `project/instrukt/spec/feature/configuration/company-homes`);
  the machine-configuration migration the upgrade boundary (`instrukt
  install`, `instrukt backup restore`) invokes, and the check by which every
  other entry path refuses an older machine-owned document; the
  configuration schema type the editor schema of `instrukt.yaml` is generated
  from (`project/instrukt/spec/feature/publication/editor-schemas`); a
  read-only offline defaults-only project-layer configuration view constructed
  from checkout project-layer bytes (global layer absent, in-memory forward
  schema upcycle only, no machine-local layer, home handle, secrets, or
  admitted runner state; an absent project layer yields shipped defaults alone,
  while an unreadable document, non-mapping, company settings document,
  unknown or newer `schema_version`, or project-layer schema finding is
  refused), consumed by publication's offline runtime entrypoint budget check;
  a read-only offline committed company-capabilities projection constructed
  from committed `company.yaml` bytes and optional expected company key
  (in-memory forward schema conversion only, no machine-local layer,
  `agents.yaml`, `secrets.env`, or home handle; refusing absent, unreadable,
  non-mapping, unknown/unsupported/newer `schema_version`, company-schema
  findings, missing or mismatched `company`, or invalid `profiles` syntax and
  returning only the strictly whitelisted non-secret projected connectors and
  services in deterministic key order, excluding `members`), consumed by
  publication for company root entrypoint and CI company-skill rendering;
  the runtime selection and adapter caller-identity lookup used by commit
  composition.
<!-- change:exclude-company-procedures-from-unreferenced-notices -->
- **Published contracts** — `instrukt config get [<path>] [--global]`,
  `instrukt config patch --revision <rev> [--global]`,
  `instrukt config init [--global]`, `instrukt config validate [--global]`,
  each also addressing a company home with `--company <name>`, and `get` and
  `patch` addressing the agents file with `--agents`;
  `instrukt company list [--json]` (operator-scoped local company listing
  sharing the `company` CLI namespace) and its typed library read
  (`list_companies` over `company_homes`,
  `project/instrukt/spec/feature/configuration/company-homes`);
  the machine-configuration migration the upgrade boundary (`instrukt
  install`, `instrukt backup restore`) invokes, and the check by which every
  other entry path refuses an older machine-owned document; the
  configuration schema type the editor schema of `instrukt.yaml` is generated
  from (`project/instrukt/spec/feature/publication/editor-schemas`); a
  read-only offline defaults-only project-layer configuration view constructed
  from checkout project-layer bytes (global layer absent, in-memory forward
  schema upcycle only, no machine-local layer, home handle, secrets, or
  admitted runner state; an absent project layer yields shipped defaults alone,
  while an unreadable document, non-mapping, company settings document,
  unknown or newer `schema_version`, or project-layer schema finding is
  refused), consumed by publication's offline runtime entrypoint budget check;
  a read-only offline committed company-capabilities projection constructed
  from committed `company.yaml` bytes and optional expected company key
  (in-memory forward schema conversion only, no machine-local layer,
  `agents.yaml`, `secrets.env`, or home handle; refusing absent, unreadable,
  non-mapping, unknown/unsupported/newer `schema_version`, company-schema
  findings, missing or mismatched `company`, or invalid `profiles` syntax and
  returning only the strictly whitelisted non-secret projected connectors and
  services in deterministic key order, excluding `members`), consumed by
  publication for company root entrypoint and CI company-skill rendering;
  a read-only company-repository procedure-references read over a company
  repository's working-tree `company.yaml` through the typed company-layer
  loader (in-memory forward schema conversion, fail-closed symlink refusal,
  company identity and structural validation, returning the declared procedure
  canonical IDs across `procedures`, `connectors`, `helpdesk`, and
  `email_responders`, or an empty set when `company.yaml` is absent or fails
  company-document validation), together with the repository's company key
  derived from `company_repository: true` and `project: company-<key>`,
  consumed by docs validation when computing unreferenced-snippet notices;
  the runtime selection and adapter caller-identity lookup used by commit
  composition.
<!-- /planned-change:exclude-company-procedures-from-unreferenced-notices -->
- **Allowed dependencies** — the company context's connector declarations and
  the runtime context's `RuntimeDeclaration` catalog (`project/instrukt/spec/domain/runtime`),
  each installed once at CLI startup as published data; configuration depends
  on no other context's behavior. It declares the caller-identity lookup
  interface; CLI wiring supplies the selected adapter's environment-only
  recognition without importing `runner` or any concrete runtime adapter crate.
- **Implementation roots** — the configuration module of the `instrukt-core`
  crate; its module layout is set by the architecture design.

**Conversation routes.** For a kind receiving public requests, the global
ingress settings bind one opaque route to one provider registration, target
computer, company and named connector. A registration identifies a single
route. The receiving computer checks the same binding against its local
declaration. Duplicate, incomplete or conflicting bindings withhold the
affected routes. An inbound route requires the public ingress URL. A remote
pair requires the TLS-first cluster endpoint with per-computer authentication.
Each route also pins the two peers' public encryption keys independently
of broker login. Each side resolves only its own private key, from the machine
secrets at ingress and the company secrets at the destination. A route grants
no access to the bot credential (`sdlc/policy/security-awareness`).

Connector declarations express typed identifiers and sets of identifiers
alongside secret references and counts. Schema, editing, validation and
admission consume the same field rules. The provider defines the meaning of
these settings (`project/instrukt/spec/domain/company`).

Global messaging endpoint configuration extends this boundary
(`project/instrukt/spec/feature/configuration/layered-configuration`):

- **Owns** — global-only placement and value validation for `nats`: strictly
  plain loopback `nats://127.0.0.1:<port>` for `nats.local.url`, `${NAME}`
  secret-reference grammar and redaction for `nats.seed`, and explicit
  cluster-endpoint grammar for `nats.cluster.url` admitting plain
  `nats://<host>:<port>` and explicit TLS-first `tls://<host>:<port>` (with no
  embedded credentials, path, query, or fragment), plus the matching JSON Schema
  pattern and typed plain-versus-TLS-first transport classification published
  to runner consumers. Declaring `tls://` on `nats.cluster.url` uses the
  existing key under the current global `schema_version`, requiring no
  migration for plain cluster or single-computer machine layers
  (`sdlc/policy/backward-compatibility-hygiene`). Validation findings name the
  offending key and expected form without echoing credential-bearing or secret
  values (`sdlc/policy/security-awareness`).
- **Does not own** — TLS handshaking, system root certificate loading,
  certificate/hostname verification, NKey authentication, or cluster
  reachability checks (all owned by `runner`,
  `project/instrukt/spec/domain/runner`).

Adding a company extends this boundary
(`project/instrukt/spec/feature/configuration/company-homes`, Generation):

- **Owns** — the generation decision for a company's key: the owning
  organisation `github.org` and its rule that it names a GitHub organisation,
  checked where it is written and again where a company is added; the
  repository name `company-<name>`; whether the home is created with its
  repository, checked out by contract or refused; the identity generation
  takes; the content of the skeleton's project layer, initial committed
  `company.yaml`, and ignore lines (`secrets.env`, `projects/`, `.instrukt/`);
  and the project layer's `company_repository` declaration.
- **Owns** (company identity) — the company identity a company repository's
  project layer declares, its keys' grammar, its finding against the events
  module, and the operation that reads it from a project-layer document,
  which publication takes.
- **Does not own** — creating the repository, composing its first commit,
  checking it out and installing its hook sections (repository,
  `project/instrukt/spec/domain/repository`); the rendered `AGENTS.md`, the
  company's skill and catalog and the sync of the home (publication,
  `project/instrukt/spec/domain/publication`); every call to GitHub (work's
  GitHub boundary, `project/instrukt/spec/domain/work`).
- **Published contracts** — the generation decision, a function of the
  company's key, whether its home folder exists, the owning organisation,
  whether the company's repository is reachable and, for a creation, the
  name and GitHub administrator given and whether that administrator is a
  person's own account, which repository's company home adoption gathers and
  carries out; `instrukt config
  get|patch|validate|schema --company <name>` addressing the home's
  `company.yaml`.
- **Allowed dependencies** — the GitHub account lookup: whether a login
  names an organisation, a personal account or nothing. Configuration
  declares the interface and the CLI wires work's GitHub boundary into it, as
  it wires the caller-identity lookup; configuration still depends on no
  other context's behavior.

## Canonical fields

### Product feedback admission

Configuration supplies runner with three independent machine decisions.
A sender has one destination. Receiver authority belongs to the ingress
computer. Curation authority belongs to a distinct reacting computer.
Each enabled part receives only its own resolved inputs. Invalid admission
withholds the affected part, including after a previously valid generation,
so loss of a credential cannot turn private intake into public intake
(`sdlc/policy/security-awareness`).

The layer contract is
`project/instrukt/spec/feature/configuration/layered-configuration`.
The submission action and curator's grants belong to
`project/instrukt/spec/feature/configuration/roles-and-capabilities`.

### Model endpoint admission

Before admitting any model purpose, configuration checks the global
document under the caller's home opening
(`project/instrukt/spec/feature/configuration/owned-files`). A schema
refusal propagates as a document error before purpose lookup or secret
resolution. When the opening permits conversion, the global migration
wraps an older screening mapping in a one-entry list before admission.

Configuration admits a purpose as one unit. For a capability-free purpose,
the admitted value is a non-empty, ordered sequence of endpoint configurations.
It preserves each occurrence, including repeated addresses and models.
The two forms of `LlmAdmission` distinguish this sequence from the single
transcription endpoint by type. Both use the
endpoint fields and per-purpose defaults of
`project/instrukt/spec/feature/configuration/layered-configuration`.

The same purpose boundary governs schema generation, validation, effective
reads and machine admission. An absent declaration is unconfigured. A present
declaration yields either the entire typed value or findings withholding it.
Each entry finding identifies the purpose, position and offending field where
applicable. The screening prerequisite for `modules.todos` consumes that same
decision. A consumer never receives a valid prefix of a broken declaration
(`sdlc/principle/design-fundamentals`).

One admission resolves every referenced key against the same machine secret
snapshot. Only the admitted entry carries its resolved secret for transport.
Display and interpolation protect every entry, including malformed input,
before exposing any part of the document
(`project/instrukt/spec/feature/configuration/owned-files`,
`sdlc/policy/security-awareness`).

### Destructive-retention configuration

Configuration owns the global-only `runner.purge_finished_after` setting,
its off state, duration validation and one-way conversion. It supplies the
runner with one operator-selected window for all dialogue categories.
The admitted values are defined in
`project/instrukt/spec/feature/configuration/layered-configuration`.
Configuration checks the selected runtime's compiled purge capability.
The runtime checks the installed realization before mutation under
`project/instrukt/spec/domain/runtime`.

The global schema's forward conversion consumes
`runner.archive_finished_after` and removes it from the owned current shape.
Absent or off archive configuration yields purge off. A previously enabled
archive window also yields purge off and an upgrade diagnostic directing the
operator to configure destructive retention explicitly. A visibility setting
does not establish destructive-retention intent. Conversion preserves all
unrelated settings and records no per-thread decision. As a machine-owned
document conversion (`project/instrukt/spec/feature/configuration/owned-files`,
`project/instrukt/spec/feature/runner/module-installation`), persistence runs
exclusively at the backup-first upgrade boundary (`instrukt install` and live
`instrukt backup restore`), surfacing the explicit-enablement diagnostic
alongside the conversion notice when an archive preference was enabled;
diagnostic reads (`Opening::Diagnostic`) convert it in memory without writing
and report both the `instrukt install` door and that diagnostic; every other
command (`Opening::Write`, `Opening::Read`, `Opening::Quiet`) refuses an older
global document naming the file, its version and `instrukt install`. A
current-shape document rejects the retired key; domain code consumes only the
current setting under `sdlc/policy/backward-compatibility-hygiene`.

An unsupported compiled purge capability withholds retention alone under the
feature's admission contract; an unavailable installed capability is reported
by its runtime owner. History's enablement and company search-transport scope
remain separate settings concerns. Maintenance limits and capture/extraction
completion are not configuration values.

### Machine release channel and standing inspector role

Configuration owns the top-level global-only `channel` setting
(`ReleaseChannel`: `stable` | `edge`, defaulting to `stable` when omitted; no
third `nightly` channel) in `~/.instrukt/instrukt.yaml`
(`project/instrukt/spec/feature/configuration/layered-configuration`,
`project/instrukt/policy/deployment-authority`):

- **Schema evolution and lossless migration:** The global schema carries
  `channel` as an optional top-level setting. Forward conversion from earlier
  admitted global schema versions preserves every existing setting and leaves an
  omitted `channel` absent (resolving to default `stable`). As a machine-owned
  document conversion
  (`project/instrukt/spec/feature/configuration/owned-files`,
  `project/instrukt/spec/feature/runner/module-installation`), persistence runs
  exclusively at the backup-first upgrade boundary (`instrukt install` and live
  `instrukt backup restore`), while diagnostic reads convert in memory without
  writing and other commands refuse older global documents under
  `sdlc/policy/backward-compatibility-hygiene`.
- **Layer enforcement and admission:** `channel` is global-only
  (`Rule::GlobalOnly`). An invalid global value (such as `nightly` or any value
  outside `stable` and `edge`), or any `channel` declaration in a project layer
  or company home, is a validation finding at `channel`
  (`sdlc/principle/design-fundamentals`, Fail Fast): `instrukt config patch`
  refuses a write introducing it, `instrukt config validate` reports it without
  changing anything, and machine-layer admission refuses the invalid global
  layer (matching `ticks` and `runner.runtime`).
- **Schema reflection and typed read:** `instrukt config schema --global` and
  generated editor JSON Schema expose `channel` as an enumerated string with its
  closed values and `stable` default. Consumers read the resolved channel
  through `Configuration::release_channel` without re-parsing raw YAML or
  restating the default (`sdlc/policy/domain-ownership`).
- **Shipped `installation-inspector` role:** Configuration's shipped role
  catalog (`crates/instrukt-core/src/config/shipped/agents.yaml`) declares the
  standing `installation-inspector` role for breaking-release maintenance
  activations, with its role class, configuration-maintenance grants, and
  runtime/GitHub defaults defined authoritatively in that catalog and governed
  by `project/instrukt/spec/feature/configuration/roles-and-capabilities`.

### Runner sweep cadence

- **Owns** — `runner.sweep`, the interval after which the runner sweeps its
  GitHub sources again (`project/instrukt/spec/feature/runner/event-activation`):
  global-only placement (`Rule::GlobalOnly`), a duration of at least one
  minute in the published global schema grammar, and its `30m` default. A
  value outside that grammar or below one minute, or any `runner.sweep` in a
  project layer or company home, is a validation finding at `runner.sweep`:
  `instrukt config patch` refuses a write introducing it, `instrukt config
  validate` reports it without changing anything, and machine-layer admission
  refuses the invalid global layer.
- **Schema evolution** — the key changes only the global schema's shape, so
  only the global schema version advances; forward conversion preserves every
  existing setting and leaves an omitted `runner.sweep` absent, resolving to
  the default. Project and company documents keep their versions.
- **Typed read** — `instrukt config schema --global` and the generated editor
  JSON Schema expose it with its default; the runner reads the resolved
  cadence through Configuration's typed read, never re-parsing raw YAML or
  restating the default (`sdlc/policy/domain-ownership`).
- **Does not own** — when a sweep runs, what it reads, and the last-sweep
  moment (`project/instrukt/spec/domain/runner`).

### Disk headroom floor

Configuration admits `runner.disk_headroom_floor` only in the global layer.
The value is a positive integer in GiB. Both the floor and the recovery
mark must fit in unsigned 64-bit bytes. Invalid values and misplaced keys
are findings at the key. The global and editor schemas, editing, validation
and effective reads share this rule and the schema's default
(`project/instrukt/spec/feature/configuration/layered-configuration`).

Only the global document version advances. Forward conversion preserves
existing settings and leaves an omitted key absent
(`project/instrukt/spec/feature/configuration/owned-files`). The admitted
generation supplies typed thresholds to the runner, which owns their use
in admission (`project/instrukt/spec/feature/runner/host-resource-admission`).

### Active todo limit

Configuration admits `runner.max_active_todos` in the global and project
layers; the project's value replaces the global one. The value is a positive
whole number, and anything else is a finding at the key. The key has no
built-in default: when omitted from both layers, the typed read returns absent
(unlimited). Both schemas, editing, validation and the typed read share this
rule. Removing the default changes no schema version; older installations keep
reading an omitted key under their previous default while explicit numbers
validate identically across versions
(`project/instrukt/spec/feature/configuration/layered-configuration`). The
runner owns what counts against it
(`project/instrukt/spec/feature/runner/work-dispatch`).

### MCP declarations and admission

Configuration resolves a reusable client reference against the host
declarations, independently of the layer declaring the server
(`project/instrukt/spec/feature/configuration/layered-configuration`).
The typed declaration distinguishes an open server from one that requires
authentication even before any login or registration exists. A machine
sign-in carries a host reference and has no speaker policy.

For focused MCP access, configuration compares the target with the
recorded assignment home under
`project/instrukt/spec/feature/configuration/roles-and-capabilities`.
Platform ownership requires a positive platform binding. A project
assignment also lacks a company, so absence of a company cannot establish
that ownership. The runner selects the visible declaration and login
under `project/instrukt/spec/feature/runner/mcp-access`.

### Workspace admission and entry

Workspace operations use the existing action catalog, effective grants and
owner-supplied assignment lookup. The CLI adapter passes workspace's resolved
scope as the target; configuration compares project identity with the recorded
assignment and applies the capability contract in
`project/instrukt/spec/feature/configuration/roles-and-capabilities`.
Company-assigned callers are checked before the role-class shortcut. An
explicit scope reads no unrelated checkout layer; implicit project identity
comes from the configuration owner's inspection API.

The workspace command family enters with side-effect-free owned-configuration
and state inspection. Reads retain that mode through completion, including
diagnostics, with no file logger, configuration conversion, lock creation or
database write other than their governed-activity entry in the activity store
(`project/instrukt/spec/feature/work/governed-activity`), which never opens
the state database or takes its writer lock. Refused admission retains it as
well, recording its refusal the same way. Admitted mutations
transition only the home to writing, and an older machine-owned document
refuses them through its owner before they take the workspace lock; they do not converge the
invoking checkout's layer or open a writing work-record session. The CLI
startup adapter owns this ordering; workspace owns no configuration migration
or logging implementation (`project/instrukt/spec/feature/configuration/owned-files`,
`sdlc/policy/domain-ownership`).

Role-keyed model selection lives in `~/.instrukt/agents.yaml`, with `default`,
`roles` and typed provider-instance `profiles`, under
`project/instrukt/spec/feature/configuration/agent-selection`. Procedure content
supplies a role, never a model preference. Global runtime entries carry native agent-operation
instructions, resolved by `@config`; instrukt executes no instruction prose. `get --revision` prints the layer revision; `get --json` renders
JSON.

### Prepared company-home source consumption

The company-home source contract supplies the prepared company-owned overview
as embedded read-only authored data
(`project/instrukt/spec/feature/configuration/company-homes`).
Repository consumes that source for new-home generation and publication selects
it under the ordinary project model for the new home's project-only local
knowledge. It is distinct from the compiler's company-base skill input; shared
base instructions are not seeded into a local baseline. Existing company corpus
conversion is not a generation operation.

### Shipped skill values and committed metadata

Configuration owns a read-only skill-value resolver whose source is authored
generic value data compiled with the release. It uses the runtime agent-action
key vocabulary owned by
`project/instrukt/spec/feature/configuration/layered-configuration` and is
complete over those action keys. Lookup returns shipped text as data or a typed
refusal naming an absent key. It accepts no environment, caller identity,
selected runtime, home or override layer and performs no environment/session
interpolation.

Docs consumes this interface for standalone key validation and substitution.
Publication defines no generic values. Local read-time lookup and committed
entrypoint restrictions remain the separate contracts of
`project/instrukt/spec/feature/configuration/interpolation` and
`project/instrukt/spec/feature/publication/agent-entrypoints`.

Configuration's typed project-document interface decodes committed identity and
catalog initialization metadata from root bytes supplied by publication. That
read validates the supplied document without loading, migrating or writing
machine settings. Publication receives the declared company identity or
project/repository-owner metadata and its findings; remotes, folders and process
state supply no identity.
### Aggregates

#### Company home (aggregate)

- **Root:** The company home folder.
- **Contains:** Its settings document `company.yaml` (`schema_version`,
  `company`, the keys permitted in a company home, its members among them)
  and its secrets file. The committed project layer at the root of the
  home's repository is that repository's layer document, not part of this
  aggregate.
- **Invariants:**
  - `company` equals the folder's name (and in offline repository reads, the
    committed company identity key when present).
  - References in its settings resolve only from its own secrets file.
  - Every declared connector carries a required non-blank channel `handle` and
    an optional non-blank `purpose`.
  - An email address is listed by at most one of its members.
  - It combines with no layer and names no project.
  - It holds one committed settings document, `company.yaml`, with zero raw
    secrets.
  - Each document has its own write lock: the settings document and the
    project layer beside it in the same folder never wait on each other.
  - `company.yaml` is tracked and not ignored in the home's repository;
    `secrets.env`, `projects/` and `.instrukt/` are ignored and untracked.
    Validation reports an untracked or ignored `company.yaml` and any tracked
    or unignored local-only path.

  - Optional `jailed_runtime:` (company schema v10) declares ordered API-key
    provider candidates (`${NAME}` secret references in company secrets),
    optional non-shell guest CLI tool definitions, and container image override
    for jailed procedures (`project/instrukt/spec/feature/runner/procedure-isolation`).
- **Identifier:** the company name, unique among the machine's company homes.
- **Lifecycle:** generated when the company is added: configuration decides,
  from the company's key, the computer's `github.org` and whether the
  company's repository exists, whether the home is created with its
  repository, checked out by contract or refused
  (`project/instrukt/spec/feature/configuration/company-homes`, Generation),
  and repository's company home adoption commits an initial `company.yaml` in
  the skeleton's root commit and checks out the repository
  (`project/instrukt/spec/domain/repository`). `instrukt config init
  --company <name>` writes the settings document and local ignore lines alone.
  Changed by pure `patch` (with callers committing and pushing `main` via
  normal git) and the secrets commands; read converted in memory on every path
  when an older valid schema is found, and converted in a commit or checkout
  writing verb (`project/instrukt/spec/feature/configuration/owned-files`);
  never converted by `instrukt install` and never deleted by instrukt.

#### Layer document (aggregate)

- **Root:** Layer document (global or project).
- **Contains:** `schema_version`; settings; runtime choice (global only; absent, the one compiled runtime).
- **Invariants:**
  - Every key it holds is permitted in its layer; a key of the other layer is
    a finding, and a write that would introduce one is refused.
  - It carries a `schema_version`.
  - A written document is valid as a whole; no write leaves an invalid or
    partly written document behind.
  - A patch applies only against the revision it was made from.
- **Identifier:** its layer — the machine for the global layer, the
  repository root for a project layer.
- **Lifecycle:** created by `instrukt config init` (or `instrukt init`, which
  writes the project layer with the same defaults); a company repository's
  project layer is created with the company skeleton, holding `project:
  company-<name>`, `company_repository: true`, `company_name` with the name
  generation was given, `modules.todos: false` and `review.automatic: true`;
  changed by `patch`; read converted in memory on every path when an older
  schema is found, and converted in a commit
  (`project/instrukt/spec/feature/configuration/owned-files`); never deleted by instrukt.
- **The `company_repository` declaration:** `true` makes the repository a
  company's; `false`, `null` or no key leaves it an ordinary project; any other
  value is a finding naming the key.
- **The company identity:** a company repository's project layer declares
  which company it is. The key is its `project` without the `company-`
  prefix, the inverse of the repository name generation gives
  (`company-<name>`); the name people write the company by is `company_name`,
  one line of text that is not blank. `company_name` is project-only and valid
  only beside `company_repository: true`. A company repository whose
  `project` does not have the form `company-<key>` with a key of a company
  key's grammar, or whose layer holds no valid `company_name`, has no company
  identity. That is a `NoCompanyIdentity` finding naming the missing or invalid
  identity key (`project` or `company_name`) and its repair, an `instrukt
  config patch` of the project layer: `instrukt config validate` reports it, a
  patch that would leave it is refused, and a layer that arrives with it
  withholds only that home's event responses without withholding its other
  capabilities (`project/instrukt/spec/feature/runner/work-dispatch`, Admitted
  configuration). The identity is read from the committed document, so a clone
  and a candidate read what the home reads, and it is the only source of the
  key and the name a company plugin rendering takes
  (`project/instrukt/spec/domain/publication`).

### Prepared company overview source

Configuration supplies the company-owned starter overview defined by
`project/instrukt/spec/feature/configuration/company-homes` as read-only
release data. Its authored Markdown is
`docs/_assets/company-home/company.md`, outside the shared company-base
domain. The asset follows the ordinary snippet format of the project source
it prepares; it contains no shared reading, routing or maintenance manual.
It needs no source-time company identity substitution.
This is source preparation for new homes. Existing company facts remain
owned and authored in their company's repository.

The release carries these authored bytes without placing them into a
company repository. Company-home generation places them as an ordinary
project source and selects them in the project index through repository's
adoption operation. Supplying this source changes no generation decision,
serving home, settings or proposal admission.

### Domain events emitted

None. This context emits no events.

### Domain events consumed

None.

## Event subjects and origins

This context emits no events.

## Use cases

- **layered-configuration** — `project/instrukt/spec/feature/configuration/layered-configuration` — a machine's settings and a project's settings combine, a cloned project cannot decide what runs on the machine, and older documents are converted, a machine's by `instrukt install`.
- **company-homes** — [project/instrukt/spec/feature/configuration/company-homes](../feature/configuration/company-homes.md) — a company is added to a computer as its own home, each company's secrets stay in its own home, and its people's own tool logins are kept with their email addresses.
- **configuration-editing** — `project/instrukt/spec/feature/configuration/configuration-editing` — settings are created, read and changed without losing a concurrent change or writing an invalid document.
- **roles-and-capabilities** — [project/instrukt/spec/feature/configuration/roles-and-capabilities](../feature/configuration/roles-and-capabilities.md) — class, scoped action grants, bundles, assignment-based object resolution, focused enforcement and awareness help.
- **agent-selection** — [project/instrukt/spec/feature/configuration/agent-selection](../feature/configuration/agent-selection.md) — role mappings, provider-instance profiles, ordered candidates, readiness and selection diagnostics.
- **configuration-skill** — [project/instrukt/spec/feature/configuration/configuration-skill](../feature/configuration/configuration-skill.md) — one skill coordinates local configuration and infrastructure verification across participating computers through the selected runtime, or locally without a route.
- **owned-files** — [project/instrukt/spec/feature/configuration/owned-files](../feature/configuration/owned-files.md) — one protected machine-local secret source, owned-shape migration and isolated homes for developing instrukt itself.
- **interpolation** — `project/instrukt/spec/feature/configuration/interpolation` — values resolve across keys, the environment and the caller's own runtime session when read.
- **logging** — `project/instrukt/spec/feature/configuration/logging` — every command's diagnostics are recorded where the InstruktAI logging contract puts them, readable afterwards with `instrukt-ai-logs instrukt`.

## Governing designs and decisions

- `project/instrukt/design/architecture/overview` — the module boundaries and shared publication, retrieval and integration flows.

## Context map position

<!-- planned-change:exclude-company-procedures-from-unreferenced-notices -->
- **Docs** — customer / supplier: configuration supplies read-time
  interpolation through the CLI.
<!-- change:exclude-company-procedures-from-unreferenced-notices -->
- **Docs** — customer / supplier: configuration supplies read-time
  interpolation through the CLI, the repository's project and company
  identity, and the company repository's declared procedure references for
  unreferenced-snippet notices.
<!-- /planned-change:exclude-company-procedures-from-unreferenced-notices -->
- **Publication** — customer / supplier: configuration supplies the project
  slug, runtime choice, the configuration schema type the editor schema of
  `instrukt.yaml` is generated from, the offline defaults-only project-layer
  configuration view for `instrukt docs budget`, the committed company identity
  read from a repository's project layer, and the read-only offline committed
  `company.yaml` capability-projection read (in-memory forward schema
  conversion, company-document schema validation, deterministic non-secret
  projected connectors and services — excluding `members` — with zero
  machine-local, `agents.yaml`, or `secrets.env` reads) consumed by company root
  entrypoint and CI company-skill rendering. Publication is refused by
  configuration, with the `instrukt install` door, while the machine-owned
  global document is older; that check is a callable contract, not a
  configuration key. What a project publishes follows from its `docs/system/`
  and `docs/domain/<x>/` positions, never from a configuration key.
- **Repository** — customer / supplier: configuration supplies the project
  slug, runtime choice and agent author settings.
- **Specs** — customer / supplier: configuration supplies the project slug
  identifying the inventory and bindings.
- **Blueprint** — customer / supplier: configuration supplies project-only
  `modules.todos` (which implicitly governs blueprint) and `blueprint.engine`
  selection.
- **Work, workflow, runner** — customer / supplier: configuration supplies
  board, approval gates, runtime choice and runner settings, and to runner the
  company homes with their settings and resolved secrets.
- **Company** — customer / supplier: configuration supplies company homes with
  their settings, members, resolved secrets and declared connectors. Published
  language: configuration validates `connectors:` against the company
  context's connector declarations.
  Configuration also supplies the computer's admitted global
  `llm.transcription` declaration under top-level `llm` (`url`, `model`,
  optional `${NAME}` `api_key` resolved from `~/.instrukt/secrets.env` and
  shareable across `llm.*`, and optional `timeout` within the bounds and
  default declared by the global configuration schema), enforcing
  per-purpose isolated withholding so findings under `llm.transcription`
  withhold transcription alone without affecting `llm.screening`,
  `modules.todos`, or company conversations, and findings under `llm.screening`
  do not withhold transcription
  (`project/instrukt/spec/feature/configuration/layered-configuration`,
  `project/instrukt/spec/feature/company/message-attachments`).

- **Runner (worktree reclamation)** — customer / supplier: configuration
  supplies a project's admitted declaration of regenerable output and decides
  that it stays inside the project's checkout
  (`project/instrukt/spec/feature/configuration/layered-configuration`).

- **Runner (thread retention)** — customer / supplier: configuration supplies
  the computer's admitted retention window and refuses, where configuration
  enters, a window the selected runtime cannot carry
  (`project/instrukt/spec/feature/configuration/layered-configuration`).

- **Runner (home backup)** — customer / supplier: configuration supplies the
  computer's admitted global `backup` declaration (withholding only home backup
  when the loaded global layer carries `backup` findings) and validates backup
  configuration at entry
  (`project/instrukt/spec/feature/configuration/layered-configuration`).

- **Runner (self-update and fleet channel)** — customer / supplier:
  configuration supplies the computer's resolved global-only `channel`
  (`edge` | `stable`, defaulting to `stable`), global `github.api_url`, and the
  shipped `installation-inspector` standing role entry (`read`, `configure`,
  `report`) (`project/instrukt/spec/feature/configuration/layered-configuration`,
  `project/instrukt/spec/feature/configuration/roles-and-capabilities`).

- **Workspace** — customer / supplier: configuration supplies the invoking
  repository's declared project slug for implicit default project scope
  resolution, and owns `workspace-read`/`workspace-write` focused-role
  capability admission
  (`project/instrukt/spec/feature/configuration/roles-and-capabilities`).

- **Runtime** — published language: configuration consumes each compiled
  runtime's `RuntimeDeclaration` (name, native and workflow capabilities,
  purge support for retention admission, and shipped instruction
  catalog) installed once at CLI startup, plus environment-only caller-identity
  lookup wired by the CLI (`project/instrukt/spec/domain/runtime`).

- **Screening** — customer / supplier. Configuration supplies the global
  `llm.screening` admission to `project/instrukt/spec/domain/screening`.
  Screening owns selection among the admitted entries.
These are context relationships; module switches determine enablement, not
semantic ownership. Configuration is the supplier in each relationship except
the connector declarations and runtime declarations, which it consumes.

## Known caveats

None beyond those in the feature specs; key names, layers and defaults are
`project/instrukt/spec/feature/configuration/layered-configuration`.
