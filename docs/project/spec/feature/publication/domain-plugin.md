---
description: Domain plugin — a repository that owns a domain position publishes each position it chooses as a standalone skill at its root, rendered by instrukt from the position's own index and listed in the repository's plugin catalog beside every other skill, so an agent without a checkout or instrukt installs and updates it from the repository.
delivered_by:
  - domain-skill-publication
---
# Domain Plugin — Spec

## What it is

An agent that works without a checkout and without instrukt, such as a
business agent in the cloud, receives the operating knowledge of a domain
position (`docs/domain/<x>/`, such as `erpnext`) as a skill installed straight
from the repository that owns the position. The repository chooses which of
its domain positions it publishes. For each one, instrukt renders a skill at
the repository's root from the position's own index and documents, and lists
it in the repository's plugin catalog, in the layout and under the version
rule of a company's plugin
(`project/instrukt/spec/feature/publication/company-plugin`). The skill stands
alone: it carries every document it names and sends its reader to no
knowledge, pending documentation, local tool or configured value it does not
carry. A position the repository does not choose is never published.

## Canonical fields

### Which positions are published

- A repository publishes a domain position only when its committed content
  chooses that position, so a fresh clone renders what the repository's
  default branch renders. A position it does not choose is neither rendered
  nor checked nor reported. A repository that chooses none is left as it is.
- Only domain positions are published here. The general position and a
  project position are not, and a company's knowledge is the company's
  plugin's (`project/instrukt/spec/feature/publication/company-plugin`).
- A choice naming a domain position the repository does not hold, or one
  without an index, is a finding naming the choice.

### What the skill holds

Each published position is one skill in the folder `skills/<x>/` at the
repository's root, `<x>` being the position's name, outside any vendor's
folder. It holds the position's documents as a company's skill holds the
company's (`project/instrukt/spec/feature/publication/company-plugin`, What
the plugin holds), read from the position's index, with these differences:

- **The skill is named by the position**, and the main file's title is the
  position's name. The main file carries no company passage.
- **The description is the position's own**: the `description` its index
  carries, which says when an agent uses the domain's knowledge.
- **Every document comes from the position.** Each `expanded` document, each
  `listed` document and each required read they reach is a document of the
  position, carried as the company's skill carries the company's.
- **Any agent can install it.** The skill conforms to the open Agent Skills
  format as well as to Claude's skill format (See Also), so a client of either
  installs it from the repository by its folder.

### What the documents may say

The skill stands alone. Each rule by which a company's knowledge stands alone
(`project/instrukt/spec/feature/publication/agent-entrypoints`, Company home
entrypoint, The company's knowledge stands alone) holds for the position's
documents, read with the position in place of the company's documents: a
reference to a document of another position — `general`, `sdlc`, another
domain or a project — or to a file outside the position is a finding naming
the document and the reference, and so are `@config`, `@exec` and `@include`.
The skill adds these, each naming the document and what is wrong:

- **Only delivered knowledge.** A snippet not yet delivered, a pending next
  version of a document and planned material are never carried: the skill
  holds each document's live contract. A carried document that requires or
  references a snippet not yet delivered is a finding.
- **No local tool.** A document the skill carries that directs its reader to
  run instrukt — to read documentation through it or to act through its
  commands — is a finding, since the skill's reader has no instrukt.
- **Frontmatter.** Frontmatter that is not a YAML mapping, in any document the
  skill carries, is a finding.

With a finding in any published position, no file is written or removed.

### The version and the catalog entry

Each published skill has its own version and its own entry in
`.claude-plugin/marketplace.json` at the repository's root, under the rules
of a company's plugin (`project/instrukt/spec/feature/publication/company-plugin`,
The version; The catalog entry), read with the position's name in place of
the company's key:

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
other catalog entry are neither written nor removed. Choosing a position
claims its folder.

### Rendering, checking and validating

A caller asks for a rendering, a check or a validation of a repository's
published skills, with the meanings and the guarantees a company's plugin has
for each (`project/instrukt/spec/feature/publication/company-plugin`,
Rendering, checking and validating; What the rendering is a function of). The
three cover every position the repository publishes together and report the
same findings. The caller names no position: the repository's choice decides
them. The command that asks for each is the publication context's
(`project/instrukt/spec/domain/publication`).

A repository's published skills are rendered onto its default branch as its
changes are integrated (`project/instrukt/spec/feature/workflow/integration-gate`).

## Use cases

### UC-DP1: An operator gives agents without instrukt a domain's operating knowledge as a skill they install from its repository

```gherkin
Given an operator keeps a domain's operating knowledge as a domain position in its repository, with an index that selects some documents in full and lists others
And the repository chooses to publish that position, and holds another domain position it does not publish
And the repository holds a hand-written skill and a plugin catalog that lists another plugin
When the operator has the repository's domain skills rendered
Then the repository holds the domain's skill at its root, carrying each selected document in full and each listed document as a file of its own named in its main file
And nothing the skill names lies outside it
And the catalog lists the domain's plugin with that skill, and the other plugin's entry as it was
And the hand-written skill is as it was, and the unpublished position has no skill
But when a document refers to another position's knowledge or tells its reader to run instrukt
Then the rendering reports the document and the reference, and no file is changed
```

## Known caveats

- The skill holds what the position's index selects. A position written for
  agents that work beside instrukt can hold documents its skill's readers
  cannot act on; which documents a published position holds is its owner's.
- Every caveat of a company's plugin about its version, the catalog serving
  the previous skill until the next rendering, the rendering release, Claude's
  update rule and Claude's handling of a skill's main file holds for a domain's
  skill (`project/instrukt/spec/feature/publication/company-plugin`, Known
  caveats).
- Only Claude receives a catalog. Another agent installs the skill by its
  folder; no other vendor's manifest is written.

## See Also

- [project/instrukt/spec/feature/publication/company-plugin](company-plugin.md) — the skill layout, the version rule, the catalog entry and the three requests.
- [project/instrukt/spec/feature/publication/agent-entrypoints](agent-entrypoints.md) — the rules by which a body of knowledge stands alone.
- [project/instrukt/spec/domain/publication](../../domain/publication.md) — the publication context.
- The open Agent Skills format: https://agentskills.io/specification
- Claude's formats, from its vendor: plugin catalogs https://code.claude.com/docs/en/plugin-marketplaces; plugin manifests and versions https://code.claude.com/docs/en/plugins-reference; skills https://code.claude.com/docs/en/skills.
