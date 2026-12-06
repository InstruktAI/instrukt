---
source_sha256: 5839a48114e3c9f631243d3a84953d1cf01eaad1c38e6d74bd57fe7181e47277
model: gpt-6.2-sol
---
- MUST place executable logic exclusively in script | module file; configuration/declaration/orchestration/convention carriers only delegate entrypoint owning behavior, regardless of format.
- scope = every repo and file capable of executable body incl. `Makefile` recipes, CI `run:` blocks, container build steps, hooks, service units, task runners, future formats; no whitelist.
- MUST delegate in single line (variables/literal args allowed); second step belongs in script.
- threshold = roughly three to five lines literal wiring; beyond move code, below only pure command+args wiring; smell test, NEVER budget.
- code at any length = conditional, loop, pipeline, chained command, variable computation/string surgery, argument parsing, file traversal, error handling, arithmetic.
- MUST move body if not standalone runnable/lintable/testable or reproducing failure requires triggering enclosing pipeline.
- blessed module delegation = module entrypoint via repository declared package/task runner; NEVER bare external tool carrying inline arguments and logic in carrier itself.
- MUST relocated script/module be test/review unit, follow applicable language policy and lint/type-check surface; relocation to unlintable place insufficient.
- MUST delegate help text, cleanup, coverage, diagrams, daemon lifecycle, cron checks, install behavior, version computation, release tagging, changelog generation, quality behavior to scripts | typed module entrypoints.
- enforcement = code review lane checks every changed carrier (`sdlc/policy/definition-of-done-lanes`), rejects any not single delegation line regardless extension/format, rejects short branch/loop/compute/parse bodies; relocated code held to language quality bar.
- exceptions = none, including direct-binary invocations, status output, unnamed carrier format; neither a few lines nor unlisted format excuses violation.
