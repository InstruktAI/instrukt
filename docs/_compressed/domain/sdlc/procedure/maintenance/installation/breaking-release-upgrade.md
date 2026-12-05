---
source_sha256: 73ebd049ce5a2d349930d7651bb8274b7d24abacd7b57cb2d4522457ef5f4491
model: gpt-6.2-sol
---
- goal = active `stable` -> held breaking release (`held_tag`), published release notes and `UPGRADING.md` in order, backup-first boundary, ask only human-only inputs.
## Preconditions
- MUST enter from `sdlc/procedure/maintenance/installation/overview` with `instrukt.installation.release_held` fields (`channel`, `active_release`, `held_release`, `held_tag`, `repository`, optional `release_url`).
- MUST `instrukt status` confirm computer on `stable` and still holds `held_tag`.
## Steps
1. MUST inspect `instrukt status`, run `instrukt install` in read-only check mode to confirm `active_release`, `held_tag`, machine health; if `active_release` >= `held_release`, stop/report already applied.
2. MUST retrieve published release notes for `held_tag` via `release_url` | GitHub Releases API for `repository`; retrieve `UPGRADING.md` at `held_tag` via HTTPS | already-present local checkout; collect every version-scoped section strictly newer than `active_release` through `held_tag` ascending (`sdlc/policy/backward-compatibility-hygiene`).
3. MUST check every step for human-only credentials/secrets/external account actions/operator choices (`general/policy/human-contract`); if needed state `active_release`, `held_tag`, exact step, specific input; pause until operator responds.
4. MUST execute every pre-install breaking step in `UPGRADING.md` and release notes across `(active_release, held_tag]` ascending through owning CLI commands (`instrukt config`, `instrukt secrets`).
5. MUST install exact `held_tag` via published release installer for `repository` -> host platform archive checksum-verified against release manifest, atomic replacement.
6. MUST run `instrukt install` with new binary -> backup-first home migrations, unit updates, service convergence at upgrade boundary.
7. MUST execute documented `UPGRADING.md` post-install steps, confirm installed `instrukt` version `held_release`, `instrukt install` read-only check passes zero unmet findings, `instrukt status` reports `active_release` at `held_release`, no hold for `held_tag`, healthy local standing.
- output = concise transition (`active_release` to `held_tag`), executed `UPGRADING.md` sections (or none), any `instrukt install` migration notices, passing installed-version/read-only install check/`instrukt status` results.
## Recovery
- MUST if release notes | `UPGRADING.md` unreachable stop before replacing binary, leave active release running/hold intact, report retrieval error.
- MUST if binary installation fails before replacement confirm installed binary still runs `active_release`, report failure output.
- MUST if `instrukt install` | post-install check fails after replacement keep installed binary and any `backups/pre-migrate-*` directory intact (`sdlc/policy/backward-compatibility-hygiene`), report exact failure output/backup path, direct operator to repair via `instrukt install` | guarded restore.
