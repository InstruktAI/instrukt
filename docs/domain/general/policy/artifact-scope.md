---
description: 'Determine whether an artifact belongs in system, a domain (including general), or the project before creating it.'
visibility: 'public'
---

# Artifact Scope — Policy

## Rules

- Every authored doc snippet must have its scope determined before creation.

<!-- planned-change:system-bootstrap-and-on-demand-general -->
- A snippet belongs to exactly one of three positions:
  - **General** (`docs/general/`): every agent on every computer that adopts it needs it, in every project. Examples: collaboration principles, cross-project policies.
  - **Domain** (`docs/domain/<x>/`): it belongs to one body of knowledge a single publisher is the authority on, read on demand when a task enters that domain. Examples: software-development policies and procedures in `sdlc`.
  - **Project** (`docs/project/`): it belongs to this project; its committed main is published to `~/.instrukt/docs/project/<slug>/…` and served from there. Examples: project architecture, repo-specific workflows.

- The position decides where a snippet is served from and how its identity reads: a project snippet's identity begins with `project/<slug>/`, a general one's with `general/`, a domain one's with the domain name. A project snippet stays reachable from any location by that identity.
- The position never decides who may read a snippet, and neither does `visibility`: every reader reads every snippet.
- Scope must not be inferred or assumed. Apply these criteria:
  1. Does this snippet reference code, architecture, configuration, or knowledge specific to this project? → Project.
  2. Would every agent need it, in any project, with no changes? → General.
  3. Would it be useful in a different project with no changes, but only for work in one body of knowledge? → that knowledge's domain.
  4. If no criterion gives a clear answer, ask the requester before proceeding.
<!-- change:system-bootstrap-and-on-demand-general -->
- A snippet belongs to exactly one of three positions:
  - **System** (`docs/system/`): minimal always-on bootstrap policies that every agent session on every computer that adopts it must hold before loading any domain. Examples: context retrieval, message framing, per-runtime `agents` corrections.
  - **Domain** (`docs/domain/<x>/`): it belongs to one body of knowledge a single publisher is the authority on, read on demand when a task enters that domain. Examples: shared cross-project operating doctrine in `docs/domain/general/`, software-development policies and procedures in `docs/domain/sdlc/`.
  - **Project** (`docs/project/`): it belongs to this project; its committed main is published to `~/.instrukt/docs/project/<slug>/…` and served from there. Examples: project architecture, repo-specific workflows.

- The position decides where a snippet is served from and how its identity reads: a project snippet's identity begins with `project/<slug>/`, a system one's with `system/`, a domain one's with the domain name (such as `general/` or `sdlc/`). A project snippet stays reachable from any location by that identity.
- The position never decides who may read a snippet, and neither does `visibility`: every reader reads every snippet.
- Scope must not be inferred or assumed. Apply these criteria:
  1. Does this snippet reference code, architecture, configuration, or knowledge specific to this project? → Project (`docs/project/`).
  2. Must every agent session hold it before loading any domain (bootstrap retrieval, message framing, or per-runtime corrections)? → System (`docs/system/`).
  3. Is it shared cross-project operating doctrine needed when working with humans or entering another domain? → the `general` domain (`docs/domain/general/`).
  4. Would it be useful in a different project with no changes, for work in one specialized body of knowledge? → that knowledge's domain (`docs/domain/<x>/`).
  5. If no criterion gives a clear answer, ask the requester before proceeding.
<!-- /planned-change:system-bootstrap-and-on-demand-general -->

## Rationale

- Agents default to guessing scope when it is not explicit, leading to project-specific knowledge polluting the published namespace, global knowledge trapped in a single repo, or domain knowledge loaded by every agent when only work in that domain needs it.
- A single shared policy prevents each authoring procedure from duplicating scope logic.
- No reader is told apart from another, so the position answers only where a snippet is served from and how its identity reads.
- Two positions of one repository must never share an identity, or snippets at the same relative path could not coexist. The identity's first segment keeps them apart and lets any reader tell from the identity alone which published position owns a snippet.

## Scope

- Applies to all authoring procedures: doc-snippet-authoring and any future authoring flows.

## Enforcement

- Authoring procedures must include this policy as a Required read.
- An artifact created in the wrong scope is a defect — move it and update references.

## Exceptions

- None.
