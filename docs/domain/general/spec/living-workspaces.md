---
description: Route durable evolving work to scoped living workspaces, native working notes to the agent's environment, and workflow deliverables to their canonical store.
---

# Living Workspaces — Spec

## What it is

A living workspace holds evolving research, brainstorms, designs, comparisons
and handoffs across sessions and checkouts. Its material is non-authoritative;
canonical documentation carries the agreed contract
(`general/principle/documentation-first-development`).

## Canonical fields

- **Route by the material's purpose.** Durable evolving subject knowledge and
  identified input to collaboration or a concrete handoff belong in a living
  workspace. Regular planning, reasoning, experiments and disposable probes
  stay in the agent's native environment. A workflow's required plans,
  diagnoses and review findings stay in its canonical artifact store, drafts
  included (`general/principle/session-lifecycle`).
- **Choose one scope.** Project work belongs to that project's workspace
  scope; cross-project work belongs to global scope. Use the scope the
  assignment admits. A refused command returns to the dispatcher
  (`general/principle/trust-and-guardrails`).
- **The CLI owns the envelope.** Use `instrukt workspace` for registration,
  discovery and metadata changes. Use native tools for prose and supporting
  files (`general/principle/intelligence-boundaries`). The command's help
  supplies its selectors and metadata operations.
- **The entry is a living map.** The conventional entry document links the
  subject's current understanding, evidence, decisions, open questions and
  supporting files. Detailed material lives in topical files revised in
  place. Metadata status belongs to the CLI envelope, not a repeated prose
  header (`general/procedure/living-workspace`).
<!-- planned-change:restore-company-analysis -->
- **Knowledge stays with its subject.** Preserve findings, alternatives,
  material decisions, unresolved questions, contributors and source evidence.
  Session coordination and execution bookkeeping stay in their session or
  workflow records (`general/principle/intent-first-documentation`).
- **Extraction is selective.** The procedure owning the durable authority
  authors agreed material into canonical documentation and takes it through
  validation and independent review. The workspace records destinations;
  intelligence selects what is extracted
  (`general/procedure/doc-snippet-authoring`).
<!-- change:restore-company-analysis -->
- **Knowledge stays with its subject.** Preserve findings, alternatives,
  material decisions, unresolved questions, contributors, source evidence, and
  what came of the workspace's material. Session coordination and execution
  bookkeeping stay in their session or workflow records
  (`general/principle/intent-first-documentation`).
- **Extraction is selective.** The procedure owning the durable authority
  authors agreed material into canonical documentation and takes it through
  validation and independent review. The workspace records each extraction and
  repository read in its source record (`general/spec/source-records`);
  intelligence selects what is extracted
  (`general/procedure/doc-snippet-authoring`).
<!-- /planned-change:restore-company-analysis -->
- **Clones have their own home.** Repository checkouts follow
  `general/procedure/git-repo-ingestion`; a workspace may link the relevant
  source and revision without owning the checkout's lifecycle.
- **Allowed workspace content.** Shared working files contain no credentials
  or secrets.

## Known caveats

Workspace agreement alone makes no contract current. Durable docs,
implementation and workflow artifacts cite the canonical authority after
extraction, rather than a workspace path as current truth
(`general/policy/documentation-discipline`).

## See Also

- [general/procedure/living-workspace](../procedure/living-workspace.md)
