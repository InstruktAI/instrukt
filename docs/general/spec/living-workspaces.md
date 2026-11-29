---
description: Route durable evolving work to scoped living workspaces, native working notes to the agent's environment, and workflow deliverables to their canonical store.
delivered_by: [project-third-party-and-global-research]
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
  included (`general/policy/artifact-scope`).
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
- **Knowledge stays with its subject.** Preserve findings, alternatives,
  material decisions, unresolved questions, contributors and source evidence.
  Session coordination and execution bookkeeping stay in their session or
  workflow records (`general/principle/intent-first-documentation`).
- **Extraction is selective.** The procedure owning the durable authority
  authors agreed material into canonical documentation and takes it through
  validation and independent review. The workspace records destinations;
  intelligence selects what is extracted
  (`general/procedure/doc-snippet-authoring`).
- **Clones have their own home.** Repository checkouts follow
  `general/procedure/git-repo-ingestion`; a workspace may link the relevant
  source and revision without owning the checkout's lifecycle.
- **Working material stays secret-free.** Shared files carry no credentials or
  secrets (`general/principle/trust-and-guardrails`).

## Known caveats

Workspace agreement alone makes no contract current. Durable docs,
implementation and workflow artifacts cite the canonical authority after
extraction, rather than a workspace path as current truth
(`general/policy/documentation-discipline`).

## See Also

- [general/procedure/living-workspace](../procedure/living-workspace.md)
