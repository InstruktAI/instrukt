---
description: Domain plugin — every domain position whose index does not turn publication off is published by its repository as a skill at the repository's root, rendered by the integrator on integration from the position's own index and listed in the repository's plugin catalog beside every other skill, so an agent without a checkout or instrukt installs and updates it from the repository.
delivered_by:
  - domain-skill-publication
---
# Domain Plugin — Spec

## What it is

An agent that works without a checkout and without instrukt, such as a
business agent in the cloud, receives the operating knowledge of a domain
position (`docs/domain/<x>/`, such as `erpnext`) as a skill installed straight
from the repository that owns the position. Every domain position is
published as a skill unless its own index turns publication off. In a
repository whose changes land through the standing integrator, the integrator
renders each published skill at the repository's root from the position's own
index and documents, as changes are integrated. Each skill is listed in the
repository's plugin catalog, in the layout and under the version rule of a
company's plugin (`project/instrukt/spec/feature/publication/company-plugin`).

## Canonical fields

### Which positions are published

- Each domain position is published as a skill unless its index turns
  publication off (`project/instrukt/spec/feature/docs/position-index`). A
  position whose index turns it off is neither rendered nor checked nor
  reported.
- The indexes of `general` and `sdlc` turn publication off. `general` is never
  published as a skill here.
- A project position is never published as a skill, and a company's knowledge
  is the company's plugin's
  (`project/instrukt/spec/feature/publication/company-plugin`).

### What the skill holds

Each published position is one skill in the folder `skills/<x>/` at the
repository's root, `<x>` being the position's name, outside any vendor's
folder. It holds the position's documents as a company's skill holds the
company's (`project/instrukt/spec/feature/publication/company-plugin`, What
the plugin holds). It reads them from the position's index, with these
differences:

- **The skill is named by the position**, and the main file's title is the
  position's name. The main file carries no company passage.
- **The description is the position's own**: the `description` its index
  carries, which says when an agent uses the position's knowledge.
- **Exactly what the index selects.** Each `expanded` document, each `listed`
  document and each required read they reach within the position is carried
  as the company's skill carries the company's. Nothing else selects,
  describes or prefaces the skill's content.
- **Any agent can install it.** The skill conforms to the open Agent Skills
  format as well as to Claude's skill format (See Also), so a client of either
  installs it from the repository by its folder.

### What the rendering does with the documents

- **Only delivered knowledge.** A snippet not yet delivered, a pending next
  version of a document and planned material are left out: the skill holds
  each document's live contract, and pending documentation never stops a
  rendering.
- **No reference rule of its own.** Skill publication refuses no rendering on
  the ground of a reference and rewrites no reference. Which references a
  position may make, and which directives a document a published skill
  carries may hold, belong to docs validation
  (`project/instrukt/spec/feature/docs/snippet-validation`).
- **What it depends on.** The rendering depends only on the repository and
  the instrukt release that renders it. No home, configuration layer or
  environment enters it, and a fresh clone renders the same bytes.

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

The folder of each published position is instrukt's and is written whole.
Every other folder under `skills/`, a hand-written skill included, and every
other catalog entry are neither written nor removed. Publishing a position
claims its folder.

### When the skills are rendered

In a repository whose changes land through the standing integrator, the
integrator renders the published skills into each candidate as changes are
integrated, and promotes no candidate whose skills do not render
(`project/instrukt/spec/feature/workflow/integration-gate`). The integrator is
the rendering's only caller. Nothing it invokes for this is offered to agents
or people as a command.

## Use cases

### UC-DP1: An operator gives agents without instrukt a domain's operating knowledge as a skill they install from its repository

```gherkin
Given an operator keeps a domain's operating knowledge as a domain position in a repository whose changes land through the standing integrator
And the position's index selects some documents in full and lists others, and does not turn publication off, while another position's index does
And one of its documents holds material not yet delivered
And the repository holds a hand-written skill and a plugin catalog that lists another plugin
When a change to the position's documents is integrated onto the repository's default branch
Then the default branch holds the domain's skill at the repository's root, carrying each selected document in full and each listed document as a file of its own named in its main file
And the skill holds the documents' delivered contract without the undelivered material
And the catalog lists the domain's plugin with that skill, and the other plugin's entry as it was
And the hand-written skill is as it was, and the other position has no skill
```

## Known caveats

- The skill holds what the position's index selects. A position written for
  agents that work beside instrukt can hold documents its skill's readers
  cannot act on. Whether a position is published, and which documents it
  holds, is its owner's.
- A reference that docs validation admits, such as one to a `general`
  document, is carried as written. A reader without instrukt cannot open it.
- An id or a command named in a document's prose or code spans is carried as
  written.
- A repository whose changes do not land through the standing integrator gets
  no rendered skill.
- Every caveat of a company's plugin about its version, the rendering
  release, Claude's update rule and Claude's handling of a skill's main file
  holds for a published skill
  (`project/instrukt/spec/feature/publication/company-plugin`, Known caveats).
- Only Claude receives a catalog. Another agent installs the skill by its
  folder; no other vendor's manifest is written.

## See Also

- [project/instrukt/spec/feature/publication/company-plugin](company-plugin.md) — the skill layout, the version rule and the catalog entry.
- [project/instrukt/spec/feature/docs/position-index](../docs/position-index.md) — a position's index and its settings.
- [project/instrukt/spec/domain/publication](../../domain/publication.md) — the publication context.
- The open Agent Skills format: https://agentskills.io/specification
- Claude's formats, from its vendor: plugin catalogs https://code.claude.com/docs/en/plugin-marketplaces; plugin manifests and versions https://code.claude.com/docs/en/plugins-reference; skills https://code.claude.com/docs/en/skills.
