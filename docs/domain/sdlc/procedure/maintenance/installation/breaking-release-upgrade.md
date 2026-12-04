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
`UPGRADING.md`, preserving the backup-first upgrade boundary, and asking a
person only for inputs only a person can supply.

## Preconditions

- Entered from `sdlc/procedure/maintenance/installation/overview` with the
  `instrukt.installation.release_held` fields (`channel`, `active_release`,
  `held_release`, `held_tag`, `repository`, and optional `release_url`).
- `instrukt status` confirms this computer is on the `stable` channel and still
  holds `held_tag`.

## Steps

1. **Verify local pre-upgrade standing:** Inspect `instrukt status` and run
   `instrukt install` in read-only check mode to confirm `active_release`,
   `held_tag`, and current machine health. If `active_release` already equals
   or exceeds `held_release`, stop and report that the upgrade is already
   applied.
2. **Read release notes and `UPGRADING.md` at `held_tag`:** Retrieve the
   published release notes for `held_tag` (using `release_url` or the GitHub
   Releases API for `repository`) and retrieve `UPGRADING.md` at tag
   `held_tag` over HTTPS (or read it from an already-present local checkout).
   Collect every version-scoped upgrade section strictly newer than
   `active_release` up through `held_tag` in ascending version order
   (`sdlc/policy/backward-compatibility-hygiene`).
3. **Separate executable work from human-only inputs:** Check every required
   upgrade step for credentials, secrets, external account actions, or operator
   choices that only a person can supply (`general/policy/human-contract`).
   When human-only input is needed, state `active_release`, `held_tag`, the
   exact step requiring input, and the specific input needed, then pause until
   the operator responds.
4. **Apply pre-install upgrade steps in order:** Execute every pre-install
   breaking-change step from `UPGRADING.md` and the release notes across
   `(active_release, held_tag]` in ascending order through the owning CLI
   commands (`instrukt config`, `instrukt secrets`).
5. **Install the held release binary:** Install exact version `held_tag`
   through the published release installer for `repository` so the host
   platform archive is checksum-verified against the release manifest and
   replaced atomically.
6. **Converge services and home state:** Run `instrukt install` with the newly
   installed binary so backup-first home migrations, unit updates, and service
   convergence execute at the upgrade boundary.
7. **Apply post-install steps and verify installation health:** Execute any
   post-install steps documented in `UPGRADING.md`, then confirm:
   - the installed `instrukt` binary reports version `held_release`;
   - `instrukt install` in read-only check mode passes with zero unmet findings;
   - `instrukt status` reports `active_release` at `held_release`, no remaining
     hold for `held_tag`, and healthy local standing.

## Outputs

- A concise report naming the transition (`active_release` to `held_tag`), the
  `UPGRADING.md` sections executed (or none required), any `instrukt install`
  migration notices, and the passing installed-version, read-only install
  check, and `instrukt status` results.

## Recovery

- **Release notes or `UPGRADING.md` unreachable:** Stop before replacing the
  binary, leave the active release running and the hold intact, and report the
  retrieval error.
- **Binary installation fails before replacement:** Confirm the installed
  binary still runs `active_release` and report the failure output.
- **`instrukt install` or post-install check fails after replacement:** Keep
  the installed binary and any `backups/pre-migrate-*` directory intact
  (`sdlc/policy/backward-compatibility-hygiene`), report the exact failure
  output and backup path, and direct the operator to repair through
  `instrukt install` or guarded restore.
