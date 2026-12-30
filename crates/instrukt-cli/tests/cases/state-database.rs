//! `project/instrukt/spec/feature/work/state-database`: the work record and
//! the runner's state in one transactional database.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test: a failed step fails the test"
)]

use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use nix::fcntl::{FcntlArg, fcntl};
use nix::libc;

use instrukt_core::home::Home;
use instrukt_core::state_db::rusqlite::Connection;
use instrukt_core::state_db::{StateDb, StateDbError, StateRead};

use crate::fixtures::work as support;
use crate::fixtures::workflow;
use workflow::Crew;

// spec: project/instrukt/spec/feature/work/state-database UC-SD2
#[test]
fn a_documentation_transfer_failure_leaves_the_last_completed_state() {
    let crew = Crew::new();
    let project = &crew.project;
    project.repo.write(
        "docs/project/spec/feature/depth.md",
        "---\ndescription: List depth.\n---\n\n# Depth — Spec\n\nLists have depth.\n",
    );
    project.repo.write(
        "docs/project/spec/feature/depth.list-depth.md",
        "---\ndescription: List depth.\n---\n\n# Depth — Spec\n\nLists keep their depth everywhere.\n",
    );
    project.repo.commit("plan list-depth's documentation");
    project.create(
        "list-depth",
        "feature",
        "Lists keep their depth everywhere.",
    );
    let before = project.ok(["show", "list-depth"]);

    // Grouping saves the parent and child in one transaction, then transfers
    // pending documentation before committing. An existing destination stops
    // that transfer deterministically, after the record writes. A directory
    // works even for a user who could overwrite a read-only file.
    std::fs::create_dir_all(
        project
            .repo
            .path()
            .join("docs/project/spec/feature/depth.nested-lists.md"),
    )
    .unwrap();
    let refused = project
        .todo([
            "create",
            "nested-lists",
            "Keep the depth of nested lists when parsing Markdown.",
            "--kind",
            "change",
            "--approved",
            "--group",
            "list-depth",
        ])
        .failure();
    insta::assert_snapshot!(
        String::from_utf8_lossy(&refused.get_output().stderr),
        @"instrukt: `list-depth` cannot become a group: its pending documentation cannot move to `nested-lists` (docs/project/spec/feature/depth.nested-lists.md: a companion of nested-lists is already there)"
    );

    let after = project.ok(["show", "list-depth"]);
    let absent = project.todo(["show", "nested-lists"]).failure();
    insta::assert_snapshot!(
        String::from_utf8_lossy(&absent.get_output().stderr),
        @"instrukt: demo has no todo `nested-lists`; list the project's work with `instrukt todo list`"
    );
    assert_eq!(
        after, before,
        "list-depth is as the last completed change left it"
    );

    // A writer in rollback-journal mode stops part-way through a change
    // spanning several records: the database file already holds part of it
    // and the journal what it replaced. Its files are taken mid-change and
    // put back once its connection has gone.
    let state = project.env.instrukt_home().join("state");
    let file = state.join("instrukt.db");
    let journal = state.join("instrukt.db-journal");
    let taken = project.env.path("interrupted");
    std::fs::create_dir_all(&taken).unwrap();
    {
        let db = Connection::open(&file).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode=DELETE;
             PRAGMA cache_size=1;
             BEGIN IMMEDIATE;
             DELETE FROM todos;
             CREATE TABLE interrupted(b BLOB);",
        )
        .unwrap();
        for _ in 0..64 {
            db.execute("INSERT INTO interrupted VALUES (zeroblob(65536))", [])
                .unwrap();
        }
        std::fs::copy(&file, taken.join("instrukt.db")).unwrap();
        std::fs::copy(&journal, taken.join("instrukt.db-journal")).unwrap();
    }
    std::fs::copy(taken.join("instrukt.db"), &file).unwrap();
    std::fs::copy(taken.join("instrukt.db-journal"), &journal).unwrap();

    // The next command rolls it back and finds the work as the last
    // completed change left it; nothing of the interrupted change remains.
    assert_eq!(
        project.ok(["show", "list-depth"]),
        before,
        "list-depth is as the last completed change left it"
    );
    assert!(!journal.exists());
    let db = Connection::open(&file).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM sqlite_master WHERE name='interrupted'",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
}

// spec: project/instrukt/spec/feature/work/state-database UC-SD3
#[test]
fn linked_state_shares_one_writer_and_refuses_database_file_links() {
    use std::os::unix::fs::symlink;
    use std::time::Duration;
    let project = support::Project::new();
    let env = &project.env;
    let state = env.instrukt_home().join("state");
    std::fs::create_dir_all(&state).unwrap();
    let a = env.path("state-home-a");
    let b = env.path("state-home-b");
    symlink(env.instrukt_home(), &a).unwrap();
    std::fs::create_dir(&b).unwrap();
    symlink(&state, b.join("state")).unwrap();
    for name in ["instrukt.yaml", "agents.yaml"] {
        if env.instrukt_home().join(name).exists() {
            std::fs::copy(env.instrukt_home().join(name), b.join(name)).unwrap();
        }
    }
    let launch = |home: &std::path::Path, slug: &str| {
        env.instrukt_process(project.repo.path())
            .env("INSTRUKT_HOME", home)
            .args([
                "todo",
                "create",
                slug,
                "Retain the work.",
                "--kind",
                "change",
                "--approved",
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    };
    let first = launch(&a, "linked-home").wait_with_output().unwrap();
    assert!(first.status.success(), "{first:?}");
    let status = env
        .instrukt_process(project.repo.path())
        .env("INSTRUKT_HOME", &a)
        .args(["status", "--json"])
        .output()
        .unwrap();
    assert!(status.status.success(), "{status:?}");

    let events = env
        .instrukt_process(project.repo.path())
        .env("INSTRUKT_HOME", &a)
        .args(["events", "status", "--json"])
        .output()
        .unwrap();
    assert!(events.status.success(), "{events:?}");
    assert!(!state.join("connector-read-back.sqlite").exists());

    let lock = instrukt_core::fsx::LockGuard::acquire(
        &a.join("state/writer.lock"),
        Duration::from_secs(2),
    )
    .unwrap();
    let mut writer = launch(&b, "linked-state");
    std::thread::sleep(Duration::from_millis(200));
    assert!(writer.try_wait().unwrap().is_none());
    drop(lock);
    let written = writer.wait_with_output().unwrap();
    assert!(written.status.success(), "{written:?}");
    let sidecar = state.join("instrukt.db-shm");
    let _ = std::fs::remove_file(&sidecar);
    let outside = env.path("sidecar-target");
    std::fs::write(&outside, "unchanged").unwrap();
    symlink(&outside, &sidecar).unwrap();
    let refused = launch(&b, "linked-sidecar").wait_with_output().unwrap();
    assert!(!refused.status.success());
    let linked_error = |stderr: &[u8]| {
        let canonical = state.canonicalize().unwrap();
        env.normalized_text(
            &String::from_utf8_lossy(stderr).replace(canonical.to_str().unwrap(), "[STATE]"),
        )
    };
    insta::assert_snapshot!(linked_error(&refused.stderr), @"instrukt: [STATE]/instrukt.db-shm is a symbolic link; link the instrukt home or state/ directory instead");
    assert_eq!(std::fs::read_to_string(outside).unwrap(), "unchanged");
    std::fs::rename(sidecar, state.join("rejected-sidecar")).unwrap();

    let db = state.join("instrukt.db");
    let original = state.join("original.db");
    std::fs::rename(&db, &original).unwrap();
    symlink(original, &db).unwrap();
    let refused = launch(&b, "linked-file").wait_with_output().unwrap();
    assert!(!refused.status.success());
    insta::assert_snapshot!(linked_error(&refused.stderr), @"instrukt: [STATE]/instrukt.db is a symbolic link; link the instrukt home or state/ directory instead");
}

// spec: project/instrukt/spec/feature/work/state-database UC-SD4
#[test]
fn status_reports_a_differing_schema_and_install_brings_an_older_one_current() {
    let project = support::Project::new();
    let env = &project.env;
    let state = env.instrukt_home().join("state");
    std::fs::create_dir_all(&state).unwrap();
    let file = state.join("instrukt.db");
    for name in ["instrukt.db", "instrukt.db-wal", "instrukt.db-shm"] {
        let path = state.join(name);
        if path.exists() {
            std::fs::remove_file(path).unwrap();
        }
    }
    // A database an earlier release left behind at the baseline, holding a
    // retained record and a standing agent session's assignment.
    let db = Connection::open(&file).unwrap();
    db.execute_batch(include_str!(
        "../../../instrukt-core/src/state_db/schema-v62.sql"
    ))
    .unwrap();
    db.execute_batch(
        "PRAGMA user_version=62;
         PRAGMA journal_mode=WAL;
         PRAGMA wal_autocheckpoint=0;
         CREATE TABLE retained(row INTEGER);
         INSERT INTO retained VALUES(1);",
    )
    .unwrap();
    db.execute(
        "INSERT INTO procedure_responsibilities(responsibility,procedure,exact_home,generation,semantic_key,checkout,declaration,request,session) VALUES ('coordinator','sdlc/procedure/handler','platform',1,'coordinator',?1,'{\"role\":\"sdlc-coordinator\"}','{}','t3:older-state-writer')",
        [project.repo.path().to_str().unwrap()],
    )
    .unwrap();
    let bytes = || {
        ["instrukt.db", "instrukt.db-wal", "instrukt.db-shm"]
            .map(|name| std::fs::read(state.join(name)).ok())
    };
    let status = |args: &[&str]| {
        let out = env.run(project.repo.path(), args).success();
        serde_json::from_slice::<serde_json::Value>(&out.get_output().stdout).unwrap()
    };
    let current = instrukt_core::state_db::schema_version();
    let shown = |text: &str| {
        text.replace(file.to_str().unwrap(), "[DB]")
            .replace(&current.to_string(), "[CURRENT]")
    };

    // Status reports it with the door; the other sections are still shown;
    // the durable database and WAL bytes stay unchanged (SQLite updates SHM read marks).
    let older = bytes();
    let machine = status(&["status", "--json"])["machine"].clone();
    insta::assert_snapshot!(shown(machine["state_database"]["reason"].as_str().unwrap()), @"the state database at [DB] is at schema version 62, older than the [CURRENT] this instrukt requires; migrate it with `instrukt install`");
    let events = status(&["events", "status", "--json"]);
    assert_eq!(events["state_database"], machine["state_database"]);
    assert!(events["admission"].is_object());
    assert_eq!(bytes()[..2], older[..2]);

    // An ordinary read and write are refused with the door, without waiting
    // for the writer lock or changing the database.
    project.todo(["list"]).failure();
    let lock =
        instrukt_core::fsx::LockGuard::acquire(&state.join("writer.lock"), Duration::from_secs(2))
            .unwrap();
    let mut create = project.env.command(
        std::path::Path::new(env!("CARGO_BIN_EXE_instrukt")),
        project.repo.path(),
    );
    create.args([
        "todo",
        "create",
        "older-state",
        "Write work.",
        "--kind",
        "change",
        "--approved",
    ]);
    let refused = finished_within(create, UNBLOCKED).expect("the write waited for the writer lock");
    assert!(!refused.status.success());
    insta::assert_snapshot!(shown(&String::from_utf8_lossy(&refused.stderr)), @"instrukt: the state database at [DB] is at schema version 62, older than the [CURRENT] this instrukt requires; migrate it with `instrukt install`");
    assert_eq!(bytes()[..2], older[..2]);
    // So is the same write by a recognized standing agent session, whose
    // caller resolution has already read the database as found.
    let mut session = project.env.command(
        std::path::Path::new(env!("CARGO_BIN_EXE_instrukt")),
        project.repo.path(),
    );
    session.env("T3CODE_THREAD_ID", "older-state-writer").args([
        "todo",
        "create",
        "older-state",
        "Write work.",
        "--kind",
        "change",
        "--approved",
    ]);
    let refused = finished_within(session, UNBLOCKED)
        .expect("the session's write waited for the writer lock");
    drop(lock);
    assert!(!refused.status.success());
    insta::assert_snapshot!(shown(&String::from_utf8_lossy(&refused.stderr)), @"instrukt: the state database at [DB] is at schema version 62, older than the [CURRENT] this instrukt requires; migrate it with `instrukt install`");
    // The database and its log are as found. Caller resolution read them
    // live through SQLite, whose shared-memory index records that read.
    assert_eq!(bytes()[..2], older[..2]);

    // The upgrade boundary brings it current with every retained record.
    env.upgrade().success();
    assert_eq!(
        db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        current
    );
    assert_eq!(current, 81);
    let inbox_cursors_present: u32 = db
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'company_inbox_cursors'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        inbox_cursors_present, 1,
        "v81 migration must create company_inbox_cursors inside state/instrukt.db"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM retained", [], |row| row
            .get::<_, u32>(0))
            .unwrap(),
        1
    );
    let cursors_present: u32 = db
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'github_surface_cursors'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        cursors_present, 1,
        "v63 migration must unify surface cursors into github_surface_cursors inside state/instrukt.db"
    );

    // A database below the supported floor (v61 < baseline v62) is refused
    // fail-closed by normal commands and `instrukt install` with bridging
    // upgrade guidance, leaving the database untouched.
    drop(db);
    let db = Connection::open(&file).unwrap();
    db.pragma_update(None, "user_version", 61_u32).unwrap();
    let below_floor = bytes();
    let machine = status(&["status", "--json"])["machine"].clone();
    insta::assert_snapshot!(
        shown(machine["state_database"]["reason"].as_str().unwrap()),
        @"the state database at [DB] is at schema version 61, older than the 62 this instrukt can bring forward; upgrade through the pre-rebase bridging release documented in UPGRADING.md or reinstall"
    );
    let refused_below = project.todo(["list"]).failure();
    insta::assert_snapshot!(
        shown(&String::from_utf8_lossy(&refused_below.get_output().stderr)),
        @"instrukt: the state database at [DB] is at schema version 61, older than the 62 this instrukt can bring forward; upgrade through the pre-rebase bridging release documented in UPGRADING.md or reinstall"
    );
    let install_refused = env.upgrade().failure();
    assert!(
        String::from_utf8_lossy(&install_refused.get_output().stderr).contains("UPGRADING.md"),
        "below-floor install refusal must point to UPGRADING.md: {}",
        String::from_utf8_lossy(&install_refused.get_output().stderr)
    );
    assert_eq!(bytes()[..2], below_floor[..2]);
    assert_eq!(
        db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        61
    );

    // A database from a newer release is reported with the installer
    // command, configuration still shown, and a write against it refused.
    drop(db);
    let db = Connection::open(&file).unwrap();
    db.pragma_update(None, "user_version", current + 1).unwrap();
    let newer = bytes();
    let machine = status(&["status", "--json"])["machine"].clone();
    let reason = machine["state_database"]["reason"].as_str().unwrap();
    insta::assert_snapshot!(format!("configured: {}\nstate: {}", machine["configured"], reason.replace(file.to_str().unwrap(), "[DB]").replace(&(current + 1).to_string(), "[NEWER]").replace(&current.to_string(), "[CURRENT]")), @r"
    configured: true
    state: the state database at [DB] is at schema version [NEWER], newer than the [CURRENT] this instrukt knows; upgrade with `curl -fsSL https://github.com/InstruktAI/instrukt/releases/latest/download/install.sh | sh`
    ");
    let events = status(&["events", "status", "--json"]);
    assert_eq!(events["state_database"]["reason"], reason);
    assert!(events["admission"].is_object());
    assert_eq!(bytes()[..2], newer[..2]);
    let refused = project
        .todo([
            "create",
            "newer-state",
            "Write work.",
            "--kind",
            "change",
            "--approved",
        ])
        .failure();
    insta::assert_snapshot!(String::from_utf8_lossy(&refused.get_output().stderr).replace(file.to_str().unwrap(), "[DB]").replace(&(current + 1).to_string(), "[NEWER]").replace(&current.to_string(), "[CURRENT]"), @"instrukt: the state database at [DB] is at schema version [NEWER], newer than the [CURRENT] this instrukt knows; upgrade with `curl -fsSL https://github.com/InstruktAI/instrukt/releases/latest/download/install.sh | sh`");
    assert_eq!(
        db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        current + 1
    );
}

/// How long a command that must not wait on another may take. The writer
/// lock's own wait is a minute; only a command that waited on it, or on
/// GitHub, comes near this.
const UNBLOCKED: Duration = Duration::from_secs(20);

/// Runs `command` to completion within `bound`; `None` when it is still
/// running then (it is left to finish on its own).
fn finished_within(mut command: Command, bound: Duration) -> Option<Output> {
    let child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || done.send(child.wait_with_output().unwrap()));
    finished.recv_timeout(bound).ok()
}

/// Waits for `child` to exit within `bound`; `None` when it is still
/// running then (it is left to finish on its own).
fn exited_within(child: std::process::Child, bound: Duration) -> Option<Output> {
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || done.send(child.wait_with_output().unwrap()));
    finished.recv_timeout(bound).ok()
}

// spec: project/instrukt/spec/feature/work/state-database UC-SD5
#[test]
fn local_work_proceeds_while_a_github_reflection_is_in_flight() {
    const FIRST: &str = "Started the depth parser.";
    const SECOND: &str = "Joined the nested-list cases.";
    let mut project = support::Project::new();
    // One application clock for every command, so what the listing and the
    // todo show does not depend on the time the test takes.
    project.env.set_env("INSTRUKT_NOW", "2030-01-06T09:00:00Z");
    project.create(
        "list-depth",
        "feature",
        "Lists keep their depth everywhere.",
    );
    project.tick();
    let todo = |args: &[&str]| {
        let mut command = project.env.instrukt_process(project.repo.path());
        command.arg("todo").args(args);
        command
    };
    let read = || finished_within(todo(&["artifacts", "read", "list-depth", "log"]), UNBLOCKED);

    // Record the first local change; it returns locally without contacting GitHub.
    let requests_before = project.github.requests().unwrap().len();
    project.ok(["artifacts", "write", "list-depth", "log", FIRST]);
    assert_eq!(
        project.github.requests().unwrap().len(),
        requests_before,
        "artifacts write must not contact GitHub"
    );

    // The runner's reflection pass stops at its artifact upload, and again at
    // the issue fields once GitHub holds the artifact version.
    let upload = project
        .github
        .pause_once("POST", "/issues/1/artifacts")
        .unwrap();
    let fields = project.github.pause_once("PATCH", "/issues/1").unwrap();
    let first = project
        .tick_command()
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    assert!(
        upload.wait_until_received(Duration::from_secs(30)),
        "the runner's reflection never reached GitHub"
    );

    // Reads (list, show, artifacts read) complete while a local write holds
    // the writer lock and a reflection holds the reflection lock.
    let writer = instrukt_core::fsx::LockGuard::acquire(
        &project.env.instrukt_home().join("state/writer.lock"),
        Duration::from_secs(5),
    )
    .unwrap();
    let listing = finished_within(todo(&["list"]), UNBLOCKED)
        .expect("listing the work waited on the writer lock or on GitHub");
    assert!(listing.status.success(), "{listing:?}");
    let listing = String::from_utf8(listing.stdout).unwrap();
    let shown_while_locked = finished_within(todo(&["show", "list-depth"]), UNBLOCKED)
        .expect("showing the todo waited on the writer lock or on GitHub");
    assert!(
        shown_while_locked.status.success(),
        "{shown_while_locked:?}"
    );
    let current = read().expect("reading an artifact waited on the writer lock or on GitHub");
    assert!(current.status.success(), "{current:?}");
    let current = String::from_utf8(current.stdout).unwrap();
    drop(writer);

    // GitHub accepts the first artifact version, with newly assigned
    // coordinates, and the reflection stops at the issue update before this
    // computer records anything of it.
    drop(upload);
    assert!(
        fields.wait_until_received(Duration::from_secs(30)),
        "the runner's issue update never reached GitHub"
    );

    // A local change to the same todo commits while the reflection is in
    // flight.
    let second = todo(&["artifacts", "write", "list-depth", "log", SECOND])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + UNBLOCKED;
    loop {
        let current = read().expect("reading an artifact waited on the writer lock or on GitHub");
        if String::from_utf8(current.stdout).unwrap() == format!("{SECOND}\n") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the local change waited on the in-flight reflection"
        );
    }

    // This computer holds a revision past the one GitHub shows; reading the
    // todo waits on nothing.
    let during = finished_within(todo(&["show", "list-depth"]), UNBLOCKED)
        .expect("showing the todo waited on the in-flight reflection");
    assert!(during.status.success(), "{during:?}");
    let during = String::from_utf8(during.stdout).unwrap();
    // The second command returns once its local write is committed: it
    // does not wait for the reflection in flight.
    let second = exited_within(second, UNBLOCKED)
        .expect("the second command waited on the in-flight reflection");
    assert!(second.status.success(), "{second:?}");
    drop(fields);
    let first = first.wait_with_output().unwrap();
    assert!(first.status.success(), "{first:?}");
    // The next runner tick reflects what the second command left pending.
    project.tick();

    // Even when an expired withdrawn todo is present in SQLite, `todo show`
    // stays read-only and never acquires `writer.lock` to purge it.
    let expired = |args: &[&str]| {
        let mut command = project.env.instrukt_process(project.repo.path());
        command
            .env("INSTRUKT_NOW", "2029-12-20T09:00:00Z")
            .arg("todo")
            .args(args);
        command
    };
    assert!(
        expired(&[
            "create",
            "expired-withdrawn",
            "Withdrawn past recovery window.",
            "--kind",
            "change",
            "--approved",
        ])
        .output()
        .unwrap()
        .status
        .success()
    );
    assert!(
        expired(&["remove", "expired-withdrawn"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let writer = instrukt_core::fsx::LockGuard::acquire(
        &project.env.instrukt_home().join("state/writer.lock"),
        Duration::from_secs(5),
    )
    .unwrap();
    let show_with_expired = finished_within(todo(&["show", "list-depth"]), UNBLOCKED)
        .expect("todo show waited on writer.lock when an expired withdrawn todo existed");
    assert!(show_with_expired.status.success(), "{show_with_expired:?}");
    let list_with_expired = finished_within(todo(&["list"]), UNBLOCKED)
        .expect("todo list waited on writer.lock when an expired withdrawn todo existed");
    assert!(list_with_expired.status.success(), "{list_with_expired:?}");
    drop(writer);

    // Both changes reached GitHub intact.
    let listed = project.ok(["artifacts", "list", "list-depth"]);
    let after = project.ok(["show", "list-depth"]);
    let on_github: Vec<String> = project
        .github
        .artifacts(support::REPOSITORY, 1)
        .unwrap()
        .iter()
        .filter(|a| a["artifact"]["name"] == "log")
        .flat_map(|a| a["versions"].as_array().unwrap().clone())
        .map(|v| v["body"].as_str().unwrap().to_owned())
        .collect();
    // GitHub lists an artifact's versions newest first.
    let on_github = on_github.join("\n");
    insta::assert_snapshot!(
        "reflection-in-flight",
        support::redact(&format!(
            "{listing}---\n{current}---\n{during}---\n{listed}---\n{after}---\n{on_github}\n"
        ))
    );
}

/// The stage variable under which this test binary, run again, observes
/// the database's lock from another process; it carries the database path.
const LOCK_OBSERVER: &str = "INSTRUKT_STATE_DB_LOCK_OBSERVER";

// spec: project/instrukt/spec/feature/work/state-database UC-SD6
#[test]
fn a_process_holding_the_database_keeps_its_lock_while_it_inspects_it() {
    if let Some(file) = std::env::var_os(LOCK_OBSERVER) {
        println!(
            "observed-lock {}",
            observe_lock(std::path::Path::new(&file))
        );
        return;
    }
    let project = support::Project::new();
    project.create("held-database", "change", "Keep the database whole.");
    let home = Home::at_user_home(project.env.home().to_path_buf());
    let file = home.state_db_file();
    let todos = |db: &Connection| -> i64 {
        db.query_row("SELECT count(*) FROM todos", [], |row| row.get(0))
            .unwrap()
    };

    // This process holds the database open, as the runner does: a
    // connection that has run a query keeps its read lock between reads.
    let held = StateRead::open(&home).unwrap().unwrap();
    assert_eq!(todos(held.conn()), 1);

    // It reads the database for inspection, as the runner's workers do.
    let inspected = StateRead::open(&home.opened(instrukt_core::home::Opening::Quiet))
        .unwrap()
        .unwrap();
    assert_eq!(todos(inspected.conn()), 1);
    drop(inspected);

    // Another process asks the kernel whether a write lock could be taken
    // where SQLite's readers hold theirs; a process never sees its own locks.
    let observer = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "state_database::a_process_holding_the_database_keeps_its_lock_while_it_inspects_it",
            "--nocapture",
        ])
        .env(LOCK_OBSERVER, &file)
        .output()
        .unwrap();
    assert!(observer.status.success(), "{observer:?}");
    let stdout = String::from_utf8(observer.stdout).unwrap();
    let observed = stdout
        .lines()
        .find_map(|line| line.strip_prefix("observed-lock "))
        .unwrap_or_else(|| panic!("the observer reported no lock: {stdout}"))
        .split(' ')
        .map(|number| number.parse::<i64>().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        observed,
        [i64::from(libc::F_RDLCK), i64::from(std::process::id())],
        "another process finds this process's read lock on {} in place",
        file.display()
    );

    // Another instrukt command writes the database and exits.
    project.create("second-write", "change", "Write while it is held.");

    // The holder goes on reading, seeing that write, and writing.
    assert_eq!(todos(held.conn()), 2);
    let mut writer = StateDb::open(&home).unwrap();
    let path = writer.path().to_path_buf();
    writer
        .write(|tx| {
            tx.execute(
                "UPDATE todos SET revision = revision WHERE slug = 'second-write'",
                [],
            )
            .map_err(StateDbError::sqlite(&path))
        })
        .unwrap();
    drop(writer);
    assert_eq!(todos(held.conn()), 2);
    // The integrity check reports each problem it finds as a row of its own.
    let problems: i64 = held
        .conn()
        .query_row(
            "SELECT count(*) FROM pragma_integrity_check WHERE integrity_check <> 'ok'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(problems, 0, "the database passes its integrity check");
}

/// The lock, as `<type> <pid>`, that keeps a write lock off SQLite's
/// shared-reader range of the database at `file` (`SHARED_FIRST`,
/// `0x40000002`, 510 bytes).
fn observe_lock(file: &std::path::Path) -> String {
    let database = std::fs::File::open(file).unwrap();
    let mut lock = libc::flock {
        l_type: libc::F_WRLCK as libc::c_short,
        l_whence: libc::SEEK_SET as libc::c_short,
        l_start: 0x4000_0002,
        l_len: 510,
        l_pid: 0,
    };
    fcntl(&database, FcntlArg::F_GETLK(&mut lock)).unwrap();
    format!("{} {}", lock.l_type, lock.l_pid)
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn seed_v55_with_plaintext_credentials(
    db_path: &std::path::Path,
    todo_slug: &str,
    access: &str,
    refresh: &str,
    client_secret: &str,
    verifier: &str,
) {
    use instrukt_core::state_db::rusqlite::params;

    let conn = Connection::open(db_path).unwrap();
    conn.execute_batch(include_str!(
        "../../../instrukt-core/src/state_db/schema-v62.sql"
    ))
    .unwrap();
    conn.execute(
        "INSERT INTO todos (id, project, slug, kind, status, created_at, created_by, revision, catch_up, sequence)
         VALUES ('55555555555555555555555555555555', 'demo', ?1, 'change', 'active',
                 '2026-12-01T00:00:00Z', '{\"person\":\"dev\"}', 1, 'skip', 1)",
        [todo_slug],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO mcp_registrations (return_id, company, server, host_client, issuer, declared, client_id, client_secret, secret_digest, return_address, registered_at, retired_at, signed_return)
         VALUES ('ret-sd7', 'acme', 'drive', NULL, 'https://issuer.example', 0, 'dyn-cid-1', ?1, NULL, 'https://ingress.example/hooks/inbound/sign-in/ret-sd7', '2026-12-01T00:00:00Z', NULL, 0)",
        [client_secret],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO mcp_logins (company, person, server, resource, subject, return_id, access_token, expires_at, checked, refresh_token, scopes, signed_in_at, renewed_at, renewing_until)
         VALUES ('acme', 'alice@example.com', 'drive', 'https://drive.example/mcp', 'sub:alice', 'ret-sd7', ?1, '2099-01-01T00:00:00Z', 1, ?2, 'openid email', '2026-12-01T00:00:00Z', NULL, NULL)",
        params![access, refresh],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO mcp_sign_ins (state_digest, company, person, server, return_id, resource, scopes, generation, connector, conversation, message, recipient, code_verifier, nonce, link, link_sent_at, created_at, expires_at, state, issuer_proof, issuer)
         VALUES ('sd7-digest', 'acme', 'alice@example.com', 'drive', 'ret-sd7', 'https://drive.example/mcp', 'openid email', 0, 'slack', 'D1', 'm1', 'UALICE', ?1, 'n1', NULL, '2026-12-01T00:00:01Z', '2026-12-01T00:00:00Z', '2099-01-01T00:00:00Z', 'open', 'named_return', 'https://issuer.example')",
        [verifier],
    )
    .unwrap();
    conn.pragma_update(None, "journal_mode", "DELETE").unwrap();
    conn.pragma_update(None, "user_version", 55).unwrap();
}

// spec: project/instrukt/spec/feature/work/state-database UC-SD7
#[test]
fn upgrading_state_database_encrypts_stored_credentials_in_place_and_in_backups() {
    use std::os::unix::fs::PermissionsExt as _;

    use instrukt_core::state_db::{
        CredentialAad, StateCredentialKey, StoredCredentialKind, classify_stored_credential,
        quick_check,
    };

    const EARLIER_ACCESS: &str = "sd7-earlier-backup-access-plaintext-5511";
    const EARLIER_REFRESH: &str = "sd7-earlier-backup-refresh-plaintext-4422";
    const EARLIER_SECRET: &str = "sd7-earlier-backup-secret-plaintext-3333";
    const EARLIER_VERIFIER: &str = "sd7-earlier-backup-verifier-plaintext-2244";

    let project = support::Project::new();
    let home = Home::at_user_home(project.env.home().to_path_buf());
    std::fs::create_dir_all(home.state_dir()).unwrap();

    // Seed an earlier pre-migration backup copy holding pre-v56 plaintext credentials.
    let earlier_backup_dir = home.root().join("backups/pre-migrate-20261201T000000Z");
    let earlier_backup_db = earlier_backup_dir.join("state/instrukt.db");
    std::fs::create_dir_all(earlier_backup_db.parent().unwrap()).unwrap();
    seed_v55_with_plaintext_credentials(
        &earlier_backup_db,
        "retained-earlier-todo",
        EARLIER_ACCESS,
        EARLIER_REFRESH,
        EARLIER_SECRET,
        EARLIER_VERIFIER,
    );

    let secrets_before = std::fs::read(home.secrets_file()).ok();
    assert!(
        StateCredentialKey::load(&home).is_err(),
        "INSTRUKT_STATE_KEY must not exist before install"
    );
    let earlier_bytes_before = std::fs::read(&earlier_backup_db).unwrap();

    // 1. `instrukt install --check` reports the earlier plaintext pre-migration
    //    backup without modifying disk or creating/modifying secrets.env.
    let check = project
        .env
        .run(&project.env.path(""), ["install", "--check", "--json"])
        .failure();
    let report: serde_json::Value = serde_json::from_slice(&check.get_output().stdout).unwrap();
    let upgrade_findings: Vec<String> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            v.as_str()
                .unwrap()
                .replace(earlier_backup_db.to_str().unwrap(), "[EARLIER_BACKUP]")
        })
        .filter(|f| f.contains("[EARLIER_BACKUP]"))
        .collect();
    insta::assert_json_snapshot!(upgrade_findings, @r#"
    [
      "pre-migration backup ([EARLIER_BACKUP]): holds plaintext stored credentials from a pre-schema-56 release; run `instrukt install` to encrypt them in place"
    ]
    "#);
    assert_eq!(
        std::fs::read(home.secrets_file()).ok(),
        secrets_before,
        "install --check must not create or modify secrets.env"
    );
    assert!(
        StateCredentialKey::load(&home).is_err(),
        "install --check must not provision INSTRUKT_STATE_KEY"
    );
    assert_eq!(
        std::fs::read(&earlier_backup_db).unwrap(),
        earlier_bytes_before
    );

    // 2. `instrukt install` encrypts all 4 stored credential columns in place
    //    under INSTRUKT_STATE_KEY, eliminates plaintext bytes, and preserves
    //    schema version 55 and retained work records.
    project.env.upgrade().success();
    assert!(home.secrets_file().is_file());
    assert_eq!(
        std::fs::symlink_metadata(home.secrets_file())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let key = StateCredentialKey::load(&home).unwrap();

    quick_check(&earlier_backup_db).unwrap();
    assert_eq!(
        std::fs::symlink_metadata(&earlier_backup_db)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let raw = std::fs::read(&earlier_backup_db).unwrap();
    for plain in [
        EARLIER_ACCESS,
        EARLIER_REFRESH,
        EARLIER_SECRET,
        EARLIER_VERIFIER,
    ] {
        assert!(
            !contains_subslice(&raw, plain.as_bytes()),
            "plaintext leaked in earlier backup copy {}",
            earlier_backup_db.display()
        );
    }

    let conn = Connection::open(&earlier_backup_db).unwrap();
    assert_eq!(
        conn.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
            .unwrap(),
        55
    );
    let work_rows: i64 = conn
        .query_row(
            "SELECT count(*) FROM todos WHERE slug = 'retained-earlier-todo'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(work_rows, 1);
    let (enc_access, enc_refresh): (String, String) = conn
        .query_row(
            "SELECT access_token, refresh_token FROM mcp_logins WHERE company='acme' AND person='alice@example.com' AND server='drive'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let enc_secret: String = conn
        .query_row(
            "SELECT client_secret FROM mcp_registrations WHERE return_id='ret-sd7'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let enc_verifier: String = conn
        .query_row(
            "SELECT code_verifier FROM mcp_sign_ins WHERE state_digest='sd7-digest'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    drop(conn);

    for raw_col in [&enc_access, &enc_refresh, &enc_secret, &enc_verifier] {
        assert_eq!(
            classify_stored_credential(raw_col),
            StoredCredentialKind::Envelope
        );
    }
    assert_eq!(
        key.decrypt(
            CredentialAad::McpLoginAccessToken {
                company: "acme",
                person: "alice@example.com",
                server: "drive",
            },
            &enc_access
        )
        .unwrap(),
        EARLIER_ACCESS
    );
    assert_eq!(
        key.decrypt(
            CredentialAad::McpLoginRefreshToken {
                company: "acme",
                person: "alice@example.com",
                server: "drive",
            },
            &enc_refresh
        )
        .unwrap(),
        EARLIER_REFRESH
    );
    assert_eq!(
        key.decrypt(
            CredentialAad::McpRegistrationClientSecret {
                return_id: "ret-sd7",
            },
            &enc_secret
        )
        .unwrap(),
        EARLIER_SECRET
    );
    assert_eq!(
        key.decrypt(
            CredentialAad::McpSignInCodeVerifier {
                state_digest: "sd7-digest",
            },
            &enc_verifier
        )
        .unwrap(),
        EARLIER_VERIFIER
    );

    // 3. A subsequent `instrukt install` is a clean no-op without double-encryption.
    project.env.upgrade().success();
    let conn = Connection::open(&earlier_backup_db).unwrap();
    let (acc_after, refr_after): (String, String) = conn
        .query_row(
            "SELECT access_token, refresh_token FROM mcp_logins WHERE company='acme'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(acc_after, enc_access);
    assert_eq!(refr_after, enc_refresh);
}
