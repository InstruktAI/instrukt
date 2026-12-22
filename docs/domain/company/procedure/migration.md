---
description: 'Migrate or split off a company Linux guest between host boxes.'
activation_trigger: 'Moving or splitting off a company guest to another host box.'
visibility: local
---

# Company Migration — Procedure

## Required reads

- [general/policy/onboarding](../../general/policy/onboarding.md)

## Goal

Move one hosted company cleanly from a source host box to a destination host box (for example from an operator's trial Mac Mini to a company owner's Mac Mini or a cloud host box) across one single quiesced cutover boundary — preserving all acknowledged `instrukt` state, conversations, runtime threads, provider logins, and git work with zero dual-active connector overlap.

## Preconditions

- Operator access is available on both the source and destination host boxes, and the source company guest is running (or its storage is readable).
- The destination host box satisfies `company/procedure/hosting` (including verified filesystem and egress isolation).
- Every secret, backup credential, and age private identity moves only through owner-only storage or private secret entry (`general/policy/onboarding`) — never through chat or committed files.

## Steps

1. **Choose the transfer mode and prepare the destination without starting services.**
   - **State-bundle migration (default; works across `arm64` <-> `x86_64` and across Lima/Incus backends):** Provision a fresh Linux guest for `<key>` on the destination host box following `company/procedure/hosting` (Steps 1–3, including isolation proof, plus installing Docker, `instrukt`, the runtime, and agent CLIs from Step 4). Do **not** run `instrukt install` with company connectors or start the runner/runtime yet.
   - **Same-architecture, same-backend image clone (optional shortcut):** Permitted only when both host boxes share the same CPU architecture and guest backend (such as Apple Silicon Lima -> Apple Silicon Lima, or matching-arch Incus -> Incus). Do **not** export or import the image until Step 2 quiesces and disables the source guest, and keep imported guest services stopped until Step 5 verifies the source remains durably inactive.

<!-- planned-change:native-cloudflared-tunnel-service -->
2. **Quiesce and disable the source guest (mandatory single cut point for both modes).**
   - While still live, do a quick warm check that destination prerequisites and any required backup credentials / age private identity are on hand to keep downtime brief.
   - Stop **and disable** both the source guest's `instrukt` runner service (including its OS boot/wake-up service registrations so reboots or ticks cannot restart it) and its agent runtime service cleanly. Wait for in-flight turns to drain or stop, and verify no `instrukt` runner, connector, or agent runtime process is running inside the source guest (`general/principle/grounding`).
   - Do **not** delete the source guest; keep it stopped and disabled as the pre-cutover rollback point.

   - **Outbound public ingress quiesce (when `ingress.tunnel` is configured):**
     Before final state capture or image export in either transfer mode, stop
     the source guest's `cloudflared` tunnel container (`docker stop
     <instrukt-tunnel-container>`) and verify it is stopped (`docker ps` shows
     no running tunnel container) so source and destination guests never attach
     concurrently to the same Cloudflare Tunnel. Because the tunnel runs under
     Docker `--restart unless-stopped`, a stopped container stays stopped across
     daemon or guest restarts until explicitly started again on rollback.
<!-- change:native-cloudflared-tunnel-service -->
2. **Quiesce and disable the source guest (mandatory single cut point for both modes).**
   - While still live, do a quick warm check that destination prerequisites and any required backup credentials / age private identity are on hand to keep downtime brief.
   - Stop **and disable** both the source guest's `instrukt` runner service (including its OS boot/wake-up service registrations so reboots or ticks cannot restart it) and its agent runtime service cleanly. Wait for in-flight turns to drain or stop, and verify no `instrukt` runner, connector, or agent runtime process is running inside the source guest (`general/principle/grounding`).
   - Do **not** delete the source guest; keep it stopped and disabled as the pre-cutover rollback point.

   - **Outbound public ingress quiesce (when `ingress.tunnel` is configured):**
     Before final state capture or image export in either transfer mode, stop
     and disable the source guest's owned `cloudflared` service
     (`systemctl --user disable --now instrukt-tunnel.service` on Linux, or
     `launchctl unload` on macOS) and verify it is inactive (`systemctl --user
     is-active instrukt-tunnel.service` reports inactive and no `cloudflared`
     process runs) so source and destination guests never attach concurrently
     to the same Cloudflare Tunnel and reboots cannot restart the source tunnel.
<!-- /planned-change:native-cloudflared-tunnel-service -->

3. **Finalize git work and capture the quiesced source state (from the single cut point).**
   - **Final git check (both modes):** With the source guest stopped from making new writes, inspect `~/.instrukt/companies/<key>/` and every repository under `projects/`. Commit and push any wanted work (or confirm with the company owner what uncommitted work may be discarded), and record all repository remote URLs and HEAD commits.
   - **Same-backend clone mode:** Export the quiesced guest image from the stopped source host box, import it onto the destination host box while keeping its runner and runtime services stopped/disabled (verify isolation rules on the destination host box per `company/procedure/hosting` Step 3), then proceed to Step 5.
   - **State-bundle mode — choose the `~/.instrukt/` transfer route that matches source configuration:**
     - *Route A (offsite encrypted backup configured):* Record the source guest's `~/.instrukt/state/machine-id`, run `instrukt backup run` against the quiesced home, and record the published validated generation key printed by the command.
     - *Route B (no offsite backup configured):* Verify SQLite integrity (`PRAGMA integrity_check`) on every `*.db` and `*.sqlite` store under `~/.instrukt/state/` and `~/.instrukt/companies/<key>/.instrukt/`, and stage an encrypted direct transfer (such as `scp`/`rsync` over the private overlay network) of the irreplaceable `~/.instrukt/` files (`instrukt.yaml`, `agents.yaml`, `secrets.env`, `state/`, `workspaces/`, and company home local files `secrets.env` and `.instrukt/` — `company.yaml` travels in the company repository's git commits), omitting regenerable caches and published docs.
   - **State-bundle mode — capture runtime and provider logins from the same quiesced cut point:** Copy the runtime data directory (for example `~/.t3/userdata`) and provider CLI login directories (for example `~/.claude`, `~/.codex`) over an encrypted host-to-host channel preserving owner-only permissions (`0700`/`0600`).

4. **Restore the state bundle into the destination guest (state-bundle mode only).**
   - **`~/.instrukt/` on Route A (offsite backup):** On the destination guest (runner still stopped), read `instrukt config -h`, `instrukt secrets -h`, and `instrukt backup restore -h` (`system/policy/context-retrieval`). Configure matching offsite `backup` settings and store the bucket credentials via private secret entry, then run `instrukt backup restore` targeting the recorded source machine ID or exact generation key and supplying the age private identity via its private path/stdin interface. Confirm every restored SQLite database passed integrity verification.
   - **`~/.instrukt/` on Route B (direct encrypted copy):** Place the copied `~/.instrukt/` state into the destination guest preserving owner-only permissions (`0700`/`0600`), and run `PRAGMA integrity_check` on every restored `*.db` and `*.sqlite` database before continuing. Do **not** invoke `instrukt backup restore` on Route B.
   - **Runtime data and provider logins:** Place the transferred runtime data directory and provider CLI login directories into the destination guest with preserved owner-only permissions.
   - **Reconstruct git checkouts without overwriting local files:** Clone the company repository (carrying committed `company.yaml`) and project repositories to their target HEADs into clean staging paths or initialize remotes cleanly so restored gitignored local files (`secrets.env`, `.instrukt/`) inside `~/.instrukt/companies/<key>/` remain intact; confirm `git status` shows clean tracked trees matching the recorded HEAD commits.

<!-- planned-change:native-cloudflared-tunnel-service -->
5. **Converge the destination guest and cut over.**
   - Re-verify on the source host box that both the source guest's `instrukt` runner (and its OS boot/wake-up registrations) and its agent runtime service remain stopped and disabled (zero chance of dual-active connectors).
   - Inside the destination guest, enable and start the agent runtime service first and confirm it is reachable locally (while the `instrukt` runner and connectors remain stopped so no company messages are handled yet).
   - Inside the destination guest, adopt and publish doctrine repositories (`instrukt sync`), validate configuration (`instrukt config validate`), and run `instrukt install` (which converges the runtime project against the running runtime and starts/restarts the managed runner service and connectors) followed by an installation check. Confirm zero findings.
   - Verify `instrukt events status` reports every company connector connected and healthy. Confirm the operator's runtime environment reaches the destination guest, linking it again with a pairing code the destination guest issues where it does not, and confirm the company's own account still reaches the guest where the company holds one (`company/procedure/hosting`, Step 5).

   - **Outbound public ingress cutover (when `ingress.tunnel` is configured):**
     Before running `instrukt install` on the destination guest, confirm the
     source guest's tunnel container remains stopped. Running `instrukt install`
     on the destination restores the tunnel container from the backed-up
     `CLOUDFLARE_TUNNEL_TOKEN` and `ingress.url` with zero Cloudflare DNS or
     host-level ingress changes; verify `instrukt events status` reports
     `ingress.tunnel.ready: true` and confirm public HTTPS reachability before
     retiring the source guest. On pre-traffic rollback, stop the destination's
     tunnel container first before restarting the source guest's tunnel.
<!-- change:native-cloudflared-tunnel-service -->
5. **Converge the destination guest and cut over.**
   - Re-verify on the source host box that both the source guest's `instrukt` runner (and its OS boot/wake-up registrations) and its agent runtime service remain stopped and disabled (zero chance of dual-active connectors).
   - Inside the destination guest, enable and start the agent runtime service first and confirm it is reachable locally (while the `instrukt` runner and connectors remain stopped so no company messages are handled yet).
   - Inside the destination guest, adopt and publish doctrine repositories (`instrukt sync`), validate configuration (`instrukt config validate`), and run `instrukt install` (which converges the runtime project against the running runtime and starts/restarts the managed runner service and connectors) followed by an installation check. Confirm zero findings.
   - Verify `instrukt events status` reports every company connector connected and healthy. Confirm the operator's runtime environment reaches the destination guest, linking it again with a pairing code the destination guest issues where it does not, and confirm the company's own account still reaches the guest where the company holds one (`company/procedure/hosting`, Step 5).

   - **Outbound public ingress cutover (when `ingress.tunnel` is configured):**
     Before running `instrukt install` on the destination guest, confirm the
     source guest's owned tunnel service remains stopped and disabled and native
     `cloudflared` is on `PATH` on the destination. Running `instrukt install`
     on the destination converges the native `cloudflared` service from the
     backed-up `CLOUDFLARE_TUNNEL_TOKEN` and `ingress.url` with zero Cloudflare
     DNS or host-level ingress changes; verify `instrukt events status` reports
     `ingress.tunnel.ready: true` and confirm public HTTPS reachability before
     retiring the source guest. On pre-traffic rollback, stop and disable the
     destination's tunnel service first before re-enabling the source guest's
     tunnel service.
<!-- /planned-change:native-cloudflared-tunnel-service -->

6. **Verify transferred state and live operation, then retire the source guest.**
   - Inspect transferred state on the destination guest before retiring the source: confirm prior runtime threads/projects are visible in the runtime UI, `instrukt status` is clean, and repository HEADs match Step 3.
   - Prove at least one live company interaction on the destination guest (connector answer + tool call under a member's own login).
   - Confirm offsite `instrukt backup run` succeeds from the destination guest (when configured).
   - Only after verification and live proof succeed, remove the stopped source guest from the old host box and prune its stale remote link (`general/policy/shared-machine-resources`).
   - **Who administers after the move:** A move changes the host box, not who administers the company. The operator's link continues on the destination guest, on a company owner's own machine too, until the company appoints another administrator. Ending it then means revoking, in the destination guest, the operator's link and everything paired through it (`company/procedure/hosting`, Step 5).

## Outputs

- The company guest running live on the destination host box with verified single-cut-point `instrukt` state, runtime threads, provider logins, and git checkouts; zero dual-active connector overlap; live proof confirmed; and the source guest retired.

## Recovery

- **Destination fails restore, validation, or admission before serving live traffic:** Leave the destination stopped and disabled. Re-enable and start the untouched source guest to roll back with zero data loss, then diagnose the destination prerequisite.
- **Issue discovered after the destination has served live traffic:** Rollback to the stopped source guest is **no longer lossless** because the source lacks turns acknowledged on the destination; repair forward on the destination guest instead of restarting the stale source.
- **Restored provider login rejected after move:** Re-sign that provider CLI in once inside the destination guest using the company's account (`company/procedure/hosting`, Step 4) without touching other restored state.
- **Cross-architecture binary or cache mismatch in copied directories:** Remove only regenerable caches/binaries and reinstall tools for the destination architecture; never delete restored SQLite databases, `secrets.env`, or login tokens.
- **Accidental dual-active connectors:** Stop and disable the source guest's runner immediately, verify `instrukt events status` on the destination guest alone, and clarify any duplicate message in the company channel.
