---
source_sha256: 06fd0cc807e0b42b6fea6c5e818eb7bf53b3101e074faf1420fc410b378cb305
model: gpt-6.2-sol
---
- goal = derive dependents before editing existing code or concluding symbol/file has none; Blueprint and revision contract in `sdlc/spec/codebase-blueprint`.
- trigger = about to edit/refactor/explore existing code beyond trivial one-line change, before edit or conclusion of no dependents; preconditions = existing code (not brand-new standalone file without callers), project `blueprint` module on.
## Steps
1.
- MUST run `instrukt blueprint affected <changed-files>` for every touched file; resolves file nodes, names revision.
2.
- MUST use answer as given from latest graph; never check freshness; no graph -> state gap, manually explore affected files.
3.
- MUST treat dependents as candidates not oracle, verify each against source and decide relevance; bias over-inclusion -- missed dependent surprises build; extra candidate discarded read.
4.
- MUST check applicable Blind spots: dynamic dispatch, registry/string-keyed wiring, config-driven behavior, cross-language boundaries, reflection; name categories and read those areas directly; thin/empty TypeScript result = low confidence, not proof of no dependents.
5.
- MUST use `instrukt blueprint path <A> <B>` for reachability beyond direct dependents; seed discovery via `instrukt blueprint query "<terms>"` | `instrukt blueprint explain "<symbol>"` where adapter offers them.
- MUST run `instrukt specs trace <spec_id> <UC-id>` when starting from use case for binding tests and code reached; to see at-stake use cases run `instrukt specs trace --file <a> [--file <b> ...]` with every touched file; groups by spec folder; links evidence, not proof each reached symbol implements behavior.
6.
- MUST ground change surface/plan/codebase understanding in verified candidate set from steps 3-4.
- output = verified dependent set | explicit gap when unavailable/unsupported for area, grounding change surface.
- MUST if CLI reports unavailable, never regenerate; explicitly state gap and manual `grep`/exploration fallback, never silently proceed as if no dependents.
- MUST run before concluding file unreferenced/safe to change; empty Blind-spot result not evidence of safety -- unseen caller can break unless manually explored.
