---
description: Structural validation of a project's documentation with `instrukt docs validate` — what is checked, the findings and notices it reports, and how the exit status reflects them.
---

# Snippet Validation — Spec

## What it is

`instrukt docs validate [paths]` checks a project's documentation against the
snippet contract (`general/spec/snippet-authoring-schema`), the position
indexes (`project/instrukt/spec/feature/docs/position-index`) and the
effective schema of each snippet
(`project/instrukt/spec/feature/docs/snippet-schema`), and reports every
finding and notice. It is structural only: it judges shape, placement and form, never the
meaning of the prose (`general/principle/intelligence-boundaries`). It reads
the working tree of the repository it runs in, so a developer or agent can
check documentation before committing, and it changes nothing.

## Canonical fields

### Scope of a run

- Without paths: every snippet, position index, position schema and
  companion under the repository's `docs/`.
- With paths: only the named files, plus the cross-snippet checks those files
  take part in.
- Directories whose name starts with `_` are skipped.
- `docs/domain/<x>/workflow/` is a non-snippet directory. Its `workflow.yaml`
  manifest (`orchestrator`, `requires`, `roles`) is validated against the
  workflow schema, rather than snippet taxonomy and frontmatter.

`docs/_compressed/`, where a repository keeps its compressed units, is one of
the skipped directories: a unit is no snippet, and validation reports nothing
about it. Publication's checkout unit checks include `instrukt docs units`,
the renderings, sync and the separate `instrukt docs budget` command
(`project/instrukt/spec/feature/publication/compressed-units`). Runtime size
caps do not affect the outcome of snippet validation.

Structural index validation consumes the field contract in
`project/instrukt/spec/feature/docs/position-index`, including the domain-only
boolean `skill` input. Admitting that field changes no company-repository
classification or legacy validation exemption.

### Checks

| Family | A finding when |
| --- | --- |
| Identity | the path yields no identity (outside `docs/system/`, `docs/domain/<x>/` and `docs/project/`; an unknown taxonomy directory; a file directly under `docs/domain/`; a project snippet in a repository whose `instrukt.yaml` declares no `project`); a domain folder carries a reserved name (`system`, `project`); classification fields are authored in frontmatter |
| Frontmatter | `description` is missing; `visibility` is not `local`, `internal`, or `public`; a procedure-only field sits on another type; `subscriptions` and `activation_trigger` both appear; `parameters` appears without an explicit or subscription-default role or is malformed; an `adr` lacks `date` or `number`; `eval` is not a boolean |
| Procedures | a non-subscribed workflow or project procedure has a `role` absent from its `workflow/workflow.yaml` role list; two procedures declare the same `role`; an entry procedure requires a procedure of its own group folder that carries no root frontmatter |
| Structure | the H1 is missing, not first, or does not end with `— <Type>`; a required H2 section of the effective schema is missing; an H2 outside it appears; `See Also` is not last (`project/instrukt/spec/feature/docs/snippet-schema`) |
| References | `## Required reads` not at H2; a Required reads entry that is not one snippet id, a same-repository link whose text is one snippet id, or one bare domain name; an id that resolves to no snippet; a bare name that is neither `system` nor a domain of the validated repository or published on the computer, or names a domain without `index.yaml`; a See Also entry starting with an id that resolves to no snippet; a reference link in Required reads or See Also whose text is not one snippet id, whose target is missing, outside the working tree or not that id's file, or whose id belongs to another repository; a snippet referenced by path (`@…`, or a path to a snippet file) outside code and these reference links; a Required reads entry, an id or a bare domain name, or a See Also entry, opening with an id or carrying a linked id, that names a position its snippet may not reference: from `system` anything but `system`, from `general` anything but `general` or `system`, from another domain another domain (other than `general`) or a project, from a project another project (`general/policy/referencing-doc-snippets`); the finding names the reference and the positions its snippet may reference; a Required reads entry (direct snippet id or bare-domain read expanding through that domain's `expanded` closure) whose target has a narrower `visibility` than the referring snippet (`local` < `internal` < `public`, `general/spec/snippet-authoring-schema`), reported as `reference-visibility-invalid` naming the source visibility, target reference, and target visibility |
| Required-reads hygiene | a required read already implied by the closure of another required read of the same snippet; the finding names the read that implies it |
| Position index | as `project/instrukt/spec/feature/docs/position-index` lists |
| Schema | a `schema.yaml` finding as `project/instrukt/spec/feature/docs/snippet-schema` lists |
| Pending | `delivered_by` is not a non-empty list of slugs; a companion, planned or change marker names a slug of invalid form; planned markers are inline, nested, unbalanced or overlapping |
| Directives | an `@exec` or `@include` directive in a snippet or companion, naming its command or path; a `@config` directive with a `runtime.*` path in a snippet rendered into a global agent file — reached through `docs/system/index.yaml`'s `expanded` closure or `agents`; any `@config` directive in a snippet the repository's committed `AGENTS.md` renders in full (`project/instrukt/spec/feature/publication/agent-entrypoints`) |

A todo slug is checked for form only. Whether it names an existing todo is
checked as well when the `todos` module is on, by asking that module without
creating state files or taking the state writer lock
(`project/instrukt/spec/feature/work/state-database`). A build computer
(`project/instrukt/spec/feature/runner/build-computers`) omits that check, since
todos of the project may be recorded on another computer. Passing
`--no-todo-lookup` omits that existence check while keeping slug-form,
pending-marker, workflow-role and all other structural checks
(`project/instrukt/policy/testing`).

With todos enabled, only procedures the selected workflow dispatches must name
a role declared by that workflow. Subscribed procedures are independent of that
list, even when todos is enabled; events operate with their declared roles
without enabling todos. Core declares the workflow-role lookup interface and
the CLI wires its todos implementation. That workflow-domain publication check
and role-list lookup run only when the project explicitly declares
`workflow.domain` or contains a non-subscribed project procedure declaring a
`role`. With todos off that lookup does not run.

Advisory routine defaults (`default_schedule`, optional
`default_catch_up: once | skip`, and `default_subscriptions` in frontmatter,
`general/spec/snippet-authoring-schema`) follow the same structural validation
boundary:

- `default_schedule`, `default_catch_up`, and `default_subscriptions` are
  accepted only on `procedure` snippets under `docs/domain/<x>/procedure/` or
  `docs/project/procedure/`, never on non-procedure snippet types and never in
  `docs/system/`.
- `default_schedule` must be a valid five-field cron expression;
  `default_catch_up` is permitted only beside `default_schedule` and accepts
  only `once` or `skip`.
- `default_subscriptions` must be a non-empty list of shared validated event
  type patterns (exact dotted name, whole-segment prefix `.*`, or `*`).
- Because these fields are strictly advisory catalog metadata (never activating
  execution on their own), they do not conflict with `activation_trigger`,
  `subscriptions`, or each other, and do not change launch-root or
  index-selection rules.

Jailed execution front-matter declarations (`project/instrukt/spec/feature/runner/procedure-isolation`) follow the same structural validation boundary:

- Jailed execution and allowed-tool declarations are accepted only on
  `procedure` snippets (never on non-procedure snippet types).
- A jailed procedure must declare a non-empty, well-formed list of allowed
  tools/commands; empty, malformed, or unrecognized jail declarations are
  reported as front-matter findings and fail validation non-zero.

Procedure `dispatch` is removed from frontmatter. Selection is validated in
`agents.yaml` under `project/instrukt/spec/feature/configuration/agent-selection`;
model names are open, never checked against a compiled adapter catalogue. `requires` is not snippet frontmatter: it is the project
layer's configuration key naming the modules the flavor needs. `docs validate`
and `sync` report a configuration finding when it names a module that is off
under the effective switches (project over global), not the global layer in
isolation. A workflow flow definition's separate top-level `requires` list names
runtime capabilities under `project/instrukt/spec/feature/workflow/workflow-definition`;
it is not that module list or snippet frontmatter.
### Skill-enabled reference boundary

Docs owns the standalone documentation reference-boundary verdict consumed by
skill publication. It applies to domain positions enabled by
`project/instrukt/spec/feature/docs/position-index` and to the company project
position selected unconditionally by publication
(`project/instrukt/spec/feature/publication/company-plugin`).

A skill-enabled body supplies a complete standalone installed skill. An
ordinary domain's admitted authored body is its own domain position. A CI
company-skill target's admitted body is exactly the release-supplied company-base
and company-owned project position selected by publication
(`project/instrukt/spec/feature/publication/domain-plugin`). References do not
add positions. This narrow company composition changes no ordinary domain's
boundary or local-only domain reference rules.

Selected delivered documents and their transitive prerequisites stay within the
admitted body and are carried in the skill. Both company source sets are
validated together and deduplicated by full canonical identity, never by relative
path alone. General doctrine, third-party documentation and another undeclared
position are outside references even when readable on the local computer.
An outside, missing, pending-only or otherwise uncarried prerequisite is a
finding naming its source document and reference. A selected listed or triggered
document's prerequisite receives the same check as an expanded prerequisite.

The check reads the selected delivered source documents and their transitive
admitted prerequisites before publication strips or transforms reference sections.
It checks the index selection, Required reads and See Also entries. An outside
or missing prerequisite in expanded, listed or triggered knowledge, or at any
depth in their closure, produces the same refusal. Omitting a prerequisite,
deleting its reference during rendering or retaining its external name cannot
produce a successful verdict. The installed skill carries the specialised
knowledge needed to execute its instructions, without another documentation
body or platform baseline.

`instrukt docs validate` supplies this pre-merge verdict for both company and
domain positions. Skill render, check and validation modes consume that same
docs-owned verdict, with no separate permissive reference policy in publication.
The check uses the declared body's delivered sources: the repository sources
and, only for company composition, the base assets identified by the rendering
release. It never resolves missing knowledge from an ambient published home,
moving checkout or reference-discovered body. Publication owns skill file
locations and path handling (`project/instrukt/spec/domain/publication`).

Standalone skill admission excludes `visibility: local` documents by
construction across `expanded`, `listed`, and `activation_trigger` selection
without rejecting an `index.yaml` that selects them for computer targets. Any
`internal` or `public` document whose `Required reads` reach a `local` document
fails visibility closure (`reference-visibility-invalid`), and any `See Also`
entry naming an excluded `local` document fails standalone reference admission.

For every carried document, configured-value directives are checked against
configuration's shipped generic skill values
(`project/instrukt/spec/feature/configuration/interpolation`). A missing key is
a finding naming its document and key, shared by render, check and pre-merge
validation. Opted-out local domains retain their local/general dependencies
and read-time configuration contract.

Only the declared structured reference slots are checked. Prose completeness,
meaning and any assumption of outside awareness remain author and independent
reviewer judgments (`general/principle/intelligence-boundaries`); validation
neither scans nor deletes free prose to manufacture portability.

### Subscription declarations

Subscribed procedures require nonempty shared-matcher patterns and one
`subscription_home` (`project`, `platform`, `company`, `person`); they cannot also
carry `activation_trigger`. Identity is `home` or `subject` (default home),
attendance `attended` or `unattended` (default attended), delivery `sequential` or
`batched` (default sequential), and interruptible is boolean (default true,
ASAP; false selects only-at-entry). An omitted `role` resolves to `event-handler`;
an explicit role is retained even when absent from the agent configuration,
where it uses `default`. Workflow membership constrains only workflow-dispatched
procedures. The role-entry validation contract is
`project/instrukt/spec/feature/configuration/roles-and-capabilities`: unknown
action/bundle names and malformed class/scope/grants are shape errors; roles no
installed procedure declares are reported, except the reserved entries that
contract names.
Missing steering is a supported degradation, not a declaration finding.
These fields without subscriptions, unknown values and malformed patterns are
findings naming file and field. A project-position subscription answers only its
own project and must declare project home; general/domain positions reach all
homes of the declared kind. Unsupported person resolution remains an
execution capability limit rather than conversion to another home.

Publication carries the resolved facts, owning project and position unchanged
for routing. Pending declarations are validated structurally but never become
active subscriptions. Authored Required reads supply handling instructions;
delivery metadata adds no hidden dependencies. Runtime settings remain fixed
for an initialized session; changing publication configures only new successors.

### Notices

A notice is reported with its file, a stable code and the value where there is
one, and never fails the run.

<!-- planned-change:exclude-company-procedures-from-unreferenced-notices -->
- **Unreferenced snippet** — a delivered snippet of the validated repository
  that no `index.yaml` names (through `expanded`, `listed` or `agents`) and no
  snippet names as a required read. References count from the working tree
  and from what is published on the computer. The notice says nothing about
  other ways in, such as a trigger, schedule or instruction in a caller.
- **Domain without `index.yaml`** — as
  `project/instrukt/spec/feature/docs/position-index` states.
<!-- change:exclude-company-procedures-from-unreferenced-notices -->
- **Unreferenced snippet** — a delivered snippet of the validated repository
  that no `index.yaml` names (through `expanded`, `listed` or `agents`), no
  snippet names as a required read, and no company procedure exemption covers.
  References count from the working tree and from what is published on the
  computer. Delivered procedures are excluded from this notice when selected by
  canonical ID in a valid procedure selector of the validated company
  repository's `company.yaml` (`procedures.<key>.procedure`,
  `connectors.<name>.procedure` on `admit: public_visitors`,
  `helpdesk.procedure`, or `email_responders.<key>.procedure` /
  `reviewer_procedure` under `project/instrukt/spec/feature/configuration/company-homes`),
  or when published in a domain position and explicitly offered for company use
  through valid procedure frontmatter (`default_schedule`,
  `default_subscriptions`, `jail`, or `subscriptions` with
  `subscription_home: company`). The notice says nothing about other ways in,
  such as an activation trigger or an instruction in a caller.
- **Domain without `index.yaml`** — as
  `project/instrukt/spec/feature/docs/position-index` states.
<!-- /planned-change:exclude-company-procedures-from-unreferenced-notices -->

### Reporting

- Every finding names its file, a stable finding code and the offending value
  where there is one. All findings are reported in one run; validation does
  not stop at the first.
- `--json` prints the findings as a JSON list instead of text.
- Notices are reported after the findings, apart from them.
- The exit status is non-zero when there is at least one finding, zero
  otherwise; notices never change it.

## Use cases

### UC-SV1: A developer learns which snippets break the contract before committing

```gherkin
Given a developer has written and changed snippets in their project
When they validate the project's documentation
Then every snippet that breaks the snippet contract is reported with its file and what is wrong
And a skill's outside or missing documentation prerequisite is reported even when reached transitively through any source layer in its declared authored body
And local-only bodies retain their local dependency rules
And a snippet without a description is reported rather than left out
And the run reports failure while any finding remains
But when no snippet breaks the contract
Then the run reports success
```

### UC-SV2: A developer learns which required reads are already implied

```gherkin
Given a developer's snippet requires an overview and also a snippet that overview already requires
When they validate the project's documentation
Then the redundant required read is reported, naming the read whose closure already brings it
And the run reports failure while it remains
```

### UC-SV3: A developer sees which snippets lack an index entry or required read

<!-- planned-change:exclude-company-procedures-from-unreferenced-notices -->
```gherkin
Given a developer's project has a snippet that no index names and no snippet requires
When they validate the project's documentation
Then the snippet is reported as unreferenced
And the run does not fail on that alone
```
<!-- change:exclude-company-procedures-from-unreferenced-notices -->
```gherkin
Given a developer's repository has a delivered snippet that no index names and no snippet requires
When they validate the repository's documentation
Then the snippet is reported as unreferenced
And the run does not fail on that alone
But when a company repository selects a delivered procedure in its company settings, or a domain publishes a delivered procedure explicitly offered for company use
Then those procedures are not reported as unreferenced
```
<!-- /planned-change:exclude-company-procedures-from-unreferenced-notices -->

### UC-SV4: A developer learns where a snippet still names another by path

```gherkin
Given a developer's snippet names another snippet by its file path instead of its id
When they validate the project's documentation
Then the reference is reported with the file and the path it names
And a required read whose id names no snippet is reported the same way
```

### UC-SV5: A developer's link to a moved snippet is reported

```gherkin
Given a developer links a snippet by id in Required reads or See Also using its relative path in the same repository
When they validate the documentation after that snippet moves
Then the stale link is reported with the referring file and target
And a link with missing, outside-repository or foreign-repository targets, or text other than one snippet id, is reported
But when each link points to the file of its id in the same repository
Then those references pass, as do plain ids and bare-domain required reads
```

### UC-SV6: Keep subscribed roles independent of workflow membership

```gherkin
Given a subscribed procedure declares a role outside the selected workflow's role list
When its otherwise valid declarations are validated with todos enabled or disabled
Then workflow membership does not reject that subscribed role
But a procedure the workflow dispatches must declare a role in its workflow list
```

### UC-SV7: Validate pending documentation without a todo store and without writing home state

```gherkin
Given a project enables the todos module and has valid pending documentation markers
When a developer validates the documentation with `--no-todo-lookup` in an isolated empty home without GitHub App configuration
Then validation checks pending slug form, marker structure and workflow roles and succeeds without writing state files
When they validate without `--no-todo-lookup` against an empty home without GitHub App configuration
Then validation reports the unavailable todo lookup and leaves no state database or writer lock in that home
When they validate without `--no-todo-lookup` against a home whose state database records that todo
Then validation succeeds without taking the writer lock or modifying the state database
```

### UC-SV8: A developer learns where a reference points away from the generic (retired)

### UC-SV9: A developer learns when snippet visibility values or required-read visibility closures break the contract

```gherkin
Given a repository holds snippets declaring `visibility: local`, `visibility: internal` (or omitted), and `visibility: public`
When a `local` snippet requires an `internal` or `public` snippet, an `internal` snippet requires an `internal` or `public` snippet, and a `public` snippet requires a `public` snippet
Then validation accepts all three visibility levels and passes
When a `public` snippet requires an `internal` or `local` snippet, or an `internal` snippet requires a `local` snippet (directly or through a bare-domain required read)
Then validation reports `reference-visibility-invalid` naming the referring file, its visibility, the target reference, and the target's narrower visibility
And fails non-zero
When a snippet declares an unrecognized `visibility` value
Then validation reports `frontmatter-visibility-invalid` naming the file and value and fails non-zero
```

### UC-SV10: Validate advisory schedule defaults on domain and project procedures

```gherkin
Given a domain or project repository holds a procedure with a valid five-field cron default_schedule and optional default_catch_up of once or skip
When a developer validates the repository's documentation
Then validation accepts the advisory metadata without treating it as an activation conflict
But when default_schedule or default_catch_up appears in docs/system/, on a non-procedure snippet, with default_catch_up lacking default_schedule, or with an invalid cron expression or catch-up value
Then validation reports the offending finding and fails non-zero
```

### UC-SV11: Validate advisory subscription defaults on domain and project procedures

```gherkin
Given a domain or project repository holds a procedure with a valid non-empty default_subscriptions event type pattern list alone or alongside default_schedule or activation_trigger
When a developer validates the repository's documentation
Then validation accepts the advisory metadata without treating it as an activation conflict
But when default_subscriptions appears in docs/system/, on a non-procedure snippet, or with an empty list or malformed event type pattern
Then validation reports the offending finding and fails non-zero
```

### UC-SV12: Validate jailed execution and allowed-tool declarations on procedures

```gherkin
Given a repository holds a procedure declaring jailed execution with a valid non-empty list of allowed tools
When a developer or company administrator validates the repository's documentation
Then validation accepts the jailed procedure declaration
But when jailed execution metadata appears on a non-procedure snippet, declares an empty or malformed tool list, or carries an invalid jail configuration
Then validation reports the offending finding naming the file and field and fails non-zero
```

## Known caveats

- Validation does not judge prose: a citation that no longer holds, a restated
  rule or a misleading description passes.
- A present `## Required reads` that is not the first H2 is a validation finding.
- A same-repository reference written as a plain id is valid; authoring uses the clickable form.
- A prose citation is neither resolved nor checked for direction: only Required reads and See Also entries are.
- Validation judges the validated repository's own snippets. A reference against the direction inside a domain another repository publishes is reported where that repository is validated or synced, and never fails this repository's run.
- Two required reads whose closures overlap are not redundant; a read is reported only when it lies in another read's closure.
- Mermaid syntax validation is outside the first build.

## See Also

- [project/instrukt/spec/domain/docs](../../domain/docs.md)
- [project/instrukt/spec/feature/docs/position-index](position-index.md)
- [project/instrukt/spec/feature/docs/snippet-schema](snippet-schema.md)
- [project/instrukt/spec/feature/docs/pending-documentation](pending-documentation.md)
