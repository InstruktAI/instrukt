---
source_sha256: 241c93a986b787a7bbf9eee6571bf75c4107877feffa9a1ca45a264a7a883954
model: gpt-6.3-astra
---
- goal = handle end-of-service transitions for hosted company VM cleanly: suspend without data loss (billing pause | incident containment) OR execute complete right-to-erasure offboarding leaving no VM disk, offsite backup, decryption key, public tunnel, runtime link, or active credential behind.
- preconditions = operator access to host box, host fleet manifest, off-guest backup key vault, offsite S3 bucket, operator Cloudflare API creds (when public ingress provisioned); exact `<key>` confirmed in host fleet manifest before state change; irreversible offboarding -> explicit human operator confirmation naming `<key>`, final export destination, and authorization to destroy VM and erase backups (`general/policy/human-contract`).
## Route A -- Suspend (lossless)
1. MUST stop and disable external calendar publisher preserving state, tell owner existing provider copies remain visible under current sharing, recheck access and reconcile misses on resume. MUST stop live traffic without deleting state: inside guest stop+disable `instrukt` runner (incl. OS boot/wake-up registrations), agent runtime service, managed `cloudflared` tunnel; cleanly stop VM on host box keeping virtual disks, `~/.instrukt/`, offsite S3 backups, escrowed `age` decryption key, and customer git repos intact.
2. MUST set `suspended` on `<key>`'s entry in host fleet manifest to suspension reason, leaving rest of entry, so automated rollouts, notices, and fleet check skip it (`ops/procedure/fleet-operations`).
3. MUST to resume: start VM, re-enable/start runtime, `instrukt` runner, tunnel via `instrukt install`, verify `instrukt status` and `instrukt events status`, remove `suspended` from entry so rollouts, notices, and fleet check include company again.
## Route B -- Offboard / Right-to-Erasure (irreversible)
1. MUST verify explicit operator authorization for `<key>` (`general/policy/human-contract`); stop calendar publication before export; after receipt confirmed before ending logins or destroying guest follow company calendar retirement procedure via `instrukt docs index`, verify agreed disposition of provider copies and dedicated grants; quiesce guest `instrukt` runner, agent runtime, tunnel; deliver final export of customer git repos and required data exports (incl. `instrukt helpdesk export` where help-desk records exist) via agreed handoff channel; confirm receipt BEFORE deletion. MUST end company's own signed-in service logins from its environment with `instrukt mcp sign-out` (`-h` for its company form) and pass on to customer any account whose access the command says must be ended at the service.
2. MUST destroy company VM and all local virtual disks, snapshots, and host-side staging files (`general/policy/shared-machine-resources`); confirm no local guest instance or volume remains for `<key>`.
3. MUST delete company's offsite S3 backup prefix (matching recorded `machine-id` / `backup.prefix`) from backup bucket and destroy company's off-guest escrowed `age` backup decryption key in operator vault.
4. MUST when outbound Cloudflare Tunnel ingress provisioned run off-guest `instrukt ingress revoke` for `<key>` and its zone (check `instrukt ingress revoke -h`, `system/policy/context-retrieval`) removing only that company's tunnel and DNS record.
5. MUST remove guest T3 environment link from operator runtime and revoke remaining external connector tokens, MCP OAuth clients/company-scoped creds, and operator-held per-company SMTP creds.
6. MUST remove `<key>` from host fleet manifest and verify every surface clean: VM absent on host, S3 prefix empty, escrowed key removed, DNS/tunnel revoked, T3 link removed, manifest updated (`general/principle/grounding`).
## Outputs
- suspend = guest stopped/disabled with zero data deleted, `suspended` in manifest, resume readiness noted.
- offboard = verified erasure checklist (export delivery, VM/disk destruction, S3 prefix + escrowed key deletion, `instrukt ingress revoke`, link/cred revocation, manifest removal).
## Recovery
- final export incomplete/unconfirmed -> stop before Route B Step 2; leave guest suspended (Route A) until customer confirms receipt.
- partial erasure failure (S3/Cloudflare API error) -> record completed steps and remaining unremoved resources explicitly, resolve API/access failure, re-run only unfinished erasure steps until every Step 6 verification passes.
