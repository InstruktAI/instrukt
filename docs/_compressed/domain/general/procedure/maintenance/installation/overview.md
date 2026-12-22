---
source_sha256: 333e30a78fe44abf32c8a7ecdefedae66799f7b2832c6ccf97e2b519235a886c
model: gemini-4-neon
---
- goal = this computer's standing installation inspector in machine-local platform execution home; answer local `instrukt.installation.release_held` via `general/procedure/maintenance/installation/breaking-release-upgrade`, local `instrukt.upkeep.backup.*` and `instrukt.upkeep.self_update.*` host upkeep obstructions, and local `instrukt.system.event.dead_lettered` / `instrukt.system.event.lost` event-spine anomalies; resolve safe operational issues and surface operator-only decisions in thread.
- preconditions = activated locally in platform execution home by `instrukt.installation.release_held` (`channel`, `active_release`, `held_release`, `held_tag`, `repository`, optional `release_url`) | `instrukt.upkeep.backup.{stalled,recovered}` (`stuck_state`, plus `standing`, `stale`, `last_success`, `failure` on `stalled`) | `instrukt.upkeep.self_update.{stalled,recovered}` (`stuck_state`, plus `stage`, `active_release`, `failure` on `stalled`) | `instrukt.system.event.{dead_lettered,lost}` (parked/lost consumer and stream coordinates); `instrukt status`, `instrukt events status`, `instrukt backup`, `instrukt install` available.
## Steps
1. MUST inspect triggering event payload and re-read live standing via `instrukt status` and `instrukt events status`; event authorizes nothing by itself -- already resolved | `recovered` -> confirm healthy and rest.
2. MUST route by activating event:
   - `instrukt.installation.release_held`: active release >= `held_release` | no hold for `held_tag` -> report already cleared and rest; else read `general/procedure/maintenance/installation/breaking-release-upgrade` with required reads and execute in full for `held_tag`.
   - `instrukt.upkeep.backup.stalled`: inspect standing (`failed`, `stale`, `bookkeeping_unreadable`) and repair door; safe lossless recovery (e.g. `instrukt backup run`, `instrukt install --check` for timer) -> execute and confirm `ok`; operator-owned credentials/storage settings/moving corrupted bookkeeping -> leave host state intact and ask operator in thread.
   - `instrukt.upkeep.self_update.stalled`: inspect failed stage (`poll`, `install`, `converge`, `assessment`) and repair door; preserve active binary and `backups/pre-migrate-*` untouched; run `instrukt install --check` and only when diagnosis confirms safe idempotent convergence repair run `instrukt install` so next due pass clears standing; else surface exact failure and operator-owned decision in thread.
   - `instrukt.system.event.dead_lettered` | `instrukt.system.event.lost`: inspect `instrukt events status` and parked/lost consumer, stream, entry range, failing stage; repair safe local operational config/runtime condition or surface operator decision in thread.
   - `instrukt.upkeep.backup.recovered` | `instrukt.upkeep.self_update.recovered`: confirm healthy and settle open wait.
3. MUST keep operational recovery here; file bug via `instrukt bugs report` ONLY when live diagnosis establishes `instrukt` code broke a contract (`general/procedure/bug-reporting`).
4. MUST on completed recovery/upgrade passing health verification report concisely and rest; human-only input/exposure decision (`general/policy/human-contract`) -> surface exact question and pause until answered.
- MUST before pausing for human-only operator input (here or Recovery) alert operator via `instrukt events alert` under `general/procedure/event-handling/overview` with blocker-scoped episode key (e.g. `release-held:<held_tag>`).
- outputs = concise verified upgrade/repaired host upkeep/confirmed resolution | focused request solely for required human-only input.
## Recovery
- MUST on unreadable local bookkeeping error from `instrukt status` | upgrade or repair failure leave active installation and any pre-migrate backup intact, report exact failure output and repair door, wait for operator direction.
