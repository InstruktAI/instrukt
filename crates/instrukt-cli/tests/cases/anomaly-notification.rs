//! `project/instrukt/spec/feature/runner/anomaly-notification`: a
//! task whose execution failed, and waits in no conversation, is reported
//! once through the runtime's notification facility by reference to the
//! session holding it. A conversation still waiting for the developer
//! keeps the failure in its thread; a run that ended without recording any
//! outcome is asked once to finish, then reported.
#![allow(clippy::unwrap_used, reason = "test: a failed step fails the test")]

use crate::fixtures::flavor;
use flavor::Tracked;

/// A project with an authorized one-off task due at 09:00, dispatched by
/// the wake-up at its time into session `s1`. Anomaly reporting is left
/// at its default: the runtime's own notification, which the fake runtime
/// records.
fn dispatched_task() -> Tracked {
    let mut project = Tracked::new(true);
    project.authorized_task("weekly-status", "2030-01-06T09:00:00Z", &[]);
    project.tick_at("2030-01-06T09:00:20Z");
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
    project
}

fn check_configured_notification() {
    let mut project = dispatched_task();
    project.todo_in_session(
        "s1",
        [
            "stamp",
            "weekly-status",
            "--task-outcome",
            "error",
            "--reason",
            "the status channel refused the post",
        ],
    );

    // While the conversation waits for the developer, the failure is in
    // its thread: no notification.
    project.rt.set_status("s1", "needs-input");
    project.tick_at("2030-01-06T09:01:20Z");
    assert!(project.rt.notifications().is_empty());

    // The conversation ended: nobody waits on it.
    project.rt.set_status("s1", "ended failed");
    project.tick_at("2030-01-06T09:02:20Z");
    project.tick_at("2030-01-06T09:03:20Z");

    assert_eq!(
        project.rt.notifications(),
        [format!("t3:{}", project.rt.native_id("s1"))]
    );
}

// spec: project/instrukt/spec/feature/runner/anomaly-notification UC-AN1
#[test]
fn a_stopped_execution_is_visible_without_a_notification_command() {
    let mut project = dispatched_task();
    let path = project.env.instrukt_home().join("instrukt.yaml");
    let mut settings: serde_yaml_ng::Value =
        serde_yaml_ng::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    settings["runner"]
        .as_mapping_mut()
        .unwrap()
        .remove("notify");
    std::fs::write(path, serde_yaml_ng::to_string(&settings).unwrap()).unwrap();
    let status = |p: &Tracked| {
        let out = p
            .env
            .run(p.repo.path(), ["events", "status", "--json"])
            .success();
        serde_json::from_slice::<serde_json::Value>(&out.get_output().stdout).unwrap()
    };
    project.rt.set_status("s1", "ended ok");
    // The pump accepted the recovery before the execution observer recorded it.
    let db = instrukt_core::state_db::rusqlite::Connection::open(
        project.env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap();
    db.execute(
        "INSERT INTO runtime_inputs(runtime,session,input_id,intent,content,state,kind,arrived_at,accepted_at,waiting,group_id,selected_content)
        SELECT 't3',?1,'recovery:' || session || ':' || workflow_state,'asap','interrupted recovery','accepted','recovery',
        '2030-01-06T09:01:00Z','2030-01-06T09:01:00Z',1,'recovery:' || session || ':' || workflow_state,'interrupted recovery'
        FROM executions WHERE session=?2",
        [project.rt.native_id("s1"),format!("t3:{}",project.rt.native_id("s1"))],
    ).unwrap();
    project.tick_at("2030-01-06T09:04:20Z");
    let report = status(&project);
    assert_eq!(report["notification_configured"], false);
    assert_eq!(
        report["stopped_executions"][0]["session"],
        format!("t3:{}", project.rt.native_id("s1"))
    );
    assert_eq!(report["stopped_executions"][0]["todo"], "weekly-status");
    assert!(project.rt.notifications().is_empty());
    project.todo_in_session(
        "s1",
        ["stamp", "weekly-status", "--task-outcome", "success"],
    );
    project.tick_at("2030-01-06T09:05:20Z");
    assert_eq!(
        status(&project)["stopped_executions"],
        serde_json::json!([])
    );
    check_configured_notification();
    check_backup_staleness_notification();
}

fn check_backup_staleness_notification() {
    let mut project = Tracked::new(true);
    let home = project.env.instrukt_home();
    let recipient = age::x25519::Identity::generate().to_public().to_string();
    let path = home.join("instrukt.yaml");
    let mut settings: serde_yaml_ng::Value =
        serde_yaml_ng::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    settings["schema_version"] =
        serde_yaml_ng::Value::from(instrukt_core::config::GLOBAL_SCHEMA_VERSION);
    settings["backup"] = serde_yaml_ng::from_str(&format!(
        "endpoint: https://s3.example.test\nregion: auto\nbucket: bkt\naccess_key_id: '${{BK_KEY}}'\nsecret_access_key: '${{BK_SECRET}}'\nage_recipient: {recipient}\n"
    ))
    .unwrap();
    std::fs::write(&path, serde_yaml_ng::to_string(&settings).unwrap()).unwrap();
    let secrets_path = home.join("secrets.env");
    let mut secrets = std::fs::read_to_string(&secrets_path).unwrap_or_default();
    if !secrets.is_empty() && !secrets.ends_with('\n') {
        secrets.push('\n');
    }
    secrets.push_str("BK_KEY=ak\nBK_SECRET=sk\n");
    std::fs::write(secrets_path, secrets).unwrap();
    std::fs::create_dir_all(home.join("state")).unwrap();
    let mid = "22223333444455556666777788889999";
    std::fs::write(home.join("state/machine-id"), format!("{mid}\n")).unwrap();
    let state_file = home.join("state/backup-state.json");
    std::fs::write(
        &state_file,
        r#"{"schema_version":1,"first_attempt_at":"2030-01-06T03:00:00Z","last_attempt_at":"2030-01-06T03:00:00Z","last_outcome":"ok","last_success_at":"2030-01-06T03:00:00Z","last_generation":"g1","last_error":null}"#,
    )
    .unwrap();

    project.tick_at("2030-01-07T15:00:00Z");
    assert!(project.rt.notifications().is_empty());

    project.tick_at("2030-01-07T15:00:01Z");
    project.tick_at("2030-01-07T15:05:00Z");
    assert_eq!(project.rt.notifications(), [format!("backup:stale:{mid}")]);

    project.env.set_env("INSTRUKT_NOW", "2030-01-07T15:05:00Z");
    let out = project
        .env
        .run(project.repo.path(), ["events", "status", "--json"])
        .success();
    let report: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    insta::assert_snapshot!(
        serde_json::to_string_pretty(&report["backup"]).unwrap(),
        @r#"
    {
      "standing": "stale",
      "admitted": true,
      "stale": true,
      "last_attempt_at": "2030-01-06T03:00:00Z",
      "last_success_at": "2030-01-06T03:00:00Z",
      "last_generation": "g1",
      "last_error": null,
      "repair_door": "run `instrukt backup run` to publish a fresh generation, and run `instrukt install --check` to verify the daily backup timer"
    }
    "#
    );

    // Failed backup with an admission error on the machine layer still surfaces
    // the backup failure alongside its repair door without exposing secrets.
    std::fs::write(
        &state_file,
        r#"{"schema_version":1,"first_attempt_at":"2030-01-06T03:00:00Z","last_attempt_at":"2030-01-07T15:05:00Z","last_outcome":"failed","last_success_at":"2030-01-06T03:00:00Z","last_generation":"g1","last_error":"upload failed"}"#,
    )
    .unwrap();
    let saved_global = std::fs::read_to_string(&path).unwrap();
    let mut broken = saved_global.clone();
    broken.push_str("unknown_top_level_key: true\n");
    std::fs::write(&path, &broken).unwrap();
    let out_err = project
        .env
        .run(project.repo.path(), ["events", "status", "--json"])
        .success();
    let report_err: serde_json::Value =
        serde_json::from_slice(&out_err.get_output().stdout).unwrap();
    assert!(report_err["admission"]["error"].is_string());
    assert!(
        !serde_json::to_string(&report_err["backup"])
            .unwrap()
            .contains("BK_SECRET")
    );
    assert!(
        !serde_json::to_string(&report_err["backup"])
            .unwrap()
            .contains("sk")
    );
    insta::assert_snapshot!(
        serde_json::to_string_pretty(&report_err["backup"]).unwrap(),
        @r#"
    {
      "standing": "failed",
      "admitted": true,
      "stale": true,
      "last_attempt_at": "2030-01-07T15:05:00Z",
      "last_success_at": "2030-01-06T03:00:00Z",
      "last_generation": "g1",
      "last_error": "upload failed",
      "repair_door": "resolve the error in `last_error` and run `instrukt backup run` to publish a fresh generation; run `instrukt install --check` if scheduled runs are failing"
    }
    "#
    );
    std::fs::write(&path, saved_global).unwrap();

    std::fs::write(
        &state_file,
        r#"{"schema_version":1,"first_attempt_at":"2030-01-06T03:00:00Z","last_attempt_at":"2030-01-07T16:00:00Z","last_outcome":"ok","last_success_at":"2030-01-07T16:00:00Z","last_generation":"g2","last_error":null}"#,
    )
    .unwrap();
    project.tick_at("2030-01-07T16:01:00Z");
    assert!(!home.join("state/backup-staleness-notified.json").exists());
    project.env.set_env("INSTRUKT_NOW", "2030-01-07T16:01:00Z");
    let out_ok = project
        .env
        .run(project.repo.path(), ["events", "status", "--json"])
        .success();
    let report_ok: serde_json::Value = serde_json::from_slice(&out_ok.get_output().stdout).unwrap();
    insta::assert_snapshot!(
        serde_json::to_string_pretty(&report_ok["backup"]).unwrap(),
        @r#"
    {
      "standing": "ok",
      "admitted": true,
      "stale": false,
      "last_attempt_at": "2030-01-07T16:00:00Z",
      "last_success_at": "2030-01-07T16:00:00Z",
      "last_generation": "g2",
      "last_error": null,
      "repair_door": null
    }
    "#
    );
}

#[test]
fn a_failed_recovery_send_retries_the_same_thread_without_starting_another() {
    let mut project = dispatched_task();
    project.rt.set_status("s1", "ended ok");
    let failure = project.rt.state_dir().join("send-failure");
    std::fs::write(&failure, "").unwrap();
    project.tick_at("2030-01-06T09:01:20Z");
    assert_eq!(project.rt.sent_count("s1"), 0);
    assert!(project.rt.notifications().is_empty());

    std::fs::remove_file(failure).unwrap();
    project.tick_at("2030-01-06T09:02:20Z");
    assert_eq!(project.rt.sent_count("s1"), 1);
    assert_eq!(project.rt.started_count(), 1);
    assert!(project.rt.notifications().is_empty());
}

#[test]
fn a_confirmed_gone_thread_is_replaced_for_an_eligible_execution() {
    let mut project = dispatched_task();
    let fake = crate::fixtures::t3::FakeT3::create(&project.env);
    let old = fake.native_id("s1");
    fake.delete("s1");
    project.tick_at("2030-01-06T09:01:20Z");
    project.tick_at("2030-01-06T09:02:20Z");
    assert_eq!(project.rt.started_count(), 1);
    assert_ne!(fake.native_id("s2"), old);
    assert!(project.rt.notifications().is_empty());
}

fn setup_slack_alert_company(
    env: &mut crate::common::TestEnv,
    target: &str,
) -> crate::fixtures::slack::FakeSlack {
    let slack = crate::fixtures::slack::FakeSlack::start();
    slack.add_person(crate::fixtures::slack::Person::member(
        "UOPERATOR",
        "Operator",
        "Test Operator",
        "operator@example.test",
    ));
    slack.set_dm_channel("UOPERATOR", "D_OPERATOR");
    slack.add_channel("C_OPS", "ops", false, false, true);
    env.set_env("INSTRUKT_SLACK_API_URL", &slack.api_url);
    crate::fixtures::conversing::company_home(
        env,
        "acme",
        crate::fixtures::slack::APP_TOKEN,
        crate::fixtures::slack::BOT_TOKEN,
        &crate::fixtures::conversing::slack_settings("{}", ""),
    );
    set_connector_notify(env, target);
    slack
}

fn set_connector_notify(env: &crate::common::TestEnv, target: &str) {
    let path = env.instrukt_home().join("instrukt.yaml");
    let mut settings: serde_yaml_ng::Value =
        serde_yaml_ng::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    settings["schema_version"] =
        serde_yaml_ng::Value::from(instrukt_core::config::GLOBAL_SCHEMA_VERSION);
    let runner = settings["runner"].as_mapping_mut().unwrap();
    runner.insert(
        serde_yaml_ng::Value::from("notify"),
        serde_yaml_ng::from_str(&format!(
            "company: acme\nconnector: slack\ntarget: '{target}'\n"
        ))
        .unwrap(),
    );
    std::fs::write(&path, serde_yaml_ng::to_string(&settings).unwrap()).unwrap();
}

// spec: project/instrukt/spec/feature/runner/anomaly-notification UC-AN2
#[test]
fn unattended_anomalies_deliver_through_company_slack_connector_for_dm_and_channel() {
    let mut project = dispatched_task();
    let slack = setup_slack_alert_company(&mut project.env, "operator@example.test");

    let status_out = project
        .env
        .run(project.repo.path(), ["events", "status", "--json"])
        .success();
    let status: serde_json::Value =
        serde_json::from_slice(&status_out.get_output().stdout).unwrap();
    assert_eq!(status["notification_configured"], true);

    project.todo_in_session(
        "s1",
        [
            "stamp",
            "weekly-status",
            "--task-outcome",
            "error",
            "--reason",
            "upstream timeout",
        ],
    );
    project.rt.set_status("s1", "ended failed");
    project.tick_at("2030-01-06T09:02:20Z");
    project.tick_at("2030-01-06T09:03:20Z");

    let messages = slack.stored_messages();
    assert_eq!(
        messages.len(),
        1,
        "expected exactly one DM alert, got: {messages:?}"
    );
    assert_eq!(messages[0]["channel"], "D_OPERATOR");
    assert_eq!(messages[0]["metadata"]["event_type"], "instrukt_private");
    let dm_text = messages[0]["text"].as_str().unwrap();
    let native_id = project.rt.native_id("s1");
    assert!(
        dm_text.contains(&format!("Ref: t3:{native_id}")),
        "DM text missing session ref: {dm_text}"
    );
    assert!(
        dm_text.contains(&format!("Link: https://example.test/threads/{native_id}")),
        "DM text missing thread deep link: {dm_text}"
    );
    assert!(!dm_text.contains(crate::fixtures::slack::BOT_TOKEN));
    assert!(!dm_text.contains("SLACK_BOT_TOKEN"));
    assert_eq!(slack.conversations_open_calls(), 0);

    // Switch target to #ops and trigger a second unattended anomaly (backup staleness).
    set_connector_notify(&project.env, "#ops");
    let home = project.env.instrukt_home();
    let recipient = age::x25519::Identity::generate().to_public().to_string();
    let path = home.join("instrukt.yaml");
    let mut settings: serde_yaml_ng::Value =
        serde_yaml_ng::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    settings["backup"] = serde_yaml_ng::from_str(&format!(
        "endpoint: https://s3.example.test\nregion: auto\nbucket: bkt\naccess_key_id: '${{BK_KEY}}'\nsecret_access_key: '${{BK_SECRET}}'\nage_recipient: {recipient}\n"
    ))
    .unwrap();
    std::fs::write(&path, serde_yaml_ng::to_string(&settings).unwrap()).unwrap();
    let secrets_path = home.join("secrets.env");
    let mut secrets = std::fs::read_to_string(&secrets_path).unwrap_or_default();
    if !secrets.is_empty() && !secrets.ends_with('\n') {
        secrets.push('\n');
    }
    secrets.push_str("BK_KEY=ak\nBK_SECRET=sk\n");
    std::fs::write(secrets_path, secrets).unwrap();
    std::fs::create_dir_all(home.join("state")).unwrap();
    let mid = "33334444555566667777888899990000";
    std::fs::write(home.join("state/machine-id"), format!("{mid}\n")).unwrap();
    std::fs::write(
        home.join("state/backup-state.json"),
        r#"{"schema_version":1,"first_attempt_at":"2030-01-06T03:00:00Z","last_attempt_at":"2030-01-06T03:00:00Z","last_outcome":"ok","last_success_at":"2030-01-06T03:00:00Z","last_generation":"g1","last_error":null}"#,
    )
    .unwrap();

    project.tick_at("2030-01-07T15:00:01Z");
    let messages = slack.stored_messages();
    assert_eq!(
        messages.len(),
        2,
        "expected second alert in #ops, got: {messages:?}"
    );
    assert_eq!(messages[1]["channel"], "C_OPS");
    let channel_text = messages[1]["text"].as_str().unwrap();
    assert!(
        channel_text.contains(&format!("Ref: backup:stale:{mid}")),
        "channel alert missing backup reference: {channel_text}"
    );
}

struct StandingAlertEnv {
    computer: crate::fixtures::event_transport::Computer,
    _nats: crate::common::nats::NatsServer,
    t3: crate::fixtures::t3::FakeT3,
    slack: crate::fixtures::slack::FakeSlack,
    session_id: String,
}

impl StandingAlertEnv {
    fn start() -> Self {
        let procedure = crate::fixtures::documented::snippet(
            "procedure",
            "Host Upgrade",
            "Inspect host release holds.",
            "role: installation-inspector\nsubscription_home: platform\nsubscriptions: [example.changed]\n",
            &[],
            "Inspect and alert the operator when needed.\n",
        );
        let mut computer = crate::fixtures::event_transport::Computer::without_upstream(&[(
            "docs/domain/ops/procedure/host-upgrade.md",
            procedure,
        )]);
        let t3 = crate::fixtures::t3::FakeT3::create(&computer.env);
        let nats = crate::common::nats::NatsServer::new();
        computer.config(&nats, None);
        let slack = setup_slack_alert_company(&mut computer.env, "operator@example.test");
        // First tick prepares streams and retained consumers (including operator-alert).
        computer.tick();
        let event = serde_json::json!({
            "id": "init-standing-1",
            "type": "example.changed",
            "source": computer.computer(),
            "subject": "todo:demo",
            "home": "none",
            "home_owner": "none",
            "time": "2030-01-06T09:00:00Z",
            "data": {}
        });
        nats.publish(
            instrukt_runner::transport::EventScope::Local.subject(),
            "init-standing-1",
            event.to_string().as_bytes(),
        );
        computer.tick();
        let target: String = computer
            .db()
            .query_row(
                "SELECT session FROM procedure_responsibilities WHERE session IS NOT NULL LIMIT 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let session_id = target.strip_prefix("t3:").unwrap().to_owned();
        Self {
            computer,
            _nats: nats,
            t3,
            slack,
            session_id,
        }
    }
}

// spec: project/instrukt/spec/feature/runner/anomaly-notification UC-AN3
#[test]
fn standing_agent_explicit_alert_delivers_dedups_and_refuses_non_standing_callers() {
    let env = StandingAlertEnv::start();
    let cwd = env.computer.project.path();

    // (a) Bound standing session (focused role `installation-inspector` with `operator-alert:own`)
    // emits an explicit operator alert delivered via retained `operator-alert` consumer.
    let first = env
        .computer
        .env
        .instrukt(cwd)
        .env("T3CODE_THREAD_ID", &env.session_id)
        .args([
            "events",
            "alert",
            "--episode",
            "host-upgrade:0.1.0",
            "--summary",
            "Host binary upgrade required",
        ])
        .assert()
        .success();
    let first_stdout = String::from_utf8_lossy(&first.get_output().stdout);
    assert!(
        first_stdout.starts_with("alerted "),
        "unexpected stdout: {first_stdout}"
    );
    env.computer.tick();

    let messages = env.slack.stored_messages();
    assert_eq!(messages.len(), 1, "expected 1 Slack DM, got: {messages:?}");
    assert_eq!(messages[0]["channel"], "D_OPERATOR");
    assert_eq!(messages[0]["metadata"]["event_type"], "instrukt_private");
    let text = messages[0]["text"].as_str().unwrap();
    assert!(
        text.contains("installation-inspector") && text.contains("platform"),
        "alert missing role/home: {text}"
    );
    assert!(
        text.contains("Host binary upgrade required"),
        "alert missing summary: {text}"
    );
    assert!(
        text.contains(&format!("Ref: t3:{}", env.session_id)),
        "alert missing session ref: {text}"
    );
    assert!(
        text.contains(&format!(
            "Link: https://example.test/threads/{}",
            env.session_id
        )),
        "alert missing deep link: {text}"
    );

    // (b) Repeating the same `(session, episode)` deduplicates with zero duplicate Slack posts.
    let repeat = env
        .computer
        .env
        .instrukt(cwd)
        .env("T3CODE_THREAD_ID", &env.session_id)
        .args([
            "events",
            "alert",
            "--episode",
            "host-upgrade:0.1.0",
            "--summary",
            "Host binary upgrade required",
        ])
        .assert()
        .success();
    let repeat_stdout = String::from_utf8_lossy(&repeat.get_output().stdout);
    assert!(
        repeat_stdout.starts_with("already alerted "),
        "unexpected repeat stdout: {repeat_stdout}"
    );
    env.computer.tick();
    assert_eq!(env.slack.stored_messages().len(), 1);

    // (c) A new `--episode` delivers a fresh alert.
    env.computer
        .env
        .instrukt(cwd)
        .env("T3CODE_THREAD_ID", &env.session_id)
        .args([
            "events",
            "alert",
            "--episode",
            "host-upgrade:0.2.0",
            "--summary",
            "Follow-up operator confirmation needed",
        ])
        .assert()
        .success();
    env.computer.tick();
    assert_eq!(env.slack.stored_messages().len(), 2);

    // (d) Refusals: focused worker (`builder`), coordinating `todo-orchestrator`,
    // coordinating `company-agent`, and unassigned callers are all refused with 0 new alerts.
    {
        let db = env.computer.db();
        let todo_id = "11112222333344445555666677778888";
        db.execute(
            "INSERT INTO todos (id, project, slug, kind, status, created_at, created_by, revision, catch_up, sequence)
             VALUES (?1, 'fork', 'sample', 'work', 'active', '2030-01-06T09:00:00Z', 'human', 1, 'none', 1)",
            [todo_id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO session_bindings (todo_id, role, attempt, runtime, semantic_key, session, worktree, evidence)
             VALUES (?1, 'builder', 1, 't3', 'k-builder', 't3:worker-builder', ?2, '{}')",
            instrukt_core::state_db::rusqlite::params![todo_id, cwd.to_string_lossy()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO session_bindings (todo_id, role, attempt, runtime, semantic_key, session, worktree, evidence)
             VALUES (?1, 'todo-orchestrator', 1, 't3', 'k-orch', 't3:worker-orch', ?2, '{}')",
            instrukt_core::state_db::rusqlite::params![todo_id, cwd.to_string_lossy()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO connected_conversations (company, connector, conversation, semantic_key, session, role)
             VALUES ('acme', 'slack', 'C1', 'conv-acme', 't3:company-conv', 'company-agent')",
            [],
        )
        .unwrap();
    }

    let event_count_before: i64 = env
        .computer
        .db()
        .query_row(
            "SELECT COUNT(*) FROM events WHERE name = 'runner.operator_attention_needed'",
            [],
            |row| row.get(0),
        )
        .unwrap();

    for (label, thread_id) in [
        ("builder", Some("worker-builder")),
        ("todo-orchestrator", Some("worker-orch")),
        ("company-agent", Some("company-conv")),
        ("unassigned-thread", Some("unknown-thread")),
        ("no-thread", None),
    ] {
        let mut cmd = env.computer.env.instrukt(cwd);
        cmd.env_remove("T3CODE_THREAD_ID");
        if let Some(id) = thread_id {
            cmd.env("T3CODE_THREAD_ID", id);
        }
        cmd.args([
            "events",
            "alert",
            "--episode",
            &format!("refused-{label}"),
            "--summary",
            "Should be refused",
        ])
        .assert()
        .failure();
    }

    env.computer.tick();
    let event_count_after: i64 = env
        .computer
        .db()
        .query_row(
            "SELECT COUNT(*) FROM events WHERE name = 'runner.operator_attention_needed'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(event_count_after, event_count_before);
    assert_eq!(env.slack.stored_messages().len(), 2);
}

// spec: project/instrukt/spec/feature/runner/anomaly-notification UC-AN4
#[test]
fn standing_session_waiting_for_input_alerts_once_and_suppresses_after_explicit_alert_in_same_run()
{
    let env = StandingAlertEnv::start();
    let cwd = env.computer.project.path();

    // (a) Transition the standing session to `needs-input` on its active run and tick twice.
    env.t3.set_status(&env.session_id, "running");
    env.t3.set_pending(&env.session_id, 1);
    env.computer.tick();
    env.computer.tick();

    let messages = env.slack.stored_messages();
    assert_eq!(
        messages.len(),
        1,
        "expected exactly one automatic wait alert across two ticks, got: {messages:?}"
    );
    assert_eq!(messages[0]["channel"], "D_OPERATOR");
    assert_eq!(messages[0]["metadata"]["event_type"], "instrukt_private");
    let wait_text = messages[0]["text"].as_str().unwrap();
    assert!(
        wait_text.contains("Standing session is waiting for operator input."),
        "wait alert missing summary: {wait_text}"
    );
    assert!(
        wait_text.contains(&format!("Ref: t3:{}", env.session_id)),
        "wait alert missing session ref: {wait_text}"
    );
    assert!(
        wait_text.contains(&format!(
            "Link: https://example.test/threads/{}",
            env.session_id
        )),
        "wait alert missing deep link: {wait_text}"
    );

    // (b) Move to a fresh run, alert explicitly first, then enter `needs-input` on that same run:
    // the explicit alert delivers once and the safety net suppresses any duplicate for that run.
    let next_run = format!("run:{}:2", env.session_id);
    env.t3
        .change(&env.session_id, "activeRunId", next_run.clone().into());
    env.t3
        .change(&env.session_id, "latestRunId", next_run.into());
    env.t3.set_status(&env.session_id, "running");
    env.t3.set_pending(&env.session_id, 0);

    env.computer
        .env
        .instrukt(cwd)
        .env("T3CODE_THREAD_ID", &env.session_id)
        .args([
            "events",
            "alert",
            "--episode",
            "explicit-turn-2",
            "--summary",
            "Please approve host cutover",
        ])
        .assert()
        .success();
    env.computer.tick();
    assert_eq!(env.slack.stored_messages().len(), 2);

    // Now the standing session pauses in `needs-input` on the exact same run.
    env.t3.set_pending(&env.session_id, 1);
    env.computer.tick();
    assert_eq!(
        env.slack.stored_messages().len(),
        2,
        "safety net must suppress duplicate wait alert when explicit alert already ran in the same turn"
    );
}
