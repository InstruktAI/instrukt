---
source_sha256: 18b91838b52eb80c980289e836bf9bf316365cc43d4a584c77fce22aa4dae79d
model: gpt-6.2-sol
---
- release binaries = exclusively CI release automation, compiles with `INSTRUKT_RELEASE_BUILD=1` on release profile; every other build incl. local `cargo build --release` = development.
- MUST use development builds for local runs/verification through `scripts/dev-instrukt` | isolated `INSTRUKT_HOME`; keep off live home/installed binary (`project/instrukt/spec/feature/configuration/owned-files`).
- MUST change installed binary via installer then `instrukt install`, boundary backing up home, migrating and restarting runner service onto it (`project/instrukt/spec/feature/runner/module-installation`); repo work leaves installed binary, live home and host services to that path; report broken host to human operator whose incident direction is recovery -- protects reviewed CI release and pre-migration backup, prevents unreleased schema of `~/.instrukt/state/instrukt.db` or owned config disabling installed binary/services.
- scope = every agent session, developer workflow and script in this repo or on machine running `instrukt`.
- enforcement = dev binary refuses live home and cannot write live home or installed binary; build script fails release identity on non-release profile; review holds agent instructions, procedures and tooling to rules.
- exception = recovery human operator directs on broken host, for that incident.
