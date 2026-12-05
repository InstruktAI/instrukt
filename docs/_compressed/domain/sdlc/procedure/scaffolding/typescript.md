---
source_sha256: 915e2e2d77326cd457428274d38d0038ee70b5bfc1dfd286acabffbd4b4056f5
model: gpt-6.2-sol
---
- goal = shared TypeScript base for every platform flavor; flavors own qualities/buttons, framework generator owns files.
- preconditions = workload classified per delivery portfolio, flavor chosen (never scaffold base alone); verify current generator/tooling via quick search -- generators/flags churn.
## Steps
1.
- MUST always scaffold with chosen framework's current generator invocation targeting project repo folder where `instrukt init` has run (target `.`), not new directory; check current pre-existing-file rules before invoking there.
- MUST if generator refuses folder containing unrecognized files, run in temporary sibling folder with its own git setup off -> move output incl. dot files into project folder preserving repo and `instrukt.yaml`.
- NEVER deploy scaffold files from blessed folder -- baked scaffold = stale generator cache.
2.
- MUST use pnpm for greenfield; existing repo lockfile rules; NEVER mix package managers or leak choice into scripts/CI -- button contract manager-agnostic.
3.
- MUST retain first-class framework lint ecosystems (Astro, Next.js: ESLint + Prettier); framework-neutral repos (Hono services, Vite tools, CLIs) use Biome as single lint+format tool.
- MUST have one formatter, strict TS (`strict`, `noUncheckedIndexedAccess`), CI type checks regardless.
4.
- MUST provide scripts `dev`, `build`, `lint`, `format`, `typecheck`, `test` plus flavor additions; thin Makefile shim maps `lint`/`format`/`test`/`e2e` onto scripts; project docs describe targets and shared CI calls them per CI pipeline conventions policy.
5.
- MUST wire quality gates before feature work per applicable production baseline.
- output = generator-produced repo meeting qualities with button set and Makefile shim.
## Recovery
- PREFER generator ecosystem convention on conflict with rules; MUST satisfy quality another way and record deviation in repo AGENTS.md.
