---
description: Domain plugin — every domain position whose index does not turn skill publication off is published through the unified skill publication routine as a prose skill at its repository's root, carrying its own delivered documents with uniform generic `@config` interpolation and listed in the repository's plugin catalog beside every other skill.
delivered_by:
  - domain-skill-publication
---
# Domain Plugin — Spec

## What it is

An agent that works without a checkout and without instrukt, such as a
business agent in the cloud, receives the operating knowledge of a domain
position (`docs/domain/<x>/`, such as `erpnext`) as a skill installed straight
from the repository that owns the position. Every domain position is
published as a skill unless its own index turns skill publication off.

One unified skill publication routine renders every publishable documentation
body in a repository — a company home (`docs/index.yaml`) or a domain position
(`docs/domain/<x>/index.yaml`) — through the same standard docs pipeline, the
same `@config` interpolation, the same root skill layout (`skills/<name>/`),
and the same root plugin catalog (`.claude-plugin/marketplace.json`) and
content-change version rule (`project/instrukt/spec/feature/publication/company-plugin`).
The shared CI pipeline invokes that routine through a hidden plumbing command
and commits generated skill outputs under the CI writer carve-out in
`general/policy/commits`.

## Canonical fields

### Which documentation bodies are published as skills

- **Company home.** A company repository's `docs/index.yaml` is published as
  the company's skill through the unified routine, retaining the company
  identity, fixed company passage, `visibility` check, standalone-knowledge
  rule, and compressed-unit framing owned by
  `project/instrukt/spec/feature/publication/company-plugin` and
  `project/instrukt/spec/feature/publication/agent-entrypoints`.
- **Domain positions.** Each domain position (`docs/domain/<x>/`) with an
  `index.yaml` is published as a skill unless its index turns skill
  publication off (`project/instrukt/spec/feature/docs/position-index`). The
  index of `sdlc` turns it off.
- **Excluded positions.** A project position (`docs/project/`) and `general`
  (`docs/general/`) are never published as skills of their own.
- **Distinct from home publication.** Publishing a domain position as a skill
  is distinct from home publication (`project/instrukt/spec/domain/publication`),
  which writes committed positions into `~/.instrukt/docs/`; neither changes
  nor depends on the other.

### What a domain skill holds

Each domain position published as a skill is one skill in the folder
`skills/<x>/` at the repository's root, `<x>` being the domain's name, outside
any vendor's folder. It follows the root skill layout established in
`project/instrukt/spec/feature/publication/company-plugin`, read from the
domain's `index.yaml`, with these domain-specific rules:

- **Name and description.** The skill is named by the domain (`<x>`), its main
  file (`SKILL.md`) takes the domain's name as its title with no company
  passage, and its description is the `description` from the domain's
  `index.yaml`.
- **Own delivered documents only.** A domain skill carries only the domain's
  own delivered documents: frontmatter, pending snippets (`delivered_by`),
  companion files, and `planned`/`planned-change` blocks are stripped or
  omitted, and pending documentation never stops a rendering. Each `expanded`
  document is inlined in `SKILL.md` in index order with its transitive own
  required reads, each before the document that requires it and each once.
  Every other selected or required own document is written 1-to-1 to
  `skills/<x>/references/<path>.md`, where `<path>` is the document's path
  within the domain (for example `erpnext/procedure/prove-native-effect` maps
  to `references/procedure/prove-native-effect.md`).
- **Prose.** Every document in a domain skill is carried in prose; domain
  skills hold no compressed units (`project/instrukt/spec/feature/publication/compressed-units`).
- **Multi-vendor format.** The skill conforms to the open Agent Skills format
  as well as Claude's skill format (See Also), so clients of either install it
  from the repository by its folder.

### References and baseline reading note

- **Structured slots emit skill paths.** In `SKILL.md`'s listed index, in
  `## Required reads`, and in `## See Also`, every reference to a document
  carried by the skill is emitted as its `references/<path>.md` path.
- **Inline prose is untouched.** Free prose is never scanned or rewritten for
  snippet IDs or CLI commands (`general/principle/intelligence-boundaries`).
  There is no prose-portability filter and no permanent command scanner.
- **One baseline note in `SKILL.md`.** `SKILL.md` states once how an agent
  reads carried reference files — that any carried `<x>/<path>` ID refers to
  `references/<path>.md` — and notes briefly that any `general/` ID names
  platform doctrine outside the skill.
- **External references never fail domain rendering.** Because a domain skill
  carries only its own documents, a reference to a `general/` snippet in
  `## Required reads` or `## See Also` stays as its plain snippet ID without
  failing the render. Which references a domain position may author belongs to
  docs validation (`general/policy/referencing-doc-snippets`;
  `project/instrukt/spec/feature/docs/snippet-validation`).

### Uniform `@config` interpolation

- **Same interpolation on every doc body.** Company homes and domain positions
  alike run `@config` interpolation through configuration
  (`project/instrukt/spec/feature/configuration/interpolation`).
- **Shipped generic value set.** Skill rendering resolves `@config`
  placeholders exclusively from the generic/skill value set shipped in
  instrukt (`project/instrukt/spec/feature/configuration/layered-configuration`),
  never from the rendering computer's configuration, published home, or
  runtime session.
- **Missing generic value fails at entry and render.** Every runtime
  agent-action key shipped in configuration carries a corresponding entry in
  the generic/skill value set. A `@config` placeholder in a skill-published
  doc body whose key has no entry in the shipped generic value set is a
  finding at validation and at rendering, naming the document and the key, and
  writes nothing (`project/instrukt/policy/checks-and-guards`).
- **Deterministic inputs.** Rendering depends only on the repository checkout
  and the instrukt release that renders it; two renderings of the same commit
  with the same release produce identical bytes.

### Version, plugin catalog, and coexistence

Each skill-published doc body has its own version and its own entry in
`.claude-plugin/marketplace.json` at the repository's root, following the
content-change patch version rule and catalog-entry structure of
`project/instrukt/spec/feature/publication/company-plugin`:

- **Patch version on content change only.** An entry's patch version bumps by
  one exactly when the rendered bytes under `skills/<name>/` differ from what
  the repository holds; re-rendering unchanged content modifies nothing, and
  no release or tag step runs per version bump.
- **Catalog-entry field preservation.** Updating an existing catalog entry
  named `<name>` replaces only its managed fields (name, root source,
  non-strict packaging, `./skills/<name>`, version, description, and author
  for a company skill) and preserves all non-managed fields and all other
  entries in `.claude-plugin/marketplace.json`, following
  `project/instrukt/spec/feature/publication/company-plugin`.
- **Owned skill folders and opt-out removal.** Each skill folder
  `skills/<name>/` owned by a publishable doc body is written whole (stale
  files inside it are removed). When a domain position turns skill publication
  off, its owned folder `skills/<name>/` and its `<name>` catalog entry are
  removed, while every other folder under `skills/` (including hand-written
  skills) and every other catalog entry remain untouched.
- **No empty catalog.** A repository that publishes no skills receives no
  `.claude-plugin/marketplace.json`. When a repository already lacks a catalog
  and publishes no skills, the absence of a catalog stays intact.

### Who renders and commits

- **Hidden plumbing command.** One hidden plumbing command runs the unified
  skill publication routine for every publishable doc body in the working
  tree. It is hidden from agents' help and is not offered to agents or people
  as a service, replacing the visible `instrukt docs plugin` surface
  (`project/instrukt/spec/domain/publication`).
- **Shared CI pipeline writer.** The shared CI workflow renders skills on
  changes reaching a repository's default branch with a released instrukt and
  commits changed `skills/**` and `.claude-plugin/marketplace.json` directly
  to the default branch under the narrow CI writer carve-out in
  `general/policy/commits`, without depending on a local-computer integrator.

## Use cases

### UC-DP1: An operator gives agents without instrukt a domain's operating knowledge as a skill they install from its repository

```gherkin
Given an operator keeps a domain's operating knowledge as a domain position in a repository alongside a second domain position whose index turns skill publication off
And the publishable domain's index selects some documents in full and lists others
And one of its documents references a general snippet, another holds a configured-value placeholder, and another holds material not yet delivered
And the repository holds a hand-written skill and a plugin catalog listing another plugin with extra fields on its entries
When the unified skill publication routine runs for the repository
Then the repository holds the publishable domain's prose skill at its root, with each expanded document in full and each listed document mapped 1-to-1 as a reference file named in the skill's main file
And the main file states once how to read reference files and notes that general references lie outside the skill, while inline prose is unchanged and the external general reference stays a plain name without failing
And the configured-value placeholder reads as the generic value instrukt ships and the undelivered material is absent
And the plugin catalog lists the domain's plugin pointing at its root skill, preserving non-managed fields on existing entries and leaving the other plugin's entry untouched
And the hand-written skill is untouched and the opted-out domain position has no skill folder or catalog entry
```

## Known caveats

- A domain skill carries only its own documents; referenced `general/`
  doctrine is not bundled into the skill.
- A domain position deleted from the repository leaves any former skill folder
  and catalog entry until removed by its maintainer (opt-out removal acts on
  positions present in the repository whose index turns skill publication off).
- If a hand-written skill uses the exact name of a domain position in the same
  repository, that folder name is owned by the domain position.
- Only Claude receives a plugin catalog (`.claude-plugin/marketplace.json`);
  other Agent Skills clients install directly from `skills/<name>/`.
- The caveats in `project/instrukt/spec/feature/publication/company-plugin`
  regarding rendering-release upgrades and Claude's client update and
  main-file handling apply equally to domain skills.

## See Also

- [project/instrukt/spec/feature/publication/company-plugin](company-plugin.md)
- [project/instrukt/spec/feature/publication/agent-entrypoints](agent-entrypoints.md)
- [project/instrukt/spec/feature/publication/compressed-units](compressed-units.md)
- [project/instrukt/spec/feature/docs/position-index](../docs/position-index.md)
- [project/instrukt/spec/feature/configuration/interpolation](../configuration/interpolation.md)
- [project/instrukt/spec/feature/configuration/layered-configuration](../configuration/layered-configuration.md)
- [project/instrukt/spec/domain/publication](../../domain/publication.md)
- The open Agent Skills format: https://agentskills.io/specification
- Claude's formats: https://code.claude.com/docs/en/plugin-marketplaces; https://code.claude.com/docs/en/plugins-reference; https://code.claude.com/docs/en/skills
