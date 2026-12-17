---
source_sha256: d8034071ca1f8db283289e4f9b6b2f4ed3084a0436e84584a5052026f4bea8f7
model: gpt-6.3-astra
---
- MUST render established records and prepared display facts, trusting owners' contracts; enrichment helper/service resolves missing facts before rendering.
- MUST keep cheap pure formatting direct; cache expensive presentation-only lookups at enrichment owner across records/renders; preserve source validation and freshness contracts.
- MUST cache owner define identity/scope keys, dependencies, invalidation, freshness and cold-load/refresh-failure behavior; source changes invalidate dependent facts incl. misses via existing notifications where available; expiry follows display freshness needs and supplements invalidation.
- MUST prepare expensive facts outside rendering/serialization loops; keep blocking source reads and freshness checks off shared event loops for cold loads, refreshes and hits; concurrent refresh publishes only results with current dependencies after invalidation -- late refresh can restore stale data.
- scope = preparing or rendering display facts incl. serialization.
- enforcement = authors fix before merge; reviewers check relevant flow under `sdlc/policy/code-quality-practices`.
- MUST document rationale and obtain explicit approval for deviations.
