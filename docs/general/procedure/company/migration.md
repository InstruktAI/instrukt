---
description: 'Migrate or split off a company Linux guest between host boxes.'
activation_trigger: 'Moving or splitting off a company guest to another host box.'
visibility: public
---

# Company Migration — Procedure

## Required reads

- [general/policy/onboarding](../../policy/onboarding.md)

## Goal

Move one hosted company cleanly from a source host box to a destination host box (for example from an operator's trial Mac Mini to a company owner's Mac Mini or a cloud host box) with its `instrukt` state, conversations, runtime threads, and provider logins intact, and without two guests ever answering the company's channels at once.

## Preconditions

- Source company guest is running (or its host storage is readable) and operator access is available on both the source and destination host boxes.
- The destination host box is ready to host an isolated Linux guest under `general/procedure/company/hosting`.
- Every secret, backup encryption key, and passkey moves only through owner-only storage or private secret entry (`general/policy/onboarding`) — never through chat or committed files.

## Steps

1. **Choose the transfer mode.**
   - **Default (always safe, works across `arm64` <-> `x86_64` and across Lima/OrbStack/Incus):** Provision a fresh Linux guest on the destination host box (`general/procedure/company/hosting`, Steps 1–3 and base tool installation of Step 4) and transfer the three portable state roots below.
   - **Same-architecture, same-backend clone (optional shortcut):** Only when both host boxes share the same CPU architecture and guest backend (such as Apple Silicon Mac Mini -> Apple Silicon Mac Mini on Lima, or Incus -> Incus on matching arch), you may export/import the guest image directly, then jump straight to Steps 5–6 to verify cutover and remote links. Always verify git cleanliness in Step 2 first.

2. **Pre-flight the source guest before stopping anything.**
   - Inspect every git repository inside the source guest (`~/.instrukt/companies/<key>/` and every checkout under `projects/`): commit and push any wanted local work, or confirm with the owner what uncommitted state can be discarded, because state-bundle migration re-clones repositories from remotes.
   - Record the company's repository remote URLs and any project repository remote URLs needed on the destination guest.
   - Confirm offsite backup credentials and the age identity key are available if using `instrukt backup run` / `instrukt backup restore`.

3. **Prepare the destination guest (kept stopped from connectors).**
   - Provision the fresh Linux guest for `<key>` on the destination host box using `general/procedure/company/hosting` (Steps 1–3 plus installing Docker, `instrukt`, the runtime, and agent CLIs — do **not** start `instrukt run` or connect messaging yet so the source and destination never run concurrently).

4. **Freeze the source guest and transfer the three portable state roots.**
   - Inside the source guest, run `instrukt backup run` (or stop the runner and capture an offline consistent copy if offsite backup is not configured) so `~/.instrukt/` — `instrukt.yaml`, `agents.yaml`, `secrets.env`, `state/instrukt.db`, optional `state/history.db`, and company home local state — is snapshotted consistently.
   - Stop the source guest's `instrukt` runner and agent runtime service cleanly so no new turns, SQLite writes, or Slack/connector replies occur during copy. Do **not** delete the source guest yet; keep it stopped as the rollback point.
   - Transfer the three state roots to the destination guest over an encrypted channel (offsite encrypted backup for `~/.instrukt/`; encrypted transfer such as `scp`/`rsync` over Tailscale SSH for the runtime and login directories), preserving owner-only permissions (`0700`/`0600`):
     1. **`~/.instrukt/`** — restore with `instrukt backup restore` (verified SQLite integrity on every restored database).
     2. **Runtime data directory** (for example `~/.t3/userdata`, carrying projects, threads, and server keys).
     3. **Provider CLI login directories** (for example `~/.claude`, `~/.codex`, carrying the company's BYOS logins).

5. **Converge the destination guest and cut over.**
   - Re-clone the company repository into `~/.instrukt/companies/<key>/` (and any repositories under `projects/`), keeping gitignored local files (`company.yaml`, `secrets.env`, `.instrukt/`) intact from the restore.
   - Adopt and sync doctrine repositories (`instrukt sync`), run `instrukt install`, and confirm `instrukt install --check` and `instrukt config validate --company <key>` report zero findings.
   - Start the runtime and `instrukt` runner on the destination guest while the source guest remains stopped.
   - Verify `instrukt events status` shows every company connector connected and healthy.
   - Re-link the operator's remote runtime UI to the destination guest (and verify any technical company owner's direct link if used).

6. **Prove live operation, then retire the source guest.**
   - Prove at least one live company interaction on the destination guest (connector answer + tool call under a member's own login, and one check that prior thread history is visible in the runtime UI).
   - Confirm offsite `instrukt backup run` succeeds from the destination guest.
   - Only after live proof succeeds, remove the stopped source guest from the old host box and prune its stale remote link (`general/policy/shared-machine-resources`).

## Outputs

- The company guest running live on the destination host box with restored `instrukt` state, runtime threads, and provider logins; zero duplicate replies during cutover; live proof confirmed; and the old source guest retired.

## Recovery

- **Destination fails validation or connector admission before cutover:** Leave the destination stopped, fix the reported prerequisite, or start the untouched source guest again to resume service immediately with zero data loss.
- **Restored provider login rejected after move:** Re-sign that provider CLI in once inside the destination guest using the company's account (`general/procedure/company/hosting`, Step 4) without touching other restored state.
- **Cross-architecture binary or cache mismatch in copied directories:** Remove only regenerable caches/binaries and reinstall the tools for the destination architecture; never delete restored SQLite databases, `secrets.env`, or login tokens.
- **Accidental dual-active connectors:** Stop the source guest's runner immediately, verify `instrukt events status` on the destination guest alone, and check the company channel for any duplicate message that needs clarification.
