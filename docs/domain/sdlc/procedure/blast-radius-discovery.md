---
activation_trigger: Use when you are about to edit, refactor, or explore existing code beyond a trivial one-line change — before making the edit or concluding no dependents exist.
description: Derive the blast radius of an intended code change via the codebase Blueprint before editing existing code or drawing conclusions from manual exploration.
visibility: local
---

# Blast Radius Discovery — Procedure

## Goal

Identify affected callers and use cases before changing existing code or
concluding that a symbol or file has no dependents.

## Preconditions

- The change touches existing code (not a brand-new, standalone file with no callers).
- The project's `blueprint` module is on. Use the `instrukt blueprint` commands
  for graph queries, never the underlying engine directly.

## Steps

1. When starting from a use case, run `instrukt specs trace` with its spec
   and use-case ids to find the binding tests and code they reach.
   Keep use-case ids in specs and test bindings only
   (`sdlc/spec/codebase-blueprint`).
2. Run `instrukt blueprint affected` for every file the change touches.
   Use the latest complete graph as given, without checking freshness.
   The answer names the mapped revision of remote main. Branch-only and
   uncommitted changes fall outside it. Use `instrukt blueprint status`
   for the last generation's outcome if needed.
3. Use `instrukt blueprint path` to follow a chain beyond direct dependents.
   For seed discovery use `instrukt blueprint query` or
   `instrukt blueprint explain` where the adapter offers them.
4. Run `instrukt specs trace` with every touched file to identify affected
   use cases grouped by spec folder. Verify candidates against source and
   decide relevance. A test also reaches helpers, so a link alone cannot
   establish which code implements the behavior.
5. Name the applicable blind spots and inspect them directly. Check dynamic
   dispatch, registry or string keys, configuration, reflection and calls
   across languages. Treat thin or empty answers, including TypeScript
   results, as low confidence. Investigate doubtful candidates because
   overlooking a caller costs more than an extra read.

## Outputs

Ground the plan, edits or codebase assessment in the verified dependent set.
State gaps and the manual investigation used to cover them.

## Recovery

For unknown files, unsupported languages or an unavailable graph, inspect
the affected source and callers manually. Leave generation to automation.
An empty result cannot establish that a change is safe
(`sdlc/principle/design-fundamentals`).

## See Also

- [sdlc/spec/codebase-blueprint](../spec/codebase-blueprint.md) — graph format, adapter, generation and storage.
