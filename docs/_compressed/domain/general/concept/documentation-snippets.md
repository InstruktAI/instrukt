---
source_sha256: a041c7279afdb87671ce68d4fe85534dd83dee1d8f486fc7371de02cd33f037b
model: gpt-6.3-astra
---
- snippet = atomic markdown file, one principle | concept | policy | procedure | design | spec | ADR; type/scope from path, section shape from folder schema, MAY declare hard snippet dependencies.
- System = `docs/system/`, minimal bootstrap principles, policies and per-runtime `agents` entries published from committed main, rendered into every agent CLI user-scope instruction file, always on.
- Domain = `docs/domain/<x>/`, published from committed main (incl. shared operating doctrine in `docs/domain/general/`), one line in every global agent file; complete rendering on demand via `instrukt docs get --domain <x>`.
- Project = `docs/project/`, beside what it describes, committed main published to `~/.instrukt/docs/project/<slug>/...`, rendered into root `AGENTS.md`; retrieval reads published copy.
- position's `index.yaml` = rendering selection.
- identity = one qualified identity per snippet, same everywhere; reachable from anywhere by project or identity.
- MUST retrieve on demand via `instrukt docs index` + `instrukt docs get` rather than load everything -- context and signal.
- MUST keep all types except `adr` present-tense living contracts, rewrite as reality changes; `adr` = frozen dated append-only decision record of why a contestable choice was made.
- design = shape (what), ADR = reasoning behind decision (why); NEVER use design as record or ADR as design.
