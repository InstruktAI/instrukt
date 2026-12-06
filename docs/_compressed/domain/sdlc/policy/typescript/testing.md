---
source_sha256: b5a9d66270699468f0decf097ac631b144107ac62ffc7ca98494a5ee3c643b08
model: gpt-6.2-astra
---
- scope = all TypeScript in this repo and platform-managed projects; no exceptions.
- NEVER (1) author unit tests as an agent; MUST verify behavior with functional and smoke tests -- erased types make TypeScript compiler-less for behavioral testing.
- MUST (2) mirror `docs/project/spec/feature/<domain>/<slug>.md` at `<frontend_root>/tests/<domain>/<slug>.test.ts`; NEVER test contract-defining tooling per generic policy.
- MUST (3) bind each test at top with project tag `spec("<spec_id>", "<UC-id>")`; functional/integration tier = per-test tag, never directory.
- MUST (4) run via declared `package.json` test script -- one runner/config authority. Snapshots use vitest built-ins `toMatchSnapshot` / `toMatchInlineSnapshot`; CI never updates snapshots.
- MUST (5) measure coverage against scenario inventory; review checks TypeScript bindings for completeness and drift.
- enforcement = reviewer rejects agent-authored unit tests; harness/tooling structurally blocks those and files outside `<frontend_root>/tests/<domain>/<slug>.test.ts(x)`; Playwright e2e specs (`*.spec.ts`) are functional.
