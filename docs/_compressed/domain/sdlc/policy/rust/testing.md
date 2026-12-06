---
source_sha256: 96a8dcdbf69abab95e6e146e0e65ef185eea1e4542e2c6756dc64584d4bdda3b
model: gpt-6.2-astra
---
- MUST put fast value decisions and deterministic in-memory interactions in owning module's `#[cfg(test)] mod tests`; assert results/effects relied on by caller, unbound.
- MUST put focused integration in `crates/<owner>/tests/` through existing public interface and real collaborators; socket/store/subprocess checks separate from fast module tests. Cargo target defines compilation/visibility; claim determines acceptance vs internal.
- MUST mirror acceptance feature slug in target owning real caller surface (normally `crates/<owner>/tests/<slug>.rs`); project policy locates binary tests; `// spec: <spec_id> <UC-id>` only for complete specified situation; review binding across targets.

- 1. MUST inject services' dependencies in `new()` only; NEVER globals, `lazy_static` or `OnceCell` service singletons.
- 2. MUST wire explicitly in each binary's `main`; Container refactor only when >=2 binaries share identical wiring for >=5 services -- avoid premature indirection.
- 3. MUST construct services directly in tests with only needed dependencies, NEVER production Container.
## Trait abstraction
- 4. MUST introduce trait only for needed double AND expensive/impossible-to-set-up production I/O in unit tests | two real implementations now, not hypothetical.
- 5. MUST otherwise pass concrete types (`PgPool`, `Config`, `Pool<Postgres>`).
- 6. PREFER `Arc<dyn Trait>` for swappable I/O; generics (`<T: Trait>`) only benchmark-proven dynamic dispatch hot-path cost | compile-time enforcement is purpose.
## Pure functions
- 7. MUST extract pure logic before DI, test directly without mocks; I/O wrapper tests behavior.
- 8. PREFER most logic in pure functions; DI for I/O glue; if a service struct has many methods not touching its dependencies, PREFER extracting them as standalone same-module functions.
## Location
- 9. MUST colocate unit tests in `#[cfg(test)] mod tests` at source-file bottom.
- 10. MUST put integration tests in `crates/<service>/tests/`, separate compilation unit exercising crate public API.
- 11. MUST limit E2E to critical paths in dedicated `tests/e2e/` crate, real database/broker via docker-compose; NEVER run in pre-commit -- slow.
## Database
- 12. MUST use `sqlx::test` for all DB-touching tests -- transaction-per-test rollback; no per-test testcontainers.
- 13. MUST set `DATABASE_URL`; CI Postgres service, local Postgres via `docker-compose`; missing variable for DB tests -> loud failure, never skip.
## CLI
- 14. MUST when outcome requires command run real built binary (`env!("CARGO_BIN_EXE_<name>")`) as subprocess per test with temporary directory via narrowest tool-specific write-location variables (own home variable first, `sdlc/policy/testing` rule 17), NEVER `HOME`; real repositories via `git`; no filesystem/git mocks.
- 15. MUST shared temporary-location helper cause binary to refuse own writes outside fence before landing and fail attempting test; never monitor developer real home (other programs' writes cannot fail test); fence not sandbox, child programs and fixtures stay within temporary tool locations by construction.
## Test data
- 16. MUST use builders with sensible defaults and fluent overrides.
- 17. NEVER fixture files (`.json`, `.yaml`) unless fundamentally non-Rust shape (e.g. HTTP contract samples) -- builders compose, refactor and track types.
## Doubles
- 18. MUST hand-write doubles for simple heavily used traits (2-3 methods).
- 19. MAY use `mockall` only at effect boundary where handwritten double impractical; NEVER assert call sequences; module-depth governs seams.
- 20. NEVER unnecessary mocks; call pure functions directly, not mock caller dependencies -- mocks dilute behavior.
## Behavior
- 21. MUST assert observable caller result/effect; MAY enter module's own existing private decision/interaction; integration through existing public API; helper invocation/internal state arrangement insufficient.
- 22. NEVER widen visibility for tests; use owner module or existing public surface, widening test boundary when needed.
- 23. NEVER test native shape/wiring for coverage (struct fields, enum variants, builder defaults, trait-object wiring, DI/container registration); assert accepted/rejected external input, public API output, persisted/wire behavior or enabled runtime behavior.
- 24. MUST name tests for behavior not implementation (`intake_advances_to_drafting_on_input_received`, not `test_match_returns_drafting`).
## Async
- 25. MUST use `#[tokio::test]` for async, single-thread default -- deterministic, fast.
- 26. MUST use `#[tokio::test(flavor = "multi_thread")]` for actual concurrency, not default.
## Snapshots
- 27. MAY use `insta` deliberately, not default: stable output requiring explicit change review | shape too large for meaningful inline assertions.
- 28. NEVER substitute snapshots for behavior assertions; prefer behavioral assertion for small correct output.
- 29. MUST review snapshot diffs as code; NEVER blindly `cargo insta accept`.
## Properties
- 30. MUST use `proptest` for invariant contracts (parsers, validators, state machines, serialization round-trips; `parse(format(x)) == x`, `serialize(deserialize(s)) == s`).
- 31. NEVER property tests where examples suffice; most service code behavioral; property complexity earned by genuinely large input space.
## Coverage
- 32. MUST use `cargo-llvm-cov` to discover untested critical branches, not % quality gate -- lines exercised not behavior verified.
## Isolation
- 33. NEVER shared mutable state between tests; own pool (`sqlx::test`), mock bus, temporary tool locations, builders.
- 34. NEVER accumulate `#[ignore]`; fix or delete flaky ignored tests; standard build runs all.
- 35. MUST pass in any order including parallel.
- scope = all Rust in repository, service/binary/infrastructure crates and tests.
- MUST pass `cargo test` and `cargo clippy` on pre-commit, harness owns flags/scope.
- review rejects service `lazy_static`/`OnceCell`, visibility widening to `pub(crate)` for tests, unjustified Container (<2 binaries or <5 shared services).
- MAY use real infrastructure (`docker-compose`-managed Postgres, Redis) instead of `sqlx::test` only in `tests/e2e/` -- fidelity vs isolation.
- MAY enforce per-crate coverage threshold when a service genuinely needs high coverage (security-sensitive code), not default.
