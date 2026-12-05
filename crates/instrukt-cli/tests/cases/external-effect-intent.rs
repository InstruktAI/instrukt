//! Real-binary CLI integration scenarios for
//! `project/instrukt/spec/feature/runner/external-effect-intent`
//! (`UC-EEI5`, `UC-EEI8`, `UC-EEI9`, `UC-EEI10`).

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
    EffectIntent, EffectIntentError, EffectIntentStore, EffectKey, NewEffectIntent, SettledIntent,
    Settlement, get,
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

fn seed_v1_store_file() -> anyhow::Result<(tempfile::TempDir, PathBuf)> {
    let dir = tempfile::tempdir()?;
    let seed_home = Home::at_user_home(dir.path().to_path_buf());
    drop(EffectIntentStore::open(&seed_home)?);
    let path = seed_home.effect_intents_db_file();
    Ok((dir, path))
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
fn upgrade_boundary_and_callers_refuse_newer_schema_without_modifying_store() {
    let probe_key = EffectKey::new("github", "owner/repo#70", "mention.reply", "probe").unwrap();
    let mut env = TestEnv::new();
    let home = setup_minimal_home(&mut env).unwrap();
    let db_path = home.effect_intents_db_file();
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.pragma_update(None, "user_version", 2).unwrap();
    }
    let bytes_before = std::fs::read(&db_path).unwrap();

    let check = env
        .run(env.home(), ["install", "--check", "--json"])
        .failure();
    let report: serde_json::Value = serde_json::from_slice(&check.get_output().stdout).unwrap();
    insta::assert_json_snapshot!(
        normalize_findings(&report["findings"], &home).unwrap(),
        @r#"
    [
      "store: the external-effect intent store at [EFFECT_INTENTS] is at schema version 2, newer than the 1 this instrukt knows; upgrade with `curl -fsSL https://github.com/InstruktAI/instrukt/releases/latest/download/install.sh | sh`"
    ]
    "#
    );
    assert_eq!(std::fs::read(&db_path).unwrap(), bytes_before);
    assert!(!home.state_dir().join("effect-intents.db-wal").exists());
    assert!(!home.state_dir().join("effect-intents.db-shm").exists());

    assert!(matches!(
        EffectIntentStore::open(&home),
        Err(EffectIntentError::Store(StoreError::Newer {
            found: 2,
            known: 1,
            ..
        }))
    ));
    assert!(matches!(
        get(&home.opened(Opening::Quiet), &probe_key),
        Err(EffectIntentError::Store(StoreError::Newer {
            found: 2,
            known: 1,
            ..
        }))
    ));
}

// spec: project/instrukt/spec/feature/runner/external-effect-intent UC-EEI8
#[test]
fn upgrade_boundary_and_quiet_reads_refuse_interrupted_rollback_journal() {
    let probe_key = EffectKey::new("github", "owner/repo#70", "mention.reply", "probe").unwrap();
    let (_seed_dir, seed_db) = seed_v1_store_file().unwrap();

    let mut env = TestEnv::new();
    let home = setup_minimal_home(&mut env).unwrap();
    let db_path = home.effect_intents_db_file();
    let journal_sidecar = home.state_dir().join("effect-intents.db-journal");
    std::fs::copy(&seed_db, &db_path).unwrap();
    let journal_bytes = vec![0xd9u8; 512];
    std::fs::write(&journal_sidecar, &journal_bytes).unwrap();
    let db_bytes_before = std::fs::read(&db_path).unwrap();

    let check = env
        .run(env.home(), ["install", "--check", "--json"])
        .failure();
    let report: serde_json::Value = serde_json::from_slice(&check.get_output().stdout).unwrap();
    insta::assert_json_snapshot!(
        normalize_findings(&report["findings"], &home).unwrap(),
        @r#"
    [
      "store: the external-effect intent store at [EFFECT_INTENTS] holds the rollback journal of an interrupted write; run `instrukt install` to recover it"
    ]
    "#
    );
    assert_eq!(std::fs::read(&db_path).unwrap(), db_bytes_before);
    assert_eq!(std::fs::read(&journal_sidecar).unwrap(), journal_bytes);
    assert!(!home.state_dir().join("effect-intents.db-wal").exists());
    assert!(!home.state_dir().join("effect-intents.db-shm").exists());

    assert!(matches!(
        get(&home.opened(Opening::Quiet), &probe_key),
        Err(EffectIntentError::Store(StoreError::RollbackPending { .. }))
    ));
}

// spec: project/instrukt/spec/feature/runner/external-effect-intent UC-EEI9
#[test]
fn upgrade_boundary_and_callers_refuse_symlink_at_store_path() {
    let probe_key = EffectKey::new("github", "owner/repo#70", "mention.reply", "probe").unwrap();
    let (_seed_dir, seed_db) = seed_v1_store_file().unwrap();

    let mut env = TestEnv::new();
    let home = setup_minimal_home(&mut env).unwrap();
    let target_db = home.state_dir().join("other-intents.db");
    std::fs::copy(&seed_db, &target_db).unwrap();
    let target_bytes_before = std::fs::read(&target_db).unwrap();
    std::os::unix::fs::symlink(&target_db, home.effect_intents_db_file()).unwrap();

    assert!(matches!(
        EffectIntentStore::open(&home),
        Err(EffectIntentError::Store(StoreError::Symlink { .. }))
    ));
    assert!(matches!(
        get(&home.opened(Opening::Quiet), &probe_key),
        Err(EffectIntentError::Store(StoreError::Symlink { .. }))
    ));
    let check = env.run(env.home(), ["install", "--check"]).failure();
    let stderr = normalize_home(
        String::from_utf8_lossy(&check.get_output().stderr).trim(),
        &home,
    );
    insta::assert_snapshot!(
        stderr,
        @"instrukt: live-home upgrade failed: [EFFECT_INTENTS] is a symbolic link; link the instrukt home or state/ directory instead"
    );
    assert_eq!(std::fs::read(&target_db).unwrap(), target_bytes_before);
}

// spec: project/instrukt/spec/feature/runner/external-effect-intent UC-EEI10
#[test]
fn home_backup_snapshots_store_and_live_restore_refuses_while_lock_held() {
    let mut env = TestEnv::new();
    env.set_env("INSTRUKT_NOW", "2030-01-06T03:00:00Z");
    let s3 = FakeS3::start().unwrap();
    let (home, identity, identity_file) = setup_backup_home(&mut env, &s3).unwrap();

    let t1: Timestamp = "2030-01-06T02:50:00Z".parse().unwrap();
    let t2: Timestamp = "2030-01-06T02:51:00Z".parse().unwrap();
    let t3: Timestamp = "2030-01-06T02:55:00Z".parse().unwrap();
    let backed_up_key =
        EffectKey::new("github", "owner/repo#71", "mention.refusal", "actor:bob").unwrap();
    let backed_up_intent = NewEffectIntent::new(
        backed_up_key.clone(),
        "<!-- instrukt:refusal:bob -->",
        "github:issue:owner/repo#71:comments",
    )
    .unwrap()
    .with_scope_key("repo:owner/repo")
    .unwrap()
    .with_metadata("{\"issue\":71}")
    .unwrap();
    let backed_up_settlement =
        Settlement::direct(Some("gh-comment-710"), Some("{\"comment_id\":710}")).unwrap();
    let distinct_settlement = Settlement::direct(Some("gh-comment-799"), None).unwrap();
    let expected_settled = SettledIntent {
        key: backed_up_intent.key().clone(),
        reconciliation_marker: backed_up_intent.reconciliation_marker().to_owned(),
        target_surface: backed_up_intent.target_surface().to_owned(),
        scope_key: backed_up_intent.scope_key().map(str::to_owned),
        metadata: backed_up_intent.metadata().map(str::to_owned),
        attempt_count: 1,
        created_at: t1,
        last_attempt_at: t1,
        source: backed_up_settlement.source(),
        external_id: backed_up_settlement.external_id().map(str::to_owned),
        receipt_metadata: backed_up_settlement.receipt_metadata().map(str::to_owned),
        settled_at: t2,
    };
    let seeded_settled = {
        let mut store = EffectIntentStore::open(&home).unwrap();
        store.begin(&backed_up_intent, t1).unwrap();
        store
            .settle(&backed_up_key, &backed_up_settlement, t2)
            .unwrap()
    };
    assert_eq!(seeded_settled, expected_settled);
    assert_ne!(
        seeded_settled.external_id.as_deref(),
        distinct_settlement.external_id()
    );

    env.run(env.home(), ["backup", "run"]).success();

    let mid = std::fs::read_to_string(home.machine_id_file())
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
    let archived_intent = get(&extracted_home, &backed_up_key).unwrap();
    assert_eq!(
        archived_intent,
        Some(EffectIntent::Settled(expected_settled.clone()))
    );
    let archived_settled = archived_intent.unwrap();
    let archived_settled = archived_settled.as_settled().unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(archived_settled.metadata.as_deref().unwrap())
            .unwrap(),
        serde_json::json!({ "issue": 71 })
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(
            archived_settled.receipt_metadata.as_deref().unwrap()
        )
        .unwrap(),
        serde_json::json!({ "comment_id": 710 })
    );

    // Mutate live home after backup so busy-lock refusal and subsequent restore are both
    // directly observable in live state.
    let extra_key =
        EffectKey::new("github", "owner/repo#71", "mention.reply", "post-backup").unwrap();
    let extra_intent = NewEffectIntent::new(
        extra_key.clone(),
        "<!-- instrukt:reply:post-backup -->",
        "github:issue:owner/repo#71:timeline",
    )
    .unwrap();
    assert_ne!(
        expected_settled.reconciliation_marker,
        extra_intent.reconciliation_marker()
    );
    assert_ne!(
        expected_settled.target_surface,
        extra_intent.target_surface()
    );
    {
        let mut store = EffectIntentStore::open(&home).unwrap();
        store.begin(&extra_intent, t3).unwrap();
    }
    let live_secrets_bytes = std::fs::read(home.secrets_file()).unwrap();
    let mut mutated_secrets_bytes = live_secrets_bytes.clone();
    mutated_secrets_bytes.extend_from_slice(b"LIVE_MARKER=untouched\n");
    std::fs::write(home.secrets_file(), &mutated_secrets_bytes).unwrap();

    // Holding `state/effect-intents.lock` causes live-home restore to refuse before mutating.
    {
        let _held = LockGuard::try_acquire(&home.effect_intents_lock_file())
            .unwrap()
            .expect("effect-intents.lock must be acquirable before restore");
        let busy = env
            .run(
                env.home(),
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
            &home,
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
        std::fs::read(home.secrets_file()).unwrap(),
        mutated_secrets_bytes
    );
    assert!(get(&home, &extra_key).unwrap().is_some());

    // Removing the lock file and running live-home restore succeeds, re-creates
    // `state/effect-intents.lock` from `FIXED_STATE_LOCKS`, and restores the archived store.
    std::fs::remove_file(home.effect_intents_lock_file()).unwrap();
    env.run(
        env.home(),
        [
            "backup",
            "restore",
            "--identity",
            identity_file.to_str().unwrap(),
            "--yes",
        ],
    )
    .success();
    assert!(home.effect_intents_lock_file().exists());
    assert_eq!(
        std::fs::read(home.secrets_file()).unwrap(),
        live_secrets_bytes
    );
    assert_eq!(get(&home, &extra_key).unwrap(), None);
    assert_eq!(
        get(&home, &backed_up_key).unwrap(),
        Some(EffectIntent::Settled(expected_settled))
    );
}
