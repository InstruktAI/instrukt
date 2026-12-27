---
description: Hosting-layer lifecycle for versioned external applications inside an isolated company Linux guest — operator-controlled declaration, immutable verified release, unprivileged supervision, hybrid encrypted grant custody, scoped state, backup/restore, migration, redacted alerts, and retirement.
delivered_by: [company-guest-application-lifecycle]
---
# Company Guest Applications — Spec

## What it is

The hosting-layer application lifecycle script and schemas in `hosting/`
(`hosting/guest-app.sh`, `hosting/app-declaration.schema.json`, and
`hosting/app-package.schema.json`). An operator uses them inside an isolated
company Linux guest (`project/instrukt/design/architecture/company-hosting`) to
deploy, validate, supervise, upgrade, roll back, rotate and recover encrypted
credentials for, quiesce for migration, monitor, and retire a versioned
external application without running an agent session or adding a generic
execution engine, OAuth broker, or satellite SQLite store to the `instrukt`
binary (`project/instrukt/design/architecture/homes`).

External application packages own their business logic, external API adapters,
and state semantics. The hosting layer owns operator-controlled release
admission, process isolation, exclusive locking, encrypted credential custody
and delivery, bounded standing records, and redacted operator alerts.

## Canonical fields

### Ownership and filesystem layout

| Surface | Owner | Placement and backup coverage |
| --- | --- | --- |
| Company declaration and non-secret app config | Company repository (reviewed deployment request) | `<company-home>/apps/<app>/app.json` and declared relative `config_file`; tracked in git, never auto-executed on git pull. |
| Exclusive run lock | Hosting layer | `<company-home>/.instrukt/app-<app>.lock` (top-level `*.lock` so `instrukt backup restore` live-home lock discovery sees it automatically; excluded from backup archives; inode kept stable while installed). |
| Encrypted credential slots | Hosting layer (dual-recipient `age` ciphertext) | `<company-home>/.instrukt/apps/<app>/credentials/<slot>.age` (`0600`); included in `instrukt backup run` and restored by `instrukt backup restore`. |
| Scoped durable application state | External application (mediated by hosting adapter) | `<company-home>/.instrukt/apps/<app>/state/`; included in `instrukt backup run` and `restore` (SQLite files online-snapshotted and integrity-checked per `project/instrukt/spec/feature/runner/home-backup`). No symlinks or `*.lock` files inside `state/`. |
| Bounded standing record | Hosting layer | `<company-home>/.instrukt/apps/<app>/standing.json`; included in backups, holds redacted run standing and freshness threshold with zero secrets or business data. |
| Guest-local decryption custody | Operator / root on guest | `/etc/instrukt-apps/<company>/<app>/local.age.cred` (local `age` private key wrapped with `systemd-creds encrypt --with-key=host`), `local.pub`, `recovery.pub`, and `deployed.json`; outside `~/.instrukt/` and never backed up. |
| Immutable installed releases | Hosting layer (regenerable) | `/opt/instrukt-apps/<company>/<app>/releases/<version>-<sha12>/` (extracted package, frozen read-only config snapshot, and offline Python virtual environment where applicable) with atomically switched `current` and `previous` selectors; outside the company repository and outside backups. |
| Supervision units | Operator / system `systemd` | `/etc/systemd/system/instrukt-app-<company>-<app>.service` (`Type=oneshot`, `TimeoutStartSec=`, `KillMode=control-group`, `LoadCredentialEncrypted=`) and `.timer`. |

### Operator-controlled declaration and immutable package interface

- **Declaration schema (`hosting/app-declaration.schema.json`):** Declares
  `schema_version`, `app` instance slug, `package` slug, `enabled`, pinned
  `release` (`version` and 64-hex `sha256`), relative non-secret `config_file`,
  `schedule` (`on_boot_sec`, `on_unit_active_sec` or `on_calendar`,
  `timeout_sec`, `stale_after_sec`), and declared `credentials` slot names with
  renewability flags (never secret values).
- **Package archive and manifest (`hosting/app-package.schema.json`):**
  Immutable `.tar.gz` archive carrying root `app-package.json` (`schema_version`,
  `package`, `version`, `runtime`, `state_schema_version`,
  `min_rollback_state_version`, `commands`, `credentials`).
- **Supported runtimes:** `executable` (relative executable entrypoint) and
  `python-wheelhouse` (pinned `python_min`, `--require-hashes` requirements
  lockfile, bundled `wheels_dir`, and venv `entrypoint`, installed offline into
  the final immutable release path with `--no-index --only-binary=:all:`).
- **Pre-extraction admission:** Deployment requires an explicit operator
  `--sha256` matching both the declaration pin and the archive's actual SHA-256
  before extraction. Archive validation rejects absolute paths, `..` traversal,
  symlinks, hardlinks, device nodes, and FIFOs.
- **Staged validation, atomic switch, and safe rollback:** Deployment stages
  the new release without activating it, verifies package/version/credential
  alignment and state compatibility, runs the staged release's `check` command
  under the unprivileged application identity, runs `migrate` only when state
  schema advances and explicitly permitted, and atomically switches `current`
  while preserving `previous`. Any failure before activation removes the staged
  release and leaves the running release and timer untouched. Rollback verifies
  `min_rollback_state_version <= current state_schema_version`, refuses
  incompatible state downgrades, preserves rotated credentials untouched,
  re-validates the target release, and switches atomically.

### Unprivileged execution, exclusivity, and invocation contract

- Each `(company, app)` runs under a dedicated unprivileged system OS user with
  `--no-new-privs` and a scrubbed environment (`env -i`). The external
  executable never runs as the `company` user and cannot read
  `~/.instrukt/secrets.env`, company `secrets.env`, `state/instrukt.db`,
  `state/helpdesk.db`, agent CLI logins, MCP tokens, `/var/lib/systemd/credential.secret`,
  `local.age.cred`, sudo, Docker, or sibling applications.
- One exclusive Linux `flock` (`<company-home>/.instrukt/app-<app>.lock`)
  serializes scheduled timer runs, manual recovery runs, `check`, `preview`,
  `deploy`, `rollback`, credential rotation, `recover-credentials`, `quiesce`,
  and `retire`.
- The trusted hosting adapter invokes `<entrypoint> <command>` (`check`,
  `preview`, `run`, `migrate`, or `cleanup`) with explicit `INSTRUKT_APP_*`
  paths (`CONFIG_FILE`, `CREDENTIALS_DIR`, `CREDENTIAL_UPDATES_DIR`,
  `STATE_DIR`, `RESULT_FILE`, `LOCK_HELD=1`, and identity variables).
- Exit codes classify outcomes (`0` success, `10` partial/transient retryable,
  `20` configuration/validation failure, `30` authorization/credential failure,
  `40` state/migration failure, other non-zero/timeout runtime failure). The
  result file accepts only bounded schema fields (`status`, allowlisted
  `failure_class`, `retryable`, `state_schema_version`, `state_dirty`, numeric
  `metrics`).
- `check` and `preview` discard working `STATE_DIR` mutations so reconciliation
  cursors never advance, while still persisting renewable credential updates.
  `run`, `migrate`, and `cleanup` commit regular state files atomically back to
  `<company-home>/.instrukt/apps/<app>/state/` on clean exit or retryable
  partial progress (`state_dirty: true`), rejecting symlinks and lock files.

### Hybrid encrypted credential custody, rotation, and recovery

- Authoritative ciphertext is stored per slot as dual-recipient `age` files
  encrypted to both the app's guest-local public key and the company's
  off-guest escrowed recovery public key. The recovery private key is never
  stored on the guest.
- The guest-local `age` private key is wrapped off-backup with host-key
  `systemd-creds` (`local.age.cred`) and decrypted only inside the trusted
  adapter to populate ephemeral `0500`/`0400` credential files for the single
  invocation, removed unconditionally on exit.
- When an application writes a rotated grant to
  `$INSTRUKT_APP_CREDENTIAL_UPDATES_DIR/<slot>` for a slot declared
  `renewable: true`, the trusted adapter immediately re-encrypts it to both
  recipients and atomically replaces `<slot>.age` before releasing the lock,
  including when the invocation subsequently fails. Writes to non-renewable
  slots or symlinks are refused.
- Operator rotation (`credential set`) reads secrets only from `--from-file` or
  stdin (never command arguments). Disaster recovery and quiesced migration
  onto a new guest (`recover-credentials`) generate a fresh guest-local
  identity, decrypt restored `<slot>.age` files using the supplied off-guest
  recovery identity without persisting it, and re-encrypt to the new guest's
  local recipient plus recovery recipient.

### Redacted failure attention, stale-run detection, and retirement

- On invocation failure, timeout, or invalid result, the trusted adapter
  records a deduplicated redacted alert via `instrukt events alert`
  (`project/instrukt/spec/feature/runner/anomaly-notification`) keyed by
  company, app, failure class, and last successful generation, using a fixed
  summary template that never forwards raw stdout, stderr, provider payloads,
  business identifiers, or credentials.
- Host-box stale-run and missing-timer detection uses optional expected `apps`
  declarations in `hosting/fleet.schema.json` verified by
  `hosting/fleet-smoke.sh` (`project/instrukt/spec/feature/distribution/company-guests`).
- Quiesced migration disables and stops the source timer/service and verifies
  inactivity before capture so source and destination never run concurrently.
- Retirement (`retire --yes`) quiesces the application, optionally runs package
  `cleanup` while credentials remain valid to remove only positively owned
  external resources, deletes encrypted credentials, local keys, units,
  releases, lock, dedicated OS user, and state (unless retained by explicit
  option), and preserves unrelated company files, secrets, MCP logins, and
  other applications.

## Use cases

### UC-GA1: Deploy, validate, upgrade, and safely roll back a pinned guest application

```gherkin
Given an isolated company guest holds a reviewed application declaration and an operator-approved release archive
When the operator deploys the archive with its matching SHA-256 digest
Then the archive is verified before extraction, validated in staging under an unprivileged identity, and activated atomically
But when a candidate archive digest mismatches, contains unsafe paths, or fails staged validation
Then activation is refused, the staged release is discarded, and the running release and schedule stay unchanged
When the operator rolls back after a compatible upgrade with rotated credentials
Then the previous release is reactivated while rotated credentials remain intact
But when a rollback target does not support the current state schema version
Then rollback is refused without downgrading state
```

### UC-GA2: Run exclusively with least-privilege credentials and durable grant rotation

```gherkin
Given an installed guest application with both a non-renewable credential and a renewable offline grant
When scheduled and manual invocations overlap
Then the exclusive application lock serializes execution so only one invocation runs at a time
And the application executes under its dedicated unprivileged identity with access only to its own decrypted credential slots and scoped state
And it cannot read company secrets, Instrukt databases, host credential keys, or sibling applications
When a read-only check or preview, or a failing run, rotates the renewable grant
Then the rotated grant is immediately re-encrypted to both local and recovery recipients and preserved for subsequent runs
And read-only check and preview leave durable reconciliation state unchanged
```

### UC-GA3: Isolate two synthetic companies and recover state and credentials after restore or quiesced migration

```gherkin
Given two isolated synthetic company deployments with distinct applications, encrypted credentials, and durable state
When each company runs its application and one company's home is quiesced, backed up, and restored onto a fresh guest identity
Then neither company's application can read or modify the other company's state or credentials
And the restored guest re-encrypts the backed-up offline grants from the off-guest recovery identity, validates the pinned release, and resumes with recovered state and zero dual-active overlap
```

### UC-GA4: Alert the operator with redacted failure and stale-run notices

```gherkin
Given a guest application whose output and errors contain sensitive values and business identifiers
When the application fails repeatedly before its next successful run
Then the operator receives one deduplicated redacted alert naming the company, application, failure class, and inspection door without disclosing output, business data, or credentials
When the host box checks a running guest whose expected application is stale, missing, or disabled
Then the operator is alerted once until the application runs fresh again, while stopped and suspended guests keep their existing reporting rules
```

### UC-GA5: Retire a guest application while preserving unrelated resources

```gherkin
Given a company guest running an application alongside unrelated company configuration, secrets, MCP logins, external resources, and another application
When the operator retires the application with authorized external cleanup
Then the application is quiesced, only its positively owned external resources are cleaned up, and its encrypted credentials, local decryption key, supervision units, installed releases, and dedicated user are removed
And subsequent execution or credential access fails while unrelated external resources, company secrets, MCP logins, and the sibling application remain intact
```

## Known caveats

- Host-key `systemd-creds` protection prevents casual disclosure of encrypted
  credential files outside the guest or by the unprivileged application user; a
  fully compromised root administrator on the guest can still access unattended
  local keys without external hardware or an off-guest key service.
- Ordinary live `instrukt backup run` does not acquire application locks; take
  a quiesced backup before incompatible application state migrations or
  host-to-host cutover.
- Recording an alert via `instrukt events alert` proves local event recording;
  end-to-end delivery requires an active notification route verified under
  `project/instrukt/spec/feature/runner/anomaly-notification`.

## See Also

- [project/instrukt/spec/domain/distribution](../../domain/distribution.md)
- [project/instrukt/spec/feature/distribution/company-guests](company-guests.md)
- [project/instrukt/design/architecture/company-hosting](../../../design/architecture/company-hosting.md)
- [project/instrukt/design/architecture/homes](../../../design/architecture/homes.md)
- [project/instrukt/spec/feature/runner/home-backup](../runner/home-backup.md)
- [project/instrukt/spec/feature/runner/anomaly-notification](../runner/anomaly-notification.md)
- [ops/procedure/guest-applications](../../../../domain/ops/procedure/guest-applications.md)
