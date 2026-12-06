---
description: Composition of ordinary documentation, embedded release sources, standalone skill assembly and company consumers across their owning contexts.
---
# Knowledge Publication — Design

## Required reads

- [project/instrukt/design/architecture/overview](overview.md)

## Purpose

Compose CI standalone skill publication and project-only local company
entrypoints through the ordinary documentation model. Each participating rule
remains in its owning
domain spec; this design owns the crossings and their sequence
(`sdlc/policy/domain-ownership`).

## Inputs/Outputs

<!-- planned-change:company-yaml-committed-capabilities -->
| Supplier | Consumer input | Owning contract |
| --- | --- | --- |
| Configuration | Committed identity/metadata and shipped generic values | `project/instrukt/spec/domain/configuration` |
| Publication release source | Explicit compiler company-base inventory/index/schema/units/metadata for CI skill targets | `project/instrukt/spec/domain/publication` |
| Docs | Ordinary source model and admitted selection with structured reference slots | `project/instrukt/spec/domain/docs` |
| Publication | Entry-point-only operation and separate skill publication plan | `project/instrukt/spec/domain/publication` |
| Company | Proposal admission using the ordinary source classification | `project/instrukt/spec/domain/company` |
| Repository | Generation and adoption invoking publication | `project/instrukt/spec/domain/repository` |
| Workflow | Exact tree comparison and candidate admission | `project/instrukt/spec/domain/workflow` |
<!-- change:company-yaml-committed-capabilities -->
| Supplier | Consumer input | Owning contract |
| --- | --- | --- |
| Configuration | Committed identity/metadata, offline non-secret `company.yaml` capability projection and shipped generic values | `project/instrukt/spec/domain/configuration` |
| Publication release source | Explicit compiler company-base inventory/index/schema/units/metadata for CI skill targets | `project/instrukt/spec/domain/publication` |
| Docs | Ordinary source model and admitted selection with structured reference slots | `project/instrukt/spec/domain/docs` |
| Publication | Entry-point-only operation and separate skill publication plan | `project/instrukt/spec/domain/publication` |
| Company | Proposal admission using the ordinary source classification | `project/instrukt/spec/domain/company` |
| Repository | Generation and adoption invoking publication | `project/instrukt/spec/domain/repository` |
| Workflow | Exact tree comparison and candidate admission | `project/instrukt/spec/domain/workflow` |
<!-- /planned-change:company-yaml-committed-capabilities -->

## Invariants

Normal local
outputs use only company-owned project knowledge; the CI skill operation alone
consumes the explicit base/project composition. Consumers use the same ordinary
source model without equating these source sets. Each source, admission, state
and output rule is owned once by its domain
(`sdlc/principle/domain-driven-design`).

CI consumes the skill operation. Local generation, hooks and integration consume
the entrypoint operation. Home sync consumes committed ordinary project sources.
The three callers share owner contracts without acquiring each other's effects.
The generated-output writer authority belongs to `general/policy/commits` and
the reviewed shared workflow, not the rendering library.

## Primary flows

<!-- planned-change:company-yaml-committed-capabilities -->
### Standalone output

1. Publication captures admitted ordinary repository sources and configuration's
   committed identity facts. The CI company-skill target additionally receives
   the explicit compiler release value through its source contract.
2. Publication selects the enabled body and supplies its ordinary source values
   to docs. Docs returns its admitted selection or findings.
3. Publication consumes unit decisions, constructs the output's final prose map,
   transforms structured slots and assembles authored framing.
4. Publication compares owned skill contents, merges catalog changes and returns
   one repository plan. Render applies it; check and validate remain read-only.

### Company entrypoint and publication

Repository generation supplies company-owned ordinary project sources to
publication's local entrypoint operation. Local commits and workflow reproduction
call that operation against their own tree views. Home sync validates and
publishes that project position through the ordinary owner-scoped transaction;
normal discovery and reads use its existing published source contract.
Local unit inspection and compression decisions consume the same project-only
input. No company-base source or description enters these crossings.
Normal inventory admission is supplied by its one source owner; consumers add
no duplicate inclusion rule or alternative reader.
<!-- change:company-yaml-committed-capabilities -->
### Standalone output

1. Publication captures admitted ordinary repository sources, configuration's
   committed identity facts and, for a company target, the committed
   `company.yaml` bytes under the same symlink-confinement boundary so
   configuration projects its non-secret capability facts offline without
   consulting machine-local configuration or secrets. The CI company-skill
   target additionally receives the explicit compiler release value through its
   source contract.
2. Publication selects the enabled body and supplies its ordinary source values
   to docs. Docs returns its admitted selection or findings.
3. Publication consumes unit decisions, constructs the output's final prose map,
   transforms structured slots, assembles authored framing and appends the
   shared rendered Company Capabilities section for company targets whenever at
   least one capability group is non-empty.
4. Publication compares owned skill contents, merges catalog changes and returns
   one repository plan. Render applies it; check and validate remain read-only.

### Company entrypoint and publication

Repository generation supplies company-owned ordinary project sources and the
initial committed `company.yaml` to publication's local entrypoint operation.
Local commits and workflow reproduction call that operation against their own
tree views, projecting non-secret Company Capabilities from committed
`company.yaml` through configuration's offline contract and failing closed on
an absent, invalid or symlinked document. Home sync validates and publishes
that project position through the ordinary owner-scoped transaction; normal
discovery and reads use its existing published source contract. Local unit
inspection and compression decisions consume the same project-only input. No
company-base source or description enters these crossings. Normal inventory
admission is supplied by its one source owner; consumers add no duplicate
inclusion rule or alternative reader.
<!-- /planned-change:company-yaml-committed-capabilities -->

### Knowledge proposals

The company owner obtains the knowledge-source classification from publication
after its recorded-company/speaker/proposal checks. Runner consumes the company
answer, and workflow composes the candidate under its existing exact-head rules.
No renderer or source classifier makes a permission decision on their behalf.

## Failure modes

A source, admission or confinement finding crosses back to the invoking caller
before output application. Existing committed/generated/published outputs remain
available under their owners' failure contracts. An unready company repository
is not interpreted as an empty ordinary source body. Preparing its authored
sources and choosing its upgrade order remain that repository's reviewed
operational work; the renderer supplies no semantic migration or fallback.

Filesystem application has the per-file atomicity publication contracts, not a
transaction across repository files. A failed application is reported with its
completed effects; a later invocation captures a fresh view and recomputes.

## See Also

- [project/instrukt/spec/domain/context-map](../../spec/domain/context-map.md)
- [project/instrukt/spec/domain/docs](../../spec/domain/docs.md)
- [project/instrukt/spec/domain/publication](../../spec/domain/publication.md)
