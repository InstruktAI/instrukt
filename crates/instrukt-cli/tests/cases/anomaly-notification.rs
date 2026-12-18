//! `project/instrukt/spec/feature/runner/anomaly-notification`: a
//! task whose execution failed, and waits in no conversation, is reported
//! once through the runtime's notification facility by reference to the
//! session holding it. A conversation still waiting for the developer
//! keeps the failure in its thread; a run that ended without recording any
//! outcome is asked once to finish, then reported.
#![allow(clippy::unwrap_used, reason = "test: a failed step fails the test")]

use crate::fixtures::flavor;
use flavor::Tracked;

/// A project with an authorized one-off task due at 09:00, woken in its
/// preparing conversation at its time. Anomaly reporting is left at its
/// default: the runtime's own notification, which the fake runtime records.
fn dispatched_task() -> (Tracked, String) {
    let mut project = Tracked::new(true);
    let preparer = project.authorized_task("weekly-status", "2030-01-06T09:00:00Z", &[]);
    project.tick_at("2030-01-06T09:00:20Z");
    assert_eq!(project.rt.started_count(), 1, "{:?}", project.rt.calls());
    assert_eq!(project.rt.sent_count(&preparer), 1);
    (project, preparer)
}

fn check_configured_notification() {
    let (mut project, preparer) = dispatched_task();
    project.todo_in_session(
        &preparer,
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
    project.rt.set_status(&preparer, "needs-input");
    project.tick_at("2030-01-06T09:01:20Z");
    assert!(project.rt.notifications().is_empty());

    // The conversation ended: nobody waits on it.
    project.rt.set_status(&preparer, "ended failed");
    project.tick_at("2030-01-06T09:02:20Z");
    project.tick_at("2030-01-06T09:03:20Z");

    assert_eq!(
        project.rt.notifications(),
        [format!("t3:{}", project.rt.native_id(&preparer))]
    );
}

// spec: project/instrukt/spec/feature/runner/anomaly-notification UC-AN1
#[test]
fn a_stopped_execution_is_visible_without_a_notification_command() {
    let (mut project, preparer) = dispatched_task();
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
    project.rt.set_status(&preparer, "ended ok");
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
        [project.rt.native_id(&preparer),format!("t3:{}",project.rt.native_id(&preparer))],
    ).unwrap();
    project.tick_at("2030-01-06T09:04:20Z");
    let report = status(&project);
    assert_eq!(report["notification_configured"], false);
    assert_eq!(
        report["stopped_executions"][0]["session"],
        format!("t3:{}", project.rt.native_id(&preparer))
    );
    assert_eq!(report["stopped_executions"][0]["todo"], "weekly-status");
    assert!(project.rt.notifications().is_empty());
    project.todo_in_session(
        &preparer,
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
    let (mut project, preparer) = dispatched_task();
    project.rt.set_status(&preparer, "ended ok");
    let failure = project.rt.state_dir().join("send-failure");
    std::fs::write(&failure, "").unwrap();
    project.tick_at("2030-01-06T09:01:20Z");
    assert_eq!(project.rt.sent_count(&preparer), 1);
    assert!(project.rt.notifications().is_empty());

    std::fs::remove_file(failure).unwrap();
    project.tick_at("2030-01-06T09:02:20Z");
    assert_eq!(project.rt.sent_count(&preparer), 2);
    assert_eq!(project.rt.started_count(), 1);
    assert!(project.rt.notifications().is_empty());
}

#[test]
fn a_confirmed_gone_thread_is_replaced_for_an_eligible_execution() {
    let mut project = Tracked::new(true);
    flavor::change(&project, "parser");
    project.tick_at("2030-01-06T09:00:20Z");
    assert_eq!(project.rt.started_count(), 1);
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
fn unattended_anomalies_deliver_through_company_slack_connector() {
    let (mut project, preparer) = dispatched_task();
    let slack = setup_slack_alert_company(&mut project.env, "operator@example.test");

    let status_out = project
        .env
        .run(project.repo.path(), ["events", "status", "--json"])
        .success();
    let status: serde_json::Value =
        serde_json::from_slice(&status_out.get_output().stdout).unwrap();
    assert_eq!(status["notification_configured"], true);

    project.todo_in_session(
        &preparer,
        [
            "stamp",
            "weekly-status",
            "--task-outcome",
            "error",
            "--reason",
            "upstream timeout",
        ],
    );
    project.rt.set_status(&preparer, "ended failed");
    project.tick_at("2030-01-06T09:02:20Z");
    project.tick_at("2030-01-06T09:03:20Z");

    let messages = slack.stored_messages();
    assert_eq!(
        messages.len(),
        1,
        "expected exactly one DM alert, got: {messages:?}"
    );
    let native_id = project.rt.native_id(&preparer);
    insta::assert_json_snapshot!(snapshot_dm(&messages[0], &native_id), @r#"
    {
      "channel": "D_OPERATOR",
      "metadata": {
        "event_type": "instrukt_private",
        "event_payload": {}
      },
      "text": "Instrukt anomaly alert\nRef: t3:[SESSION]\nLink: https://example.test/threads/[SESSION]"
    }
    "#);
    assert_eq!(slack.conversations_open_calls(), 0);
}

fn snapshot_dm(message: &serde_json::Value, session_id: &str) -> serde_json::Value {
    redacted_dm(message, session_id, "[SESSION]")
}
fn redacted_dm(
    message: &serde_json::Value,
    session_id: &str,
    placeholder: &str,
) -> serde_json::Value {
    serde_json::json!({
        "channel": message["channel"],
        "metadata": message["metadata"],
        "text": message["text"].as_str().unwrap().replace(session_id,placeholder),
    })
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

fn explicit(
    env: &crate::common::TestEnv,
    cwd: &std::path::Path,
    session: Option<&str>,
    episode: &str,
    summary: &str,
) -> String {
    let mut command = env.instrukt(cwd);
    if let Some(session) = session {
        command.env("T3CODE_THREAD_ID", session);
    }
    let result = command
        .args([
            "events",
            "alert",
            "--episode",
            episode,
            "--summary",
            summary,
        ])
        .assert()
        .success();
    String::from_utf8(result.get_output().stdout.clone()).unwrap()
}

// spec: project/instrukt/spec/feature/runner/anomaly-notification UC-AN3
#[test]
fn explicit_operator_attention_reaches_the_operator_once_per_episode() {
    let env = StandingAlertEnv::start();
    let send = || {
        explicit(
            &env.computer.env,
            env.computer.project.path(),
            None,
            "backup",
            "  Review backup  ",
        )
    };
    send();
    assert!(env.slack.stored_messages().is_empty());
    env.computer.tick();
    let messages = env.slack.stored_messages();
    assert_eq!(messages.len(), 1);
    insta::assert_json_snapshot!(redacted_dm(&messages[0], &env.computer.computer(), "[COMPUTER]"), @r#"
    {
      "channel": "D_OPERATOR",
      "metadata": {
        "event_type": "instrukt_private",
        "event_payload": {}
      },
      "text": "Instrukt operator attention needed\nReview backup\nRef: computer:[COMPUTER]"
    }
    "#);
    send();
    env.computer.tick();
    assert_eq!(env.slack.stored_messages(), messages);
}

#[test]
fn an_unassigned_session_delivers_its_own_reference_and_link() {
    let env = StandingAlertEnv::start();
    let runtime = crate::fixtures::runtime::FakeRuntime::new(&env.computer.env, "rt", false);
    runtime.open_session("unassigned");
    env.t3.change(
        "unassigned",
        "link",
        "https://example.test/threads/unassigned".into(),
    );
    explicit(
        &env.computer.env,
        env.computer.project.path(),
        Some("unassigned"),
        "review",
        "Review required",
    );
    env.computer.tick();
    let messages = env.slack.stored_messages();
    assert_eq!(messages.len(), 1);
    insta::assert_snapshot!(messages[0]["text"].as_str().unwrap(), @"
    Instrukt operator attention needed
    Review required
    Ref: t3:unassigned
    Link: https://example.test/threads/unassigned
    ");
}

#[test]
fn without_event_transport_a_repeated_request_remains_pending() {
    let mut env = crate::common::TestEnv::new();
    std::fs::create_dir_all(env.instrukt_home()).unwrap();
    std::fs::write(
        env.instrukt_home().join("instrukt.yaml"),
        format!(
            "schema_version: {}\nrunner: {{}}\n",
            instrukt_core::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let slack = setup_slack_alert_company(&mut env, "operator@example.test");
    let send = || explicit(&env, &env.path(""), None, "offline", "Review needed");
    let first = send();
    let repeated = send();
    let db = instrukt_core::state_db::rusqlite::Connection::open(
        env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap();
    let (id, count): (String, usize) = db.query_row(
        "SELECT id,count(*) FROM events WHERE publication_state='pending' AND json_extract(payload,'$.episode')='offline'",
        [],
        |row| Ok((row.get(0)?,row.get(1)?)),
    ).unwrap();
    assert_eq!(count, 1);
    insta::assert_snapshot!(first.replace(&id, "[ID]"), @"alerted [ID]");
    insta::assert_snapshot!(repeated.replace(&id, "[ID]"), @"already alerted [ID]");
    assert!(slack.stored_messages().is_empty());
}

#[test]
fn a_bound_standing_session_preserves_its_link_and_episode() {
    let env = StandingAlertEnv::start();
    let cwd = env.computer.project.path();

    let send = || {
        explicit(
            &env.computer.env,
            cwd,
            Some(&env.session_id),
            "host-upgrade:0.1.0",
            "Host binary upgrade required",
        )
    };
    let first_stdout = send();
    let event_id: String = env
        .computer
        .db()
        .query_row(
            "SELECT id FROM events WHERE name = 'runner.operator_attention_needed' LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    insta::assert_snapshot!(
        first_stdout.replace(&event_id, "[EVENT_ID]"),
        @"alerted [EVENT_ID]"
    );
    env.computer.tick();

    let messages = env.slack.stored_messages();
    assert_eq!(messages.len(), 1, "expected 1 Slack DM, got: {messages:?}");
    insta::assert_json_snapshot!(snapshot_dm(&messages[0], &env.session_id), @r#"
    {
      "channel": "D_OPERATOR",
      "metadata": {
        "event_type": "instrukt_private",
        "event_payload": {}
      },
      "text": "Instrukt operator attention needed (installation-inspector · platform)\nHost binary upgrade required\nRef: t3:[SESSION]\nLink: https://example.test/threads/[SESSION]"
    }
    "#);

    let repeat_stdout = send();
    insta::assert_snapshot!(
        repeat_stdout.replace(&event_id, "[EVENT_ID]"),
        @"already alerted [EVENT_ID]"
    );
    env.computer.tick();
    assert_eq!(env.slack.stored_messages().len(), 1);
}

#[test]
fn a_focused_builder_cannot_record_or_deliver_an_alert() {
    let mut project = Tracked::new(false);
    project.todo([
        "create",
        "sample",
        "Improve parser.",
        "--kind",
        "change",
        "--approved",
    ]);
    project
        .env
        .instrukt(project.repo.path())
        .env("T3CODE_THREAD_ID", "lead")
        .args(["todo", "work", "sample"])
        .assert()
        .success();
    project.native_worker(
        "sample",
        "builder",
        "acme/procedure/build",
        "lead",
        "worker-builder",
    );
    let slack = setup_slack_alert_company(&mut project.env, "operator@example.test");
    project.tick();
    project
        .env
        .instrukt(project.repo.path())
        .env("T3CODE_THREAD_ID", "worker-builder")
        .args([
            "events",
            "alert",
            "--episode",
            "refused-builder",
            "--summary",
            "Should be refused",
        ])
        .assert()
        .failure();
    project.tick();
    let db = instrukt_core::state_db::rusqlite::Connection::open(
        project.env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap();
    let count: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM events WHERE json_extract(payload,'$.episode')='refused-builder'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
    assert!(slack.stored_messages().is_empty());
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
    insta::assert_json_snapshot!(snapshot_dm(&messages[0], &env.session_id), @r#"
    {
      "channel": "D_OPERATOR",
      "metadata": {
        "event_type": "instrukt_private",
        "event_payload": {}
      },
      "text": "Instrukt operator attention needed (installation-inspector · platform)\nStanding session is waiting for operator input.\nRef: t3:[SESSION]\nLink: https://example.test/threads/[SESSION]"
    }
    "#);

    let first_wait_run_id: String = env
        .computer
        .db()
        .query_row(
            "SELECT json_extract(payload, '$.run_id') FROM events
             WHERE name = 'runner.operator_attention_needed'
             ORDER BY seq ASC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();

    // (b) End the first turn and open a fresh run via a real user message, alert explicitly first,
    // then enter `needs-input` on that same new run: the explicit alert delivers once and the
    // safety net suppresses any duplicate for that run.
    env.t3.set_pending(&env.session_id, 0);
    env.t3
        .finish(&env.session_id, "idle", "Answered first wait");
    env.t3.person_sends(
        &env.computer.env,
        &env.session_id,
        "Proceed with cutover check",
    );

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
    let explicit_run_id: String = env
        .computer
        .db()
        .query_row(
            "SELECT json_extract(payload, '$.run_id') FROM events
             WHERE name = 'runner.operator_attention_needed'
             ORDER BY seq DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_ne!(
        explicit_run_id, first_wait_run_id,
        "fresh turn must advance the projected run_id so same-run suppression is non-vacuous"
    );
    env.computer.tick();
    assert_eq!(env.slack.stored_messages().len(), 2);

    // Now the standing session pauses in `needs-input` on the exact same new run.
    env.t3.set_pending(&env.session_id, 1);
    env.computer.tick();
    let total_attention_events: i64 = env
        .computer
        .db()
        .query_row(
            "SELECT COUNT(*) FROM events WHERE name = 'runner.operator_attention_needed'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        total_attention_events, 2,
        "safety net must suppress a duplicate wait event for the already-alerted run"
    );
    assert_eq!(
        env.slack.stored_messages().len(),
        2,
        "safety net must suppress duplicate wait alert when explicit alert already ran in the same turn"
    );
}

fn bind_curator_in_env(
    env: &StandingAlertEnv,
    session_id: &str,
    digest_char: char,
    link: Option<&str>,
) {
    let runtime = crate::fixtures::runtime::FakeRuntime::new(&env.computer.env, "rt", false);
    runtime.open_session(session_id);
    if let Some(link) = link {
        env.t3.change(session_id, "link", link.into());
    }
    let home = instrukt_core::home::Home::at_user_home(env.computer.env.home().to_path_buf());
    let platform_dir = home.platform_dir();
    std::fs::create_dir_all(&platform_dir).unwrap();
    let key = format!("instrukt:feedback:{}", digest_char.to_string().repeat(64));
    env.computer
        .db()
        .execute(
            "INSERT INTO runtime_bindings(runtime,semantic_key,kind,project,subject,session,display_title,checkout,accepted,generation)
             VALUES('t3',?1,'feedback',NULL,?1,?2,'Product feedback digest',?3,1,1)",
            instrukt_core::state_db::rusqlite::params![
                key,
                format!("t3:{session_id}"),
                platform_dir.to_string_lossy(),
            ],
        )
        .unwrap();
}

#[test]
fn missing_digest_route_leaves_episode_open() {
    let env = StandingAlertEnv::start();
    let session_id = "curator-missing-route";
    let expected_link = "https://example.test/threads/curator-missing-route";
    bind_curator_in_env(&env, session_id, 'a', Some(expected_link));

    // Remove the explicit runner.notify route (`off`).
    let path = env.computer.env.instrukt_home().join("instrukt.yaml");
    let mut settings: serde_yaml_ng::Value =
        serde_yaml_ng::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    settings["runner"].as_mapping_mut().unwrap().insert(
        serde_yaml_ng::Value::from("notify"),
        serde_yaml_ng::Value::from("off"),
    );
    std::fs::write(&path, serde_yaml_ng::to_string(&settings).unwrap()).unwrap();

    // First attempt without an explicit route must fail with a retry door and record no event.
    let refused = env
        .computer
        .env
        .instrukt(env.computer.project.path())
        .env("T3CODE_THREAD_ID", session_id)
        .args(["events", "alert", "--feedback-digest"])
        .assert()
        .failure();
    insta::assert_snapshot!(
        "digest_alert_missing_route",
        String::from_utf8_lossy(&refused.get_output().stderr)
    );
    let recorded: i64 = env
        .computer
        .db()
        .query_row(
            "SELECT COUNT(*) FROM events WHERE json_extract(payload,'$.episode')=?1",
            [instrukt_runner::standing::FEEDBACK_DIGEST_EPISODE],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(recorded, 0, "missing route must leave the episode open");

    // Restore explicit Slack connector route and retry the exact same command in the same session.
    set_connector_notify(&env.computer.env, "operator@example.test");
    let retry = env
        .computer
        .env
        .instrukt(env.computer.project.path())
        .env("T3CODE_THREAD_ID", session_id)
        .args(["events", "alert", "--feedback-digest"])
        .assert()
        .success();
    let event_id: String = env
        .computer
        .db()
        .query_row(
            "SELECT id FROM events WHERE json_extract(payload,'$.episode')=?1",
            [instrukt_runner::standing::FEEDBACK_DIGEST_EPISODE],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&retry.get_output().stdout),
        format!("alerted {event_id}\n")
    );

    env.computer.tick();
    let messages = env.slack.stored_messages();
    assert_eq!(
        messages.len(),
        1,
        "expected 1 Slack digest alert, got: {messages:?}"
    );
    let text = messages[0]["text"].as_str().unwrap();
    let _ = expected_link;
    insta::assert_snapshot!("digest_alert_slack_missing_route_retry", text);
}

#[test]
fn invalid_digest_link_allows_same_episode_retry() {
    let env = StandingAlertEnv::start();
    let session_id = "curator-invalid-link";
    bind_curator_in_env(&env, session_id, 'b', Some("javascript:alert(1)"));

    // Non-http(s) link must fail before append and leave the episode open.
    let refused = env
        .computer
        .env
        .instrukt(env.computer.project.path())
        .env("T3CODE_THREAD_ID", session_id)
        .args(["events", "alert", "--feedback-digest"])
        .assert()
        .failure();
    insta::assert_snapshot!(
        "digest_alert_invalid_link",
        String::from_utf8_lossy(&refused.get_output().stderr)
    );
    let recorded: i64 = env
        .computer
        .db()
        .query_row(
            "SELECT COUNT(*) FROM events WHERE json_extract(payload,'$.episode')=?1",
            [instrukt_runner::standing::FEEDBACK_DIGEST_EPISODE],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(recorded, 0, "invalid link must not consume the episode");
    env.computer.tick();
    assert!(env.slack.stored_messages().is_empty());

    // Restore a valid https link and retry in the exact same session.
    let valid_link = "https://example.test/threads/curator-invalid-link";
    env.t3.change(session_id, "link", valid_link.into());
    let retry = env
        .computer
        .env
        .instrukt(env.computer.project.path())
        .env("T3CODE_THREAD_ID", session_id)
        .args(["events", "alert", "--feedback-digest"])
        .assert()
        .success();
    let event_id: String = env
        .computer
        .db()
        .query_row(
            "SELECT id FROM events WHERE json_extract(payload,'$.episode')=?1",
            [instrukt_runner::standing::FEEDBACK_DIGEST_EPISODE],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&retry.get_output().stdout),
        format!("alerted {event_id}\n")
    );

    env.computer.tick();
    let messages = env.slack.stored_messages();
    assert_eq!(
        messages.len(),
        1,
        "expected 1 Slack digest alert, got: {messages:?}"
    );
    insta::assert_snapshot!(
        "digest_alert_slack_invalid_link_retry",
        messages[0]["text"].as_str().unwrap()
    );
}

#[test]
fn repeated_digest_alert_deduplicates_on_same_episode() {
    let env = StandingAlertEnv::start();
    let session_id = "curator-dedupe";
    bind_curator_in_env(
        &env,
        session_id,
        'c',
        Some("https://example.test/threads/curator-dedupe"),
    );

    let first = env
        .computer
        .env
        .instrukt(env.computer.project.path())
        .env("T3CODE_THREAD_ID", session_id)
        .args(["events", "alert", "--feedback-digest"])
        .assert()
        .success();
    let event_id: String = env
        .computer
        .db()
        .query_row(
            "SELECT id FROM events WHERE json_extract(payload,'$.episode')=?1",
            [instrukt_runner::standing::FEEDBACK_DIGEST_EPISODE],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&first.get_output().stdout),
        format!("alerted {event_id}\n")
    );

    let repeated = env
        .computer
        .env
        .instrukt(env.computer.project.path())
        .env("T3CODE_THREAD_ID", session_id)
        .args(["events", "alert", "--feedback-digest"])
        .assert()
        .success();
    assert_eq!(
        String::from_utf8_lossy(&repeated.get_output().stdout),
        format!("already alerted {event_id}\n")
    );
    env.computer.tick();
    assert_eq!(env.slack.stored_messages().len(), 1);
}
