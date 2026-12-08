---
description: Publication — a project publishes its general, domain and project positions from its committed main into the home, claims each by owner and patches the global index by owner; a repository's rendered root `AGENTS.md` is committed, rendered at each commit from the repository's committed content alone; and the owner of `docs/general/` renders a global agent file, with its settings key, for each agent runtime the selected runtime reports as configured.
---
# Publication — Spec

## What it is

Publication turns committed documentation into local published knowledge and
rendered outputs. Home publication uses the owner-scoped sync transaction from
`project/instrukt/spec/feature/publication/project-publication`.
Company-owned project sources follow that ordinary model. The embedded company
base is compiler data consumed only for the CI company skill and its skill-target
validation, under the release-source owner's admission contract.

Local entrypoint generation and CI skill publication are separate operations.
Committed entrypoints use
`project/instrukt/spec/feature/publication/agent-entrypoints`;
skills use the shared assembly model and
`project/instrukt/spec/feature/publication/domain-plugin`.
Publication owns their planning, output paths, catalog/version lifecycle and
confinement. Docs owns source models and admission; configuration owns identity
and values. Neither operation commits or pushes its result.

Unit state, scope and framing remain
`project/instrukt/spec/feature/publication/compressed-units`.
Publication consumes those decisions and authored reading assets rather than
authoring instructional sections in Rust.
Every entrypoint rendering — the global agent files, a repository's root
`AGENTS.md`, a company plugin's skill, and a domain plugin's skill — and every
domain or closure read (`instrukt docs get --domain <x>` and
`instrukt docs get <id> --closure`) applies publication's per-position
compression scope and per-source unit substitution rules
(`project/instrukt/spec/feature/publication/compressed-units`). Publication
(`instrukt sync`) and committed entrypoint rendering (`instrukt docs render`)
fail closed on stale, missing, orphaned, or structurally invalid in-scope
units, and `instrukt sync` enforces declared runtime `max_bytes` caps before
writing any global agent file, preserving previously valid published outputs on
refusal. Publication owns the compression-scope vocabulary and position-local
selection semantics, reads units, decides their currency and structural
admissibility, renders with them, publishes them with their positions, records
their lineage, reports their state through `instrukt docs units`, and measures
capped global agent files offline against vendor size caps through
`instrukt docs budget`; it never writes a unit's text, calls a model or judges
whether a unit means what its source means.

## Ubiquitous language

**Home**
:  `~/.instrukt` by default, with isolated homes per worktree under
   `project/instrukt/spec/feature/configuration/owned-files`; holds publication and
   state. Not a git repository; publication outputs are re-creatable from
   committed sources. The home's recovery exception is defined by
   `project/instrukt/design/architecture/overview`.

**Canonical main**
:  The default branch of a project as it stands in the project's primary
   worktree — never a linked worktree's checkout, never the working tree's
   uncommitted state.

**Position**
<!-- planned-change:system-bootstrap-and-on-demand-general -->
:  One of the three places documentation lives in a repository:
   `docs/general/` (always on), `docs/domain/<x>/` (on demand), and
   `docs/project/` (the project). The docs context owns the snippet model of
   each (`project/instrukt/spec/domain/docs`).

**Published position**
:  A project's general, domain or project position, published from its
   committed main to `~/.instrukt/docs/general/` or `~/.instrukt/docs/<x>/`.
   The project position is likewise published to `~/.instrukt/docs/project/<slug>/…`.
   All three are read from that committed publication.

**Domain**
:  A published `docs/domain/<x>/` position: a body of knowledge one project is
   the authority on, published as one unit, named after what it is about.
   `general` and `project` are reserved and never a domain's name.
<!-- change:system-bootstrap-and-on-demand-general -->
:  One of the three places documentation lives in a repository:
   `docs/system/` (always on), `docs/domain/<x>/` (on demand, including
   `docs/domain/general/`), and `docs/project/` (the project). The docs context
   owns the snippet model of each (`project/instrukt/spec/domain/docs`).

**Published position**
:  A project's system, domain or project position, published from its
   committed main to `~/.instrukt/docs/system/` or `~/.instrukt/docs/<x>/`.
   The project position is likewise published to `~/.instrukt/docs/project/<slug>/…`.
   All three are read from that committed publication.

**Domain**
:  A published `docs/domain/<x>/` position: a body of knowledge one project is
   the authority on, published as one unit, named after what it is about.
   `system` and `project` are reserved and never a domain's name.
<!-- /planned-change:system-bootstrap-and-on-demand-general -->

**Owner**
:  The project that published an index entry or a position. Every index entry
   carries its owner as `source_project`; the claim on every published
   position is recorded in the ownership record.

**Ownership record**
:  Internal state under `~/.instrukt/state/publication/` naming, per
   published position, the project that owns it on this computer. Not a file
   any project authors.

**Published part**
:  What one project owns in the home: its published positions, its index
   entries, its claims in the ownership record, and its published commit
   beside its checkout path.

**Global index**
:  The one generated index of the home, `~/.instrukt/state/index.yaml`: every
   entry of every project, from every position, each with its owner.

**Patch**
:  The index write of one sync: drop the entries the invoking project owns,
   add its new ones, keep every other entry unchanged.

**Published commit**
:  The commit of canonical main a project's published part was made from,
   recorded per project beside its checkout path under
   `~/.instrukt/state/publication/`; the runner consumes that existing state
   (`project/instrukt/spec/domain/runner`).

**Retraction**
:  Removal of what a project published before and no longer owns.

**Entry index**
: The ordinary project index selecting a repository's root instructions,
  including company-owned project knowledge in a company repository.

**Rendering**
: A planned instruction output from owner-supplied source selection,
  representation decisions, authored framing and output-specific locations.
  Entrypoint and skill surfaces retain their own configured-value contracts.

**Committed entrypoint**
:  The `AGENTS.md` at the root of a repository that holds its entry index, a
   project's or a company home's: committed with the repository, opening with
   the generated line that marks it as a rendering, and a function of the
   repository's committed content and the rendering instrukt release only. A
   repository has at most one.

**Company plugin**
: The company's CI-delivered standalone skill and its root catalog entry,
  assembled by the shared skill routine from the declared base/project body.

**Plugin catalog**
: The repository-owned Claude marketplace document shared by managed and
  unmanaged entries.

**Catalog entry**
: One named plugin definition; publication changes only its managed values
  for a body it owns. Company identity changes no ordinary snippet visibility
  rule.

**Configured agent runtime**
:  An agent runtime the selected runtime adapter reports as configured and
   enabled through its optional configured-agent-runtimes capability
   (`project/instrukt/spec/feature/runtime/adapter`), with the instruction home
   directory that instance runs with.

**Global agent file**
<!-- planned-change:system-bootstrap-and-on-demand-general -->
:  The user-scope instruction file of a configured agent runtime, in the home
   it runs with, rendered from what is published on the computer: `general`'s
   section, one group per other domain, then that runtime's `agents`
   snippets.
<!-- change:system-bootstrap-and-on-demand-general -->
:  The user-scope instruction file of a configured agent runtime, in the home
   it runs with, rendered from what is published on the computer: `system`'s
   section, one group per published domain (`general` included), then that
   runtime's `agents` snippets.
<!-- /planned-change:system-bootstrap-and-on-demand-general -->

**Entrypoint-loading key**
:  The one key in an agent runtime's user settings that makes it load
   `AGENTS.md` files.

**Eval fingerprint**
:  The digest of the doctrine in force on the computer, derived from a prose
   digest over every published evaluated snippet and always-on source and a
   units digest over the always-on sources' current units, recorded with both
   per published commit; the current fingerprint is available to work
   (`project/instrukt/spec/feature/publication/eval-fingerprint`).

**Compressed unit**
:  A source's dense counterpart, written by an agent and committed in the
   repository that holds the source, declaring in its frontmatter the source
   digest it was written from and the model that wrote it
   (`project/instrukt/spec/feature/publication/compressed-units`). A unit is
   no snippet. instrukt reads units and never writes one.

**Place for units**
:  `docs/_compressed/` in every repository that owns ordinary sources, at
   each source's path relative to `docs/`. Company project units use ordinary
   project paths; release-base units remain read-only release inputs.
   It lies outside every position; docs' walks skip it
   (`project/instrukt/spec/domain/docs`). In the home, a published
   position's units stand under `_compressed/` inside that position's
   published directory, at the source's path relative to the position, and
   only units read from `docs/_compressed/` and checked there stand there.
   `_compressed` is a reserved folder name inside a position: a position
   that holds a folder of that name, at any depth, is a finding.

**Compression scope**
<!-- planned-change:system-bootstrap-and-on-demand-general -->
:  The published ordered vocabulary owned by publication (`off` < `baseline` <
   `listed` < `everything`, defaulting to `baseline`) hosted as the optional
   `compression` key on each documentation position's `index.yaml`
   (`docs/general/index.yaml`, `docs/domain/<x>/index.yaml`,
   `docs/project/index.yaml`). Each position's scope selects only snippets
   belonging to that position: `off` selects none; `baseline` selects
   `expanded` (and `agents` in `general`) with transitive in-position required
   reads; `listed` adds delivered `listed` ids of that position; `everything`
   selects every delivered snippet of that position (under the active lens). A
   domain without `index.yaml` has no source in compression scope. Company
<!-- change:system-bootstrap-and-on-demand-general -->
:  The published ordered vocabulary owned by publication (`off` < `baseline` <
   `listed` < `everything`, defaulting to `baseline`) hosted as the optional
   `compression` key on each documentation position's `index.yaml`
   (`docs/system/index.yaml`, `docs/domain/<x>/index.yaml`,
   `docs/project/index.yaml`). Each position's scope selects only snippets
   belonging to that position: `off` selects none; `baseline` selects
   `expanded` (and `agents` in `system`) with transitive in-position required
   reads; `listed` adds delivered `listed` ids of that position; `everything`
   selects every delivered snippet of that position (under the active lens). A
   domain without `index.yaml` has no source in compression scope. Company
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
   knowledge uses the ordinary project position; the company output's controlling
   position and release-base composition follow the skill/entrypoint contracts.

**Source**
: A delivered ordinary snippet with its owning position, canonical identity,
  current-contract body and source provenance. Compression inventory
  selects those sources through their owning-position scope under
  `project/instrukt/spec/feature/publication/compressed-units`.

**Delivered prose**
: The docs-owned current-contract body with normalized line endings, prior to
  output transformations or configured-value substitution.

**Source digest**
:  The SHA-256 of a source's delivered prose, in lowercase hexadecimal. A
   unit declares the source digest it was written from.

**Unit state**
:  Current, stale, missing or orphaned, decided from a repository's content
   alone by comparing each unit's declared source digest with its source's
   (`project/instrukt/spec/feature/publication/compressed-units`). A unit
   with a finding stands in for nothing in a reader that acts on that
   finding; Unit findings lists which readers act on which findings.

**Unit framing**
:  How a rendering holds a unit where it would hold its source: one heading
   naming the source's canonical id at the level the source's own title takes
   there, then the unit's body without its frontmatter, its headings demoted
   as a source's are. Company output names each source's actual full prose
   through the final output map. Framing reads nothing of the unit's prose.

**Legend**
: The authored Notation region of publication's common reading asset, inserted
  by the final assembler according to the unit-framing contract. Existing
  global-copy and domain-read framing and the once-if-unit rule remain the
  compressed-units contract; company framing uses the final prose map.

**Runtime entrypoint budget check**
<!-- planned-change:system-bootstrap-and-on-demand-general -->
:  The separate read-only offline CLI check (`instrukt docs budget [--json] [--target <slug>]`)
   that renders every runtime with a declared vendor instruction-file size cap
   (`project/instrukt/spec/feature/publication/agent-entrypoints`) from a
   repository checkout's `docs/general/` and `docs/domain/<x>/` positions
   alone, through publication's unified global-file rendering and framing
<!-- change:system-bootstrap-and-on-demand-general -->
:  The separate read-only offline CLI check (`instrukt docs budget [--json] [--target <slug>]`)
   that renders every runtime with a declared vendor instruction-file size cap
   (`project/instrukt/spec/feature/publication/agent-entrypoints`) from a
   repository checkout's `docs/system/` and `docs/domain/<x>/` positions
   alone, through publication's unified global-file rendering and framing
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
   pipeline with a deterministic canonical uncompressed-copy pointer line
   (`~/.instrukt/rendered/<cli>.uncompressed.md`) when holding units, using
   configuration's offline defaults-only project-layer view and docs' offline
   read-pipeline mode, accumulating every finding and measuring every valid
   capped runtime entrypoint, and failing non-zero on any finding or cap
   overrun without causing `docs units`, `docs validate`, or `docs render` to
   fail on a cap overrun.

**Uncompressed copy**
:  The rendering of one runtime's global agent file with every source in its
   prose, written into the home's `rendered/` folder under a name no agent
   runtime loads as an instruction file.

**Lineage facts**
:  What a sync records per published snippet in the global index:
   `content_sha256`, the snippet's source digest, on a delivered entry;
   and, when the snippet has a unit, `compressed_source_sha256`, the source
   digest the unit declares, and `compressed_content_sha256`, the SHA-256 of
   the unit's body. Raw facts, never a verdict on currency.

**Skill body**
: A domain position or the declared company composition selected for standalone
  export. Its admission verdict and ordinary source model belong to docs.

**Full-prose map**
: One output-scoped map from canonical carried identity to its actual prose
  representation, after compression decisions.

**Skill publication plan**
: An immutable repository-scoped result containing findings or the complete
  owned writes/removals and one catalog update for all enabled bodies and
  present opted-out domains. Planning writes nothing.

**Docs lock**
:  The home-wide lock under which every write to the home's publication
   happens, so syncs of different projects never interleave.

**Company-base source**
: The release's immutable copy of the instrukt-owned company-base domain,
  exposed as source data to company rendering rather than installed as a
  second company's knowledge or discovered in a computer's publication.
  Its authored content and selection belong to
  `project/instrukt/spec/feature/publication/company-plugin`.

## Ownership boundary

- **Owns** — committed source views; home publication, owner claims, index
  patching, retraction and published-commit records; entrypoint rendering and
  standalone skill assembly; output namespaces and full-prose maps; catalog
  merge/version state; source/output confinement; unit inspection and consumption
  of compression decisions; editor-schema output from owner types, global agent
  targets and entrypoint-loading keys; eval fingerprints and status.
- **Does not own** — ordinary snippet/index/schema models, reference grammar,
  lens or standalone admission (docs); identity, configured/generic values and
  role/action vocabulary (configuration); hook/adoption sequencing (repository);
  proposal admission (company); candidate review/coverage (workflow); committing
  generated files and CI authority (the invoking writer under
  `general/policy/commits`); external client loading/update behavior.
- **Published contracts** — the owner-scoped home and global-index outputs;
  `instrukt sync`; committed root `AGENTS.md` and its entrypoint-only
  plan/apply operation; the hidden CI skill operation with render/check/validate
  modes and the root skill/catalog layout from
  `project/instrukt/spec/feature/publication/domain-plugin`; compressed-unit
  inspection, editor schemas, fingerprint and status contracts indexed below.
- **Allowed dependencies** — docs' ordinary model/admitted selection; configuration's
  supplied-document identity, offline committed `company.yaml` capability-projection
  read, and generic lookup; repository hook state for status;
  runtime's configured-agent targets and runner's local-only backup-standing
  (`HomeBackupStanding`) and self-update-standing (`SelfUpdateStanding`)
  interfaces, each wired through core-declared ports. Rendering imports no
  runtime/runner/company/workflow implementation.
- **Implementation roots** — publication in `crates/instrukt-core/` and its
  command adapter in `crates/instrukt-cli/`.

The release-source boundary also belongs to publication: it owns the
company-base inventory and authored usage metadata and exposes
`CompanyBaseSource`. Docs owns the ordinary source/index types it returns;
distribution packages the binary that carries it. The release value's model
is defined under Canonical fields.

Rendering a company's knowledge at integration extends this boundary:

- **Owns** — the entrypoint-only operation consumed by local rendering,
  generation and workflow reproduction. Its result is a function of the supplied
  tree and rendering release, including the common generic reading asset. Its
  company selection contains only company-owned project knowledge. It reads
  no ambient publication and mutates no skill or catalog. Workflow calls this
  same operation on a parent tree.
- **Does not own** — the company identity, its keys and its finding, which a
  plugin rendering takes from configuration and refuses with
  (`project/instrukt/spec/domain/configuration`, The company identity); when
  a candidate is rendered and committed
  (`project/instrukt/spec/feature/workflow/integration-gate`); whether a
  rendering commit is covered (workflow).
- **Published contracts** — the entrypoint-only plan/apply operation consumed
  by repository and workflow; `instrukt docs render [--check]`; the separate
  hidden skill plan/render/check/validate surface consumed by CI.
- **Allowed dependencies** — configuration (the company identity read from a
  tree's project-layer document and the offline committed `company.yaml`
  capability projection read from the same tree, as customer).

Compressed units extend each part of that boundary:

- **Owns** — the place for units and a unit's format; the published
  compression-scope vocabulary (`off` < `baseline` < `listed` < `everything`,
  default `baseline`) and strictly position-local scope-selection semantics;
  delivered prose's digest and each unit's state; the structural rules a unit
  entering a rendering is held to, and their findings; enforcing position scope
  precedence (`off` -> prose, no legend) and owning-position in-scope
  membership (never rendering an orphaned unit) across checkout, in-flight
  sync, and published-home readers; holding a unit in place of its source, the
  per-source fallback, framing, and the legend across every entrypoint
  rendering and the domain-read unit resolution contract consumed by `docs`;
  vendor-derived runtime instruction-file size caps
  (`project/instrukt/spec/feature/publication/agent-entrypoints`); the offline
  runtime entrypoint budget check (`instrukt docs budget [--json] [--target <slug>]`) through one
  unified global-file rendering and framing pipeline shared with `sync`; the
  inspection of a repository's units; publishing units with their positions and
  retracting them; the lineage facts in the global index; the units digest of
<!-- planned-change:system-bootstrap-and-on-demand-general -->
  the eval fingerprint (recording no active always-on unit when `general` sets
  `off` or a source is out of its owning position's scope); the uncompressed
<!-- change:system-bootstrap-and-on-demand-general -->
  the eval fingerprint (recording no active always-on unit when `system` sets
  `off` or a source is out of its owning position's scope); the uncompressed
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
  copies of the global agent files.
- **Does not own** — hosting or validating the `compression` key on position
  `index.yaml` files, the current-contract lens, the `@config` grammar, the
  reference forms, the read pipeline (including its offline `@config`
  evaluation mode), or `instrukt docs get --domain <x>` orchestration and
  terminal presentation (docs); offline defaults-only project-layer
  configuration construction (configuration); a unit's text, its notation and
  whether it keeps its source's rules (the agent that writes it, under the
  general doctrine's notation and procedure); when units are written and
  committed (the authoring agent in its change and the repository's maintainers).
- **Published contracts** — the published compression-scope vocabulary
  (consumed by docs for position-index parsing and validation, and reflected
  into the position-index editor schemas publication generates from docs'
  position-index types); `docs/_compressed/` and a unit's frontmatter,
  `source_sha256` and `model`; the home-side domain-read compressed-unit
  resolution contract consumed by `docs` (`instrukt docs get --domain <x>`),
  returning each baseline source's held unit body or prose fallback, whether a
  unit was held together with publication's legend when holding units, and
  structured non-fatal home unit findings; `instrukt docs units [--json]
  [--target <slug>]`, which reads the checkout it runs in, with that todo's
  pending documentation applied when a slug is given (applying the active lens
  to `baseline`, `listed`, and `everything` selection), and writes nothing,
  exiting 0 when there is nothing to compress, 3 when it names only stale,
  missing or orphaned units, and 1 when it names a finding; `instrukt docs
  budget [--json] [--target <slug>]`, read-only, repository-local, untraced
  (`docs-read`), with that todo's pending documentation applied when a slug is
  given,
  reading the checkout working tree alone with configuration's offline
  defaults-only project-layer view and docs' offline read-pipeline mode and
  writing nothing, accumulating every finding and measuring every valid capped
  runtime entrypoint, exiting 0 when every checked capped runtime entrypoint
  fits within its cap (or none apply) and no finding is reported, and 1 on any
  finding or cap overrun; the lineage facts of the global index; the prose and
  units digests beside each recorded fingerprint; the uncompressed copies under
  the home's `rendered/`.
- **Allowed dependencies** — docs, as customer, also for a source's
  current-contract body, its `@config` directives, its reference forms, and
  compressed-unit body rendering through docs' read pipeline across read-time,
  publication-time, committed, and offline evaluation
  (`project/instrukt/spec/domain/docs`); configuration, as customer, for the
  offline project-layer configuration view consumed by `instrukt docs budget`
  (`project/instrukt/spec/domain/configuration`).

## Canonical fields

### Standalone skill publication model

Publication selects enabled skill bodies from one repository view. The CI
company-skill selection uses committed company identity, requires a valid
non-symlinked committed `company.yaml` read through configuration's offline
capability-projection contract, and always includes the explicit company-base
release value followed by company-project selection and the shared computed
Company Capabilities section (`project/instrukt/spec/feature/publication/company-plugin`).
Domain selection consumes docs' single typed skill field. Normal source inputs
come through the source owner's admitted-inventory contract; this consumer adds
<!-- planned-change:system-bootstrap-and-on-demand-general -->
no source filter or independent company-base export. General and non-company
project positions contribute no skill. A present opted-out ordinary domain
<!-- change:system-bootstrap-and-on-demand-general -->
no source filter or independent company-base export. System and non-company
project positions contribute no skill. A present opted-out ordinary domain
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
contributes its owned output cleanup, not standalone body admission.

Each enabled body passes through docs' standalone admission interface, then one
shared assembly pipeline. Company/domain presentation is a closed choice of
metadata, namespace and compression policy, not of parser or admission rules
(`project/instrukt/spec/feature/publication/domain-plugin`).

#### Final representations

Publication consumes compression's per-source decisions through its existing
unit contract: owning position, canonical source bytes and source-owned unit
inventory
(`project/instrukt/spec/feature/publication/compressed-units`).
For the CI company skill, the company project's off decision applies to both
skill layers before unit selection.
Otherwise each source's eligibility/state decides its representation.
Domain skill representation is always prose.

One full-prose map is built from the entire admitted selection and final
representations. Canonical identities, including project slug, are its keys;
owning source layers determine destination namespaces. Root and reference
locations follow
`project/instrukt/spec/feature/publication/domain-plugin`.
Duplicate destinations or identities are planning findings, not overwrites.
Every destination names a file in the same plan. Baseline prose resolves to the
main file; compressed baseline and on-demand sources resolve to their one
packaged full-prose file. Packaging on-demand prerequisites promotes no baseline.

Structured slot transformation, listed/triggered links, navigation rows and
compressed-source prose pointers all consume this map. Inline prose is unchanged.

#### Authored reading material

Publication embeds the reading asset defined by
`project/instrukt/spec/feature/publication/domain-plugin` as release data,
reading its named Navigation and Notation regions. Missing, duplicate or
unreadable regions are source findings. Code supplies labels, escaped identity
values, location rows and serialization, with no instructional-prose fallback.
Company metadata substitution follows the source API's declared slot contract
and configuration's committed identity; it is no general template engine.

The final assembler emits Navigation once with that output's actual available
identity/location data. It emits Notation once before the first actual unit
only when that output contains a unit. The CI company skill uses its complete
source-qualified packaged map. Normal local entrypoints use ordinary project
source/retrieval locations for company-owned project knowledge only.
The generic framing asset is not company-base content.
Output adapters borrow no absent skill file or embedded-base location.

#### Plan, compare and apply

A repository-scoped plan assesses every enabled body, cleanup target, committed
metadata input, catalog and owned output tree before mutation. Its reader records
links without traversing them; a link at, above or inside any source, metadata,
catalog, output or cleanup boundary is a finding. Release-asset embedding uses
the same no-link source boundary. A finding in any body prevents application of
the whole skill plan.

Catalog comparison and content-change versioning reuse
`project/instrukt/spec/feature/publication/company-plugin`.
Content comparison precedes version decisions. All managed entries are merged in
one catalog value, preserving unmanaged entries, fields and order. No catalog
is created when no skill renders and none exists. Cleanup targets only a present
opted-out domain's owned folder and entry, not deleted domains or unrelated files.

Render applies a finding-free plan. Check compares without writing. Validate
reports source/admission/metadata/version/confinement findings without requiring
output equality. One hidden CI command exposes those modes and stages or commits
nothing. Local generation, hooks and integration invoke entrypoint rendering only.

Source/destination findings are established before writes. Application reuses
per-file atomic writes; a later I/O failure reports completed effects and fails.
There is no cross-file transaction guarantee. A rerun captures actual repository
and catalog state and recomputes the plan.

#### External format boundary

The output adapter validates skill names/descriptions against the Agent Skills
and Claude formats referenced by
`project/instrukt/spec/feature/publication/domain-plugin`.
The parsed skill name matches its destination folder; malformed values are
findings, never silently renamed or truncated. YAML and catalog JSON use their
existing serializers. Unmanaged plugin manifests/components remain governed by
the vendor's loading rules; a root catalog entry confers no content isolation
from other root components.

The hidden command is `instrukt docs skills` with mutually exclusive check
and validate modes and render as its default mode. It uses the existing
repository-local rendering's docs-write action and existing object/assignment
admission in every mode. Hiding it from general help changes no role grant. CI invokes it with its pinned renderer; the command
does not derive CI writer authority from environment variables or act as an App.

#### State and lifetime

Authored sources, indexes, release assets and committed identity are
authoritative git data changed by their owners' reviewed commits. Existing
catalog version series and unmanaged fields are repository-owned authoritative
state; publication updates only its managed projection and patch component.
Deleting the catalog loses version continuity or unmanaged intent.

Skill text, managed catalog fields and published copies are derived outputs,
rebuilt from the named source/release plus existing catalog state. Selection,
maps, findings and plans are transient within one invocation. No new registry,
database, past-writes manifest or source-version store is created. CI serializes
repository output writers through job concurrency and ordinary non-force git
push; a changed branch requires a fresh source view and recomputation.
### Aggregates

#### Company-base source (release value)

- **Source of truth:** the authored `docs/domain/company-base/` position in
  instrukt, with its ordinary index, optional position schema and associated
  units under `docs/_compressed/domain/company-base/`. The content and
  loading contract is
  `project/instrukt/spec/feature/publication/company-plugin`.
- **Contained values:** the source files keyed by repository-relative path;
  their ordinary canonical snippet identities; the raw index and its parsed
  docs-owned domain-index value; optional schema and unit bytes; authored
  company usage metadata; and release identity with a digest of the complete
  supplied path-and-byte inventory. This bundle digest identifies the bundle,
  not a verdict on a compressed unit's currency.
- **Published interface:** publication exposes one read-only
  `CompanyBaseSource` independently of company classification, rendering and
  generation. Its source files use docs-owned `SourceFile` values, consumed
  by the ordinary `Corpus::from_sources` reader without a published home;
  its parsed index uses docs-owned `DomainIndex`. The interface
  supplies no baseline promotion, destination paths, final location map,
  reference admission verdict or output mutation; those remain rendering
  decisions under this context's consumer contracts.
- **Identity:** the instrukt release identity and content digest. Canonical
  source paths and snippet identities survive embedding. The base index
  declares `skill: false`; this is its independent export selection input,
  distinct from the mandatory company inclusion contracted by
  `project/instrukt/spec/feature/publication/company-plugin`.
- **Lifecycle:** build data compiled from the release checkout and held in
  the binary. It is replaced only with the rendering binary. It is read
  without an instrukt checkout, a published home, network access or a mutable
  on-disk extraction. No separate source-version store or publication claim
  is created for this release value.
- **Consumer boundary:** the base is an input to CI company-skill publication
  only. Its ordinary source format does not admit it to normal documentation
  publication or agent baselines. Its canonical files and associated units
  remain complete release inputs.
- **Admission:** the compiler's complete canonical-file inventory and ordinary
  documentation validation at build and CI admit the immutable release
  assets. The source interface accepts no caller-supplied corpus and performs
  no full per-query documentation validation or home extraction.
- **Failures:** missing or unreadable required assets, or a failure of the
  ordinary typed index/schema or usage-metadata decoding needed to construct
  the source value, is an error naming its canonical source. The consumer
  receives no partial base and no instructional fallback. Final declared-body
  and reference admission remain the publication consumer's contract.

##### Company-only source admission

Ordinary publication admits its source inventory before constructing positions,
corpora, index contributions or renderer inputs. The company-base source and
its associated unit tree are outside that inventory: they produce no ordinary
position claim, published files, global index entry, domain advertisement,
baseline instruction or ordinary reading body. The same admission governs the
checkout budget check's raw reads, source errors, links, reserved-folder checks,
position indexes and renderer inputs; excluding the final line alone is not
source admission. Shared ancestors and every other ordinary position retain
their existing structural and confinement checks.

The release source identity decides this boundary. A domain's `skill` input
decides only independent skill export; it neither hides ordinary domains nor
supplies this company-only admission decision. Source taxonomy validation and
canonical build admission can inspect the authored base without publishing or
advertising it. Company-skill composition consumes the complete explicit release
value through its consumer contract, independently of the ordinary inventory.

##### Authored company usage metadata

The base carries `plugin_description` and `skill_description` as typed authored
text values in `docs/domain/company-base/_publication/company.yaml`. Their declared
identity slot is `{{company_name}}`, supplied by configuration's committed
company identity.
Substitution is confined to these declared metadata values. The source API
returns the text and the slot contract; a consumer supplies identity
data and serializes its output format. Description wording has no Rust copy.
The metadata is not a snippet, index entry or additional knowledge layer.

Metadata decoding is structural and reads no company or machine
configuration. Source loading does not call a renderer, select a company,
write output or install the base into a home.

The release source's index is read through docs' ordinary domain-index
model, including the field admission in
`project/instrukt/spec/domain/docs`. The source supplier does not implement
independent domain export or the final company composition. The authored
generic navigation and notation assets have the separate publication
consumer contract; they are not company-base content.

#### Global index (aggregate)

- **Root:** the home's global index.
- **Contains:** index entries (id, description, position, owner, published-file
  location, source checkout provenance, pending ownership and lineage facts).
- **Invariants:**
  - An id appears at most once.
  - Every entry names exactly one owner.
  - A published position's entries all have the position's owner.
  - A patch by one project changes only entries that project owns.
  - A delivered entry carries its source digest, computed from the bytes
    its owner's sync published; a pending entry carries none. An entry
    carries the unit's two facts exactly when its owner's sync published a
    unit for its snippet. These are raw facts of the published bytes: no
    rendering's finding, configured runtime or later read changes them.
  - The index is at schema version 3. Every loader, the one sync and
    validation use and the one reads use, brings an index of version 2
    forward before anything reads its entries, and drops no entry in doing
    so: each delivered entry gains its source digest from the file it names
    under the home's published tree, read through no symbolic link, and no
    entry gains unit facts. An entry whose published file cannot be read so
    keeps every other field, carries no source digest, and is named in a
    warning by the loader and in the output of the sync that persists it;
    it gains its digest when its owner's sync next publishes it, the
    invoking project's own entries being replaced by that sync's patch.
    Publication persists version 3 under its owner lock at its next write;
    domain code reads only version 3.
- **Identifier:** one per home.
- **Lifecycle:** created by the first sync on a computer; patched by every
  sync that publishes; re-created from the projects if the home is deleted.

#### Project publication (aggregate)

- **Root:** the published part of one project, identified by its slug.
- **Contains:** its published positions with their claims; the project's
  entries in the global index; its published commit and checkout path.
- **Invariants:**
  - Its publication outputs were produced from one commit: the published
    commit.
  - Its state records the project's checkout path beside that commit.
  - Each position it publishes is claimed by it alone on this computer.
  - A sync that is refused or fails leaves the previous publication readable
    and records no commit.
  - Nothing the project published before and no longer owns remains.
  - A company repository's project position uses the same owner-scoped
    publication transaction and identity as other projects. Embedded base
    consumption creates no additional project claim.
- **Identifier:** the project slug from the project's `instrukt.yaml`.
- **Lifecycle:** created by the project's first sync; replaced by each sync
  whose main differs from the published commit.

#### Global agent files (aggregate)

- **Root:** the set of user-scope instruction files of the configured agent
  runtimes.
- **Contains:** one rendered file per configured agent runtime that has a
  user-scope file, per home its instances run with; one uncompressed copy per
  such runtime in the home; one entrypoint-loading key per agent runtime that
  needs one. Nothing records which files were written.
- **Invariants:**
<!-- planned-change:system-bootstrap-and-on-demand-general -->
  - Written only by the sync of the project that owns `docs/general/`.
  - Written whole by every sync that publishes them, whatever the destination
    held; never removed. An uncompressed copy is written whole with its
    runtime's file and is never removed either.
  - When `docs/general/index.yaml` sets `compression: off`, every global file
    holds every source in prose with no legend. Otherwise, a file holds a unit
    only while the source is an in-scope source of its owning position
    (evaluated from the in-flight committed `index.yaml` and corpus for
    positions owned by the syncing project, and from each foreign owning
    position's symlink-confined published home `index.yaml`, where confinement,
    read, or parse failures refuse rather than defaulting to absent), the unit
    is current, and it has no finding; otherwise it holds that source's prose,
    and the sync reports every finding.
  - A file that holds a unit names, before its first section, where its
    uncompressed copy stands and how to read a named snippet in full.
  - A settings merge changes the entrypoint-loading key and no other key.
  - Targets only the agent runtimes the selected runtime reports as
    configured; when it cannot be asked, nothing in the set changes.
- **Identifier:** one per computer.
- **Lifecycle:** written by the `docs/general/` owner's sync; replaced on its
  next sync that publishes; left where it is when its runtime is no longer
  configured or that project stops publishing `docs/general/`.
<!-- change:system-bootstrap-and-on-demand-general -->
  - Written only by the sync of the project that owns `docs/system/`.
  - Written whole by every sync that publishes them, whatever the destination
    held; never removed. An uncompressed copy is written whole with its
    runtime's file and is never removed either.
  - When `docs/system/index.yaml` sets `compression: off`, every global file
    holds every source in prose with no legend. Otherwise, a file holds a unit
    only while the source is an in-scope source of its owning position
    (evaluated from the in-flight committed `index.yaml` and corpus for
    positions owned by the syncing project, and from each foreign owning
    position's symlink-confined published home `index.yaml`, where confinement,
    read, or parse failures refuse rather than defaulting to absent), the unit
    is current, and it has no finding; otherwise it holds that source's prose,
    and the sync reports every finding.
  - A file that holds a unit names, before its first section, where its
    uncompressed copy stands and how to read a named snippet in full.
  - A settings merge changes the entrypoint-loading key and no other key.
  - Targets only the agent runtimes the selected runtime reports as
    configured; when it cannot be asked, nothing in the set changes.
- **Identifier:** one per computer.
- **Lifecycle:** written by the `docs/system/` owner's sync; replaced on its
  next sync that publishes; left where it is when its runtime is no longer
  configured or that project stops publishing `docs/system/`.
<!-- /planned-change:system-bootstrap-and-on-demand-general -->

#### Committed entrypoint (aggregate)

- **Root:** the one `AGENTS.md` at the root of a project's repository or a
  company home.
- **Contains:** the rendered file, its generated line and the entry index it
  is rendered from.
- **Invariants:**
  - A function of the repository's committed content, its units included,
    and the rendering instrukt release: nothing published on the computer, no
    configuration layer and no environment enters it.
  - Changes only in a commit, or in the working tree through
    `instrukt docs render`; no sync, checkout, start or tick writes it.
  - Written over whatever the file holds; removed, when its entry index no
    longer exists, only while it is instrukt's rendering.
  - At most one per repository, at its root; a rendering of instrukt's below
    the root is removed.
  - A company home's rendering pairs its company-owned ordinary project
    knowledge selected by its project index with the shared computed Company
    Capabilities projection read offline from committed `company.yaml`
    (`project/instrukt/spec/feature/publication/company-plugin`). A source
    finding or any `company.yaml` finding (including absence, invalid schema,
    or symbolic link) preserves its previous root entrypoint.
  - It has no published commit, no claim and no index entry, and belongs to
    no project's published part.
- **Identifier:** the file's path in its repository or home.
- **Lifecycle:** rendered and staged by the `pre-commit` section at each
  commit, or written by `instrukt docs render`, including a repository's CI
  workflow; removed with its entry index
  (`project/instrukt/spec/feature/publication/agent-entrypoints`).

#### Published skills and catalog (aggregate)

- **Root:** one repository's owned skill outputs and shared catalog.
- **Contains:** each managed skill's main/reference files, its catalog entry,
  existing version state, and the unmanaged catalog values that publication
  preserves.
- **Invariants:** the standalone publication model above and the external
  contracts in `project/instrukt/spec/feature/publication/domain-plugin`
  and `project/instrukt/spec/feature/publication/company-plugin`.
- **Identifier:** repository plus canonical skill name. Duplicate body names
  are findings before comparison or mutation.
- **Lifecycle:** CI plans and applies output changes from the captured view.
  Opt-out cleanup acts only on present domain positions. No home sync, local
  generation or integrator writes these outputs.
#### Compressed units of a repository (aggregate)

- **Root:** the place for units of one repository, `docs/_compressed/`.
- **Contains:** one unit per source path, each with its declared source
  digest, its declared model and its body.
- **Invariants:**
  - instrukt never writes, moves or removes a unit; every unit is the
    repository's own content, committed like its sources.
  - A unit is read from the place for units alone, and never through a
    symbolic link at, above or inside it.
  - A unit's state depends on the repository's content and each position's
    `index.yaml` `compression` scope alone, the same on every computer, in
    every view of it a rendering reads: the commit a sync publishes, the staged
    index the `pre-commit` section renders, and the working tree `instrukt docs
    render`, `instrukt docs units`, and `instrukt docs budget` read.
  - Only a current, in-scope unit with no finding stands in for its source, and
    only when the rendered documentation position does not set `compression:
    off` and the source belongs to its owning position's compression scope
    (enforced from each owning position's `index.yaml` in checkout views,
    in-flight committed state for owned positions during `sync`, and
    symlink-confined published home `index.yaml` for foreign and home reads,
    where confinement, read, or parse failures error explicitly rather than
    defaulting to absent); an orphaned unit is never rendered. The findings and
    what each reader does with them are listed below.
- **Identifier:** the source's path relative to `docs/`.
- **Lifecycle:** written and renewed by the authoring agent in a change that
  alters the source (or a dedicated maintenance renewal change) and committed;
  published by the owning project's sync with the position its source
  belongs to, and retracted with it; orphaned units are never rendered and
  are removed by whoever maintains the repository.

##### Unit findings

Each finding names the unit, or the folder or link it concerns. Content
findings are established from the bytes of a repository or of the home
alone, before anything is resolved; the first three (`unreadable`, `link`,
`reserved folder`) apply to every file or path in the place for units
(in-scope or out-of-scope — a file carrying a unit finding is reported solely
as a finding and does not stand in `current`, `stale`, `missing`, or
`orphaned`), and the next three (`forbidden directive`, `configured values`,
`references`) apply to every unit whose source exists in the repository view
and whose declared source digest equals its source's delivered prose (in-scope
or out-of-scope, including `listed` and `everything` units). A rendering-rule
finding is established by one rendering:

| Finding | Kind | When |
| --- | --- | --- |
| unreadable | content | the unit is not valid UTF-8, its frontmatter is not a mapping, carries a key other than `source_sha256` and `model`, or lacks either or holds a malformed one, or it cannot be read for any reason but absence |
| link | content | a symbolic link at, above or inside the place the unit is read from: `docs/_compressed/` in a repository, a position's `_compressed/` in the home |
| reserved folder | content | a position holds a folder named `_compressed` |
| forbidden directive | content | the unit carries `@exec` or `@include` |
| configured values | content | the unit's `@config` directives, as a multiset of paths, differ from its source's |
| references | content | the unit carries a structured documentation reference its source does not, under the docs-owned reference grammar (`project/instrukt/spec/domain/docs`); company identity supplies no separate inline-reference scanner |
| rendering rule | rendering | the unit, as that rendering holds it, breaks a rule the rendering applies to its source: in a company's knowledge, the standalone and visibility rules; in a global agent file, a reference left for an agent program |

What each reader does with a finding:

| Reader | Outcome |
| --- | --- |
| `instrukt docs units` | reports every finding it can establish across the checkout's `docs/_compressed/` tree (and reserved folders in positions) and exits 1; a file with a unit finding is reported as a finding rather than in `current`, `stale`, `missing`, or `orphaned` |
| the committed `AGENTS.md`, a project's or a company's, and the company plugin | when a project's `docs/project/index.yaml` sets `compression: off`, holds every source in prose with no legend; otherwise a finding on a unit of an in-scope source the rendering holds in full is a finding of the rendering, handled as a finding of that source: the file is left as it is and the check fails |
| the sync of the project that publishes the unit's position | a content finding on a unit of a position it publishes refuses the sync with its findings, and the previous publication stays (`project/instrukt/spec/feature/publication/docs-repositories`) |
<!-- planned-change:system-bootstrap-and-on-demand-general -->
| a global agent file, rendered by the sync of the `docs/general/` owner | when `docs/general/index.yaml` sets `compression: off`, holds every source in prose with no legend; otherwise, for every source in its owning position's compression scope (evaluated from in-flight committed state for owned positions and symlink-confined published home `index.yaml` for foreign positions, where confinement, read, or parse errors fail the sync), a rendering-rule finding on any unit (reporting every kept reference on that unit), and an unreadable or link finding on a unit read from the home, never fails the sync: the file holds that source's prose in the unit's place and the sync reports every finding (`project/instrukt/spec/feature/publication/project-publication`, `project/instrukt/spec/feature/publication/agent-entrypoints`); a unit that is absent is missing, not a finding, and an out-of-scope (orphaned) file is not read |
| `instrukt docs get --domain <x>` (through publication's domain-read unit contract) | when the rendered domain sets `compression: off` or a source is outside its owning position's compression scope, holds prose with no unit read and no finding (an unreadable, symlinked, or invalid published `index.yaml` for the rendered or owning position fails the read explicitly rather than defaulting to absent); otherwise an `unreadable` or `link` finding on a unit read from the home holds that source in its published prose and returns the structured finding for `docs` to surface without failing the read, matching global agent files (`forbidden directive`, `configured values`, and `references` are refused by `sync` before publication; if present on an altered home unit, the unit is never held and falls back to published prose with the structured finding returned; `rendering rule` does not apply to domain reads; missing or stale units hold published prose with no finding) |
| `instrukt docs budget` | fails closed without prose fallback and accumulates every finding across all evaluated positions, snippets, units, and capped runtimes: any symlink (tracked or git-ignored) at, above, or inside checkout `instrukt.yaml`, `docs/`, `docs/general/`, `docs/domain/`, each `docs/domain/<x>/`, position `index.yaml` files, evaluated snippets, or evaluated `docs/_compressed/` paths (a symlink at `docs/` or `docs/general/` fails rather than treating `docs/general/` as absent); absent `docs/general/index.yaml` when `docs/general/` exists (absent `docs/domain/<x>/index.yaml` omits that domain from global files, matching `sync`); unparseable or invalid `docs/general/index.yaml` or `docs/domain/<x>/index.yaml`; missing, pending, or external/cross-position required reads in `docs/general/` (never degraded to reference stubs); configuration-construction refusals returned under `project/instrukt/spec/domain/configuration`; reserved `_compressed` folders in evaluated positions; unsupported directives (`@exec`, `@include`) in evaluated sources; offline evaluation refusals returned under `project/instrukt/spec/domain/docs`; and every unit finding (content and every kept-reference rendering-rule finding) on evaluated global-file units. Checkout position indexing is independent of project-layer presence or project identity. Measures every capped runtime whose rendering has zero findings (emitting no misleading prose-fallback measurement for a runtime with findings) and exits 1 when any finding or cap overrun is reported. Stale and missing units are non-findings and render in prose for size measurement. When `docs/general/index.yaml` sets `compression: off`, global files hold no units and no `_compressed/` units are evaluated |
| the eval fingerprint | from the home's published bytes alone (with symlink-confined reads of `~/.instrukt/docs/<pos>/index.yaml` that fail explicitly on confinement, read, or parse error): when `docs/general/index.yaml` sets `compression: off`, or an always-on source is outside its owning position's compression scope, records no active unit regardless of files on disk; otherwise a unit that is unreadable or behind a link counts as no unit, and every sync that computes the fingerprint reports it, naming the unit and the finding; no rendering-rule finding enters the fingerprint |
<!-- change:system-bootstrap-and-on-demand-general -->
| a global agent file, rendered by the sync of the `docs/system/` owner | when `docs/system/index.yaml` sets `compression: off`, holds every source in prose with no legend; otherwise, for every source in its owning position's compression scope (evaluated from in-flight committed state for owned positions and symlink-confined published home `index.yaml` for foreign positions, where confinement, read, or parse errors fail the sync), a rendering-rule finding on any unit (reporting every kept reference on that unit), and an unreadable or link finding on a unit read from the home, never fails the sync: the file holds that source's prose in the unit's place and the sync reports every finding (`project/instrukt/spec/feature/publication/project-publication`, `project/instrukt/spec/feature/publication/agent-entrypoints`); a unit that is absent is missing, not a finding, and an out-of-scope (orphaned) file is not read |
| `instrukt docs get --domain <x>` (through publication's domain-read unit contract) | when the rendered domain sets `compression: off` or a source is outside its owning position's compression scope, holds prose with no unit read and no finding (an unreadable, symlinked, or invalid published `index.yaml` for the rendered or owning position fails the read explicitly rather than defaulting to absent); otherwise an `unreadable` or `link` finding on a unit read from the home holds that source in its published prose and returns the structured finding for `docs` to surface without failing the read, matching global agent files (`forbidden directive`, `configured values`, and `references` are refused by `sync` before publication; if present on an altered home unit, the unit is never held and falls back to published prose with the structured finding returned; `rendering rule` does not apply to domain reads; missing or stale units hold published prose with no finding) |
| `instrukt docs budget` | fails closed without prose fallback and accumulates every finding across all evaluated positions, snippets, units, and capped runtimes: any symlink (tracked or git-ignored) at, above, or inside checkout `instrukt.yaml`, `docs/`, `docs/system/`, `docs/domain/`, each `docs/domain/<x>/`, position `index.yaml` files, evaluated snippets, or evaluated `docs/_compressed/` paths (a symlink at `docs/` or `docs/system/` fails rather than treating `docs/system/` as absent); absent `docs/system/index.yaml` when `docs/system/` exists (absent `docs/domain/<x>/index.yaml` omits that domain from global files, matching `sync`); unparseable or invalid `docs/system/index.yaml` or `docs/domain/<x>/index.yaml`; missing, pending, or external/cross-position required reads in `docs/system/` (never degraded to reference stubs); configuration-construction refusals returned under `project/instrukt/spec/domain/configuration`; reserved `_compressed` folders in evaluated positions; unsupported directives (`@exec`, `@include`) in evaluated sources; offline evaluation refusals returned under `project/instrukt/spec/domain/docs`; and every unit finding (content and every kept-reference rendering-rule finding) on evaluated global-file units. Checkout position indexing is independent of project-layer presence or project identity. Measures every capped runtime whose rendering has zero findings (emitting no misleading prose-fallback measurement for a runtime with findings) and exits 1 when any finding or cap overrun is reported. Stale and missing units are non-findings and render in prose for size measurement. When `docs/system/index.yaml` sets `compression: off`, global files hold no units and no `_compressed/` units are evaluated |
| the eval fingerprint | from the home's published bytes alone (with symlink-confined reads of `~/.instrukt/docs/<pos>/index.yaml` that fail explicitly on confinement, read, or parse error): when `docs/system/index.yaml` sets `compression: off`, or an always-on source is outside its owning position's compression scope, records no active unit regardless of files on disk; otherwise a unit that is unreadable or behind a link counts as no unit, and every sync that computes the fingerprint reports it, naming the unit and the finding; no rendering-rule finding enters the fingerprint |
<!-- /planned-change:system-bootstrap-and-on-demand-general -->

### Ordinary company consumers

Company-owned project sources use ordinary validation, copying, index-patching,
discovery, reads and local entrypoint contracts. These consumers receive only
normal admitted source inputs through the release-source owner's inventory
contract. Company-base contributes no normal baseline, advertisement, discovery
or local read address. This consumer defines no second source inclusion predicate.

Local entrypoints render the company-project selection, using ordinary
compression controls, read-time/committed-value rules and local prose locations.
Local unit inspection covers company-owned ordinary sources only. The CI
company skill separately composes the explicit release-base and project inputs
through the docs-owned skill verdict and packaged full-prose map. The same docs
model serves both surfaces without making their selected bodies identical.

Publication supplies ordinary company knowledge-source classification to
company proposals: company-owned taxonomy sources, project index and optional
schema. The company owner separately admits its explicit root rendered
entrypoint. The classifier is source-format data, not role/path permission
policy; proposal authority remains `project/instrukt/spec/domain/company`.

Source loading, entrypoints, units, validation, committed project publication,
generation and candidate reproduction use the ordinary company model; no
company-only parser, selection or passage path exists. Publication has no local
base reader or fallback. Per-target source findings preserve existing committed/generated/
published outputs under their ordinary owner contracts.
### Domain events emitted

None. A sync's outcome is its exit status, its output and the state it
records.

### Domain events consumed

None. A sync starts when a developer, an agent or a repository hook section
runs it.

## Event subjects and origins

This context emits no events.

## Use cases

- **domain-plugin** — `project/instrukt/spec/feature/publication/domain-plugin` — an operator publishes selected domain knowledge as a standalone skill with generic configured text and manages its catalog entry and opt-out cleanup alongside other skills.
- **project-publication** — `project/instrukt/spec/feature/publication/project-publication` — a project's committed positions reach the agents on this computer, side by side with other projects' docs, without either taking the other's.
<!-- planned-change:system-bootstrap-and-on-demand-general -->
- **agent-entrypoints** — `project/instrukt/spec/feature/publication/agent-entrypoints` — a repository's committed `AGENTS.md` gives any agent that checks it out what the project selected, a company home's gives the company's own knowledge, and the `docs/general/` owner gives every configured agent runtime a rendered global file, written whole over whatever the destination held.
<!-- change:system-bootstrap-and-on-demand-general -->
- **agent-entrypoints** — `project/instrukt/spec/feature/publication/agent-entrypoints` — a repository's committed `AGENTS.md` gives any agent that checks it out what the project selected, a company home's gives the company's own knowledge, and the `docs/system/` owner gives every configured agent runtime a rendered global file, written whole over whatever the destination held.
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
- **eval-fingerprint** — `project/instrukt/spec/feature/publication/eval-fingerprint` — every publishing sync leaves a digest of the evaluated doctrine for stamps to carry.
- **editor-schemas** — `project/instrukt/spec/feature/publication/editor-schemas` — a developer's editor checks instrukt's YAML files against the rules the installed instrukt validates with.
- **docs-repositories** — `project/instrukt/spec/feature/publication/docs-repositories` — a computer takes its doctrine from adopted docs repositories, which anyone may fork or replace; instrukt enforces their format and never depends on their wording.
- **instrukt-status** — `project/instrukt/spec/feature/publication/instrukt-status` — an agent or developer learns in one read where this computer and repository stand with instrukt before changing anything.
- **company-plugin** — `project/instrukt/spec/feature/publication/company-plugin` — people and agents who work for a company through Claude without a checkout receive the company's knowledge as a plugin whose version is raised exactly when its rendering changes.

- **compressed-units** — `project/instrukt/spec/feature/publication/compressed-units` — every agent starts with the whole selection its entrypoint makes, compressed, while a prose change reaches agents at once and a repository's automation learns offline exactly which units to renew.

## Governing designs and decisions

- **`project/instrukt/design/architecture/overview`** — the publish
  flow, the home layout, and the invariant that each project publishes only
  its own part from committed state.

## Context map position

- **docs** — Customer / Supplier, both ways. Docs supplies ordinary source
  models and standalone admission; publication supplies committed published
  positions/indexes and source values. Company identity changes neither docs'
  ownership nor ordinary project retrieval.
- **configuration** — Customer / Supplier. Configuration supplies the project
  slug, the runtime choice and the check, made before publication, that the
  machine's documents are current.
- **configuration** (company identity and capabilities) — Customer / Supplier.
  Configuration supplies the company identity a company repository's committed
  project layer declares and the strictly non-secret offline Company
  Capabilities projection decoded from the same tree's committed `company.yaml`
  (with zero machine-local, `agents.yaml`, or `secrets.env` reads), each with
  its findings.
- **workflow** (review coverage) — Customer / Supplier. Publication supplies
  its one operation rendering a tree's agent material, from which workflow
  reproduces a candidate's rendering commit.
- **repository** — Customer / Supplier. Repository's hook sections run
  `instrukt sync`; publication decides what a run does. Publication supplies
  `instrukt init` the ownership record its claims report reads, the published
  `sdlc` schema it copies, and the editor-schema operation it invokes.
- **work** — Customer / Supplier. Publication supplies the current fingerprint
  and its per-published-commit association; stamp behavior belongs to
  `project/instrukt/spec/domain/work`.
- **work (evaluation report)** — Customer / Supplier. Publication supplies the
  projects a home publishes and their checkout paths from its existing state,
  read by the evaluation report (`project/instrukt/spec/feature/work/eval-report`).
- **runtime** — Customer / Supplier. The selected runtime's adapter supplies
  the configured agent runtimes and their homes the global agent files are
  written for, through an interface core declares and the CLI wires
  (`project/instrukt/spec/domain/runtime`).
- **runner** — Customer / Supplier, both ways. Publication supplies project
  checkout paths beside published commits in its existing state
  (`project/instrukt/spec/domain/runner`); runner supplies both the local-only,
  lock-free home backup standing query (`HomeBackupStanding`) and the
  local-only, lock-free self-update standing query (`SelfUpdateStanding`)
  rendered verbatim in `instrukt status`'s additive `backup` and `self_update`
  sections (reporting unreadable-state `(path, reason)` errors in each
  section's `errors` list and exiting non-zero without failing sibling sections
  or adding status-side judgment), each through an interface core declares and
  the CLI wires (`project/instrukt/spec/feature/publication/instrukt-status`).
  `instrukt status`'s `instrukt` section reports core's canonical compiled
  `BUILD_VERSION` (`project/instrukt/design/architecture/overview`).
- **Workflow** — Customer / Supplier. Publication supplies definitions, roles,
  actions and templates from `docs/domain/<x>/workflow/` to
  `~/.instrukt/docs/<x>/workflow/`. The engine selects the domain with
  project key `workflow.domain` (default `sdlc`); these files have no snippet
  index entries.

- **distribution** — Published language. `instrukt status` is the state the
  instrukt cockpit skill reads on every visit
  (`project/instrukt/spec/domain/distribution`).
- **Claude's plugin formats** — Conformist. The company plugin, its skill
  and its catalog entry follow Claude's plugin, skill and plugin catalog
  formats as their vendor states them
  (`project/instrukt/spec/feature/publication/company-plugin`). instrukt
  writes files in those formats and runs no Claude program.

For compressed units, the docs relationship runs both ways: docs supplies
publication a source's current-contract body, its `@config` directives, its
reference forms, and compressed-unit body rendering
(`project/instrukt/spec/domain/docs`); publication supplies docs its
published compression-scope vocabulary (Published language) for position-index
parsing and validation (also reflected into the position-index editor schemas
publication generates from docs' position-index types), and its home-side
domain-read compressed-unit resolution contract (held unit body or prose
fallback, legend indicator and text, and structured non-fatal home unit
findings) for `instrukt docs get --domain <x>`. For `instrukt docs budget`,
configuration supplies publication the offline project-layer configuration
view (`project/instrukt/spec/domain/configuration`). Publication keeps units in
`docs/_compressed/`, which docs' walks skip as they skip every folder whose
name begins with an underscore.

## Known caveats

<!-- planned-change:system-bootstrap-and-on-demand-general -->
- The global agent files are rendered only by the `docs/general/` owner's
  sync. A domain another project publishes, or changes, reaches them at that
  owner's next sync; `instrukt sync` in that project renders them at once.
<!-- change:system-bootstrap-and-on-demand-general -->
- The global agent files are rendered only by the `docs/system/` owner's
  sync. A domain another project publishes, or changes, reaches them at that
  owner's next sync; `instrukt sync` in that project renders them at once.
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
- A sync contributes its result, including a refusal, to hook-run outcome
  reporting owned by
  `project/instrukt/spec/feature/repository/hook-sections`; the
  behind-main warning belongs to `project/instrukt/spec/domain/docs`.
<!-- planned-change:system-bootstrap-and-on-demand-general -->
- There is no backward compatibility for the pre-release layout:
  `docs/global/`, `docs/local/`, `publishes` and per-domain `publisher.yaml`
  are not read.
<!-- change:system-bootstrap-and-on-demand-general -->
- There is no backward compatibility for pre-cutover layouts: `docs/global/`,
  `docs/local/`, `docs/general/` as an always-on position, `publishes`, and
  per-domain `publisher.yaml` are not read. Moving a host published under the
  prior `docs/general/` layout is a one-time ordered manual cutover: install
  the new binary, sync the `docs/system/` owner first, and then sync other
  adopted repositories.
<!-- /planned-change:system-bootstrap-and-on-demand-general -->

## See Also

- [project/instrukt/spec/domain/context-map](context-map.md)
- [project/instrukt/design/architecture/overview](../../design/architecture/overview.md)
