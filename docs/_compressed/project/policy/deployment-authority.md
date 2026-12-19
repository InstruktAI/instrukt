---
source_sha256: 427c49da5745d4488f2b26d45d769d38683ce1ae7aa325c4dfa88192599d9827
model: gpt-6.3-astra
---
- live release identity requests = only CI release automation | installed runner's automatic local build path, release profile without debug assertions; local -> runner on `edge` MUST confirm green Linux CI for exact reviewed canonical `main` commit and build same clean revision without local tests (`project/instrukt/spec/feature/runner/self-update`); version string grants no authority.
- MUST use development builds for repo work incl. local release-profile builds; run and verify via `scripts/dev-instrukt` | isolated `INSTRUKT_HOME`; keep development builds and isolated homes off live home and installed binary (`project/instrukt/spec/feature/configuration/owned-files`).
- MUST change installation via verified release installer | automatic self-update, both through `instrukt install` for pre-migration backup, migration and service convergence incl. runner restart (`project/instrukt/spec/feature/runner/module-installation`); repo work leaves live installation and services to those paths; report broken host to human operator -- source verification and backup protect recovery from migrations beyond what installed services can read.
- scope = every agent session, developer workflow and script in this repo or on machine running `instrukt`.
- enforcement = build script fails release-identity request outside release profile without debug assertions and fails malformed/mismatched commit inputs; self-update checks source and destination before replacement; development binaries refuse live homes and writes to live installation; review covers instructions, procedures and tooling.
- exception = recovery human operator directs on broken host, for that incident.
