---
description: The workspace bounded context — scoped living-workspace envelopes, typed atomic metadata, confined storage and recoverable removal.
---

# Workspace — Spec

## What it is

Workspace owns the envelope around durable evolving work. Its behavioral
surface and metadata fields are defined by
`project/instrukt/spec/feature/workspace/living-workspaces`. People and agents
edit enclosed documents with native tools; workspace interprets no prose and
decides nothing about selective extraction
(`general/principle/intelligence-boundaries`).

## Ubiquitous language

**Living workspace**
: One directory of evolving material and its CLI-owned metadata, identified
  by a workspace scope and slug.

**Workspace scope**
: A typed choice between global work and work belonging to one project.
  A resolved scope carries a complete storage address, never a union.

**Metadata envelope**
: The authoritative structured record accompanying a workspace. Declarative
  fields describe the work; revisions and timestamps record envelope changes,
  not native document edits.

**Retained removal**
: A wrapper holding the removed workspace as opaque content beside the record
  identifying its original address and expiry.

## Ownership boundary

- **Owns** — scope resolution, envelope types and persistence, registration,
  scoped discovery, archive transitions, removal, restoration, expiry and
  serialization of its mutations.
- **Does not own** — admission (configuration,
  `project/instrukt/spec/feature/configuration/roles-and-capabilities`),
  document editing/extraction (general doctrine), home backup (runner,
  `project/instrukt/spec/feature/runner/home-backup`), evaluation reports or
  task-execution directories (work, `project/instrukt/spec/domain/work`),
  or clones (plain git under `general/procedure/git-repo-ingestion`).
- **Published contracts** — its CLI and typed core operations; its storage-root
  and mutation-lock locations for runner's backup and live-home restore.
- **Allowed dependencies** — configuration's project identity and admitted
  caller/scope facts; shared core home, identifiers, filesystem and git-root
  primitives. No optional module supplies workspace domain behavior.
- **Implementation roots** — `crates/instrukt-core/src/workspace/` owns core
  decisions and storage; `crates/instrukt-cli/src/commands/workspace.rs`
  translates arguments and renders outcomes. Capability policy remains in
  configuration's existing catalog/admission seam.

## Canonical fields

### Living workspace aggregate

The root is the workspace envelope at one `(scope, slug)` address. It contains
typed metadata and opaque authored files. All CLI transitions go through the
root; registration, update, stable-address archive, retained removal and
restoration follow the behavioral contract. Scope and slug remain stable
through every transition. Expiry retires retained removals, never live roots.

### Typed envelope

Core uses a closed status type, validated workspace slug, normalized tag and
repository-reference types, positive revision counter and parsed timestamps.
Breadcrumbs use the shared canonical snippet-identity type, checked
syntactically without publication lookup. Construction and deserialization
enforce the same invariants; raw persistence structs do not become trusted
aggregates merely by deriving deserialization
(`sdlc/policy/security-awareness`, `sdlc/policy/code-quality-practices`).

The behavioral field contract is
`project/instrukt/spec/feature/workspace/living-workspaces`. The YAML envelope
is versioned and bounded. Unsupported versions, unknown fields, invalid values
and revision overflow refuse without rewriting it. Writes normalize and
deduplicate sets deterministically; reads validate canonical stored values
without repairing them. Removal records have an explicitly tagged scope,
validated slug and parsed timestamps; their address matches the wrapper and
their expiry matches workspace's retention rule.

Tag normalization trims, lowercases ASCII, collapses whitespace/underscore/hyphen
runs to a hyphen, strips edge hyphens, validates nonempty lowercase ASCII
kebab-case, then sorts and deduplicates. Repository references are validated
path-safe host/owner/repository triples without schemes, empty/dot segments,
whitespace or controls; writes sort and deduplicate them. The shared identifier
grammar supplies slug and breadcrumb validation, not a second local parser.

### Persistence and confinement

Home owns storage and lock path declarations. One atomic metadata document
belongs to each workspace address; there is no central index, projection or
database. Effects use the shared filesystem owner: confined paths,
same-directory atomic file replacement, same-filesystem rename and advisory
locking (`sdlc/policy/state-storage`).

Envelope paths are confined relative to the resolved home root, including the
workspace root itself, scope roots, aggregate, metadata, starter entry,
retention wrapper, removal record and retained-content root. Existing
symlinks below that root are refused, leaf included. The independently
resolved state root confines the mutation-lock path. Discovery inspects
descendants without following links; unsafe entries receive explicit
diagnostics and are never traversed (`sdlc/policy/security-awareness`).

Starter creation uses no-clobber persistence. Joining validates the existing
envelope and returns it without rewriting metadata, creating a missing entry
or altering supporting files. An unregistered directory is diagnosed rather
than silently adopted or overwritten. Updates replace only metadata; archive
is an envelope transition at the same address.

### Mutation and recovery boundary

An admitted mutation takes the per-home workspace lock with a bounded wait,
re-reads its aggregate under that hold, and performs expiry maintenance only
in the admitted scope before its requested mutation. Lock contention changes no
workspace data; opening the advisory lock may create its lock file. Reads take
no lock and do no maintenance.
They observe whole metadata versions; a concurrently moved directory is
reported unavailable rather than repaired through a writing path
(`sdlc/policy/code-quality-practices`).

A retained wrapper holds the removal record beside opaque content, outside
the live namespace. The layout is
`workspaces/.removed/global/<slug>/{removal.yaml,content/}` or
`workspaces/.removed/project/<project>/<slug>/{removal.yaml,content/}`.
Retention follows the recovery window in
`project/instrukt/spec/feature/workspace/living-workspaces`.

Removal prepares its record in a hidden sibling staging slot before moving
the live directory into its content slot. Publishing the wrapper is a rename.
An existing retained wrapper is validated, including its content root, before
displacement. An invalid, unreadable, missing-record, unsupported or
address-mismatched wrapper refuses removal and preserves both copies. A valid
displaced wrapper waits in a hidden sibling rollback slot until the replacement
commits; displacement and the replacement's recovery information reach the caller.

Before commit, an ordinary I/O failure reverses completed renames. A rollback
failure preserves every remaining content/rollback slot and reports locations
and the failed step. Staging containing authored content is never owned by an
automatically deleting temporary-directory guard. After commit, cleanup failure
reports the committed outcome and preserved slot explicitly. Interrupted hidden
slots are preserved with recovery diagnostics, never guessed into live or expired
state (`general/principle/trust-and-guardrails`).

Restore validates the retained wrapper and metadata, checks the live address
is vacant, and renames content to that address before removing the empty wrapper.
A collision, expired/missing removal or invalid wrapper preserves authored
content. Cleanup failure after the content rename reports committed restoration
and names the remaining wrapper.

Expiry considers recognized retained wrappers only in the selected scope,
using the invocation clock. Invalid wrappers and unrecognized slots are
preserved with diagnostics. For valid expired removals, workspace confines the
content root, removes its tree without following internal symlinks, and removes
the record last. Deletion errors name the path and preserve remaining state;
they never cause traversal into another scope. Metadata corruption never
licenses deletion (`general/principle/trust-and-guardrails`).

Outcomes distinguish the requested transition's commit from maintenance and
cleanup failures. Each failure reaches the caller with its path and preserved
state; a failed cleanup never hides a completed transition or silently becomes
success (`sdlc/principle/design-fundamentals`).

### State classification

| State | Nature, owner and loss cost | Medium, isolation, scope and lifecycle |
| --- | --- | --- |
| Envelope | Authoritative workspace-owned declarative metadata and lifecycle facts; loss loses recorded intent and breadcrumbs | One bounded atomic state file per workspace address; command writers take turns under the workspace lock; per-home with separate project/global addresses; archived state remains current |
| Authored contents | Authoritative working material owned by its authors; loss loses work not reconstructible from git | Ordinary files under the envelope; native editing, no CLI prose transaction; retained with the aggregate until explicit removal and expiry; home backup supplies recovery |
| Retained removals and interrupted slots | Authoritative recovery state owned by workspace; loss can lose removed work | Confined sibling directories and bounded atomic removal records under the workspace lock; mutation-only retirement; invalid/interrupted state is preserved |
| Mutation lock | Transient workspace coordination; an unheld file carries no intent | Per-home advisory file, also acquired for live-home restore exclusion; independent of database/publication/runner/backup write-isolation units; the OS releases a dead process's hold |

Enumeration and tag counts are transient computations rebuilt from the selected
scope. Native edits neither acquire the CLI lock nor change metadata revisions.
Current workspaces have no age-based retirement; their size is operator-managed.
Retention prunes removed history, never current work. State survives installs
and checkout removal; recovery uses home backup/restore without fleet replication
(`sdlc/policy/state-storage`).

## Event subjects and origins

Workspace emits and consumes no events. Local operations return an outcome or
refusal in the invoking call; no daemon, scheduler or outbox owns work.

## Use cases

- `project/instrukt/spec/feature/workspace/living-workspaces` owns workspace
  behavior and scenario identities.

## Governing designs and decisions

- `project/instrukt/design/architecture/overview` owns module placement,
  locality and composition across contexts.
- `sdlc/policy/domain-ownership` keeps envelope decisions in this context.
- `sdlc/policy/state-storage` governs authoritative state and isolation.
- `general/principle/intelligence-boundaries` leaves meaning with people and agents.

## Context map position

Configuration supplies project identity and admitted caller/scope facts.
Runner consumes the storage-root and mutation-lock contracts for backup and
live-home restore. Workspace defines neither archive nor restore policy.

<!-- planned:domain-event-ledger-and-behavioral-evals -->
Work is a customer of workspace's typed listing: its `workspaces` lens reads
each living workspace's recorded extractions and storage location through the
published `list` and `show` operations, never `.meta.yaml`
(`project/instrukt/spec/feature/work/eval-query`). Workspace publishes those
facts read-only and decides nothing about what the lens reports.
<!-- /planned:domain-event-ledger-and-behavioral-evals -->

## Known caveats

The lock serializes CLI envelope changes, not native edits. Renames supply
per-step atomic visibility, not a crash-atomic transaction over directory
choreography. Interrupted content remains recoverable in preserved staging
or rollback locations; workspace never purges unrecognized slots automatically.

Living workspaces differ from work's task-execution directories. They are
non-contract material; canonical documentation owns product truth. The clone
cache has no workspace registry or lifecycle.

## See Also

- [project/instrukt/spec/domain/context-map](context-map.md)
- [project/instrukt/design/architecture/overview](../../design/architecture/overview.md)
- [project/instrukt/spec/feature/workspace/living-workspaces](../feature/workspace/living-workspaces.md)
- [project/instrukt/spec/feature/configuration/roles-and-capabilities](../feature/configuration/roles-and-capabilities.md)
- [project/instrukt/spec/feature/runner/home-backup](../feature/runner/home-backup.md)
