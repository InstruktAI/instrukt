---
description: 'Determine whether an artifact belongs in system, a domain (including general), or the project before creating it.'
visibility: internal
---

# Artifact Scope — Policy

## Rules

- Every authored doc snippet must have its scope determined before creation.

- A snippet belongs to exactly one of three positions:
  - **System** (`docs/system/`): minimal always-on bootstrap policies that every agent session on every computer that adopts it must hold before loading any domain. Examples: context retrieval, message framing, per-runtime `agents` corrections.
  - **Domain** (`docs/domain/<x>/`): it belongs to one body of knowledge a single publisher is the authority on, read on demand when a task enters that domain. Examples: shared cross-project operating doctrine in `docs/domain/general/`, software-development policies and procedures in `docs/domain/sdlc/`.
  - **Project** (`docs/project/`): it belongs to this project; its committed main is published to `~/.instrukt/docs/project/<slug>/…` and served from there. Examples: project architecture, repo-specific workflows.

- The position decides where a snippet is served from and how its identity reads: a project snippet's identity begins with `project/<slug>/`, a system one's with `system/`, a domain one's with the domain name (such as `general/` or `sdlc/`). A project snippet stays reachable from any location by that identity.
<!-- planned-change:restore-snippet-visibility-gating -->
- The position never decides who may read a snippet, and neither does `visibility`: every reader reads every snippet.
<!-- change:restore-snippet-visibility-gating -->
- The position never decides who may read a snippet; `visibility` does (`general/spec/snippet-authoring-schema`). Every snippet carries an audience level ordered `local` < `internal` (default) < `public`, enforced by construction across publication targets and retrieval rather than by asking an agent to hide text:
  - **`local`**: computer agents only — readable by every agent running on the computer (company-bound sessions included, across system, domain, and own project/company-home snippets with no per-session exceptions), never published into standalone skills. Where a snippet should not reach some agents on the computer, change where it is filed rather than adding exceptions to the visibility gate.
  - **`internal`** (default): company members and administrators, both on the computer and in published standalone skills.
  - **`public`**: outsiders too (such as help desk visitors); the only level an outsider-facing session reads.
- Classify `visibility` by these heuristics (semantic author and reviewer judgment — never a type validator, `general/principle/intelligence-boundaries`):
  1. **Voice decides `public`.** A snippet is `public` when it is written to be read by an outsider, not because of its taxonomy type.
  2. **Source test.** What is already published externally (such as on a public website) is `public` once rewritten as clean reference prose for outsiders; what arrived privately or internally stays `internal` or `local`.
  3. **Never `public`.** People directories and private contacts, internal pricing or margins, customer data, internal tooling and host operations, escalation paths, governance rules, draft or unannounced plans, and secrets are never `public`.
  4. **Split mixed snippets.** When a snippet mixes public and internal material, split it into separate snippets; until split, the stricter visibility level governs the whole snippet.
  5. **`local` vs `internal`.** Use `local` when the snippet depends on things only the host or company computer has (host virtualization, local paths, operator-only runbooks) or is not meant for members' own AI clients; use `internal` (default) for everything members and published skills should read.
  6. **Default more private when unsure.** When classification is ambiguous, pick the more private level.
  7. **Visibility closure.** A `public` snippet requires only `public` snippets; an `internal` snippet never requires a `local` snippet (enforced mechanically by validation).
  8. **No staleness rule.** Visibility governs audience, never freshness.
- **Classification authority:** Authors set `visibility` directly and independent review confirms it (`general/policy/commits`). Raising a snippet to `public` requires no separate human approval once a company's public line is established; human involvement is reserved for establishing a company's public line once and for the first outward commitment to a channel.
<!-- /planned-change:restore-snippet-visibility-gating -->
- Scope must not be inferred or assumed. Apply these criteria:
  1. Does this snippet reference code, architecture, configuration, or knowledge specific to this project? → Project (`docs/project/`).
  2. Must every agent session hold it before loading any domain (bootstrap retrieval, message framing, or per-runtime corrections)? → System (`docs/system/`).
  3. Is it shared cross-project operating doctrine needed when working with humans or entering another domain? → the `general` domain (`docs/domain/general/`).
  4. Would it be useful in a different project with no changes, for work in one specialized body of knowledge? → that knowledge's domain (`docs/domain/<x>/`).
  5. If no criterion gives a clear answer, ask the requester before proceeding.

## Rationale

- Agents default to guessing scope when it is not explicit, leading to project-specific knowledge polluting the published namespace, global knowledge trapped in a single repo, or domain knowledge loaded by every agent when only work in that domain needs it.
- A single shared policy prevents each authoring procedure from duplicating scope logic.
<!-- planned-change:restore-snippet-visibility-gating -->
- No reader is told apart from another, so the position answers only where a snippet is served from and how its identity reads.
<!-- change:restore-snippet-visibility-gating -->
- Separating position (where a snippet is authored and addressed) from `visibility` (which audience may receive it) keeps identity stable while letting publication targets and retrieval gate audiences mechanically by construction — preventing private, internal, or host-only material from leaking into published skills or outsider-facing sessions.
<!-- /planned-change:restore-snippet-visibility-gating -->
- Two positions of one repository must never share an identity, or snippets at the same relative path could not coexist. The identity's first segment keeps them apart and lets any reader tell from the identity alone which published position owns a snippet.

## Scope

- Applies to all authoring procedures: doc-snippet-authoring and any future authoring flows.

## Enforcement

- Authoring procedures must include this policy as a Required read.
- An artifact created in the wrong scope is a defect — move it and update references.

## Exceptions

- None.
