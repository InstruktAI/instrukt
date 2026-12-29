---
source_sha256: 51dc6977dc1f5e6e63d51bbe1bdbb017f890ccf7b46f7d343a0a14cd4642ea99
model: gpt-6.3-astra
---
- project = owner of documented commands, configs, manifests and tools (its `Makefile`, etc.); instrukt owns no testing/linting/formatting, embeds no toolchain, adds no quality hooks or levels, copies nothing in; no hook runs quality commands for instrukt; no project-layer `actions` key or second registry.
- MUST detect/use every tool/config behind project commands, never prescribe; project remains installable/testable standalone without instrukt.
- `install` = provisions every present toolchain before checks: `uv sync` (python); corepack + lockfile-detected pnpm/npm/yarn/bun + frozen install (node incl. frontend); `cargo fetch` (rust).
- `lint` = lint whatever present; `test` = complete development suite, without CI all configured suites; `format` = format whatever present.
- steward offers skeleton defaults to seed greenfield or raise missing/weaker brownfield; agent detects usage and documents execution; tools never mandated.
- Python defaults = uv, ruff / pyright / mypy, pytest; TypeScript/node = pnpm, tsc (typecheck), vitest (test), heuristic ESLint + Prettier for Next.js/React (framework + React-Compiler lints) | Biome for framework-agnostic (both shipped); frontend deps via corepack + lockfile-detected manager; Rust = cargo fmt / clippy / test.
- CI projects = delivery command `e2e` where applicable, division of work per `sdlc/policy/ci-pipeline-conventions`; project owns tools.
- `Makefile` convention = thin names, single delegation per recipe to owning script or typed module entrypoint (`tools/`/`bin/` bash when only shelling out to binaries, module when earns test); no inline logic in any executable-body file per `sdlc/policy/no-inline-logic`.
- MUST use checks documented beside project tooling, provision through documented install command before running; execute project lint/test/format with supported options, file scope only where documented/allowed.
- NEVER file-scope tests -- spec-anchored model has no 1:1 source-to-test map.
- MUST gate merge on required CI checks; without CI integrator runs documented test command against exact candidate.
- spec coverage = `instrukt specs coverage`; scenario reservation = `instrukt specs reserve`.
- MUST report missing check documentation as missing project contract and route via `sdlc/procedure/code-config-assessment`, never invent empty green check.
- MUST respect deliberate project-owned config, offer default only missing/weaker, ask human only on genuine conflict -- never silently overwrite intent.
