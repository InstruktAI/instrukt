---
description: Domain plugin — every domain position whose index does not turn skill publication off is rendered through the unified skill publication routine as a prose skill at its repository's root, carrying complete standalone knowledge with uniform generic `@config` interpolation and listed in the repository's plugin catalog beside every other skill.
delivered_by:
  - domain-skill-publication
---
# Domain Plugin — Spec

## What it is

An agent that works without a checkout and without instrukt, such as a
business agent in the cloud, receives the operating knowledge of a domain
position (`docs/domain/<x>/`, such as `erpnext`) as a skill installed straight
from the repository that owns the position. Every domain position is
rendered as a skill unless its own index turns skill publication off.

One unified skill publication routine renders every skill-enabled
documentation body in a repository — a company home's project position
(`docs/project/index.yaml`) or a domain position (`docs/domain/<x>/index.yaml`)
— through the same
delivered-only document reading, uniform generic `@config` interpolation,
structured-slots-only reference resolution, root skill layout
(`skills/<name>/`), and root plugin catalog (`.claude-plugin/marketplace.json`)
versioning (`project/instrukt/spec/feature/publication/company-plugin`).

## Canonical fields

### Which documentation bodies render as skills

- **Company home.** A company repository's project position publishes
  unconditionally through the unified routine, using the company identity
  owned by `project/instrukt/spec/domain/configuration` and the company
  knowledge and compressed-unit framing owned by
  `project/instrukt/spec/feature/publication/company-plugin`.
- **Domain positions.** Each domain position (`docs/domain/<x>/`) with an
  `index.yaml` renders as a skill unless its index turns skill publication off
  (`project/instrukt/spec/feature/docs/position-index`).
- **Excluded positions.** A non-company project position (`docs/project/`)
  and `general` (`docs/general/`) never render as skills of their own.
- **Distinct from home publication.** Rendering a domain position as a skill
  is distinct from home publication (`project/instrukt/spec/domain/publication`),
  which writes committed positions into `~/.instrukt/docs/`; neither changes
  nor depends on the other.

### What a domain skill holds

Each skill-enabled domain position renders as one skill in `skills/<x>/` at
the repository's root, `<x>` being the domain's name, outside any vendor's
folder. It follows the root skill layout of
`project/instrukt/spec/feature/publication/company-plugin`, read from the
domain's `index.yaml` and delivered domain documents, with these domain rules:

- **Name and description.** The skill is named by the domain (`<x>`), its main
  file (`SKILL.md`) takes the domain's name as its title with no company
  passage, and its description is the `description` from the domain's
  `index.yaml`.
- **Delivered standalone knowledge.** A domain skill carries its selected
  delivered documents and their transitive prerequisites, together with the
  admitted global factual reference inputs, within the installed package under
  the reference-boundary contract of
  `project/instrukt/spec/feature/docs/snippet-validation`, stripping frontmatter
  (`project/instrukt/spec/feature/docs/progressive-retrieval`) and filtering
  pending snippets, companion files, and planned blocks through the
  current-contract lens (`project/instrukt/spec/feature/docs/pending-documentation`);
  pending content is not exported. A required prerequisite withheld by that
  lens remains a finding under the reference-boundary contract.
- **Inlined documents, listed documents, and triggered procedures.**
  - Each `expanded` document and its transitive own required reads appear in
    full in prose inside `SKILL.md`, in index order, each prerequisite before
    the document that requires it and each once.
  - Every other selected own document — `listed` entries, every delivered
    procedure of the domain carrying `activation_trigger` (whether named in
    `index.yaml` or discovered in the domain's procedures), and their
    transitive own required reads not already held in full in `SKILL.md` — is
    written 1-to-1 to `skills/<x>/references/<path>.md`, where `<path>` is the
    document's path within the domain (for example
    `erpnext/procedure/prove-native-effect` maps to
    `references/procedure/prove-native-effect.md`).
  - `SKILL.md` lists each `listed` document by its `references/<path>.md` path
    and description, and lists each triggered procedure (not already held in
    full in `SKILL.md`) by its `references/<path>.md` path with its
    `when: <trigger>` cue (matching `project/instrukt/spec/feature/publication/agent-entrypoints`
    without duplicating a procedure listed in both).
  - Local-runner event subscriptions (`subscriptions`) are excluded from
    domain skills; no Configured Responsibilities section is emitted
    (`project/instrukt/spec/domain/runner`).
- **Prose only.** Every document in a domain skill is carried in prose; domain
  skills hold no compressed units (`project/instrukt/spec/feature/publication/compressed-units`).
- **Multi-vendor format.** The skill conforms to the open Agent Skills format
  as well as Claude's skill format (See Also), so clients of either install it
  from the repository by its folder.

### Global factual reference inputs

The unified routine physically carries referenced global third-party factual
documents and their necessary reference-file closure within each skill that
uses them. It preserves their source identities and content-version provenance
in the package and assigns each file a distinct internal reference location.
The docs source-consumption contract supplies authoritative global
classification, immutable repository/revision/file identities, exact bytes and
provenance (`project/instrukt/spec/feature/docs/progressive-retrieval`;
`general/spec/third-party-docs`). The publication routine consumes that source
contract without defining classification, source storage or closure retrieval. Neither a computer's currently published home nor a project-local
file with the same reference identity determines the input.

The complete versioned source-file set is an explicit repeatable input to
rendering, checking and validation. Missing or mismatched source versions fail
through the docs-owned verdict before any output changes
(`project/instrukt/spec/feature/docs/snippet-validation`). The package carries
that admitted reference-file closure without importing general doctrine,
other domains or project-local third-party material through it. Factual-source
citations retain their Sources/See Also convention; they need no Required read
conversion. Local reference storage and its publication layout are unchanged.

### Structured references, required reads, and baseline note

The unified routine consumes the docs-owned standalone reference-boundary
verdict before transforming source reference sections
(`project/instrukt/spec/feature/docs/snippet-validation`). The same verdict
applies to rendering, checking and pre-merge validation for company and domain
skills. With a finding, publication reports it and writes or removes nothing.

- **Where carried documents resolve.** A carried document held in full in
  prose inside `SKILL.md` resolves to `SKILL.md`; every other carried document
  resolves 1-to-1 to `references/<path>.md` (relative to the skill root). No
  emitted reference points to an unwritten `references/` file.
- **Structured slots only.** Only structured reference slots (`SKILL.md`'s
  listed and triggered index, `## Required reads`, `## See Also`, and
  documentary reference entries admitted under bundled factual files'
  `## Sources`) are parsed and rewritten. Free prose is never scanned or rewritten for snippet
  IDs, links, or commands (`general/principle/intelligence-boundaries`).
- **`## Required reads` in `SKILL.md` vs. `references/`.** In contrast to
  `project/instrukt/spec/feature/docs/progressive-retrieval`, which strips
  `## Required reads` on single-snippet reads:
  - In `SKILL.md`, `## Required reads` is stripped from inlined documents
    only after their complete prerequisites have passed validation and are
    carried within the skill.
  - In each `references/<path>.md` file, `## Required reads` is retained with
    each carried document rewritten to `SKILL.md` or `references/<path>.md`;
    a bare own-domain read (`<x>`) resolves to `SKILL.md`.
- **`## See Also`.** Retained in both `SKILL.md` and `references/<path>.md`,
  with carried documents rewritten to their internal locations and bare
  own-domain reads rewritten to `SKILL.md`.
- **One baseline note in `SKILL.md`.** The note states that inlined documents
  are already loaded and that carried snippet IDs resolve to their internal
  skill locations, including the bundled global factual reference identities.
  Domain IDs use `<x>/<path>`; company IDs use the standard project identity. Documents held as compressed units keep their carried
  prose locations under the company compressed-unit contract
  (`project/instrukt/spec/feature/publication/company-plugin`).

### Uniform `@config` interpolation

- **Shipped generic value set.** Skill rendering resolves every
  `<!-- @config: ... -->` directive through configuration
  (`project/instrukt/spec/feature/configuration/interpolation`) against the
  shipped generic/skill value set
  (`project/instrukt/spec/feature/configuration/layered-configuration`), never
  the rendering computer's configuration, published home, or runtime session.
- **Fail fast on missing generic key.** When any carried document references a
  `@config` key absent from that shipped value set, skill rendering, checking,
  and validation report a finding naming the document and key and write
  nothing (`sdlc/principle/design-fundamentals`). Pre-merge validation of
  carried `@config` keys against the shipped value set is owned by
  `project/instrukt/spec/feature/docs/snippet-validation` and consumed by the
  hidden plumbing command's validation mode for both company and domain skills.
- **Deterministic inputs.** Rendering depends on the repository checkout,
  existing catalog/version state, the identified versioned global factual
  source-file set, and the instrukt release. The same inputs produce identical
  bytes, including carried reference provenance. Local-home contents do not
  select source files or content versions.

### Version, plugin catalog, coexistence, and symlink confinement

- **Version and catalog-entry updates.** Each skill-enabled domain position
  has its own entry named `<x>` in `.claude-plugin/marketplace.json` at the
  repository's root, following the content-change patch version rule and
  existing-entry preservation contract of
  `project/instrukt/spec/feature/publication/company-plugin` (with the domain
  name and description in place of the company's).
- **Creating a catalog in a non-company repository.** When a non-company
  repository with at least one skill-enabled domain position holds no
  `.claude-plugin/marketplace.json`, rendering creates one using the committed
  `project` slug in `instrukt.yaml` as the catalog `name` and the owner
  segment of committed `github.repository` (`<owner>/<repo>`) in
  `instrukt.yaml` as `owner.name`. When either committed value is absent or
  malformed and no catalog exists, rendering, checking, and validation report
  a finding naming the missing metadata and write nothing
  (`sdlc/principle/design-fundamentals`); folder names, local git remotes, and
  environment variables are never guessed from.
- **Owned folders and opt-out removal.** Each folder `skills/<name>/` owned by
  a skill-enabled documentation body is written whole. When a domain position
  present in the repository turns skill publication off, rendering removes its
  `skills/<name>/` folder and removes its `<name>` entry from an existing
  `.claude-plugin/marketplace.json` (retaining the existing catalog file with
  its remaining metadata and entries), leaving every other folder under
  `skills/` (including hand-written skills) and every other catalog entry
  untouched.
- **No empty catalog created.** A repository that renders no skills creates no
  `.claude-plugin/marketplace.json`, keeping the absence of a catalog intact.
- **Symlink confinement.** Nothing is read, written, or removed through a
  symbolic link: a symbolic link at, above, or inside any documentation body's
  source tree, committed `instrukt.yaml`, `skills/<name>/` (including opt-out
  removal), or `.claude-plugin/marketplace.json` is a finding naming the path
  and changes no file (`project/instrukt/spec/domain/publication`).

### Plumbing rendering command

One hidden plumbing command runs the unified skill publication routine over
the repository's working tree in render, check, or validate mode. It is
omitted from agents' help and writes or removes only owned files without
staging or committing (`project/instrukt/spec/domain/publication`). Skill
publication is CI-only; the local entrypoint-rendering command renders and
checks `AGENTS.md` alone. Invoking skill publication in CI and committing
changed skill outputs belong to `project/instrukt/policy/shared-workflows`
and `general/policy/commits`.

## Use cases

### UC-DP1: An operator publishes a domain's operating knowledge as a standalone skill at the repository's root

```gherkin
Given an operator keeps a domain's operating knowledge in a repository with a hand-written skill
And the domain's index selects some documents in full and lists others, and the domain holds a triggered procedure with a trigger cue
And a listed document requires inlined and other domain knowledge, cites a carried domain document in prose, and references a global factual document that in turn references another global factual document
And those global factual sources have identified content versions supplied for publication
When the operator has the repository's skills rendered
Then the repository holds the domain's complete prose skill at its root with the selected full documents in the main file and the other selected knowledge and necessary global factual reference files carried within the skill
And the main file names each listed document by its reference path, names the triggered procedure with its trigger cue, and states once how to resolve inlined documents and carried snippet identities
And the selected knowledge and bundled factual documents resolve their structured document references within the skill, while inline prose is unchanged
And the bundled factual files retain traceable source identities and content versions
And the plugin catalog lists the domain's skill at the repository's root and the hand-written skill is untouched
```

### UC-DP2: An operator resolves configured placeholders generically across skills and is stopped when a generic value is missing

```gherkin
Given an operator keeps a skill-enabled documentation body whose document carries a configured-value placeholder with a shipped generic value
When the operator has the repository's skills rendered
Then the rendered skill holds the shipped generic text and carries no value from the local computer's configuration
When a carried document references a configured-value key that has no shipped generic value
And the operator has the repository's skills rendered
Then the rendering fails naming the document and the unresolved key and changes no file
```

### UC-DP3: An operator opts a previously rendered domain position out of skill publication

```gherkin
Given a repository holds a hand-written skill, a previously rendered skill folder and catalog entry for a domain position, and another plugin's entry in the plugin catalog
And that domain position's index now turns skill publication off
When the operator has the repository's skills rendered
Then that domain's skill folder and catalog entry are removed
And the hand-written skill and the other plugin's catalog entry stay as they were
```

### UC-DP4: An operator renders a repository with no skill-enabled positions without creating an empty catalog

```gherkin
Given a repository holds a hand-written skill, no plugin catalog, and only a domain position whose index turns skill publication off
When the operator has the repository's skills rendered
Then no plugin catalog is created, no skill folder is created for that domain, and the hand-written skill is untouched
```

## Known caveats

- A domain position deleted from the repository leaves any former skill folder
  and catalog entry until removed by its maintainer (opt-out removal acts on
  positions present in the repository whose index turns skill publication off).
- If a hand-written skill uses the exact name of a domain position in the same
  repository, that folder name is owned by the domain position; turning that
  domain position off removes that colliding folder and its catalog entry.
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
- [project/instrukt/spec/feature/docs/snippet-validation](../docs/snippet-validation.md)
- [project/instrukt/spec/feature/docs/progressive-retrieval](../docs/progressive-retrieval.md)
- [project/instrukt/spec/feature/docs/pending-documentation](../docs/pending-documentation.md)
- [project/instrukt/spec/feature/configuration/interpolation](../configuration/interpolation.md)
- [project/instrukt/spec/feature/configuration/layered-configuration](../configuration/layered-configuration.md)
- [project/instrukt/spec/domain/publication](../../domain/publication.md)
- The open Agent Skills format: https://agentskills.io/specification
- Claude's formats: https://code.claude.com/docs/en/plugin-marketplaces; https://code.claude.com/docs/en/plugins-reference; https://code.claude.com/docs/en/skills
