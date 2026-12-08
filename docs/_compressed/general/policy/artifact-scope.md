---
source_sha256: d2dff7fe5e7e23964edb198bf3a98b44ac80773f5144f50fc82ad32b6dfd6045
model: gemini-4-neon
---
- MUST determine scope before creating any doc snippet; exactly one position.
- General = `docs/general/`, every agent on every adopting computer in every project needs it.
- Domain = `docs/domain/<x>/`, one body of knowledge with one authoritative publisher, read on domain entry.
- Project = `docs/project/`, project-specific knowledge; committed main published to and served from `~/.instrukt/docs/project/<slug>/...`.
- position = serving location and identity prefix (`project/<slug>/` | `general/` | domain name); project identity reachable anywhere; position never decides readership.
- `visibility` = audience gate (`general/spec/snippet-authoring-schema`), ordered `local` < `internal` (default) < `public`, enforced by construction across publication targets and retrieval, NEVER by asking an agent to hide text -- keeps identity stable while preventing leaks:
  - `local` = computer agents only: readable by every agent running on the computer (company-bound sessions included, global/domain/own project or company-home alike, no per-session exceptions), never published in standalone skills; where a snippet should not reach some agents, change where it is filed, not the gate.
  - `internal` (default) = company members & admins, both on computer and in published standalone skills.
  - `public` = outsiders too (e.g. help desk visitors); only level an outsider-facing session reads.
- MUST classify `visibility` by semantic judgment (author + reviewer, NEVER a type validator, `general/principle/intelligence-boundaries`):
  1. voice decides `public` (written to be read by an outsider, not taxonomy type).
  2. source test: already externally published (e.g. public website) -> `public` once rewritten as clean reference prose for outsiders; privately/internally arrived -> `internal` | `local`.
  3. NEVER `public`: people directories/private contacts, internal pricing/margins, customer data, internal tooling/host operations, escalation paths, governance rules, draft/unannounced plans, secrets.
  4. mixed snippets -> split; until split, stricter level governs whole snippet.
  5. `local` vs `internal`: `local` when dependent on host/company computer resources (host virtualization, local paths, operator-only runbooks) or not meant for members' own AI clients; `internal` default for members and published skills.
  6. ambiguous -> choose more private level.
  7. visibility closure (mechanical): `public` requires only `public`; `internal` never requires `local`.
  8. no staleness rule: visibility governs audience, never freshness.
- classification authority = authors set `visibility` directly, independent review confirms (`general/policy/commits`); raising to `public` needs no separate human approval once company's public line is established; human involved only to establish company's public line once and for first outward commitment to a channel.
- MUST determine scope in order, NEVER infer or assume:
1. Project-specific code/architecture/configuration/knowledge -> Project.
2. Every agent in any project needs unchanged -> General.
3. Useful unchanged elsewhere only in one body of knowledge -> its domain.
4. No clear answer -> ask requester before proceeding.
- NEVER share identity between positions in one repo -- same relative paths must coexist.
- scope = all authoring procedures incl. future flows; MUST include this policy in Required reads.
- wrong scope = defect; MUST move and update references; no exceptions.
