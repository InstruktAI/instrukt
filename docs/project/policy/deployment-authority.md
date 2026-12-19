---
description: Which builds may replace the installed binary and how repository work stays isolated from the live home.
---

# Deployment Authority — Policy

## Rules

- Only CI release automation and the installed runner's automatic local
  build path may request live release identity. Both use the release profile
  without debug assertions. For the local path, the runner on `edge` must
  confirm successful Linux CI for the exact reviewed canonical `main` commit
  and build that clean revision without running a local test suite
  (`project/instrukt/spec/feature/runner/self-update`). A version string
  grants no authority.
- Use development builds for repository work, including local release-profile
  builds. Run and verify them through `scripts/dev-instrukt` or an isolated
  `INSTRUKT_HOME`. Keep development builds and isolated homes off the live
  home and installed binary (`project/instrukt/spec/feature/configuration/owned-files`).
- Change an installation through the verified release installer or automatic
  self-update. Both go through `instrukt install` for pre-migration backup,
  migration and service convergence including runner restart
  (`project/instrukt/spec/feature/runner/module-installation`). Repository
  work leaves the live installation and services to those paths. Report a
  broken host to the human operator.

## Rationale

An unreviewed binary can migrate the work record or configuration beyond
what the installed services can read. Verifying the source before installation
and backing up the home before migration protect different parts of recovery.

## Scope

Every agent session, developer workflow and script in this repository or
on a machine running `instrukt`.

## Enforcement

The build script fails a release-identity request outside the release profile
without debug assertions, and fails malformed or mismatched commit inputs.
Self-update checks the source and destination before replacement. Development
binaries refuse live homes and writes to the live installation. Review covers
instructions, procedures and tooling.

## Exceptions

Recovery directed by the human operator on a broken host, for that incident.

## See Also

- [general/policy/commits](../../domain/general/policy/commits.md)
- [project/instrukt/spec/feature/distribution/release-installer](../spec/feature/distribution/release-installer.md)
- [project/instrukt/spec/feature/work/state-database](../spec/feature/work/state-database.md)
