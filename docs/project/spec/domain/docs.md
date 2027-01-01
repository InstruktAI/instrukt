---
description: The docs bounded context — the snippet model across the three positions, position indexes and snippet schemas, structural validation, pending documentation, and retrieval through `instrukt docs index|get|schema`.
---

# Docs — Spec

## What it is

The docs context owns documentation as the way agents are instructed: what a
snippet is, how its identity follows from the position it lives in, what a
domain is, what each position's `index.yaml` may say, which shape makes a
snippet valid (the root rules in the binary and a position's `schema.yaml`),
how pending material sits beside the current contract, and how an agent
discovers and reads snippets. It answers `instrukt docs validate`, `instrukt
docs index`, `instrukt docs get` and `instrukt docs schema`. Discovery reads the
generated global index in the home's state (`~/.instrukt/state/`). Discovery
and reading name and skip individual entries they cannot decode, and refuse
an unreadable index document. Published bodies, including project snippets,
are read from the home. Project ids
resolve under `~/.instrukt/docs/project/<slug>/…`; source checkout paths name
where to author, never a working-tree read fallback. Validation
and `docs schema` read the invoking repository's working tree. Docs never
writes the home, never renders an agent instruction file and never decides
what a project publishes. Publication writes published files, the global index
and every rendered agent file, and reads only its own repository; reading a
configured value is configuration's work.

## Ubiquitous language

**Position**
: One of the three places a repository's documentation lives:
`docs/system/` (always on: rendered into every agent CLI's user-scope
instruction file), `docs/domain/<x>/` (on demand: one line in that file, read
with `instrukt docs get --domain <x>`), and `docs/project/` (the project:
rendered into its root `AGENTS.md`). `system` and every domain (including
`general`) are published from committed main, including the project position
under `~/.instrukt/docs/project/<slug>/…`.

**Snippet**
: A Markdown document under a position's taxonomy directories, with
frontmatter, an H1 ending in its type, and the H2 sections its effective schema
requires (`project/instrukt/spec/feature/docs/snippet-schema`).

**Identity**
: A snippet's id, derived from its path and never authored:
`system/<taxonomy>/<rest>` under `docs/system/`, `<x>/<taxonomy>/<rest>`
under `docs/domain/<x>/` (including `general/<taxonomy>/<rest>` under
`docs/domain/general/`), and `project/<slug>/<taxonomy>/<rest>` under
`docs/project/`, where `<slug>` is the `project` the repository declares in its
`instrukt.yaml`. An id is a name, not a copy of its path: a domain id carries no
`domain/` prefix.

**Taxonomy**
: The snippet's type, from its taxonomy directory: principle, concept, policy,
procedure, design, spec, adr. Order of listing follows this sequence.

**Domain**
: A body of knowledge one publisher is the authority on, published as one
unit: one owner per computer, its own schema, its own index, optionally its own
workflow (`docs/domain/<x>/workflow/`). It is named after what it is about,
never after a category it belongs to. Domains carry no tags; they are found
through their description.
`system` is a position with the same model; it is addressed like a domain
wherever a domain name is accepted. `general` is an on-demand domain under
`docs/domain/general/` that other domains may also reference.

**Reserved name**
: `system` and `project`. No domain may carry either; a folder
`docs/domain/system/` or `docs/domain/project/` is refused, naming the rule.

**Position index**
: A position's `index.yaml`: which of its snippets are rendered in full
(`expanded`), which as one listing line (`listed`), an optional `compression`
scope from publication's vocabulary (`project/instrukt/spec/domain/publication`),
a domain's one-line `description`, and in `system`'s alone, which snippets go
to one agent CLI only (`agents`)
(`project/instrukt/spec/feature/docs/position-index`).
Not to be confused with the generated global index.

**Listing line**
: The one line that stands for a snippet wherever a rendering lists rather
than expands it: its id and its description, leading to the command that
reads it — on the line itself in the inline form, or once in a heading over
a run of lines of one kind in the headed form
(`project/instrukt/spec/feature/docs/progressive-retrieval`).

**Root rules**
: The snippet shape built into the binary: the seven types, their required and
optional sections, and the generic rules (H1, frontmatter, Required reads, See
also). Fixed; not configurable.

**Position schema**
: A position's `schema.yaml`, keyed by folder path relative to the position
root, adding required and optional H2 sections for the snippets under each
path.

**Effective schema**
: What a snippet at a folder is held to: the root rules for its type, then
every key of its own position's schema whose path contains that folder,
shortest first.

**Required read**
: An entry in a snippet's `## Required reads` section: a snippet id, or a bare
domain name standing for that domain's `expanded` set, that must have been read
before this snippet.

**Reference**
: A snippet named by its id in Required reads, See Also or a prose citation;
the CLI resolves the id only. In Required reads and See Also, authors write
a same-repository reference as `- [<id>](<relative path>)`, with the target
relative to the referring file and naming that id's file in the working tree.
References to another repository remain plain ids; bare-domain reads remain
plain domain names. Validation accepts both plain and linked ids and checks
link targets. Agent rendering strips reference links to ids. Code is referenced
by its repository-relative path.

**Configured value**
: A `@config` directive in a snippet body naming a configuration path, resolved
in-process when the snippet is read, with the value placed where the directive
stood. The snippet format has no directive that runs a command or includes
another file.

**Pending snippet**
: A snippet carrying `delivered_by`: intended state not yet delivered.

**Companion**
: `<stem>.<slug>.md` beside a live snippet — the complete next version the
named todo delivers. An empty companion retires the snippet.

**Planned block**
: An in-body `planned:<slug>` (addition) or `planned-change:<slug>`
(replacement) block carrying a todo's pending change to a live snippet.

**Superseded by**
: The todo slugs with pending material for a live snippet, derived from its
companions and planned blocks; never authored.

**Lens**
: The view a read takes on pending material: the current contract by default,
or one todo's future with `--target <slug>`.

**Finding**
: A break of the snippet contract reported by validation: it fails the run and
refuses publication.

**Notice**
: A report that does not break the contract: printed with its file and code,
never failing the run.

**Global index**
: What the home's state records about every snippet published or indexed on the
computer, generated by publication. Each index entry holds identity, type,
domain, scope, description, pending markers, owning project, published-file
location and source-file provenance. Project bodies live in the published
project store, not the primary worktree.

**Closure**
: One snippet together with its transitive required reads, each once, read in
one pass; a bare-domain required read contributes that domain's `expanded`
set.

**Current-contract body**
: A snippet's body after its frontmatter under the default lens: planned
additions dropped, each planned change reduced to its current side, marker
lines removed, nothing resolved. Publication digests it as a source's
delivered prose
(`project/instrukt/spec/domain/publication`).

**Published commit**
: The commit of a project's canonical main that publication last published;
recorded by publication.

## Ownership boundary

- **Owns** — the snippet model (positions, identity derivation, the domain
  definition and reserved names, taxonomy, frontmatter fields and where each
  is allowed, sections, the reference form);
  the position index model, its keys per position, findings and notices; the
  root rules, the position schema chain and the effective schema; structural
  validation, its findings and notices, including the required-reads hygiene
  finding and the unreferenced-snippet notice; the pending-documentation model
  and the lens; listing, reading, closures, the domain read, the listing-line
  shape, the read pipeline and configured values; the publication-behind
  warning on read.
- **Does not own** — copying snippets into the home, writing the global index,
  rendering the global agent files and project `AGENTS.md` from position
  indexes, the editor JSON schemas for `index.yaml`, `schema.yaml` and
  `instrukt.yaml`, recording the published commit and the domain claim rule
  (publication); what `instrukt init` writes on adoption, including the copy of
  the published `sdlc` schema into `docs/project/schema.yaml` (repository);
  the `project` slug and every configured value (configuration); reading use
  cases from feature specs and their heading levels (specs); whether a todo
  slug names an existing todo (work, when the `todos` module is on); deciding
  when publication runs (repository).
- **Published contracts** — `instrukt docs validate [paths] [--json] [--no-todo-lookup]`;
  `instrukt docs fold <slug>`; `instrukt docs index [--domain <x>…] [--areas]
  [--target <slug>] [--project <slug>]`; `instrukt docs get
  <id…> [--closure] [--target <slug>]`; `instrukt docs get --domain <x>`
  (which presents publication's legend once before the first section when
  holding compressed baseline units, resolves read-time `@config` directives on
  held bodies while propagating unresolved refusals to a non-zero exit, and
  surfaces returned non-fatal home unit findings as `# WARNING:` header lines
  without failing the read); `instrukt docs schema <folder>`; the snippet model
  as stated in `general/spec/snippet-authoring-schema`, the position index
  model and the listing-line shape, which publication relies on to derive index
  entries and render agent files; and compressed-unit body rendering through
  docs' read pipeline across read-time, publication-time, committed, and offline
  `@config` evaluation modes (the offline mode evaluating against an empty
  environment so host `${VAR}` references fail closed and refusing every
  `runtime.*` path while accumulating all `@config` refusals).
<!-- planned-change:exclude-company-procedures-from-unreferenced-notices -->
- **Allowed dependencies** — publication's published positions/index/commit,
  supplied company release-source values, published compression-scope vocabulary
  and domain-read unit resolution/legend contract; configuration's project identity,
  local interpolation and read-only shipped skill-value resolver; work's
  todo-existence interface and workflow's declared-role interface wired by CLI
  when the owning modules are enabled; and work's narrow `TodoTargetWorkspace`
  interface wired by CLI for `--target` retrieval. Docs imports no rendering
  internals to decide its standalone reference boundary and reads no work
  tables directly.
<!-- change:exclude-company-procedures-from-unreferenced-notices -->
- **Allowed dependencies** — publication's published positions/index/commit,
  supplied company release-source values, published compression-scope vocabulary
  and domain-read unit resolution/legend contract; configuration's project identity,
  company-repository procedure references, local interpolation and read-only
  shipped skill-value resolver; work's todo-existence interface and workflow's
  declared-role interface wired by CLI when the owning modules are enabled; and
  work's narrow `TodoTargetWorkspace` interface wired by CLI for `--target`
  retrieval. Docs imports no rendering internals to decide its standalone
  reference boundary and reads no work tables directly.
<!-- /planned-change:exclude-company-procedures-from-unreferenced-notices -->
- **Implementation roots** — the docs module of the `instrukt-core` crate;
  its module layout is set by the architecture design.

Company repositories use the ordinary project position for validation,
discovery and reads. Company identity supplies no snippet/index/schema
exemption. Publication supplies the embedded base as ordinary source values only
when docs checks the declared CI company-skill target. Local project publication
and read-time interpolation retain their ordinary contracts. A `docs/index.yaml` is
no company index input; source findings preserve prior outputs
(`project/instrukt/spec/domain/publication`).

Nor does docs own compressed units: `docs/_compressed/`, the units in it,
their currency and their structural rules are publication's
(`project/instrukt/spec/domain/publication`). That folder lies outside
every position, and docs' walks skip it as they skip every folder whose
name begins with an underscore, so a unit is never a snippet, never an
index or schema file, and never a finding of validation.

## Canonical fields

### Aggregates

#### Snippet (aggregate)

- **Root:** Snippet.
- **Contains:** frontmatter, sections, required reads, references, directives
  (`@config`), companions, planned blocks.
- **Invariants:**
  - Identity, type, domain and scope follow from the path and the project's
    declared slug; none is authored.
  - The H1 is the first content line and ends with `— <Type>` of its taxonomy.
  - `description` is present; a snippet without one is a validation finding,
    never silently dropped.
  - Every reference to a snippet is its id; a required read is an id or a
    bare domain name, listed under `## Required reads`, which is the first H2
    when present.
  - Its Required reads and See Also run upward only: a `system` snippet
    names only `system`, a `general` snippet only `general` and `system`,
    any other domain snippet only its own domain, `general` and `system`,
    and a project snippet its own project, `system` and any domain
    (`general/policy/referencing-doc-snippets`).

  - `visibility` is `local`, `internal` (default), or `public`, ordered
    `local` < `internal` < `public` (`general/spec/snippet-authoring-schema`).
    Every `Required reads` entry (directly or through a bare-domain read's
    `expanded` closure) must have `target.visibility >= source.visibility`;
    `public` snippets require only `public` snippets, and `internal` snippets
    never require `local` snippets.
  - A companion shares its parent's identity and never appears in a listing.
  - `delivered_by` is the only pending frontmatter field; pending material for
    a live snippet lives only in companions and planned blocks.
- **Identifier:** the derived identity.
- **Lifecycle:** authored in a repository; current once delivered (its
  `delivered_by`, companion or planned block is folded away by the delivering
  work); retired by an empty companion that the delivery deletes together with
  the parent.

#### Position index (aggregate)

- **Root:** the `index.yaml` at a position's root.
- **Contains:** `expanded` and `listed` id lists; optional `compression`
  scope; a domain's `description`; `system`'s `agents` map.
- **Invariants:**
  - Only the keys allowed at its position appear.
  - `compression`, when present, is a value from publication's published
    compression-scope vocabulary (`project/instrukt/spec/domain/publication`).
  - Every id it names is a delivered snippet of its own position, `system`'s
    index included.
  - No `listed` id is already in the closure of `expanded`.
  - No `listed` id names a procedure declaring `activation_trigger` or `subscriptions`.
  - One per position; never nested.
- **Identifier:** its position.
- **Lifecycle:** authored with the position; absent for a domain that chooses
  no rendering, which is a notice.

The domain skill-selection field follows
`project/instrukt/spec/feature/docs/position-index`. Its admission and default
belong to the one typed docs model consumed by parsing, structural validation
and editor-schema derivation. Publication consumes that value and owns its
export, removal and composition effects
(`project/instrukt/spec/domain/publication`).

#### Position schema (aggregate)

- **Root:** the `schema.yaml` at a position's root.
- **Contains:** folder-path keys, each with added required and optional H2
  sections.
- **Invariants:**
  - A path never drops a section the root rules or a shorter path require.
  - It governs only its own position; inheritance never crosses positions or
    repositories.
- **Identifier:** its position.
- **Lifecycle:** authored with the position; once present in a project, the
  project's own and never rewritten by instrukt.

### Ordinary company source values

Company project knowledge and the company-base domain use the ordinary
source values: repository-relative files, path-derived snippet identities,
typed position indexes, position schemas and current-contract views. A
publication consumer supplies those files to the ordinary corpus reader;
company identity adds no alternate identity, index or frontmatter model to
that source interface. The release's read-only base inventory is supplied by
`project/instrukt/spec/domain/publication`.
Its ordinary-publication admission boundary belongs to that source supplier;
source-format validation does not grant publication or baseline inclusion.

### Published subscription declarations

Docs owns validation and resolution of subscribed procedure metadata: patterns,
required `subscription_home`, optional `subscription_identity` and
`subscription_attendance`, `interruptible`, role and authored
Required reads. Publication copies those facts and position/owning-project reach
into the existing generated index. Runner routing consumes that index, never
scans source documents to reconstruct subscriptions. General/domain declarations
reach their declared home kind; project-local declarations answer only that
project. Pending entries remain inactive. Declaration validation does not change
the session when a procedure is read as supporting knowledge.

### Standalone body admission

Docs exposes a typed standalone-body request and a validated selection to
publication and pre-merge validation. A domain request supplies one ordinary
position; a CI company-skill request supplies the explicit release base and its own
project position. This skill-target source set changes no normal local selection,
discovery, publication or reader source. Publication selects which body is
enabled; docs decides whether its
declared sources and references satisfy
`project/instrukt/spec/feature/docs/snippet-validation`.

The CLI composition seam supplies publication's release values as ordinary
docs-owned inputs to skill-target validation; docs never calls a renderer to
obtain a verdict.
The request carries source inventories, parsed owning indexes, optional schemas,
the company project slug where applicable, and configuration's shipped
skill-value resolver. It carries neither a home nor an outside-source resolver.
Docs applies the current-contract lens before selecting roots. Its result
separates the ordered expanded closure from the full carried set, with canonical
identities, provenance, structured reference slots and prerequisite edges.
Company expanded roots are traversed base first, then project; prerequisites
precede dependents and identity deduplication preserves first traversal order.
Listed and activation-trigger roots extend only the carried set and their
required closure. Subscription metadata adds no root.

A successful selection contains only delivered admitted sources. Bare-position
reads expand through the supplied owning index. An outside, missing,
pending-only or cyclic Required read is a finding with its source, written
reference and dependency chain. See Also references must resolve to carried
documents or an admitted baseline; they add neither a layer nor selection.
Missing generic keys are findings from the same pass. These checks precede
section removal or reference rewriting. Render, check, validate and pre-merge
checks consume the same verdict.

Standalone skill admission excludes `visibility: local` sources by construction
across `expanded`, `listed`, and `activation_trigger` selection (leaving
computer-target selection in `index.yaml` valid for `AGENTS.md`). Any
`internal` or `public` snippet whose `Required reads` reach a `local` snippet
fails visibility closure (`reference-visibility-invalid`), and any `See Also`
entry naming an excluded `local` snippet fails standalone reference admission.

### Caller-scoped retrieval access

`docs::index`, `docs::get`, and `docs::get_domain` accept a typed `ReadAccess`
boundary (`Full` or `Company(own_company)`) supplied by the CLI from the
caller's recorded session assignment
(`project/instrukt/spec/feature/configuration/roles-and-capabilities`), never
from a caller-supplied CLI flag. `Full` admits all three levels across all
positions. `Company(own_company)` admits `local`, `internal`, and `public` for
the caller's own company repository (`company-<key>`) and for global/domain
positions (every agent on the computer reads `local`, with no gate exceptions),
and admits `public` only for other projects or companies. Non-admitted snippets
are omitted from listings, domain reads, and closures without disclosing their
existence or foreign checkout paths
(`project/instrukt/spec/feature/docs/progressive-retrieval`).

`ReadAccess::PublicOnly` admits strictly `visibility: public` snippets across
own company and global/domain positions for jailed procedure retrieval through
the guest Command Proxy, omitting all `local` and `internal` entries and
suppressing local checkout paths and host warnings. Procedure front-matter also
admits `jail:` declarations validated before publication (`UC-SV12`).

Docs supplies current bodies and section/reference spans to publication, which
provides destinations for transforming structured slots. Free prose is preserved;
its completeness is intelligence-reviewed
(`general/principle/intelligence-boundaries`). Local reference and read-time
interpolation contracts continue outside standalone admission.
### Domain events emitted

None. This context emits no events.

### Domain events consumed

None.

## Event subjects and origins

This context emits no events.

## Use cases

- **progressive-retrieval** — `project/instrukt/spec/feature/docs/progressive-retrieval` — an agent finds what to read, reads it with its required reads or a domain on demand, and sees values computed in its own context.
- **position-index** — `project/instrukt/spec/feature/docs/position-index` — a publisher chooses per position what agents read in full and what is listed, and learns what the index cannot say.
- **snippet-schema** — `project/instrukt/spec/feature/docs/snippet-schema` — a position adds sections to a folder's snippets, and an author learns the shape a folder requires and who imposes it.
- **snippet-validation** — `project/instrukt/spec/feature/docs/snippet-validation` — a developer learns which snippets break the snippet contract before committing.
- **pending-documentation** — `project/instrukt/spec/feature/docs/pending-documentation` — intended changes are written ahead of the build without misleading readers of the current contract.

## Governing designs and decisions

- **`general/spec/snippet-authoring-schema`** — the snippet schema this context enforces.
- **`general/procedure/doc-snippet-authoring`** — how authors use the pending carriers this context reads.
- **`system/policy/context-retrieval`** — how agents are directed to retrieve documentation.

- `project/instrukt/design/architecture/overview` — the module boundaries and shared publication, retrieval and integration flows.

## Context map position

- **Publication** — customer / supplier. Publication supplies the home's
  published files, global index and published commit. Docs supplies
  publication with snippet identity, validation, the position index model,
  closures and the listing-line shape it renders agent files from. Project
  bodies come from `~/.instrukt/docs/project/<slug>/…`; validation reads the
  invoking working tree.
<!-- planned-change:exclude-company-procedures-from-unreferenced-notices -->
- **Configuration** — customer / supplier. Configuration supplies the
  project's slug and resolves `@config` paths in-process through its `get`.
<!-- change:exclude-company-procedures-from-unreferenced-notices -->
- **Configuration** — customer / supplier. Configuration supplies the
  project's slug, company-repository identity and declared procedure
  references for unreferenced-snippet notices, and resolves `@config` paths
  in-process through its `get`.
<!-- /planned-change:exclude-company-procedures-from-unreferenced-notices -->
- **Repository** — customer / supplier: repository's `instrukt repo commit`
  invokes docs validation over the staged index whenever staged changes touch
  `docs/` (`project/instrukt/spec/feature/repository/attributed-commit`);
  repository also triggers publication, and its `init` copies a published
  schema into a project.
- **Work** — customer / supplier: work supplies todo-slug existence when
  `todos` is enabled, through the core interface wired by the CLI.
- **Workflow** — customer / supplier: workflow supplies the flavor’s declared
  roles for validation through the core-declared lookup interface when todos is on.
- **Specs** — customer / supplier: docs supplies feature-spec use-case inventory
  and pending markers.
- **Runner** — customer / supplier: docs supplies procedures and their event
  subscriptions.

For compressed units, docs supplies publication a source's current-contract
body, its `@config` directives, its reference forms, and compressed-unit body
rendering through docs' read pipeline (read-time, publication-time, committed,
and offline `@config` evaluation modes, the offline mode using an empty
environment and refusing every `runtime.*` path while accumulating all
`@config` refusals); publication supplies docs its published compression-scope
vocabulary for position-index parsing and validation, and its home-side
compressed-unit resolution contract across global and project positions (held
unit body or prose fallback, legend indicator and text, and structured
non-fatal home unit findings) for `instrukt docs get --domain <x>` and
`instrukt docs get <id> --closure`
(`project/instrukt/spec/domain/publication`).

## Known caveats

- A snippet never decides what runs on a machine: `@config` resolves a
  configuration path in-process, and a leftover `@exec` is inert text and a
  validation finding.
- With no publication yet, `index` says nothing is published and directs the caller to `instrukt sync` in a project; `get` fails as for an unknown id.
- The pre-release layout (`docs/global/`, `docs/local/`, baseline manifests, bundles) has no compatibility path: a snippet left there yields no identity, which is a validation finding.
- A prose citation is not checked: validation does not judge prose, so a cited id that names nothing passes.

## See Also

- [project/instrukt/design/architecture/overview](../../design/architecture/overview.md)
