---
description: Domain plugin — every domain position whose index does not turn skill publication off is rendered through the unified skill publication routine as a prose skill at its repository's root, carrying complete declared-body knowledge with uniform generic `@config` interpolation and listed in the repository's plugin catalog beside every other skill.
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
— through the same delivered-only document reading, uniform generic
`@config` interpolation,
structured-slots-only reference resolution, root skill layout
(`skills/<name>/`), and root plugin catalog (`.claude-plugin/marketplace.json`)
versioning (`project/instrukt/spec/feature/publication/company-plugin`).

## Canonical fields

### Which documentation bodies render as skills

- **Company home.** Committed company identity selects one company skill
  unconditionally: the release-supplied company-base and the company's own
  project position form its declared authored body. Company source content,
  index and usage wording are supplied by
  `project/instrukt/spec/feature/configuration/company-homes` and
  `project/instrukt/spec/feature/publication/company-plugin`; identity is
  supplied by `project/instrukt/spec/domain/configuration`.
- **Domain positions.** Each domain position (`docs/domain/<x>/`) with an
  `index.yaml` renders as a skill unless its index turns skill publication off
  (`project/instrukt/spec/feature/docs/position-index`).
- **Excluded positions.** A non-company project position (`docs/project/`)
  and `system` (`docs/system/`) never render as skills of their own.
- **Distinct from home publication.** Rendering a domain position as a skill
  is distinct from home publication (`project/instrukt/spec/domain/publication`),
  which writes committed positions into `~/.instrukt/docs/`; neither changes
  nor depends on the other.

### CI company-skill body and release inputs

A company skill combines exactly two source positions: the product's authored
`docs/domain/company-base/` and that company's `docs/project/`. The rendering
release supplies the base's ordinary index, delivered snippet sources and any
position schema from that root, together with associated unit assets from
`docs/_compressed/domain/company-base/` when present. They are read-only release
content preserving canonical company-base identities and source paths. These bytes belong to the same instrukt release
that renders them. Neither an ambient published home, a mutable source checkout
nor references select another version or add a third layer.

Company skill assembly projects the Company Capabilities section owned by
`project/instrukt/spec/feature/publication/company-plugin` directly from the
repository's committed `company.yaml` without creating a third documentation
layer or reading local machine configuration.

Company-base is included only in the CI-delivered company skill. It is not
normally published, advertised or discovered, and neither its description nor
its content enters global, repository or local company baselines. Local company
entrypoints select company-owned ordinary project knowledge without the base.
Its taxonomy/index and embedded bytes are authored build/source data; source
validation alone does not make that data a normal knowledge publication.
The company source owner supplies this single inclusion boundary. Ordinary
domains with standalone skill export disabled retain their normal documentation
behavior; the domain export toggle is not a visibility policy.

Standalone skills (both domain skills and company skills) target members' own
AI clients and exclude `visibility: local` snippets by construction through
docs' standalone-admission verdict
(`project/instrukt/spec/feature/docs/snippet-validation`). An `internal` or
`public` snippet requiring or referencing a `local` snippet fails standalone
admission and leaves existing skill outputs and the catalog untouched.

The company-base index and instructions are the authored source contract of
`project/instrukt/spec/feature/publication/company-plugin`. Publication reads
that index rather than embedding its document list or copying its instructions
into each company. Its canonical source index keeps independent standalone
skill export off. That export setting cannot disable base inclusion in the CI
company skill or serve as a normal documentation visibility switch. A company
project index cannot omit the skill base or disable company skill publication.

For the CI company skill, the selection routine renders the base expanded
closure first and the company-project expanded closure second, prerequisites before dependents and
in declared order. Documents are deduplicated by their full canonical identity,
including project slug for project snippets. Only expanded closures enter the
baseline. Listed and triggered knowledge and its admitted prerequisites remain
on demand unless an expanded closure itself requires them. Merely carrying
listed maintain-knowledge and its authoring-format required read does not
promote either to baseline.

The company project index controls the combined CI company-skill rendering. Its compression
`off` decision makes both layers prose; otherwise publication consumes each
source position's eligibility, unit state and framing decision under
`project/instrukt/spec/feature/publication/compressed-units`. There is no
aggregate compression setting or company-only unit classifier; standalone
domain skills apply the same position-scope and unit-state contract under
their own domain index.

Company identity substitutions use only the committed company key, display name
and declared project slug, at the identity fields explicitly declared by the
company source contract. Unknown or absent identity fields are findings before
output mutation. Substitution supplies data to authored text; it creates no
instructional paragraph, arbitrary document import or general prose rewriter.

### Company source model

Company generation uses the ordinary project source/index; committed
entrypoints, company documentation validation/discovery/reads/publication, unit
and skill planning and candidate reproduction use the same ordinary company
source model. Local generation and integration render company-project
entrypoints only, without the release base. The base participates only in the
CI skill's declared body and its skill validation; CI is the sole skill-output
writer.
Knowledge-proposal source-format admission follows the owning company contract
(`project/instrukt/spec/feature/company/conversations`), and candidate admission
follows `project/instrukt/spec/feature/workflow/integration-gate`.

There is one company source model and one renderer, with no company-only
parser, selection or passage injection, adapter or fallback.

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
  delivered own documents and their transitive own prerequisites within the
  installed skill, under the reference-boundary contract of
  `project/instrukt/spec/feature/docs/snippet-validation`, stripping frontmatter
  (`project/instrukt/spec/feature/docs/progressive-retrieval`) and filtering
  pending snippets, companion files, and planned blocks through the
  current-contract lens (`project/instrukt/spec/feature/docs/pending-documentation`);
  pending content is not exported. A required prerequisite withheld by that
  lens remains a finding under the reference-boundary contract.
- **Inlined documents, listed documents, and triggered procedures.**
  - Each `expanded` document and its transitive own required reads appear in
    full inside `SKILL.md`, in index order, each prerequisite before the
    document that requires it and each once — held as its current, structurally
    admissible compressed unit when admitted by the domain index's compression
    scope (with its full prose written to `skills/<x>/references/<path>.md` and
    referenced from its unit heading), or in full prose inside `SKILL.md`
    otherwise (`project/instrukt/spec/feature/publication/compressed-units`).
  - Every other selected own document — `listed` entries, every delivered
    procedure of the domain carrying `activation_trigger` (discovered in the
    domain's procedures), and their transitive own required reads not already
    held in full in prose inside `SKILL.md` — is written 1-to-1 to
    `skills/<x>/references/<path>.md`, where `<path>` is the document's path
    within the domain (for example `erpnext/procedure/prove-native-effect` maps
    to `references/procedure/prove-native-effect.md`).
  - `SKILL.md` lists each `listed` document by its `references/<path>.md` path
    and description, and lists each triggered procedure (not already held in
    full in `SKILL.md`) by its `references/<path>.md` path with its
    `when: <trigger>` cue (matching `project/instrukt/spec/feature/publication/agent-entrypoints`;
    position-index validation rejects triggered procedures in `listed` under
    `project/instrukt/spec/feature/docs/position-index`).
  - Local-runner event subscriptions (`subscriptions`) are excluded from
    domain skills; no Configured Responsibilities section is emitted
    (`project/instrukt/spec/domain/runner`).
- **Compressed units.** Domain skills apply publication's position-scope and
  per-source compressed-unit substitution contract
  (`project/instrukt/spec/feature/publication/compressed-units`), matching
  company skills: when the domain index does not set `compression: off`, each
  expanded source with a current, structurally admissible unit is rendered as
  that unit in `SKILL.md` (emitting the authored `Notation` section once before
  the first unit and writing full prose to `references/<path>.md`), a unit
  finding refuses the skill plan without mutating files, and `compression: off`
  renders every document in prose with no notation section.
- **Multi-vendor format.** The skill conforms to the open Agent Skills format
  as well as Claude's skill format (See Also), so clients of either install it
  from the repository by its folder.

### Structured references, required reads, and baseline note

The unified routine consumes the docs-owned standalone reference-boundary
verdict before transforming source reference sections
(`project/instrukt/spec/feature/docs/snippet-validation`). The same verdict
applies to rendering, checking and pre-merge validation for company and domain
skills. With a finding, publication reports it and writes or removes nothing.

- **Where carried documents resolve.** A carried document held in full in
  prose inside `SKILL.md` resolves to `SKILL.md`; every other carried document
  resolves 1-to-1 to a reference file relative to the skill root. Standalone
  domains retain `references/<path>.md`. Company-base prose uses
  `references/company-base/<path>.md`; company project prose uses
  `references/project/<project-slug>/<path>.md`. Distinct canonical identities
  remain distinct even when their relative source paths match. A baseline
  source rendered as a compressed unit has its full prose in that reference
  file and its heading points there. No emitted reference names an unwritten
  file, a computer home or an instrukt checkout.
- **Structured slots only.** Only structured reference slots (`SKILL.md`'s
  listed and triggered index, `## Required reads`, and `## See Also`) are
  parsed and rewritten. Free prose is never scanned or rewritten for snippet
  IDs, links, or commands (`general/principle/intelligence-boundaries`).
- **`## Required reads` in `SKILL.md` vs. `references/`.** In contrast to
  `project/instrukt/spec/feature/docs/progressive-retrieval`, which strips
  `## Required reads` on single-snippet reads:
  - In `SKILL.md`, `## Required reads` is stripped from inlined documents
    only after their complete prerequisites have passed validation and are
    carried within the skill.
  - In each `references/<path>.md` file, `## Required reads` is retained with
    each carried document rewritten to `SKILL.md` or its source-qualified
    reference location; a bare admitted baseline read resolves to `SKILL.md`.
- **`## See Also`.** Retained in both `SKILL.md` and `references/<path>.md`,
  with carried documents rewritten to their internal locations and bare
  own-domain reads rewritten to `SKILL.md`.
- **Final document locations.** Carried identities resolve once through the
  complete final location map. The same map supplies listed/triggered entries,
  required reads and full-prose pointers after per-source compression decisions.
  Each source has one full-prose representation, inlined or carried as a file.

### Authored common reading guidance

The common authored text is `docs/_assets/publication/knowledge-reading.md`.
Its `Navigation` and `Notation` H2 sections are the exact release assets consumed
by publication, excluding their headings. The file is rendering material, not
another knowledge-body layer or a company-specific base. It is shipped from
the rendering release's committed source; a missing or unreadable asset is a
rendering finding, with no Rust-prose or local-home fallback.

Publication emits `Navigation` once in the final output opening and supplies
actual canonical identity/location rows from the final map. After combined
selection and per-source compression decisions, it emits `Notation` once before
the first actual compressed unit if any source contributes a unit, and omits
it when the entire final output is prose. The two sections are not independently
injected per layer, and company-base contains no duplicate generic reading
lesson. Notation meaning, scope, unit state and framing remain supplied by
`project/instrukt/spec/feature/publication/compressed-units`.

Every rendering that uses this reading guidance consumes the same authored
source. Output-specific paths and identity values come from that output's
actual available documents: skills use internal packaged locations, and local
entrypoints use their actual source/retrieval locations. The consumer provides
labels, rows, data values and serialization, not complete instructional sections
as Rust strings. Generic instructional sections are sourced only from this
authored asset. Company-specific usage and description wording is supplied by
`project/instrukt/spec/feature/publication/company-plugin`.

### Uniform `@config` interpolation

- **Shipped generic value set.** Skill rendering resolves every
  `<!-- @config: ... -->` directive through configuration
  (`project/instrukt/spec/feature/configuration/interpolation`) against the
  shipped generic/skill value set
  (`project/instrukt/spec/feature/configuration/layered-configuration`), never
  the rendering computer's configuration, published home, or runtime session.
- **Admission before output.** Publication consumes the docs-owned admission
  verdict from `project/instrukt/spec/feature/docs/snippet-validation` for
  both company and domain skills. It applies no output plan when that verdict
  contains findings.
- **Deterministic inputs.** Rendering depends on the repository checkout,
  existing catalog/version state and the instrukt release, including its
  committed company-base and common reading assets. The same inputs produce
  identical bytes. No ambient home or moving documentation source is an input.

### Version, plugin catalog, coexistence, and symlink confinement

<!-- planned-change:fix-skill-catalog-installs-whole-repository -->
- **Version and catalog-entry updates.** Each skill-enabled domain position
  has its own entry named `<x>` in `.claude-plugin/marketplace.json` at the
  repository's root, following the content-change patch version rule and
  existing-entry preservation contract of
  `project/instrukt/spec/feature/publication/company-plugin` (with the domain
  name and description in place of the company's).
<!-- change:fix-skill-catalog-installs-whole-repository -->
- **Version and catalog-entry updates.** Each skill-enabled domain position
  has its own entry named `<x>` in `.claude-plugin/marketplace.json` at the
  repository's root, following the delivered-folder, patch version and
  existing-entry preservation contracts of
  `project/instrukt/spec/feature/publication/company-plugin` (with the domain
  name and description in place of the company's).
<!-- /planned-change:fix-skill-catalog-installs-whole-repository -->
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
  symbolic link: a symbolic link at, above, or inside any declared source tree,
  authored release asset, committed `instrukt.yaml`, committed `company.yaml`,
  `skills/<name>/` (including opt-out removal), or
  `.claude-plugin/marketplace.json` is a finding naming the path and changes
  no file (`project/instrukt/spec/domain/publication`).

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
And a listed document requires an inlined domain document and another domain document with its own domain prerequisite, and also cites a carried domain document in its prose
When the operator has the repository's skills rendered
Then the repository holds the domain's complete prose skill at its root with the selected full documents in the main file and the other selected documents and their transitive own prerequisites as reference files
And the main file names each listed document by its reference path, names the triggered procedure with its trigger cue, and states once how to resolve inlined documents and carried snippet identities
And the listed document's required reads point to the main file for the inlined document and to internal reference files for its other prerequisites, while its inline prose is unchanged
And the plugin catalog lists the domain's skill at the repository's root and the hand-written skill is untouched
```

### UC-DP2: An operator receives generic configured text across skills

```gherkin
Given an operator keeps a skill-enabled documentation body whose document carries a configured-value placeholder with a shipped generic value
When the operator has the repository's skills rendered
Then the rendered skill holds the shipped generic text and carries no value from the local computer's configuration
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

### UC-DP5: An operator publishes a domain skill with compressed baseline units and opt-out

```gherkin
Given an operator keeps a domain's operating knowledge in a repository whose domain index includes its baseline in compression scope
And one expanded domain document has a current compressed unit while another expanded domain document has no unit
When the operator has the repository's skills rendered
Then the domain skill's main file holds the document with a current unit as that unit after one notation legend and points to its full prose under `references/`
And the full prose of that document is written to its reference file inside the skill
And the other expanded document is held in prose inside the main file
When the domain's index turns compression off and the operator renders the repository's skills again
Then every expanded document is held in prose inside the main file and no notation legend appears
```

### UC-DP6: A domain skill excludes local snippets and refuses internal or public dependencies on local snippets

```gherkin
Given a skill-enabled domain selects `visibility: local`, `visibility: internal`, and `visibility: public` documents in `index.yaml` alongside a triggered `visibility: local` procedure
When the operator has the repository's skills rendered
Then the rendered domain skill carries only the `internal` and `public` documents in `SKILL.md` and `references/`, omitting every `visibility: local` document and its reference file
When an `internal` or `public` domain document requires a `visibility: local` document or cites it in `See Also`
Then rendering reports the finding and leaves the existing skill and catalog unchanged
```

<!-- planned:fix-skill-catalog-installs-whole-repository -->
### UC-DP7: A member who installs a domain's skill from the catalog receives that skill alone

```gherkin
Given a repository holds a rendered domain skill, a domain document marked `visibility: local` and a hand-written skill
And its plugin catalog, rendered earlier, offers the domain's skill in a form that installs the whole repository
When the operator has the repository's skills rendered
Then a member who installs the domain's skill from the catalog receives the rendered skill's files and no other file of the repository
And the skill's version is one step higher, so a member who installed the earlier form is offered the new one
And rendering once more changes nothing
```
<!-- /planned:fix-skill-catalog-installs-whole-repository -->

## Known caveats

- A domain position deleted from the repository leaves any former skill folder
  and catalog entry until removed by its maintainer (opt-out removal acts on
  positions present in the repository whose index turns skill publication off).
- If a hand-written skill uses the exact name of a domain position in the same
  repository, that folder name is owned by the domain position; turning that
  domain position off removes that colliding folder and its catalog entry.
- Only Claude receives a plugin catalog (`.claude-plugin/marketplace.json`);
  other Agent Skills clients install directly from `skills/<name>/`.
<!-- planned-change:fix-skill-catalog-installs-whole-repository -->
- The caveats in `project/instrukt/spec/feature/publication/company-plugin`
  regarding rendering-release upgrades and Claude's client update and
  main-file handling apply equally to domain skills.
<!-- change:fix-skill-catalog-installs-whole-repository -->
- The caveats in `project/instrukt/spec/feature/publication/company-plugin`
  regarding rendering-release upgrades, what adding a catalog fetches, and
  Claude's client update and main-file handling apply equally to domain skills.
<!-- /planned-change:fix-skill-catalog-installs-whole-repository -->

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
