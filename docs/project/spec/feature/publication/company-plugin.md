---
description: Company plugin — a company's knowledge reaches people and agents as a standalone plugin listed in its repository's catalog, with content-change versions and read-only checking and validation.
---
# Company Plugin — Spec

## What it is
<!-- planned-change:domain-skill-publication -->
A person or an agent that works for a company through Claude without a
checkout of the company's repository receives the company's knowledge as a
Claude plugin. The repository that is the company's home
(`project/instrukt/spec/feature/configuration/company-homes`) is also the
catalog the plugin is installed from. instrukt renders the plugin from the
same index and the same documents as the home's committed `AGENTS.md`
(`project/instrukt/spec/feature/publication/agent-entrypoints`), so both hold
the same knowledge. The plugin holds one skill. Where `AGENTS.md` names a
listed document by its path in the checkout, the plugin carries every
document it names, since it is installed without the repository. The plugin
is rendered when a caller asks for it, and its version is raised exactly when
its rendering changes.
<!-- change:domain-skill-publication -->
A company offers its knowledge to people and agents through one skill in its
repository's root catalog. Selection, declared-body assembly and CI-only
publication follow `project/instrukt/spec/feature/publication/domain-plugin`.
This spec owns the company release source and the shared catalog/version
contract. The embedded company base is consumed only by the CI company-skill
operation. Normal company outputs use company-owned project sources and include
no base instructions.
<!-- /planned-change:domain-skill-publication -->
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

The base's company-specific content is partitioned as follows:

- **Read knowledge.** Identifies company knowledge as company-owned sources
  under the repository's ordinary project position and its index. Identifies
  the company's home as the serving checkout, conventionally
  `~/.instrukt/companies/<slug>/`, with `<slug>` the company's key, kept on
  the reviewed default branch. It gives compact company source orientation.
- **Route work.** Directs readers to the company's own documented live
  services, agents and messaging channels, their purposes and who may reach
  them. For live-service or software-building requests, it helps the person
  frame the request and follows those routing and access rules. It directs
  a person to a documented agent only when that agent handles the work and
  admits them; otherwise it follows the documented route or states that no
  live agent is documented for the work. Reading the skill grants no tool
  access, authority to invoke or relay to live agents, or authority to push
  company software directly.
- **Maintain knowledge.** Gives the complete knowledge-change workflow to
  an agent with repository access, including a cloud agent with no instrukt
  or general doctrine: ground the correction in its source, edit the
  company-owned documents and their index on a branch in a separate worktree
  or clone, conventionally `company-<slug>`, and keep the serving checkout on
  the reviewed default branch. Open a pull request, obtain review from
  someone other than its author, and merge through the repository's review
  path so the reviewed knowledge reaches company agents. Run `instrukt docs
  validate` when instrukt is available; after pushing or opening the pull
  request, inspect GitHub Actions results and fix failures before treating
  the edit as ready for review or merge. Edit sources: `AGENTS.md` and
  `skills/` are generated outputs. Settings, credentials, secrets and ignored
  local state are not knowledge documents.
- **Authoring format.** Supplies the compact authoring specification needed
  by that workflow: taxonomy folders, path-derived ids, non-empty
  `description` frontmatter, an H1 ending in the taxonomy's type suffix,
  present-tense current company knowledge with history left in git, index
  selection, and internal reference and prerequisite discipline. It is
  self-contained within the base, with no required read of general or
  another outside collection. Its source-model lineage is
  `general/spec/snippet-authoring-schema` and
  `general/procedure/doc-snippet-authoring`; these platform citations are not
  dependencies to copy into the published instructions.

Ordinary source admission follows `project/instrukt/spec/domain/publication`;
the base is absent from normal publication and normal baselines. The base
index declares `skill: false` under the ordinary domain-index
field contract (`project/instrukt/spec/feature/docs/position-index`). The base
is not independently offered as a skill. That export selection does not
disable the mandatory company/base composition owned by the publication
consumer.

<!-- planned-change:domain-skill-publication -->
The release supplies identifiable committed base snippets, index and authored
company usage metadata. The metadata supplies the plugin/catalog description
and skill description, including the cue to use the company's knowledge for
work for or about that company. Committed company identity supplies the name
substituted into this authored wording. The metadata belongs with the shared
source, adds no fifth instructional snippet and changes no position-index
schema. Renderer code owns structural labels, paths, substitution and format
serialization. The source supply contains no Rust-authored instructional
copy or alternate prose fallback; activation of the authored text and removal
of current runtime literals belong to the publication consumer.

The company's repository owns its project knowledge; the shared instructions
remain instrukt-owned source data. A moving source checkout or arbitrary home
publication is no source of base bytes. The source supply changes no current
company skeleton, rendering, validation, publication or proposal admission.
Those consumers use their current contracts until the publication consumer
activates the ordinary source model and removes the legacy dependencies in
one cutover. The skeleton contract is
`project/instrukt/spec/feature/configuration/company-homes`.
<!-- change:domain-skill-publication -->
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
<!-- /planned-change:domain-skill-publication -->

Generic document navigation, notation explanations and full-prose reading
instructions belong to the separate publication consumer; they are outside
the company-specific read-knowledge procedure. The compression contract is
`project/instrukt/spec/feature/publication/compressed-units`.


<!-- planned-change:domain-skill-publication -->
### What the plugin holds

The company's skill is the folder `skills/<key>/` at the repository's root,
`<key>` being the company's key, outside any vendor's folder. The plugin that
carries the skill to Claude is the skill's entry in the repository's catalog,
which is the plugin's manifest (The catalog entry); no other folder holds the
plugin, and nothing in it is a link. The skill, the catalog and the entry
conform to Claude's skill and plugin catalog formats (See Also), which decide
where each of their files stands.

- **The manifest** names the plugin by the company's key and carries its
  version, a description and the company as its author.
- **One skill**, named by the company's key. Its main file carries the
  skill's name and description, the name people write the company by as its
  title, the company passage
  (`project/instrukt/spec/feature/publication/agent-entrypoints`, The company
  passage), and each `expanded` document in full, in the index's order, with
  its required reads, each before the document that requires it and each
  once.
- **Each other document** the index selects or a required read reaches is a
  file of its own inside the skill, under one folder of the skill at the
  document's path relative to `docs/`. The main file names each `listed`
  document by one line: that file's path inside the skill and the document's
  `description`. A document that requires another names it by where the
  plugin carries it.
- **Compressed in the main file.** The main file holds each document it
  holds in full as that document's current compressed unit, and in its prose
  where the unit is stale or missing
  (`project/instrukt/spec/feature/publication/compressed-units`). A document
  the main file holds compressed is also carried in its prose as a file of
  its own, and the main file names that file with the document's compressed
  rules, so a reader without the repository reaches its full prose.
- **Every document's prose once.** Each document the index selects, and each
  document their required reads reach, is carried in its prose exactly once:
  in the main file where an `expanded` document brings it in and the main
  file holds it in prose, otherwise as a file of its own.
- **References between documents.** A reference in one company document's
  text to another, in each form the company's knowledge admits
  (`project/instrukt/spec/feature/publication/agent-entrypoints`, The
  company's knowledge stands alone), names in the plugin where the plugin
  carries that document.
- **The descriptions are instrukt's.** The plugin's and the skill's
  descriptions say whose knowledge the plugin holds and when an agent uses
  the skill. They take the company's name and nothing else: no document and
  no index replaces, extends or removes them.
- **Each file opens as its format requires.** No file of the plugin carries
  the generated line of an instruction file
  (`project/instrukt/spec/feature/publication/agent-entrypoints`, The
  generated line).

### What the documents may say

The index and the documents are read as the home's `AGENTS.md` rendering
reads them, and every finding of that rendering is a finding here
(`project/instrukt/spec/feature/publication/agent-entrypoints`, The company's
knowledge stands alone; What the index may say). The plugin adds these, each
naming the document and what is wrong:

- **The index.** A repository without `docs/index.yaml` holds no knowledge
  to render: that is a finding naming the file, for a rendering, a check and
  a validation alike. So does a repository whose root `instrukt.yaml` makes
  it a project rather than a company's
  (`project/instrukt/spec/feature/publication/agent-entrypoints`, What makes
  a repository a company home): that is a finding naming that file. A project
  layer that declares the repository a company's makes it one: a company's
  home is also a project
  (`project/instrukt/spec/feature/configuration/company-homes`, The home).
- **Nothing the plugin names lies outside it.** A reference in a document's
  text to a company document the plugin does not carry — one the index does
  not select and no required read reaches — or to a file under `docs/` that
  is no company document is a finding naming the document and the reference.
- **Frontmatter.** Frontmatter that is not a YAML mapping, in any document
  the plugin carries, is a finding naming the document and why.
- **Visibility.** A company document's frontmatter may carry `visibility`,
  `internal` or `public`; a document without it is `internal`, and any other
  value is a finding. The plugin holds every document whatever its
  visibility. A `public` document that requires or references an `internal`
  one is a finding naming both.

With a finding, no file is written or removed.
<!-- change:domain-skill-publication -->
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
<!-- /planned-change:domain-skill-publication -->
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
<!-- planned-change:domain-skill-publication -->
### What the rendering is a function of

The plugin and its catalog entry are a function of the repository's index,
documents and compressed units, the company identity its committed project
layer declares, the plugin the repository already holds, and the rendering
instrukt release.
Nothing else from the computer enters: no home, no publication, no
configuration layer of the computer, no caller's argument and no environment.
A fresh clone and the binary are enough, and a home and a clone of the
repository render the same bytes.

The company identity, the company's key and the name people write the
company by, is read from the repository's committed project layer
(`project/instrukt/spec/domain/configuration`, The company identity). No
caller gives either, and instrukt takes neither from the repository's name,
the folder it lies in, a settings document or the environment. Whatever
characters the name holds, each file that carries it stays valid in its
format. A repository without a company identity has configuration's finding,
and a rendering, a check and a validation refuse with it and write nothing,
as a missing prerequisite is refused where it enters
(`sdlc/principle/design-fundamentals`, Fail Fast).
<!-- change:domain-skill-publication -->
### Rendering inputs

The unified operation captures repository sources and existing output/catalog
state together with the rendering release's authored assets, under
`project/instrukt/spec/feature/publication/domain-plugin`. Company identity
comes from the committed project layer through configuration. A home, ambient
publication, local settings or source checkout of instrukt supplies no base or
identity fallback.
<!-- /planned-change:domain-skill-publication -->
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
<!-- planned-change:domain-skill-publication -->
### Rendering, checking and validating

A caller asks for one of three things in a company's repository:

- **A rendering** writes each file of the skill whose content differs,
  removes each file under `skills/<key>/` that the rendering does not hold,
  and sets the catalog entry. It reports the plugin's version and each file
  it changed. The folder is instrukt's: it is written whole, whatever it
  held. Nothing else in the repository, a `plugins/<key>/` folder included,
  is written or removed, and nothing else is read but the version of that
  earlier manifest. A rendering stages and commits nothing;
  committing what it changed is its caller's.
- **A check** writes nothing. It names each file whose content in the working
  tree differs from the rendering, each file a rendering would remove and
  each finding, and exits non-zero when it names any.
- **A validation** writes nothing and compares no file. It reports each
  finding and exits non-zero only when there is one, so it answers for a
  branch whose plugin is behind its documents.

The three read the same repository and report the same findings. Nothing is
read, written or removed through a symbolic link: one at or above
`skills/<key>/`, anywhere inside it, or at or above the catalog is a finding
naming it. The command that asks for each of the three is the publication
context's (`project/instrukt/spec/domain/publication`).

The `pre-commit` section, a sync, a start and a tick render no plugin, and
rendering a repository's `AGENTS.md` without `--plugin` renders none.
`instrukt docs render --plugin` renders the repository's whole agent
material, its entrypoints and this plugin, as one operation, and with
`--check` checks it as a check does
(`project/instrukt/spec/domain/publication`). A commit on a branch carries the
plugin its base held.
<!-- change:domain-skill-publication -->
### Rendering, checking and validating

The hidden CI operation exposes the render/check/validate modes of
`project/instrukt/spec/domain/publication`. Render compares all selected bodies
before applying one repository plan; check and validate write nothing.
Local generation, hooks and integration render entrypoints only, and no
public command renders the plugin. Catalog/version semantics above are the
shared owner contract; the renderer stages and commits nothing.
<!-- /planned-change:domain-skill-publication -->
## Use cases
<!-- planned-change:domain-skill-publication -->
### UC-CP1: An operator gives people who work with Claude the company's own knowledge

```gherkin
Given an operator keeps a company's knowledge as documents in the company's repository, with an index that selects some in full and lists others
And the repository holds a plugin catalog that lists other plugins
When the operator has the company's plugin rendered
Then the repository holds the company's skill at its root, carrying the fixed company passage and each selected document in full
And the skill carries each listed document as a file of its own, named in its main file with its description
And nothing the skill names lies outside it
And the catalog lists the company's plugin with that skill, with every other entry as it was
But when a document refers to something outside the company's own documents
Then the rendering reports the document and the reference, and no file is changed
```
<!-- change:domain-skill-publication -->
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
<!-- /planned-change:domain-skill-publication -->
<!-- planned-change:domain-skill-publication -->
### UC-CP2: An operator publishes a new version of the company's plugin exactly when its knowledge changed

```gherkin
Given a company's repository holds the plugin rendered from its documents
When the operator has the plugin rendered again and no document changed
Then no file is changed and the plugin's version is as it was
When the operator changes a document and has the plugin rendered
Then the plugin holds the change and its version is one step higher
And rendering it once more changes nothing
```
<!-- change:domain-skill-publication -->
### UC-CP2: An operator publishes a new version of the company's plugin exactly when its knowledge changed

```gherkin
Given a company's repository holds the plugin rendered from its documents
When the operator has the plugin rendered again and no document changed
Then no file is changed and the plugin's version is as it was
When the operator changes a document and has the plugin rendered
Then the plugin holds the change and its version is one step higher
And rendering it once more changes nothing
```
<!-- /planned-change:domain-skill-publication -->
<!-- planned-change:domain-skill-publication -->
### UC-CP3: An operator learns before a change merges whether the company's knowledge still renders

```gherkin
Given a company's repository whose plugin was rendered from the documents its default branch holds
And a branch that changes a document without rendering the plugin
When the operator has the branch's documents validated
Then the validation passes although the branch's plugin is behind its documents
And no file is changed
But when the change makes a public document depend on an internal one
Then the validation fails naming both documents, and no file is changed
```
<!-- change:domain-skill-publication -->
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
<!-- /planned-change:domain-skill-publication -->
<!-- planned-change:domain-skill-publication -->
### UC-CP4: An operator learns whether the plugin the repository holds still matches its documents

```gherkin
Given a company's repository holds the plugin rendered from its documents
When the operator has the plugin checked
Then the check passes and no file is changed
When a document changes and the operator has the plugin checked again
Then the check fails naming each file of the plugin that is behind the documents
And no file is changed
```
<!-- change:domain-skill-publication -->
### UC-CP4: An operator learns whether the plugin the repository holds still matches its documents

```gherkin
Given a company's repository holds the plugin rendered from its documents
When the operator has the plugin checked
Then the check passes and no file is changed
When a document changes and the operator has the plugin checked again
Then the check fails naming each file of the plugin that is behind the documents
And no file is changed
```
<!-- /planned-change:domain-skill-publication -->
<!-- planned-change:domain-skill-publication -->
## Known caveats

- One plugin is rendered, and it holds every document: a document's
  `visibility` selects nothing.
- A version is raised against what the working tree holds. Two branches that
  each render the plugin and are then merged can carry one version for
  different content. Where the company's standing integrator renders each
  candidate (`project/instrukt/spec/feature/workflow/integration-gate`, A
  company home's candidate), the catalog serves the rendering the promoted
  candidate carries; elsewhere a rendering is asked for where the catalog is
  installed from, the repository's default branch.
- In a repository whose default branch no integrator renders, between the
  merge of a change to the knowledge and the rendering asked for on the
  default branch, the catalog serves the previous plugin.
- The rendering depends on the instrukt release that renders it. A release
  that renders a plugin differently raises that plugin's version at its next
  rendering although no document changed.
- The shared workflows repository's publisher
  (`project/instrukt/policy/shared-workflows`) writes the company's plugin in
  a layout of its own under `plugins/<key>/` and sets the same catalog entry;
  in a repository both render, the entry holds what the last renderer set.
  Where the company's integrator renders each candidate, that publisher is a
  second writer of the default branch beside it (`general/policy/commits`).
- When and whether a Claude client takes a new copy of an installed plugin is
  Claude's (See Also).
- What Claude does with a skill's main file before an agent reads it, and how
  much of it Claude keeps in an agent's context, is Claude's (See Also).
  Text of an `expanded` document in a form Claude replaces or runs there is
  not delivered as written. A document the index lists stays out of the main
  file.
- Whether Claude accepts a plugin under the company's key is Claude's (See
  Also): the key is held to the grammar of a company's key and to nothing
  else.
<!-- change:domain-skill-publication -->
## Known caveats

The catalog serves the last successful CI publication until the compatible
released shared workflow runs again. A rendering release can change output
without an authored knowledge change, so the existing content comparison still
determines the patch version. Client installation/update behavior remains the
vendor's. External company-source and workflow adoption follow the upgrade
sequence; this renderer performs no semantic corpus conversion.
<!-- /planned-change:domain-skill-publication -->
## See Also

<!-- planned-change:domain-skill-publication -->
- [project/instrukt/spec/feature/publication/agent-entrypoints](agent-entrypoints.md) — the company index, the company's documents, their findings and the company passage.
<!-- change:domain-skill-publication -->
- [project/instrukt/spec/feature/publication/agent-entrypoints](agent-entrypoints.md) — committed root entrypoint rendering and its source selection.
<!-- /planned-change:domain-skill-publication -->
- [project/instrukt/spec/feature/configuration/company-homes](../configuration/company-homes.md) — the company's home and its key.
- [project/instrukt/spec/domain/publication](../../domain/publication.md) — the publication context.
- Claude's formats and update rule, from its vendor: plugin catalogs https://code.claude.com/docs/en/plugin-marketplaces; plugin manifests and versions https://code.claude.com/docs/en/plugins-reference; skills https://code.claude.com/docs/en/skills.
