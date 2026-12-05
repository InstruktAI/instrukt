---
source_sha256: bf3b38e76797c74051b23c242fe545795983f640fca99d9a02aaac158994c032
model: gpt-6.2-astra
---
- preconditions = project directory created and initialized; Python version and tooling (uv) available.
## Scaffold requirements
1. Initialize metadata
- MUST create `pyproject.toml` as single source for dependencies and tool config, with name, version, Python requirement and tool sections; run `instrukt init` in repo -> `instrukt.yaml` with folder name as `project` slug.
2. Define targets
- MUST provide `Makefile` targets: `make format` configured formatters, `make lint` lint + type check, `make test` spec-bound functional/smoke suite, `make install` every present toolchain (`uv sync` Python, corepack + detected package manager node/frontend, `cargo fetch` rust).
- MUST declare each target as action in `instrukt.yaml` (`test: make test`) -- procedures call actions by name.
3. Wire tools
- MUST configure format, lint and type tools in `pyproject.toml`; Makefile calls tools or optional wrappers `tools/format.sh`, `tools/lint.sh`, `tools/test.sh`.
4. Set up uv
- MUST use `uv` for standard sync/install; `uv sync` bootstraps cleanly without manual venv setup; use `.venv/bin/python` for all repo tooling, avoid system Python.
5. Verify
- MUST run `make format` -> `make lint` -> `make test-unit` -> `make test-e2e` if applicable; Makefile targets must exist and succeed.
## Steps
1. Structure
- MUST create basic package/module structure.
2. Configuration
- MUST add `pyproject.toml` with formatting, linting and typing tools.
3. Targets
- MUST add Makefile format/lint/test targets.
4. Bootstrap
- MUST run `uv sync` and verify tooling works; on tool failure fix config and rerun scaffold verification.
