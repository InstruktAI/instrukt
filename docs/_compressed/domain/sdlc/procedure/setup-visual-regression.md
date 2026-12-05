---
source_sha256: d55638787c2189966fa6f868044e9ff121e0a7e6f0eec3d8847d492821832dbc
model: gpt-6.2-sol
---
- goal = sitemap-driven visual snapshot suite (local instrument) + smoke suite (CI gate), standard buttons for blind agent/CI invocation.
- preconditions = frontend repo builds sitemap per production baseline; greenfield intake gate-wiring step | reviewer finding missing suites (retrofit).
## Steps
1.
- MUST pin `@playwright/test` as devDependency; local suites use installed system browser (`channel: 'chrome'`); CI installs its own browser behind environment flag; NEVER download browsers to dev machine.
2.
- MUST serve production build on dedicated test port; scripts build first so specs can read `dist/` at load time.
3.
- MUST visual spec parse built sitemap URL set x themes, snapshot every page full-page against committed platform-keyed baselines; tolerate antialiasing drift only.
4.
- MUST smoke spec verify every sitemap URL returns 200, applies stylesheet, zero console/page errors.
5.
- MUST both specs abort external host requests (live data renders deterministic fallback), disable animations, fix viewport + device scale.
6.
- MUST wire scripts `test:visual`, `test:visual:update`, `test:smoke`; Makefile `e2e` maps to smoke (CI-portable lane); CI via shared reusable workflow.
7.
- MUST generate first baselines, eyeball sample, commit with wiring.
8.
- MUST seed repo AGENTS.md approval loop: run visual suite after any potentially rendering-affecting change -> review failing diffs -> re-baseline only if matching approved intent; commit baselines with change.
- outputs = passing visual + smoke suites, committed baselines, wired buttons + CI gate, AGENTS.md approval loop.
## Recovery
- other-machine baseline divergence = expected (platform-keyed); MUST regenerate locally rather than commit cross-platform diffs.
- flaky snapshot = open determinism knob (external host, running animation); MUST close knob, NEVER widen diff tolerance.
