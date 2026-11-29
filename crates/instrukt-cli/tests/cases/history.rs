//! History is exercised against fixture source stores in temporary homes.
#![allow(clippy::unwrap_used, reason = "isolated CLI fixtures")]

use crate::common;
use crate::fixtures::history as fixture;
use common::TestEnv;
use serde_json::Value;
use std::time::Duration;

/// Removes the history store and its sidecars, so the next history operation
/// finds only what the state database holds, as after upgrading from a build
/// that kept history there.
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
    use serde_json::json;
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
    assert_eq!(
        document("mirror:legacy", "archive-alias"),
        json!({"archive":"legacy-key","text":"Legacygoldtoken human archive."})
    );
    let coached = document("t3:former-source", "coached-alias");
    assert_eq!(
        coached,
        json!({"thread":{"id":"coached","historyOrigin":"native"},"messages":[
            {"id":"answer","role":"assistant","createdBy":"agent","creationSource":"provider","runId":"human-run","text":"Humangoldtoken answer."},
            {"id":"human","role":"user","createdBy":"user","creationSource":"web","runId":"human-run","text":"Humangoldtoken request."},
            {"id":"unattributed","role":"user","createdBy":null,"creationSource":null,"runId":null,"text":"Unknowngoldtoken legacy text."}
        ]})
    );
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
    let first_runner = fixture::local_runner(&env);
    let mut retained = None;
    common::wait_until(
        "periodic cold capture from the actual runner",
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
    let retained = retained.unwrap();
    drop(first_runner);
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
    let started = std::time::Instant::now();
    let result = env
        .run(env.home(), ["history", "extract", "--json"])
        .success();
    let pending: Value = serde_json::from_slice(&result.get_output().stdout).unwrap();
    assert_eq!(pending["state"], "pending");
    assert!(started.elapsed() < Duration::from_secs(8));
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
    assert_eq!(
        document["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["native-assistant-message", "native-user-message"]
    );
    let config = env.instrukt_home().join("instrukt.yaml");
    let original = std::fs::read_to_string(&config).unwrap();
    let mut disabled: Value = serde_yaml_ng::from_str(&original).unwrap();
    disabled["modules"]["history"] = Value::Bool(false);
    std::fs::write(&config, serde_yaml_ng::to_string(&disabled).unwrap()).unwrap();
    for args in [
        vec!["history", "search", "Updatedhumantoken"],
        vec!["history", "extract"],
        vec!["history", "extraction", receipt],
    ] {
        let failure = env.run(env.home(), args).failure();
        assert_eq!(
            String::from_utf8_lossy(&failure.get_output().stderr),
            "instrukt: the history module is off; switch it on with `modules.history: true` in instrukt.yaml\n"
        );
    }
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
    let redis = common::redis::RedisServer::loopback(&local);
    fixture::configure_cluster(&local, &redis.url);
    fixture::configure_cluster(&remote, &redis.url);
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
    assert_eq!(
        partial["failures"],
        serde_json::json!([{"computer":"aaaaaaaaaaaaaaaa","operation":"local_search","detail":"history needs owner maintenance; run `instrukt history extract` and inspect its receipt"}])
    );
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
    for company in ["acme", "beta", "earlier", "large"] {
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
        vec!["earlier", "large"]
    );
    assert_eq!(
        value["failures"][0]["detail"],
        "history needs owner maintenance; run `instrukt history extract` and inspect its receipt"
    );
    assert_eq!(
        value["failures"][1]["detail"],
        "history inspection exceeds its memory, concurrency or time budget; inspect the owner's history logs"
    );
    assert_eq!(retained_files(&catalog), before);

    let redis = common::redis::RedisServer::loopback(&env);
    let acme = catalog.join("acme");
    std::fs::write(acme.join(".instrukt/instrukt.yaml"),format!("schema_version: {}\nrunner: {{runtime: t3}}\nmodules: {{history: true, todos: false, events: false}}\nredis: {{cluster: {{url: '{}'}}}}\n",instrukt_core::config::GLOBAL_SCHEMA_VERSION,redis.url)).unwrap();
    let mut connection = redis.connection();
    let connections = |connection: &mut redis::Connection| -> u64 {
        let info: String = redis::cmd("INFO").arg("stats").query(connection).unwrap();
        info.lines()
            .find_map(|line| {
                line.strip_prefix("total_connections_received:")
                    .map(|value| value.trim().parse().unwrap())
            })
            .unwrap()
    };
    let count = connections(&mut connection);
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
        let expected = if option == "--computer" {
            "instrukt: company history cannot join the operator search bus; search locally or from its host\n"
        } else {
            "instrukt: hosted company history can be searched only from the operator environment\n"
        };
        assert_eq!(
            String::from_utf8_lossy(&result.get_output().stderr),
            expected
        );
    }
    assert_eq!(connections(&mut connection), count);
    // A company owner may keep other fleet traffic; history itself never joins.
    let mut tenant = TestEnv::new();
    tenant.set_env(
        "INSTRUKT_HOME",
        &acme.join(".instrukt").display().to_string(),
    );
    let mut runner = fixture::local_runner(&tenant);
    let mut identity = None;
    common::wait_until(
        "the company runner's permitted evaluation membership",
        Duration::from_secs(20),
        || {
            assert!(
                runner.running().is_some(),
                "company runner stopped before advertising its membership"
            );
            let Ok(id) = std::fs::read_to_string(acme.join(".instrukt/state/machine-id")) else {
                return false;
            };
            if !redis::cmd("HEXISTS")
                .arg("instrukt:fleet:members")
                .arg(id.trim())
                .query::<bool>(&mut connection)
                .unwrap()
            {
                return false;
            }
            identity = Some(id.trim().to_owned());
            true
        },
    );
    let id = identity.unwrap();
    assert!(
        !redis::cmd("EXISTS")
            .arg(format!("instrukt:history:ready:{id}"))
            .query::<bool>(&mut connection)
            .unwrap()
    );
    let history_keys: Vec<String> = redis::cmd("KEYS")
        .arg("instrukt:history:*")
        .query(&mut connection)
        .unwrap();
    assert!(history_keys.is_empty());
    drop(runner);
}

// Required state-v6/history-v7 work-store migration fixture (TQ-11).
#[test]
fn upgrading_history_preserves_previously_retained_text_absent_from_the_runtime() {
    let env = TestEnv::new();
    let _source = fixture::T3Store::new(&env);
    let source_id = extraction(&env)["source"].as_str().unwrap().to_owned();
    let file = env.instrukt_home().join("state/instrukt.db");
    std::fs::remove_file(&file).unwrap();
    remove_history_store(&env);
    let db = instrukt_core::state_db::rusqlite::Connection::open(&file).unwrap();
    db.execute_batch(include_str!("../fixtures/state-v6.sql"))
        .unwrap();
    db.execute_batch(include_str!("../fixtures/history-v7.sql"))
        .unwrap();
    let document = serde_json::json!({"thread":{"id":"child","title":"Retained child","lineage":{"parentThreadId":"parent"}},"messages":[{"id":"pre-upgrade","threadId":"child","role":"assistant","text":"Upgradetoken retained only in history."}],"turnItems":[{"id":"retained-tool","threadId":"child","type":"command_execution","text":"Textonlytoken","input":"Inputonlytoken","output":"Outputonlytoken","markdown":"Markdownonlytoken","diffStr":"Diffonlytoken"}]});
    db.execute("INSERT INTO history_conversations(source,native_id,computer,title,parent,aliases,document,body,limitations) VALUES(?1,'child','aaaaaaaaaaaaaaaa','Retained child','parent','[]',?2,'Upgradetoken retained only in history. Textonlytoken Inputonlytoken Outputonlytoken Markdownonlytoken Diffonlytoken','[]')",instrukt_core::state_db::rusqlite::params![source_id,document.to_string()]).unwrap();
    // A conversation an earlier import retained from a source instrukt no
    // longer reads, under an alias that differs from its native id.
    let retired = "archive:retired";
    db.execute("INSERT INTO history_conversations(source,native_id,computer,title,parent,aliases,document,body,limitations) VALUES(?1,'archive-session','old-computer','Retained archive',NULL,'[\"source-alias\"]','{}','Archivedtoken kept from the archive.','[]')",[retired]).unwrap();
    db.execute(
        "INSERT INTO history_sources(source,position,imported) VALUES(?1,1,1)",
        [retired],
    )
    .unwrap();
    drop(db);
    // The retained conversation keeps its thread and its message, its text
    // once, and nothing its tool records held.
    extracted(&env);
    let out = env
        .run(env.home(), ["history", "show", &source_id, "child"])
        .success();
    let document: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    insta::assert_json_snapshot!("upgraded-document", document);
    assert_eq!(
        search(&env, "Upgradetoken")["matches"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // The moved tables and the pages they freed have left the state database.
    let length = std::fs::metadata(&file).unwrap().len();
    let db = instrukt_core::state_db::rusqlite::Connection::open(&file).unwrap();
    let (tables, free, pages, page): (i64, i64, u64, u64) = db
        .query_row(
            "SELECT (SELECT count(*) FROM sqlite_master WHERE name IN ('history_conversations','history_fts','history_projection_records','history_source_positions','history_sources')),(SELECT freelist_count FROM pragma_freelist_count),(SELECT page_count FROM pragma_page_count),(SELECT page_size FROM pragma_page_size)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    drop(db);
    assert_eq!((tables, free, pages * page), (0, 0, length));
    // The retained conversation is found, and its alias reads the same
    // conversation its native id does.
    assert_eq!(
        search(&env, "Archivedtoken")["matches"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let shown = |conversation: &str| {
        env.run(env.home(), ["history", "show", retired, conversation])
            .success()
            .get_output()
            .stdout
            .clone()
    };
    assert_eq!(shown("source-alias"), shown("archive-session"));
    assert_eq!(
        search(
            &env,
            "Textonlytoken OR Inputonlytoken OR Outputonlytoken OR Markdownonlytoken OR Diffonlytoken"
        )["matches"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        search(&env, "jewels")["matches"].as_array().unwrap().len(),
        0
    );
}
