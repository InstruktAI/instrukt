---
source_sha256: afebc70604e296ee80e83e13b6b47687c510fc13f00e7a087ba12276ade8f386
model: gpt-6.3-astra
---
- live release identity requests = only CI release automation | installed runner's automatic local build path, release profile without debug assertions; local -> runner on `edge` MUST verify reviewed canonical `main` revision with host tests and build same clean revision (`project/instrukt/spec/feature/runner/self-update`); version string grants no authority.
- MUST use development builds for repo work incl. local release-profile builds; run and verify via `scripts/dev-instrukt` | isolated `INSTRUKT_HOME`; keep development builds and isolated homes off live home and installed binary (`project/instrukt/spec/feature/configuration/owned-files`).
- MUST change installation via verified release installer | automatic self-update, both through `instrukt install` for pre-migration backup, migration and service convergence incl. runner restart (`project/instrukt/spec/feature/runner/module-installation`); repo work leaves live installation and services to those paths; report broken host to human operator -- source verification and backup protect recovery from migrations beyond what installed services can read.
- scope = every agent session, developer workflow and script in this repo or on machine running `instrukt`.
- enforcement = build script checks release requests; self-update checks source and destination before replacement; development binaries refuse live homes and writes to live installation; review covers instructions, procedures and tooling.
- exception = recovery human operator directs on broken host, for that incident.
