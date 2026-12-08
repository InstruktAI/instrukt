---
description: 'The self-contained authoring format and quality discipline for company knowledge under docs/project/: taxonomy, identity, shape, selection, references, and boundaries.'
---

# Company Knowledge Authoring Format — Spec

## What it is

The source format and authoring discipline for company knowledge kept under
`docs/project/` in the company's repository.

## Canonical fields

### Taxonomy and identity

Place each document beneath the taxonomy directory that matches its purpose.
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
`project/<project-slug>/<taxonomy>/<rest>`, where the `project` field in
`instrukt.yaml` (and existing ids in `docs/project/index.yaml`) supplies
`<project-slug>`; a company key and a project slug are not interchangeable.
The path supplies identity, type, and scope: author none of those in
frontmatter.

### Document shape and authoring judgment

Start each document with YAML frontmatter carrying a non-empty, one-line
`description` of what it holds. Its first content line is one H1 ending in the
taxonomy's suffix above. Use the required H2 sections for that type and
subordinate headings for their parts. If `docs/project/schema.yaml` exists,
follow its additional section requirements. An ADR also carries `date` and
`number` frontmatter.

Apply four authoring rules to every change:

- **One owner per fact.** Record each company fact in one document and refer
  to it by id elsewhere instead of copying it.
- **Earn new documents.** Update an existing document when a fact fits its
  subject; create a new document only for a distinct subject or decision that
  cannot live cleanly in an existing one.
- **Focused scope and present-tense truth.** State what is true of the company
  now in the present tense; leave past states and change narration in git
  history. Keep edits scoped to the stated outcome, and distinguish unresolved
  facts from established ones.
- **Stay inside company knowledge.** Document the company's business facts,
  operating policies, and documented company-side routes. Keep out of company
  documents: live operational state or bulky catalogs in baseline `expanded`
  knowledge; surface-specific UI or client mechanics (such as app-specific
  panels or single-client formatting); tool usage owned by separate domain
  skills; instructions directing one company agent to perform another role's
  work or overriding standing agent behavior; and operational settings, login
  credentials, secrets, or local state.

### Selection

`docs/project/index.yaml` is the repository's one source selection. Its
`expanded` list names document ids whose complete prerequisite closure belongs
in the baseline loaded for every session. Its `listed` list names ids offered
on demand with their descriptions. Select delivered documents of this
repository only, keep every `listed` id outside the `expanded` prerequisite
closure, and do not nest index files inside subject folders. A document needed
only by one procedure belongs in that procedure's `## Required reads` rather
than in `expanded` or `listed`.

### References and prerequisites

Name a document by its canonical id. In `## Required reads` and `## See Also`,
write each same-repository reference as a Markdown list item whose link text
is its exact id and whose relative target names its source file. Required
reads are the first H2 section when present and name prerequisites the reader
needs before using the document. Require a subject folder's overview when one
exists, then only additional prerequisites not already in that closure. Keep
the dependency graph acyclic.

Keep all references self-contained within the company's own documents,
including every transitive prerequisite; never reference external documentation
sets or other companies. Use a canonical id for a prose citation,
`## Required reads` for an actual prerequisite, and `## See Also` for mere
related reading.

<!-- planned:restore-snippet-visibility-gating -->
### Visibility

Every document carries an optional `visibility` frontmatter field naming the
audience allowed to read it, ordered from narrowest to widest:

| Value | Audience |
| --- | --- |
| `local` | Agents running on the company computer only; excluded from the published company skill |
| `internal` (default) | Company members and administrators, both on the company computer and in the published company skill |
| `public` | Outsiders too (such as help desk visitors); the only level an outsider-facing session reads |

Visibility is enforced by construction, never by asking an agent to hide text:

- **Visibility closure.** A document may require (`## Required reads`) only
  documents at its own visibility level or a more public one. A `public`
  document may require only `public` documents; an `internal` document may not
  require a `local` document.
- **Voice decides `public`.** A document is `public` when it is written to be
  read by an outsider, not because of its document type.
- **Source test.** What is already published externally (such as on the company
  website) is `public` when rewritten as clean reference prose for outsiders;
  what arrived privately or internally stays `internal` or `local`.
- **Never `public`.** People directories and private contact details, internal
  pricing or margins, customer data, internal tooling and host details,
  escalation paths, governance rules, draft or unannounced plans, and secrets
  are never `public`.
- **Mixed documents split.** When a document mixes public and internal
  material, split it into separate documents; until split, the stricter
  visibility level applies to the whole document.
- **`local` vs `internal`.** Use `local` for material that depends on resources
  present only on the company computer or operational details not meant for
  members' own AI clients; use `internal` (the default) for everything company
  members and their published company skill should read.
- **Default private when unsure.** When a document's classification is unclear,
  choose the more private level.
- **No staleness rule.** Visibility classifies audience, not freshness.
<!-- /planned:restore-snippet-visibility-gating -->
