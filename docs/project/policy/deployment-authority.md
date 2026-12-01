---
description: Release binaries come from CI release automation; local work runs builds of the checkout against isolated homes; a machine's installed binary changes through the installer followed by `instrukt install`.
---

# Deployment Authority — Policy

## Rules

<!-- planned-change:live-home-build-identity-and-migration-boundary -->
- Release binaries come from CI release automation.
- Local runs and verification of the checkout's code use builds of the
  checkout through `scripts/dev-instrukt` or an isolated `INSTRUKT_HOME`; a
  build of the checkout never targets the live home or replaces the installed
  binary.
- A machine's installed binary changes by running the installer, then
  `instrukt install`
  (`project/instrukt/spec/feature/runner/module-installation`). Work in this
  repository leaves the installed binary, the live home and the host services
  to that path, and reports a broken host to the human operator, whose
  direction for that incident is the recovery.
<!-- change:live-home-build-identity-and-migration-boundary -->
- Release binaries come from CI release automation, the one place that
  compiles with release build identity (`INSTRUKT_RELEASE_BUILD=1` on the
  release profile). Every other build, local `cargo build --release`
  included, is a development build.
- Local runs and verification use development builds through
  `scripts/dev-instrukt` or an isolated `INSTRUKT_HOME`; a development build
  keeps itself off the live home and the installed binary
  (`project/instrukt/spec/feature/configuration/owned-files`: a development
  build refuses the live home and cannot write into it).
- A machine's installed binary changes by running the installer, then
  `instrukt install`, the boundary that backs the home up, migrates it and
  restarts the runner service onto it
  (`project/instrukt/spec/feature/runner/module-installation`). Work in this
  repository leaves the installed binary, the live home and the host services
  to that path, and reports a broken host to the human operator, whose
  direction for that incident is the recovery.
<!-- /planned-change:live-home-build-identity-and-migration-boundary -->

## Rationale

<!-- planned-change:live-home-build-identity-and-migration-boundary -->
A build that reaches the live home outside that path skips review and CI
verification. One unreviewed local build run against a live home can move
`~/.instrukt/state/instrukt.db` or owned configuration to an unreleased
schema, leaving the installed binary unable to read the machine's own work
record and its services unable to run. Keeping release builds in CI and local
builds on isolated homes keeps live operational state with the releases that
can read it.
<!-- change:live-home-build-identity-and-migration-boundary -->
A build that reaches the live home outside that path skips review, CI
verification and the pre-migration backup. One unreviewed local build run
against a live home can move `~/.instrukt/state/instrukt.db` or owned
configuration to an unreleased schema, leaving the installed binary unable to
read the machine's own work record and its services unable to run. Keeping
release identity in CI, migration at `instrukt install`, and development builds
on isolated homes keeps live operational state with the releases that can read
it.
<!-- /planned-change:live-home-build-identity-and-migration-boundary -->

## Scope

Every agent session, developer workflow and script operating in this
repository or on a machine running `instrukt`.

## Enforcement

<!-- planned:live-home-build-identity-and-migration-boundary -->
- The binary enforces the development side: a development build refuses to
  target the live home and cannot write into the live home or the installed
  binary (`project/instrukt/spec/feature/configuration/owned-files`), and the
  build script fails a release identity requested on a non-release profile.
<!-- /planned:live-home-build-identity-and-migration-boundary -->
- Review holds agent instructions, procedures and tooling to these Rules.

## Exceptions

- Recovery the human operator directs on a broken host, for that incident.

## See Also

- [general/policy/commits](../../general/policy/commits.md)
- [project/instrukt/spec/feature/runner/module-installation](../spec/feature/runner/module-installation.md)
- [project/instrukt/spec/feature/configuration/owned-files](../spec/feature/configuration/owned-files.md)
- [project/instrukt/spec/feature/work/state-database](../spec/feature/work/state-database.md)
