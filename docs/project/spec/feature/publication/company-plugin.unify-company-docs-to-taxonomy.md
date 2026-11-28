---
description: Company plugin — committed company identity always selects the company's project knowledge for skill publication, using the standard project index and carrying its on-demand authoring procedure; rendering, checking and validation use the standard snippet contract.
---
# Company Plugin — Spec

## What it is

A person or an agent that works for a company through Claude without a
checkout of the company's repository receives the company's knowledge as a
Claude plugin. The repository that is the company's home
(`project/instrukt/spec/feature/configuration/company-homes`) is also the
catalog the plugin is installed from. instrukt renders the plugin from the
standard project position and the same selection as the home's committed
`AGENTS.md` (`project/instrukt/spec/feature/publication/agent-entrypoints`).
The plugin holds one skill and carries the on-demand documents it names,
so its knowledge is usable without a checkout or instrukt. The plugin is
rendered when a caller asks for it, and its version is raised exactly when
its rendering changes.

## Canonical fields

### Company skill publication

A company repository publishes its `docs/project/` as its company skill.
The committed company identity supplied by configuration determines this
unconditionally (`project/instrukt/spec/domain/configuration`). The project
index selects knowledge; it has no `skill` toggle and cannot disable updates
to the company skill (`project/instrukt/spec/feature/docs/position-index`).
This invariant does not make every repository's project position a skill.
The rendering operations below remain the operations that produce it.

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
  and the delivered knowledge the standard project index selects in full,
  with its required-read closure. The rendering injects no fixed company
  passage. Company overview and authoring guidance are authored snippets.
- **On-demand knowledge.** The skill carries each other own-position
  document it names as a file of its own. Its main file lists selected
  on-demand snippets and triggered procedures with their descriptions and
  carried-file locations. A triggered procedure's line carries its activation
  cue. The starter knowledge-authoring procedure is discoverable from that
  line and readable without instrukt or platform doctrine; its content is
  supplied by the company skeleton
  (`project/instrukt/spec/feature/configuration/company-homes`).
- **Compressed in the main file.** Sources held in full follow the
  compressed-unit contract
  (`project/instrukt/spec/feature/publication/compressed-units`). A compressed
  source also has its full prose carried in the skill and named beside its
  compressed rules.
- **Every carried document's prose once.** Its prose stands in the main file
  when expanded there in prose, otherwise as a file of its own. Carried
  document references name their locations in the skill.
- **The descriptions are instrukt's.** The plugin's and skill's descriptions
  identify the company and when its knowledge applies, taking the company's
  name from committed identity.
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

The skill carries delivered knowledge, excluding pending snippets and
companions and using the current side of planned changes. A reference to an
own-position document that the skill does not carry is a packaging finding
naming the document and reference. With a finding, no file is written or
removed.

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
project index, snippets and compressed units, the company identity its committed project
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
Then the company's skill holds the selected baseline knowledge and carries the on-demand knowledge it names
And the knowledge-authoring procedure is discoverable by its activation cue and readable without a checkout or platform tools
And carried document references reach their documents within the skill
And the catalog lists the company's plugin with every other entry as it was
But when a carried document names another company document the skill does not carry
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
But when a carried document names company knowledge that the skill does not carry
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
