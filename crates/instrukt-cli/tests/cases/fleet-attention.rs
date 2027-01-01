//! `project/instrukt/spec/feature/runner/fleet-attention`: a project's
//! stuck work wakes the standing procedure subscribed to fleet attention,
//! through the real binary's ticks, its local event log and the fake T3
//! host; healthy, person-waiting, helper-waiting and released work wake no
//! one.
#![allow(clippy::unwrap_used, reason = "test: a failed step fails the test")]

use crate::fixtures::documented;
use crate::fixtures::flavor::Tracked;
use crate::fixtures::runtime::{self, FakeT3};
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug, SessionRef, TodoSlug};
use instrukt_runner::events::{Event, EventEnvelope, EventRef, ReferenceKind};
use instrukt_todos::activity::{ActionOutcome, ActivityStore, EntryScope, GovernedAction};

const PROCEDURE: &str = "docs/domain/acme/procedure/attend.md";

/// A developer's project with todos on (and runner events active via `runner.runtime`),
/// whose published standing procedure subscribes to fleet attention in the project.
fn attended() -> Tracked {
    let project = Tracked::new(true);
    project.repo.write(
        PROCEDURE,
        &documented::snippet(
            "procedure",
            "Attend",
            "Attend to the project's fleet.",
            "role: attender\nsubscription_home: project\nsubscriptions:\n  - runner.attention.*\n",
            &[],
            "Read the current record and attend to the condition.\n",
        ),
    );
    project.repo.commit("docs: attend to the fleet");
    documented::sync(&project.env, &project.repo);
    if !project.repo.git(["status", "--porcelain"]).is_empty() {
        project
            .repo
            .commit("fixture: include generated publication files");
    }
    project
}

fn change(project: &Tracked, slug: &str) {
    project.todo([
        "create",
        slug,
        "Improve the parser.",
        "--kind",
        "change",
        "--approved",
    ]);
}

fn db(project: &Tracked) -> instrukt_core::state_db::rusqlite::Connection {
    instrukt_core::state_db::rusqlite::Connection::open(
        project.env.instrukt_home().join("state/instrukt.db"),
    )
    .unwrap()
}

/// Every logged fleet-attention envelope, oldest first.
fn attention(project: &Tracked) -> Vec<EventEnvelope> {
    let db = db(project);
    let mut statement = db
        .prepare("SELECT envelope FROM events WHERE name LIKE 'runner.attention.%' ORDER BY seq")
        .unwrap();
    statement
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|envelope| EventEnvelope::decode(&envelope.unwrap()).unwrap())
        .collect()
}

/// The typed producer event an envelope carries: its type selects the
/// variant and its data fills the fields.
fn typed(envelope: &EventEnvelope) -> Event {
    let mut data = envelope.data.clone();
    data.insert("event".into(), envelope.event_type.clone().into());
    serde_json::from_value(serde_json::Value::Object(data)).unwrap()
}

/// A developer's own session takes `todo` up in its retained worktree,
/// from the session `from` that released it.
fn take_up(project: &Tracked, fake: &FakeT3, todo: &str, from: &str) {
    let worktree = fake.worktree(from);
    project
        .env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", fake.native_id(from))
        .args(["todo", "update", todo, "--unclaim"])
        .assert()
        .success();
    let start = project
        .env
        .command(std::path::Path::new("t3"), project.repo.path())
        .args([
            "thread",
            "start",
            "--title",
            &format!("todo-owner · {todo}"),
            "--",
            project.repo.path().to_str().unwrap(),
            "Developer takes the work up.",
        ])
        .output()
        .unwrap();
    assert!(start.status.success());
    let second = String::from_utf8(start.stdout).unwrap().trim().to_owned();
    let branch = project.env.git(&worktree, ["branch", "--show-current"]);
    fake.change(&second, "worktreePath", worktree.to_str().unwrap().into());
    fake.change(&second, "branch", branch.into());
    let proof = runtime::placement_evidence(
        &project.env,
        &runtime::NativePlacement {
            cwd: &worktree,
            slug: todo,
            role: "todo-owner",
            session: &second,
        },
    );
    project
        .env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", &second)
        .args(["todo", "work", todo, "--placement-evidence", "-"])
        .write_stdin(proof)
        .assert()
        .success();
}

/// The orchestrator session `from` dispatches `todo`'s planner into its
/// worktree, as a native child the work record holds live.
fn dispatch_planner(project: &Tracked, fake: &FakeT3, todo: &str, from: &str) {
    let worktree = fake.worktree(from);
    let caller = fake.native_id(from);
    let out = project
        .env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", &caller)
        .args(["todo", "attempt", todo, "--role", "planner"])
        .args(["--procedure", "acme/procedure/plan", "--args", todo])
        .args(["--brief", "-"])
        .write_stdin("Plan the parser.")
        .assert()
        .success();
    let attempt: serde_json::Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    project.rt.open_session("planner-1");
    project
        .env
        .instrukt(&worktree)
        .env("T3CODE_THREAD_ID", &caller)
        .args(["todo", "bind", todo, "--role", "planner"])
        .args(["--attempt", &attempt["attempt"].to_string()])
        .args(["--session", "t3:planner-1"])
        .args(["--worktree", worktree.to_str().unwrap()])
        .args(["--branch", attempt["branch"].as_str().unwrap()])
        .args(["--base", attempt["base"].as_str().unwrap()])
        .assert()
        .success();
}

/// The session holding `todo`'s execution, as the runner watches it.
fn holder(project: &Tracked, todo: &str) -> String {
    db(project)
        .query_row(
            "SELECT e.session FROM executions e JOIN todos t ON t.id = e.todo_id WHERE t.slug = ?1",
            [todo],
            |row| row.get(0),
        )
        .unwrap()
}

/// The sessions each attention event was delivered to.
fn deliveries(project: &Tracked) -> Vec<(String, String)> {
    let db = db(project);
    let mut statement = db
        .prepare(
            "SELECT d.event_id, d.target FROM standing_deliveries d
             JOIN events e ON e.id = d.event_id
             WHERE e.name LIKE 'runner.attention.%' AND d.state = 'delivered'
             ORDER BY d.rowid",
        )
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

// spec: project/instrukt/spec/feature/runner/fleet-attention UC-FA1
#[test]
fn a_developers_stuck_work_is_attended_to_without_their_watching() {
    let project = attended();
    let fake = FakeT3::create(&project.env);
    // Four dispatched todos: `gate` reaches a person's approval, `handed`
    // is released by its session to a developer's, `helped` ends its turn
    // while the planner it dispatched works, and `tokens` keeps running,
    // first parked on a worker it delegated.
    for slug in ["gate", "handed", "helped", "tokens"] {
        change(&project, slug);
    }
    project.tick();
    project.tick();
    let (gate, handed, helped, tokens) = ("s1", "s2", "s3", "s4");

    project.todo(["artifacts", "write", "gate", "prd", "Keep parser depth."]);
    project.todo([
        "artifacts",
        "write",
        "gate",
        "prd-review-findings",
        "Approve current requirements.",
    ]);
    project.todo_as(
        "prd-reviewer-1",
        [
            "stamp",
            "gate",
            "--verdict",
            "approve",
            "--phase",
            "prd_review",
        ],
    );
    take_up(&project, &fake, "handed", handed);
    dispatch_planner(&project, &fake, "helped", helped);
    fake.set_status(helped, "completed");
    let briefed = fake.message_count(helped);
    fake.set_pending(gate, 1);
    fake.set_pending(handed, 1);
    fake.park_on_delegate(tokens, "verifier · tokens");
    project.tick();
    project.tick();
    let started = fake.threads().len();
    let quiet = (attention(&project), started);

    let waiting = holder(&project, "tokens");
    fake.set_status(tokens, "running");
    fake.change(tokens, "pendingBackgroundTasks", serde_json::json!([]));
    fake.set_pending(tokens, 1);
    project.tick();
    project.tick();
    let woken = (attention(&project), deliveries(&project));
    project.tick();
    let again = (attention(&project).len(), deliveries(&project).len());
    let recovered = fake.message_count(helped) - briefed;

    assert_eq!(quiet, (Vec::new(), started));
    let (events, delivered) = woken;
    assert_eq!(events.len(), 1);
    let event = &events[0];
    assert_eq!(
        event.subject,
        EventRef::new(ReferenceKind::Todo, "tokens").unwrap()
    );
    let Event::AttentionInputWaiting { todo, session, .. } = typed(event) else {
        panic!("not an input wait: {event:?}");
    };
    assert_eq!(
        (todo, session),
        (
            TodoSlug::parse("tokens").unwrap(),
            SessionRef::parse(&waiting).unwrap()
        )
    );
    assert_eq!(delivered.len(), 1);
    assert_eq!(delivered[0].0, event.id);
    assert_eq!(fake.threads().len(), started + 1);
    assert_eq!(again, (1, 1));
    assert_eq!(recovered, 0, "{}", fake.messages(helped));
}

fn push_remote_commit(
    upstream: &crate::common::Repo,
    file: &str,
    content: &str,
    message: &str,
) -> CommitSha {
    upstream.write(file, content);
    upstream.commit(message);
    upstream.git(["push", "--quiet", "origin", "main"]);
    CommitSha::parse(&upstream.git(["rev-parse", "HEAD"])).unwrap()
}

fn main_advanced_events(project: &Tracked) -> Vec<EventEnvelope> {
    attention(project)
        .into_iter()
        .filter(|e| matches!(typed(e), Event::AttentionMainAdvanced { .. }))
        .collect()
}

#[test]
fn canonical_main_advance_wakes_fleet_attention_only_with_active_manual_hold() {
    let project = attended();
    let fake = FakeT3::create(&project.env);
    project.repo.git(["push", "--quiet", "origin", "main"]);
    let origin = project.repo.git(["remote", "get-url", "origin"]);
    let upstream = project
        .env
        .clone_repo(std::path::Path::new(&origin), "upstream");

    // 1. Advance origin/main with no manual hold -> checkout advances, zero main_advanced events.
    let head_no_hold = push_remote_commit(&upstream, "f1.txt", "v1\n", "feat: one");
    project.tick();
    assert_eq!(
        project.repo.git(["rev-parse", "HEAD"]),
        head_no_hold.as_str()
    );
    assert!(main_advanced_events(&project).is_empty());

    // 2. Place an active manual hold, advance origin/main -> emits once and delivers to standing attender.
    change(&project, "waits-on-main");
    project.todo([
        "update",
        "waits-on-main",
        "--hold",
        "--reason",
        "Waits for branch merge on origin/main.",
        "--needs-human",
        "false",
    ]);
    // Drain the hold_placed event so we isolate the main_advanced delivery cleanly.
    project.tick();
    let head_with_hold = push_remote_commit(&upstream, "f2.txt", "v2\n", "feat: two");
    project.tick();
    let events = main_advanced_events(&project);
    assert_eq!(events.len(), 1);
    let event = &events[0];
    assert_eq!(
        event.subject,
        EventRef::new(ReferenceKind::RepositoryRef, "demo/main").unwrap()
    );
    let Event::AttentionMainAdvanced {
        project: slug,
        previous,
        head,
    } = typed(event)
    else {
        panic!("expected AttentionMainAdvanced: {event:?}");
    };
    assert_eq!(
        (slug, previous, head),
        (
            ProjectSlug::parse("demo").unwrap(),
            head_no_hold,
            head_with_hold.clone()
        )
    );
    let delivered_for_event: Vec<_> = deliveries(&project)
        .into_iter()
        .filter(|(id, _)| id == &event.id)
        .collect();
    assert_eq!(delivered_for_event.len(), 1);
    let threads_after = fake.threads().len();

    // 3. Re-tick on unchanged head -> no duplicate event or delivery.
    project.tick();
    assert_eq!(main_advanced_events(&project).len(), 1);
    assert_eq!(
        deliveries(&project)
            .into_iter()
            .filter(|(id, _)| id == &event.id)
            .count(),
        1
    );
    assert_eq!(fake.threads().len(), threads_after);

    // 4. Release the manual hold and advance origin/main again -> stays quiet for main_advanced.
    project.todo(["update", "waits-on-main", "--release"]);
    let head_after_release = push_remote_commit(&upstream, "f3.txt", "v3\n", "feat: three");
    project.tick();
    assert_eq!(
        project.repo.git(["rev-parse", "HEAD"]),
        head_after_release.as_str()
    );
    assert_eq!(main_advanced_events(&project).len(), 1);
}

#[test]
fn a_raise_uses_the_checkout_and_requires_all_its_todos_to_be_active() {
    let project = Tracked::new(false);
    change(&project, "first");
    change(&project, "second");
    db(&project).execute(
        "INSERT INTO procedure_responsibilities(responsibility,procedure,exact_home,generation,semantic_key,checkout,declaration,request,session)
         VALUES ('attend','acme/procedure/attend','project:other',1,'attend',?1,?2,'{}','t3:raiser')",
        instrukt_core::state_db::rusqlite::params![project.env.path("other").to_string_lossy(),r#"{"role":"sdlc-coordinator"}"#],
    ).unwrap();
    let raise = |other: &str| {
        project
            .env
            .instrukt(project.repo.path())
            .env("T3CODE_THREAD_ID", "raiser")
            .args([
                "events",
                "raise",
                "second",
                other,
                "--obligation",
                "Resolve overlap",
            ])
            .assert()
    };
    let before = attention(&project);
    raise("foreign").failure();
    assert_eq!(attention(&project), before);
    raise("first").success();
    let after = attention(&project);
    assert_eq!(after.len(), before.len() + 1);
    let event = &after[before.len()];
    let selected = ProjectSlug::parse("demo").unwrap();
    assert_eq!(
        event.home,
        instrukt_runner::events::EventHome::Project(selected.clone())
    );
    assert_eq!(
        event.subject,
        EventRef::new(ReferenceKind::Todo, "second").unwrap()
    );
    assert!(
        event
            .related
            .contains(&EventRef::new(ReferenceKind::Session, "t3:raiser").unwrap())
    );
    assert!(
        event
            .related
            .contains(&EventRef::new(ReferenceKind::Todo, "first").unwrap())
    );

    let home = Home::at_user_home(project.env.home().to_path_buf());
    let raises: Vec<_> = ActivityStore::read_all(&home)
        .unwrap()
        .governed_actions
        .into_iter()
        .filter(|row| row.action == GovernedAction::EventsRaise)
        .map(|row| (row.scope, row.outcome))
        .collect();
    let scope = EntryScope::Project(selected);
    assert_eq!(
        raises,
        [
            (scope.clone(), ActionOutcome::Failed),
            (scope, ActionOutcome::Completed)
        ]
    );
}

fn adhoc_events(project: &Tracked) -> Vec<EventEnvelope> {
    attention(project)
        .into_iter()
        .filter(|e| matches!(typed(e), Event::AttentionAdhocTurnEnded { .. }))
        .collect()
}

struct AdhocTurnFields {
    project: ProjectSlug,
    computer: instrukt_core::machine::MachineId,
    environment: Option<String>,
    computer_name: Option<String>,
    session: SessionRef,
    turn: instrukt_core::ids::RunId,
}

fn adhoc_turn_fields(envelope: &EventEnvelope) -> AdhocTurnFields {
    match typed(envelope) {
        Event::AttentionAdhocTurnEnded {
            project,
            computer,
            environment,
            computer_name,
            session,
            turn,
        } => Some(AdhocTurnFields {
            project,
            computer,
            environment,
            computer_name,
            session,
            turn,
        }),
        _ => None,
    }
    .unwrap()
}

fn start_ad_hoc_thread(project: &Tracked, title: &str, prompt: &str) -> String {
    let start = project
        .env
        .command(std::path::Path::new("t3"), project.repo.path())
        .args([
            "thread",
            "start",
            "--title",
            title,
            "--",
            project.repo.path().to_str().unwrap(),
            prompt,
        ])
        .output()
        .unwrap();
    assert!(
        start.status.success(),
        "t3 thread start failed: {}",
        String::from_utf8_lossy(&start.stderr)
    );
    String::from_utf8(start.stdout).unwrap().trim().to_owned()
}

struct ServiceProcess(std::process::Child);

impl ServiceProcess {
    fn start(project: &Tracked) -> Self {
        Self(
            project
                .env
                .instrukt_process(&project.env.path(""))
                .arg("run")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        )
    }

    fn stop(mut self) {
        if self.0.try_wait().unwrap().is_none() {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

impl Drop for ServiceProcess {
    fn drop(&mut self) {
        if self.0.try_wait().unwrap().is_none() {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

fn set_runner_setting(project: &Tracked, key: &str, value: serde_yaml_ng::Value) {
    let path = project.env.instrukt_home().join("instrukt.yaml");
    let mut global: serde_yaml_ng::Mapping =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let runner = global
        .get_mut("runner")
        .and_then(serde_yaml_ng::Value::as_mapping_mut)
        .unwrap();
    runner.insert(key.into(), value);
    instrukt_core::fsx::write(&path, serde_yaml_ng::to_string(&global).unwrap().as_bytes())
        .unwrap();
}

// spec: project/instrukt/spec/feature/runner/fleet-attention UC-FA2
#[test]
fn an_eligible_ad_hoc_turn_ending_wakes_the_home_coordinator_once_across_local_and_linked_sessions()
{
    assert_local_ad_hoc_turn_endings();
    assert_linked_build_computer_ad_hoc_turn_endings();
}

fn assert_local_ad_hoc_turn_endings() {
    use crate::common::clock::OperatorClock;
    use crate::common::wait_until;
    use std::time::Duration;

    let mut project = attended();
    let _clock = OperatorClock::on(&mut project.env, "2026-11-06T10:05:00Z");

    // Pre-cutover historical ad hoc thread finished long before the watch starts.
    let historical = start_ad_hoc_thread(&project, "Old exploration", "Look at old logs.");
    project
        .rt
        .fake()
        .finish_turn(&historical, "completed", "2026-11-06T09:00:00Z");

    let _service = ServiceProcess::start(&project);
    wait_until("watch synchronizes", Duration::from_secs(30), || {
        project.rt.fake().watched()
    });
    // Wait for initial cutover to be recorded on startup.
    wait_until("cutover recorded", Duration::from_secs(30), || {
        let home = Home::at_user_home(project.env.home().to_path_buf());
        instrukt_runner::ticks::adhoc_turns_at(&instrukt_runner::state::RunnerState::new(&home))
            .ok()
            .flatten()
            .is_some()
    });

    // Metadata update on pre-cutover historical thread must emit nothing.
    project.rt.fake().change(
        &historical,
        "title",
        serde_json::json!("Renamed old thread"),
    );
    project.rt.fake().announce_change(&historical);

    // Delegated children (both local subagent lineage and remote delegatedFrom) must emit nothing.
    let local_child = start_ad_hoc_thread(&project, "Local child", "Run a check.");
    project.rt.fake().change(
        &local_child,
        "lineage",
        serde_json::json!({"relationshipToParent": "subagent"}),
    );
    project
        .rt
        .fake()
        .finish_turn(&local_child, "completed", "2026-11-06T10:06:00Z");

    let remote_child = start_ad_hoc_thread(&project, "Remote child", "Run a remote check.");
    project.rt.fake().change(
        &remote_child,
        "delegatedFrom",
        serde_json::json!({"threadId": "parent-thread-1", "environmentId": "env-home"}),
    );
    project
        .rt
        .fake()
        .finish_turn(&remote_child, "completed", "2026-11-06T10:06:01Z");

    // Genuine ad hoc thread finishes a healthy turn with zero active todos.
    let adhoc = start_ad_hoc_thread(&project, "Ad hoc task", "Check the parser.");
    let first_run_id = project.rt.fake().latest_run_id(&adhoc);
    project
        .rt
        .fake()
        .finish_turn(&adhoc, "completed", "2026-11-06T10:06:05Z");

    wait_until(
        "ad hoc turn delivered to standing coordinator",
        Duration::from_secs(30),
        || {
            let events = adhoc_events(&project);
            events.len() == 1
                && deliveries(&project)
                    .iter()
                    .any(|(id, _)| id == &events[0].id)
        },
    );

    let events = adhoc_events(&project);
    assert_eq!(events.len(), 1);
    let event = &events[0];
    assert_eq!(
        event.subject,
        EventRef::new(ReferenceKind::Session, &format!("t3:{adhoc}")).unwrap()
    );
    let fields = adhoc_turn_fields(event);
    let expected_computer =
        instrukt_core::machine::machine_id(&Home::at_user_home(project.env.home().to_path_buf()))
            .unwrap();
    assert_eq!(fields.project, ProjectSlug::parse("demo").unwrap());
    assert_eq!(fields.computer, expected_computer);
    assert!(fields.environment.is_some());
    assert!(fields.computer_name.is_some());
    assert_eq!(
        fields.session,
        SessionRef::parse(&format!("t3:{adhoc}")).unwrap()
    );
    assert_eq!(fields.turn.as_str(), first_run_id);

    // Zero active todos: no attention episode opened.
    let open_episodes: i64 = db(&project)
        .query_row("SELECT COUNT(*) FROM attention_episodes", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(open_episodes, 0);

    // Post-turn metadata update on the already-ended ad hoc thread must not emit a second event.
    project
        .rt
        .fake()
        .change(&adhoc, "title", serde_json::json!("Ad hoc task (renamed)"));
    project.rt.fake().announce_change(&adhoc);

    // The standing coordinator's own session completing a turn must never trigger recursion.
    let coordinator_target = deliveries(&project)
        .into_iter()
        .find(|(id, _)| id == &event.id)
        .unwrap()
        .1;
    let coordinator_native = coordinator_target
        .strip_prefix("t3:")
        .unwrap_or(&coordinator_target);
    project
        .rt
        .fake()
        .finish_turn(coordinator_native, "completed", "2026-11-06T10:06:10Z");

    // An interrupted turn on the ad hoc thread ran and ended, so it emits once too.
    project.rt.fake().record_run(
        &adhoc,
        "run-interrupted",
        "interrupted",
        "2026-11-06T10:06:12Z",
        Some("2026-11-06T10:06:13Z"),
    );

    // A subsequent failed turn on the ad hoc thread emits one more occurrence (proving
    // earlier ignored updates were processed by the stream without emitting).
    project.rt.fake().record_run(
        &adhoc,
        "run-failed-2",
        "failed",
        "2026-11-06T10:06:15Z",
        Some("2026-11-06T10:06:16Z"),
    );
    wait_until(
        "interrupted and failed ad hoc turns recorded",
        Duration::from_secs(30),
        || adhoc_events(&project).len() == 3,
    );

    let all = adhoc_events(&project);
    assert_eq!(all.len(), 3);
    let turns: Vec<String> = all
        .iter()
        .map(|envelope| adhoc_turn_fields(envelope).turn.as_str().to_owned())
        .collect();
    assert_eq!(
        turns,
        vec![
            first_run_id,
            "run-interrupted".into(),
            "run-failed-2".into()
        ]
    );
}

fn assert_linked_build_computer_ad_hoc_turn_endings() {
    use crate::common::clock::OperatorClock;
    use crate::common::nats::NatsServer;
    use crate::common::t3_readiness::_links;
    use crate::common::wait_until;
    use instrukt_core::machine::MachineId;
    use instrukt_runner::interfaces::PeerMessage;
    use instrukt_runner::transport::peers::Peers;
    use std::time::Duration;

    const HOME_ID: &str = "aaaaaaaaaaaaaaaa";
    const LAPTOP_ID: &str = "bbbbbbbbbbbbbbbb";
    const ASKER_ID: &str = "cccccccccccccccc";

    let cluster = NatsServer::shared_by(&[HOME_ID, LAPTOP_ID, ASKER_ID]);
    let home_local = NatsServer::new();
    let laptop_local = NatsServer::new();
    let mut home = Tracked::without_nats(true);
    let mut laptop = Tracked::without_nats(false);

    // Publish the standing fleet-attention coordinator on home (and pull it onto laptop).
    home.repo.write(
        PROCEDURE,
        &documented::snippet(
            "procedure",
            "Attend",
            "Attend to the project's fleet.",
            "role: attender\nsubscription_home: project\nsubscriptions:\n  - runner.attention.*\n",
            &[],
            "Read the current record and attend to the condition.\n",
        ),
    );
    home.repo.commit("docs: attend to the fleet");
    home.repo.git(["push", "--quiet", "origin", "main"]);
    documented::sync(&home.env, &home.repo);
    if !home.repo.git(["status", "--porcelain"]).is_empty() {
        home.repo
            .commit("fixture: include generated publication files");
        home.repo.git(["push", "--quiet", "origin", "main"]);
    }

    let origin = home.repo.git(["remote", "get-url", "origin"]);
    laptop
        .repo
        .git(["remote", "set-url", "origin", origin.trim()]);
    laptop.repo.git(["fetch", "-q", "origin"]);
    laptop.repo.git(["reset", "-q", "--hard", "origin/main"]);
    documented::sync(&laptop.env, &laptop.repo);

    let wire_nats = |env: &crate::common::TestEnv, local: &NatsServer, id: &str| {
        let state_dir = env.instrukt_home().join("state");
        instrukt_core::fsx::create_dir_all(&state_dir).unwrap();
        instrukt_core::fsx::write(state_dir.join("machine-id"), format!("{id}\n").as_bytes())
            .unwrap();
        if let Some(seed) = cluster.seed(id) {
            let h = Home::at_user_home(env.home().into());
            instrukt_core::config::set_secret(&h, "INSTRUKT_NATS_SEED", seed).unwrap();
        }
        let path = env.instrukt_home().join("instrukt.yaml");
        let mut global = std::fs::read_to_string(&path).unwrap();
        global.push_str(&local.declaration(env, Some(&cluster)));
        std::fs::write(path, global).unwrap();
    };
    wire_nats(&home.env, &home_local, HOME_ID);
    wire_nats(&laptop.env, &laptop_local, LAPTOP_ID);
    set_runner_setting(&home, "max_active_todos", 1.into());
    set_runner_setting(&laptop, "build_computer", true.into());
    let laptop_global = laptop.env.instrukt_home().join("instrukt.yaml");
    let mut laptop_cfg: serde_yaml_ng::Mapping =
        serde_yaml_ng::from_str(&std::fs::read_to_string(&laptop_global).unwrap()).unwrap();
    laptop_cfg.remove("llm");
    instrukt_core::fsx::write(
        &laptop_global,
        serde_yaml_ng::to_string(&laptop_cfg).unwrap().as_bytes(),
    )
    .unwrap();
    let mut home_clock = OperatorClock::on(&mut home.env, "2026-11-06T10:05:00Z");
    let mut laptop_clock = OperatorClock::on(&mut laptop.env, "2026-11-06T10:05:00Z");
    _links::link(&home.env, &laptop.env);

    let wait_peer_ready = |id: &str| {
        let asker = Peers::new(
            cluster.client_of(ASKER_ID),
            MachineId::parse(ASKER_ID).unwrap(),
        );
        let target = MachineId::parse(id).unwrap();
        let reach = serde_json::to_vec(&PeerMessage::Reach).unwrap();
        wait_until("peer listens", Duration::from_secs(30), || {
            asker
                .ask(&target, reach.clone(), Duration::from_secs(1))
                .is_ok()
        });
    };

    let home_runner = ServiceProcess::start(&home);
    let _laptop_runner = ServiceProcess::start(&laptop);
    wait_peer_ready(HOME_ID);
    wait_peer_ready(LAPTOP_ID);
    wait_until("laptop watch synchronizes", Duration::from_secs(30), || {
        laptop.rt.fake().watched()
    });
    wait_until("laptop cutover recorded", Duration::from_secs(30), || {
        let laptop_home = Home::at_user_home(laptop.env.home().to_path_buf());
        instrukt_runner::ticks::adhoc_turns_at(&instrukt_runner::state::RunnerState::new(
            &laptop_home,
        ))
        .ok()
        .flatten()
        .is_some()
    });

    // Place a home-owned todo on the build computer: `first` fills home's 1 slot,
    // so `hosted-on-laptop` is placed on the build computer.
    change(&home, "first");
    change(&home, "hosted-on-laptop");
    home_clock.advance(2);
    wait_until(
        "hosted todo starts on laptop",
        Duration::from_secs(30),
        || !laptop.rt.fake().threads().is_empty(),
    );
    let hosted_thread = laptop.rt.fake().threads().remove(0);

    // Finish a turn on the home-owned hosted todo thread on laptop -> MUST NOT emit adhoc_turn_ended.
    laptop
        .rt
        .fake()
        .finish_turn(&hosted_thread, "completed", "2026-11-06T10:08:00Z");

    // Stop home runner to simulate home outage while laptop stays up.
    home_runner.stop();

    // Start and complete an independent ad hoc thread on laptop while home is offline.
    let adhoc = start_ad_hoc_thread(&laptop, "Build-box exploration", "Profile the build.");
    let adhoc_run = laptop.rt.fake().latest_run_id(&adhoc);
    laptop
        .rt
        .fake()
        .finish_turn(&adhoc, "completed", "2026-11-06T10:08:05Z");

    // Laptop itself never emits local adhoc_turn_ended events for a project homed at home.
    assert!(adhoc_events(&laptop).is_empty());

    // Bring home back online; advance laptop clock so its runner wakes and retries its pending observation.
    let _home_runner_again = ServiceProcess::start(&home);
    wait_peer_ready(HOME_ID);
    laptop_clock.advance(2);
    wait_until(
        "home receives build-computer ad hoc turn ending after outage",
        Duration::from_secs(30),
        || {
            let events = adhoc_events(&home);
            events.len() == 1 && deliveries(&home).iter().any(|(id, _)| id == &events[0].id)
        },
    );

    let events = adhoc_events(&home);
    assert_eq!(events.len(), 1);
    let fields = adhoc_turn_fields(&events[0]);
    assert_eq!(fields.project, ProjectSlug::parse("demo").unwrap());
    assert_eq!(fields.computer, MachineId::parse(LAPTOP_ID).unwrap());
    assert!(fields.environment.is_some());
    assert!(fields.computer_name.is_some());
    assert_eq!(
        fields.session,
        SessionRef::parse(&format!("t3:{adhoc}")).unwrap()
    );
    assert_eq!(fields.turn.as_str(), adhoc_run);
    // Hosted todo thread never produced any event; laptop itself never activated.
    assert!(adhoc_events(&laptop).is_empty());
    assert!(deliveries(&laptop).is_empty());
}
