---
source_sha256: 763c456d5c1a31c757c0ecde3f7fb2d109fc9c0468e177606b8854d2daf81585
model: gemini-4-neon
---
- Feature specs MAY carry `binding_reservations: {UC-id: todo-slug}`; each entry owns one scenario binding independent of pending visibility; fold clears only delivered test bindings, retains others until attached tests deliver.
## Positions and identity
- repo = up to 3 positions: `docs/general/` always-on user-scope instruction files, `general/<taxonomy>/<rest>`; `docs/domain/<x>/` one line global files, full via `instrukt docs get --domain <x>`, `<x>/<taxonomy>/<rest>`; `docs/project/` root `AGENTS.md`, `project/<slug>/<taxonomy>/<rest>`.
- MUST publish from committed main; project snippets copied/read from `~/.instrukt/docs/project/<slug>/...` like general/domain; checkout authoring only, uncommitted edits not retrieval content.
- <slug> = `instrukt.yaml` (`project`) declared slug, never directory name; id = name not path, domain id no `domain/` prefix; unique single identity, no short/location-relative form.
- published unit = `docs/general/` | each domain, one owner per computer; second claimant refused naming owner.
- MUST derive `id`, `type`, `scope`, `domain` from path at publication into index entry, never author frontmatter; validation checks H1 suffix against taxonomy type.
- `domain` = id first segment; `scope` = `global` under `docs/general/` | `docs/domain/*/`, `project` under `docs/project/` -- multi-project reads require named project.
## Domains
- domain = single publisher's knowledge, one owner/computer, own `schema.yaml`, `index.yaml`, optional `docs/domain/<x>/workflow/`; name by topic not category; no tags, discover via index `description`.
## Index
- MUST at most one root `index.yaml` per position; selects rendering, required reads supply depth.
- allowed keys = `docs/general/index.yaml`: `expanded`, `listed`, `agents`, `compression`; `docs/domain/<x>/index.yaml`: `description`, `expanded`, `listed`, `compression`, `skill`; `docs/project/index.yaml`: `expanded`, `listed`, `compression`.
- `expanded` = ids rendered in full with transitive closure once each; `listed` = one line id/description with get command on line or heading; `description` = domain line in every global file naming `instrukt docs get --domain <x>`.
- `agents` = deployed runtime name -> ordinary `policy` ids appended only to that runtime global file.
- MUST index only own position snippets, including general (`general/policy/referencing-doc-snippets`); `compression` optional ordered scope selects own position independent of workspace configuration.
- `instrukt docs validate` and sync findings = disallowed key (incl `agents` outside `docs/general/index.yaml`), id not delivered | other position, undeployed runtime `agents` key, `listed` id already in `expanded` closure, `listed` id naming procedure with `activation_trigger` | `subscriptions`, non-root `index.yaml`; sync refuses; domain missing index = notice, absent global file, found only by `instrukt docs index`.
- rendering content owner = `general/policy/agent-artifact-governance`.
- company sources = ordinary project position taxonomy, identity, index, optional schema; no separate grammar.
## Schema
- instrukt fixes seven types, required/optional sections and generic H1/frontmatter/Required reads/See Also rules.
- MAY one root `schema.yaml` per position keyed by relative folder path, adding required/optional H2 sections; never drops shorter-path/root requirements; inheritance never crosses position/repo -- same validation across computers; absent project schema -> root rules.
- `instrukt docs schema <folder>` = effective per-type required/optional sections, imposing file/path key, skeleton; findings name same file/key.
## Frontmatter
- task MAY carry agent/model dispatch preference.
- `description` = short purpose summary, only universally required authored field.
- `visibility` = optional audience gate: `local` < `internal` (default) < `public`, enforced by construction across publication and retrieval (`general/policy/artifact-scope`): `local` computer agents only (home, global files, committed `AGENTS.md`, NEVER standalone skills via `instrukt docs skills` or sessions outside owning computer/company); `internal` company members/admins on computer and standalone skills; `public` outsiders too (only level outsider-facing sessions read); mechanical visibility closure: `Required reads` (direct or bare-domain `expanded` closure) MUST satisfy `target.visibility >= source.visibility` (`public` requires only `public`, `internal` never requires `local`); validation and standalone skill admission reject violations.
- `eval` = optional bool; `true` evaluated doctrine; eval fingerprint every stamp covers raw committed published `docs/general/` and `docs/domain/*/` with `eval: true`, always-on global doctrine and its compressed units.
- `activation_trigger` = procedure-only nonempty activation description; list id/description/trigger with `instrukt docs get <id> --closure` on line or heading: general section all global files, domain `instrukt docs get --domain <x>`, project root `AGENTS.md`; eligibility per `general/procedure/index-curation`; reject non-procedure.
- `subscriptions` = procedure-only nonempty event type patterns activating via runner's frontmatter resolution; exact name | whole-segment prefix followed by `.*` | `*`; reject others; never both subscriptions and activation_trigger -- startup responsibility; supporting knowledge neither; subscribed never listed triggered; reject non-procedure/both.
- `role` = procedure-only launch root role (dispatcher/subscription); required on workflow-dispatched procedures; subscribed omission -> effective `event-handler`; unknown mapping uses `default` retaining explicit name; single key in `~/.instrukt/agents.yaml` for class, scoped capability bundles, model, optional GitHub App identity.
- MUST interpret entry declarations only as launch root, never on reading dependencies/hats/supporting knowledge; workflow role-list membership checked only workflow-dispatched procedures; subscribed role independent of todos; reject role on non-procedure.
- launch-root frontmatter = `role` and `subscriptions` (dispatched/connected/subscribed sessions, `role` unique across corpus); `activation_trigger` = on-demand awareness cue pulled into existing session, no `role` unless also dispatched/connected as launch root; any of the three marks entry procedure; none -> supporting knowledge | sub-procedure inside headed group; entry heads group whose `overview` it is; variant requiring shared `overview` heads nothing.
- validation = all procedures in project + published docs incl pending; reject duplicate `role` values and entry's Required reads naming root-frontmatter-free procedure within its headed group; findings name involved procedures -- cross-delivery composition (`general/procedure/procedure-composition`, `general/principle/priming`).
- `parameters` = procedure-only ordered launch args beside `role`; each `name`, optional boolean `required` default `false`; at most one last `rest: true` takes untokenized remainder verbatim.
- launch = whitespace tokenize one token per positional in order; absent required -> refuse before session; absent optional absent; surplus without rest -> refuse; no parameters -> refuse any args; declarations supply no defaults/invented values (`sdlc/principle/design-fundamentals`, Fail Fast).
- loader maps bound name/value in preamble; `$ARGUMENTS` raw text wherever body refers; entry type context never parameter; reject duplicate names, nonfinal rest, keys other than `name`, `required`, `rest`, or field without explicit role | subscriptions effective `event-handler`.
- `delivered_by` = optional nonempty todo-slug list for brand-new snippet intended state only; absent current platform contract; pending index suffix `(delivered by: <slugs>)` via `instrukt docs index`, never hidden (slug coordination metadata not content); `instrukt docs index --target <slug>` narrows to delivered/changed snippets.
- MUST hide pending body until active except `instrukt docs get <id> --target <slug>` for delivering slug | own companion/planned material; lifecycle code owns roadmap relations, integrator clears `delivered_by` at fold (`general/policy/commits`); source validation checks shape/slug form, existence only with `todos` on; publication records received state.
- NEVER pending frontmatter other than `delivered_by`; changes to live snippet use `<stem>.<slug>.md` | `&lt;!-- planned:slug --&gt;` | `&lt;!-- planned-change:slug --&gt;`; index derives parent's `(superseded by: <slugs>)` from carriers not field.
- `date` and `number` = ADR-only required, ISO-8601 recorded date and integer filename prefix respectively.
## Event subscriptions
- MUST subscribed procedure declare `subscription_home`: `project` | `platform` | `company` | `person`; optional `subscription_identity`: `home` default | `subject`; `subscription_attendance`: `attended` default | `unattended`; procedure-only requiring subscriptions, malformed/unknown findings.
- project position = project home only own project; general/domain reach all homes of declared kind, company runs in each receiving company home; `person` vocabulary no executable home.
- interpretation = validation/publication; routing forwards resolved facts unchanged; supporting read reconfigures no session.
## Event delivery
- `interruptible` = optional boolean subscribed procedures only, default `true`: ASAP next safe steering point where supported, else queued input now | earliest idle entry; false only-at-entry, finish undisturbed; shipped integrator/upstream-watch explicitly false.
- delivery = always bounded batch, intent controls arrival; missing steering supported degradation not finding; adapter realizes intent via runtime capabilities; pending wakes/messages combine preserving distinct identities and bounded selection; queue-only max one waiting instrukt message/session, later input pending next combined message.
- MUST fix delivery settings at initialization incl continuation after human settling standing thread; successors use current declaration, publication never reconfigures live assignment (`general/principle/trust-and-guardrails`).
- MUST subscribed procedure explicitly declare applicable shared handling instructions in Required reads; publication/retrieval resolve ordinary dependency graph, delivery metadata runtime settings not injected dependencies; duties conditional on actual invocation/fixed settings incl inline read (`general/policy/referencing-doc-snippets`, `general/principle/priming`).
## Structure
- MUST use H1 title with type suffix; effective sections via `instrukt docs schema <folder>`; H2 names constrained, internal subordinate headings free.
- MUST put `## Required reads` immediately after H1, one reference/item: snippet id | bare domain (`- sdlc` = domain `expanded` set); same repo `- [<id>](<relative path>)` exact id text, referring-file-relative path naming working-tree file; other repo `- <id>`; resolution/hygiene id only, plain ids also accepted, validation checks link text/existence/confinement/id-file match; rendering strips links to `- <id>`; snippet path elsewhere = reference-by-path finding; `instrukt docs get <id>` names required reads, `--closure` renders them.
- `## See Also` optional soft id references same link form, never closure; code ref repository-relative path.
- `<!-- @config: <path> -->` = in-process configured value on read; global files resolve at publication against publishing project's effective config, `runtime.*` finding there; committed `AGENTS.md` admits none, full-rendered directive finding, carrying snippet listed instead; `@exec` and `@include` findings never executed/expanded; shared text own snippet named required read.
- MUST every CLI command in inline code span | fenced code block; permitted content per `general/policy/snippet-value-contract`.
- MAY omit a procedure's `Discipline` section unless an agent command explicitly delegates to that procedure's discipline.
- MUST include `Discipline` once an agent command explicitly delegates to that procedure's discipline.
- `Discipline` = behavioral anchor at act/drift point, desired reality (`general/policy/agent-facing-text`), specific not generic, specificity not length.
- `Known caveats` = current deliberate limits, unsupported/non-recoverable behavior, shipped capability without consumer until code/config changes; future intent todo, delivery behavior pending material; design failure in `Failure modes`.
- MUST subordinate `### Examples` and `### Pre-completion checklist` under `## Steps`, `### Report format` under `## Outputs`; examples representative/nonexhaustive never allowlist; mandatory/prohibited commands in numbered step/policy.
- PREFER Mermaid in design where helpful: flowcharts data flow, sequence diagrams interactions, class diagrams structural relationships.
## Layout
- position = service location/identity, never readership (`general/policy/artifact-scope`).
- `{position}/{taxonomy}/` = `docs/general/{taxonomy}/`, `docs/domain/{domain}/{taxonomy}/`, `docs/project/{taxonomy}/`; `{position}/index.yaml` and `{position}/schema.yaml` root only; `docs/domain/{domain}/workflow/` per workflow spec; same relative paths across positions distinct ids.
- `docs/project/spec/domain/{context}.md` = bounded-context spec one/context; `{position}/spec/feature/{context}/{concept-name}.md` = concept-named hub per `sdlc/principle/documentation-first-development`, owning bounded context position (project common not sole), Gherkin acceptance scenarios + business value, many-to-many todos via `delivered_by`.
- `docs/project/design/architecture/<topic>/overview.md` = canonical composite architecture design; named sibling facets independently useful, topic-owned non-Markdown companions allowed.
- `<stem>.<slug>.md` sibling to `<stem>.md` = delivering todo complete next version, nonempty full snippet shares parent's derived `id`, validator detects sibling filename exempts id/path and collision checks; empty zero-byte companion retirement, accepted without snippet checks, `instrukt docs get <id> --target <slug>` empty pending view.
- companion link only filename, never indexed, default readers parent; delivery replaces parent with nonempty companion then deletes companion | deletes both for retirement; bounded additions `&lt;!-- planned:slug --&gt;`, replacements/removals `&lt;!-- planned-change:slug --&gt;`; all three carriers contribute parent's superseded suffix.
- `docs/project/adr/{NNNN}-{kebab-case-title}.md` = path-derived `adr`, decisions/why not history in current state docs; peer to `spec/`, `design/`, `policy/`, `procedure/`, `concept/`, not under design; requires date/number; no `delivered_by`, `supersedes`, companion or frontmatter cross-reference; outside pending/delivery.
- MUST ADR body reference only earlier ADRs; only forward link optional `## Status` supersession pointer (`Superseded by ADR-NNNN` / `Superseded in part by ADR-NNNN` / `Deprecated`) added when later supersedes; only Status mutable after authoring.
- MUST `planned`, `planned-change`, `change` markers whole lines, only whitespace before `<!--` and after `-->`; no nesting/overlap, plain content only; inline/nested malformed rejected -- accepted markers foldable.
- `docs/_compressed/` = not position, unit/source selected by own position scope, source path relative to docs: `docs/_compressed/general/<taxonomy>/<rest>.md`, `docs/_compressed/domain/<x>/...`, `docs/_compressed/project/...`; company ordinary project paths only.
- MUST unit frontmatter exactly `source_sha256` digest from `instrukt docs units` and `model` authoring model; body per `general/spec/agent-shorthand`; no index names unit, snippet validation skips folder, sync refuses reserved `_compressed` within position; domain no index selects none; missing/out-of-scope source -> orphan never substituted; author/review per `general/procedure/compressed-unit-authoring`, publication owns currency/findings/per-source fallback.
- default index = published snippets + current project; other project via named project | `project/<slug>/` identity.
## Grouped snippets
- MUST related topic group in topic folder, `overview.md` top-level/shared, named sibling specialized variants/facets, folder part of ids, variants require overview, same taxonomy all Markdown members; flat shared-prefix sibling list rejected at review.
- MAY exclusively topic-owned non-Markdown source/render assets beside snippets as companions not members, no taxonomy metadata, never replace `overview.md` or relax same-type rule; architecture may include `canvas.excalidraw` and consumed `canvas.svg`; retain SVG only used by docs/durable surface, no default accumulation.
## Allowed values
- `type` = principle, concept, policy, procedure, design, spec, adr; `scope` = global, project.
- domain name = any except reserved `general`, `project`; refusal names rule.
- `agents` keys in `docs/general/index.yaml` = open provider names per validated syntax independent of configured providers/native loaders.
- `compression` = `off` < `baseline` < `listed` < `everything`, default `baseline`; off none; baseline expanded (+ agents for general) and transitive required reads within position; listed adds delivered listed; everything all delivered position snippets.
- MUST never hand-edit generated documentation index in instrukt state; publication patches only own project entries; authored `index.yaml` separate sources written by position owner.
