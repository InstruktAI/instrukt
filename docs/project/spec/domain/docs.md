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
`docs/general/` (always on: rendered into every agent CLI's user-scope
instruction file), `docs/domain/<x>/` (on demand: one line in that file, read
with `instrukt docs get --domain <x>`), and `docs/project/` (the project:
rendered into its root `AGENTS.md`). `general` and every domain are published
from committed main, including the project position under
`~/.instrukt/docs/project/<slug>/…`.

**Snippet**
: A Markdown document under a position's taxonomy directories, with
frontmatter, an H1 ending in its type, and the H2 sections its effective schema
requires (`project/instrukt/spec/feature/docs/snippet-schema`).

**Identity**
: A snippet's id, derived from its path and never authored:
`general/<taxonomy>/<rest>` under `docs/general/`, `<x>/<taxonomy>/<rest>`
under `docs/domain/<x>/`, and `project/<slug>/<taxonomy>/<rest>` under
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
`general` is a position with the same model; it is addressed like a domain
wherever a domain name is accepted.

**Reserved name**
: `general` and `project`. No domain may carry either; a folder
`docs/domain/general/` or `docs/domain/project/` is refused, naming the rule.

**Position index**
: A position's `index.yaml`: which of its snippets are rendered in full
(`expanded`), which as one listing line (`listed`), an optional `compression`
scope from publication's vocabulary (`project/instrukt/spec/domain/publication`),
a domain's one-line `description`, and in `general`'s alone, which snippets go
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
<!-- planned-change:domain-skill-publication -->
- **Allowed dependencies** — publication (reads the home it writes and the
  published commit it records, asks whether a repository's `docs/index.yaml`
  is its company index, validates position-index `compression` values against
  publication's published compression-scope vocabulary without redefining its
  values or selection semantics, and consumes publication's domain-read
  compressed-unit resolution contract and legend in `instrukt docs get
  --domain <x>`); configuration (the `project` slug, and the in-process
  resolution of `@config` paths); work (todo-slug existence through an
  interface core declares and the CLI wires only when `todos` is enabled);
  workflow (declared flavor roles through a core-declared lookup interface
  wired by the CLI when `todos` is enabled).
<!-- change:domain-skill-publication -->
- **Allowed dependencies** — publication's published positions/index/commit,
  supplied company release-source values, published compression-scope vocabulary
  and domain-read unit resolution/legend contract; configuration's project identity,
  local interpolation and read-only shipped skill-value resolver; work's
  todo-existence interface and workflow's declared-role interface wired by CLI
  when the owning modules are enabled. Docs imports no rendering internals to
  decide its standalone reference boundary.
<!-- /planned-change:domain-skill-publication -->
- **Implementation roots** — the docs module of the `instrukt-core` crate;
  its module layout is set by the architecture design.

<!-- planned-change:domain-skill-publication -->
A company repository's `docs/` folder is the company's knowledge, not
documentation positions. Validation asks publication whether the repository
it validates is a company's (`project/instrukt/spec/domain/publication`);
in one, it reads no file under `docs/` as a snippet or a position index,
places none of them and reports no finding or notice on them. The company's
index and documents are judged by publication's company rendering (`project/instrukt/spec/feature/publication/agent-entrypoints`).
In every other repository a `docs/index.yaml` stays a misplaced index, as
`project/instrukt/spec/feature/docs/position-index` states.
<!-- change:domain-skill-publication -->
Company repositories use the ordinary project position for validation,
discovery and reads. Company identity supplies no snippet/index/schema
exemption. Publication supplies the embedded base as ordinary source values
when docs checks the declared company body. Local project publication and
read-time interpolation retain their ordinary contracts. The obsolete flat
company index is no alternate input; source findings preserve prior outputs
(`project/instrukt/spec/domain/publication`).
<!-- /planned-change:domain-skill-publication -->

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
  - Its Required reads and See Also run upward only: a `general` snippet
    names only `general`, a domain snippet only its own domain and `general`,
    a project snippet its own project, `general` and any domain
    (`general/policy/referencing-doc-snippets`).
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
  scope; a domain's `description`; `general`'s `agents` map.
- **Invariants:**
  - Only the keys allowed at its position appear.
  - `compression`, when present, is a value from publication's published
    compression-scope vocabulary (`project/instrukt/spec/domain/publication`).
  - Every id it names is a delivered snippet of its own position, `general`'s
    index included.
  - No `listed` id is already in the closure of `expanded`.
  - One per position; never nested.
- **Identifier:** its position.
- **Lifecycle:** authored with the position; absent for a domain that chooses
  no rendering, which is a notice.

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

<!-- planned:domain-skill-publication -->
### Standalone body admission

Docs exposes a typed standalone-body request and a validated selection to
publication and pre-merge validation. A domain request supplies one ordinary
position; a company request supplies the release-base domain and its own project
position. Publication selects which body is enabled; docs decides whether its
declared sources and references satisfy
`project/instrukt/spec/feature/docs/snippet-validation`.

The CLI composition seam supplies publication's release values as ordinary
docs-owned inputs to validation; docs never calls a renderer to obtain a verdict.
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

Docs supplies current bodies and section/reference spans to publication, which
provides destinations for transforming structured slots. Free prose is preserved;
its completeness is intelligence-reviewed
(`general/principle/intelligence-boundaries`). Local reference and read-time
interpolation contracts continue outside standalone admission.
<!-- /planned:domain-skill-publication -->

<!-- planned:domain-skill-publication -->
### Local company source reads

Docs models retrieval source explicitly: the normal published source or a
supplied company source. The latter contains exactly the committed ordinary
project source of the current company repository and the running release's
company-base source values. The CLI obtains this snapshot through publication's
read-only capture interface and passes docs-owned values to the same corpus,
reference/closure and prose-read pipeline. Docs neither calls a renderer nor
constructs a second company reader or validator.

The explicit source form is `instrukt docs get --company-source <id>`,
with the existing single-root `--closure` form, and
`instrukt docs index --company-source` for that body's discovery.
The source mode uses the current repository's committed identity and HEAD,
not arbitrary checkout paths or an inferred company name. It is incompatible
with a pending target or another project/domain source selector. Default
published reads retain their existing home/index contract; this mode supplies
no implicit working-tree fallback to them.

Source selection and loading require no published home/index, local company-base
claim, instrukt-source checkout, extraction or installation. The query selects
delivered admitted documents and their prerequisites through the shared docs
owner, and reads full prose regardless of available units. Listed knowledge
and its prerequisites remain on demand; discovery alone expands none of them.
A requested prerequisite resolves through the same captured two-source graph.
Only the usual authored configured-value directives request ordinary read-time
interpolation, with its existing explicit refusal semantics; source acquisition
itself loads no machine values or session. Committed entrypoints retain their
separate configured-value restriction.

Generated addresses include `--base-digest <digest>`, an expectation against
the source API's existing computed bundle digest. A mismatch refuses the read
before output and identifies the running release/source; it fetches no older
version and selects no published substitute. A direct explicit-source query
without an expectation reads the running binary's source and identifies its
release and digest. No new authored version or snapshot store is created.

A query names its actual repository revision and release-source provenance.
An embedded source header identifies release data and its canonical ID, not a
fictional file in the company checkout. Missing identity/index/source, failed
admission, unknown IDs, confinement failure or digest mismatch is reported
without writing or removing output. Company-source retrieval uses the existing
docs-read action and object checks. Its startup reaches source acquisition
without requiring prior publication, writing application state or applying a
source-mode-specific permission bypass.
<!-- /planned:domain-skill-publication -->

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
- **`general/policy/context-retrieval`** — how agents are directed to retrieve documentation.

- `project/instrukt/design/architecture/overview` — the module boundaries and shared publication, retrieval and integration flows.

## Context map position

- **Publication** — customer / supplier. Publication supplies the home's
  published files, global index and published commit, and whether a
  repository's `docs/index.yaml` is its company index. Docs supplies
  publication with snippet identity, validation, the position index model,
  closures and the listing-line shape it renders agent files from. Project
  bodies come from `~/.instrukt/docs/project/<slug>/…`; validation reads the
  invoking working tree.
- **Configuration** — customer / supplier. Configuration supplies the
  project's slug and resolves `@config` paths in-process through its `get`.
- **Repository** — no direct relationship; repository triggers publication,
  and its `init` copies a published schema into a project.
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
domain-read compressed-unit resolution contract (held unit body or prose
fallback, legend indicator and text, and structured non-fatal home unit
findings) for `instrukt docs get --domain <x>`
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
