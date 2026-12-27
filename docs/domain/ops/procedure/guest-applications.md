---
description: Deploy, validate, upgrade, roll back, rotate credentials for, migrate, and retire a versioned external application inside an isolated company Linux guest.
activation_trigger: Deploying, upgrading, rolling back, rotating credentials for, migrating, or retiring an external application in a company Linux guest.
visibility: local
---
# Company Guest Applications — Procedure

## Required reads

- [general/policy/onboarding](../../general/policy/onboarding.md)

## Goal

Operate a versioned external application inside one isolated company Linux
guest under explicit operator deployment authority — keeping the executable
unprivileged and isolated from company secrets and Instrukt state, protecting
offline grants with dual-recipient encryption and off-guest escrow, ensuring
exclusive execution across scheduled and manual runs, and preserving clean
backup/restore, quiesced migration, redacted alerting, and retirement.

## Preconditions

- The target company Linux guest is provisioned and its isolation is proven
  (`ops/procedure/hosting`), with `age`, `jq`, `flock`, and `systemd-creds`
  installed (`python3-venv` as well for Python wheelhouse packages).
- The company repository holds a reviewed `apps/<app>/app.json` declaration and
  non-secret configuration file (`hosting/app-declaration.schema.json`).
- The operator holds the release archive, its independently verified SHA-256
  digest, and the company's off-guest escrowed `age` public recovery recipient
  (with the private recovery identity permanently escrowed off the guest and
  supplied only transiently during disaster recovery or migration).
- Every secret or offline grant enters only through private stdin or `--from-file`
  channels and never appears in repositories, logs, command arguments, or chat
  (`general/policy/onboarding`).

## Steps

1. **Initialize guest-local credential custody (once per application per guest).**
   - Ensure the guest has a host credential secret (`sudo systemd-creds setup`).
   - Run `sudo hosting/guest-app.sh init-custody --company <slug> --app <app> --recovery-recipient <age1...>` inside the guest.
   - Confirm creation of the dedicated unprivileged OS user, the pre-created
     exclusive lock at `~/.instrukt/companies/<slug>/.instrukt/app-<app>.lock`,
     and `/etc/instrukt-apps/<slug>/<app>/local.age.cred`.

2. **Provision or rotate encrypted credentials.**
   - Deliver each declared slot through a temporary owner-only file or stdin:
     `sudo hosting/guest-app.sh credential set --company <slug> --app <app> --slot <slot> --from-file <staging-file>`
     and immediately remove `<staging-file>`.
   - Verify slots appear via `hosting/guest-app.sh credential list --company <slug> --app <app>` without printing values.

3. **Deploy or upgrade a pinned release.**
   - Inspect `apps/<app>/app.json` in the company checkout and confirm the
     intended `version` and `sha256` match the independently obtained archive.
   - Run `sudo hosting/guest-app.sh deploy --company <slug> --app <app> --archive <path> --sha256 <64-hex>`
     (add `--allow-migrate` only after capturing a quiesced verified backup
     when advancing `state_schema_version`).
   - Confirm staged validation (`check`) passes, `current` switches atomically,
     and the system `instrukt-app-<slug>-<app>.timer` is enabled and active.
   <!-- planned:guest-app-privileged-steps-on-root-owned-paths -->
   - After updating the `hosting/` scripts, run `deploy` again with the same
     archive: the service runs the copy of the manager this step installs.
   <!-- /planned:guest-app-privileged-steps-on-root-owned-paths -->
   - Register the expected application (`name`, `maxAgeSeconds`) under the
     guest's `apps` array in the host fleet manifest (`hosting/fleet.schema.json`)
     so host-box `hosting/fleet-smoke.sh` monitors freshness and timer presence.

4. **Run manual validation, preview, or recovery.**
   - Validate without advancing cursors:
     `sudo hosting/guest-app.sh check --company <slug> --app <app>`
   - Preview without business mutations:
     `sudo hosting/guest-app.sh preview --company <slug> --app <app>`
   - Trigger an exclusive manual recovery run:
     `sudo hosting/guest-app.sh run --company <slug> --app <app> --manual`
   - Inspect bounded redacted standing:
     `hosting/guest-app.sh status --company <slug> --app <app> --json`

5. **Roll back an upgrade safely.**
   - Run `sudo hosting/guest-app.sh rollback --company <slug> --app <app>`
     (or `--to <version>-<sha12>`).
   - Confirm compatibility verification passes, rotated credentials remain
     untouched, `check` passes, and the timer resumes.

6. **Recover on a rebuilt guest or perform a quiesced migration.**
   - On the source guest before migration capture (`ops/procedure/migration`):
     run `sudo hosting/guest-app.sh quiesce --company <slug> --app <app>` and
     verify the timer and service are stopped and disabled so source and
     destination never run concurrently.
   - On the destination or rebuilt guest after `instrukt backup restore` and
     git checkout reconstruction:
     1. Stream the escrowed private recovery identity transiently over the
        private operator channel (`--recovery-identity -` via stdin; `guest-app.sh`
        holds it only inside an owner-only ephemeral recovery directory erased
        on exit and never stores it permanently on the guest) to re-wrap
        restored encrypted credentials onto the new guest's host key:
        `sudo hosting/guest-app.sh recover-credentials --company <slug> --app <app> --recovery-identity - --recovery-recipient <age1...>`
     2. Re-deploy the pinned release archive (`Step 3`).
     3. Verify `check`, run one bounded manual reconciliation, confirm
        `standing.json` is fresh, and update the host fleet manifest.

7. **Retire an application cleanly.**
   - Preview external cleanup first where supported, confirm explicit operator
     authorization for destructive cleanup, and remove the application from the
     host fleet manifest `apps` list.
   - Run `sudo hosting/guest-app.sh retire --company <slug> --app <app> --cleanup-external --yes`
     (omit `--cleanup-external` when no external resource removal is authorized;
     add `--keep-state` when retention policy requires preserving local state).
   - Revoke the application's dedicated external credentials at the provider
     and confirm denied access, while verifying unrelated company configuration,
     secrets, MCP logins, external resources, and sibling applications remain
     intact (`ops/procedure/suspend-and-offboard`).

## Outputs

- Verified deployment, standing report, recovered credential custody, quiesced
  cutover, or completed retirement with unrelated company resources preserved.

## Recovery

- **Staged validation or digest check fails during deploy:** The previous
  release, schedule, and `standing.json` remain active and untouched. Read the
  redacted refusal message returned directly by `deploy` on stderr (staged
  failures do not overwrite the active release's `standing.json`), fix the
  archive, configuration, or credentials, and re-run `deploy`.
- **Rollback refused for incompatible state schema:** Restore the pre-migration
  quiesced backup onto a stopped home before rolling back the executable, or
  fix forward with a compatible release.
- **Renewable OAuth grant revoked or lost mid-rotation:** Quiesce if needed,
  re-authorize through the application's administrative helper, load the new
  grant via `credential set`, run `check`, and re-enable the timer.
- **Redacted failure or stale-run alert fires:** Check `status --json` and
  service logs inside the guest, confirm the notification route is delivering
  end-to-end, remediate the named failure class, and confirm a fresh
  successful run clears the episode.

## See Also

- [ops/procedure/hosting](hosting.md)
- [ops/procedure/migration](migration.md)
- [ops/procedure/suspend-and-offboard](suspend-and-offboard.md)
- [ops/procedure/fleet-operations](fleet-operations.md)
