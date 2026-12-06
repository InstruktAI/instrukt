---
source_sha256: 8a16dbd0c6f3f37aeb0a7b75b6c0142fae49c0d2112295686ca058e57e862207
model: gemini-4-neon
---
- Required reads = [general/policy/onboarding](../../policy/onboarding.md).
- goal = move one hosted company cleanly between host boxes across one single quiesced cutover boundary preserving acknowledged `instrukt` state, conversations, runtime threads, provider logins, and git work with zero dual-active connector overlap.
- preconditions = operator access on source and destination host boxes; source guest running | storage readable; destination host box satisfies `general/procedure/company/hosting` (incl. verified filesystem and egress isolation); secrets/backup credentials/age private identity move only via owner-only storage | private secret entry (`general/policy/onboarding`), NEVER chat or committed files.
## Steps
1. MUST choose transfer mode and prepare destination without starting services:
- state-bundle migration (default; works across `arm64` <-> `x86_64` and across Lima/Incus) -> provision fresh guest for `<key>` on destination per `general/procedure/company/hosting` (Steps 1-3 incl. isolation proof + Docker, `instrukt`, runtime, agent CLIs from Step 4); NEVER run `instrukt install` with company connectors or start runner/runtime yet.
- same-arch, same-backend image clone (optional shortcut ONLY on matching CPU arch + guest backend) -> NEVER export/import image until Step 2 quiesces/disables source; keep imported guest services stopped until Step 5 verifies source remains durably inactive.
2. MUST quiesce and disable source guest (mandatory single cut point for BOTH modes): do quick warm check of destination prerequisites and backup/age material; stop AND disable source guest `instrukt` runner (incl. OS boot/wake-up registration so reboots/ticks cannot restart it) and stop runtime service cleanly; wait for in-flight turns to drain/stop; verify zero runner, connector, or runtime processes running (`general/principle/grounding`); keep source stopped/disabled as pre-cutover rollback, do not delete yet.
3. MUST finalize git work and capture quiesced source state from single cut point:
- final git check (both modes) -> inspect `~/.instrukt/companies/<key>/` and all `projects/` repos, commit/push wanted work | confirm discard with owner, record all remote URLs and HEAD commits.
- same-backend clone mode -> export quiesced image from stopped source, import on destination keeping runner/runtime stopped/disabled (verify destination isolation per `general/procedure/company/hosting` Step 3), then Step 5.
- state-bundle mode (`~/.instrukt/` route matching source config):
  - Route A (offsite encrypted backup configured) -> record `~/.instrukt/state/machine-id`, run `instrukt backup run` against quiesced home, record published validated generation key.
  - Route B (no offsite backup configured) -> verify `PRAGMA integrity_check` on every `*.db` and `*.sqlite` under `~/.instrukt/state/` and `~/.instrukt/companies/<key>/.instrukt/`; stage encrypted direct transfer (e.g. `scp`/`rsync` over private overlay) of irreplaceable `~/.instrukt/` files (`instrukt.yaml`, `agents.yaml`, `secrets.env`, `state/`, `workspaces/`, company home local files `company.yaml`, `secrets.env`, `.instrukt/`), omitting regenerable caches and published docs.
- state-bundle mode (runtime + logins from same quiesced cut point) -> copy runtime data dir (e.g. `~/.t3/userdata`) and provider CLI login dirs (e.g. `~/.claude`, `~/.codex`) over encrypted host-to-host channel preserving `0700`/`0600` perms.
4. MUST restore state bundle into destination guest (state-bundle mode only):
- Route A -> with runner stopped, read `instrukt config -h`, `instrukt secrets -h`, `instrukt backup restore -h` (`general/policy/context-retrieval`); configure matching offsite `backup` settings and store bucket credentials via private secret entry; run `instrukt backup restore` targeting recorded source machine ID or exact generation key with age private identity via private path/stdin; confirm every restored SQLite DB passed integrity verification.
- Route B -> place copied `~/.instrukt/` preserving `0700`/`0600` perms; run `PRAGMA integrity_check` on every restored `*.db` and `*.sqlite` before continuing; NEVER invoke `instrukt backup restore` on Route B.
- runtime + logins -> place transferred dirs preserving owner-only perms.
- git checkouts -> reconstruct company and project repos to recorded HEADs without overwriting restored gitignored local files (`company.yaml`, `secrets.env`, `.instrukt/`); confirm clean tracked trees matching recorded HEADs.
5. MUST converge destination and cut over: re-verify on source host box that source runner/runtime remain stopped and disabled; inside destination adopt/publish doctrine (`instrukt sync`), validate config (`instrukt config validate`), run `instrukt install` (starts/restarts managed runner when connectors declared) + install check with zero findings; confirm `instrukt events status` shows all connectors healthy; re-link operator remote runtime UI (and verify owner direct link if used).
6. MUST verify transferred state and live operation before retiring source: inspect prior runtime threads/projects visible, `instrukt status` clean, repo HEADs match Step 3; prove >=1 live interaction (connector answer + member-login tool call); confirm offsite `instrukt backup run` succeeds when configured; ONLY THEN remove stopped source guest and prune stale remote link (`general/policy/shared-machine-resources`).
## Outputs
- company guest running live on destination host box with verified single-cut-point `instrukt` state, runtime threads, provider logins, and git checkouts; zero dual-active connector overlap; live proof confirmed; source guest retired.
## Recovery
- destination fails restore/validation/admission before serving live traffic -> keep destination stopped/disabled, re-enable and start untouched source guest for zero-loss rollback.
- issue discovered after destination served live traffic -> rollback to stopped source is NOT lossless (lacks destination turns); repair forward on destination instead of restarting stale source.
- restored provider login rejected -> re-sign CLI once inside destination (`general/procedure/company/hosting` Step 4) leaving other state intact.
- cross-arch binary/cache mismatch -> remove only regenerable caches/binaries and reinstall for destination arch; NEVER delete restored SQLite DBs, `secrets.env`, or login tokens.
- accidental dual-active connectors -> stop and disable source runner immediately, verify `instrukt events status` on destination alone, clarify duplicate channel messages.
