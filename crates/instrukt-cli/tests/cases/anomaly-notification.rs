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

/// Withdraws `runner.notify` from the machine layer, returning the layer as it
/// was.
fn withdraw_notification(project: &Tracked) -> String {
    let path = project.env.instrukt_home().join("instrukt.yaml");
    let configured = std::fs::read_to_string(&path).unwrap();
    let mut settings: serde_yaml_ng::Value = serde_yaml_ng::from_str(&configured).unwrap();
    settings["runner"]
        .as_mapping_mut()
        .unwrap()
        .remove("notify");
    std::fs::write(path, serde_yaml_ng::to_string(&settings).unwrap()).unwrap();
    configured
}

// spec: project/instrukt/spec/feature/runner/anomaly-notification UC-AN1
#[test]
fn a_stopped_execution_is_visible_without_a_notification_command() {
    let (mut project, preparer) = dispatched_task();
    let configured = withdraw_notification(&project);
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

    // The work advances: its session records that the task failed. While that
    // conversation waits for the developer, the failure is in its thread.
    std::fs::write(
        project.env.instrukt_home().join("instrukt.yaml"),
        configured,
    )
    .unwrap();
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
    project.rt.set_status(&preparer, "needs-input");
    project.tick_at("2030-01-06T09:05:20Z");
    assert_eq!(
        status(&project)["stopped_executions"],
        serde_json::json!([])
    );
    assert!(project.rt.notifications().is_empty());

    // The conversation ended: nobody waits on it.
    project.rt.set_status(&preparer, "ended failed");
    project.tick_at("2030-01-06T09:06:20Z");
    assert_eq!(
        project.rt.notifications(),
        [format!("t3:{}", project.rt.native_id(&preparer))]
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
    assert_eq!(project.rt.started_count(), 1);
    assert_ne!(fake.native_id("s2"), old);
    assert!(project.rt.notifications().is_empty());
}

/// Routes `runner.notify` through company `acme`'s Slack connector to its
/// operator.
fn notify_the_operator_in_slack(
    env: &mut crate::common::TestEnv,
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
    let path = env.instrukt_home().join("instrukt.yaml");
    let mut settings: serde_yaml_ng::Value =
        serde_yaml_ng::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    settings["schema_version"] =
        serde_yaml_ng::Value::from(instrukt_core::config::GLOBAL_SCHEMA_VERSION);
    settings["runner"].as_mapping_mut().unwrap().insert(
        "notify".into(),
        serde_yaml_ng::from_str("{company: acme, connector: slack, target: operator@example.test}")
            .unwrap(),
    );
    std::fs::write(&path, serde_yaml_ng::to_string(&settings).unwrap()).unwrap();
    slack
}

// spec: project/instrukt/spec/feature/runner/anomaly-notification UC-AN2
#[test]
fn unattended_anomalies_deliver_through_company_slack_connector() {
    let (mut project, preparer) = dispatched_task();
    let slack = notify_the_operator_in_slack(&mut project.env);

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

/// A standing procedure of the `installation-inspector`, as a document.
fn inspecting_procedure() -> (&'static str, String) {
    let procedure = crate::fixtures::documented::snippet(
        "procedure",
        "Host Upgrade",
        "Inspect host release holds.",
        "role: installation-inspector\nsubscription_home: platform\nsubscriptions: [example.changed]\n",
        &[],
        "Inspect and alert the operator when needed.\n",
    );
    ("docs/domain/ops/procedure/host-upgrade.md", procedure)
}

/// Has `computer`, whose reader of `local` is prepared, start the session of
/// [`inspecting_procedure`], returned by its native id.
fn start_the_inspecting_session(
    computer: &crate::fixtures::event_transport::Computer,
    local: &crate::common::nats::NatsServer,
    t3: &crate::fixtures::t3::FakeT3,
) -> String {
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
    local.publish(
        instrukt_runner::transport::EventScope::Local.subject(),
        "init-standing-1",
        event.to_string().as_bytes(),
    );
    computer.tick();
    t3.threads().remove(0)
}

/// A computer whose runner has prepared its operator-alert reader and delivers
/// to the operator's Slack.
struct AlertingComputer {
    computer: crate::fixtures::event_transport::Computer,
    nats: crate::common::nats::NatsServer,
    t3: crate::fixtures::t3::FakeT3,
    slack: crate::fixtures::slack::FakeSlack,
}

impl AlertingComputer {
    fn new(documents: &[(&str, String)]) -> Self {
        let mut computer = crate::fixtures::event_transport::Computer::without_upstream(documents);
        let t3 = crate::fixtures::t3::FakeT3::create(&computer.env);
        let nats = crate::common::nats::NatsServer::new();
        computer.config(&nats, None);
        let slack = notify_the_operator_in_slack(&mut computer.env);
        computer.tick();
        Self {
            computer,
            nats,
            t3,
            slack,
        }
    }

    /// As [`Self::new`], with a standing `installation-inspector` session at
    /// work, returned by its native id.
    fn with_a_standing_session() -> (Self, String) {
        let env = Self::new(&[inspecting_procedure()]);
        let session = start_the_inspecting_session(&env.computer, &env.nats, &env.t3);
        (env, session)
    }

    /// The run each recorded wait or alert of a standing session names.
    fn attention_runs(&self) -> Vec<String> {
        let db = self.computer.db();
        let mut rows = db
            .prepare(
                "SELECT json_extract(payload, '$.run_id') FROM events
                 WHERE name = 'runner.operator_attention_needed' ORDER BY seq",
            )
            .unwrap();
        rows.query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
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
    let env = AlertingComputer::new(&[]);
    crate::fixtures::runtime::FakeRuntime::new(&env.computer.env, "rt", false)
        .open_session("unassigned");
    env.t3.change(
        "unassigned",
        "link",
        "https://example.test/threads/unassigned".into(),
    );
    // One request from the command line, one from a session, for one episode.
    let ask = |session: Option<&str>| {
        explicit(
            &env.computer.env,
            env.computer.project.path(),
            session,
            "backup",
            "  Review backup  ",
        )
    };
    ask(None);
    ask(Some("unassigned"));
    assert!(env.slack.stored_messages().is_empty());
    env.computer.tick();
    let messages = env.slack.stored_messages();
    let computer = env.computer.computer();
    insta::assert_json_snapshot!(
        messages
            .iter()
            .map(|message| redacted_dm(message, &computer, "[COMPUTER]"))
            .collect::<Vec<_>>(),
        @r#"
        [
          {
            "channel": "D_OPERATOR",
            "metadata": {
              "event_type": "instrukt_private",
              "event_payload": {}
            },
            "text": "Instrukt operator attention needed\nReview backup\nRef: computer:[COMPUTER]"
          },
          {
            "channel": "D_OPERATOR",
            "metadata": {
              "event_type": "instrukt_private",
              "event_payload": {}
            },
            "text": "Instrukt operator attention needed\nReview backup\nRef: t3:unassigned\nLink: https://example.test/threads/unassigned"
          }
        ]
        "#
    );
    ask(None);
    ask(Some("unassigned"));
    env.computer.tick();
    assert_eq!(env.slack.stored_messages(), messages);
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
    let slack = notify_the_operator_in_slack(&mut env);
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

// spec: project/instrukt/spec/feature/runner/anomaly-notification UC-AN4
#[test]
fn standing_session_waiting_for_input_alerts_once_and_suppresses_after_explicit_alert_in_same_run()
{
    let (env, session) = AlertingComputer::with_a_standing_session();
    // It waits for input, through two checks.
    env.t3.set_status(&session, "running");
    env.t3.set_pending(&session, 1);
    env.computer.tick();
    env.computer.tick();
    assert_eq!(env.slack.stored_messages().len(), 1);

    // In its next run it asks for the operator itself, then waits.
    env.t3.set_pending(&session, 0);
    env.t3.finish(&session, "idle", "Answered first wait");
    env.t3
        .person_sends(&env.computer.env, &session, "Proceed with cutover check");
    explicit(
        &env.computer.env,
        env.computer.project.path(),
        Some(&session),
        "explicit-turn-2",
        "Please approve host cutover",
    );
    env.t3.set_pending(&session, 1);
    env.computer.tick();
    insta::assert_json_snapshot!(
        env.slack
            .stored_messages()
            .iter()
            .map(|message| snapshot_dm(message, &session))
            .collect::<Vec<_>>(),
        @r#"
        [
          {
            "channel": "D_OPERATOR",
            "metadata": {
              "event_type": "instrukt_private",
              "event_payload": {}
            },
            "text": "Instrukt operator attention needed (installation-inspector · platform)\nStanding session is waiting for operator input.\nRef: t3:[SESSION]\nLink: https://example.test/threads/[SESSION]"
          },
          {
            "channel": "D_OPERATOR",
            "metadata": {
              "event_type": "instrukt_private",
              "event_payload": {}
            },
            "text": "Instrukt operator attention needed (installation-inspector · platform)\nPlease approve host cutover\nRef: t3:[SESSION]\nLink: https://example.test/threads/[SESSION]"
          }
        ]
        "#
    );
    // Each run raised one: the second wait found its run already alerted.
    let runs = env.attention_runs();
    assert_eq!(runs.len(), 2);
    assert_ne!(runs[0], runs[1]);
}

/// Changes the machine layer of `env`.
fn configure(env: &crate::common::TestEnv, change: impl FnOnce(&mut serde_yaml_ng::Value)) {
    let path = env.instrukt_home().join("instrukt.yaml");
    let mut settings: serde_yaml_ng::Value =
        serde_yaml_ng::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    change(&mut settings);
    std::fs::write(&path, serde_yaml_ng::to_string(&settings).unwrap()).unwrap();
}

/// Sets `runner.notify` of `env` to a command that appends what it is given to
/// the returned file, one line for each alert.
fn notify_by_command(env: &crate::common::TestEnv) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let received = env.path("notified.log");
    let command = env.path("notify.sh");
    std::fs::write(
        &command,
        format!(
            "#!/bin/sh\nprintf '%s|%s|%s\\n' \"$#\" \"$1\" \"${{2:-}}\" >> '{}'\n",
            received.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&command, std::fs::Permissions::from_mode(0o755)).unwrap();
    configure(env, |settings| {
        settings["runner"]["notify"] = command.to_str().unwrap().into();
    });
    received
}

// spec: project/instrukt/spec/feature/runner/anomaly-notification UC-AN5
#[test]
fn build_computer_operator_alerts_deliver_through_home_computer_notify_route() {
    use crate::fixtures::event_transport::Computer;
    let cluster = crate::common::nats::NatsServer::new();
    let home_local = crate::common::nats::NatsServer::new();
    let build_local = crate::common::nats::NatsServer::new();
    let mut home = Computer::without_upstream(&[]);
    home.config(&cluster, Some(&home_local));
    let slack = notify_the_operator_in_slack(&mut home.env);
    let mut build = Computer::without_upstream(&[inspecting_procedure()]);
    let build_t3 = crate::fixtures::t3::FakeT3::create(&build.env);
    build.config(&cluster, Some(&build_local));
    configure(&build.env, |settings| {
        settings["runner"]["build_computer"] = true.into();
    });
    build.env.set_env("INSTRUKT_NOW", "2030-01-08T03:00:00Z");

    // Both prepare their readers, and a standing session is at work on the
    // build computer.
    home.tick();
    build.tick();
    let session = start_the_inspecting_session(&build, &build_local, &build_t3);
    assert!(slack.stored_messages().is_empty());

    // Each kind of alert comes up on the build computer: a request, a session
    // that waits, too little disk space, and a home backup gone stale.
    let ask = |session: Option<&str>, episode: &str, summary: &str| {
        explicit(&build.env, build.project.path(), session, episode, summary)
    };
    ask(None, "upkeep", "Checkout upkeep needs review");
    build_t3.set_status(&session, "running");
    build_t3.set_pending(&session, 1);
    let available = instrukt_runner::capacity::available_bytes(&build.env.instrukt_home()).unwrap()
        / instrukt_core::config::BYTES_PER_GIB;
    configure(&build.env, |settings| {
        settings["runner"]["disk_headroom_floor"] = (available + 50).into();
        settings["backup"] = serde_yaml_ng::from_str(&format!(
            "endpoint: https://s3.example.test\nregion: auto\nbucket: bkt\naccess_key_id: '${{BK_KEY}}'\nsecret_access_key: '${{BK_SECRET}}'\nage_recipient: {}\n",
            age::x25519::Identity::generate().to_public()
        ))
        .unwrap();
    });
    let build_home = instrukt_core::home::Home::at_user_home(build.env.home().into());
    for name in ["BK_KEY", "BK_SECRET"] {
        instrukt_core::config::set_secret(&build_home, name, "s3-value").unwrap();
    }
    std::fs::write(
        build_home.backup_state_file(),
        r#"{"schema_version":1,"first_attempt_at":"2030-01-06T03:00:00Z","last_attempt_at":"2030-01-06T03:00:00Z","last_outcome":"ok","last_success_at":"2030-01-06T03:00:00Z","last_generation":"g1","last_error":null}"#,
    )
    .unwrap();
    build.tick();
    home.tick();
    let delivered = || {
        let mut texts: Vec<String> = slack
            .stored_messages()
            .iter()
            .map(|message| {
                let text = message["text"].as_str().unwrap();
                // What follows is measured on this disk.
                let stable = text.split(" occ=").next().unwrap();
                stable
                    .replace(&build.computer(), "[BUILD]")
                    .replace(&session, "[SESSION]")
            })
            .collect();
        texts.sort();
        texts
    };
    let alerts = delivered();
    insta::assert_snapshot!(alerts.join("\n--\n"), @"
    Instrukt anomaly alert
    Computer: [BUILD]
    Ref: backup:stale:[BUILD]
    --
    Instrukt anomaly alert
    Computer: [BUILD]
    Ref: disk-headroom computer=[BUILD]
    --
    Instrukt operator attention needed
    Checkout upkeep needs review
    Computer: Test computer ([BUILD])
    Ref: computer:[BUILD]
    --
    Instrukt operator attention needed (installation-inspector · platform)
    Standing session is waiting for operator input.
    Computer: Test computer ([BUILD])
    Ref: t3:[SESSION]
    Link: https://example.test/threads/[SESSION]
    ");

    // The same episodes go on, and one more comes up once the home computer's
    // route is a command. Then the build computer turns notifications off, and
    // after that gets a route of its own.
    let at_home = notify_by_command(&home.env);
    ask(None, "upkeep", "Checkout upkeep needs review");
    ask(
        Some(&session),
        "cutover",
        "$(touch pwned) approve the cutover",
    );
    build.tick();
    configure(&build.env, |settings| {
        settings["runner"]["notify"] = "off".into();
    });
    ask(None, "silenced", "Must stay silent");
    build.tick();
    let at_build = notify_by_command(&build.env);
    ask(None, "own-route", "Delivered on the build computer only");
    build.tick();
    home.tick();
    let received = |log: &std::path::Path| {
        std::fs::read_to_string(log)
            .unwrap()
            .replace(&build.computer(), "[BUILD]")
            .replace(&session, "[SESSION]")
    };
    insta::assert_snapshot!(received(&at_home), @"2|computer:[BUILD] t3:[SESSION]|https://example.test/threads/[SESSION]");
    insta::assert_snapshot!(received(&at_build), @"1|computer:[BUILD]|");
    assert_eq!(delivered(), alerts);
}
