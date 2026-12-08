---
description: Answer held breaking stable release events on this computer as its standing installation inspector and route each held release through its ordered upgrade procedure.
visibility: public
role: installation-inspector
subscriptions:
  - instrukt.installation.release_held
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
events emitted when a published `stable` release crosses this computer's active
compatibility series, confirm whether the hold is still active, and route the
upgrade through `sdlc/procedure/maintenance/installation/breaking-release-upgrade`.

## Preconditions

- Activated on this computer in its platform execution home by a local
  `instrukt.installation.release_held` event carrying `channel`,
  `active_release`, `held_release`, `held_tag`, `repository`, and optional
  `release_url`.
- `instrukt status` and `instrukt install` are available on this computer.

## Steps

1. **Read the event and confirm local standing:** Inspect the triggering
   `instrukt.installation.release_held` event payload and inspect local
   standing with `instrukt status`. If the active release already equals or
   exceeds `held_release` or no hold for `held_tag` remains, report that the
   hold is already cleared and rest.
2. **Route the held breaking release:** Read
   `sdlc/procedure/maintenance/installation/breaking-release-upgrade` with its
   required reads and execute it in full for `held_tag`.
3. **Settle or wait on human-only input:** Once the upgrade completes and
   passes health verification, report the result concisely and return to rest.
   If the upgrade procedure identifies an input only a person can supply
   (`general/policy/human-contract`), surface that exact question and pause
   until answered.
<!-- planned:operator-alerting-via-slack-and-standing-wait -->
   Before pausing for human-only operator input — here or under Recovery below —
   run `instrukt events alert` with a deterministic episode key for the blocker
   (for example `release-held:<held_tag>`) and a concise one-line blocker
   summary so the operator is notified once per distinct waiting episode with a
   link to this thread; reuse the same episode key while the same blocker
   remains unresolved and keep the summary free of secrets or raw untrusted
   payloads.
<!-- /planned:operator-alerting-via-slack-and-standing-wait -->

## Outputs

- Either a concise completion summary reporting the verified upgrade to
  `held_tag` (or confirmation that the hold was already resolved), or a focused
  request asking the operator only for the human-only input needed to proceed.

## Recovery

- If `instrukt status` reports an unreadable local bookkeeping error or the
  upgrade sub-procedure fails, leave the active installation and any
  pre-migrate backup intact, report the exact failure output and repair door,
  and wait for operator direction.
