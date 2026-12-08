---
source_sha256: 85c66b8b223d2b764d59f2bc0bade09e73441ded35a6e21769748cb8ee45c0b0
model: gpt-6.2-sol
---
- MUST determine scope before creating any doc snippet; exactly one position.
- System = `docs/system/`, minimal always-on bootstrap policies every agent session on every adopting computer must hold before loading any domain (context retrieval, message framing, per-runtime `agents` corrections).
- Domain = `docs/domain/<x>/`, one body of knowledge with one authoritative publisher, read on domain entry (incl. shared operating doctrine in `docs/domain/general/` and `docs/domain/sdlc/`).
- Project = `docs/project/`, project-specific knowledge; committed main published to and served from `~/.instrukt/docs/project/<slug>/...`.
- position = serving location and identity prefix (`project/<slug>/` | `system/` | domain name such as `general/` or `sdlc/`); project identity reachable anywhere.
- NEVER let position or `visibility` decide readership; every reader reads every snippet.
- MUST determine scope in order, NEVER infer or assume:
1. Project-specific code/architecture/configuration/knowledge -> Project (`docs/project/`).
2. Every agent session must hold before loading any domain (bootstrap retrieval, message framing, per-runtime corrections) -> System (`docs/system/`).
3. Shared cross-project operating doctrine needed when working with humans or entering another domain -> `general` domain (`docs/domain/general/`).
4. Useful unchanged elsewhere only in one specialized body of knowledge -> its domain (`docs/domain/<x>/`).
5. No clear answer -> ask requester before proceeding.
- NEVER share identity between positions in one repo -- same relative paths must coexist.
- scope = all authoring procedures incl. future flows; MUST include this policy in Required reads.
- wrong scope = defect; MUST move and update references; no exceptions.
