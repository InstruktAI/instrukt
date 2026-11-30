---
description: Release binaries come from CI release automation; local work runs development builds against isolated homes; a machine's installed binary changes through the installer followed by `instrukt install`.
---

# Deployment Authority — Policy

## Rules

- Release binaries come from CI release automation
  (`.github/workflows/release.yml`), the one place that compiles with release
  build identity (`INSTRUKT_RELEASE_BUILD=1` on the release profile). Every
  other build, local `cargo build --release` included, is a development build.
- Local runs and verification use development builds through
  `scripts/dev-instrukt` or an isolated `INSTRUKT_HOME`; a development build
  keeps itself off the live home and the installed binary
  (`project/instrukt/spec/feature/configuration/owned-files`, Worktree
  isolation).
- A machine's installed binary changes by running the installer, then
  `instrukt install`, the boundary that backs the home up, migrates it and
  restarts the runner service onto it
  (`project/instrukt/spec/feature/runner/module-installation`). Work in this
  repository leaves the installed binary, the live home and the host services
  to that path, and reports a broken host to the human operator, whose
  direction for that incident is the recovery.

## Rationale

A build that reaches the live home outside that path skips review, CI
verification and the pre-migration backup. One unreviewed local build run
against a live home can move `~/.instrukt/state/instrukt.db` or owned
configuration to an unreleased schema, leaving the installed binary unable to
read the machine's own work record and its services unable to run. Keeping
release identity in CI, migration at `instrukt install`, and development builds
on isolated homes keeps live operational state with the releases that can read
it.

## Scope

Every agent session, developer workflow and script operating in this
repository or on a machine running `instrukt`.

## Enforcement

- The binary enforces the development side: a development build refuses the
  live home before it reads anything and fences its writes
  (`project/instrukt/spec/feature/configuration/owned-files`), and the build
  script fails a release identity requested on a non-release profile.
- Review rejects agent instructions, procedures and tooling that change a
  machine's installed binary, home or host services other than through the
  installer and `instrukt install`, that set the release marker outside CI
  release automation, or that route around the development build's refusal.

## Exceptions

- Recovery the human operator directs on a broken host, for that incident; it
  is never encoded into automated agent procedures or repository scripts.

## See Also

- [general/policy/commits](../../general/policy/commits.md)
- [project/instrukt/spec/feature/runner/module-installation](../spec/feature/runner/module-installation.md)
- [project/instrukt/spec/feature/configuration/owned-files](../spec/feature/configuration/owned-files.md)
- [project/instrukt/spec/feature/work/state-database](../spec/feature/work/state-database.md)
