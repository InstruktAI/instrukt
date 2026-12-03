//! History is exercised against fixture source stores in temporary homes.
#![allow(clippy::unwrap_used, reason = "isolated CLI fixtures")]

use crate::common;
use crate::fixtures::history as fixture;
use common::TestEnv;
use serde_json::Value;
use std::time::Duration;

/// Removes the history store and its sidecars, so the next history operation
/// creates it.
fn remove_history_store(env: &TestEnv) {
    for name in ["history.db", "history.db-wal", "history.db-shm"] {
        let file = env.instrukt_home().join("state").join(name);
        if file.exists() {
            std::fs::remove_file(file).unwrap();
        }
    }
}

/// How many conversations one explicit extraction loaded.
fn extraction(env: &TestEnv) -> Value {
    let out = env
        .run(env.home(), ["history", "extract", "--json"])
        .success();
    let mut report: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let receipt = report["receipt"].as_str().unwrap().to_owned();
    common::wait_until("requested cold extraction", Duration::from_secs(30), || {
        if report["state"] == "completed" {
            return true;
        }
        assert_eq!(report["state"], "pending", "{report}");
        let result = env
            .run(env.home(), ["history", "extraction", &receipt, "--json"])
            .success();
        report = serde_json::from_slice(&result.get_output().stdout).unwrap();
        report["state"] == "completed"
    });
    report
}

fn extracted(env: &TestEnv) -> u64 {
    extraction(env)["loaded"].as_u64().unwrap()
}

fn search(env: &TestEnv, query: &str) -> Value {
    let out = env.run(env.home(), ["history", "search", query, "--json"]);
    let out = out.success();
    serde_json::from_slice(&out.get_output().stdout).unwrap()
}

// Required schema-2 golden fixture for evidence-based selection migration (TQ-11).
#[test]
fn dialogue_selection_preserves_imported_and_unknown_history_while_pruning_proven_a2a() {
    use instrukt_core::state_db::rusqlite::Connection;
    let env = TestEnv::new();
    let source = fixture::T3Store::new(&env);
    source.remove_threads();
    let path = env.instrukt_home().join("state/history.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute_batch(include_str!(
        "../fixtures/history-before-dialogue-selection.sql"
    ))
    .unwrap();
    drop(db);
    // Before `instrukt install`, behind schema refuses locally with the
    // sanitized `instrukt install` door and writes no receipt or sidecar (L2).
    let search_failures = || -> Value {
        let out = env
            .run(
                env.home(),
                ["history", "search", "Humangoldtoken", "--json"],
            )
            .failure();
        serde_json::from_slice::<Value>(&out.get_output().stdout).unwrap()["failures"].clone()
    };
    let fail_err = |args: &[&str]| {
        String::from_utf8_lossy(&env.run(env.home(), args).failure().get_output().stderr)
            .into_owned()
    };
    insta::assert_json_snapshot!(search_failures(), @r#"
    [
      {
        "computer": "aaaaaaaaaaaaaaaa",
        "operation": "local_search",
        "detail": "history storage was left behind by an earlier instrukt; run `instrukt install` to back it up and migrate it"
      }
    ]
    "#);
    insta::assert_snapshot!(fail_err(&["history", "show", "t3:former-source", "coached-alias"]), @"instrukt: history storage was left behind by an earlier instrukt; run `instrukt install` to back it up and migrate it");
    insta::assert_snapshot!(fail_err(&["history", "extract"]), @"instrukt: history storage was left behind by an earlier instrukt; run `instrukt install` to back it up and migrate it");
    let requests_path = env.instrukt_home().join("state/history-requests.db");
    assert!(!requests_path.exists());
    let probe_receipt = "00000000000000000000000000000002";
    Connection::open(&requests_path)
        .unwrap()
        .execute_batch(&format!(
            "CREATE TABLE requests(receipt TEXT PRIMARY KEY,source TEXT NOT NULL);CREATE INDEX requests_source ON requests(source);INSERT INTO requests VALUES('{probe_receipt}','t3:former-source');PRAGMA user_version=2;"
        ))
        .unwrap();
    insta::assert_snapshot!(fail_err(&["history", "extraction", probe_receipt]), @"instrukt: history storage was left behind by an earlier instrukt; run `instrukt install` to back it up and migrate it");
    std::fs::remove_file(&requests_path).unwrap();
    // Upgrade boundary brings schema v2 -> v4 losslessly; dialogue-selection
    // pruning stays owned by `instrukt history extract`.
    env.upgrade().success();
    insta::assert_json_snapshot!(search_failures(), @r#"
    [
      {
        "computer": "aaaaaaaaaaaaaaaa",
        "operation": "local_search",
        "detail": "history needs owner maintenance; run `instrukt history extract` and inspect its receipt"
      }
    ]
    "#);
    insta::assert_snapshot!(fail_err(&["history", "show", "t3:former-source", "coached-alias"]), @"instrukt: history needs owner maintenance; run `instrukt history extract` and inspect its receipt");
    extracted(&env);
    let identities = |query: &str| {
        search(&env, query)["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["conversation"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        identities("Automationonlytoken"),
        vec!["imported", "unknown"]
    );
    assert_eq!(identities("Humangoldtoken"), vec!["coached"]);
    assert_eq!(identities("Unknowngoldtoken"), vec!["coached"]);
    assert_eq!(identities("Legacygoldtoken"), vec!["legacy-key"]);
    let document = |source: &str, id: &str| {
        let result = env
            .run(env.home(), ["history", "show", source, id])
            .success();
        serde_json::from_slice::<Value>(&result.get_output().stdout).unwrap()
    };
    insta::assert_json_snapshot!(
        "legacy-archive-after-selection",
        document("mirror:legacy", "archive-alias")
    );
    let coached = document("t3:former-source", "coached-alias");
    insta::assert_json_snapshot!("coached-dialogue-after-selection", coached);
    // Resume committed selection progress with a still-pending reclamation marker.
    let db = Connection::open(&path).unwrap();
    db.execute_batch("UPDATE history_selection_move SET after_id=2,complete=0;INSERT OR IGNORE INTO history_reclaim VALUES(1);").unwrap();
    drop(db);
    extracted(&env);
    assert_eq!(document("t3:former-source", "coached-alias"), coached);
    assert_eq!(identities("Legacygoldtoken"), vec!["legacy-key"]);
    let db = Connection::open(&path).unwrap();
    let progress: (bool, bool) = db
        .query_row(
            "SELECT complete,NOT EXISTS(SELECT 1 FROM history_reclaim) FROM history_selection_move",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(progress, (true, true));
}

// spec: project/instrukt/spec/feature/runner/history UC-HI1
#[test]
fn human_dialogue_survives_source_removal_and_disable() {
    use instrukt_core::state_db::rusqlite::{Connection, params};
    let mut env = TestEnv::new();
    let source = fixture::T3Store::new(&env);
    source.native_records();
    source.background_reports();
    let native = Connection::open(&source.file).unwrap();
    for (id, role, text, actor, origin) in [
        (
            "autonomous-input",
            "user",
            "Automationtoken request.",
            "agent",
            "mcp",
        ),
        (
            "autonomous-reply",
            "assistant",
            "Automationtoken reply.",
            "agent",
            "provider",
        ),
    ] {
        let payload = serde_json::json!({"id":id,"threadId":"child","role":role,"text":text,"createdBy":actor,"creationSource":origin,"runId":"autonomous-run","createdAt":"2026-11-08T11:00:00.000Z","updatedAt":"2026-11-08T11:00:00.000Z","streaming":false});
        native.execute("INSERT INTO orchestration_v2_projection_messages VALUES(?1,'child',?2,0,'2026-11-08T11:00:00.000Z','2026-11-08T11:00:00.000Z',?3)",params![id,role,payload.to_string()]).unwrap();
    }
    assert!(
        search(&env, "Useritemtoken")["matches"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(!env.instrukt_home().join("state/history.db").exists());
    let history_log = env.log_dir().join("history.log");
    let _ = std::fs::remove_file(&history_log);
    env.run(env.home(), ["tick"]).success();
    let mut retained = None;
    common::wait_until(
        "periodic cold capture arranged by the actual history-only tick",
        Duration::from_secs(30),
        || {
            let output = env.run(env.home(), ["history", "search", "Useritemtoken", "--json"]);
            if !output.get_output().status.success() {
                return false;
            }
            let found: Value = serde_json::from_slice(&output.get_output().stdout).unwrap();
            if found["matches"].as_array().unwrap().is_empty() {
                return false;
            }
            retained = Some(found);
            true
        },
    );
    assert!(
        std::fs::metadata(&history_log)
            .map(|m| m.len() > 0)
            .unwrap_or(false),
        "private history maintain must write contracted tracing output to history.log"
    );
    let retained = retained.unwrap();
    let source_id = retained["matches"][0]["source"].as_str().unwrap();
    assert_eq!(
        retained["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["conversation"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["child"]
    );
    for excluded in [
        "Automationtoken",
        "Toolitemtoken",
        "Reasonitemtoken",
        "Subagenttoken",
        "Terminalonlytoken",
        "Diffonlytoken",
        "Htmlonlytoken",
        "Delegatedresulttoken",
    ] {
        assert!(
            search(&env, excluded)["matches"]
                .as_array()
                .unwrap()
                .is_empty(),
            "{excluded}"
        );
    }
    let clock = env.path("cold-clock");
    std::fs::write(&clock, "2026-12-01T12:00:00Z").unwrap();
    env.set_env("INSTRUKT_NOW", &format!("@{}", clock.display()));
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(env.instrukt_home().join("state/history.lock"))
        .unwrap();
    lock.lock().unwrap();
    let mut runner = fixture::local_runner(&env);
    let mut payload:Value=serde_json::from_str(&native.query_row("SELECT payload_json FROM orchestration_v2_projection_messages WHERE message_id='native-user-message'",[],|r|r.get::<_,String>(0)).unwrap()).unwrap();
    payload["text"] = Value::String("Updatedhumantoken request.".into());
    native.execute("UPDATE orchestration_v2_projection_messages SET payload_json=?1 WHERE message_id='native-user-message'",[payload.to_string()]).unwrap();
    let result = env
        .run(env.home(), ["history", "extract", "--json"])
        .success();
    let pending: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(pending["state"], "pending");
    let receipt = pending["receipt"].as_str().unwrap();
    let result = env
        .run(env.home(), ["history", "extract", "--json"])
        .success();
    let coalesced: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(coalesced, pending);
    let result = env
        .run(env.home(), ["history", "extraction", receipt, "--json"])
        .success();
    assert_eq!(
        serde_json::from_slice::<Value>(&result.get_output().stdout).unwrap(),
        pending
    );
    env.run(env.home(), ["config", "validate", "--global"])
        .success();
    let settings_path = env.instrukt_home().join("instrukt.yaml");
    let settings = std::fs::read_to_string(&settings_path).unwrap();
    let mut off: Value = serde_yaml_ng::from_str(&settings).unwrap();
    off["modules"]["history"] = Value::Bool(false);
    std::fs::write(&settings_path, serde_yaml_ng::to_string(&off).unwrap()).unwrap();
    std::fs::write(&clock, "2026-12-01T12:01:00Z").unwrap();
    common::wait_until(
        "the live runner to wake while stopped cold maintenance still waits on its lock",
        Duration::from_secs(8),
        || {
            assert!(runner.running().is_some());
            let result = env.run(env.home(), ["ticks", "status", "--json"]).success();
            let status: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
            status["last_wakeup"] == "2026-12-01T12:01:00Z"
        },
    );
    std::fs::write(&settings_path, settings).unwrap();
    std::fs::write(&clock, "2026-12-01T12:02:00Z").unwrap();
    drop(lock);
    let mut completed = None;
    common::wait_until(
        "the blocked maintenance receipt to complete",
        Duration::from_secs(30),
        || {
            let result = env
                .run(env.home(), ["history", "extraction", receipt, "--json"])
                .success();
            let value: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
            if value["state"] == "pending" {
                return false;
            }
            assert_eq!(value["state"], "completed", "{value}");
            completed = Some(value);
            true
        },
    );
    let completed = completed.unwrap();
    drop(runner);
    env.remove_env("INSTRUKT_NOW");
    let result = env
        .run(env.home(), ["history", "extraction", receipt, "--json"])
        .success();
    assert_eq!(
        serde_json::from_slice::<Value>(&result.get_output().stdout).unwrap(),
        completed
    );
    // Private `history maintain` stays independent of any broken project layer in `cwd` (L1).
    let broken = env.git_repo("broken-cwd");
    broken.write("instrukt.yaml", "invalid: [unclosed\n");
    env.run(broken.path(), ["history", "maintain"]).success();
    drop(native);
    source.remove();
    assert_eq!(
        search(&env, "Updatedhumantoken")["matches"][0]["conversation"],
        "child"
    );
    let result = env
        .run(env.home(), ["history", "show", source_id, "child"])
        .success();
    let document: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    // The retained human and agent text is what remains readable without its source.
    insta::assert_json_snapshot!("retained-after-source-removal", document);
    // A failed extraction stays visibly failed in `events status` across a
    // backoff-window `tick` and clears only when extraction actually succeeds.
    let extraction_failure = |env: &TestEnv| -> bool {
        let out = env
            .run(env.home(), ["events", "status", "--json"])
            .success();
        let status: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
        status["workers"].as_array().unwrap().iter().any(|worker| {
            worker["worker"] == "history-extraction"
                && worker["failure"]
                    .as_str()
                    .is_some_and(|detail| !detail.is_empty())
        })
    };
    use instrukt_runner::history::{ExtractionOutcome, ExtractionStatus};
    std::fs::write(&clock, "2026-12-01T13:00:00Z").unwrap();
    env.set_env("INSTRUKT_NOW", &format!("@{}", clock.display()));
    let failed_out = env.run(env.home(), ["history", "extract", "--json"]);
    let mut failed_report: ExtractionOutcome =
        serde_json::from_slice(&failed_out.get_output().stdout).unwrap();
    let failed_receipt = failed_report.receipt.to_string();
    common::wait_until(
        "failed extraction receipt after source removal",
        Duration::from_secs(30),
        || {
            if matches!(
                &failed_report.status,
                ExtractionStatus::Failed { detail } if !detail.is_empty()
            ) {
                return true;
            }
            assert!(
                matches!(failed_report.status, ExtractionStatus::Pending),
                "{failed_report:?}"
            );
            let result = env.run(
                env.home(),
                ["history", "extraction", &failed_receipt, "--json"],
            );
            failed_report = serde_json::from_slice(&result.get_output().stdout).unwrap();
            matches!(
                &failed_report.status,
                ExtractionStatus::Failed { detail } if !detail.is_empty()
            )
        },
    );
    common::wait_until(
        "history-extraction worker failure in events status",
        Duration::from_secs(10),
        || extraction_failure(&env),
    );
    std::fs::write(&clock, "2026-12-01T13:00:05Z").unwrap();
    env.run(env.home(), ["tick"]).success();
    env.run(env.home(), ["history", "maintain"]).success();
    assert!(extraction_failure(&env));
    let recovered = fixture::T3Store::create(&env);
    recovered.remove_threads();
    std::fs::write(&clock, "2026-12-01T13:01:05Z").unwrap();
    env.run(env.home(), ["history", "maintain"]).success();
    assert!(!extraction_failure(&env));
    env.remove_env("INSTRUKT_NOW");
    let config = env.instrukt_home().join("instrukt.yaml");
    let original = std::fs::read_to_string(&config).unwrap();
    let agents = env.instrukt_home().join("agents.yaml");
    let requests_db = env.instrukt_home().join("state/history-requests.db");
    // Older global config refuses private `history maintain` with `instrukt install`
    // without touching `agents.yaml` (C-3).
    let _ = std::fs::remove_file(&agents);
    std::fs::write(
        &config,
        "schema_version: 9\nrunner: {runtime: t3}\nmodules: {history: true}\n",
    )
    .unwrap();
    let older_maintain = env.run(broken.path(), ["history", "maintain"]).failure();
    insta::assert_snapshot!(
        String::from_utf8_lossy(&older_maintain.get_output().stderr)
            .replace(config.to_str().unwrap(), "[GLOBAL]"),
        @"instrukt: [GLOBAL] has schema_version 9, older than the current 10; migrate it with `instrukt install`"
    );
    assert!(!agents.exists());
    // Disabled `modules.history` refuses before turning writing (no `agents.yaml` or request DB).
    let _ = std::fs::remove_file(&requests_db);
    let mut disabled: Value = serde_yaml_ng::from_str(&original).unwrap();
    disabled["modules"]["history"] = Value::Bool(false);
    std::fs::write(&config, serde_yaml_ng::to_string(&disabled).unwrap()).unwrap();
    for args in [
        vec!["history", "search", "Updatedhumantoken"],
        vec!["history", "extract"],
        vec!["history", "extraction", receipt],
    ] {
        let failure = env.run(env.home(), args).failure();
        insta::assert_snapshot!(
            "module-off-refusal",
            String::from_utf8_lossy(&failure.get_output().stderr)
        );
    }
    assert!(!agents.exists() && !requests_db.exists());
    std::fs::write(&config, original).unwrap();
    assert_eq!(
        search(&env, "Updatedhumantoken")["matches"][0]["conversation"],
        "child"
    );
}

// spec: project/instrukt/spec/feature/runner/history UC-HI3
#[test]
fn operator_nodes_merge_retained_dialogue() {
    let local = TestEnv::new();
    let remote = TestEnv::new();
    let local_source = fixture::T3Store::new(&local);
    let remote_source = fixture::T3Store::new(&remote);
    local_source.dialogue(
        "child",
        "local",
        "Localnodetoken question.",
        "Localnodetoken answer.",
    );
    remote_source.dialogue(
        "child",
        "remote",
        "Remotenodetoken question.",
        "Remotenodetoken answer.",
    );
    fixture::computer(&remote, "bbbbbbbbbbbbbbbb");
    extracted(&local);
    extracted(&remote);
    local_source.remove();
    remote_source.remove();
    let cluster = common::nats::NatsServer::new();
    fixture::configure_cluster(&local, &cluster);
    fixture::configure_cluster(&remote, &cluster);
    let runner = fixture::runner(&remote);
    let local_writer = instrukt_core::fsx::LockGuard::acquire(
        &local.instrukt_home().join("state/history.lock"),
        Duration::from_secs(1),
    )
    .unwrap();
    let remote_writer = instrukt_core::fsx::LockGuard::acquire(
        &remote.instrukt_home().join("state/history.lock"),
        Duration::from_secs(1),
    )
    .unwrap();
    let result = local
        .run(
            local.home(),
            [
                "history",
                "search",
                "Localnodetoken OR Remotenodetoken",
                "--computer",
                "bbbbbbbbbbbbbbbb",
                "--computer",
                "cccccccccccccccc",
                "--timeout",
                "1",
                "--json",
            ],
        )
        .failure();
    let value: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(
        value["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| (
                m["store_computer"].as_str().unwrap(),
                m["computer"].as_str().unwrap(),
                m["conversation"].as_str().unwrap()
            ))
            .collect::<Vec<_>>(),
        vec![
            ("aaaaaaaaaaaaaaaa", "aaaaaaaaaaaaaaaa", "child"),
            ("bbbbbbbbbbbbbbbb", "bbbbbbbbbbbbbbbb", "child")
        ]
    );
    assert_eq!(
        value["failures"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["computer"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["cccccccccccccccc"]
    );
    // An owner-maintenance refusal on the caller's old store remains partial:
    // the other operator node can still answer from its retained data.
    remove_history_store(&local);
    instrukt_core::state_db::rusqlite::Connection::open(
        local.instrukt_home().join("state/history.db"),
    )
    .unwrap()
    .execute_batch(include_str!(
        "../fixtures/history-before-dialogue-selection.sql"
    ))
    .unwrap();
    let result = local
        .run(
            local.home(),
            [
                "history",
                "search",
                "Remotenodetoken",
                "--computer",
                "bbbbbbbbbbbbbbbb",
                "--timeout",
                "1",
                "--json",
            ],
        )
        .failure();
    let partial: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(
        partial["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["store_computer"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["bbbbbbbbbbbbbbbb"]
    );
    insta::assert_json_snapshot!("partial-local-search-failure", partial["failures"]);
    drop(local_writer);
    drop(remote_writer);
    drop(runner);
}

// Required old source-position shapes replay without replacing retained dialogue.
#[test]
fn an_earlier_position_replays_current_dialogue_without_losing_retained_history() {
    use instrukt_core::state_db::rusqlite::Connection;
    let env = TestEnv::new();
    let source = fixture::T3Store::new(&env);
    source.dialogue(
        "child",
        "current",
        "Currentgoldtoken question.",
        "Currentgoldtoken answer.",
    );
    source.thread("retired", None, None, "2026-11-08T10:00:00.000Z");
    source.dialogue(
        "retired",
        "retired",
        "Retiredgoldtoken question.",
        "Retiredgoldtoken answer.",
    );
    extracted(&env);
    let native = Connection::open(&source.file).unwrap();
    native.execute_batch("DELETE FROM orchestration_v2_projection_messages WHERE thread_id='retired';DELETE FROM orchestration_v2_projection_threads WHERE thread_id='retired';").unwrap();
    for old in [
        serde_json::json!({"version":1,"cursors":{"messages":{"updated_at":"2099-01-01T00:00:00.000Z","native_id":"z-seen"}},"pending":[],"pending_after":null}),
        serde_json::from_str(include_str!("../fixtures/history-source-v2.json")).unwrap(),
    ] {
        let db = Connection::open(env.instrukt_home().join("state/history.db")).unwrap();
        db.execute(
            "UPDATE history_source_positions SET position_json=?1",
            [old.to_string()],
        )
        .unwrap();
        drop(db);
        assert!(extracted(&env) > 0);
        assert_eq!(extracted(&env), 0);
        for (token, id) in [
            ("Retiredgoldtoken", "retired"),
            ("Currentgoldtoken", "child"),
        ] {
            assert_eq!(
                search(&env, token)["matches"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|m| m["conversation"].as_str().unwrap())
                    .collect::<Vec<_>>(),
                vec![id]
            );
        }
    }
}

fn retained_files(
    root: &std::path::Path,
) -> std::collections::BTreeMap<std::path::PathBuf, (u64, String)> {
    use sha2::{Digest, Sha256};
    use std::io::Read as _;
    fn collect(
        root: &std::path::Path,
        at: &std::path::Path,
        files: &mut std::collections::BTreeMap<std::path::PathBuf, (u64, String)>,
    ) {
        for entry in std::fs::read_dir(at).unwrap() {
            let path = entry.unwrap().path();
            let metadata = std::fs::symlink_metadata(&path).unwrap();
            if metadata.is_dir() {
                collect(root, &path, files);
            } else {
                let mut hash = Sha256::new();
                let mut file = std::fs::File::open(&path).unwrap();
                let mut buffer = [0_u8; 8192];
                loop {
                    let count = file.read(&mut buffer).unwrap();
                    if count == 0 {
                        break;
                    }
                    hash.update(&buffer[..count]);
                }
                files.insert(
                    path.strip_prefix(root).unwrap().to_path_buf(),
                    (metadata.len(), hex::encode(hash.finalize())),
                );
            }
        }
    }
    let mut files = std::collections::BTreeMap::new();
    collect(root, root, &mut files);
    files
}

// spec: project/instrukt/spec/feature/runner/history UC-HI5
#[test]
fn host_search_attributes_companies_without_writes() {
    use instrukt_core::state_db::rusqlite::{Connection, MAIN_DB};
    let mut env = TestEnv::new();
    let source = fixture::T3Store::new(&env);
    source.dialogue(
        "child",
        "human",
        "Tenantgoldtoken question.",
        "Tenantgoldtoken answer.",
    );
    extracted(&env);
    source.remove();
    let catalog = env.instrukt_home().join("companies");
    for company in ["acme", "beta", "earlier", "large", "unpruned"] {
        let root = catalog.join(company);
        std::fs::create_dir_all(root.join(".instrukt/state")).unwrap();
        std::fs::write(
            root.join("company.yaml"),
            format!(
                "schema_version: {}\ncompany: {company}\n",
                instrukt_core::config::COMPANY_SCHEMA_VERSION
            ),
        )
        .unwrap();
        std::fs::write(root.join(".instrukt/instrukt.yaml"),format!("schema_version: {}\nrunner: {{runtime: t3}}\nmodules: {{history: true, todos: false, events: false}}\n",instrukt_core::config::GLOBAL_SCHEMA_VERSION)).unwrap();
        let destination = root.join(".instrukt/state/history.db");
        if company == "earlier" {
            Connection::open(&destination)
                .unwrap()
                .execute_batch(include_str!(
                    "../fixtures/history-before-dialogue-selection.sql"
                ))
                .unwrap();
        } else {
            let db = Connection::open(env.instrukt_home().join("state/history.db")).unwrap();
            db.backup(
                MAIN_DB,
                &destination,
                None::<fn(instrukt_core::state_db::rusqlite::backup::Progress)>,
            )
            .unwrap();
            if company == "large" {
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(&destination)
                    .unwrap()
                    .set_len(256 * 1024 * 1024 + 4096)
                    .unwrap();
            } else if company == "unpruned" {
                Connection::open(&destination)
                    .unwrap()
                    .execute_batch("UPDATE history_selection_move SET complete=0;")
                    .unwrap();
            }
        }
    }
    let before = retained_files(&catalog);
    env.fence(&catalog);
    let result = env
        .run(
            env.home(),
            [
                "history",
                "search",
                "Tenantgoldtoken",
                "--hosted-companies",
                "--json",
            ],
        )
        .failure();
    let value: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(
        value["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| (
                m["company"].as_str().unwrap(),
                m["conversation"].as_str().unwrap()
            ))
            .collect::<Vec<_>>(),
        vec![("acme", "child"), ("beta", "child")]
    );
    assert_eq!(
        value["failures"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["company"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["earlier", "large", "unpruned"]
    );
    insta::assert_json_snapshot!("hosted-search-failures", value["failures"]);
    assert_eq!(retained_files(&catalog), before);

    // A company home whose machine layer names a shared cluster NATS server.
    let cluster = common::nats::NatsServer::new();
    let acme = catalog.join("acme");
    let seed = nkeys::KeyPair::new_user().seed().unwrap();
    instrukt_core::config::set_secret(
        &instrukt_core::home::Home::at_user_home(acme.clone()),
        "INSTRUKT_NATS_SEED",
        &seed,
    )
    .unwrap();
    std::fs::write(acme.join(".instrukt/instrukt.yaml"),format!("schema_version: {}\nrunner: {{runtime: t3}}\nmodules: {{history: true, todos: false, events: false}}\nnats:\n  local: {{url: '{url}'}}\n  seed: '${{INSTRUKT_NATS_SEED}}'\n  cluster: {{url: '{url}'}}\n",instrukt_core::config::GLOBAL_SCHEMA_VERSION,url=cluster.url)).unwrap();
    let server = common::nats::client(&cluster.url);
    for option in ["--computer", "--hosted-companies"] {
        let mut command = env.instrukt(&acme);
        command.env("INSTRUKT_HOME", acme.join(".instrukt")).args([
            "history",
            "search",
            "Tenantgoldtoken",
            option,
        ]);
        if option == "--computer" {
            command.arg("bbbbbbbbbbbbbbbb");
        }
        let result = command.assert().failure();
        insta::assert_snapshot!(
            format!("tenant-{}-refusal", option.trim_start_matches("--")),
            String::from_utf8_lossy(&result.get_output().stderr)
        );
    }
    // Neither refusal reached the cluster endpoint's fleet query.
    assert!(server.stream_info("INSTRUKT_FLEET").unwrap().is_none());
    // A company owner may keep other fleet traffic; history itself never joins.
    let mut tenant = TestEnv::new();
    tenant.set_env(
        "INSTRUKT_HOME",
        &acme.join(".instrukt").display().to_string(),
    );
    let mut runner = fixture::local_runner(&tenant);
    let mut identity = None;
    common::wait_until(
        "the company runner's permitted fleet membership",
        Duration::from_secs(20),
        || {
            assert!(
                runner.running().is_some(),
                "company runner stopped before advertising its membership"
            );
            let Ok(id) = std::fs::read_to_string(acme.join(".instrukt/state/machine-id")) else {
                return false;
            };
            let members = server.entries("instrukt_fleet_members").unwrap_or_default();
            if !members.iter().any(|(key, _)| key == id.trim()) {
                return false;
            }
            identity = Some(id.trim().to_owned());
            true
        },
    );
    let id = identity.unwrap();
    assert!(
        server
            .consumer_info("INSTRUKT_FLEET", &format!("fleet-history-{id}"))
            .unwrap()
            .is_none()
    );
    drop(runner);
}
