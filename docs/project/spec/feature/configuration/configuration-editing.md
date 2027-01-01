---
description: Creating, reading and changing instrukt's configuration documents through `instrukt config init|get|patch` — revision checks, whole-document validation and atomic writes — reading and patching the computer's agents file with `--agents`, which keeps it to its overrides of the shipped defaults, and `instrukt config schema`, which shows what the addressed document can declare, a company home's connectors and their setup included.
---

# Configuration Editing — Spec

## What it is

Configuration is changed through the CLI, never by hand-editing a file that
another writer may be changing. A patch is made against the revision the
caller read; a patch against a changed document is refused instead of
overwriting it. The whole resulting document is validated before anything is
written, and the write is atomic. Every verb addresses the project layer by
default, the global layer with `--global` and a company home's document with
`--company <name>`; `get` and `patch` address the computer's agents file with
`--agents` (Agents file, below). When `init`, `get`, `patch`, or `validate`
with `--company <name>` runs inside a linked worktree belonging to that
company's repository (`~/.instrukt/companies/<name>/`), it addresses
`<worktree>/company.yaml` (and `validate` checks entrypoint rendering against
that worktree) while still resolving and validating secret references strictly
against `~/.instrukt/companies/<name>/secrets.env` and leaving the primary home
checkout untouched; outside any linked worktree of that company, it addresses
`~/.instrukt/companies/<name>/company.yaml`.

## Canonical fields

### Verbs

| Verb | Does |
| --- | --- |
| `init` | creates the layer document with the current `schema_version` and defaults when it is absent; `--company <name>` creates that company's home folder and its document (`project/instrukt/spec/feature/configuration/company-homes`); the project layer's `project` is the primary worktree's folder name normalized to a slug, including when invoked in a linked worktree. An empty normalized slug is refused, directing the caller to `instrukt init --slug <slug>`. An existing document is not overwritten. An older committed repository document (`instrukt.yaml` or `company.yaml`) is migrated in the checkout (`project/instrukt/spec/feature/configuration/layered-configuration`); an older machine-owned global document is refused with the `instrukt install` door and left as found (`project/instrukt/spec/feature/configuration/owned-files`). |
| `get [<path>]` | answers the value at a dotted path, or the whole document without a path, from the effective configuration (the global layer with `--global`, a company home's document with `--company <name>`), interpolated (`project/instrukt/spec/feature/configuration/interpolation`). A scalar value prints bare. A path that does not exist fails non-zero, naming the missing segment. |
| `patch --revision <rev>` | applies a merge patch to the addressed layer (below); pure YAML writer across every layer with no git automation. |
| `schema [<path>]` | shows what the addressed document can declare, from the types validation reads (Schema, below). |
| `validate` | reports the addressed layer's findings (`project/instrukt/spec/feature/configuration/layered-configuration`). |

Every verb refuses an older machine-owned global document with the
`instrukt install` door, and `validate` reads it converted in memory; older
valid committed repository documents (`instrukt.yaml` and `company.yaml`)
convert in memory on reads and in the checkout on writing verbs.
Owned-file evolution and protected secret commands are
`project/instrukt/spec/feature/configuration/owned-files`.

### Patch

- **Input:** a YAML mapping, given inline with `--yaml`, from a file with
  `--from-file`, or on standard input. Anything other than a mapping is
  refused.
- **Merge:** mappings merge key by key; a null removes the key; any other
  value replaces.
- **Revision:** `--revision` is required. When the addressed document's
  current revision differs, the patch is refused with an error naming the
  expected and the current revision, and nothing is written. The revision
  check and the write form one step with respect to other patches: of two
  patches made from the same revision, one succeeds and the other is refused.
- **Validation:** the full resulting document is validated, including layer
  rules; any finding refuses the patch, names the finding, and writes nothing.
- **Write:** atomic — the document is written to a temporary file and renamed
  over the original, so a reader sees the old or the new document, never a
  mix.
- **Stored text:** the patch is stored as given; references are stored
  unexpanded.
- **Missing layer:** a patch to a layer that does not exist is refused,
  directing the caller to `init`. A project-layer patch outside a project is
  refused.

### Agents file

`--agents` addresses `~/.instrukt/agents.yaml`, which holds the user's
overrides of the shipped agent selection
(`project/instrukt/spec/feature/configuration/agent-selection`). It applies to
`get` and `patch`, and excludes `--global` and `--company`.

- **Read:** `get --agents [<path>] [--json]` answers from the effective
  selection — the shipped defaults with the file's overrides merged over
  them — as literal data, with nothing interpolated. A path that does not
  exist fails non-zero, naming the missing segment.
- **Revision:** `get --agents --revision` prints the revision of the file's
  stored bytes. Without a file it prints the absent file's revision, the same
  on every read whatever conversion or migration is pending, so a first patch
  needs no `init`.
- **Patch:** `patch --agents --revision <rev>` takes the input, merge and
  revision check of a layer patch and applies them to the stored overrides.
  As for a layer (`project/instrukt/spec/feature/configuration/owned-files`),
  the patch checks the revision against the bytes it finds on disk and, under
  the same lock, persists what the next writing command does to the file
  first: its recognised-copy removal
  (`project/instrukt/spec/feature/configuration/agent-selection`). That removal
  stays when the patch is refused. The resulting effective selection is
  validated as one document; any finding refuses the patch and writes none of
  it.
- **Overrides only:** the write keeps only what differs from the shipped
  defaults. Mappings — the top-level sections, each role and profile entry,
  and each mapping within them — are compared key by key. Any other value is
  dropped when it equals the shipped value whole; that includes lists, such as
  each bundle entry's grants and a role's `can` and `candidates`. A mapping left
  empty is dropped. When nothing but `schema_version` remains,
  the file is removed. An empty patch therefore reduces a full copy of the
  defaults to its overrides and leaves the effective selection unchanged.
- **Stored text:** the file holds the overrides as data; instrukt writes no
  references, comments or guidance into it.

### Schema

`instrukt config schema [<path>]` answers what the addressed document — the
project layer, the global layer with `--global`, a company home's document
with `--company <name>` — can declare, so that an agent that has never seen
such a document learns it from the program. `instrukt config -h` names the
verb.

- It is generated from the same types validation reads that document with,
  and admits exactly the keys validation admits there: a key it does not show
  is a finding in that document.
- For each key it prints the key's path, its type, whether it is required,
  its allowed values or its default where it has them, and the key's contract
  in one or a few lines: the text the type declares, which the specification
  owning the key states. A key that holds a `${NAME}` reference says so and
  names `instrukt secrets set` as the way its value is written.
- Under `connectors`, show each kind's declared fields and setup, including
  its full manifest when present, credential references, any inbound route,
  provider approvals and checks for access. The company context supplies
  these as data (`project/instrukt/spec/domain/company`). Schema inspection
  makes no provider request.
- `<path>` is a dotted key path, such as `mcp` or `connectors.<kind>`; the
  output is then that key and what lies under it. A path the document cannot
  declare fails non-zero, naming the keys it can declare at that level.
- `--json` prints the same as a JSON Schema, the one the editor schemas are
  generated with (`project/instrukt/spec/feature/publication/editor-schemas`),
  for the addressed document, a company home's included.
- It reads no document, secret or server, and needs no home to exist:
  `--company <name>` shows what a company home's document can declare whether
  or not that company is on the computer.
- A finding of `validate` or a refused patch that names a key the document
  cannot declare directs to `instrukt config schema` at that key's parent.

- For `--company <name>`, schema inspection includes `timezone` and
  `procedures` (all entry fields including `schedule`, `subscriptions`,
  `catch_up`, `enabled`, and `role`, defaults, allowed values, and reach
  rules), directing callers to `instrukt docs index --areas procedure` (and
  `--domain <domain>` or `--project company-<name>`) to discover delivered
  published procedures and any advisory default schedules or subscriptions
  without breaking schema inspection's read-no-home contract
  (`project/instrukt/spec/feature/configuration/company-homes`,
  `project/instrukt/spec/feature/docs/progressive-retrieval`).

### Webhook and transport edits

<!-- planned-change:webhook-verification-at-consumer -->

The same revision-checked patch validates raw source references before
interpolation. Invalid source shapes,
domain keys, verification schemes, conflicting name sources, or wrong layer placement refuse atomically.
Ingress requires its signing references to have nonblank values in the protected
secrets file of the declaring home: the machine's owner-only
`~/.instrukt/secrets.env` for a project source, the company home's own file for
a company source. Non-ingress source validation may carry those reference names
without needing their signing values. Every path reads a home's required
secrets through that same protected file. Secret
resolution errors name the home and reference, never value. `get`, `get --json`,
revision reports and patch diagnostics retain or mask secret references;
expanded signing credentials and the NATS key's seed never enter their output. Reference text is
stored unexpanded. No config read or patch installs services. The next received
request observes a valid source change without receiver restart. Patches address
`webhooks.<domain>`; that domain selects the declaring home's
`/hooks/inbound/<kind>/<slug>/<domain>` and the event type prefix. Source fields are `secret`, `previous_secret`, `verify`,
`header`, `name_from` and `name` under the inbound framework contract.

<!-- change:webhook-verification-at-consumer -->

The same revision-checked patch validates raw source references before
interpolation. Invalid source shapes,
domain keys, verification schemes, conflicting name sources, or wrong layer placement refuse atomically.
The reacting computer requires its signing references to have nonblank values in the protected
secrets file of the declaring home: the machine's owner-only
`~/.instrukt/secrets.env` for a project source, the company home's own file for
a company source. Source validation elsewhere, on the ingress included, may carry those reference names
without needing their signing values. Every path reads a home's required
secrets through that same protected file. Secret
resolution errors name the home and reference, never value. `get`, `get --json`,
revision reports and patch diagnostics retain or mask secret references;
expanded signing credentials and the NATS key's seed never enter their output. Reference text is
stored unexpanded. No config read or patch installs services. The next delivery
the reacting computer takes observes a valid source change without a restart. Patches address
`webhooks.<domain>`; that domain selects the declaring home's
`/hooks/inbound/<kind>/<slug>/<domain>` and the event type prefix. Source fields are `secret`, `previous_secret`, `verify`,
`header`, `name_from` and `name` under the inbound framework contract.

<!-- /planned-change:webhook-verification-at-consumer -->

### Module infrastructure workflow

Enabling a module is a desired-state change, not evidence that its dependencies
are installed. The configuration agent reads settings and their revision, patches
the intended switches, validates, then invokes `instrukt install` and
`instrukt install --check`. It inspects `instrukt ticks status` and, for events,
`instrukt events status`; dead letters are available through
`instrukt events dead-letters`. These commands are defined by
`project/instrukt/spec/feature/runner/module-installation`.

Rerunning `instrukt install` repairs missing or stale owned resources and reuses
working infrastructure. It evaluates all adopted projects before shared withdrawal.
`--check` compares without changing configuration, services, data or reader
positions. Failed setup reports unmet prerequisites separately from the committed
configuration; it never quietly changes the module switch or reports installation
success. Ordinary config reads, patch and publication install no resources.

A disable patch stops
new module admissions; the agent's subsequent installation convergence withdraws
only unneeded instrukt-owned units. Other projects' dependencies, all durable
state and foreign services remain. A13's configuration skill selects participating
computers and local agents; these CLI commands act only on their own computer.

### Revision

A revision is an opaque digest of the layer document's content. Two reads of
an unchanged document give the same revision; any change gives another.

### Caller admission

`instrukt config` and `instrukt secrets` enforce no standing, company-bound, or
unbound session gate (`project/instrukt/policy/standing-agent-freedom`).
Focused-role capability admission follows
`project/instrukt/spec/feature/configuration/roles-and-capabilities`. Standing
company-agent configuration discipline (restricting `@office` to administrator
direct-message `mcp` declarations) lives in `company/procedure/assistance` and
`company/procedure/onboarding/service-connection`, not in CLI refusals.

## Use cases

### UC-CE1: An agent changes a setting for a developer without losing anyone else's change

```gherkin
Given an agent acting for a developer has read the project's configuration
When it changes a setting based on what it read
Then the configuration holds the new setting and every other setting unchanged
But when the configuration changed after the agent read it
Then the change is refused, nothing is written, and the agent is told to read again
But when the change would leave the configuration invalid
Then the change is refused, nothing is written, and the agent is told what is wrong
```

### UC-CE2: A developer sets up configuration for a machine or a project

```gherkin
Given a developer starts using instrukt on a machine or in a project without configuration
When they initialize the configuration
Then a valid configuration at the current schema with the current defaults exists
And machine configuration needs no project identity
And project configuration names the project by the primary worktree's folder normalized to a slug
But when that normalization yields an empty project identity
Then initialization is refused and the developer is directed to `instrukt init --slug <slug>`
But when configuration already exists at the current schema
Then it is kept as it was
But when an existing project configuration has an older schema
Then it is migrated to the current schema with every setting preserved
But when an existing machine configuration has an older schema
Then initialization is refused naming `instrukt install` and the machine configuration is left as found
But when existing configuration has a newer schema
Then initialization is refused and prints the command that installs the current instrukt
```

### UC-CE4: An operator's agent learns from the program what a company home can declare

```gherkin
Given an operator's agent that has never seen a company home is to connect a company's messaging and one of its services
When it reads the help of the configuration command and asks what a company home can declare
Then it sees each key a company home's document can hold with its type and contract
And for each connector kind it sees the fields to declare and what to create at the provider, with the tokens and where their references go
And for a service it sees the fields of a server declaration, for a person's sign-in, a stored login and the company's own login
And what it sees is exactly what validation of that document admits
But when it asks for a key a company home cannot declare
Then it is told which keys it can declare there
```

### UC-CE3: Know whether a module's infrastructure is ready

```gherkin
Given an agent has recorded a developer's valid module enablement
When it installs and checks the module's infrastructure
Then the developer sees the installed or reused dependencies and any unmet prerequisite
And configuration success is distinguishable from installation success
And a repeated setup repairs only differing owned resources
```

### UC-CE5: Edit and validate a company's settings inside a linked worktree of its repository

```gherkin
Given an operator's agent works inside a linked worktree of a company's repository while the company home holds its protected secrets on disk
When the agent reads, patches, initializes, or validates that company's settings from inside the linked worktree
Then the command reads, modifies, and validates the settings file and rendered entrypoint in that worktree while leaving the primary company home's settings untouched
And secret references still validate against the company home's protected secrets file rather than any file in the worktree
When the same command runs outside any linked worktree of that company
Then it addresses the primary company home's settings file as usual
```

## Known caveats

- `instrukt config get --revision` prints the addressed layer's current revision.
- `get --json` renders JSON, including when no path is supplied.

## See Also

- [project/instrukt/spec/domain/configuration](../../domain/configuration.md)
- [project/instrukt/spec/feature/configuration/layered-configuration](layered-configuration.md)
- [project/instrukt/spec/feature/runner/module-installation](../runner/module-installation.md)
