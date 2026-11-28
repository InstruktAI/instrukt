---
description: Company plugin — company identity always selects ordinary company project knowledge and the release's authored company-base instructions; the shared source stays instrukt-owned and supplies self-contained reading, routing and on-demand knowledge maintenance.
---
# Company Plugin — Spec

## What it is

A person or an agent that works for a company through Claude without a
checkout of the company's repository receives the company's knowledge as a
Claude plugin. The repository that is the company's home
(`project/instrukt/spec/feature/configuration/company-homes`) is also the
catalog the plugin is installed from. The company supplies its ordinary
project-position selection; the instrukt release supplies the shared company
base. Both also supply the home's committed instructions
(`project/instrukt/spec/feature/publication/agent-entrypoints`).
The plugin holds one skill and carries the on-demand documents it names,
so its knowledge is usable without a checkout or instrukt. The plugin is
rendered when a caller asks for it, and its version is raised exactly when
its rendering changes.

## Canonical fields

### Company skill publication

A company repository's skill includes its `docs/project/` selection and the
release's company-base selection.
The committed company identity supplied by configuration determines this
unconditionally (`project/instrukt/spec/domain/configuration`). The project
index selects knowledge; it has no `skill` toggle and cannot disable updates
to the company skill (`project/instrukt/spec/feature/docs/position-index`).
Neither the company's project index nor a standalone domain-skill setting on
company-base can disable shared-base inclusion in company outputs.
This invariant does not make every repository's project position a skill.
The rendering operations below remain the operations that produce it.

### Authored company base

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

Only the expanded closures enter the baseline. The maintenance procedure's
activation cue names adding, correcting or retiring company knowledge. Its
listed line makes that work discoverable; carrying it and its authoring-format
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

The release supplies identifiable committed base snippets, index and authored
company usage metadata. The metadata supplies the plugin/catalog description
and skill description, including the cue to use the company's knowledge for
work for or about that company. Committed company identity supplies the name
substituted into this authored wording. The metadata belongs with the shared
source, adds no fifth instructional snippet and changes no position-index
schema. Renderer code owns structural labels, paths, substitution and format
serialization; it supplies no complete instructional sections or alternate
prose fallback.

The company's repository owns its project knowledge, not a seeded copy of
the shared instructions. Subsequent rendering takes common instruction
improvements from the release's base; a moving source checkout or arbitrary
home publication is no source of base bytes. The skeleton contract is
`project/instrukt/spec/feature/configuration/company-homes`.

Generic document navigation, notation explanations and full-prose reading
instructions have their own authored publication source. They are composed
once by publication, outside the company-specific read-knowledge procedure;
the compression contract is
`project/instrukt/spec/feature/publication/compressed-units`.

### What the plugin holds

The company's skill is the folder `skills/<key>/` at the repository's root,
`<key>` being the company's key, outside any vendor's folder. The plugin that
carries the skill to Claude is the skill's entry in the repository's catalog,
which is the plugin's manifest (The catalog entry); no other folder holds the
plugin, and nothing in it is a link. Claude's formats govern its skill and
catalog files (See Also).

- **The manifest** names the plugin by the company's key and carries its
  version, a description and the company as its author.
- **One skill**, named by the company's key. Its main file carries the
  skill's name and description, the company's display name as its title,
  and the delivered expanded company-base selection before the delivered
  company project selection, each with its required-read closure. The
  rendering injects no fixed company passage. The company overview is a
  company-owned snippet; shared instructions are authored company-base
  snippets.
- **On-demand knowledge.** The skill carries each other admitted
  document it names as a file of its own. Its main file lists selected
  on-demand snippets and triggered procedures with their descriptions and
  carried-file locations. A triggered procedure's line carries its activation
  cue. The shared knowledge-authoring procedure and its authoring-format
  prerequisite come from the authored base above and are readable without
  instrukt, a checkout or platform doctrine.
- **Compressed in the main file.** Sources held in full follow the
  compressed-unit contract
  (`project/instrukt/spec/feature/publication/compressed-units`). A compressed
  source also has its full prose carried in the skill and named beside its
  compressed rules.
- **Every carried document's prose once.** Its prose stands in the main file
  when expanded there in prose, otherwise as a file of its own. Carried
  document references name their locations in the skill.
- **The descriptions are authored.** The base's company usage metadata above
  supplies the wording; committed identity supplies company values.
- **Each file opens as its format requires.** Plugin files carry no
  instruction-file generated line
  (`project/instrukt/spec/feature/publication/agent-entrypoints`).

### The knowledge contract

The company's sources are ordinary project snippets. Identity, taxonomy,
frontmatter, the position index, schemas, reference direction, pending
material and directive grammar belong to `project/instrukt/spec/domain/docs`.
Company identity selects no second parser or validator, imposes no ban on
snippet ids or `@config`, and adds no company-only visibility rule.
Configured snippet reads use the standard interpolation contract
(`project/instrukt/spec/feature/configuration/interpolation`); committed
instruction files retain their configured-value restriction
(`project/instrukt/spec/feature/publication/agent-entrypoints`).

The skill's declared authored body is the release's selected company base
plus the company's selected project knowledge. References add no other body.
The skill carries delivered knowledge, excluding pending snippets and
companions and using the current side of planned changes. Selected documents
and admitted transitive prerequisites are carried within the skill, with
canonical identities and source-qualified locations wherever equal relative
paths occur in both sources. A reader resolves no prerequisite outside it.
Publication's shared renderer owns admission, complete closure and reference
mapping; company sources use that contract, with no second company checker.
With a packaging finding, no file is written or removed.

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

### What the rendering is a function of

The plugin and its catalog entry are a function of the repository's standard
project index, snippets and compressed units, the company identity its
committed project layer declares, the plugin the repository already holds,
and the rendering instrukt release with its committed base selection and
authored company usage metadata.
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

## Use cases

### UC-CP1: An operator gives people who work with Claude the company's own knowledge

```gherkin
Given an operator keeps the company's knowledge in its repository and selects baseline and on-demand knowledge
And the repository's plugin catalog lists other plugins
When the operator has the company's plugin rendered
Then the company's skill holds the shared company instructions before its selected company baseline knowledge and carries the on-demand knowledge it names
And the knowledge-authoring procedure is discoverable by its activation cue and readable without a checkout or platform tools
And carried document references reach their documents within the skill
And the catalog lists the company's plugin with every other entry as it was
But when a carried document requires knowledge outside the skill's declared body
Then the rendering reports the document and the reference, and no file changes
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
Given an operator's company repository holds a plugin rendered from its default branch's knowledge
And a branch changes that knowledge without rendering the plugin
When the operator validates whether the branch's knowledge can be packaged
Then validation succeeds although the generated plugin is behind its sources
And no file changes
But when a carried document requires knowledge outside the skill's declared body
Then validation fails naming the document and the reference, and no file changes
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

- One company plugin is rendered. Snippet visibility is metadata under the
  standard docs contract and selects no knowledge for publication.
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

## See Also

- [project/instrukt/spec/feature/publication/agent-entrypoints](agent-entrypoints.md) — the standard project entrypoint shared by company repositories.
- [project/instrukt/spec/feature/configuration/company-homes](../configuration/company-homes.md) — the company's home and its key.
- [project/instrukt/spec/domain/publication](../../domain/publication.md) — the publication context.
- Claude's formats and update rule, from its vendor: plugin catalogs https://code.claude.com/docs/en/plugin-marketplaces; plugin manifests and versions https://code.claude.com/docs/en/plugins-reference; skills https://code.claude.com/docs/en/skills.
