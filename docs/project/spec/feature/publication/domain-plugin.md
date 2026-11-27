---
description: Domain plugin — every domain position whose index does not turn skill publication off is published as a prose skill at its repository's root, rendered by the shared CI pipeline with a released instrukt from the position's own index, carrying the portable general documents it references, filled with generic values, and listed in the repository's plugin catalog beside every other skill.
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

The shared CI pipeline renders each skill with a released instrukt, from the
position's own index and documents, at the repository's root. The skill
carries the `general` documents it references that work without instrukt, and
reads generic text wherever a computer would fill in its own values. It is
listed in the repository's plugin catalog, in the layout and under the
version rule of a company's plugin
(`project/instrukt/spec/feature/publication/company-plugin`).

## Canonical fields

### Which positions are published as skills

- Each domain position is published as a skill unless its index turns skill
  publication off (`project/instrukt/spec/feature/docs/position-index`). The
  indexes of `general` and `sdlc` turn it off.
- A project position is never published as a skill. `general` is not
  published as a skill of its own. A company's knowledge is the company's
  plugin's (`project/instrukt/spec/feature/publication/company-plugin`).
- Skill publication is not the home publication that makes a position
  published on a computer (`project/instrukt/spec/domain/publication`). It
  neither changes nor depends on it.

### What a skill holds

Each published position is one skill in the folder `skills/<x>/` at the
repository's root, `<x>` being the position's name, outside any vendor's
folder. It holds the position's documents as a company's skill holds the
company's (`project/instrukt/spec/feature/publication/company-plugin`, What
the plugin holds), read from the position's index, with these differences:

- **The skill is named by the position**, and the main file's title is the
  position's name. The main file carries no company passage.
- **The description is the position's own**: the `description` its index
  carries, which says when an agent uses the position's knowledge.
- **Prose.** Each document is carried in its prose. A skill holds no
  compressed unit.
- **Portable `general` documents.** A `general` document that a carried
  document references, or that another carried `general` document references,
  is carried as a file of the skill when it is portable. Portable means its
  skill rendering holds no instrukt command and no machine-specific value. A
  `general` document that is not portable is not carried.
- **Any agent can install it.** The skill conforms to the open Agent Skills
  format as well as to Claude's skill format (See Also), so a client of either
  installs it from the repository by its folder.

### What the rendering does with the documents

- **Only delivered knowledge.** A snippet not yet delivered, a pending next
  version of a document and planned material are left out: the skill holds
  each document's live contract, and pending documentation never stops a
  rendering.
- **References.**
  - A reference to a document the skill carries names where the skill carries
    it.
  - A command that only loads a document becomes a read of the skill's file.
  - A reference to a document the skill does not carry becomes that
    document's plain name, and the rendering gives the author a notice naming
    the document and the reference.
- **Never a failure on a reference.** The rendering refuses nothing on the
  ground of a reference. Which references a position may make belongs to docs
  validation (`general/policy/referencing-doc-snippets`;
  `project/instrukt/spec/feature/docs/snippet-validation`).
- **Generic values.** Every configured-value placeholder in a carried document
  is filled from the generic value set instrukt ships, never from the
  rendering computer's values
  (`project/instrukt/spec/feature/configuration/interpolation`). A runtime
  step such as delegating to another agent reads as an instruction to use the
  agent's own runtime, and no text is written per vendor.
- **What it depends on.** The rendering depends only on the repository and the
  instrukt release that renders it. Two renderings of the same commit with
  the same release produce the same bytes.

### The version and the catalog entry

Each published skill has its own version and its own entry in
`.claude-plugin/marketplace.json` at the repository's root. Both follow the
rules of a company's plugin
(`project/instrukt/spec/feature/publication/company-plugin`, The version; The
catalog entry), read with the position's name in place of the company's key:

- The entry names the plugin by the position, gives the repository's root as
  its source, lists `skills/<x>/` as its one skill and carries the skill's
  version and description.
- A repository that publishes several positions holds one entry for each in
  the one catalog. Every other entry, and every other part of the catalog,
  keeps its value and its place.
- A repository without a catalog receives one listing the skills it
  publishes.

### Beside other skills

The folder `skills/<x>/` and the catalog entry `<x>` of each domain position
the repository holds are instrukt's, identified from the repository's own
positions:

- For a position published as a skill, they are written whole.
- For a position whose skill publication is off, they are removed.
- Every other folder under `skills/`, a hand-written skill included, and
  every other catalog entry are neither written nor removed.

### Who renders

In every publishing repository, the shared CI pipeline renders the skills
with a released instrukt. The command it invokes is not shown in agents' help
and is not offered to agents or people as a service. A skill is rendered for
a change that reaches the default branch, never on a feature branch. Where
the integrator is the default branch's one writer, the rendering reaches that
branch through the integrator
(`project/instrukt/spec/feature/workflow/integration-gate`).

## Use cases

### UC-DP1: An operator gives agents without instrukt a domain's operating knowledge as a skill they install from its repository

```gherkin
Given an operator keeps a domain's operating knowledge as a domain position in a repository that runs the shared pipeline
And the position's index selects some documents in full and lists others, and does not turn skill publication off, while another position's index does
And one of its documents refers to a general document that works without instrukt, and another to a general document that needs instrukt
And one of its documents holds a configured-value placeholder, and another holds material not yet delivered
And the repository holds a hand-written skill and a plugin catalog that lists another plugin
When a change to the position's documents reaches the repository's default branch
Then the default branch holds the domain's prose skill at the repository's root, carrying each selected document in full and each listed document as a file of its own named in its main file
And the skill carries the general document that works without instrukt, and names the other plainly while the operator receives a notice naming it
And the placeholder reads as the generic text instrukt ships, and the undelivered material is absent
And the catalog lists the domain's plugin with that skill, and the other plugin's entry as it was
And the hand-written skill is as it was, and the other position has no skill
```

## Known caveats

- The skill holds what the position's index selects. A position written for
  agents that work beside instrukt can hold documents its skill's readers
  cannot act on. Whether a position is published as a skill, and keeping its
  references working, is its author's.
- An id or a command named in a document's prose is carried as written.
- A position deleted from the repository leaves its former skill folder and
  catalog entry as they were. Its author removes them.
- Every caveat of a company's plugin about its version, the rendering
  release, Claude's update rule and Claude's handling of a skill's main file
  holds for a domain's skill
  (`project/instrukt/spec/feature/publication/company-plugin`, Known caveats).
  The exception is the one about branches that each render, since no branch
  renders a domain skill.
- Only Claude receives a catalog. Another agent installs the skill by its
  folder; no other vendor's manifest is written.

## See Also

- [project/instrukt/spec/feature/publication/company-plugin](company-plugin.md) — the skill layout, the version rule and the catalog entry.
- [project/instrukt/spec/feature/docs/position-index](../docs/position-index.md) — a position's index and its settings.
- [project/instrukt/spec/domain/publication](../../domain/publication.md) — the publication context.
- The open Agent Skills format: https://agentskills.io/specification
- Claude's formats, from its vendor: plugin catalogs https://code.claude.com/docs/en/plugin-marketplaces; plugin manifests and versions https://code.claude.com/docs/en/plugins-reference; skills https://code.claude.com/docs/en/skills.
