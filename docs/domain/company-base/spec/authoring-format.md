---
description: 'The self-contained format for company project knowledge: taxonomy, source-derived identity, snippet shape, selection and internal dependencies.'
---

# Company Knowledge Authoring Format — Spec

## What it is

The source format for company knowledge supplied through the ordinary project
source model. The company repository owns its facts under `docs/project/`.
Shared instructions live in the company-base domain; they are supplied with
the company's knowledge.

## Canonical fields

### Taxonomy and identity

Place each source beneath the taxonomy directory that matches its purpose.
Further folders organize the subject; their names are part of the identity.

| Directory | Purpose | H1 suffix | Required H2 sections |
| --- | --- | --- | --- |
| `principle/` | A guiding disposition and its tensions | `— Principle` | Principle, Rationale, Implications, Tensions |
| `concept/` | A thing the company needs to understand | `— Concept` | What, Why |
| `policy/` | A rule for the company's work | `— Policy` | Rules, Rationale, Scope, Enforcement, Exceptions |
| `procedure/` | Work a reader carries out | `— Procedure` | Goal, Preconditions, Steps, Outputs, Recovery |
| `design/` | The shape and behavior of a system | `— Design` | Purpose, Inputs/Outputs, Invariants, Primary flows, Failure modes |
| `spec/` | A precise company-owned contract | `— Spec` | What it is, Canonical fields |
| `adr/` | A durable architectural decision | `— ADR` | Context, Decision, Consequences |

The id of `docs/project/<taxonomy>/<rest>.md` is
`project/<project-slug>/<taxonomy>/<rest>`. The committed project layer's
`project` supplies `<project-slug>`; a company key and a project slug are not
interchangeable. The path supplies identity, type and scope: author none of
those as frontmatter fields. A company-base source has the identity
`company-base/<taxonomy>/<rest>`.

### Snippet shape and current truth

Start each source with YAML frontmatter carrying a non-empty, one-line
`description` of what it holds. Its first content line is one H1 ending in
the taxonomy's suffix above. Use the required H2 sections for that type and
subordinate headings for their parts. A repository's optional
`docs/project/schema.yaml` adds its own section requirements; read it when it
exists. An ADR also carries `date` and `number` frontmatter.

State what is true of the company now in the present tense. Keep previous
states in git history. Record company facts from their sources and distinguish
an unresolved fact from an established one. Operational settings, login
credentials, secret values and ignored local state belong outside the
knowledge documents.

### Selection

`docs/project/index.yaml` is the project's one source selection. Its
`expanded` list names snippet ids whose complete prerequisite closure belongs
in the baseline. Its `listed` list names ids offered on demand with their
descriptions. Select delivered snippets of this project only; a listed id
stays outside the expanded closure. Required reads provide depth beneath
that selection; indexes do not nest inside subject folders.

The company-base index selects its shared instructions independently. A
company index does not replace that selection. A document needed only by a
particular procedure is that procedure's required read rather than another
baseline or listing entry.

### References and prerequisites

Name a source by its canonical id. In `## Required reads` and `## See Also`,
write a same-repository snippet as a Markdown list item whose link text is
its exact id and whose relative target names its source file. Required reads
are the first H2 section when present and name prerequisites the reader needs
before using the document. Require a subject folder's overview when one
exists, then only additional prerequisites not already in that closure.
Keep the dependency graph acyclic.

Within the company's delivered knowledge, references resolve to company
project sources or the supplied company-base sources. Keep the authored body
self-contained within those sources, including every transitive prerequisite;
an outside doctrine collection or another company's project is not an
assumed read. Use a canonical id for a prose citation and a document's
Required reads for an actual prerequisite. Keep a mere related reading in
See Also rather than expanding what every reader must load.
