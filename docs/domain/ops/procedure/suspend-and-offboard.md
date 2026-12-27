---
description: Suspend a hosted company VM without data loss (billing or incident containment) or execute complete right-to-erasure offboarding across VM, backups, ingress, links, and credentials.
activation_trigger: Suspending a hosted company (billing pause or incident containment), resuming a suspended company, or offboarding / erasing a company cleanly.
visibility: local
---

# Company Suspend and Offboard — Procedure

## Required reads

- [general/policy/human-contract](../../general/policy/human-contract.md)

## Goal

Handle end-of-service transitions for a hosted company VM cleanly: either
**suspend** the company without deleting state (for billing pause or incident
containment), or **offboard** it completely under right-to-erasure so no VM
disk, offsite backup, decryption key, public tunnel, runtime link, or active
credential remains behind.

## Preconditions

- Operator access to the host box running the company VM, the host fleet
  manifest, the off-guest backup key vault, the offsite S3 backup bucket, and
  operator Cloudflare API credentials (when public ingress was provisioned).
- The exact company slug `<key>` is confirmed in the host fleet manifest before
  any state-changing action.
- For irreversible **offboarding**, explicit human operator confirmation naming
  `<key>`, the final export destination, and authorization to destroy the VM
  and erase backups (`general/policy/human-contract`).

## Steps

### Route A — Suspend (billing pause or incident containment, lossless)

1. **Stop live traffic without deleting state.**
   - Stop and disable any external calendar publisher and preserve its state.
     Tell the owner that existing provider copies remain visible under current
     sharing. On resume, recheck access and reconcile missed changes.
   - Inside the guest, stop and disable the `instrukt` runner service (and its
     OS boot/wake-up registrations), the agent runtime service, and any
     managed `cloudflared` tunnel so connectors and public endpoints stop
     immediately without dropping acknowledged data.
   - Stop the company VM cleanly on the host box while keeping its virtual
     disks, `~/.instrukt/`, offsite S3 backups, escrowed `age` decryption key,
     and customer git repositories intact.
2. **Update the host fleet manifest.**
   - Set `suspended` on `<key>`'s entry in the host fleet manifest to the
     suspension reason, leaving the rest of the entry, so automated rollouts,
     notices, and the fleet check skip it (`ops/procedure/fleet-operations`).
3. **Resume (when lifted).**
   - Start the VM, re-enable and start the agent runtime, `instrukt` runner,
     and tunnel via `instrukt install`, verify `instrukt status` and
     `instrukt events status`, and remove `suspended` from the entry so
     rollouts, notices, and the fleet check include the company again.

### Route B — Offboard / Right-to-Erasure (irreversible)

1. **Verify explicit authorization and deliver final customer export.**
   - Confirm explicit operator authorization for `<key>` before destroying any
     asset (`general/policy/human-contract`).
   - Stop calendar publication before export. After confirmed export receipt
     and before ending logins or destroying the guest, follow the company
     calendar retirement procedure found via `instrukt docs index`. Verify
     the agreed disposition of provider copies and dedicated grants.
   - Quiesce the guest's `instrukt` runner, agent runtime, and tunnel so no new
     writes arrive during export.
   - Deliver the final export of the customer's git repositories and any
     required data exports (including `instrukt helpdesk export` where help-desk
     records exist) through the agreed customer handoff channel, and confirm
     receipt before deletion begins.

   - End the company's own signed-in service logins from its environment with
     `instrukt mcp sign-out` (`-h` for its company form), and pass on to the
     customer any account whose access the command says must be ended at the
     service.


2. **Destroy the company VM and local storage.**
   - Delete the company VM and all of its local virtual disks, snapshots, and
     host-side staging files (`general/policy/shared-machine-resources`).
   - Confirm no local guest instance or volume remains for `<key>` on the host
     box.
3. **Erase offsite backups and the escrowed decryption key.**
   - Delete the company's offsite S3 backup prefix (matching the guest's
     recorded `machine-id` / `backup.prefix`) from the backup bucket.
   - Destroy the company's off-guest escrowed `age` backup decryption key in
     the operator vault so no copy can ever be decrypted.
4. **Revoke public ingress off-guest.**
   - When outbound Cloudflare Tunnel ingress was provisioned, run
     `instrukt ingress revoke` on the operator machine for `<key>` and its zone
     (read `instrukt ingress revoke -h` for current flags;
     `system/policy/context-retrieval`) to remove the company's Cloudflare
     Tunnel and DNS record without affecting any other company.
5. **Revoke runtime links and external credentials.**
   - Remove the guest's T3 environment link from the operator's runtime and
     revoke any remaining external connector tokens, MCP OAuth clients or
     company-scoped credentials, and per-company SMTP credentials held on the
     operator's side.
6. **Remove from the host fleet manifest and verify erasure.**
   - Remove `<key>` from the host fleet manifest.
   - Verify each surface is clean: VM absent on host, offsite S3 prefix empty,
     escrowed key removed, DNS/tunnel revoked (`instrukt ingress` / DNS check),
     T3 link removed, and manifest updated (`general/principle/grounding`).

## Outputs

- **Suspend:** guest stopped/disabled with zero data deleted, `suspended`
  recorded in the host fleet manifest, and resume readiness noted.
- **Offboard:** verified erasure checklist covering customer export delivery,
  VM/disk destruction, S3 backup prefix and escrowed key deletion,
  `instrukt ingress revoke`, link/credential revocation, and fleet manifest
  removal.

## Recovery

- **Final export incomplete or unconfirmed:** Stop before Step 2 of Route B;
  leave the guest suspended (Route A) until the customer confirms receipt.
- **Partial erasure failure (e.g., S3 or Cloudflare API error):** Record every
  completed step and every remaining unremoved resource explicitly, resolve the
  API/access failure, and re-run only the unfinished erasure steps until every
  verification check in Step 6 passes.

## See Also

- [ops/procedure/hosting](hosting.md)
- [ops/procedure/migration](migration.md)
- [ops/procedure/fleet-operations](fleet-operations.md)
