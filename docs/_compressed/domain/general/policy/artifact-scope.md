---
source_sha256: 520729f463ec2386089e32fb787703714f5e3d375f7e6e1f1c73ddb223d3397f
model: claude-opus-5-5
---
- MUST determine scope before creating any doc snippet; exactly one position.
- System = `docs/system/`, minimal always-on bootstrap principles and policies every agent session on every adopting computer must hold before loading any domain (context retrieval, message framing, per-runtime `agents` corrections).
- Domain = `docs/domain/<x>/`, one body of knowledge with one authoritative publisher, read on domain entry (e.g. shared operating doctrine in `docs/domain/general/`).
- Project = `docs/project/`, project-specific knowledge; committed main published to and served from `~/.instrukt/docs/project/<slug>/...`.
- position = serving location and identity prefix (`project/<slug>/` | `system/` | domain name such as `general/`); project identity reachable anywhere.
- NEVER let position decide readership; `visibility` decides audience (`local` < `internal` (default) < `public`, cross-position reading, and mechanical visibility closure defined in `general/spec/snippet-authoring-schema`, enforced by construction across publication targets and retrieval rather than asking an agent to hide text -- keeps identity stable while preventing leakage); to keep a snippet from some agents on the computer, change where it is filed.
- MUST classify `visibility` semantically (author/reviewer judgment, NEVER type validator, `general/principle/intelligence-boundaries`):
  1. Voice decides `public` (written for an outsider, not taxonomy type).
  2. Source test (already externally published -> `public` once rewritten as clean reference prose for outsiders; private/internal origin -> `internal` or `local`).
  3. NEVER `public`: people directories/private contacts, internal pricing/margins, customer data, internal tooling/host ops, escalation paths, governance rules, draft/unannounced plans, secrets.
  4. Split mixed snippets; stricter visibility level governs whole snippet until split.
  5. `local` vs `internal`: `local` when depending on host/company-computer-only things (host virtualization, local paths, operator-only runbooks) or not meant for members' own AI clients; `internal` (default) for everything members and published skills should read.
  6. Ambiguous -> default more private.
  7. Check required-read closure against `general/spec/snippet-authoring-schema` for `## Required reads`.
  8. No staleness rule (governs audience, never freshness).
- classification authority = authors set `visibility` directly and independent review confirms (`general/policy/commits`); raising to `public` needs no separate human approval once company's public line is established; human reserved for establishing public line once and first outward commitment to a channel.
- MUST determine scope in order, NEVER infer or assume:
1. Project-specific code/architecture/configuration/knowledge -> Project (`docs/project/`).
2. Every agent session must hold before loading any domain (for instance retrieval, authority and audience, or per-runtime corrections) -> System (`docs/system/`).
3. Shared cross-project operating doctrine needed when working with humans or entering another domain -> `general` domain (`docs/domain/general/`).
4. Useful unchanged elsewhere only in one specialized body of knowledge -> its domain (`docs/domain/<x>/`).
5. No clear answer -> ask requester before proceeding.
- NEVER share identity between positions in one repo -- same relative paths must coexist.
- scope = all authoring procedures incl. future flows; MUST include this policy in Required reads.
- wrong scope = defect; MUST move and update references; no exceptions.
