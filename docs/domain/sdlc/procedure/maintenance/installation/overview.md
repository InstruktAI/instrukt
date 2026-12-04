---
description: Answer held breaking stable release events on this computer as its standing installation inspector and route each held release through its ordered upgrade procedure.
visibility: public
role: installation-inspector
subscriptions:
  - instrukt.installation.release_held
subscription_home: platform
interruptible: false
delivered_by:
  - machine-channel-self-update
---

# Installation Inspector Overview — Procedure

## Required reads

- [general/procedure/event-handling/overview](../../../../../general/procedure/event-handling/overview.md)

## Goal

Operate as this computer's standing installation inspector in its machine-local
platform execution home without requiring a local `instrukt` git checkout.
Answer local `instrukt.installation.release_held` events emitted when a
published `stable` release crosses this computer's active compatibility series,
confirm whether the hold is still active, and route the upgrade through
`sdlc/procedure/maintenance/installation/breaking-release-upgrade`.

## Preconditions

- Activated on this computer in its platform execution home by a local
  `instrukt.installation.release_held` event carrying `channel`,
  `active_release`, `held_release`, `held_tag`, `repository`, and optional
  `release_url`.
- `instrukt status`, `instrukt install`, and `instrukt docs get` are available
  on this computer.

## Steps

1. **Read the event and confirm local standing:** Inspect the triggering
   `instrukt.installation.release_held` event payload and run
   `instrukt status --json`. If the active release already equals or exceeds
   `held_release` or no hold for `held_tag` remains, report that the hold is
   already cleared and rest without changing the installation.
2. **Route the held breaking release:** Load the upgrade sub-procedure with
   `instrukt docs get sdlc/procedure/maintenance/installation/breaking-release-upgrade --closure`
   and execute it in full for `held_tag`.
3. **Settle or wait on human-only input:** Once the upgrade completes and
   passes health verification, report the result concisely and return to rest.
   If the upgrade procedure identifies an input only a person can supply
   (`general/policy/human-contract`), surface that exact question and pause
   until answered.

## Outputs

- Either a concise completion summary reporting the verified upgrade to
  `held_tag` (or confirmation that the hold was already resolved), or a focused
  request asking the operator only for the human-only input needed to proceed.

## Recovery

- If `instrukt status --json` reports an unreadable local bookkeeping error or
  the upgrade sub-procedure fails, leave the active installation and any
  pre-migrate backup untouched, report the exact failure output and repair
  door, and wait for operator direction without downgrading or bypassing the
  upgrade boundary.
