---
source_sha256: 6b061504d8c333c480c88a773ee53f8b09027bfb14bef025cab896bb59928154
model: gpt-6.3-astra
---
- goal = identify affected callers and use cases before changing existing code or concluding symbol/file has no dependents.
- trigger = before editing, refactoring or exploring existing code beyond a trivial one-line change, before concluding no dependents exist; excludes brand-new standalone file without callers; requires project `blueprint` module.
- MUST query graph through `instrukt blueprint` commands, never engine directly.
1. MUST when starting from use case run `instrukt specs trace` with spec and use-case ids for binding tests and code reached. Keep use-case ids only in specs and test bindings (`sdlc/spec/codebase-blueprint`).
2. MUST run `instrukt blueprint affected` for every touched file; use latest complete graph as given, never check freshness; answer names mapped remote main revision, excludes branch-only and uncommitted changes; use `instrukt blueprint status` if last generation outcome needed.
3. MUST use `instrukt blueprint path` beyond direct dependents; seed discovery via `instrukt blueprint query` | `instrukt blueprint explain` where offered.
4. MUST run `instrukt specs trace` with every touched file for affected use cases by spec folder; verify candidates against source and judge relevance -- tests also reach helpers.
5. MUST name and inspect applicable blind spots directly: dynamic dispatch, registry/string keys, configuration, reflection, cross-language calls. Thin/empty answers incl. TypeScript -> low confidence; investigate doubtful candidates -- missed caller costs more than extra read.
- MUST ground plan, edits or assessment in verified dependent set; state gaps and manual investigation.
- MUST inspect affected source and callers manually for unknown files, unsupported languages or unavailable graph; leave generation to automation -- empty result cannot establish safety (`sdlc/principle/design-fundamentals`).
