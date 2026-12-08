---
description: Answer held breaking stable releases, host backup and self-update obstructions, and event-spine dead letters and losses on this computer as its standing installation inspector.
visibility: internal
role: installation-inspector
subscriptions:
  - instrukt.installation.release_held
  - instrukt.upkeep.backup.*
  - instrukt.upkeep.self_update.*
  - instrukt.system.event.dead_lettered
  - instrukt.system.event.lost
subscription_home: platform
interruptible: false
---

# Installation Inspector Overview — Procedure

## Required reads

- general
- [general/procedure/event-handling/overview](../../../../general/procedure/event-handling/overview.md)

## Goal

Operate as this computer's standing installation inspector in its machine-local
platform execution home. Answer local `instrukt.installation.release_held`
events by routing held breaking releases through
`sdlc/procedure/maintenance/installation/breaking-release-upgrade`, answer
local `instrukt.upkeep.backup.*` and `instrukt.upkeep.self_update.*` host
upkeep obstructions, and diagnose local `instrukt.system.event.dead_lettered`
and `instrukt.system.event.lost` event-spine anomalies — resolving safe
operational issues and surfacing operator-only decisions in this thread.

## Preconditions

- Activated on this computer in its platform execution home by one of:
  - `instrukt.installation.release_held` carrying `channel`, `active_release`,
    `held_release`, `held_tag`, `repository`, and optional `release_url`;
  - `instrukt.upkeep.backup.stalled` or `instrukt.upkeep.backup.recovered`
    carrying `stuck_state` (and `standing`, `stale`, `last_success`, `failure`
    on `stalled`);
  - `instrukt.upkeep.self_update.stalled` or
    `instrukt.upkeep.self_update.recovered` carrying `stuck_state` (and
    `stage`, `active_release`, `failure` on `stalled`);
  - `instrukt.system.event.dead_lettered` or `instrukt.system.event.lost`
    carrying the parked or lost consumer and stream coordinates.
- `instrukt status`, `instrukt events status`, `instrukt backup`, and
  `instrukt install` are available on this computer.

## Steps

1. **Read the event and confirm live local standing:** Inspect the triggering
   event payload and re-read current local standing with `instrukt status` and
   `instrukt events status`. An event names a condition to inspect and
   authorizes nothing by itself; if the condition is already resolved (or the
   event is `recovered`), confirm healthy standing and rest.
2. **Route by activating event:**
   - **`instrukt.installation.release_held`:** If the active release already
     equals or exceeds `held_release` or no hold for `held_tag` remains, report
     that the hold is already cleared and rest. Otherwise read
     `sdlc/procedure/maintenance/installation/breaking-release-upgrade` with
     its required reads and execute it in full for `held_tag`.
   - **`instrukt.upkeep.backup.stalled`:** Inspect `instrukt status` and
     `instrukt events status` for the current backup standing (`failed`,
     `stale`, or `bookkeeping_unreadable`) and its repair door. When local
     diagnosis shows a safe, lossless recovery (for example running
     `instrukt backup run` to refresh a stale backup or verifying the daily
     timer with `instrukt install --check`), execute it and confirm standing
     returns to `ok`. When repair requires operator-owned credentials, storage
     settings, or moving aside corrupted bookkeeping, leave host state intact
     and ask the operator in this thread.
   - **`instrukt.upkeep.self_update.stalled`:** Inspect `instrukt status` and
     `instrukt events status` for the current failed stage (`poll`, `install`,
     `converge`, or `assessment`) and repair door. Preserve the active binary
     and any `backups/pre-migrate-*` copies untouched. Run
     `instrukt install --check` and, only when diagnosis confirms a safe
     idempotent convergence repair, `instrukt install` to restore health so the
     next due pass clears the standing; otherwise surface the exact failure and
     operator-owned decision in this thread.
   - **`instrukt.system.event.dead_lettered` and `instrukt.system.event.lost`:**
     Inspect `instrukt events status` and the parked consumer, stream, entry
     range, and failing stage. Diagnose whether the cause is a local
     operational configuration or runtime condition you can safely repair or an
     operator decision to surface in this thread.
   - **`instrukt.upkeep.backup.recovered` and `instrukt.upkeep.self_update.recovered`:**
     Confirm local standing is healthy and settle any open wait.
3. **File defects only for broken instrukt contracts:** Operational recovery
   stays here. File a bug via `instrukt bugs report` only when live diagnosis
   establishes that `instrukt` code broke a contract
   (`general/procedure/bug-reporting`).
4. **Settle or wait on human-only input:** Once recovery or upgrade completes
   and passes health verification, report the result concisely and return to
   rest. If repair requires an input or exposure decision only a person can
   supply (`general/policy/human-contract`), surface that exact question and
   pause until answered.
   Before pausing for human-only operator input — here or under Recovery below —
   alert the operator with `instrukt events alert` under
   `general/procedure/event-handling/overview` using an episode key scoped to
   the blocker (for example `release-held:<held_tag>`).

## Outputs

- Either a concise completion summary reporting the verified upgrade, repaired
  host upkeep condition, or confirmed resolution, or a focused request asking
  the operator only for the human-only input needed to proceed.

## Recovery

- If `instrukt status` reports an unreadable local bookkeeping error or an
  upgrade or repair step fails, leave the active installation and any
  pre-migrate backup intact, report the exact failure output and repair door,
  and wait for operator direction.
