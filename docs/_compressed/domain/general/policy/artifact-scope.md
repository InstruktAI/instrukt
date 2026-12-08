---
source_sha256: 955bfe4c3617ff8cfd0fe5b9442c42a59f8954ed88156a6f4ce36a050277e9b7
model: gpt-6.2-sol
---
- MUST determine scope before creating any doc snippet; exactly one position.
- General = `docs/general/`, every agent on every adopting computer in every project needs it.
- Domain = `docs/domain/<x>/`, one body of knowledge with one authoritative publisher, read on domain entry.
- Project = `docs/project/`, project-specific knowledge; committed main published to and served from `~/.instrukt/docs/project/<slug>/...`.
- position = serving location and identity prefix (`project/<slug>/` | `general/` | domain name); project identity reachable anywhere.
- NEVER let position or `visibility` decide readership; every reader reads every snippet.
- MUST determine scope in order, NEVER infer or assume:
1. Project-specific code/architecture/configuration/knowledge -> Project.
2. Every agent in any project needs unchanged -> General.
3. Useful unchanged elsewhere only in one body of knowledge -> its domain.
4. No clear answer -> ask requester before proceeding.
- NEVER share identity between positions in one repo -- same relative paths must coexist.
- scope = all authoring procedures incl. future flows; MUST include this policy in Required reads.
- wrong scope = defect; MUST move and update references; no exceptions.
