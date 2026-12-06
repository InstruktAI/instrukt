---
description: Company plugin — a company's knowledge reaches people and agents as a standalone plugin listed in its repository's catalog, with content-change versions and read-only checking and validation.
---
# Company Plugin — Spec

## What it is

A company offers its knowledge to people and agents through one skill in its
repository's root catalog. Selection, declared-body assembly and CI-only
publication follow `project/instrukt/spec/feature/publication/domain-plugin`.
This spec owns the company release source and the shared catalog/version
contract. The embedded company base is consumed only by the CI company-skill
operation. Normal company outputs use company-owned project sources and include
no base instructions.
## Canonical fields

### Authored company base

This is a read-only source supply for CI company-skill publication, separate
from the runtime rendering operations below. Its embedded source interface,
complete optional asset inventory and authored metadata home are defined by
`project/instrukt/spec/domain/publication`.

`docs/domain/company-base/` in instrukt is the canonical authored home of
shared company instructions. Its ordinary domain index selects four initial
snippets by their path-derived identities; no overview convention or floating
project spec selects another body.

| Snippet id | Type | Loading |
| --- | --- | --- |
| `company-base/procedure/read-knowledge` | procedure | `expanded` |
| `company-base/procedure/route-work` | procedure | `expanded` |
| `company-base/procedure/maintain-knowledge` | procedure | `listed`, on demand |
| `company-base/spec/authoring-format` | spec | Required read of maintain-knowledge, no separate index entry |

Within that company skill, the index marks only the expanded closures as
baseline knowledge. The
maintenance procedure's activation cue names adding, correcting or retiring
company knowledge. Its listed line makes that work discoverable; carrying it
and its authoring-format
prerequisite does not expand them into the baseline. The read-knowledge and
route-work procedures do not require the maintenance manual.

The base's company-specific content stays strictly on the company side of the
company/platform wall (`general/principle/agent-boundaries`) — naming no
platform internals, host paths, platform CLI tooling, shared doctrine
collections, or platform-administration paths — and is partitioned as follows:

- **Read knowledge.** Orients the reader to company-owned sources under
  `docs/project/` and `docs/project/index.yaml`, grounds answers and action in
  those documents, and scopes knowledge edits to the company's own repository
  while treating separate domain skills as operating knowledge to work by.
- **Route work.** Directs readers to the company's documented live agents,
  services, and messaging channels under their documented access rules. Keeps
  in-scope work direct when this session holds access; hands off across
  responsibility or permission boundaries (or on request) with intent,
  decisions, and evidence, naming the documented receiver and letting go.
  States that reading company knowledge grants no tools, relay authority, or
  software-push authority and forbids imitating another agent.
- **Maintain knowledge.** Gives the self-service branch-and-PR knowledge-change
  workflow to any agent with repository access (connected integration, clone,
  or git worktree): act directly on explicit requests, confirm implicitly
  surfaced facts in plain business language first, edit only `docs/project/`
  and `docs/project/index.yaml` (leaving generated `AGENTS.md`, `skills/`,
  settings, credentials, secrets, and local state untouched), follow automated
  checks and independent review until green, merge through the review path, and
  keep repository mechanics out of replies to non-technical people unless
  asked. Hands over via `company-base/procedure/route-work` when repository
  access is missing.
- **Authoring format.** Supplies the compact, self-contained authoring format
  and quality discipline for `docs/project/` (taxonomy, path-derived ids,
  frontmatter, selection, internal references, single ownership, earning new
  docs, present-tense truth, and staying inside company knowledge), with no
  required read of general or another outside collection. Its source-model
  lineage is `general/spec/snippet-authoring-schema` and
  `general/procedure/doc-snippet-authoring`; these platform citations are not
  dependencies to copy into the published instructions.

Ordinary source admission follows `project/instrukt/spec/domain/publication`;
the base is absent from normal publication and normal baselines. The base
index declares `skill: false` under the ordinary domain-index
field contract (`project/instrukt/spec/feature/docs/position-index`). The base
is not independently offered as a skill. That export selection does not
disable the mandatory company/base composition owned by the publication
consumer.

The release supplies identifiable committed base snippets, index and authored
company usage metadata. The metadata supplies the plugin/catalog description
and skill description, including the cue to use the company's knowledge for
work for or about that company. Committed company identity supplies the name
substituted into this authored wording. The metadata belongs with the shared
source, adds no fifth instructional snippet and changes no position-index
schema. Renderer code owns structural labels, paths, substitution and format
serialization. The source supply contains no Rust-authored instructional
copy or alternate prose fallback; the publication consumer renders the
authored text.

The company's repository owns its project knowledge; the shared instructions
remain instrukt-owned source data. A moving source checkout or arbitrary home
publication is no source of base bytes. The company skeleton, rendering,
validation, publication and proposal admission use the ordinary source model
(`project/instrukt/spec/feature/publication/domain-plugin`). The skeleton
contract is
`project/instrukt/spec/feature/configuration/company-homes`.

Generic document navigation, notation explanations and full-prose reading
instructions belong to the separate publication consumer; they are outside
the company-specific read-knowledge procedure. The compression contract is
`project/instrukt/spec/feature/publication/compressed-units`.

### Company output

The CI company-skill operation consumes the authored company base and committed
company identity described by this spec, together with the company's ordinary
project selection. Normal local entrypoints and knowledge publication do not
include or advertise that base. The shared output and reference-boundary contract is
`project/instrukt/spec/feature/publication/domain-plugin`. The ordinary project
position is the company's one source model. Source-format findings leave the
previous skill and catalog intact.

Company-specific display wording comes from the release source's typed authored
metadata. Substitution and vendor-format admission belong to publication's
adapter. The source contract above remains source-owned; final composition,
source-qualified destinations and authored generic framing belong to the
unified consumer.
### The version

- The manifest's version is three numbers. In a repository whose catalog
  holds no entry for the plugin, the rendering carries instrukt's first
  version.
- Where the catalog holds one, its version is kept when the skill's rendering
  equals what `skills/<key>/` holds, file for file, and its last number is
  raised by one otherwise. instrukt changes only the last number: the first
  two are whatever the entry in the repository holds.
- Rendering twice in a row changes nothing the second time.
- An entry an earlier rendering wrote holds no version; the version of the
  manifest that rendering left at `plugins/<key>/.claude-plugin/plugin.json`
  is the one the entry holds.
- An entry whose version is not three numbers, or that holds none without
  such a manifest of three numbers, is a finding naming it.
- A file git ignores is no part of what `skills/<key>/` holds: it is neither
  compared nor removed.

### Rendering inputs

The unified operation captures repository sources and existing output/catalog
state together with the rendering release's authored assets, under
`project/instrukt/spec/feature/publication/domain-plugin`. Company identity
comes from the committed project layer through configuration. A home, ambient
publication, local settings or source checkout of instrukt supplies no base or
identity fallback.
### The catalog entry

`.claude-plugin/marketplace.json` at the repository's root is the
repository's plugin catalog. A rendering sets the company's plugin's entry in
it, and creates the catalog where the repository holds none, and changes
nothing else in it:

- The entry is the plugin's whole definition, so the repository holds no
  other manifest for it. It names the plugin by the company's key, gives the
  repository's root as its source, in the form Claude's catalog format gives
  the catalog's own repository (See Also), lists `skills/<key>/` as the
  plugin's one skill, and carries the plugin's version, its description and
  the company as its author.
- An entry already listed under that name receives those values and keeps
  every other field it holds; without one, the entry is added after the
  others.
- Every other entry, and every other part of the catalog, keeps its value and
  its place, so one catalog lists the skills of several plugins.
- The catalog is compared by its values, never by its bytes. Where the entry
  already holds those values, the file is left byte for byte, whatever its
  formatting. Where it does not, the catalog is written as one JSON document:
  every member in the order it stood in, indented by two spaces, ending in
  one newline.
- A repository without a catalog receives one named by the company's key,
  with the company as its owner, listing the company's plugin alone. A
  catalog that cannot be read as one is a finding, and is left as it is.

### Rendering, checking and validating

The hidden CI operation exposes the render/check/validate modes of
`project/instrukt/spec/domain/publication`. Render compares all selected bodies
before applying one repository plan; check and validate write nothing.
Local generation, hooks and integration render entrypoints only, and no
public command renders the plugin. Catalog/version semantics above are the
shared owner contract; the renderer stages and commits nothing.
## Use cases

### UC-CP1: An operator gives people who work with Claude the company's own knowledge

```gherkin
Given an operator keeps a company's knowledge as ordinary project snippets in the company's repository, with an index that selects some in full and lists others
And the repository holds a plugin catalog that lists other plugins
When the operator has the company's plugin rendered
Then the repository holds the company's skill at its root, carrying the authored company base and selected company knowledge
And the skill carries each listed document as a file of its own, named in its main file with its description
And nothing the skill names lies outside it
And the catalog lists the company's plugin with that skill, with every other entry as it was
But when a document refers to something outside its declared company body
Then the rendering reports the document and the reference, and no file is changed
```
### UC-CP2: An operator publishes a new version of the company's plugin exactly when its knowledge changed

```gherkin
Given a company's repository holds the plugin rendered from its documents
When the operator has the plugin rendered again and no document changed
Then no file is changed and the plugin's version is as it was
When the operator changes a document and has the plugin rendered
Then the plugin holds the change and its version is one step higher
And rendering it once more changes nothing
```
### UC-CP3: An operator learns before a change merges whether the company's knowledge still renders

```gherkin
Given a company's repository whose plugin was rendered from the documents its default branch holds
And a branch that changes a document without rendering the plugin
When the operator has the branch's documents validated
Then the validation passes although the branch's plugin is behind its documents
And no file is changed
But when the change names a missing declared prerequisite
Then the validation fails naming the source and prerequisite, and no file is changed
```
### UC-CP4: An operator learns whether the plugin the repository holds still matches its documents

```gherkin
Given a company's repository holds the plugin rendered from its documents
When the operator has the plugin checked
Then the check passes and no file is changed
When a document changes and the operator has the plugin checked again
Then the check fails naming each file of the plugin that is behind the documents
And no file is changed
```
## Known caveats

The catalog serves the last successful CI publication until the compatible
released shared workflow runs again. A rendering release can change output
without an authored knowledge change, so the existing content comparison still
determines the patch version. Client installation/update behavior remains the
vendor's. External company-source and workflow adoption follow the upgrade
sequence; this renderer performs no semantic corpus conversion.
## See Also

- [project/instrukt/spec/feature/publication/agent-entrypoints](agent-entrypoints.md) — committed root entrypoint rendering and its source selection.
- [project/instrukt/spec/feature/configuration/company-homes](../configuration/company-homes.md) — the company's home and its key.
- [project/instrukt/spec/domain/publication](../../domain/publication.md) — the publication context.
- Claude's formats and update rule, from its vendor: plugin catalogs https://code.claude.com/docs/en/plugin-marketplaces; plugin manifests and versions https://code.claude.com/docs/en/plugins-reference; skills https://code.claude.com/docs/en/skills.
