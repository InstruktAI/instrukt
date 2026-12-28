---
description: Retrieval primitives — `instrukt docs index` lists ids, `instrukt docs get` reads snippets through the read pipeline with configured values, `--closure` reads any snippet with its transitive required reads, and `get --domain` reads a domain on demand.
---

# Progressive Retrieval — Spec

## What it is

Agents read documentation in steps so they load only what the task needs, and
the CLI decides nothing on their behalf:

1. **Index** — `instrukt docs index` lists snippet ids with one-line
   descriptions.
2. **Get** — `instrukt docs get <id…>` returns the selected snippets' bodies
   and names their required reads.
3. **Follow up** — the caller fetches the named required reads with another
   `get`. Required reads are never loaded implicitly, except as a closure
   (`--closure`), which reads one snippet with everything it requires in one
   pass.
4. **Domain** — `instrukt docs get --domain <x>` reads what a domain renders
   in full, reached from that domain's one line in the agent's global file.

References are snippet ids everywhere a snippet names another — in
`## Required reads`, See Also and prose — and these commands resolve them; no
snippet names another by path alone. In Required reads and See Also, a
same-repository id may carry a relative Markdown link to its file; the id is
still the reference. References to another repository and bare-domain reads
are plain ids or domain names.

The commands discover snippets through the global index in the home's state
(`~/.instrukt/state/`), written by publication with the published files. No
index file is generated into a repository. Every project snippet is read from
`~/.instrukt/docs/project/<slug>/…`, published from its committed main like
general and domain content. Source checkout paths remain authoring provenance,
not retrieval locations. Working-tree validation is a separate surface
(`project/instrukt/spec/feature/docs/snippet-validation`).

When a requested published entry cannot be decoded, `docs get` names the
entry and its decode error. A request containing multiple unreadable or unknown
IDs reports each of them.

## Canonical fields

### Index

- **Default view:** `system`, every published domain (`general` included), plus
  the project snippets of the project the caller stands in — the repository
  containing the working directory, matched by the `project` slug its
  `instrukt.yaml` declares. Outside any project the view holds the published
  positions only.
- **Filters** (each only narrows):

  | Filter | Effect |
  | --- | --- |
  | `--domain <x>` | every id of that domain (`system` and `general` included); repeatable; project snippets drop out; an unknown domain fails non-zero, naming the valid domains |
  | `--areas <t,…>` | only these taxonomy types |
  | `--target <slug>` | only snippets the todo delivers or has pending material for (`project/instrukt/spec/feature/docs/pending-documentation`) |
  | `--project <slug>` | lists only that project's snippets |

- **Source:** a listing that names a position opens with that position's
  source, read from publication state, which records the publishing checkout
  per position: the absolute path of the position's folder in the checkout it
  was published from, the published commit, and the repository's remote URL
  (`none` when the repository has no remote). `--domain <x>` opens with the
  source of each named domain (`docs/domain/<x>/`, or `docs/system/` for
  `system`); `--project <slug>`, and the project section of the default view,
  opens with the project's source, its `docs/project/` folder in the
  project's source checkout. This is where the position's snippets are changed;
  retrieval reads the committed published store, not this source path.
- **Entry line:** `<id>: <description>`, followed by `(delivered by: <slugs>)`
  for a pending snippet and `(superseded by: <slugs>)` for a live snippet with
  pending material. Entries are ordered by taxonomy (principle, concept,
  policy, procedure, design, spec, adr), then scope, then id.

- **Advisory routine metadata:** a delivered procedure declaring
  `default_schedule` (`general/spec/snippet-authoring-schema`) carries an
  advisory suffix `(default schedule: <expr>, catch_up: <once|skip>)` on its
  index line (defaulting `catch_up` to `once` when omitted), and a delivered
  procedure declaring `default_subscriptions` carries an advisory suffix
  `(default subscriptions: <pattern1>, <pattern2>)` on its index line (both
  suffixes appear when both are declared), so `instrukt docs index --areas
  procedure` (optionally narrowed by `--domain` or `--project`)
  deterministically surfaces ready-to-configure recurring and event-driven
  procedures without mutating `company.yaml` or activating any routine on its
  own.
- **Shape:** a header naming the available filters, the entries, a closing
  line directing the caller to `instrukt docs get` with the ids of interest,
  and a note explaining the pending suffixes and the `--target` view.

### Pending documentation source

`docs index --target <slug>` and `docs get <id> --target <slug>` read the todo's recorded `<slug>/work` worktree, including unpublished new snippets and pending companions. They never substitute the main checkout for an unresolved todo workspace. Pending documentation folds into the current contract on `main` when the todo delivers through `integrate`.

### Get

- **Opening line.** Every read the command prints, whether of ids, of a closure
  or of a domain, opens with the size of the text that follows, in characters:

  ```text
  # This text is <characters> characters, which may be more than your tool shows at once. Continue once you have read all of it: the rules you have not seen apply to your work too.
  ```

  An agent's tool may shorten what a command printed; the size tells the agent
  whether it has the whole text. The text is always printed whole, in one read.
  A jailed session's read through the guest command proxy carries no such line.
- Every id resolves to its published file in the home; a project id resolves
  under `docs/project/<slug>/…`. A project
  id of another project is read from any location; no project flag is needed.
- An unknown id prints an error naming it and exits non-zero; known ids in the
  same call are not rendered.
- Each rendered snippet is a header block (id, type, domain, scope,
  description, source) followed by its body. `source` is the absolute path of
  the snippet's file in the checkout it was published from (for a project
  snippet, its file in its project): the file to edit to change it. The output
  header lists the required reads that were not loaded and must have been read
  at least once: a snippet read by its id, a bare-domain read by its domain
  name with `instrukt docs get --domain <x>`.
- Required reads are resolved transitively, by id. A project snippet's
  required reads follow its own project's snippets and published snippets
  only.
- A snippet's required reads are listed in the order the snippet declares
  them.
- A withheld snippet's required reads are not named.
- A live snippet with pending material, read without `--target`, is followed
  by a notice naming the owning slugs and how to read their view.

### Supported documentation

Listing and reading serve system, domain and project snippets. A dedicated
third-party document collection is not a discovery or read source. The
collection-only `--third-party` selector is not offered or accepted. A former
collection id does not resolve to a curated document and follows ordinary unknown-id
handling. Generic snippet listing, project selection on `index`, reads,
closures, configured-value interpolation and pending documentation retain
their contracts.

### Closure

`--closure` takes exactly one snippet id, delivered, and no `--target`. A
closure request naming several ids is refused with an error saying a closure
is read for exactly one snippet. It renders the snippet, every transitive
required read once, and, for each bare-domain read, that domain's `expanded`
set with its own closure, listing the included ids in
its header; a domain read is listed by its domain name. Transitive reads are
listed depth-first in declaration order, each once, at its first occurrence.
For a procedure carrying root frontmatter (`role`, `subscriptions` or
`activation_trigger`), a required read that is pending, resolves to no readable
published snippet, or names a domain without an
`index.yaml` refuses the closure, naming it. For any other snippet such a read
is left out. Triggered-procedure listing lines direct to this form.

- **Compressed units in closures.** Every snippet rendered in `--closure` (both
  included required reads and the requested snippet) is held through
  publication's home compressed-unit resolution contract
  (`project/instrukt/spec/feature/publication/compressed-units`) when its
  owning position's compression scope admits it and a current, structurally
  admissible unit is published, with its body passing through `@config`
  resolution for the caller's session. When at least one snippet in the closure
  is held as a compressed unit, the notation legend is emitted once at the top
  before the first snippet block; when none is held compressed, no legend is
  emitted. If a published home unit is unreadable or behind a symbolic link,
  that snippet degrades safely to its published prose with a warning in the
  closure header. Plain direct `instrukt docs get <id>` (without `--closure`)
  always returns full authoritative prose.
- **Ambient system deduplication.** When rendering a non-system closure (the
  requested snippet's domain is not `system`), already-ambient `docs/system/`
  baseline snippets — those expanded by the published `docs/system/index.yaml`
  and their transitive closure — are omitted from the rendered bodies and from
  `# Required reads (included):`, and are listed clearly in the closure header
  (`# Ambient system reads (omitted): ...`). Non-ambient `system` snippets and
  all `general` domain snippets stay included, and a closure whose requested
  snippet belongs to `system` omits no ambient system snippets.

<!-- planned:refresh-standing-knowledge -->

- **Knowledge revision.** The closure header states the revision of what the
  read delivered (`# Knowledge revision: <12 hexadecimal digits>`). It is a
  digest over the id and current published prose of the requested snippet and
  of every read the closure follows in order, the ambient system reads it
  omits from the text included, and over each read it left out. Two reads
  state the same revision when, and in practice only when, the caller was
  directed to the same published prose. Prose is taken before configured
  values resolve and before compressed units are chosen: a value differs per
  caller, and a unit is a form of the prose. A changed configured value or
  regenerated unit therefore leaves the revision as it was. The caller's
  visibility decides what is covered, as it decides what is read.

<!-- /planned:refresh-standing-knowledge -->

### Domain read

`instrukt docs get --domain <x>` renders domain `<x>`'s position index
(`project/instrukt/spec/feature/docs/position-index`); `system` and `general`
are read the same way. It takes no ids, no `--closure` and no `--target`: it
reads the current contract.

- **Content, in order:** every `expanded` snippet in full with its closure,
  each snippet once across the whole read; then one listing line per `listed`
  id; then one listing line per procedure of that domain carrying an
  `activation_trigger`; then the domain's subscribed procedures under
  Configured Responsibilities.
- **Format:** grouped and formatted by the shared selection rendering
  (`project/instrukt/spec/feature/publication/agent-entrypoints`). For
  an on-demand domain this is the full content its description line in the
  global file stands for, not merely that line.
- Each rendered body passes the read pipeline below, so configured values
  resolve for the caller. A required read of an `expanded` snippet that is
  pending or cannot be read is left out and named in the output header.
- **No index:** for a published domain without `index.yaml`, the read prints
  that the domain has no `index.yaml`, directs the caller to
  `instrukt docs index --domain <x>`, and exits zero.
- An unknown domain, or a reserved name other than `system`, fails non-zero,
  naming the valid domains.

Each baseline snippet in the domain read's `expanded` closure is held through
publication's compressed-unit rendering contract
(`project/instrukt/spec/feature/publication/compressed-units`), and its held
body passes the read pipeline below so configured values resolve for the
caller. Closure reads (`instrukt docs get <id> --closure`) apply the same
compressed-unit contract per snippet (Closure, above); plain direct snippet
reads (`instrukt docs get <id>` without `--closure`) always return full
authoritative prose.

### Listing lines

A listing line stands for one snippet and leads an agent to the command that
reads it, in one of two forms. In the inline form, the domain read's, each
line carries its command, as in the table below. In the headed form, a
heading over a run of lines of one kind carries the command once, and each
line carries the rest: `` - <id>: <description> `` under a heading naming
`instrukt docs get <id>`, and `` - <id>: <description> — when: <activation_trigger> ``
under a heading naming `instrukt docs get <id> --closure`. Which form another
rendering uses is that rendering's
(`project/instrukt/spec/feature/publication/agent-entrypoints`).

| Stands for | Line |
| --- | --- |
| a `listed` snippet | `` - <id>: <description> — `instrukt docs get <id>` `` |
| a procedure with an `activation_trigger` | `` - <id>: <description> — when: <activation_trigger> — `instrukt docs get <id> --closure` `` |

### Read pipeline

Every body `get` renders passes, in order:

1. **Pending gate** — a pending snippet outside the lens is withheld with a
   notice (`project/instrukt/spec/feature/docs/pending-documentation`).
2. **Companion** — with `--target <slug>`, that slug's companion replaces the
   body when it exists.
3. **Planned lens** — planned blocks resolved for the lens; hidden content never executes.
4. **`@config`** — each visible configured-value directive is resolved (below).
5. **Frontmatter** — stripped.
6. **Required reads** — the section is stripped from the body.

Required-read extraction uses each reference link's id text. Rendering
reduces links in Required reads and See Also to that text. Agent-facing output carries ids only,
including closure and domain reads and rendered agent files; link targets
never participate in resolution. Other Markdown links and code examples stay
as authored.

### Configured values

A configured value is the directive `<!-- @config: <path> -->` in a snippet
body. `get` resolves `<path>` in-process through configuration's `get`, with the
same interpolation and the same refusals: an unknown path, and
`runtime.session_id` read without the selected adapter's caller context
(`project/instrukt/spec/feature/configuration/interpolation`).

- It runs no shell and no subprocess. It resolves exactly as
  `instrukt config get <path>` would for the caller: against the effective
  configuration of the project the caller stands in (project over global),
  found by the same project resolution `index` and `get` use for project docs,
  or against the global layer alone outside a project. Project checks come from
  the project's documentation, not an `actions` configuration key.
- It resolves on every read, never cached.
- The value replaces the directive as a fenced block, rendered as
  `instrukt config get` prints it; a structured value prints as YAML.
- A refusal replaces the directive with a visible notice naming the path and
  the reason; `get` prints the whole output and then exits non-zero.

Published snippets carry the directive unresolved; only the reader's `get`
resolves it. Rendered agent files resolve it at publication instead, against
the publishing project's effective configuration with no runtime session,
which is publication's contract.

The snippet format has no directive that runs a command or includes another
file. A leftover `<!-- @exec: … -->` or `<!-- @include: … -->` is never run or
expanded: `get` shows it as inert text, and validation reports it as a finding
(`project/instrukt/spec/feature/docs/snippet-validation`).

### Publication behind main

When the caller stands in a project whose canonical main is ahead of the
commit publication last published for it, `index` and `get` print a warning
naming both commits alongside their normal output. They publish nothing.

### Visibility gating

Retrieval enforces each snippet's `visibility` (`local` < `internal` < `public`)
by construction from the caller's recorded session assignment
(`project/instrukt/spec/feature/configuration/roles-and-capabilities`), never
from a caller-supplied CLI flag. `local` means on the computer only — readable
by every agent running on that computer across global, domain, and own
project/company-home positions with no per-session exceptions:

| Caller relationship (`ReadAccess`) | Own company project (`company-<key>`) | Global / domain positions | Other projects / companies |
| --- | --- | --- | --- |
| `Full` (no company-scoped assignment) | `local`, `internal`, `public` | `local`, `internal`, `public` | `local`, `internal`, `public` |
| `Company(key)` (assignment names `company: key`) | `local`, `internal`, `public` | `local`, `internal`, `public` | `public` only |
| `PublicOnly` (jailed proxy caller inside a company guest) | `public` only | `public` only | `public` only |

- **`docs index`:** omits non-admitted snippets from listings and suppresses
  `# Source of project <slug>:` checkout paths for projects outside the
  caller's relationship (`Company(key)` requesting another project).
- **Jailed `PublicOnly` retrieval:** `docs index`, `docs get`, and `docs get --closure` admit only `public` snippets across every position (including the company's own repository and global domains), suppress `# Source of ...` and `source:` local checkout paths everywhere, and treat any `local` or `internal` id as an unknown id without disclosing its existence.
- **`docs get` (plain and `--closure`):** treats any non-admitted requested id
  identically to an unknown id (preventing existence disclosure), omits
  non-admitted targets from transitive required reads, and suppresses the
  checkout path in `source:` for foreign projects outside the caller's
  relationship.
- **`docs get --domain <x>`:** admits all three levels for every agent on the
  computer (`Full` and `Company(key)` alike).

## Use cases

### UC-DR1: An agent loads the documentation a task needs

```gherkin
Given an agent acting for a developer works in a project that has published its documentation
When it lists the documentation filtered to the areas and domains its task concerns
And it reads the snippets it selects
Then it receives each selected snippet's current text
And it is told, by id, which required reads it has not yet loaded
And nothing it did not ask for is loaded
```

### UC-DR2: An agent reads a snippet with everything it requires

```gherkin
Given an agent acting for a developer needs a snippet whose required reads name other snippets by id and domains by name
When it reads that snippet as a closure, whether a procedure it is directed to run, a design or an overview
Then it receives the snippet, each of its non-ambient transitive required reads once, and what non-system domains they name show in full, in one read
And any already-ambient system baseline reads in a non-system closure are omitted from the rendered bodies and named in the closure header
And the snippets' text names no path on the author's computer; only the source lines in the headers name where each snippet is authored
But when a required read of a procedure that carries root frontmatter is still pending or cannot be read
Then the read is refused and names the required read that blocked it
And for a supporting procedure or any other snippet such a read is left out and named
But when it asks for a closure of several items at once
Then the read is refused and says a closure is read for exactly one snippet
```

### UC-DR3: An agent reads instructions that carry values from its own session

```gherkin
Given a published procedure whose text asks for a configured value
And two agents acting for the same developer run in different sessions on one machine
When each agent reads that procedure
Then each receives the text with the value resolved for its own session at the moment of reading
And the published procedure itself still carries the request, not a value
But when the value cannot be resolved
Then the agent receives the text with a notice naming the value and why it could not be resolved, and the read reports failure
But when a snippet tries to run a command instead of asking for a value
Then publication refuses it and names the file
And reading such a snippet runs nothing
```

### UC-DR4: An agent reads a domain on demand

```gherkin
Given an agent's global instructions carry one line for a published domain, naming the command that reads it
When the agent reads that domain
Then it receives every snippet the domain shows in full, each with what it requires and each once
And one line for each snippet the domain lists and each procedure it can be asked to run, each line naming the command that reads it
But when the domain has no index
Then it is told the domain has no index and how to list the domain's snippets instead
```

### UC-DR7: An agent finds where a domain's doctrine is authored

```gherkin
Given a domain is published on a developer's computer from a checkout of its docs repository
When an agent acting for the developer lists that domain's snippets
Then the listing opens with the folder in that checkout the domain is authored in, the commit that was published, and the repository's remote
```

### UC-DR8: An agent finds the file behind a snippet it read

```gherkin
Given an agent acting for a developer has read a published snippet it wants to improve
When it reads the snippet
Then the snippet's header names the file in its publishing checkout that holds it
```

### UC-DR9: An agent reads clickable references as ids

```gherkin
Given a developer's snippets use same-repository links by id in Required reads and See Also
When an agent acting for the developer reads a snippet, its closure or its domain
Then references are shown as plain ids and required reads resolve by id, each once
And the rendered agent instructions carry the same plain-id references
And other Markdown links and code examples remain as authored
```

### UC-DR10: An agent reading a compressed domain baseline resolves session values and reads full prose on demand

```gherkin
Given a published domain whose baseline carries a compressed unit asking for a configured value
And two agents acting for the same developer run in different sessions on one machine
When each agent reads that domain on demand
Then each receives the compressed baseline with the configured value resolved for its own session
When either agent reads that snippet directly by name
Then it receives the snippet's full prose
```

### UC-DR13: An agent reads current documentation without a retired collection (retired)

### UC-DR14: An agent reads a closure with compressed units and ambient-system deduplication while direct reads return full prose

```gherkin
Given a developer's computer publishes always-on system doctrine (with expanded baseline snippets and a non-ambient listed snippet), on-demand general doctrine, and a domain whose baseline snippets carry current compressed units (including one asking for a session-configured value)
When an agent acting for the developer reads a domain procedure as a closure that requires an ambient system baseline snippet, the non-ambient system snippet, an on-demand general snippet, and a compressed domain baseline snippet
Then the closure omits the ambient system baseline snippet from its rendered bodies and names it in the closure header
And the closure includes the non-ambient system snippet and the on-demand general snippet, and renders the compressed domain baseline snippet as its compressed unit with the notation legend once at the top and the configured value resolved for the caller's session
When the agent reads a system procedure as a closure that requires an ambient system baseline snippet
Then the ambient system baseline snippet is included (held compressed) rather than omitted
When the agent reads the compressed domain baseline snippet directly without `--closure`
Then it receives the snippet's full authoritative prose with no notation legend
```

### UC-DR15: Retrieval gates snippets by visibility and the caller's relationship to each position

```gherkin
Given a computer publishes a global domain containing `local`, `internal`, and `public` snippets alongside two company repositories (`company-acme` and `company-beta`), each holding `local`, `internal`, and `public` snippets
When an unrestricted operator or non-company session lists and reads across all positions
Then it receives `local`, `internal`, and `public` snippets across the domain and both companies
When a session whose recorded assignment binds it to `company: acme` lists and reads documentation
Then it receives `local`, `internal`, and `public` snippets from `company-acme` and from the global domain (via `index`, `get`, `--closure`, and `get --domain`)
And it receives only `public` snippets from `company-beta` (with `company-beta`'s checkout path suppressed in `index` and `get`)
And requesting a `local` or `internal` snippet of `company-beta` directly fails as an unknown id without disclosing its existence
```

### UC-DR16: An agent discovers ready-to-configure routines with their advisory schedules and subscriptions

```gherkin
Given a computer publishes delivered domain and company procedures declaring advisory default schedules, advisory default subscriptions, or both alongside ordinary procedures
When an agent acting for a company administrator or operator lists published procedures filtered by area, domain, or company project
Then each delivered procedure declaring advisory routine metadata displays its advisory default schedule and catch-up policy and/or its advisory default subscription patterns on its index line
And listing procedures mutates no company configuration and activates no routine on its own
```

### UC-DR17: A jailed session retrieves only public knowledge without disclosing non-public snippets or local paths

```gherkin
Given a company guest publishes global domain snippets and its own company snippets spanning `local`, `internal`, and `public` visibility levels
When a jailed agent acting for an external visitor lists and reads documentation through the guest command proxy
Then it receives only `public` snippets across both the company's own knowledge and published domains
And local checkout paths are suppressed from both listings and snippet headers
And requesting any `local` or `internal` snippet directly (including from the company's own repository) fails as an unknown id without disclosing its existence
```

## Known caveats

- UC-DR5 and UC-DR6 are retired: their goals are part of UC-DR2. Their ids are not reused.

- The planned lens runs before configured values are resolved, so hidden content is never resolved.
- `--project <slug>` lists only that project's snippets. An unknown slug lists nothing and says no such project has published.
- A missing published project file makes `get` name the project and missing
  store path and direct the caller to republish from that project; it never
  falls back to the primary worktree.
- `docs index` entry lines carry no command; its closing line names `instrukt docs get`. Only renderings of a position index carry listing lines.
- A bare-domain required read brings only that domain's `expanded` set, never its `listed` lines or triggered procedures.

## See Also

- [project/instrukt/spec/domain/docs](../../domain/docs.md)
- [project/instrukt/spec/feature/docs/position-index](position-index.md)
- [project/instrukt/spec/feature/docs/pending-documentation](pending-documentation.md)
- [project/instrukt/spec/feature/configuration/interpolation](../configuration/interpolation.md)
- [project/instrukt/spec/feature/publication/agent-entrypoints](../publication/agent-entrypoints.md)
