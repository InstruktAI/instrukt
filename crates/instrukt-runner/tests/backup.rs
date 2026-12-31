//! Integration tests for `instrukt_runner::backup` against the shared
//! loopback `instrukt_test_support::s3::FakeS3` server.

use std::io::Write as _;
use std::num::NonZeroU32;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

use age::secrecy::ExposeSecret as _;
use instrukt_core::config::{
    AgeRecipient, BackupConfig, BackupTime, Env, GLOBAL_SCHEMA_VERSION, SecretValue,
};
use instrukt_core::fsx::{self, LockGuard};
use instrukt_core::home::Home;
use instrukt_core::machine::{MachineId, machine_id};
use instrukt_runner::backup::{
    BackupError, BackupOutcome, BackupState, IdentityInput, RestoreOptions, S3Storage,
    TransferThresholds, restore, run,
};
use instrukt_runner::installation::MigrationSources;
use instrukt_test_support::s3::FakeS3;
use jiff::Timestamp;

type TestResult<T> = Result<T, Box<dyn std::error::Error>>;

fn backup_config(
    s3: &FakeS3,
    recipient: AgeRecipient,
    prefix: Option<&str>,
    keep: u32,
) -> TestResult<BackupConfig> {
    Ok(BackupConfig {
        endpoint: url::Url::parse(s3.endpoint())?,
        region: "auto".into(),
        bucket: "test-bucket".into(),
        access_key_id: SecretValue::new("AKIA_MOCK_KEY".into()),
        secret_access_key: SecretValue::new("SECRET_MOCK_VAL".into()),
        age_recipient: recipient,
        prefix: prefix.map(str::to_owned),
        keep: NonZeroU32::new(keep).ok_or("keep must be non-zero")?,
        time: BackupTime::default(),
    })
}

fn configure_home_backup(
    home: &Home,
    s3: &FakeS3,
    recipient: &AgeRecipient,
    notify: Option<&std::path::Path>,
    access_key: &str,
    secret_key: &str,
) -> TestResult<()> {
    fsx::create_dir_all(home.root())?;
    let mut lines = vec![format!("schema_version: {GLOBAL_SCHEMA_VERSION}")];
    if let Some(notify_log) = notify {
        lines.push("runner:".to_owned());
        lines.push(format!(
            "  notify: 'echo \"$1\" >> {}'",
            notify_log.display()
        ));
    }
    lines.push("backup:".to_owned());
    lines.push(format!("  endpoint: {}", s3.endpoint()));
    lines.push("  region: auto".to_owned());
    lines.push("  bucket: bkt".to_owned());
    lines.push("  access_key_id: ${BACKUP_ACCESS_KEY_ID}".to_owned());
    lines.push("  secret_access_key: ${BACKUP_SECRET_ACCESS_KEY}".to_owned());
    lines.push(format!("  age_recipient: {recipient}"));
    lines.push("  keep: 4".to_owned());
    lines.push(String::new());
    fsx::write(home.global_config(), lines.join("\n"))?;
    fsx::write(
        home.secrets_file(),
        format!("BACKUP_ACCESS_KEY_ID={access_key}\nBACKUP_SECRET_ACCESS_KEY={secret_key}\n"),
    )?;
    fsx::set_permissions(home.secrets_file(), std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

fn write_identity_file(dir: &std::path::Path, identity: &age::pq::Identity) -> TestResult<PathBuf> {
    let path = dir.join("identity.txt");
    fsx::write(&path, format!("{}\n", identity.to_string().expose_secret()))?;
    fsx::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    Ok(path)
}

fn encrypt_tar_bytes(tar_bytes: &[u8], recipient: &AgeRecipient) -> TestResult<Vec<u8>> {
    let mut encrypted = Vec::new();
    let encryptor = age::Encryptor::with_recipients(std::iter::once(recipient.as_age_recipient()))
        .map_err(|err| format!("create age encryptor: {err}"))?;
    let age_writer = encryptor.wrap_output(&mut encrypted)?;
    let mut zstd_writer = zstd::stream::write::Encoder::new(age_writer, 3)?;
    zstd_writer.write_all(tar_bytes)?;
    let age_writer = zstd_writer.finish()?;
    age_writer.finish()?;
    Ok(encrypted)
}

fn read_backup_state(home: &Home) -> TestResult<BackupState> {
    let raw = std::fs::read_to_string(home.backup_state_file())?;
    Ok(serde_json::from_str(&raw)?)
}

fn staging_key(live_key: &str) -> String {
    format!("_staging/{live_key}")
}

fn validated_key(live_key: &str) -> String {
    format!("_validated/{live_key}")
}

#[test]
fn multipart_upload_and_multipart_copy_work_without_aws_chunked_headers() {
    let mock = FakeS3::start().unwrap();
    let identity = age::pq::Identity::generate();
    let cfg = backup_config(
        &mock,
        AgeRecipient::from(identity.to_public()),
        Some("hosts"),
        2,
    )
    .unwrap();
    let storage = S3Storage::with_thresholds(
        &cfg,
        TransferThresholds {
            single_upload_max: 64,
            upload_part_size: 40,
            single_copy_max: 64,
            copy_part_size: 50,
        },
    );
    let dir = fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let payload: Vec<u8> = (0..120u8).collect();
    let archive = dir.path().join("archive.tar.zst.age");
    fsx::write(&archive, &payload).unwrap();

    let live_key = "hosts/0123456789abcdef/instrukt-home.20300106T030000Z.tar.zst.age";
    let stg_key = staging_key(live_key);

    storage
        .upload_to_staging(&archive, payload.len() as u64, &stg_key)
        .unwrap();
    storage
        .verify_staging(&stg_key, payload.len() as u64)
        .unwrap();
    storage
        .promote_staging(&stg_key, live_key, payload.len() as u64)
        .unwrap();
    storage.write_validation_marker(live_key).unwrap();
    storage.delete_object(&stg_key).unwrap();

    assert!(
        mock.wire_protocol_violations().is_empty(),
        "wire protocol violations: {:?}",
        mock.wire_protocol_violations()
    );
    let st = mock.state();
    assert_eq!(st.upload_part_count, 3);
    assert_eq!(
        st.upload_part_copy_ranges,
        vec!["bytes=0-49", "bytes=50-99", "bytes=100-119"]
    );
    assert_eq!(st.objects.get(live_key).unwrap().bytes, payload);
    assert!(st.objects.contains_key(&validated_key(live_key)));
    assert!(!st.objects.contains_key(&stg_key));
}

#[test]
fn head_mismatch_and_promote_failure_report_errors_without_duplicate_delete() {
    let mock = FakeS3::start().unwrap();
    let identity = age::pq::Identity::generate();
    let cfg = backup_config(
        &mock,
        AgeRecipient::from(identity.to_public()),
        Some("hosts"),
        2,
    )
    .unwrap();
    let storage = S3Storage::new(&cfg);
    let dir = fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let archive = dir.path().join("small.tar.zst.age");
    fsx::write(&archive, b"encrypted-bytes").unwrap();

    let live = "hosts/0123456789abcdef/instrukt-home.20300106T030000Z.tar.zst.age";
    let stg = staging_key(live);

    // Head mismatch refuses without deleting staging (execute_staged_backup owns deletion).
    storage.upload_to_staging(&archive, 15, &stg).unwrap();
    mock.state().head_size_override = Some(999);
    assert!(storage.verify_staging(&stg, 15).is_err());
    assert!(mock.state().objects.contains_key(&stg));

    // Promote error refuses without deleting staging (execute_staged_backup owns deletion).
    mock.state().head_size_override = None;
    mock.state().fail_copy = true;
    assert!(storage.promote_staging(&stg, live, 15).is_err());
    assert!(mock.state().objects.contains_key(&stg));
}

#[test]
fn prune_evicts_unvalidated_before_validated_and_cleans_only_own_orphans() {
    let mock = FakeS3::start().unwrap();
    let identity = age::pq::Identity::generate();
    let cfg = backup_config(
        &mock,
        AgeRecipient::from(identity.to_public()),
        Some("hosts"),
        2,
    )
    .unwrap();
    let storage = S3Storage::new(&cfg);
    let own = MachineId::parse("0123456789abcdef").unwrap();

    let g1_val = "hosts/0123456789abcdef/instrukt-home.20300101T030000Z.tar.zst.age".to_owned();
    let g2_val = "hosts/0123456789abcdef/instrukt-home.20300102T030000Z.tar.zst.age".to_owned();
    let g3_unval = "hosts/0123456789abcdef/instrukt-home.20300103T030000Z.tar.zst.age".to_owned();
    let g4_val = "hosts/0123456789abcdef/instrukt-home.20300104T030000Z.tar.zst.age".to_owned();
    let other_gen = "hosts/fedcba9876543210/instrukt-home.20300101T030000Z.tar.zst.age".to_owned();
    let own_old_staging = staging_key(&g1_val);
    let own_fresh_staging =
        staging_key("hosts/0123456789abcdef/instrukt-home.20300106T020000Z.tar.zst.age");
    let other_old_staging = staging_key(&other_gen);

    for key in [&g1_val, &g2_val, &g3_unval, &g4_val, &other_gen] {
        mock.put_object(key, b"data".to_vec(), "2030-01-05T00:00:00Z");
    }
    for key in [&g1_val, &g2_val, &g4_val, &other_gen] {
        mock.put_object(&validated_key(key), Vec::new(), "2030-01-05T00:00:00Z");
    }
    mock.put_object(&own_old_staging, b"stale".to_vec(), "2030-01-04T00:00:00Z");
    mock.put_object(
        &own_fresh_staging,
        b"fresh".to_vec(),
        "2030-01-06T02:00:00Z",
    );
    mock.put_object(
        &other_old_staging,
        b"other".to_vec(),
        "2030-01-04T00:00:00Z",
    );
    mock.put_incomplete_upload("u-old-own-stg", &own_old_staging, "2030-01-04T00:00:00Z");
    mock.put_incomplete_upload("u-old-own-live", &g2_val, "2030-01-04T00:00:00Z");
    mock.put_incomplete_upload("u-old-other", &other_old_staging, "2030-01-04T00:00:00Z");

    let now: Timestamp = "2030-01-06T03:00:00Z".parse().unwrap();
    let report = storage
        .prune_and_clean_orphans(&own, NonZeroU32::new(2).unwrap(), now)
        .unwrap();

    // Unvalidated g3 evicted first despite newer timestamp, then oldest validated g1.
    assert_eq!(
        report.pruned_generations,
        vec![g3_unval.clone(), g1_val.clone()]
    );
    assert_eq!(report.deleted_orphans, vec![own_old_staging]);
    assert_eq!(report.aborted_uploads.len(), 2);

    let st = mock.state();
    assert!(!st.objects.contains_key(&g3_unval));
    assert!(!st.objects.contains_key(&g1_val));
    assert!(!st.objects.contains_key(&validated_key(&g1_val)));
    assert!(st.objects.contains_key(&g2_val));
    assert!(st.objects.contains_key(&g4_val));
    assert!(st.objects.contains_key(&own_fresh_staging));
    assert!(st.objects.contains_key(&other_gen));
    assert!(st.objects.contains_key(&other_old_staging));
    assert!(st.uploads.contains_key("u-old-other"));
}

#[test]
fn pre_and_post_validation_failures_update_bookkeeping_and_notify() {
    let s3 = FakeS3::start().unwrap();
    let dir = fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let home = Home::at_user_home(dir.path().to_path_buf());
    let notify_log = dir.path().join("notified.txt");
    let identity = age::pq::Identity::generate();
    let recipient = AgeRecipient::from(identity.to_public());
    configure_home_backup(
        &home,
        &s3,
        &recipient,
        Some(&notify_log),
        "AKIA_SECRET_LEAK",
        "TOP_SECRET_VALUE",
    )
    .unwrap();
    let meter = instrukt_outside::CallMeter::new();

    // Seed an existing validated generation so we confirm pre-validation
    // failures leave validated generations untouched.
    let existing_gen = "existing-validated.tar.zst.age".to_owned();
    let existing_val = validated_key(&existing_gen);
    s3.put_object(
        &existing_gen,
        b"validated-bytes".to_vec(),
        "2030-01-05T00:00:00Z",
    );
    s3.put_object(&existing_val, Vec::new(), "2030-01-05T00:00:00Z");

    // 1a. Pre-validation upload failure: attempts best-effort staging cleanup,
    // preserves no prior success, sets first_attempt_at, scrubs secrets, notifies.
    s3.state()
        .fail_put_prefixes
        .push(("_staging/".into(), 403, "AKIA_SECRET_LEAK".into()));
    let t1: Timestamp = "2030-01-06T03:00:00Z".parse().unwrap();
    let err1 = run(&home, &Env::default(), None, &meter, t1).unwrap_err();
    assert!(!err1.to_string().contains("AKIA_SECRET_LEAK"));
    {
        let guard = s3.state();
        assert!(
            guard
                .deleted_keys
                .iter()
                .any(|k| k.starts_with("_staging/")),
            "upload failure must attempt best-effort staging cleanup"
        );
        assert!(guard.objects.contains_key(&existing_gen));
        assert!(guard.objects.contains_key(&existing_val));
    }
    let state1 = read_backup_state(&home).unwrap();
    assert_eq!(state1.first_attempt_at, t1);
    assert_eq!(state1.last_outcome, BackupOutcome::Failed);
    assert!(state1.last_success_at.is_none());
    assert!(
        !state1
            .last_error
            .as_deref()
            .unwrap()
            .contains("AKIA_SECRET_LEAK")
    );

    // 1b. Pre-validation validation-marker failure: deletes the remote
    // staging object, preserves the primary error, leaves validated
    // generations untouched, and does not advance last_success_at.
    {
        let mut guard = s3.state();
        guard.fail_put_prefixes.clear();
        guard.fail_put_prefixes.push((
            "_validated/".into(),
            403,
            "validation marker refused".into(),
        ));
        guard.deleted_keys.clear();
    }
    let t1b: Timestamp = "2030-01-06T12:00:00Z".parse().unwrap();
    assert!(run(&home, &Env::default(), None, &meter, t1b).is_err());
    {
        let guard = s3.state();
        assert!(
            guard
                .deleted_keys
                .iter()
                .any(|k| k.starts_with("_staging/")),
            "validation-marker failure must delete remote staging object"
        );
        assert!(
            !guard.objects.keys().any(|k| k.starts_with("_staging/")),
            "staging object must be gone after validation-marker failure"
        );
        assert!(guard.objects.contains_key(&existing_gen));
        assert!(guard.objects.contains_key(&existing_val));
    }
    let state1b = read_backup_state(&home).unwrap();
    assert_eq!(state1b.first_attempt_at, t1);
    assert_eq!(state1b.last_outcome, BackupOutcome::Failed);
    assert!(state1b.last_success_at.is_none());

    // 2. Post-validation failure (DELETE _staging fails AFTER _validated/ written):
    // advances last_success_at + last_generation while keeping last_outcome=failed and notifying.
    {
        let mut guard = s3.state();
        guard.fail_put_prefixes.clear();
        guard.fail_delete_prefixes.push(("_staging/".into(), 500));
    }
    let t2: Timestamp = "2030-01-07T03:00:00Z".parse().unwrap();
    assert!(run(&home, &Env::default(), None, &meter, t2).is_err());
    let state2 = read_backup_state(&home).unwrap();
    assert_eq!(state2.first_attempt_at, t1);
    assert_eq!(state2.last_attempt_at, t2);
    assert_eq!(state2.last_outcome, BackupOutcome::Failed);
    assert_eq!(state2.last_success_at, Some(t2));
    assert!(state2.last_generation.is_some());

    let notified = std::fs::read_to_string(&notify_log).unwrap();
    let lines: Vec<&str> = notified.lines().collect();
    assert_eq!(lines.len(), 3);
    assert!(lines.iter().all(|line| line.starts_with("backup:failed:")));
}

#[test]
fn rejects_raw_secret_key_without_echo_and_unsupported_extension() {
    let dir = fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let home = Home::at_user_home(dir.path().to_path_buf());
    let identity = age::pq::Identity::generate();
    let recipient = AgeRecipient::from(identity.to_public());
    let s3 = FakeS3::start().unwrap();
    configure_home_backup(&home, &s3, &recipient, None, "AKIA_TEST", "SECRET_TEST").unwrap();
    let meter = instrukt_outside::CallMeter::new();

    // Unsupported extension rejected before HEAD/staging.
    let bad_ext = RestoreOptions {
        from: Some("0123456789abcdef/archive.tar.gz.age".into()),
        machine: None,
        into: Some(dir.path().join("out")),
        identity: IdentityInput::Path(dir.path().join("id.txt")),
        yes: true,
    };
    assert!(matches!(
        restore(
            &home,
            &bad_ext,
            &|_| Ok(MigrationSources::default()),
            None,
            &meter
        ),
        Err(BackupError::UnsupportedArchiveFormat { .. })
    ));

    // Raw AGE-SECRET-KEY- passed as path rejected without echoing key.
    let raw_key = "AGE-SECRET-KEY-1QQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQ";
    let raw_opts = RestoreOptions {
        from: Some("0123456789abcdef/instrukt-home.20300106T030000Z.tar.zst.age".into()),
        machine: None,
        into: Some(dir.path().join("out")),
        identity: IdentityInput::Path(PathBuf::from(raw_key)),
        yes: true,
    };
    let err = restore(
        &home,
        &raw_opts,
        &|_| Ok(MigrationSources::default()),
        None,
        &meter,
    )
    .unwrap_err();
    assert!(!err.to_string().contains(raw_key));
    assert!(matches!(err, BackupError::InvalidIdentity(_)));
}

#[test]
fn rejects_symlink_entry_traversal_and_corrupt_sqlite_without_touching_dest() {
    let dir = fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let home = Home::at_user_home(dir.path().to_path_buf());
    let identity = age::pq::Identity::generate();
    let recipient = AgeRecipient::from(identity.to_public());
    let id_file = write_identity_file(dir.path(), &identity).unwrap();
    let s3 = FakeS3::start().unwrap();
    configure_home_backup(&home, &s3, &recipient, None, "AKIA_TEST", "SECRET_TEST").unwrap();
    let meter = instrukt_outside::CallMeter::new();

    // 1. Archive containing a symlink entry.
    let mut tar_buf = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut tar_buf);
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_cksum();
        builder
            .append_link(&mut header, "evil-link", "/etc/passwd")
            .unwrap();
        builder.finish().unwrap();
    }
    let key_sym = "0123456789abcdef/instrukt-home.20300106T030000Z.tar.zst.age";
    s3.put_object(
        key_sym,
        encrypt_tar_bytes(&tar_buf, &recipient).unwrap(),
        "2030-01-06T03:00:00Z",
    );

    let dest = dir.path().join("alt-dest");
    let opts = RestoreOptions {
        from: Some(key_sym.into()),
        machine: None,
        into: Some(dest.clone()),
        identity: IdentityInput::Path(id_file.clone()),
        yes: true,
    };
    assert!(matches!(
        restore(
            &home,
            &opts,
            &|_| Ok(MigrationSources::default()),
            None,
            &meter
        ),
        Err(BackupError::UnsafeArchiveEntry { .. })
    ));
    // Aborted restore must not leave an empty destination directory behind.
    assert!(!dest.exists());

    // 2. Archive containing a corrupt SQLite database.
    let mut corrupt_tar = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut corrupt_tar);
        let data = b"not a sqlite database";
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o600);
        header.set_cksum();
        builder
            .append_data(&mut header, "state/instrukt.db", &data[..])
            .unwrap();
        builder.finish().unwrap();
    }
    let key_bad_db = "0123456789abcdef/instrukt-home.20300107T030000Z.tar.zst.age";
    s3.put_object(
        key_bad_db,
        encrypt_tar_bytes(&corrupt_tar, &recipient).unwrap(),
        "2030-01-07T03:00:00Z",
    );
    let opts_db = RestoreOptions {
        from: Some(key_bad_db.into()),
        machine: None,
        into: Some(dest.clone()),
        identity: IdentityInput::Path(id_file),
        yes: true,
    };
    assert!(matches!(
        restore(
            &home,
            &opts_db,
            &|_| Ok(MigrationSources::default()),
            None,
            &meter
        ),
        Err(BackupError::Database { .. })
    ));
    assert!(!dest.exists());
}

#[test]
fn full_round_trip_live_home_guard_and_alternate_restore() {
    let dir = fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let home = Home::at_user_home(dir.path().to_path_buf());
    fsx::create_dir_all(home.state_dir()).unwrap();
    let identity = age::pq::Identity::generate();
    let recipient = AgeRecipient::from(identity.to_public());
    let id_file = write_identity_file(dir.path(), &identity).unwrap();
    let s3 = FakeS3::start().unwrap();
    configure_home_backup(&home, &s3, &recipient, None, "AKIA_TEST", "SECRET_TEST").unwrap();
    let original_secrets = std::fs::read_to_string(home.secrets_file()).unwrap();
    let _mid = machine_id(&home).unwrap();
    let db_path = home.state_db_file();
    {
        let _db = instrukt_core::state_db::StateDb::open(&home).unwrap();
    }

    let meter = instrukt_outside::CallMeter::new();
    let now: Timestamp = "2030-01-06T03:00:00Z".parse().unwrap();
    run(&home, &Env::default(), None, &meter, now).unwrap();

    // Mutate live home after backup, including a live WAL sidecar.
    fsx::write(
        home.secrets_file(),
        format!("{original_secrets}TOKEN=mutated\n"),
    )
    .unwrap();
    let wal_path = PathBuf::from(format!("{}-wal", db_path.display()));
    fsx::write(&wal_path, b"stale-wal-bytes").unwrap();

    // 1. Symlinked alias to live home triggers live-home lock guard when writer.lock is held.
    let alias = dir.path().join("home-alias");
    fsx::symlink(home.root(), &alias).unwrap();
    {
        let _held = LockGuard::try_acquire(&home.writer_lock_file())
            .unwrap()
            .unwrap();
        let opts_alias = RestoreOptions {
            from: None,
            machine: None,
            into: Some(alias.clone()),
            identity: IdentityInput::Path(id_file.clone()),
            yes: true,
        };
        assert!(matches!(
            restore(
                &home,
                &opts_alias,
                &|_| Ok(MigrationSources::default()),
                None,
                &meter
            ),
            Err(BackupError::LiveHomeBusy { .. })
        ));
    }

    // 2. Clean live-home restore commits, removes stale WAL sidecar, and restores 0600 files.
    let opts_live = RestoreOptions {
        from: None,
        machine: None,
        into: None,
        identity: IdentityInput::Path(id_file.clone()),
        yes: true,
    };
    let report = restore(
        &home,
        &opts_live,
        &|_| Ok(MigrationSources::default()),
        None,
        &meter,
    )
    .unwrap();
    assert!(report.live_home);
    assert_eq!(report.verified_databases, 1);
    assert_eq!(
        std::fs::read_to_string(home.secrets_file()).unwrap(),
        original_secrets
    );
    assert!(!wal_path.exists());
    assert_eq!(
        std::fs::metadata(home.secrets_file())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );

    // 3. Alternate target (`--into <dir>`) restores cleanly even while writer.lock is held.
    let alt = dir.path().join("extracted");
    let _held = LockGuard::try_acquire(&home.writer_lock_file())
        .unwrap()
        .unwrap();
    let opts_alt = RestoreOptions {
        from: None,
        machine: None,
        into: Some(alt.clone()),
        identity: IdentityInput::Path(id_file.clone()),
        yes: true,
    };
    let alt_report = restore(
        &home,
        &opts_alt,
        &|_| Ok(MigrationSources::default()),
        None,
        &meter,
    )
    .unwrap();
    assert!(!alt_report.live_home);
    assert_eq!(
        std::fs::read_to_string(alt.join("secrets.env")).unwrap(),
        original_secrets
    );
    assert_eq!(
        std::fs::metadata(alt.join("secrets.env"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );

    // 4. Restoring an archive whose `secrets.env` tar entry is 0644 over a pre-existing 0644 file
    //    must still normalize the restored file to 0600.
    let mut permissive_tar = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut permissive_tar);
        let data = b"RESTORED_SECRET=value\n";
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, "secrets.env", &data[..])
            .unwrap();
        builder.finish().unwrap();
    }
    let key_644 = "0123456789abcdef/instrukt-home.20300108T030000Z.tar.zst.age";
    s3.put_object(
        key_644,
        encrypt_tar_bytes(&permissive_tar, &recipient).unwrap(),
        "2030-01-08T03:00:00Z",
    );
    let mode_dest = dir.path().join("mode-check");
    fsx::create_dir_all(&mode_dest).unwrap();
    fsx::write(mode_dest.join("secrets.env"), b"OLD=1\n").unwrap();
    fsx::set_permissions(
        mode_dest.join("secrets.env"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let opts_mode = RestoreOptions {
        from: Some(key_644.into()),
        machine: None,
        into: Some(mode_dest.clone()),
        identity: IdentityInput::Path(id_file),
        yes: true,
    };
    restore(
        &home,
        &opts_mode,
        &|_| Ok(MigrationSources::default()),
        None,
        &meter,
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(mode_dest.join("secrets.env")).unwrap(),
        "RESTORED_SECRET=value\n"
    );
    assert_eq!(
        std::fs::metadata(mode_dest.join("secrets.env"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600,
        "restore must force 0600 on secrets.env even when archive header and prior file are 0644"
    );
}

#[test]
fn classic_x25519_recipient_and_identity_backup_and_restore_round_trip() {
    let dir = fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let home = Home::at_user_home(dir.path().join("home"));
    let s3 = FakeS3::start().unwrap();
    let classic_recipient: AgeRecipient =
        "age1t7rxyev2z3rw82stdlrrepyc39nvn86l5078zqkf5uasdy86jp6svpy7pa"
            .parse()
            .unwrap();
    let classic_identity_file = dir.path().join("classic-identity.txt");
    fsx::write(
        &classic_identity_file,
        "AGE-SECRET-KEY-1GQ9778VQXMMJVE8SK7J6VT8UJ4HDQAJUVSFCWCM02D8GEWQ72PVQ2Y5J33\n",
    )
    .unwrap();
    fsx::set_permissions(
        &classic_identity_file,
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();

    configure_home_backup(
        &home,
        &s3,
        &classic_recipient,
        None,
        "AKIA_CLASSIC",
        "SECRET_CLASSIC",
    )
    .unwrap();

    let meter = instrukt_outside::CallMeter::new();
    let now: Timestamp = "2030-01-06T03:00:00Z".parse().unwrap();
    let report = run(&home, &Env::default(), None, &meter, now).unwrap();
    assert!(!report.generation.is_empty());

    let restored_dir = dir.path().join("restored-classic");
    let opts = RestoreOptions {
        from: None,
        machine: None,
        into: Some(restored_dir.clone()),
        identity: IdentityInput::Path(classic_identity_file),
        yes: true,
    };
    let restored = restore(
        &home,
        &opts,
        &|_| Ok(MigrationSources::default()),
        None,
        &meter,
    )
    .unwrap();
    assert_eq!(restored.generation, report.generation);
    assert_eq!(
        std::fs::read_to_string(restored_dir.join("secrets.env")).unwrap(),
        "BACKUP_ACCESS_KEY_ID=AKIA_CLASSIC\nBACKUP_SECRET_ACCESS_KEY=SECRET_CLASSIC\n"
    );
}
