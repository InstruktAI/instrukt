---
description: Living non-contract workspaces under `~/.instrukt/workspaces/{global,project/<slug>}/<name>/` managed through `instrukt workspace init|update|show|list|rm|restore` with CLI-owned per-folder `.meta.yaml` envelopes, explicit non-mixing scopes, reversible soft removal, and native prose editing.
---

# Living Workspaces — Spec

## What it is

A living workspace is a durable, non-contract directory under the user's
instrukt home (`~/.instrukt/workspaces/`) where agents and developers hold
evolving explorations, research dossiers, brainstorms, designs, comparisons,
and cross-session handoffs before any durable material is selectively extracted
into canonical Git-tracked documentation.

The `instrukt workspace` CLI owns only the predictable envelope — folder
creation, explicit scope routing, and atomic per-folder metadata — while agents
read and edit prose files (`index.md` and any supporting files or subfolders)
directly using native file tools (`general/principle/intelligence-boundaries`).
Selective extraction into canonical documentation stays intelligence-owned;
there is no workspace promotion CLI, no central workspace index file, and no
git-clone listing mixed into workspace commands.

Command capability admission is owned by
`project/instrukt/spec/feature/configuration/roles-and-capabilities`. Offsite
backup inclusion of `~/.instrukt/workspaces/` is owned by
`project/instrukt/spec/feature/runner/home-backup`.

## Canonical fields

### Scopes and layout

Workspaces live under `~/.instrukt/workspaces/` in two explicit, non-mixing
scopes:

| Scope | Location | Purpose |
| --- | --- | --- |
| Global | `~/.instrukt/workspaces/global/<slug>/` | Cross-project research, comparisons, and platform explorations |
| Project | `~/.instrukt/workspaces/project/<project-slug>/<slug>/` | Project-bound brainstorms, designs, peer discussions, and handoffs |

Workspace folders are never stored inside local project repositories. Paths
never change when a workspace is archived.

### Explicit scope flags

<!-- planned-change:restore-company-analysis -->
Every `instrukt workspace` subcommand (`init`, `update`, `show`, `list`, `rm`,
`restore`) obeys identical, non-mixing scope resolution:
<!-- change:restore-company-analysis -->
Every `instrukt workspace` subcommand (`init`, `update`, `record`, `show`,
`list`, `rm`, `restore`) obeys identical, non-mixing scope resolution:
<!-- /planned-change:restore-company-analysis -->

- **No scope flag (inside a project repository):** targets only the invoking
  repository's project scope (`project/<current-project>/`).
- **No scope flag (outside any project repository):** refuses non-zero, naming
  `--global` and `--project <slug>`.
- **`--global`:** targets only global workspaces (`global/`).
- **`--project <slug>`:** targets only that project's workspaces
  (`project/<slug>/`).
- **`--global` and `--project <slug>` together:** refused non-zero as mutually
  exclusive.
- There is no `--all-projects` flag, and workspace commands never list or
  mutate external repository clones under `~/.instrukt/cache/git/`.

### Self-contained folder contract

Each workspace folder holds:

<!-- planned-change:restore-company-analysis -->
- **`.meta.yaml`** (hidden, written atomically and exclusively by
  `instrukt workspace`): typed metadata envelope (`schema_version: 1`, unknown
  fields refused) carrying:
  - `title` — human-readable title;
  - `summary` — concise one-line summary;
  - `status` — `active` or `archived`;
  - `tags` — normalized list of lowercase kebab-case tags (deduplicated and
    sorted on write);
  - `repos` — optional list of plain external repository references
    (`<host>/<owner>/<repo>`);
  - `revisions` — revision counter initialized to `1` on creation and
    incremented on every `update`;
  - `promoted` — optional breadcrumb list of canonical snippet IDs already
    extracted from this workspace;
  - `created_at` and `updated_at` — RFC 3339 timestamps.
- **`index.md`** — the single conventional living prose entry point and file
  map, created with a minimal starter template by `init` only when absent and
  revised in place by agents (carrying no duplicate `Status:` metadata header).
- **Supporting files and subfolders** — unprescribed, self-explanatory
  filenames (plus optional `index.html` for visual reading), never scraped or
  graded by the CLI.
<!-- change:restore-company-analysis -->
- **`.meta.yaml`** (hidden, written atomically and exclusively by
  `instrukt workspace`): typed metadata envelope (`schema_version: 2`, unknown
  fields refused) carrying:
  - `title` — human-readable title;
  - `summary` — concise one-line summary;
  - `status` — `active` or `archived`;
  - `tags` — normalized list of lowercase kebab-case tags (deduplicated and
    sorted on write);
  - `repos` — optional list of plain external repository references
    (`<host>/<owner>/<repo>`);
  - `revisions` — revision counter initialized to `1` on creation and
    incremented on every `update` and `record`;
  - `created_at` and `updated_at` — RFC 3339 timestamps;
  - `sources` — the workspace's source record: its extraction and
    repository-read entries (Source records).

  Every workspace command refuses a version 1 envelope and names
  `instrukt install`, the upgrade boundary that converts it once.
- **`index.md`** — the single conventional living prose entry point and file
  map, created with a minimal starter template by `init` only when absent and
  revised in place by agents (carrying no duplicate `Status:` metadata header).
- **Supporting files and subfolders** — unprescribed, self-explanatory
  filenames (plus optional `index.html` for visual reading), never scraped or
  graded by the CLI.
<!-- /planned-change:restore-company-analysis -->

A directory under a workspace scope that lacks `.meta.yaml` or holds an
unreadable or invalid `.meta.yaml` is reported explicitly as unregistered or
invalid rather than silently dropped or guessed from prose.

Listing and inspection are read-only: neither command purges retained removals
or changes workspace files, metadata, or unrelated runtime state. Expiry purge
runs only with a mutating workspace command.

<!-- planned:restore-company-analysis -->
### Source records

A workspace keeps one record of what was extracted from it or read for it and
what came of it, so a later session continues from what was already done
instead of redoing it. The record follows the one content-identity record
method every host shares: each entry names its source, the source's identity,
when it was handled and what it produced, none when it produced none, and the
identity, not the name, decides sameness. A workspace adds nothing to those
shared fields; its entries are of two kinds.

- **Extraction from the workspace's own prose.** The entry names the entry
  document or note extracted from, its content identity at that time, when,
  and the canonical snippet identities produced. An extraction recorded
  before the record existed keeps the snippets it produced, with its source
  and time recorded as unknown.
- **An external repository read.** The entry names the repository and the
  revision the work read. Whether the repository moved on since is answered
  with plain git against the clone cache
  (`general/procedure/git-repo-ingestion`), never by the workspace; the
  workspace's linked repositories stay the discovery link to it.
- **Asking changes nothing.** Asked for its record, the workspace lists every
  entry with what it produced and reports each extraction unchanged, changed
  since extraction when its note's content now differs from its recorded
  identity, removed when its note is gone, or unknown when it was carried
  forward without a known source, and alters neither files nor record.
- **Recording is explicit.** An entry enters the record only when an agent
  records it, with what it produced, so the record is the workspace's one
  account of what was extracted or read and when. A source whose identity is
  already recorded gets no second entry: recording it again adds only the
  snippets it newly produced.
- **Removal keeps history.** An entry stays in the record when its note is
  removed.

The record is structured data only instrukt's commands write, apart from
prose, which stays native files
(`general/principle/intelligence-boundaries`).
<!-- /planned:restore-company-analysis -->

### Commands

<!-- planned-change:restore-company-analysis -->
| Command | Contract |
| --- | --- |
| `instrukt workspace init <slug> [--title <title>] [--summary <summary>] [--tag <tag>...] [--repo <repo>...] [--global \| --project <slug>]` | Idempotent join-or-create: when absent, requires `--title` and `--summary` (refusing non-zero naming both if omitted), creates the workspace folder, writes `.meta.yaml` atomically, and creates starter `index.md` if absent; when already present, `--title` and `--summary` are optional and ignored, existing metadata and files are preserved unchanged, and its path, metadata, and file listing are printed. |
| `instrukt workspace update <slug> [--title <title>] [--summary <summary>] [--status active\|archived] [--tag <tag>...] [--untag <tag>...] [--repo <repo>...] [--unrepo <repo>...] [--promoted <id>...] [--global \| --project <slug>]` | Atomically updates `.meta.yaml`, increments `revisions`, and refreshes `updated_at` without touching prose files; refuses non-zero if the workspace does not exist or has invalid metadata. |
| `instrukt workspace show <slug> [--global \| --project <slug>]` | Read-only inspection printing `.meta.yaml` metadata, absolute folder path, and directory file listing without modifying any file; refuses non-zero if missing. |
| `instrukt workspace list [--status active\|archived\|all] [--tag <tag>] [--repo <repo>] [--global \| --project <slug>] [--json]` | Read-only listing over the single selected scope (defaulting to `active` status), headed by the live tag cloud with counts across that scope; supports filtering by status, tag, and repository reference. |
| `instrukt workspace rm <slug> [--global \| --project <slug>]` | Soft-removes the named workspace from the selected scope, hiding it from `list` and `show` while retaining its folder and files intact for a fixed seven-day recovery window (`general/principle/trust-and-guardrails`), and reports the recovery command and window; refuses non-zero if missing. Subsequent mutating workspace commands purge retained removals past the seven-day window; recovery after expiry is not promised. |
| `instrukt workspace restore <slug> [--global \| --project <slug>]` | Restores a retained soft-removed workspace to its original scope and slug within the seven-day recovery window; refuses non-zero if no retained removal matches or if a live workspace with `<slug>` already exists in that scope. |
<!-- change:restore-company-analysis -->
| Command | Contract |
| --- | --- |
| `instrukt workspace init <slug> [--title <title>] [--summary <summary>] [--tag <tag>...] [--repo <repo>...] [--global \| --project <slug>]` | Idempotent join-or-create: when absent, requires `--title` and `--summary` (refusing non-zero naming both if omitted), creates the workspace folder, writes `.meta.yaml` atomically, and creates starter `index.md` if absent; when already present, `--title` and `--summary` are optional and ignored, existing metadata and files are preserved unchanged, and its path, metadata, and file listing are printed. |
| `instrukt workspace update <slug> [--title <title>] [--summary <summary>] [--status active\|archived] [--tag <tag>...] [--untag <tag>...] [--repo <repo>...] [--unrepo <repo>...] [--global \| --project <slug>]` | Atomically updates `.meta.yaml`, increments `revisions`, and refreshes `updated_at` without touching prose files; refuses non-zero if the workspace does not exist or has invalid metadata. |
| `instrukt workspace show <slug> [--global \| --project <slug>]` | Read-only inspection printing `.meta.yaml` metadata, absolute folder path, directory file listing, and the source record with each extraction's status (unchanged, changed since extraction, removed, or unknown) without modifying any file; refuses non-zero if missing. |
| `instrukt workspace record <slug> (--note <path> \| --repo <repo> --revision <rev>) [--produced <id>...] [--global \| --project <slug>]` | Records one source-record entry and changes no prose: `--note` records an extraction from a note inside the workspace, whose content identity the command computes from the file itself; `--repo` with `--revision` records a read of that external repository at that full commit revision; `--produced` names the canonical snippet identities the entry produced, none when omitted. An entry whose identity and kind are already recorded adds only what it newly produced. Increments `revisions` and refreshes `updated_at`; refuses non-zero, changing nothing, if the workspace does not exist or has invalid metadata, the note is missing or outside the workspace, the revision is not a full commit revision, or the envelope would exceed its bound. |
| `instrukt workspace list [--status active\|archived\|all] [--tag <tag>] [--repo <repo>] [--global \| --project <slug>] [--json]` | Read-only listing over the single selected scope (defaulting to `active` status), headed by the live tag cloud with counts across that scope; supports filtering by status, tag, and repository reference; with `--json`, each workspace carries its source-record entries. |
| `instrukt workspace rm <slug> [--global \| --project <slug>]` | Soft-removes the named workspace from the selected scope, hiding it from `list` and `show` while retaining its folder and files intact for a fixed seven-day recovery window (`general/principle/trust-and-guardrails`), and reports the recovery command and window; refuses non-zero if missing. Subsequent mutating workspace commands purge retained removals past the seven-day window; recovery after expiry is not promised. |
| `instrukt workspace restore <slug> [--global \| --project <slug>]` | Restores a retained soft-removed workspace to its original scope and slug within the seven-day recovery window; refuses non-zero if no retained removal matches or if a live workspace with `<slug>` already exists in that scope. |
<!-- /planned-change:restore-company-analysis -->

Every subcommand validates `<slug>` and `<project-slug>` against path-safe
slug grammar and confines all filesystem reads and writes strictly inside the
home's workspace root (`sdlc/policy/security-awareness`).

## Use cases

### UC-WS1: An agent initializes or joins a living workspace without clobbering existing work

```gherkin
Given a developer's home has no workspace with a chosen slug in the selected scope
When an agent acting for the developer initializes that workspace with a title and summary
Then the workspace is created in that scope with its structured metadata and starter entry file
And its absolute path is reported
When another agent acting for the developer initializes the same workspace slug in that scope again without supplying a new title or summary
Then the existing metadata and authored files are preserved unchanged
And the existing workspace's path, metadata, and file listing are returned
But when an agent initializes a missing workspace without a title or summary
Then the command is refused and names the missing metadata fields
```

<!-- planned-change:restore-company-analysis -->
### UC-WS2: An agent updates workspace metadata, archives without moving paths, and records extracted breadcrumbs

```gherkin
Given an existing active workspace in a developer's home containing authored prose files
When an agent acting for the developer updates its summary, tags, repository references, and extracted documentation breadcrumbs
Then the metadata updates atomically with normalized deduplicated tags and an incremented revision count
And the workspace's prose files remain untouched
When the agent archives that workspace
Then its status becomes archived at the same folder path without moving files
And it is omitted from the default active listing while remaining inspectable by name and visible when listing archived workspaces
```
<!-- change:restore-company-analysis -->
### UC-WS2: An agent updates workspace metadata, archives without moving paths

```gherkin
Given an existing active workspace in a developer's home containing authored prose files
When an agent acting for the developer updates its summary, tags and repository references
Then the metadata updates atomically with normalized deduplicated tags and an incremented revision count
And the workspace's prose files remain untouched
When the agent archives that workspace
Then its status becomes archived at the same folder path without moving files
And it is omitted from the default active listing while remaining inspectable by name and visible when listing archived workspaces
```
<!-- /planned-change:restore-company-analysis -->

### UC-WS3: An agent lists and inspects workspaces strictly within one explicit scope

```gherkin
Given a developer's home holds global workspaces, workspaces for two distinct projects, and external repository clones in the clone cache
When an agent acting for the developer lists workspaces from inside one project without a scope flag
Then it receives only that project's active workspaces and the live tag cloud for that scope
And global workspaces, other projects' workspaces, and cached external repository clones are absent
When the agent lists workspaces with global scope or with another project's explicit scope
Then it receives only the workspaces belonging to that single selected scope
When the agent inspects a workspace by name
Then it receives the workspace's metadata, absolute path, and file listing without modifying the workspace
But when the agent combines global and project scope flags or invokes a workspace command outside any project without an explicit scope
Then the command is refused and names the explicit scope options
```

### UC-WS4: An agent soft-removes a workspace and restores it within the recovery window

```gherkin
Given a developer's home holds workspaces in global and project scopes
When an agent acting for the developer removes a named workspace in one scope
Then only that workspace is soft-removed and hidden from listings and inspection while sibling workspaces and workspaces in other scopes remain intact
And the command reports the recovery path and recovery window
When the agent restores that workspace within the recovery window
Then the workspace and its files return intact at its original scope and slug
But when a live workspace already occupies that slug in the selected scope or no matching retained removal exists
Then restoration is refused
And when the agent removes a workspace that does not exist in the selected scope
Then removal is refused
```

<!-- planned:restore-company-analysis -->
### UC-WS5: An agent continues a workspace from what was already extracted and read

```gherkin
Given a developer's workspace whose entry document an agent acting for the developer extracted a snippet from, recorded with that snippet
And research for it recorded against an external repository at the revision read
And since then the entry document was revised
When an agent acting for the developer asks the workspace for its record
Then the extraction is listed with its snippet and reported changed since extraction
And the repository read is listed with its revision
And neither the workspace's files nor its record change
When the agent records a new extraction from the revised entry document, with the snippet it produced
Then asking again lists both extractions and reports the new one unchanged
```
<!-- /planned:restore-company-analysis -->

## Known caveats

- Workspace files are non-authoritative: durable documentation, specs, and
  workflow artifacts never cite a workspace path as current contract truth.
- `instrukt workspace` manages neither git operations nor external clone
  checkouts under `~/.instrukt/cache/git/`; plain `git` commands govern clones
  directly (`general/procedure/git-repo-ingestion`).

## See Also

- [project/instrukt/spec/domain/context-map](../../domain/context-map.md)
- [project/instrukt/spec/feature/configuration/roles-and-capabilities](../configuration/roles-and-capabilities.md)
- [project/instrukt/spec/feature/runner/home-backup](../runner/home-backup.md)
- [general/principle/intelligence-boundaries](../../../../domain/general/principle/intelligence-boundaries.md)
- [general/spec/living-workspaces](../../../../domain/general/spec/living-workspaces.md)
