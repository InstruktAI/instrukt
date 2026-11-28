---
description: The workspace bounded context — durable, non-contract living workspaces under `~/.instrukt/workspaces/{global,project/<slug>}/<name>/` with CLI-owned `.meta.yaml`, strict non-mixing scope routing, leaf-inclusive symlink confinement, and reversible seven-day soft removal.
delivered_by: [project-third-party-and-global-research]
---

# Workspace — Spec

## What it is

The workspace bounded context owns durable, non-contract living workspaces
under the user's instrukt home (`~/.instrukt/workspaces/`), giving developers
and agents one consistent clerking surface (`instrukt workspace
init|update|show|list|rm|restore`) for evolving explorations, brainstorms,
research dossiers, designs, comparisons, and cross-session handoffs across
projects and worktrees.

The context owns only the predictable envelope — explicit non-mixing scope
routing, path-safe slug validation, leaf-inclusive symlink confinement, atomic
per-folder `.meta.yaml` persistence, starter `index.md` creation when absent,
write serialization, reversible seven-day soft removal, and expiry purging —
while agents read and edit prose files directly with native file tools
(`general/principle/intelligence-boundaries`). Selective extraction of durable
material into Git-tracked documentation stays intelligence-owned; there is no
promotion CLI, no central workspace index file, and no git-clone wrapper.

## Ubiquitous language

**Living workspace**
: A self-contained directory at `~/.instrukt/workspaces/global/<slug>/` or
  `~/.instrukt/workspaces/project/<project-slug>/<slug>/` holding evolving
  non-contract working material. Distinct from checkout-local
  `<project>/.instrukt/workspace/<slug>/` used by `work`'s task execution
  (`project/instrukt/spec/feature/work/todos`).

**Workspace scope**
: Either **global** (`global/`, cross-project work) or **project**
  (`project/<project-slug>/`, work bound to one project). Every command
  operates on exactly one explicit scope and never blends scopes.

**Workspace slug**
: A path-safe identifier naming a workspace within its scope, using lowercase
  ASCII letters, digits, `.`, `_`, and `-`, starting with a letter or digit
  (rejecting leading-dot names such as `.removed` and any path separator).

**Metadata envelope (`.meta.yaml`)**
: The hidden YAML file inside each workspace folder, owned and written whole
  and atomically exclusively by `instrukt workspace`, holding `schema_version:
  1`, `title`, `summary`, `status`, normalized `tags`, optional `repos`,
  `revisions`, optional `promoted`, `created_at`, and `updated_at`.

**Soft removal**
: Moving a live workspace folder atomically into a retained wrapper at
  `~/.instrukt/workspaces/.removed/global/<slug>/` or
  `~/.instrukt/workspaces/.removed/project/<project-slug>/<slug>/` containing
  CLI-owned `removal.yaml` (`removed_at` and a seven-day `expires_at`
  timestamp) beside `content/`, hiding the workspace from `list` and `show`
  while preserving its files intact for `instrukt workspace restore`
  (`general/principle/trust-and-guardrails`).

**Workspace lock**
: `~/.instrukt/state/workspace.lock`, the per-home exclusive advisory lock
  serializing mutating `workspace-write` commands with a bounded wait;
  read-only `show` and `list` never acquire it.

## Ownership boundary

- **Owns** — the `instrukt workspace` command surface (`init`, `update`,
  `show`, `list`, `rm`, `restore`); scope resolution and non-mixing validation;
  workspace slug, normalized tag, plain `<host>/<owner>/<repo>` reference, and
  syntactic promoted-ID validation; the `.meta.yaml` schema (`schema_version:
  1`, unknown fields rejected) and atomic whole-file replacement; starter
  `index.md` creation on `init` when absent; leaf-inclusive symlink confinement
  under the resolved home root (`workspaces/…`); reversible seven-day
  soft-removal storage under `~/.instrukt/workspaces/.removed/`, expiry
  purging, and corrupt-wrapper safety on mutating commands; serialization and
  bounded-wait contention refusal under `~/.instrukt/state/workspace.lock`.
- **Does not own** — capability admission (`workspace-read`, `workspace-write`)
  and company-assigned session refusal (configuration,
  `project/instrukt/spec/feature/configuration/roles-and-capabilities`);
  project slug configuration parsing (configuration,
  `project/instrukt/spec/domain/configuration`); offsite encrypted home backup
  and live-home restore locking (runner,
  `project/instrukt/spec/feature/runner/home-backup`); prose reading, writing,
  or selective extraction into canonical docs (agents using native file tools
  under general doctrine); external git repository clones under
  `~/.instrukt/cache/git/` (plain `git` under
  `general/procedure/git-repo-ingestion`); checkout-local task working
  directories `<project>/.instrukt/workspace/<slug>/` (work,
  `project/instrukt/spec/domain/work`).
- **Published contracts** — `instrukt workspace init|update|show|list|rm|restore`
  (`project/instrukt/spec/feature/workspace/living-workspaces`); the
  `~/.instrukt/workspaces/` directory tree (consumed by runner's home backup)
  and `~/.instrukt/state/workspace.lock` (acquired by live-home restore).
- **Allowed dependencies** — configuration (the invoking repository's declared
  project slug for implicit default project scope when invoked inside a
  repository, as customer); shared core home, identifier, git worktree-root,
  and filesystem confinement primitives. Depends on no optional module and no
  other domain context.
- **Implementation roots** — `crates/instrukt-core/src/workspace/` (domain
  model, confinement, storage, soft-removal, and expiry purge);
  `crates/instrukt-cli/src/commands/workspace.rs` (command surface).

## Canonical fields

### Aggregates

#### Living workspace (aggregate)

- **Root:** One workspace directory under `~/.instrukt/workspaces/global/<slug>/`
  or `~/.instrukt/workspaces/project/<project-slug>/<slug>/`.
- **Contains:** `.meta.yaml` (CLI-owned typed metadata envelope), starter
  `index.md` (created on `init` if absent), and unprescribed agent-authored
  supporting files and subfolders.
- **Invariants:**
  - Every workspace envelope path — `workspaces/`, scope roots, workspace
    directories, `.meta.yaml`, starter `index.md`, `.removed/`, scope removal
    directories, `<slug>` removal wrappers, `removal.yaml`, and `content/` —
    plus every entry traversed during `show` and `list`, is confined relative to
    the resolved home root with leaf-inclusive symlink refusal: any escaping
    path, non-normal component, or symlink (including a symlink at
    `~/.instrukt/workspaces` itself) is refused fail-closed.
  - `.meta.yaml` carries `schema_version: 1` with unknown fields rejected and
    atomic whole-file replacement on every write. Reads enforce the same field
    invariants as writes (positive integer `revisions`, normalized `tags`, plain
    `<host>/<owner>/<repo>` `repos`, canonical `promoted` IDs, RFC 3339
    timestamps). A directory in a scope that lacks `.meta.yaml` or holds an
    unreadable, invalid, or unsupported-schema `.meta.yaml` is reported
    explicitly as unregistered or invalid, never silently dropped or scraped
    from Markdown.
  - Tags normalize deterministically on write: trimmed, lowercased ASCII,
    whitespace/underscore/hyphen runs collapsed to single `-`, leading/trailing
    `-` stripped, non-empty ASCII lowercase kebab-case enforced, deduplicated,
    and sorted lexicographically.
  - `repos` entries validate as three path-safe `/`-separated segments
    `<host>/<owner>/<repo>` (no scheme, empty segment, `.`, `..`, whitespace,
    or control character), deduplicated and sorted on write.
  - `promoted` entries validate syntactically as canonical snippet IDs or
    canonical third-party doc IDs (`third-party/<party>/<rest>`), deduplicated
    and sorted on write, with no dependency on publication state.
  - Archiving sets `status: archived` in `.meta.yaml` without moving the folder
    so existing links and paths never break.
  - `show` and `list` run strictly read-only without acquiring any lock, writing
    any file, triggering configuration migration, or running expiry purge;
    concurrent atomic renames of `.meta.yaml` are observed whole and lock-free.
  - Mutating `workspace-write` commands (`init`, `update`, `rm`, `restore`)
    admit the caller read-only before creating any state, then acquire
    `~/.instrukt/state/workspace.lock` with a bounded wait. If the lock cannot
    be acquired within its wait, the command refuses naming
    `state/workspace.lock` and leaves all files untouched. Once the lock is
    held, the command runs expired-removal purge (`expires_at <= now` from the
    invocation clock) before executing its own mutation.
  - Soft removal (`rm`) stages a retained wrapper at
    `~/.instrukt/workspaces/.removed/global/<slug>/` (global scope) or
    `~/.instrukt/workspaces/.removed/project/<project-slug>/<slug>/` (project
    scope) containing atomic `removal.yaml` (`schema_version: 1`, unknown fields
    rejected, explicit `scope` and `slug` matching its directory location, RFC
    3339 `removed_at`, and `expires_at = removed_at + 7 days`) and moves the
    live workspace directory atomically via same-filesystem rename into
    `content/` (preventing filename collision with user files inside the
    workspace).
  - At most one retained removal stands per `(scope, slug)`. When `rm` removes a
    recreated workspace while a retained wrapper already exists for that
    `(scope, slug)`, `rm` first validates that existing wrapper's confinement
    and `removal.yaml`, refusing fail-closed — preserving both the live
    workspace and the existing wrapper intact on disk and naming the defect —
    whenever `removal.yaml` is missing, unreadable, malformed, carries an
    unsupported schema version, or mismatches `(scope, slug)`. When the existing
    wrapper is valid, `rm` stages the new wrapper in a sibling temporary
    directory under `.removed/`, moves the existing wrapper aside to a sibling
    rollback slot before renaming the new wrapper into place, and deletes the
    displaced wrapper (without following internal symlinks) only after the new
    wrapper commits (avoiding non-empty rename failure and rolling back intact
    on error), explicitly reporting the displacement to the caller alongside the
    new recovery path and window.
  - For `rm` and expiry purge, confinement validates the envelope path up
    through the workspace / `content/` directory itself so no symlink is
    traversed outside `~/.instrukt/workspaces/`, while expiry purge removes
    expired `content/` trees without following internal symlinks (unlinking
    symlink entries directly rather than descending through their targets),
    preventing unprescribed internal symlinks in an expired workspace from
    escaping confinement or wedging unrelated scopes.
  - During expiry purge, a retained wrapper whose `removal.yaml` is missing,
    unreadable, malformed, carries an unsupported schema version, or mismatches
    its path `(scope, slug)` is never silently deleted and never silently
    skipped: it is preserved intact on disk and reported via a warning so
    unrelated scopes remain unblocked; an I/O failure removing an expired
    wrapper is surfaced explicitly rather than swallowed.
  - `restore` refuses fail-closed when no unexpired retained removal matches,
    when a live workspace already occupies that `(scope, slug)`, or when the
    matching wrapper holds a missing, invalid, or unsupported-schema
    `removal.yaml` or lacks `content/` (preserving files intact on disk and
    naming the defect), and otherwise moves `content/` back to the live path
    atomically before removing the wrapper.
  - Retained soft-removed workspaces stay inside `~/.instrukt/workspaces/.removed/`
    for the seven-day window so home backup preserves them alongside live
    workspaces, while `.removed` starts with `.` (outside valid workspace slug
    grammar) so `list` and `show` never expose them.
- **Identifier:** `(scope, slug)`.
- **Lifecycle:** Created idempotently by `instrukt workspace init`, updated in
  place by `update` (incrementing `revisions` and refreshing `updated_at`),
  optionally archived in place (`status: archived`), soft-removed by `rm` into
  `.removed/` for seven days, recoverable by `restore`, and purged after expiry
  by subsequent `workspace-write` commands.

### Durable state (`sdlc/policy/state-storage`)

| Aspect | Declaration |
| --- | --- |
| Nature | Authoritative for living non-contract working material and workspace metadata envelopes (not rebuilt from git; non-authoritative as product contract truth). |
| Owner | The `workspace` context owns `~/.instrukt/workspaces/` structure, `.meta.yaml`, starter `index.md` creation, `.removed/` retention, and expiry purge; agents and developers own prose files inside each workspace folder. |
| Loss cost | Lost working explorations, brainstorms, and cross-session handoffs not yet extracted into git-tracked documentation; therefore included in offsite `home-backup`. |
| Medium | Per-workspace directories holding a bounded atomic `.meta.yaml` state file (`schema_version: 1`, `< 16 KiB`) plus unprescribed agent-authored files, and `.removed/global/<slug>/{removal.yaml, content/}` or `.removed/project/<project-slug>/<slug>/{removal.yaml, content/}` for retained removals; no central index file and no SQLite database. |
| Write isolation | `~/.instrukt/state/workspace.lock` (exclusive advisory lock held with bounded wait only by `init`, `update`, `rm`, `restore`); `show` and `list` are lock-free read-only operations. Never shared with `state/writer.lock`, `locks/docs.lock`, `state/runner.lock`, or `state/backup.lock`. |
| Scope | Per-home (`INSTRUKT_HOME`), surviving checkout/worktree deletion and readable across projects and worktrees. |
| Bound and retirement | Bounded by active and archived workspaces; archived workspaces stay at stable paths; soft-removed workspaces expire after seven days and are purged on subsequent `workspace-write` commands. |

### Domain events emitted

None. Workspace operations are synchronous local CLI commands.

### Domain events consumed

None.

## Event subjects and origins

This context emits no events.

## Use cases

- **living-workspaces** — `project/instrukt/spec/feature/workspace/living-workspaces` — agents and developers initialize, inspect, list, update, archive, soft-remove, and restore durable non-contract workspaces across explicit global and project scopes without conflating resources or polluting repositories.

## Governing designs and decisions

- `project/instrukt/design/architecture/overview` — home layout, two-heuristic locality rule, state-storage inventory, and module placement in `core`.
- `general/principle/intelligence-boundaries` — CLI owns only the predictable envelope; agents own prose and selective extraction.
- `general/principle/trust-and-guardrails` — reversible seven-day soft removal in the state layer without permission gates.
- `sdlc/policy/state-storage` — storage classification, write isolation, and lifecycle bounds.

## Context map position

- **configuration → workspace** — Customer / Supplier. Configuration supplies
  the invoking repository's declared project slug for default project scope
  resolution, and owns `workspace-read`/`workspace-write` capability admission
  and company-assigned session refusal.
- **workspace → runner** — Customer / Supplier. Runner's encrypted home backup
  snapshots `~/.instrukt/workspaces/`, and live-home `instrukt backup restore`
  acquires `state/workspace.lock` among its fixed home locks before swapping
  workspace files.

## Known caveats

- Living workspaces under `~/.instrukt/workspaces/` are completely separate
  from checkout-local `<project>/.instrukt/workspace/<slug>/` directories used
  by `work`'s `kind: task` execution.
- `instrukt workspace` neither wraps `git` nor inspects or mutates external
  repository clones under `~/.instrukt/cache/git/`; plain `git` commands govern
  clones directly (`general/procedure/git-repo-ingestion`).
- Workspace content is non-authoritative: durable documentation, specs, and
  workflow artifacts never cite a workspace path as current contract truth.

## See Also

- [project/instrukt/spec/domain/context-map](context-map.md)
- [project/instrukt/design/architecture/overview](../../design/architecture/overview.md)
- [project/instrukt/spec/feature/workspace/living-workspaces](../feature/workspace/living-workspaces.md)
- [project/instrukt/spec/feature/configuration/roles-and-capabilities](../feature/configuration/roles-and-capabilities.md)
- [project/instrukt/spec/feature/runner/home-backup](../feature/runner/home-backup.md)
