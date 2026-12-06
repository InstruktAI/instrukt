---
source_sha256: 1eb22b05736ebe57eed69da32891262b28a993dfc36a3250045e501e9ee94bc5
model: gpt-6.2-astra
---
- scope = systems/daemon, long-running unattended non-public infrastructure (daemons, watchers, performance-sensitive tools); reliability and footprint dominate iteration speed. Websites belong to TypeScript, one-off automation to Python.
- MUST start with existing project repo after `instrukt init`.
- MUST (1) run `cargo init` (binary) or `cargo init --lib` in project repo folder; single root Cargo workspace.
- MUST (2) apply `sdlc/policy/rust/core` and `sdlc/policy/rust/testing` for idiom, DI, test shape and workspace `Cargo.toml` build profiles.
- MUST (3) lint with Clippy, format with rustfmt; compiler reviews, warnings are errors in CI.
- MUST (4) deliver single binary, self-hosted on itsUP or as native service, no runtime dependencies.
- MUST (5) wire Makefile `lint`/`format`/`test` via Cargo and `e2e` for release-grade/integration runs; document commands in project docs and wire `ci-rust` reusable workflow.
- MUST move workload to appropriate flavor if iteration speed dominates (product experiments, UI).
