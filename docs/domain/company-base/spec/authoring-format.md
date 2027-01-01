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

### Procedure shapes

Company procedures take one of three shapes depending on how they are invoked:

- **Plain SOP (`docs/project/procedure/` with no trigger):** A reusable
  operating procedure read on demand or required by other company procedures
  via `## Required reads`.
- **Triggered procedure.** Leave `activation_trigger` out by default. Every
  reader sees the cue. Use it only for a distinct operation the agent must
  recognize independently and would otherwise miss. Identify the exact
  request or situation and why a more specific instruction at the point of
  need cannot do the job. A caller or schedule already selects its work.
  Keep a triggered procedure out of `listed`. When changing a cue, check
  that readers can still reach the instructions they need in the skill.
- **Company-configured automated procedure (recurring schedule and/or
  company-scoped event subscriptions):** Configured operationally in
  committed `company.yaml` under `procedures.<key>` (never by writing schedules
  or subscriptions into company Markdown prose or frontmatter) and projected
  into **Company Capabilities** (active and paused routines plus company
  timezone).

  **Company Capabilities** shows what is configured. A routine's ID alone
  cannot tell you what it does, and an unlisted routine may still be
  available. If you lack the catalog or the relevant instructions, follow
  `company-base/procedure/route-work` for a handover before choosing or
  drafting a procedure. With those instructions available, compare the
  requested outcome with the routine's steps, outputs and recovery.
  - **Use the shared routine directly** when it does the work. If it
    consults company knowledge for a choice such as who receives a report,
    record the company's answer there and keep the shared procedure ID.
  - **Describe only the difference** when the company changes the workflow.
    For example, a planner may take over follow-up after the first report.
    Draft a `visibility: local` procedure under
    `docs/project/procedure/<name>.md` that names the shared routine in
    `## Required reads`, says what it handles and specifies the handoff.
    The local procedure is the single entry point. Keep the shared safeguards
    and the company's limits on outreach and changes to records intact.
  - **Write a separate routine** when the business process is genuinely
    different. Reuse smaller procedures where they apply. Keep automated
    procedures that depend on shared domain instructions `visibility: local`.

  Hand off operational changes to the documented live operations agent
  (for example `@office`) via `company-base/procedure/route-work`. That agent
  verifies the chosen procedure and its prerequisites are available on the
  company computer before enabling it in `company.yaml`.
  Cloud sessions leave configuration changes to that agent.

### References and prerequisites

Name a document by its canonical id. In `## Required reads` and `## See Also`,
write each same-repository reference as a Markdown list item whose link text
is its exact id and whose relative target names its source file. Required
reads are the first H2 section when present and name prerequisites the reader
needs before using the document. Require a subject folder's overview when one
exists, then only additional prerequisites not already in that closure. Keep
the dependency graph acyclic.

Keep all `internal` and `public` document references self-contained within the
company's own documents, including every transitive prerequisite; never
reference external documentation sets or other companies from `internal` or
`public` documents. A `visibility: local` procedure override running on the
company computer may require a shared domain procedure in `## Required reads`
because `visibility: local` excludes it from the published standalone company
skill. External links pointing to the company's own file storage are allowed in
prose or `## See Also` to cite where a source lives. Use a canonical id for a
prose citation, `## Required reads` for an actual prerequisite, and
`## See Also` for mere related reading.

### Source records

The company repository holds one dedicated top-level directory, `sources/`,
outside `docs/`, recording every source file handled during company material
ingestion. Each handled source has one YAML file named by the 64 lowercase
hexadecimal digits of the SHA-256 hash of its exact bytes:
`sources/<64-hex>.yaml`.

- **Identity decides sameness.** The content identity is `sha256:` followed by
  those 64 lowercase hexadecimal digits. An identity already recorded gets no
  second file and is not extracted again, whatever name it arrives under; a
  repeat under a further name adds that name to the existing entry. A changed
  file has a new content identity and receives a new entry naming the earlier
  entry it supersedes.
- **Entry fields.** Each entry records:
  - `identity` — `sha256:<64 lowercase hex>`;
  - `names` — every filename the source arrived under (hints only; the hash
    decides);
  - `size` — byte length of the source;
  - `handled_at` — RFC 3339 UTC timestamp when handled;
  - `disposition` — `accepted`, `rejected`, or `part-ignored`;
  - `reason` — the human's reason for the disposition;
  - `left_out` — optional notes of parts left out (recorded for `part-ignored`
    or partial exclusions so later runs keep them out unless revisited);
  - `produced` — canonical snippet ids produced from this source (empty list
    when rejected or nothing produced);
  - `location` — link or path where the original lives in the company's own
    storage, or `none` when no original is retained;
  - `supersedes` — optional earlier `sha256:<64-hex>` identity that a changed
    file replaces.
- **No raw material in the repository.** Handed files and archives are never
  committed. Rejection records the decision under `sources/` without
  saving the file as part of intake or deleting an existing original.
  For credentials, record only the reason for rejection without including
  any credential value.
- **Removal keeps history.** Keep the entry when the original is gone.
  Its knowledge stands until corrected or superseded. The entry alone
  cannot establish that an edition is still available or current.
- **Source citations.** Cite the preserved edition or state that no original
  was kept. When a location is restricted to a narrower audience, keep the
  reference in the authorized source record alone. Public guidance links
  only to an edition approved for public distribution. A document's
  visibility never grants access to the file it cites.
- **Committed beside knowledge.** Entries under `sources/` are committed,
  reviewed, and integrated on the same branch as the knowledge snippets they
  produced.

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
