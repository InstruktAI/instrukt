---
description: Rendered agent instructions — a repository's rendered `AGENTS.md` is committed, rendered at each commit from the repository's committed content alone (a project's root file renders `docs/project/index.yaml`, doctrine another repository publishes named by the command that reads it; a company home's file is the company's own knowledge), a check in CI catches a commit made without the hook; and the owner of `docs/general/` renders a global file for each agent runtime the selected runtime reports as configured, in that runtime's own home, with per-runtime `agents` snippets, written whole on every sync with no record of what was written, merging exactly the entrypoint-loading settings keys.
---
# Agent Entrypoints — Spec

## What it is

Agents receive instrukt's instructions through files their programs already
load. A repository carries at most one rendered instruction file, the
`AGENTS.md` at its root: instrukt renders it at each commit from what the
commit holds and stages it into it, so every checkout carries it — on a
computer without instrukt, in a linked worktree, and in a cloud agent's clone.
A project's root `AGENTS.md` is the selection in `docs/project/index.yaml`;
a company home's `AGENTS.md` renders its company-owned ordinary project
selection together with its computed Company Capabilities projection under
Company home entrypoint, without company-base. No instruction file below a
repository's root is rendered.
A company's repository also carries its CI-published skill, which is no
instruction file: it is installed from the repository's plugin catalog
(`project/instrukt/spec/feature/publication/company-plugin`).
<!-- planned-change:system-bootstrap-and-on-demand-general -->
The project that owns `docs/general/` also renders a user-scope global file
for each agent runtime the user has configured, found by asking the selected
runtime: the always-on `general` content where a native loader is
established, one line per on-demand domain with the command that loads it,
and that runtime's own `agents` snippets. It sets the one settings key that
<!-- change:system-bootstrap-and-on-demand-general -->
The project that owns `docs/system/` also renders a user-scope global file
for each agent runtime the user has configured, found by asking the selected
runtime: the always-on `system` content where a native loader is
established, one line per on-demand domain (including `general`) with the
command that loads it, and that runtime's own `agents` snippets. It sets the
one settings key that
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
makes a runtime load `AGENTS.md` files. Every instruction file instrukt
renders is its own: it opens with the generated line, is written whole each
time, whatever it held, and no record is kept of what was written. There is no
master file and there are no addenda: a project rendering reads its
`index.yaml`, and a company home's rendering pairs its `index.yaml` with its
committed `company.yaml` capability projection.


## Canonical fields

The root `AGENTS.md` also lists the project's own procedures that declare
subscriptions, under “Configured Responsibilities”, whether or not events is
enabled on the computer that renders it. No branding line is emitted.
instrukt writes no project override instruction file, such as Codex's
`AGENTS.override.md`: the root `AGENTS.md` is the only instruction file
generated in a repository (`general/policy/agent-artifact-governance`). An
`AGENTS.override.md` at the root of a repository whose root `AGENTS.md` is
rendered is a finding of the committed rendering, naming the file: Codex
reads it in place of `AGENTS.md`, so it hides every committed update.
instrukt never deletes it, since it may be a person's own
(`general/policy/agent-artifact-governance`).


### Rendering a selection

The global agent files, the root `AGENTS.md` and `instrukt docs get --domain
<x>` render a position's `index.yaml` the same way. The index model is
`project/instrukt/spec/feature/docs/position-index`; the listing-line
forms and closures are
`project/instrukt/spec/feature/docs/progressive-retrieval`, which also
owns the domain read. This spec owns the grouping and headings. A rendered
section, in order:

<!-- planned-change:system-bootstrap-and-on-demand-general -->
1. **Heading.** `# <Name>`: the position's name with its first letter
   capitalised (`# General`, `# Sdlc`, `# Project`).
2. **Expanded.** Each id in `expanded`, in the order listed, in full with its
   closure: its transitive required reads, each before the snippet that
   requires it. The traversal order is kept: each snippet sits under the
   `# <Domain>` heading of the domain it belongs to, so an `sdlc` snippet
   that a project snippet requires sits under `# Sdlc`, not `# Project`,
   and when the traversal moves to a snippet of another domain a heading for
   that domain opens there — a domain's heading appears again when the
   traversal returns to it (`project/A`, then `sdlc/B`, then `project/C`
   renders `# Project`, `# Sdlc`, `# Project`). `general`'s index names only
   `general` snippets, so a global file's always-on section stays under
   `# General`. Order is never changed to
<!-- change:system-bootstrap-and-on-demand-general -->
1. **Heading.** `# <Name>`: the position's name with its first letter
   capitalised (`# System`, `# General`, `# Sdlc`, `# Project`).
2. **Expanded.** Each id in `expanded`, in the order listed, in full with its
   closure: its transitive required reads, each before the snippet that
   requires it. The traversal order is kept: each snippet sits under the
   `# <Domain>` heading of the domain it belongs to, so an `sdlc` snippet
   that a project snippet requires sits under `# Sdlc`, not `# Project`,
   and when the traversal moves to a snippet of another domain a heading for
   that domain opens there — a domain's heading appears again when the
   traversal returns to it (`project/A`, then `sdlc/B`, then `project/C`
   renders `# Project`, `# Sdlc`, `# Project`). `system`'s index names only
   `system` snippets, so a global file's always-on section stays under
   `# System`. Order is never changed to
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
   group a domain's snippets together. Every heading of a rendered
   snippet is demoted one level, except inside fenced code; an H6 stays H6.
3. **Listed.** One listing line per id in `listed`, leading to
   `instrukt docs get <id>`.
4. **Triggered procedures.** One listing line per procedure of the position
   carrying an `activation_trigger`, naming its trigger and leading to
   `instrukt docs get <id> --closure`.

A global agent file gives its listed snippets and its triggered procedures
each a heading of their own that carries the read command once, in the
headed listing-line form, and their lines carry no command; the root
`AGENTS.md` uses the inline form, each line carrying its command
(`project/instrukt/spec/feature/docs/progressive-retrieval`).

Within one rendered file, a snippet appears in full at most once. A
triggered procedure keeps its trigger wherever it appears and leads to its
`instrukt docs get <id> --closure` command: rendered in full in the selection
(`expanded` and its closure), its trigger line stands directly under its
heading and it is omitted from Triggered procedures; otherwise it appears under
Triggered procedures. Rendering does not silently move or deduplicate
triggered procedures out of `listed` (which position-index validation
rejects under `project/instrukt/spec/feature/docs/position-index`).
A rendering never inlines a pending snippet and drops planned material
(`project/instrukt/spec/feature/publication/project-publication`).
Only references outside code are resolved; a reference inside a code span or
fenced code block is left exactly as written and is never reported as
unresolved.

Wherever this spec says a global agent file, a root `AGENTS.md` or a company
home's `AGENTS.md` holds a snippet in full, that
rendering applies publication's compressed-unit scope and per-source
substitution rules (`project/instrukt/spec/feature/publication/compressed-units`).

### Committed entrypoints

A repository's rendered `AGENTS.md` is committed, and it stands at the
repository's root, where the repository holds its entry index:
`docs/project/index.yaml` in both projects and company homes; the company
composition follows Company home entrypoint.
instrukt renders it from the repository's committed content alone: that index
and the documentation the repository holds. Nothing from the computer enters
that rendering — not the documentation other repositories publish, not the
configuration layers, not the environment — so two computers rendering the
same content with the same instrukt release write the same bytes.

- **The generated line.** Every file instrukt renders opens with one line, an
  HTML comment beginning `<!-- Generated by instrukt`, saying the file is
  generated from the documentation its `index.yaml` selects and that changes
  go there. A file is instrukt's rendering only while its first line is,
  exactly, that line or the line with which releases that rendered from a
  master opened their renderings. A first line that only resembles one of
  them, another tool's included, marks a file that is not instrukt's.
<!-- planned-change:system-bootstrap-and-on-demand-general -->
- **What the repository holds is inlined.** A snippet in the closure of a
  rendered selection is rendered in full when it belongs to a position the
  repository holds: its own `docs/project/`, and `docs/general/` or a
  `docs/domain/<x>/` in its own tree.
<!-- change:system-bootstrap-and-on-demand-general -->
- **What the repository holds is inlined.** A snippet in the closure of a
  rendered selection is rendered in full when it belongs to a position the
  repository holds: its own `docs/project/`, and `docs/system/` or a
  `docs/domain/<x>/` in its own tree.
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
- **What another repository publishes is named, not copied.** A required
  read of a snippet whose position the repository does not hold is rendered
  as one reference line, its id followed by `instrukt docs get <id>
  --closure`; a bare-domain read the repository does not hold, as the domain's
  name followed by `instrukt docs get --domain <x>`. The line carries nothing
  read from outside the repository: no description, no closure.
- **No configured value.** A `@config` directive in a document a committed
  rendering holds in full is a finding naming the document; the door is to
  list that snippet instead, so it is read on demand where `instrukt docs
  get` resolves the value. `@exec`, `@include` and a reference left for an
  agent program to resolve are findings as everywhere
  (`general/policy/agent-artifact-governance`: a reference a rendering would
  leave is a finding, and a committed `AGENTS.md` with one keeps its previous
  content).
- **Written whole.** A rendering is written over whatever the root
  `AGENTS.md` holds, a file a person wrote included; `instrukt init` keeps a
  copy of a hand-written root file first
  (`project/instrukt/spec/feature/repository/project-initialization`;
  `general/policy/agent-artifact-governance`: the rendered `AGENTS.md` is
  instrukt's; what a person writes into it by hand is replaced at the next
  commit, and a person's own instructions belong in documentation).
- **One file, at the root.** No `AGENTS.md` below the repository's root is
  rendered. One there that is instrukt's rendering is removed; any other is
  left as it is. A root `AGENTS.md` that is instrukt's rendering is removed
  in two cases only: where the root `instrukt.yaml` is a project layer that
  declares no company repository and `docs/project/index.yaml` is absent, and
  where the repository has no root `instrukt.yaml` and holds no
  `docs/index.yaml`, whatever else `docs/` holds. A root `instrukt.yaml` that
  cannot be read leaves it as it is. Where the entry index exists and
  rendering it reports a finding, the root file is left as it
  is, as a finding leaves every file. Where the entry index is, or lies
  behind, a symbolic link, nothing is read through it: that is a finding
  naming the index, and the root file is left as it is. The pre-commit
  section, `instrukt docs render` and `instrukt docs render --check` decide
  these the same way.
- **No master.** `AGENTS.master.md` has no meaning as the source of an
  entrypoint: no rendering is made from a file of that name, its presence
  changes what no rendering holds, no check looks for it as a master, and
  instrukt never writes or removes one. A file of that name is whatever
  file it is where it lies. Below `docs/` it is a Markdown file like any
  other there: the ordinary snippet rules read it and report what they
  find. Anywhere else in a repository nothing
  reads it. What a file kept as a master holds reaches agents through
  instrukt's rendering once it is documentation the entry index selects;
  whether and when that file is deleted is its repository's
  (`general/policy/agent-artifact-governance`).

### Project entrypoints

- **The entry index.** A project's root `AGENTS.md` is rendered from
  `docs/project/index.yaml`
  (`project/instrukt/spec/feature/docs/position-index`). The project's purpose
  is a snippet like any other; by convention it is the first id in `expanded`.
- **The root `AGENTS.md`**: the generated line, then the rendering of
  `docs/project/index.yaml` (`expanded`, then `listed`, then the project's
  triggered procedures), as above, then the configured responsibilities. An
  index that selects nothing, in a project with no triggered procedure and no
  configured responsibility, renders the generated line alone.
- **Without `docs/project/index.yaml`**, the project has no rendering, a
  rendering of instrukt's left at its root is removed, and the rendering
  reports a notice naming the missing file. A root `AGENTS.md` that is not
  instrukt's rendering stays as it is.

### When a committed entrypoint is rendered

- **At commit.** instrukt's `pre-commit` hook section renders every
  entrypoint of the repository from the content being committed and stages
  each rendering that differs, and each removal, into the commit being made
  (`project/instrukt/spec/feature/repository/hook-sections`). A finding
  leaves that file as it is in the commit and is reported in the hook-run
  outcome; the commit proceeds.
- **`instrukt docs render`** renders the repository's entrypoints from its
  working tree and writes them; it stages nothing. `instrukt docs render
  --check` writes nothing and exits non-zero naming each entrypoint whose file
  differs from its rendering, each missing one, and each finding. Any stale,
  missing, orphaned, or structurally invalid in-scope compressed unit for the
  rendered entrypoint is a finding that leaves the existing `AGENTS.md`
  untouched and exits non-zero
  (`project/instrukt/spec/feature/publication/compressed-units`). Neither
  needs a home, a publication or a configuration: a fresh clone and the binary
  are enough. Skill outputs are separate CI publication material under
  `project/instrukt/spec/feature/publication/domain-plugin`.
- **Never by sync or checkout.** A sync writes no entrypoint, and no hook
  renders one after a checkout
  (`project/instrukt/spec/feature/repository/hook-sections`).

### A commit made without the hook

A commit made in GitHub's web editor, by a cloud agent or anywhere the hook
section is not installed leaves its entrypoints as they were. The
repository's own CI runs `instrukt docs render --check`, which fails such a
commit naming each stale entrypoint; the repair is `instrukt docs render` and
a commit, or a commit through the hook. A repository that carries the shared
workflows repository's publishing workflow receives from it only the
generated outputs `general/policy/commits` admits for its generated
documentation CI writer, never an entrypoint; that workflow and its renderer
belong to the shared workflows repository
(`project/instrukt/policy/shared-workflows`).
### Company home entrypoint

Committed company identity selects the company rendering through configuration.
The entry index is the ordinary project index; company-owned source grammar and
validation follow `project/instrukt/spec/domain/docs`. The local company
entrypoint contains the company's own selected project knowledge, without the
release base, its description or its on-demand documents. Company-base belongs
only to the CI-delivered company skill under
`project/instrukt/spec/feature/publication/domain-plugin`.

The entrypoint uses the authored generic framing and actual ordinary
company-project source/retrieval locations available to that output. Listed
and triggered company-owned knowledge stays on demand. Generic reading text
comes from the release asset.

The committed-entrypoint configured-value restriction above applies.
An unready or invalid ordinary company source preserves the existing root
entrypoint; it is not absence authorizing deletion. Publication's
entrypoint operation is used by hooks, local rendering and integration;
none of those callers renders skills or the catalog. The runner starts from
the committed entrypoint without rendering it.

The local company entrypoint also renders the computed Company Capabilities
projection owned by `project/instrukt/spec/feature/publication/company-plugin`
(Company Capabilities projection) from the repository's committed
`company.yaml`. Reading committed `company.yaml` uses only the repository tree
being rendered — never local machine configuration or `secrets.env` —
preserving deterministic byte-identical output across computers. A finding on
`company.yaml` — including absence — leaves the existing root `AGENTS.md`
untouched.

Unit decisions belong to
`project/instrukt/spec/feature/publication/compressed-units`; source composition
and final-output framing belong to
`project/instrukt/spec/domain/publication`.
### Global agent files

<!-- planned-change:system-bootstrap-and-on-demand-general -->
Rendered from what is published on the computer, and written only by the sync
of the project that owns `docs/general/`, at the end of a sync that
publishes. They are the computer's own, never committed anywhere.

Every global file opens with the generated line (Committed entrypoints,
above). Where a runtime's file format puts something of its own first, as the
frontmatter of Cursor's rule file does, the generated line follows it.

- **Composition**, per agent runtime, in order:
  1. `general`'s section, rendered from `docs/general/index.yaml`, followed
     by `general`'s own subscribed procedures under “Configured
     Responsibilities”. Its `expanded` and `listed` may name ids of any
     published domain.
  2. One group per other published domain that has an `index.yaml`, ordered
     by domain name: under `# <Name>`, only the domain's `description` with
     the command `instrukt docs get --domain <x>`. A domain's `expanded`
     snippets, `listed` snippets, triggered procedures and configured
     responsibilities are not rendered here; they are what
     `instrukt docs get --domain <x>` renders.
  3. That runtime's `agents` snippets: the ids `docs/general/index.yaml`
     maps to the driver's exact, case-sensitive name, in full with their
     closure, appended to that runtime's file only. Claude appends `claude`
     then `claudeAgent`, sharing the shown-id set so closures appear once.
     An ACP registry agent id is diagnostic identity, never a selection alias.
<!-- change:system-bootstrap-and-on-demand-general -->
Rendered from what is published on the computer, and written only by the sync
of the project that owns `docs/system/`, at the end of a sync that
publishes. They are the computer's own, never committed anywhere.

Every global file opens with the generated line (Committed entrypoints,
above). Where a runtime's file format puts something of its own first, as the
frontmatter of Cursor's rule file does, the generated line follows it.

- **Composition**, per agent runtime, in order:
  1. `system`'s section, rendered from `docs/system/index.yaml`, followed
     by `system`'s own subscribed procedures under “Configured
     Responsibilities”. Its `expanded` and `listed` name `system` ids only.
  2. One group per published domain that has an `index.yaml` (including
     `general`), ordered by domain name: under `# <Name>`, only the domain's
     `description` with the command `instrukt docs get --domain <x>`. A
     domain's `expanded` snippets, `listed` snippets, triggered procedures
     and configured responsibilities are not rendered here; they are what
     `instrukt docs get --domain <x>` renders.
  3. That runtime's `agents` snippets: the ids `docs/system/index.yaml`
     maps to the driver's exact, case-sensitive name, in full with their
     closure, appended to that runtime's file only. Claude appends `claude`
     then `claudeAgent`, sharing the shown-id set so closures appear once.
     An ACP registry agent id is diagnostic identity, never a selection alias.
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
- **Rendering.** Required reads resolve from the documentation published on
  the computer and are inlined; nothing is left for an agent program to
  resolve. `@config` directives resolve against the publishing project's
  effective configuration. A global file that keeps a reference left for an
  agent program to resolve is written as rendered, and the sync reports a
  finding naming the file and the reference and goes on: a domain's
  `description` line comes from what another project published, which this
  sync does not validate again, and one such line stops no other file
  (`general/policy/agent-artifact-governance`: a global file with such a
  reference is written as rendered and named, and the sync goes on;
  `general/principle/trust-and-guardrails`: the next sync rebuilds the file
  once the source is corrected, so a refusal would guard nothing).
- **A domain without `index.yaml`** is absent from every global file; the
  sync reports a notice naming it, and it is found through
  `instrukt docs index --domain <x>`.
- **Targets come from the selected runtime.** The sync asks the runtime that
  `runner.runtime` selects
  (`project/instrukt/spec/feature/configuration/layered-configuration`),
  through its adapter, which enabled instances of which agent runtimes are
  configured and which home each reports, and writes a file for each of
  those runtimes with an established native loader; every other enabled
  instance receives an explicit non-delivery outcome. For T3 the adapter
  reports its enabled provider instances
  (`project/instrukt/spec/feature/runtime/adapter`,
  `project/instrukt/spec/feature/runtime/t3`).
- **Each instance's own home.** A destination is taken only from what the
  runtime reports. A runtime's file is written in the home an enabled
  instance reports. An enabled instance that reports no home receives its
  file in the runtime vendor's default home, and the sync's output names
  that instance and says its home was not reported. Instances with compatible
  selections that share a target share one file; different selections reaching
  one physical file are reported as a target conflict and that target receives
  nothing. An instance with a home of its own receives its file there. An instance whose home the runtime names relative to its own working
  directory, which it does not report, has no known home: the sync names it
  and writes no file and no link for it, never resolving such a path against
  its own working directory.
- **What the sync reports.** Every sync that writes global files names in
  its output each destination it wrote or found current, with the runtime
  and the instances it serves, and each link it ensured, beside the notices
  this section names. That output is where the destinations show:
  `instrukt status` keeps no record of them and reads current configured
  instances and target availability
  (`project/instrukt/spec/feature/publication/instrukt-status`), and
  `instrukt init` reports the ones a first sync will write
  (`project/instrukt/spec/feature/repository/project-initialization`).
- **Links where an instance reads through another folder.** Besides the home
  that receives the file, the runtime reports, per instance, each folder in
  which a link to that file must exist for the instance to read it
  (`project/instrukt/spec/feature/runtime/adapter`,
  `project/instrukt/spec/feature/runtime/t3`). Publication
  ensures there the link the runtime itself makes: the file's name, pointing
  at the file in the home. A file there under that name, or a link pointing
  elsewhere, is replaced by that link; no link is ever removed, and nothing
  is recorded (`general/policy/agent-artifact-governance`: a runtime's
  folders are deployment targets, never a source). The adapter
  reports the folders; publication knows nothing else of the runtime.
<!-- planned-change:system-bootstrap-and-on-demand-general -->
- **Nothing is removed.** A global file stays where it is when its runtime is
  no longer configured, when an instance moves to another home, and when the
  project stops publishing `docs/general/`. Nothing records which files
<!-- change:system-bootstrap-and-on-demand-general -->
- **Nothing is removed.** A global file stays where it is when its runtime is
  no longer configured, when an instance moves to another home, and when the
  project stops publishing `docs/system/`. Nothing records which files
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
  instrukt wrote, and nothing is removed on the strength of a memory
  (`general/policy/agent-artifact-governance`: the sync keeps no record of
  what it wrote and never removes a user-scope instruction file).
- **Destinations.** Publication writes each runtime's user-scope instruction
  file at the location that runtime loads in that home — a file, or one file
  of instrukt's own in a directory of instruction files. For a runtime
  requiring an entrypoint-loading setting, publication merges the setting
  that enables project instruction files alongside its own instruction
  files; a runtime that loads them already needs no settings change.
  Destinations and loading keys are constants of the publication
  implementation, one per runtime instrukt deploys to, each taken from that
  runtime vendor's own documentation (See Also); they are not configuration
  keys.
- **Native loading at T3 v0.1.8.** The adapter resolves `H` from the selected
  runtime's home facts. The native destinations are:

  | Driver | Destination | Home and format |
  | --- | --- | --- |
  | `codex` | `H/AGENTS.md` | Reported shared home or `.codex`; plain Markdown; `32,768 B` (32 KiB) global cap (`max_bytes`); retain shadow links |
  | `claudeAgent` (`claude`) | `H/CLAUDE.md` | `homePath`, `CLAUDE_CONFIG_DIR`, otherwise `.claude`; plain Markdown |
  | `cursor` | `H/rules/instrukt.mdc` | T3 host user's `.cursor`; fixed frontmatter `description: Instrukt doctrine`, `globs: ""`, `alwaysApply: true`, followed by the full rendering |
  | `grok` | `H/AGENTS.md` | Default `.grok`; no selected relocation variable; plain Markdown |
  | `fx` | `H/AGENTS.md` | Instance `FX_HOME`, otherwise `.fx`; plain Markdown |
  | `opencode` | `H/AGENTS.md` | `OPENCODE_CONFIG_DIR`, otherwise `.config/opencode`; plain Markdown |
  | `antigravity` | `H/AGENTS.md` | Default `.gemini`; no selected relocation variable; plain Markdown |
  | `kiro` | `H/steering/instrukt.md` | Instance `KIRO_HOME`, otherwise `.kiro`; plain Markdown |
  | `pi` | `H/AGENTS.md` | Instance `PI_CODING_AGENT_DIR`, otherwise `.pi/agent`; plain Markdown |

  Defaults use the inherited machine user home, never Instrukt's private output
  directory. The only selected relocation variables are `CODEX_HOME`,
  `CLAUDE_CONFIG_DIR`, `OPENCODE_CONFIG_DIR`, `FX_HOME`, `KIRO_HOME` and
  `PI_CODING_AGENT_DIR`. Effective T3 translations into Codex/Claude native
  variables are retained. Nonsecret instance values precede inherited values
  where T3 passes them. Relative or redacted selected overrides are
  `home_unknown`; no default is guessed. Instance `HOME`/`USERPROFILE`, OpenCode
  XDG, Grok variables and private Antigravity profiles do not select targets.
  Relocated Claude/fx output carries `instruction_relocation_unverified`: the
  chosen directory is relocated, but instruction loading is not proven. Cursor's SDK does not take an instance home override. Antigravity
  forces `GEMINI_HOME` to its private profile, but Instrukt does not follow it: its
  default output carries `runtime_home_differs` and does not establish receipt.
  Claude retains the narrowly merged `settings.json` key
  `pluginConfigs.agents-md@builtin.options.instructionFiles` with value
  `claude-md-and-agents-md`. No other row requires a loading setting.
- **Explicit non-delivery.** Muse, generic `acpRegistry` (including a registry
  agent named `gemini`) and unfamiliar drivers have no established generic
  global loader: report `not_delivered`, `mechanism_unestablished`, runtime,
  instance and available registry identity. Unknown homes report `home_unknown`.
  A nonempty native `AGENTS.override.md` shadowing Codex or Pi doctrine reports
  `native_override`; overrides are never changed or deleted. No file, link or
  settings are written for a skipped instance. Previously written files stay.
  Sync and init name each skipped instance and say nothing was delivered;
  a configured instance with no target is distinct from no configured runtime.
  No start-time injection, guessed file, settings database edit or user-message
  prepend substitutes for a missing native mechanism.
- **No runtime, no files.** An unset `runner.runtime` selects the runtime
  compiled into this instrukt
  (`project/instrukt/spec/feature/configuration/layered-configuration`), and
  the sync asks it. When `runner.runtime` names no compiled adapter, no agent
  runtime is configured and no global file is written. When the selected
  runtime cannot be asked, no global file is written in that sync: it
  reports a notice naming the runtime and the cause, publishes the rest, and
  the next sync of that project writes them, whether or not main has moved.
- **`agents` names** use the open syntax in the position-index contract,
  independently of configuration or native-loader knowledge.
- **Written whole, every time.** Each destination is written whole by every
  sync that publishes, whatever it holds: a file another tool or a person
  wrote there is overwritten. Nothing is refused because of what a file holds
  (`general/policy/agent-artifact-governance`: the global agent files are
  instrukt's; what a person writes into one by hand is replaced at the next
<!-- planned-change:system-bootstrap-and-on-demand-general -->
  sync, and a person's own instructions belong in documentation — a snippet
  `docs/general/index.yaml` selects, or an `agents` snippet for that runtime
  — from which the file is rebuilt every time).
<!-- change:system-bootstrap-and-on-demand-general -->
  sync, and a person's own instructions belong in documentation — a snippet
  `docs/system/index.yaml` selects, or an `agents` snippet for that runtime
  — from which the file is rebuilt every time).
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
- **Settings merge.** Only the entrypoint-loading key is set; every other key
  in the settings file, and its other values, stay as they were. A missing
  settings file is created holding only that key. A settings file that cannot
  be parsed is left untouched and named, and the sync goes on: that file is
  the user's (`general/policy/agent-artifact-governance`: an agent's user
  settings belong to its user).
- **No other agent configuration.** A sync writes no skill, MCP server, hook
  or other agent setting into an agent runtime's home. Agents reach declared
  MCP servers through `instrukt mcp`
  (`project/instrukt/spec/feature/runner/mcp-access`), which writes none
  either. Skills reach a repository through its CI publication alone, which
  no sync performs
  (`project/instrukt/spec/feature/publication/domain-plugin`).

Stale, missing, orphaned, or structurally invalid in-scope compressed units —
including a unit whose rendered body keeps a reference left for an agent
program — refuse `instrukt sync` before any write, preserving the last valid
published global agent files and published corpus
(`project/instrukt/spec/feature/publication/compressed-units`).

Where a runtime vendor documents an instruction-file size cap (`max_bytes`),
that cap is a constant of the publication implementation beside the runtime's
destination. It is checked offline by `instrukt docs budget` and enforced as a
hard refusal during `instrukt sync` before any file is written, naming each
over-budget runtime entrypoint with its measured byte size and declared cap
while preserving the last valid published global agent files untouched
(`project/instrukt/spec/feature/publication/compressed-units`).

Publication caps `codex`'s global `H/AGENTS.md` at `32,768 B` (32 KiB) as an
upper-bound guarantee across `instrukt docs budget`, `instrukt sync`, and
`instrukt repo commit`
(`project/instrukt/spec/feature/repository/attributed-commit`); it neither
reads nor modifies Codex's `config.toml`
(`general/policy/agent-artifact-governance`).

#### The uncompressed copy

Every sync that writes global files also writes, for each runtime, the same
rendering with every source in its prose, into the home, at a place no agent
runtime loads or reads as an instruction file, on a case-insensitive file
system as well. It is written whole every time, as the global file is. A
global file that holds a compressed unit names, near its top and in text
every runtime loads, where that uncompressed copy stands and how to read any
snippet it names in full.

## Use cases

### UC-AE1: An agent that checks out a developer's project starts with what the project selected

```gherkin
Given a developer's project whose index selects in full a document stating the project's purpose and a snippet that requires doctrine another repository publishes, lists another snippet, and the project has a triggered procedure
And a subfolder of the project holds an instruction file an earlier instrukt release rendered there, and another subfolder one the developer wrote
When the developer commits through instrukt's hook
Then the commit carries one rendered instruction file, at the repository's root, starting with the line that names it as generated
And it holds the project's purpose and the selected snippet in full
And it names the other repository's doctrine with the command that reads it
And it lists the other snippet and the triggered procedure, each with the command that loads it
And the instruction file the earlier release rendered in the subfolder is gone, and the one the developer wrote is as it was
When an agent checks the repository out on a computer without instrukt
Then it starts with that instruction file
```

### UC-AE2: A developer sees native instruction delivery and explicit non-delivery for configured agent runtimes

```gherkin
Given a developer's runtime has several agent runtimes configured, some with homes of their own, and another agent program is installed but not configured
And the computer publishes always-on doctrine (with a triggered procedure and a subscribed procedure) and an on-demand domain with a description, a triggered procedure and a subscribed procedure
And the agent runtimes' settings hold the developer's own preferences
And one configured agent runtime's global instruction file holds text another tool wrote
When publication runs for the project that owns the always-on doctrine
Then each configured agent runtime with an established native loader receives the always-on doctrine in full in its native format and home
And each of those files carries the line that names it as generated
And every configured instance without an established loader or home is named with its non-delivery reason
And the text the other tool wrote is gone
And it reads one line naming the on-demand domain, its description and the command that loads it
And the always-on doctrine's own triggered procedure and subscribed procedure appear in the global file
And the on-demand domain's triggered procedures and subscribed procedures are absent from the global file
And each configured agent runtime that needs it is set to load project instruction files
And every other setting the developer had is unchanged
And the agent program that is not configured receives nothing
But when the always-on doctrine changes and publication runs while the runtime cannot be asked
Then the rest of the documentation is published
And no global instruction file is written, and the developer is told which runtime could not be asked and why
When publication runs again while the runtime can be asked
Then every configured agent runtime with an established native loader receives the changed doctrine
```

### UC-AE3: A developer gives one agent runtime rules of its own

```gherkin
Given a developer's runtime has two agent runtimes configured
And the always-on doctrine maps a policy to one of them
When publication runs for the project that owns the always-on doctrine
Then that runtime's global instructions end with the policy
And the other runtime's global instructions do not contain it
When the developer maps a policy to another syntactically valid provider name
Then the index remains valid independently of configured instances
But when the provider name is malformed
Then publication is refused and explains the name syntax
```

### UC-AE4: Publication never overwrites global agent instructions the developer wrote (retired)

### UC-AE5: A developer learns that a domain without an index is not on the agents' map

```gherkin
Given a developer's project with a domain that has no index
When publication runs for the project
Then the domain is published and the developer is told it has no index
And the agents' global instructions do not name it
And the domain's snippets are still found by listing that domain
```

### UC-AE6: An agent in a linked worktree receives the published baseline (retired)

### UC-AE7: A fresh primary checkout bootstraps publication once (retired)

### UC-AE8: An operator gives every agent working for a company the company's own knowledge

```gherkin
Given an operator keeps a company's knowledge as ordinary project snippets in its home, which is the company's repository, with an index that selects some in full and lists others
When the operator commits through instrukt's hook
Then the commit carries one instruction file holding the selected company-owned project knowledge, and one line naming each listed company document with its description
And an agent started in the home once the home holds that commit, and an agent that checks the repository out elsewhere, each start with it
But when the operator's change selects doctrine outside the company-owned project entrypoint selection
Then the rendering reports the index and the entry, and the committed instruction file is not changed
```
### UC-AE9: A developer's CI catches instructions a commit left stale

```gherkin
Given a developer's repository whose CI checks its rendered instruction files
When a commit made without instrukt's hook changes the project's index
Then the check fails and names the stale instruction file
When the developer renders the instruction files and commits them
Then the check passes
```

### UC-AE10: Two computers commit the same instructions for the same content

```gherkin
Given two developers' computers that publish different doctrine and hold different configuration
When each commits the same project content through instrukt's hook with the same instrukt release
Then both commits carry byte-identical instruction files
But when the project selects a snippet that reads a configured value
Then the rendering reports the snippet and says to list it instead, and the instruction file is not changed
```

### UC-AE11: An agent in a linked worktree reads the instructions of its branch (retired)

### UC-AE12: An operator keeps a company's knowledge separate from other doctrine (retired)

### UC-AE13: An agent runtime the developer stops using no longer receives instructions (retired)

### UC-AE14: A developer whose agent runtimes could not be asked is told, and the next publication catches up (retired)

### UC-AE15: A developer whose repository still carries a master keeps its instructions until they move them (retired)

### UC-AE16: A developer reads in full what their agents were given

```gherkin
Given a developer's computer publishes always-on doctrine whose sources have current compressed units
When publication runs for the project that owns the always-on doctrine
Then each configured runtime's global instruction file names where its uncompressed text stands
And that text holds the same selection with every source in its full prose
And no agent runtime loads it
```

### UC-AE17: An operator gives hosted company agents live awareness of company capabilities from committed configuration

```gherkin
Given an operator commits a company's configuration declaring its connectors with handles and purposes, its connected services, and its people alongside secret references and transport or OAuth settings
When the operator commits through instrukt's hook or renders the repository's entrypoints
Then the committed root instruction file includes a computed Company Capabilities section naming each agent's handle, channel kind, purpose or role, and admission scope, each connected service's name and endpoint or purpose, and each person's display name and email address
And secret references, transport and session settings, OAuth plumbing, companion skills, and live runtime status are absent from the rendered file
And rendering on another computer without local company secrets produces byte-identical output
But when the company configuration is absent, invalid, or a symbolic link
Then rendering reports the finding and leaves the existing root instruction file unchanged
```

## Known caveats

<!-- planned-change:system-bootstrap-and-on-demand-general -->
- Global files are never removed. The file of a runtime that is no longer
  configured, of a home an instance no longer uses, or of a project that
  stopped publishing `docs/general/` stays where it is, with the doctrine of
  the last sync that wrote it, until the developer deletes it.
<!-- change:system-bootstrap-and-on-demand-general -->
- Global files are never removed. The file of a runtime that is no longer
  configured, of a home an instance no longer uses, or of a project that
  stopped publishing `docs/system/` stays where it is, with the doctrine of
  the last sync that wrote it, until the developer deletes it.
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
- A global file the developer edits is overwritten by the next sync that
  publishes; an edit that should last belongs in documentation.
- A committed rendering names doctrine another repository publishes by its id
  and command. An agent where that doctrine is not published reads the
  project's own content in full and those lines only.
- The rendering depends on the instrukt release that renders it. A CI check
  running another release than the developer's hook may report a difference
  the developer's commit did not cause; CI pins the release it installs.
- A company repository publishes its skill only through the released shared
  workflow; entrypoint rendering publishes no skill.
- Between a commit made without the hook and the commit that repairs it,
  every checkout carries the stale rendering, and a company home started from
  it reads the previous knowledge.
- A home a T3 instance takes only from T3's own process environment is not
  reported to instrukt. Such an instance receives its file in the vendor's
  default home, which the sync names; where it actually runs from another
  home, that home's file is current only up to the last sync that could
  write it.
- On a T3 release newer than the pinned one, a Codex instance with an
  overlay home and a `CODEX_HOME` in its instance environment but no home
  setting is read as the pinned release reads it: its file is written in the
  default home and the overlay is linked to it. Such a release takes that
  `CODEX_HOME` as the shared home instead; when that folder holds an
  `AGENTS.md` of its own, T3 points the overlay's link at it when it next
  creates the provider, and the instance reads that file until the next sync
  links it again.
<!-- planned-change:system-bootstrap-and-on-demand-general -->
- After a sync during which the selected runtime could not be asked, the
  global files stay as they were until the next sync of the project that owns
  `docs/general/`: a hook trigger there, or `instrukt sync` run in it
  (`project/instrukt/spec/feature/publication/project-publication`).
<!-- change:system-bootstrap-and-on-demand-general -->
- After a sync during which the selected runtime could not be asked, the
  global files stay as they were until the next sync of the project that owns
  `docs/system/`: a hook trigger there, or `instrukt sync` run in it
  (`project/instrukt/spec/feature/publication/project-publication`).
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
- Native disable switches, size limits and overrides retain their own behavior.
  A file being present does not establish that a session loaded its current bytes.
- How a runtime combines the rendering with other instruction files in a
  home, and whether it reads it again during a session or when it resumes
  one, is that runtime's.
- Company local discovery and prose reading use the ordinary company-project
  publication and existing source paths. Installed skill files are a separate
  CI output. Company sources use ordinary project editor schemas.
- No entrypoint is rendered from an `AGENTS.master.md`. A project whose
  purpose is still in a master commits a root `AGENTS.md` without it at its
  next commit through the hook, until the purpose is a snippet its index
  selects.
- Listed company-project material stays on demand through the ordinary
  published reader or its available checkout path. The local entrypoint
  promises no access to the CI skill's embedded base or packaged files.
- A start in a company home renders nothing and takes no docs lock, so it
  never waits on a sync that is publishing; it reads the `AGENTS.md` the
  home holds.

## See Also

- [project/instrukt/spec/domain/publication](../../domain/publication.md) — the publication context.
- [project/instrukt/spec/feature/runtime/adapter](../runtime/adapter.md)
- [project/instrukt/spec/feature/runtime/t3](../runtime/t3.md)
- [project/instrukt/spec/feature/publication/project-publication](project-publication.md) — the sync the global files are part of.
- [project/instrukt/spec/feature/repository/hook-sections](../repository/hook-sections.md) — the `pre-commit` section that stages the renderings.
- [project/instrukt/spec/domain/docs](../../domain/docs.md) — the `index.yaml` model these renderings follow.
- Each runtime's user-scope location, from its vendor: Claude Code https://code.claude.com/docs/en/memory; Codex https://learn.chatgpt.com/docs/agent-configuration/agents-md; pi https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/configuration.md; OpenCode https://github.com/anomalyco/opencode/blob/dev/services/site/src/docs/content/instructions.mdx; Kiro https://kiro.dev/docs/steering/; Antigravity https://antigravity.google/docs/rules; fx https://fx.sh/docs/configure-fx/project-instructions; Grok Build https://docs.x.ai/build/features/project-rules. Cursor local user rules https://prod.cursor.com/help/customization/rules#where-are-rules-stored and native rule format https://cursor.com/docs/rules#rule-file-structure; Muse Code documents user rules without a location (https://dev.meta.ai/docs/muse-code/configuration).
- T3's configured provider instances and their settings: `packages/contracts/src/settings.ts` and `packages/contracts/src/providerInstance.ts` in `pingdotgg/t3code`.
