---
source_sha256: 279d029bab5e4a08ab43af23d72f5ebaa05b8f97e2b012f546e16022d7e26d0b
model: gpt-6.2-astra
---
- preconditions = defined scope (full suite, subtree or explicit file set), tests in current repo, writable `reports/test-suite-audit/` there.
- MUST (1) define scope and report slug for run.
- MUST (2) read in-scope tests one by one.
- MUST (3) apply only Review procedure's `Test coverage check` lane to each test.
- MUST (4) record severity, violated rule, reason weak and recommended action for each non-compliant test.
- MUST (5) group repeated patterns into suite-level hotspots by folder, pattern or repeated rule violation.
- MUST (6) write one report at `reports/test-suite-audit/{YYYY-MM-DD}_{scope-slug}.md` with `Scope`, `Summary`, `Findings`, `Hotspots`, `Follow-up`; order weak/non-compliant findings by severity.
- MUST (7) stop; NEVER rewrite, delete or fix tests during audit.
- MUST split oversized scope by subtree or file set and continue across reports; record indeterminate protected behavior as finding instead of guessing.
