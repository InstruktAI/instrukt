---
description: Run staggered fleet rollouts and one-way cross-company operator notices across linked company VMs using the host fleet manifest and per-guest outreach commands.
activation_trigger: Running a fleet-wide upgrade or rollout across company VMs, or sending a cross-company operator notice (such as planned maintenance) to hosted companies.
visibility: local
---

# Fleet Operations — Procedure

## Required reads

- [general/policy/human-contract](../../general/policy/human-contract.md)

## Goal

Operate a fleet of isolated company VMs from the host box with minimal blast
radius and zero shared company credentials: filter customer VMs apart from
canary and personal/test machines using the host fleet manifest and
`instrukt company list`, run tool or configuration rollouts sequentially
(canary first, 1-hour observation soak, then one customer VM at a time, halting
on first failure), and deliver cross-company operator notices one way through
each company VM's own messaging command after operator preview approval.

## Preconditions

<!-- planned-change:idempotent-guest-bootstrap -->
- Operator access on the host box holding the host fleet manifest (listing each
  VM's `slug`, `environmentId`, `ring: canary | customer`, `host`, and profile)
  and one-way T3 environment links into the target company VMs.
<!-- change:idempotent-guest-bootstrap -->
- Operator access on the host box holding the host fleet manifest and one-way T3
  environment links into the target company VMs. `hosting/fleet.schema.json` in
  the `instrukt` repository is the manifest's shape: each company VM's slug,
  environment id, ring, host box, profile and backup key reference
  (`project/instrukt/spec/feature/distribution/company-guests`).
<!-- /planned-change:idempotent-guest-bootstrap -->
- Every target company VM is running its own isolated `instrukt` home and
  connectors (`ops/procedure/hosting`).

## Steps

1. **Resolve the exact target set (customer vs. test filtering).**
   - Read the host fleet manifest and filter strictly by requested `ring`
     (`canary` or `customer`), excluding any `suspended` entry and every
     personal, development, or test machine that does not appear as a company
     VM in the manifest.
   - Inside each target guest (or on any local single-host setup), confirm the
     exact company slug and connector names with `instrukt company list` rather
     than guessing names from environment titles (`general/principle/grounding`).
2. **Staggered canary -> 1-hour soak rollout (upgrades and maintenance).**
   - Dispatch the maintenance task first to the designated `canary` VM over its
     one-way T3 environment link (`general/procedure/ai-to-ai-operations`).
   - Verify post-change health inside the canary VM: confirm `instrukt status`,
     `instrukt install` in read-only check mode, and `instrukt events status`
     report zero findings and connected company connectors.
   - Wait through a 1-hour observation soak before advancing to the first
     `customer` VM, then re-verify canary health.
   - Roll forward across `customer` VMs sequentially, one VM at a time,
     verifying health after each. **Halt immediately on the first failure** —
     leave every remaining customer VM untouched, diagnose the failed VM, and
     report the exact stopping point and failure evidence to the operator.
3. **One-way cross-company operator notices (preview-before-send).**
   - Before sending any message to any company, present the operator with the
     exact resolved target list (company slug, `ring`, connector, and channel or
     admin destination) together with the exact notice text, and wait for
     explicit confirmation (`general/policy/leadership`). Never send notices to
     personal or test machines or unconfirmed recipients.
   - For each confirmed company VM in order, dispatch a one-way turn over that
     VM's T3 environment link that invokes the guest's own
     `instrukt company message` for that company and connector (read
     `instrukt company message -h` for current company, connector, destination,
     and text flags; `system/policy/context-retrieval`). Credentials stay
     strictly inside each guest and never cross back to the host.
   - Record per-company delivery accounting (sent, skipped, or failed with
     reason) and halt on systematic delivery failure rather than continuing
     blindly.

## Outputs

- For rollouts: per-VM completion and health-check accounting (canary soak
  result, each customer VM completed, and exact halt point if any failed).
- For notices: operator-confirmed preview and per-company delivery accounting
  naming each company, connector, destination, and outcome.

## Recovery

- **Canary or customer VM fails during rollout:** Halt the rollout immediately
  without advancing to the next VM, preserve the failed VM's logs and status
  output, and report the failure and remaining untouched VMs to the operator.
- **Unreachable T3 environment link:** Confirm the VM is running on its host
  box and re-link one-way with a fresh pairing code from the guest
  (`ops/procedure/hosting`) before retrying that single target.
<!-- planned:idempotent-guest-bootstrap -->
- **The fleet check raised an alert for a VM:** Read the named condition on the
  VM's host box. A stopped VM is started, and its kernel and host logs read for
  the cause before it is trusted again. Short disk space is freed or the VM's
  disk grown. A backup that is not current is read from the guest's own
  `instrukt status`. A T3 link that does not answer is handled as above. A VM
  that is meant to be down is marked suspended
  (`ops/procedure/suspend-and-offboard`). The alert repeats only after the
  condition has passed and returned.
<!-- /planned:idempotent-guest-bootstrap -->
- **Notice rejected by a company's connector:** Record that company as failed
  with the connector error, continue or pause per failure scope (stop on
  shared-cause failure), and report undelivered companies to the operator.

## See Also

- [ops/procedure/hosting](hosting.md)
- [ops/procedure/suspend-and-offboard](suspend-and-offboard.md)
