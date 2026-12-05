---
source_sha256: a91b78fa9916688ed0eeb1d5f710e16a47f70ac8e57c6d201e28ee347f36f919
model: gpt-6.2-sol
---
- snippet = atomic markdown file, one principle | concept | policy | procedure | design | spec | ADR; type/scope from path, section shape from folder schema, MAY declare hard snippet dependencies.
- General = `docs/general/`, published from committed main, rendered into every agent CLI user-scope instruction file, always on.
- Domain = `docs/domain/<x>/`, published from committed main, one line in every global agent file; complete rendering on demand via `instrukt docs get --domain <x>`.
- Project = `docs/project/`, beside what it describes, committed main published to `~/.instrukt/docs/project/<slug>/...`, rendered into root `AGENTS.md`; retrieval reads published copy.
- position's `index.yaml` = rendering selection.
- identity = one qualified identity per snippet, same everywhere; reachable from anywhere by project or identity.
- MUST retrieve on demand via `instrukt docs index` + `instrukt docs get` rather than load everything -- context and signal.
- MUST keep all types except `adr` present-tense living contracts, rewrite as reality changes; `adr` = frozen dated append-only decision record of why a contestable choice was made.
- design = shape (what), ADR = reasoning behind decision (why); NEVER use design as record or ADR as design.
