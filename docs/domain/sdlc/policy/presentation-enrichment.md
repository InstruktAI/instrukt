---
eval: true
description: Prepare display facts outside rendering loops and keep cached lookups current as their sources change.
visibility: internal
---

# Presentation Enrichment — Policy

## Rules

- Render from established records and prepared display facts. Trust their
  owners' contracts. Resolve missing facts in the enrichment helper or
  service before rendering.
- Leave cheap, pure formatting direct. Cache expensive presentation-only
  lookups in the enrichment owner for reuse across records and renders.
  Preserve the validation and freshness contracts of source-loading operations.
- The cache owner defines identity and scope keys, source dependencies,
  invalidation, freshness and behavior on cold loads or failed refreshes.
  Invalidate dependent facts, including cached misses, when a source changes.
  Use the existing change notification path where available. Base any expiry
  period on the freshness display requires and use it alongside invalidation.
- Prepare expensive facts outside rendering and serialization loops. Keep
  blocking source reads and freshness checks off shared event loops on cold
  loads, refreshes and hits. A concurrent refresh may publish a result only
  if its dependencies remain current after invalidation.

## Rationale

Rendering repeats as records multiply and views redraw. Hidden source lookups
multiply the cost and can stall unrelated work. A late refresh can restore
stale data even after the cache has discarded it.

## Scope

Code that prepares or renders display facts, including serialization.

## Enforcement

Authors fix violations before merge. Reviewers check the relevant data flow
under `sdlc/policy/code-quality-practices`.

## Exceptions

Any deviation requires a documented rationale and explicit approval.
