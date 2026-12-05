//! Real-binary CLI integration scenario for
//! `project/instrukt/spec/feature/runner/external-effect-intent` (`UC-EEI5`).

use std::collections::BTreeMap;
use std::io::Read as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

use age::secrecy::ExposeSecret as _;
use instrukt_core::config::GLOBAL_SCHEMA_VERSION;
use instrukt_core::fsx::LockGuard;
use instrukt_core::home::{Home, Opening};
use instrukt_core::state_db::StoreError;
use instrukt_core::state_db::rusqlite::Connection;
use instrukt_runner::effect_intent::{
    EffectIntent, EffectIntentError, EffectIntentStore, EffectKey, NewEffectIntent, Settlement,
    SettlementSource, get,
};
use jiff::Timestamp;

use crate::common::TestEnv;
use crate::fixtures::s3::FakeS3;

fn stub_service_manager(env: &mut TestEnv) -> anyhow::Result<()> {
    let dir = env.path("runtime-bin");
    for (name, body) in [
        (
            "launchctl",
            "#!/bin/sh\nif [ \"$1\" = list ]; then printf 'PID\\tStatus\\tLabel\\n'; exit 0; fi\nexit 0\n",
        ),
        (
            "systemctl",
            "#!/bin/sh\nif [ \"$1\" = --user ]; then shift; fi\ncase \"$1\" in list-units) exit 0;; is-active) exit 3;; esac\nexit 0\n",
        ),
        ("crontab", "#!/bin/sh\nexit 1\n"),
    ] {
        let file = dir.join(name);
        std::fs::write(&file, body)?;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

fn setup_minimal_home(env: &mut TestEnv) -> anyhow::Result<Home> {
    stub_service_manager(env)?;
    let home = Home::at_user_home(env.home().to_path_buf());
    std::fs::create_dir_all(home.state_dir())?;
    std::fs::write(
        home.global_config(),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  runtime: t3\nmodules:\n  history: false\n"
        ),
    )?;
    Ok(home)
}

fn normalize_home(text: &str, home: &Home) -> String {
    let db = home.effect_intents_db_file();
    let root = home.root();
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let canonical_db = canonical_root.join("state").join("effect-intents.db");
    text.replace(&canonical_db.display().to_string(), "[EFFECT_INTENTS]")
        .replace(&db.display().to_string(), "[EFFECT_INTENTS]")
        .replace(&canonical_root.display().to_string(), "[HOME]")
        .replace(&root.display().to_string(), "[HOME]")
}

fn normalize_findings(value: &serde_json::Value, home: &Home) -> anyhow::Result<Vec<String>> {
    let entries = value
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("expected findings array"))?;
    entries
        .iter()
        .map(|entry| {
            let text = entry
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("expected string finding"))?;
            Ok(normalize_home(text, home))
        })
        .collect()
}

fn decrypt_archive_contents(
    ciphertext: &[u8],
    identity: &age::x25519::Identity,
) -> anyhow::Result<BTreeMap<String, Vec<u8>>> {
    let decryptor = age::Decryptor::new(ciphertext)?;
    let age_reader = decryptor.decrypt(std::iter::once(identity as &dyn age::Identity))?;
    let zstd_reader = zstd::stream::read::Decoder::new(age_reader)?;
    let mut tar_archive = tar::Archive::new(zstd_reader);
    let mut out = BTreeMap::new();
    for entry in tar_archive.entries()? {
        let mut entry = entry?;
        let name = entry.path()?.display().to_string();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes)?;
        out.insert(name, bytes);
    }
    Ok(out)
}

fn setup_backup_home(
    env: &mut TestEnv,
    s3: &FakeS3,
) -> anyhow::Result<(Home, age::x25519::Identity, PathBuf)> {
    let identity = age::x25519::Identity::generate();
    let recipient = identity.to_public().to_string();
    let identity_file = env.path("operator-age-identity.txt");
    std::fs::write(
        &identity_file,
        format!("{}\n", identity.to_string().expose_secret()),
    )?;
    std::fs::set_permissions(&identity_file, std::fs::Permissions::from_mode(0o600))?;

    let notify_script = env.path("notify.sh");
    std::fs::write(&notify_script, "#!/bin/sh\nexit 0\n")?;
    std::fs::set_permissions(&notify_script, std::fs::Permissions::from_mode(0o700))?;

    let home = Home::at_user_home(env.home().to_path_buf());
    std::fs::create_dir_all(home.state_dir())?;
    let config_lines = [
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}"),
        "runner:".to_owned(),
        "  runtime: t3".to_owned(),
        format!("  notify: {}", notify_script.display()),
        "backup:".to_owned(),
        format!("  endpoint: {}", s3.endpoint()),
        "  region: auto".to_owned(),
        "  bucket: home-backups".to_owned(),
        "  access_key_id: ${BACKUP_ACCESS_KEY_ID}".to_owned(),
        "  secret_access_key: ${BACKUP_SECRET_ACCESS_KEY}".to_owned(),
        format!("  age_recipient: {recipient}"),
        "  keep: 5".to_owned(),
        "  prefix: hosts".to_owned(),
        String::new(),
    ];
    std::fs::write(home.global_config(), config_lines.join("\n"))?;
    std::fs::write(
        home.secrets_file(),
        "BACKUP_ACCESS_KEY_ID=AKIA_TEST\nBACKUP_SECRET_ACCESS_KEY=SECRET_TEST\n",
    )?;
    std::fs::set_permissions(home.secrets_file(), std::fs::Permissions::from_mode(0o600))?;
    Ok((home, identity, identity_file))
}

// spec: project/instrukt/spec/feature/runner/external-effect-intent UC-EEI5
#[test]
fn upgrade_boundary_schema_guards_backup_and_restore_lock_protection() {
    let probe_key = EffectKey::new("github", "owner/repo#70", "mention.reply", "probe").unwrap();

    // 1a. Newer schema (user_version = 2): `instrukt install --check --json` reports the store
    //     finding without modifying the database or creating sidecars, and non-boundary callers
    //     refuse fail-closed with typed `StoreError::Newer`.
    let mut env_newer = TestEnv::new();
    let home_newer = setup_minimal_home(&mut env_newer).unwrap();
    let newer_db = home_newer.effect_intents_db_file();
    {
        let conn = Connection::open(&newer_db).unwrap();
        conn.pragma_update(None, "user_version", 2).unwrap();
    }
    let newer_bytes_before = std::fs::read(&newer_db).unwrap();

    let check_newer = env_newer
        .run(env_newer.home(), ["install", "--check", "--json"])
        .failure();
    let report_newer: serde_json::Value =
        serde_json::from_slice(&check_newer.get_output().stdout).unwrap();
    insta::assert_json_snapshot!(
        normalize_findings(&report_newer["findings"], &home_newer).unwrap(),
        @r#"
    [
      "store: the external-effect intent store at [EFFECT_INTENTS] is at schema version 2, newer than the 1 this instrukt knows; upgrade with `curl -fsSL https://github.com/InstruktAI/instrukt/releases/latest/download/install.sh | sh`"
    ]
    "#
    );
    assert_eq!(std::fs::read(&newer_db).unwrap(), newer_bytes_before);
    assert!(
        !home_newer
            .state_dir()
            .join("effect-intents.db-wal")
            .exists()
    );
    assert!(
        !home_newer
            .state_dir()
            .join("effect-intents.db-shm")
            .exists()
    );

    assert!(matches!(
        EffectIntentStore::open(&home_newer),
        Err(EffectIntentError::Store(StoreError::Newer {
            found: 2,
            known: 1,
            ..
        }))
    ));
    assert!(matches!(
        get(&home_newer.opened(Opening::Quiet), &probe_key),
        Err(EffectIntentError::Store(StoreError::Newer {
            found: 2,
            known: 1,
            ..
        }))
    ));

    // 1b. Real V1 store paired with a non-empty hot rollback journal:
    //     `instrukt install --check --json` reports the unrecovered store without modifying
    //     either file or creating WAL/SHM sidecars, and `Opening::Quiet` `get` refuses with
    //     typed `StoreError::RollbackPending`.
    let seed_dir = tempfile::tempdir().unwrap();
    let seed_home = Home::at_user_home(seed_dir.path().to_path_buf());
    drop(EffectIntentStore::open(&seed_home).unwrap());

    let mut env_journal = TestEnv::new();
    let home_journal = setup_minimal_home(&mut env_journal).unwrap();
    let journal_db = home_journal.effect_intents_db_file();
    let journal_sidecar = home_journal.state_dir().join("effect-intents.db-journal");
    std::fs::copy(seed_home.effect_intents_db_file(), &journal_db).unwrap();
    let journal_bytes = vec![0xd9u8; 512];
    std::fs::write(&journal_sidecar, &journal_bytes).unwrap();
    let db_bytes_before = std::fs::read(&journal_db).unwrap();

    let check_journal = env_journal
        .run(env_journal.home(), ["install", "--check", "--json"])
        .failure();
    let report_journal: serde_json::Value =
        serde_json::from_slice(&check_journal.get_output().stdout).unwrap();
    insta::assert_json_snapshot!(
        normalize_findings(&report_journal["findings"], &home_journal).unwrap(),
        @r#"
    [
      "store: the external-effect intent store at [EFFECT_INTENTS] holds the rollback journal of an interrupted write; run `instrukt install` to recover it"
    ]
    "#
    );
    assert_eq!(std::fs::read(&journal_db).unwrap(), db_bytes_before);
    assert_eq!(std::fs::read(&journal_sidecar).unwrap(), journal_bytes);
    assert!(
        !home_journal
            .state_dir()
            .join("effect-intents.db-wal")
            .exists()
    );
    assert!(
        !home_journal
            .state_dir()
            .join("effect-intents.db-shm")
            .exists()
    );

    assert!(matches!(
        get(&home_journal.opened(Opening::Quiet), &probe_key),
        Err(EffectIntentError::Store(StoreError::RollbackPending { .. }))
    ));

    // 2. Symbolic link at `state/effect-intents.db`: refused fail-closed by non-boundary
    //    `EffectIntentStore::open`, `Opening::Quiet` `get`, and `instrukt install --check`.
    let mut env_symlink = TestEnv::new();
    let home_symlink = setup_minimal_home(&mut env_symlink).unwrap();
    let target_db = home_symlink.state_dir().join("other-intents.db");
    std::fs::copy(seed_home.effect_intents_db_file(), &target_db).unwrap();
    std::os::unix::fs::symlink(&target_db, home_symlink.effect_intents_db_file()).unwrap();

    assert!(matches!(
        EffectIntentStore::open(&home_symlink),
        Err(EffectIntentError::Store(StoreError::Symlink { .. }))
    ));
    assert!(matches!(
        get(&home_symlink.opened(Opening::Quiet), &probe_key),
        Err(EffectIntentError::Store(StoreError::Symlink { .. }))
    ));
    let check_symlink = env_symlink
        .run(env_symlink.home(), ["install", "--check"])
        .failure();
    let symlink_stderr = normalize_home(
        String::from_utf8_lossy(&check_symlink.get_output().stderr).trim(),
        &home_symlink,
    );
    insta::assert_snapshot!(
        symlink_stderr,
        @"instrukt: live-home upgrade failed: [EFFECT_INTENTS] is a symbolic link; link the instrukt home or state/ directory instead"
    );

    // 3. `instrukt backup run` against `FakeS3` snapshots and verifies a populated V1
    //    `state/effect-intents.db` online inside the encrypted archive.
    let mut env_backup = TestEnv::new();
    env_backup.set_env("INSTRUKT_NOW", "2030-01-06T03:00:00Z");
    let s3 = FakeS3::start().unwrap();
    let (backup_home, identity, identity_file) = setup_backup_home(&mut env_backup, &s3).unwrap();

    let t1: Timestamp = "2030-01-06T02:50:00Z".parse().unwrap();
    let t2: Timestamp = "2030-01-06T02:51:00Z".parse().unwrap();
    let backed_up_key =
        EffectKey::new("github", "owner/repo#71", "mention.refusal", "actor:bob").unwrap();
    let backed_up_intent = NewEffectIntent::new(
        backed_up_key.clone(),
        "<!-- instrukt:refusal:bob -->",
        "github:issue:owner/repo#71:comments",
    )
    .unwrap()
    .with_scope_key("repo:owner/repo")
    .unwrap();
    {
        let mut store = EffectIntentStore::open(&backup_home).unwrap();
        store.begin(&backed_up_intent, t1).unwrap();
        store
            .settle(
                &backed_up_key,
                &Settlement::direct(Some("gh-comment-710"), None).unwrap(),
                t2,
            )
            .unwrap();
    }

    env_backup
        .run(env_backup.home(), ["backup", "run"])
        .success();

    let mid = std::fs::read_to_string(backup_home.machine_id_file())
        .unwrap()
        .trim()
        .to_owned();
    let expected_key = format!("hosts/{mid}/instrukt-home.20300106T030000Z.tar.zst.age");
    let keys = s3.keys();
    assert!(keys.contains(&expected_key), "{keys:?}");
    let ciphertext = s3.get_bytes(&expected_key).unwrap();
    let entries = decrypt_archive_contents(&ciphertext, &identity).unwrap();
    let archived_db_bytes = entries
        .get("state/effect-intents.db")
        .expect("backup archive must include state/effect-intents.db");
    let extract_dir = tempfile::tempdir().unwrap();
    let extracted_home = Home::at_user_home(extract_dir.path().to_path_buf());
    std::fs::create_dir_all(extracted_home.state_dir()).unwrap();
    std::fs::write(extracted_home.effect_intents_db_file(), archived_db_bytes).unwrap();
    let restored_intent = get(&extracted_home, &backed_up_key)
        .unwrap()
        .expect("archived store must preserve seeded settled intent");
    match restored_intent {
        EffectIntent::Settled(settled) => {
            assert_eq!(settled.source, SettlementSource::Direct);
            assert_eq!(settled.external_id.as_deref(), Some("gh-comment-710"));
            assert_eq!(settled.settled_at, t2);
        }
        other => panic!("expected Settled intent in archive, got {other:?}"),
    }

    // 4. Live-home `instrukt backup restore --yes` while `state/effect-intents.lock` is held
    //    refuses before modifying the live home, naming the busy lock.
    let live_secrets = std::fs::read_to_string(backup_home.secrets_file()).unwrap();
    let mutated_secrets = format!("{live_secrets}LIVE_MARKER=untouched\n");
    std::fs::write(backup_home.secrets_file(), &mutated_secrets).unwrap();
    {
        let _held = LockGuard::try_acquire(&backup_home.effect_intents_lock_file())
            .unwrap()
            .expect("effect-intents.lock must be acquirable before restore");
        let busy = env_backup
            .run(
                env_backup.home(),
                [
                    "backup",
                    "restore",
                    "--identity",
                    identity_file.to_str().unwrap(),
                    "--yes",
                ],
            )
            .failure();
        let busy_stderr = normalize_home(
            String::from_utf8_lossy(&busy.get_output().stderr).trim(),
            &backup_home,
        );
        insta::assert_snapshot!(
            busy_stderr,
            @"
        instrukt: clock overridden to 2030-01-06T03:00:00Z
        instrukt: cannot restore into live instrukt home while [HOME]/state/effect-intents.lock is held; stop instrukt services first, or pass `--into <dir>` to extract beside the live home for inspection or selective recovery
        "
        );
    }
    assert_eq!(
        std::fs::read_to_string(backup_home.secrets_file()).unwrap(),
        mutated_secrets
    );

    // Removing the lock file and running a live-home restore succeeds and re-creates
    // `state/effect-intents.lock` from `FIXED_STATE_LOCKS` even when absent beforehand.
    std::fs::remove_file(backup_home.effect_intents_lock_file()).unwrap();
    env_backup
        .run(
            env_backup.home(),
            [
                "backup",
                "restore",
                "--identity",
                identity_file.to_str().unwrap(),
                "--yes",
            ],
        )
        .success();
    assert!(backup_home.effect_intents_lock_file().exists());
    assert_eq!(
        std::fs::read_to_string(backup_home.secrets_file()).unwrap(),
        live_secrets
    );
}
