---
description: Compressed units — every repository that owns inline documentation commits a compressed counterpart for each source an entrypoint rendering holds in full, named by the source digest it was written from; each entrypoint rendering holds a current unit in place of its source and the source's prose for each stale or missing one alone; an offline inspection names what is stale, missing or orphaned; publication records each unit's lineage; instrukt never writes or judges the compressed text.
---

# Compressed Units — Spec

## What it is

A compressed unit is a source's dense counterpart, written by an agent and
committed in the repository that holds the source. An entrypoint or
domain-baseline rendering holds a source's unit in place of its prose while
the unit is current and enabled by scope, and the full prose of each rule
stays one read away.

<!-- planned-change:fail-fast-doc-gates-and-compressed-closures -->
A unit belongs to one source and is current only while that source is
unchanged. A change to one source makes that source's unit alone stale; the
rendering then holds that one source in prose until its unit is renewed, and
every other source stays compressed. A unit is never served for a source it
no longer stands for, and a change to the prose reaches agents without
waiting on compression.
<!-- change:fail-fast-doc-gates-and-compressed-closures -->
A unit belongs to one source and is current only while that source is
unchanged. A change to an in-scope source makes its unit stale; commit,
publication, and entrypoint rendering fail closed until the unit is renewed
under `general/procedure/compressed-unit-authoring` (and any missing, orphaned,
or structurally invalid unit is resolved). A unit is never served for a source
it no longer stands for, and valid published entrypoints are never overwritten
by a stale, invalid, or over-budget rendering.
<!-- /planned-change:fail-fast-doc-gates-and-compressed-closures -->

instrukt treats units mechanically. It reads them, decides whether each is
current, holds them to the structural rules of the rendering they enter,
renders with them and reports their state. It never calls a model, writes a
unit's text or judges whether the text means what its source means
(`general/principle/intelligence-boundaries`). Producing a unit is an agent's
work: the authoring agent renews stale or missing units in its change under
`general/procedure/compressed-unit-authoring`.

## Canonical fields

### Which sources have a unit

Each documentation position's `index.yaml` (`docs/general/index.yaml`, each
`docs/domain/<x>/index.yaml`, and `docs/project/index.yaml`) selects that
position's compression scope through its optional `compression` setting
(`project/instrukt/spec/feature/docs/position-index`). This spec owns the
published compression-scope vocabulary: four strictly ordered, monotonic levels
defaulting to `baseline` when omitted:

| Scope | In-scope sources of that position |
| --- | --- |
| `off` | None. |
| `baseline` | Each `expanded` id (and, in `docs/general/index.yaml`, each `agents` id) with its transitive required reads within that position. |
| `listed` | Everything in `baseline`, plus every delivered id named in that position's `listed` list. |
| `everything` | Every delivered snippet of that position. |

A position's compression scope governs only snippets belonging to that
position; a domain without `index.yaml` has no source in compression scope.
Company-owned knowledge uses the ordinary project position. Company composition
consumes source-position eligibility through
`project/instrukt/spec/domain/publication`; it introduces no company-only
scope rule or source path.

A source's unit lives in the repository that owns its ordinary position.
The company's project units stay company-owned; release-base units stay with
their release source rather than becoming company-owned copies. Every doc-owning repository keeps its units the same
way, in one place outside every documentation position, each at the source's
own path relative to `docs/`. A checkout anywhere, a fresh clone, a worktree,
a company container or a CI runner, therefore renders with the same units
offline. A unit lies outside every documentation position, so it is no
snippet (`project/instrukt/spec/domain/docs`).

A position index carries only its selection and compression scope; no digest,
model or other fact about a unit is written into it. A company uses the
ordinary project index.

### What a unit holds

- **Its source digest.** The SHA-256 of the source's delivered prose when the
  unit was written, declared in the unit's frontmatter. It is the unit's
  identity and its causal link to its source.
- **Its model.** The model that wrote the unit, declared beside the source
  digest.
- **Its body.** The source compressed into plain ASCII that agents of
  different model families read alike, keeping every behavioral invariant of
  the source with a one-clause reason. Configured-value directives stand in
  the body exactly as in the source.

### Current, stale, missing, orphaned

A repository's in-scope sources are the union of each ordinary documentation
position's sources selected by its compression scope. Only the CI company-skill
renderer obtains release-base source values through
`project/instrukt/spec/domain/publication`; normal company repository inspection
and entrypoints operate on company-owned project sources without the base.
Every in-scope source and every file in the repository's place for units without
a unit finding
(`project/instrukt/spec/domain/publication`) falls into exactly one of four
mutually exclusive unit states; any unit or path carrying a unit finding is
reported as a finding instead of standing in `current`, `stale`, or `missing`:

| State | When |
| --- | --- |
| current | an in-scope source has a structurally admissible unit whose source digest equals the digest of its source's delivered prose |
| stale | an in-scope source has a readable unit without a unit finding whose source digest differs from the digest of its source's delivered prose |
| missing | an in-scope source has no unit |
| orphaned | a file in the repository's place for units belongs to a source that no longer exists or is not an in-scope source of this repository |

Unit state depends on the repository's content and its positions' `index.yaml`
compression scopes alone, independent of `instrukt.yaml`, any published home,
or any live runtime.

### Rendering with units

<!-- planned-change:fail-fast-doc-gates-and-compressed-closures -->
These renderings hold baseline sources through this contract: the global agent
files, a project's root `AGENTS.md`, a company home's `AGENTS.md`
(`project/instrukt/spec/feature/publication/agent-entrypoints`), the main file
of a company plugin's skill
(`project/instrukt/spec/feature/publication/company-plugin`), and domain reads
(`instrukt docs get --domain <x>`, consumed by `docs` under
`project/instrukt/spec/feature/docs/progressive-retrieval`).

- **Position scope precedence.** When the rendered documentation position sets
  compression scope `off`, the rendering holds every source in prose and
  carries no legend. Otherwise each source held in full is replaced by its
  current, structurally admissible unit framed under its canonical id when its
  owning position does not set compression scope `off`; a source whose owning
  position sets `off` is held in prose. The company project index is the
  controlling rendered position for the complete CI company skill; a normal
  local company entrypoint contains only company-owned project sources.
  Publication's final output map supplies actual full-prose locations.
- **Stale and missing fall back, one source at a time.** A source whose unit
  is stale or missing is held in its full prose. That decision is taken for
  that source alone, changes how no other source is rendered, is no finding,
  and never stops a sync, a commit, a rendering, a domain read or a check. An
  orphaned unit is never rendered.
- **Domain-read home-finding disposition.** When a domain read loads a unit
  from the published home and finds it unreadable or behind a symbolic link,
  that source is held in its published prose and the read reports the unit and
  finding without failing, matching global agent files.
<!-- change:fail-fast-doc-gates-and-compressed-closures -->
These renderings hold in-scope sources through this contract: the global agent
files, a project's root `AGENTS.md`, a company home's `AGENTS.md`
(`project/instrukt/spec/feature/publication/agent-entrypoints`), the main file
of a company plugin's skill
(`project/instrukt/spec/feature/publication/company-plugin`), the main file of a
domain skill (`project/instrukt/spec/feature/publication/domain-plugin`),
domain reads (`instrukt docs get --domain <x>`), and closure reads
(`instrukt docs get <id> --closure`, consumed by `docs` under
`project/instrukt/spec/feature/docs/progressive-retrieval`).

- **Position scope precedence.** When the rendered documentation position sets
  compression scope `off`, the rendering holds every source in prose and
  carries no legend. Otherwise each source held in full is replaced by its
  current, structurally admissible unit framed under its canonical id when its
  owning position's compression scope admits it; a source outside its owning
  position's compression scope or whose owning position sets `off` is held in
  prose. The company project index is the controlling rendered position for the
  complete CI company skill; a normal local company entrypoint contains only
  company-owned project sources. Publication's final output map supplies actual
  full-prose locations.
- **Fail-closed publication and rendering.** Publication (`instrukt sync`),
  committed entrypoint rendering (`instrukt docs render` and
  `instrukt docs render --check`), and documentation commits through
  `instrukt repo commit`
  (`project/instrukt/spec/feature/repository/attributed-commit`) fail closed
  whenever any in-scope compressed unit is stale, missing, orphaned, or
  structurally invalid (including a rendered global-file unit that keeps a
  reference for an agent program). On refusal, previously published global
  agent files, the published corpus, and existing `AGENTS.md` files are
  preserved untouched. An orphaned unit is never rendered.
- **Skill rendering and on-demand home reads.** Skill rendering
  (`instrukt docs skills`) applies the same position-scope and unit-state
  substitution across company skills and domain skills, failing on unit
  findings and holding missing or stale sources (such as release base documents
  without units) in prose. When an on-demand home read
  (`instrukt docs get --domain <x>` or `instrukt docs get <id> --closure`)
  loads a unit from the published home and finds it unreadable or behind a
  symbolic link, that source is held in its published prose and the read
  reports the unit and finding as a warning without failing.
<!-- /planned-change:fail-fast-doc-gates-and-compressed-closures -->
- **The legend once.** A rendering that holds at least one unit carries one
  fixed legend of the notation once, before the first unit, in text every
  runtime loads, including a runtime that strips HTML comments. A rendering
  that holds no unit carries no legend.
- **Deterministic.** The same content rendered by the same instrukt release
  yields the same bytes on every computer, with units as without them.

### Runtime entrypoint budget check

The budget check consumes ordinary source inputs admitted under
`project/instrukt/spec/domain/publication`, including its company-only source
boundary. Its measurements and source findings use that same admitted inventory.

Publication provides a separate, read-only CLI check—independent of
`instrukt docs units`, `instrukt docs validate` and `instrukt docs render`—that
measures rendered global
agent files against each runtime's declared vendor instruction-file size cap
(`project/instrukt/spec/feature/publication/agent-entrypoints`).

- **Scope.** Checks every runtime with a declared size cap when the repository
  holds `docs/general/`. A repository without `docs/general/` renders no capped
  global entrypoint and exits zero.
- **Offline checkout rendering.** Reads the repository checkout alone—no home,
  publication, live runtime, or network—and writes nothing. Renders each capped
  runtime's global file from the repository's `docs/general/` and every
  `docs/domain/<x>/` position in the checkout, with runtime-specific framing,
  the notation legend when holding units, and a deterministic canonical
  uncompressed-copy pointer line when holding units.
- **Configured values and structural findings.** Resolves `@config` directives
  against the repository's committed configuration defaults alone (no
  machine-local layer or runtime session) and reports any `runtime.*` or
  unresolvable `@config` path as a finding, failing non-zero. Any unit finding
  on a checkout unit (`project/instrukt/spec/domain/publication`) is reported and
  fails the check non-zero without falling back to prose. Stale and missing
  units are non-findings and are rendered in prose for size measurement under
  Rendering with units.
- **Outcome.** Reports each checked runtime entrypoint's measured byte size and
  declared cap. Exits zero when every checked entrypoint fits within its cap
  (or none apply) and no finding is reported; exits non-zero when any finding
  is reported or any checked entrypoint exceeds its cap, naming every finding
  and every over-budget runtime entrypoint with its measured byte size and
  declared cap.
<!-- planned-change:fail-fast-doc-gates-and-compressed-closures -->
- **Independence.** `instrukt docs units`, `instrukt docs validate` and
  `instrukt docs render` never fail on a runtime budget overrun.
<!-- change:fail-fast-doc-gates-and-compressed-closures -->
- **Enforcement and independence.** `instrukt sync` enforces the same declared
  runtime `max_bytes` caps before writing any global agent file, refusing
  publication and preserving the last valid published global entrypoint files
  whenever any capped global entrypoint exceeds its cap.
  `instrukt repo commit` runs the budget check alongside validation and unit
  inspection whenever staged changes touch `docs/`
  (`project/instrukt/spec/feature/repository/attributed-commit`). Standalone
  `instrukt docs units`, `instrukt docs validate` and `instrukt docs render`
  still do not fail on a global-file runtime budget overrun.
<!-- /planned-change:fail-fast-doc-gates-and-compressed-closures -->

### Structural rules

A unit entering a rendering is held to the structural rules that rendering
applies to its source. Unit findings and each reader's disposition are owned
by `project/instrukt/spec/domain/publication`: checkout inspection and sync
retain the complete content checks, while home reads distinguish a broken
cached unit from an authoritative position-index error. A unit with a finding
never stands in for its source.

### Authored framing delivery

Publication's authored release reading asset supplies Navigation and Notation
text across final output kinds; the source home, selected regions and final
placement are `project/instrukt/spec/feature/publication/domain-plugin`.
The notation and unit-state decisions stay with this spec. The CI company
skill uses its internal packaged prose map; normal company entrypoints use
only company-project sources and ordinary local locations under
`project/instrukt/spec/domain/publication`. The common reading asset is not
company-base content.
### Inspecting units

An agent or a pipeline asks instrukt, in a repository's checkout, which of
its sources need compressing. The inspection is the publication context's
command, like the renderings'. It reads that checkout's files alone: no home,
publication, database, configuration or network is needed, and a fresh clone
with the binary is enough. It writes nothing.

- It names each ordinary source whose unit is stale or missing with its
  canonical id, source file, unit destination and current delivered-prose digest,
  which a renewed unit declares. Local company inspection uses company-project
  sources only; it neither lists nor inspects the embedded base. Explicit CI
  skill inputs follow `project/instrukt/spec/domain/publication`.
- It names each orphaned unit, and each finding of the Structural rules above
  that it can establish from the checkout.
- When every source that needs a unit has a current one and nothing is
  orphaned or found, it says there is nothing to compress, and its outcome
  tells that apart from an outcome that names work.
- Given a todo's slug, it reads the checkout as that todo will deliver it:
  each source with that todo's pending documentation in the checkout
  applied. A unit written for a source the todo changes reads as current
  there before the delivery folds, so the todo can land with its units
  current; read without the slug, the same unit is stale until the fold.

### Lineage

Each sync that publishes records, for each snippet it publishes, in the
home's global index: the digest of the snippet's delivered prose and, when
the snippet has a unit, the source digest the unit declares and the digest
of the unit's body. They are computed once, by the sync that publishes the
commit, and read from there afterwards. The index holds these facts and no
verdict on whether a unit is current.
Company-owned ordinary project knowledge uses the same publication lineage.
The embedded base remains read-only CI company-skill input, identified by its
release/source provenance, never normal knowledge publication or another
company's publication claim
(`project/instrukt/spec/domain/publication`).
Which units the eval fingerprint covers is
`project/instrukt/spec/feature/publication/eval-fingerprint`'s.

## Use cases

### UC-CU1: A developer's agents receive the always-on doctrine compressed

```gherkin
Given a developer's computer publishes always-on doctrine whose every source has a current compressed unit
When publication runs for the project that owns the always-on doctrine
Then each configured runtime's global instruction file holds every always-on source as its compressed unit, under the source's name
And it holds the notation's legend once, before the first unit
And none of those sources is held in prose
```

<!-- planned-change:fail-fast-doc-gates-and-compressed-closures -->
### UC-CU2: A maintainer's prose change reaches agents before its compression catches up

```gherkin
Given a maintainer's repository whose always-on sources each have a current compressed unit
When the maintainer changes one of those sources and merges the change without renewing its unit
And the repository's renderings are made from the merged content
Then that source reaches agents in its changed prose
And every other source reaches agents compressed
And the maintainer's checks, the commit and publication all succeed
When a renewed unit for that source is committed
Then that source reaches agents compressed again
```
<!-- change:fail-fast-doc-gates-and-compressed-closures -->
### UC-CU2: Stale, missing, orphaned, or invalid in-scope units refuse publication and rendering while preserving valid outputs

```gherkin
Given a maintainer's repository whose always-on and project baseline sources each have a current compressed unit
And publication and committed entrypoint rendering have already succeeded
When an in-scope source changes without renewing its unit, or an in-scope unit is missing, orphaned, or structurally invalid
Then publication and committed entrypoint rendering refuse naming each stale, missing, orphaned, or invalid unit
And the previously published global agent files, published corpus, and committed root `AGENTS.md` remain unchanged
When the stale, missing, orphaned, or invalid units are resolved
Then publication and committed entrypoint rendering succeed and hold every in-scope source compressed again
```
<!-- /planned-change:fail-fast-doc-gates-and-compressed-closures -->

### UC-CU3: A maintainer's compression pipeline finds exactly what needs compressing

```gherkin
Given a fresh clone of a maintainer's repository and the instrukt binary, with no home and no network
And one inlined source changed since its unit was written, another inlined source has no unit, and one unit's source was removed
When an agent acting for the maintainer asks which sources need compressing
Then it is told the two sources by name and file, where each unit belongs, and the digest each renewed unit declares
And it is told the unit whose source was removed
When every inlined source has a current unit and no unit is left over
Then it is told there is nothing to compress
```

### UC-CU4: A maintainer controls per-position compression scope in offline unit inspection

```gherkin
Given a fresh clone of a maintainer's repository holding always-on doctrine and a domain position, with no workspace configuration, home, or network
And both positions select baseline compression in their own indexes
When an agent acting for the maintainer inspects which sources need compressing
Then it is told every missing or stale source in the domain's baseline alongside the always-on baseline, and any structural finding on a domain unit
When the maintainer broadens a position's compression scope to include listed sources, and then to every delivered source in that position
Then inspection expands to name the newly in-scope sources as needing compression
When the maintainer turns compression off for a position
Then inspection names no missing source for that position and reports any leftover unit of that position as orphaned
```

<!-- planned-change:fail-fast-doc-gates-and-compressed-closures -->
### UC-CU5: A maintainer checks rendered runtime entrypoints against declared size caps independently of compression

```gherkin
Given a fresh clone of a maintainer's repository holding always-on doctrine with current compressed units, and no home or live runtime
And the repository also keeps company-only release knowledge for separate company-skill publication
When the maintainer or their CI pipeline runs the runtime entrypoint budget check while every capped runtime entrypoint fits within its declared size cap
Then the check reports each checked runtime entrypoint's measured size against its cap, writes nothing, and succeeds
And the company-only release knowledge does not change that normal entrypoint report
When the always-on selection grows so that a capped runtime entrypoint exceeds its declared size cap even with current units in place
Then unit inspection and entrypoint rendering still succeed
And the runtime entrypoint budget check writes nothing and fails, naming the over-budget runtime entrypoint, its measured byte size, and its declared cap
When a checkout unit carries a structural finding
Then the runtime entrypoint budget check writes nothing, reports the finding, and fails
When the budget check runs in a repository that renders no capped runtime entrypoint
Then it writes nothing and succeeds
```

### UC-CU6: A developer's agents receive published domain baselines compressed with per-source fallback and opt-out

```gherkin
Given a developer's computer publishes a domain whose compression scope includes its baseline
And all but one of the domain's baseline sources have current compressed units while one baseline source's unit is stale or missing
When an agent acting for the developer reads that domain on demand
Then each baseline source with a current unit is held as its compressed unit under its name
And the notation's legend appears once before the first unit
And the source whose unit is stale or missing is held in prose alone
When the maintainer turns compression off for that domain and republishes it
And the agent reads that domain on demand again
Then every baseline source is held in prose and no legend appears
```
<!-- change:fail-fast-doc-gates-and-compressed-closures -->
### UC-CU5: Runtime entrypoint size caps are checked offline and enforced fail-closed during publication

```gherkin
Given a fresh clone of a maintainer's repository holding always-on doctrine with current compressed units, and no home or live runtime
And the repository also keeps company-only release knowledge for separate company-skill publication
When the maintainer or their CI pipeline runs the runtime entrypoint budget check while every capped runtime entrypoint fits within its declared size cap
Then the check reports each checked runtime entrypoint's measured size against its cap, writes nothing, and succeeds
And the company-only release knowledge does not change that normal entrypoint report
When the always-on selection has been published and then grows so that a capped runtime entrypoint exceeds its declared size cap even with current units in place
Then standalone unit inspection and committed root `AGENTS.md` rendering still succeed
And the runtime entrypoint budget check writes nothing and fails, naming the over-budget runtime entrypoint, its measured byte size, and its declared cap
And publication refuses before writing, naming the over-budget runtime entrypoint, its measured byte size, and its declared cap, while preserving the last valid published global agent files unchanged
When a checkout unit carries a structural finding
Then the runtime entrypoint budget check writes nothing, reports the finding, and fails
When the budget check runs in a repository that renders no capped runtime entrypoint
Then it writes nothing and succeeds
```

### UC-CU6: A developer's agents receive published domain baselines compressed with home-damage fallback and opt-out

```gherkin
Given a developer's computer publishes a domain whose compression scope includes its baseline and whose baseline sources have current compressed units
When an agent acting for the developer reads that domain on demand
Then each baseline source is held as its compressed unit under its name
And the notation's legend appears once before the first unit
When one published home unit becomes unreadable on disk and the agent reads that domain on demand
Then that source degrades to its published prose with a warning while every other baseline source stays compressed
When the maintainer turns compression off for that domain, removes the now-orphaned units, and republishes it
And the agent reads that domain on demand again
Then every baseline source is held in prose and no legend appears
```
<!-- /planned-change:fail-fast-doc-gates-and-compressed-closures -->

### UC-CU7: An operator's company skill carries its knowledge compressed under the company's own compression decision

```gherkin
Given an operator keeps a company's knowledge in its repository, and the company's skill carries the release's company base, which ships no compressed units, before it
And the company's index includes its baseline sources in compression scope
And one company source has a current compressed unit, while another company source's unit is stale
When the company's skill is rendered
Then the main file holds the company source with a current unit as that unit, and the unit points to the source's full prose in a file inside the skill
And the company source whose unit is stale is held in prose
And the base sources are held in prose
And the notation's legend appears once before the first unit
When the company's index turns compression off
And the company's skill is rendered again
Then every base and company source is held in prose and no legend appears
```
## Known caveats

- instrukt decides whether a unit is current and structurally admissible,
  never whether its text keeps every rule of its source. Semantic fidelity is
  governed by `general/procedure/compressed-unit-authoring`; a unit's model,
  lineage and the eval fingerprint support attribution of a compression
  regression.
<!-- planned-change:fail-fast-doc-gates-and-compressed-closures -->
- Between a merged prose change and its renewed unit, the rendering holds
  that source in prose, and a file close to its runtime's size limit can pass
  it for that while; the inspection names the source.
<!-- change:fail-fast-doc-gates-and-compressed-closures -->
- Because commit, publication, and entrypoint rendering fail closed on stale,
  missing, orphaned, or invalid in-scope units, prose changes and their unit
  renewals land together in the same commit; `instrukt docs units` (with
  `--target <slug>` on a todo branch carrying pending documentation) names the
  exact work required before committing.
<!-- /planned-change:fail-fast-doc-gates-and-compressed-closures -->
- The offline runtime entrypoint budget check renders each capped global file
  from the repository checkout's own positions and a canonical
  uncompressed-copy pointer line; domain description lines published on a
  developer's machine by other repositories and machine-specific home path
  lengths lie outside what a repository checkout holds. Only runtimes with
  declared size caps are checked.

## See Also

- [project/instrukt/spec/feature/publication/agent-entrypoints](agent-entrypoints.md) — the renderings that hold units.
- [project/instrukt/spec/feature/publication/company-plugin](company-plugin.md) — the company plugin's skill.
- [project/instrukt/spec/feature/publication/eval-fingerprint](eval-fingerprint.md) — the fingerprint that covers units.
