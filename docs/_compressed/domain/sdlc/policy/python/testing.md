---
source_sha256: 1db268cb1ef50c238806f051249a17c4b823d9d27498ac6a342cbb0fab621ae6
model: gpt-6.2-astra
---
- scope = all Python code in this repo and platform-managed projects; generic behavioral testing model applies in full.
- NEVER 1. Author unit tests in compiler-less Python; functional and smoke tests verify behavior. Review structure against `sdlc/concept/functional-test-boundary` regardless of location or `@pytest.mark.functional` label; no exceptions.
- MUST 2. Mirror `docs/project/spec/feature/<domain>/<slug>.md` in `tests/<domain>/test_<slug>.py`; exclude contract-defining tooling (wrappers, git filters) per generic policy.
- MUST 3. Bind scenario with `@pytest.mark.spec("<spec_id>", "<UC-id>")`; select tier only by `@pytest.mark.functional` | `@pytest.mark.integration` | `@pytest.mark.process`. Directory (e.g. `tests/process/`) may organize only; `process` drives real OS subprocess across wall-clock deadlines. Shared fixtures in `tests/conftest.py`.
- MUST 4. Run `uv run pytest` with plain pytest and declarative harness config owning fixed budgets. Fast functional/integration excludes `process`; run process separately, serially, under own bounded budget -- timing tests cannot starve fast tier.
- MUST fix, split or retier over-budget test; NEVER enlarge budget. Fix hang/leak | move to self-cleaning integration test; NEVER wrap in harness code.
- MUST 5. Use `syrupy` snapshots and generic string-assertion paradigm; NEVER update snapshots in CI.
- MUST 6. Measure coverage and binding state (bound / unbound / duplicate / orphan) against scenario inventory; review upholds binding completeness. Drift -> spec -> test -> code change (generic policy rule 10).
- MUST 7. Synchronize async tests on conditions (generic rule 16): poll observable effect with bounded timeout raising on expiry (`asyncio.wait_for` around short poll loop | shared `wait_for`-style helper).
- MUST advance controlled clock | drive timer deterministically for debounce/backoff; review rejects correctness gated on `asyncio.sleep` timing, `await asyncio.sleep(<guess>)` or shrunk real timeout raced against real emit. Fix synchronization, never widen margin -- `pytest-xdist -n auto` contention changes interval winners.
