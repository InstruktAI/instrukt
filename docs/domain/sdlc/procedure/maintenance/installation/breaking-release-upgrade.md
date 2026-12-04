---
description: Carry a held breaking stable release through its published release notes and UPGRADING.md steps in order, install and converge the release, verify installation health, and ask a person only for human-only inputs.
visibility: public
delivered_by:
  - machine-channel-self-update
---

# Breaking Release Upgrade — Procedure

## Required reads

- [sdlc/policy/backward-compatibility-hygiene](../../../policy/backward-compatibility-hygiene.md)
- [general/policy/human-contract](../../../../../general/policy/human-contract.md)

## Goal

Upgrade this computer from its active `stable` release to a held breaking
release (`held_tag`) in order, honoring published release notes and
`UPGRADING.md` without requiring a local `instrukt` development checkout,
preserving the backup-first upgrade boundary, and asking a person only for
inputs only a person can supply.

## Preconditions

- Entered from `sdlc/procedure/maintenance/installation/overview` with the
  `instrukt.installation.release_held` fields (`channel`, `active_release`,
  `held_release`, `held_tag`, `repository`, and optional `release_url`).
- `instrukt status --json` confirms this computer is on the `stable` channel
  and still holds `held_tag`.

## Steps

1. **Verify local pre-upgrade standing:** Run `instrukt status --json` and
   `instrukt install --check` to confirm `active_release`, `held_tag`, and
   current machine health. If `active_release` already equals or exceeds
   `held_release`, stop and report that the upgrade is already applied.
2. **Read release notes and `UPGRADING.md` at `held_tag`:** Retrieve the
   published release notes for `held_tag` (using `release_url` or the GitHub
   Releases API for `repository`) and read `UPGRADING.md` at tag `held_tag`
   over HTTPS (or from an existing local checkout if one happens to be present;
   never clone a repository for this read). Collect every version-scoped
   upgrade section strictly newer than `active_release` up through `held_tag`
   in ascending version order (`sdlc/policy/backward-compatibility-hygiene`).
3. **Separate executable work from human-only inputs:** Check every required
   upgrade step for credentials, secrets, external account actions, or operator
   choices that only a person can supply (`general/policy/human-contract`).
   Never guess, invent values, or silently skip a documented upgrade step. When
   human-only input is needed, state `active_release`, `held_tag`, the exact
   step requiring input, and the specific input needed, then pause until the
   operator responds.
4. **Apply pre-install upgrade steps in order:** Execute every pre-install
   breaking-change step from `UPGRADING.md` and the release notes across
   `(active_release, held_tag]` in ascending order, using owning CLI commands
   (`instrukt config ...`, `instrukt secrets ...`) rather than ad-hoc edits to
   owned state files.
5. **Install the held release binary:** Install exact version `held_tag` via
   the published release installer (`install.sh --version <held_tag>`) so the
   platform archive is verified against `SHA256SUMS` and replaced atomically.
   Never compile from a local working tree or install a development build into
   the live home.
6. **Converge services and home state:** Run `instrukt install` with the newly
   installed binary so backup-first home migrations, unit updates, and service
   convergence execute at the upgrade boundary.
7. **Apply post-install steps and verify installation health:** Execute any
   post-install steps documented in `UPGRADING.md`, then confirm:
   - `instrukt --version` matches `held_release`;
   - `instrukt install --check` exits `0` with zero unmet findings;
   - `instrukt status --json` reports `active_release` at `held_release`, no
     held breaking release for `held_tag`, and healthy local standing.

## Outputs

- A concise report naming the transition (`active_release` to `held_tag`), the
  `UPGRADING.md` sections executed (or none required), any `instrukt install`
  migration notices, and the passing `instrukt --version`,
  `instrukt install --check`, and `instrukt status --json` results.

## Recovery

- **Release notes or `UPGRADING.md` unreachable:** Stop before replacing the
  binary, leave the active release running and the hold intact, and report the
  retrieval error.
- **Binary installation fails before replacement:** Confirm `instrukt --version`
  still runs the active release and report the failure output.
- **`instrukt install` or post-install check fails after replacement:** Never
  auto-downgrade the binary or roll back forward-migrated state
  (`sdlc/policy/backward-compatibility-hygiene`). Keep any
  `backups/pre-migrate-*` directory intact, report the exact failure output and
  backup path, and direct the operator to repair through `instrukt install` or
  guarded restore.
