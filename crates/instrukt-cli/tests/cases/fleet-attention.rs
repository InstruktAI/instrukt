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
