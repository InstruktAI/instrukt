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
        "../../../instrukt-core/src/state_db/schema-v45.sql"
    ))
    .unwrap();
    db.execute_batch(
        "PRAGMA user_version=45;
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
    insta::assert_snapshot!(shown(machine["state_database"]["reason"].as_str().unwrap()), @"the state database at [DB] is at schema version 45, older than the [CURRENT] this instrukt requires; migrate it with `instrukt install`");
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
    insta::assert_snapshot!(shown(&String::from_utf8_lossy(&refused.stderr)), @"instrukt: the state database at [DB] is at schema version 45, older than the [CURRENT] this instrukt requires; migrate it with `instrukt install`");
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
    insta::assert_snapshot!(shown(&String::from_utf8_lossy(&refused.stderr)), @"instrukt: the state database at [DB] is at schema version 45, older than the [CURRENT] this instrukt requires; migrate it with `instrukt install`");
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
    assert_eq!(current, 66);
    assert_eq!(
        db.query_row("SELECT count(*) FROM retained", [], |row| row
            .get::<_, u32>(0))
            .unwrap(),
        1
    );

    // Golden forward migration from v48 through v49..v62: a pre-v49
    // reader refuses with `instrukt install`, and the upgrade boundary runs the
    // full chain through schema v62 (adding sign_off_reflected, dropping retired
    // conversation tables, creating the co-review tables, adding MCP issuer-proof columns,
    // adding the outside-call, read-head and review-publication records, encrypting
    // credentials, retiring task preferences, backfilling `holds.needs_human`,
    // normalizing pre-change task bindings, releasing completed prior-executor
    // task bindings, and adding `reflections.native_issue`).
    drop(db);
    let db = Connection::open(&file).unwrap();
    db.execute_batch(
        "DROP TABLE IF EXISTS outside_pull_requests;
         CREATE TABLE withdrawal_intents (todo_id TEXT PRIMARY KEY REFERENCES todos(id) ON DELETE CASCADE, branch TEXT, branch_head TEXT, worktrees TEXT NOT NULL, workspace_path TEXT NOT NULL, workspace TEXT NOT NULL, branch_state TEXT NOT NULL DEFAULT 'pending', started_at TEXT NOT NULL);
         CREATE TABLE connector_states (company TEXT NOT NULL, connector TEXT NOT NULL, state TEXT NOT NULL, failure TEXT, updated_at TEXT NOT NULL, PRIMARY KEY (company, connector));
         ALTER TABLE connected_conversations ADD COLUMN needs_explicit_rollover INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE mcp_sign_ins ADD COLUMN link TEXT;
         ALTER TABLE mcp_sign_ins ADD COLUMN link_sent_at TEXT;
         ALTER TABLE mcp_sign_ins ADD COLUMN told_at TEXT;
         ALTER TABLE runtime_bindings DROP COLUMN last_start_attempt_at;
         CREATE TABLE poll_deferrals (project TEXT NOT NULL PRIMARY KEY, until TEXT NOT NULL, cause TEXT);
         CREATE TABLE runtime_key_locks (runtime TEXT NOT NULL, semantic_key TEXT NOT NULL, project TEXT, owner TEXT NOT NULL, acquired_at TEXT NOT NULL, PRIMARY KEY (runtime, semantic_key));
         DROP TABLE agent_availability;
         CREATE TABLE agent_availability (agent TEXT NOT NULL, model TEXT NOT NULL DEFAULT '', status TEXT NOT NULL, status_until TEXT, reason TEXT, PRIMARY KEY (agent, model));
         CREATE TABLE agent_quota (agent TEXT NOT NULL, model TEXT NOT NULL DEFAULT '', status TEXT NOT NULL, status_until TEXT, reason TEXT, PRIMARY KEY (agent, model));
         DROP TABLE holds;
         CREATE TABLE holds (todo_id TEXT NOT NULL REFERENCES todos(id) ON DELETE CASCADE, source TEXT NOT NULL, reason TEXT NOT NULL, set_by TEXT NOT NULL, set_at TEXT NOT NULL, released_at TEXT, released_by TEXT);
         CREATE UNIQUE INDEX holds_current ON holds(todo_id) WHERE released_at IS NULL;
         CREATE INDEX holds_todo ON holds (todo_id);
         DROP TABLE IF EXISTS outside_call_counts;
         DROP TABLE IF EXISTS outside_allowance_marks;
         DROP TABLE IF EXISTS read_heads;
         DROP TABLE IF EXISTS review_publications;
         ALTER TABLE wakeups DROP COLUMN last_sweep_at;
         ALTER TABLE mcp_registrations DROP COLUMN signed_return;
         ALTER TABLE mcp_sign_ins DROP COLUMN issuer_proof;
         ALTER TABLE mcp_sign_ins DROP COLUMN issuer;
         ALTER TABLE mcp_sign_ins DROP COLUMN key_set;
         ALTER TABLE mcp_sign_ins DROP COLUMN id_token_algorithms;
         DROP TABLE IF EXISTS review_gates;
         DROP TABLE IF EXISTS review_owner_approvals;
         DROP TABLE IF EXISTS review_pull_heads;
         DROP TABLE IF EXISTS github_surface_cursors;
         CREATE TABLE standing_bindings (procedure TEXT NOT NULL, project TEXT NOT NULL, session TEXT NOT NULL, PRIMARY KEY (procedure, project));
         CREATE TABLE standing_starts (procedure TEXT NOT NULL, project TEXT NOT NULL, begun_at TEXT NOT NULL, reported INTEGER NOT NULL, PRIMARY KEY (procedure, project));
         CREATE TABLE conversation_links (id TEXT PRIMARY KEY, source_identity TEXT NOT NULL, a TEXT NOT NULL, b TEXT NOT NULL, active INTEGER NOT NULL, failure TEXT);
         CREATE TABLE conversation_relay_positions (link TEXT NOT NULL REFERENCES conversation_links(id), source TEXT NOT NULL, target TEXT NOT NULL, position_json TEXT NOT NULL, seen_json TEXT NOT NULL, pending_json TEXT NOT NULL, delivered_turn TEXT, receipts_json TEXT NOT NULL DEFAULT '{}', failure TEXT, PRIMARY KEY(link,source));
         CREATE TABLE provider_deferrals (project TEXT PRIMARY KEY, until TEXT NOT NULL);
         ALTER TABLE runtime_generations ADD COLUMN legacy_evidence TEXT;
         ALTER TABLE reflections DROP COLUMN sign_off_reflected;
         ALTER TABLE reflections DROP COLUMN native_issue;
         DROP TABLE IF EXISTS conversation_turns;
         DROP TABLE IF EXISTS connector_watermarks;
         ALTER TABLE connected_conversations DROP COLUMN turns_pruned;
         CREATE TABLE conversation_messages (company TEXT NOT NULL, connector TEXT NOT NULL, conversation TEXT NOT NULL, message TEXT NOT NULL, sender TEXT NOT NULL, sender_name TEXT, sender_email TEXT, sender_is_admin INTEGER NOT NULL DEFAULT 0, is_direct INTEGER NOT NULL DEFAULT 0, written_us INTEGER NOT NULL, written_at TEXT NOT NULL, arrived_at TEXT NOT NULL, admitted_at TEXT, state TEXT NOT NULL, text TEXT NOT NULL, content TEXT, boundary TEXT, failure TEXT, unavailable_since TEXT, attempted_at TEXT, dispatch_command_id TEXT, dispatch_write_at TEXT, observed_run_id TEXT, turn TEXT, turn_ended_at TEXT, send_unknown_at TEXT, failed_turns INTEGER NOT NULL DEFAULT 0, retry_at TEXT, terminal_error_queued_at TEXT, superseded_at TEXT, admission_position INTEGER, PRIMARY KEY (company, connector, conversation, message));
         CREATE TABLE conversation_answers (company TEXT NOT NULL, connector TEXT NOT NULL, conversation TEXT NOT NULL, turn TEXT NOT NULL, piece INTEGER NOT NULL, source_message TEXT, posted_at TEXT, provider_post_id TEXT, PRIMARY KEY (company, connector, conversation, turn, piece));
         CREATE TABLE conversation_refusals (id INTEGER PRIMARY KEY);
         CREATE TABLE conversation_context_receipts (id INTEGER PRIMARY KEY);
         CREATE TABLE conversation_relay (id INTEGER PRIMARY KEY);
         CREATE TABLE conversation_missed_identities (id INTEGER PRIMARY KEY);
         CREATE TABLE connector_read_back_seed (company TEXT NOT NULL, connector TEXT NOT NULL, first_seen INTEGER, PRIMARY KEY (company, connector));
         DROP TABLE IF EXISTS review_versions;
         DROP TABLE IF EXISTS review_settlements;
         DROP TABLE IF EXISTS review_exemptions;
         DROP TABLE IF EXISTS review_derived_approvals;
         DROP INDEX IF EXISTS events_name_project;
         CREATE TABLE review_asks (project TEXT NOT NULL, commit_sha TEXT NOT NULL, session TEXT NOT NULL, candidate TEXT NOT NULL, attempt INTEGER NOT NULL, input_id TEXT NOT NULL, state TEXT NOT NULL CHECK (state IN ('queued','asked','undelivered')), cause TEXT, queued_at TEXT NOT NULL, changed_at TEXT NOT NULL, PRIMARY KEY (project, commit_sha, session));
         DROP TABLE IF EXISTS github_mention_cursors;
         DROP INDEX IF EXISTS runtime_inputs_github_mention_id;
         DROP INDEX IF EXISTS runtime_inputs_dispatch_command;
         ALTER TABLE runtime_inputs DROP COLUMN dispatch_command_id;
         ALTER TABLE reflections ADD COLUMN comments_since TEXT;
         CREATE TABLE inbound_commands (todo_id TEXT NOT NULL, comment_id INTEGER NOT NULL, reply TEXT, reply_pending INTEGER NOT NULL DEFAULT 0, commanded_at TEXT, PRIMARY KEY (todo_id, comment_id));
         DROP INDEX IF EXISTS stamps_decision_source_key;
         ALTER TABLE stamps ADD COLUMN source_comment INTEGER;
         ALTER TABLE stamps DROP COLUMN source_comment_key;
         CREATE UNIQUE INDEX stamps_decision_source ON stamps(todo_id, source_comment) WHERE source_comment IS NOT NULL;
         ALTER TABLE todos RENAME COLUMN retired_agent TO agent;
         ALTER TABLE todos RENAME COLUMN retired_tier TO tier;
         PRAGMA user_version=48;",
    )
    .unwrap();
    let refused_v48 = project.todo(["list"]).failure();
    insta::assert_snapshot!(
        shown(&String::from_utf8_lossy(&refused_v48.get_output().stderr)),
        @"instrukt: the state database at [DB] is at schema version 48, older than the [CURRENT] this instrukt requires; migrate it with `instrukt install`"
    );
    env.upgrade().success();
    assert_eq!(
        db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        instrukt_core::state_db::schema_version()
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM sqlite_master WHERE name = 'inbound_commands'",
            [],
            |row| row.get::<_, u32>(0)
        )
        .unwrap(),
        0
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM sqlite_master WHERE name = 'review_asks'",
            [],
            |row| row.get::<_, u32>(0)
        )
        .unwrap(),
        0
    );
    let review_objects_present: u32 = db
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name IN (
                'review_settlements',
                'review_versions',
                'review_exemptions',
                'review_derived_approvals',
                'events_name_project'
             )",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        review_objects_present, 5,
        "v50 migration must create consolidated review tables and events_name_project inside state/instrukt.db"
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
    let mention_index_present: u32 = db
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name = 'runtime_inputs_github_mention_id'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        mention_index_present, 1,
        "v49 migration must create runtime_inputs_github_mention_id inside state/instrukt.db"
    );
    for removed in [
        "github_mention_surfaces",
        "github_mentions_seen",
        "github_mention_dedupe",
    ] {
        let present: u32 = db
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [removed],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            present, 0,
            "v49 migration must not create collapsed table {removed}"
        );
    }
    assert!(
        !env.instrukt_home()
            .join("state/github-mentions.db")
            .exists(),
        "mention state lives in state/instrukt.db, never a satellite github-mentions.db"
    );
    assert!(
        !env.instrukt_home().join("state/effect-intents.db").exists(),
        "effect-intents.db must not be created"
    );

    // Golden forward migration v50 -> v51 through the real upgrade boundary:
    // preserves unsettled cutoffs, seeds settled watermarks from legacy
    // `state/connector-read-back.sqlite`, backfills `conversation_turns`,
    // drops the 7 retired conversation tables, unlinks regular legacy files
    // post-commit, and refuses symlinked legacy files.
    drop(db);
    let legacy_rb = state.join("connector-read-back.sqlite");
    let legacy_rb_wal = state.join("connector-read-back.sqlite-wal");
    {
        let rb = Connection::open(&legacy_rb).unwrap();
        rb.execute_batch(
            "CREATE TABLE scans(company TEXT NOT NULL, connector TEXT NOT NULL, retained_until INTEGER, PRIMARY KEY(company, connector));
             INSERT INTO scans VALUES ('acme', 'settled-conn', 1700000000000000);
             INSERT INTO scans VALUES ('acme', 'unsettled-conn', 1700000000000000);
             INSERT INTO scans VALUES ('acme', 'never-scanned', NULL);",
        )
        .unwrap();
    }
    std::fs::write(&legacy_rb_wal, b"stale wal").unwrap();
    let db = Connection::open(&file).unwrap();
    db.execute_batch(
        "DROP TABLE IF EXISTS outside_pull_requests;
         CREATE TABLE withdrawal_intents (todo_id TEXT PRIMARY KEY REFERENCES todos(id) ON DELETE CASCADE, branch TEXT, branch_head TEXT, worktrees TEXT NOT NULL, workspace_path TEXT NOT NULL, workspace TEXT NOT NULL, branch_state TEXT NOT NULL DEFAULT 'pending', started_at TEXT NOT NULL);
         CREATE TABLE connector_states (company TEXT NOT NULL, connector TEXT NOT NULL, state TEXT NOT NULL, failure TEXT, updated_at TEXT NOT NULL, PRIMARY KEY (company, connector));
         ALTER TABLE connected_conversations ADD COLUMN needs_explicit_rollover INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE mcp_sign_ins ADD COLUMN link TEXT;
         ALTER TABLE mcp_sign_ins ADD COLUMN link_sent_at TEXT;
         ALTER TABLE mcp_sign_ins ADD COLUMN told_at TEXT;
         ALTER TABLE runtime_bindings DROP COLUMN last_start_attempt_at;
         CREATE TABLE poll_deferrals (project TEXT NOT NULL PRIMARY KEY, until TEXT NOT NULL, cause TEXT);
         CREATE TABLE runtime_key_locks (runtime TEXT NOT NULL, semantic_key TEXT NOT NULL, project TEXT, owner TEXT NOT NULL, acquired_at TEXT NOT NULL, PRIMARY KEY (runtime, semantic_key));
         DROP TABLE agent_availability;
         CREATE TABLE agent_availability (agent TEXT NOT NULL, model TEXT NOT NULL DEFAULT '', status TEXT NOT NULL, status_until TEXT, reason TEXT, PRIMARY KEY (agent, model));
         CREATE TABLE agent_quota (agent TEXT NOT NULL, model TEXT NOT NULL DEFAULT '', status TEXT NOT NULL, status_until TEXT, reason TEXT, PRIMARY KEY (agent, model));
         DROP TABLE holds;
         CREATE TABLE holds (todo_id TEXT NOT NULL REFERENCES todos(id) ON DELETE CASCADE, source TEXT NOT NULL, reason TEXT NOT NULL, set_by TEXT NOT NULL, set_at TEXT NOT NULL, released_at TEXT, released_by TEXT);
         CREATE UNIQUE INDEX holds_current ON holds(todo_id) WHERE released_at IS NULL;
         CREATE INDEX holds_todo ON holds (todo_id);
         DROP TABLE IF EXISTS outside_call_counts;
         DROP TABLE IF EXISTS outside_allowance_marks;
         DROP TABLE IF EXISTS read_heads;
         DROP TABLE IF EXISTS review_publications;
         ALTER TABLE wakeups DROP COLUMN last_sweep_at;
         ALTER TABLE mcp_registrations DROP COLUMN signed_return;
         ALTER TABLE mcp_sign_ins DROP COLUMN issuer_proof;
         ALTER TABLE mcp_sign_ins DROP COLUMN issuer;
         ALTER TABLE mcp_sign_ins DROP COLUMN key_set;
         ALTER TABLE mcp_sign_ins DROP COLUMN id_token_algorithms;
         DROP TABLE IF EXISTS review_gates;
         DROP TABLE IF EXISTS review_owner_approvals;
         DROP TABLE IF EXISTS review_pull_heads;
         DROP TABLE IF EXISTS github_surface_cursors;
         CREATE TABLE github_mention_cursors (todo_id TEXT NOT NULL REFERENCES todos (id) ON DELETE CASCADE, scope_key TEXT NOT NULL, target_number INTEGER NOT NULL, last_comment_key TEXT NOT NULL, last_comment_at TEXT NOT NULL, PRIMARY KEY (todo_id, scope_key));
         CREATE TABLE standing_bindings (procedure TEXT NOT NULL, project TEXT NOT NULL, session TEXT NOT NULL, PRIMARY KEY (procedure, project));
         CREATE TABLE standing_starts (procedure TEXT NOT NULL, project TEXT NOT NULL, begun_at TEXT NOT NULL, reported INTEGER NOT NULL, PRIMARY KEY (procedure, project));
         CREATE TABLE conversation_links (id TEXT PRIMARY KEY, source_identity TEXT NOT NULL, a TEXT NOT NULL, b TEXT NOT NULL, active INTEGER NOT NULL, failure TEXT);
         CREATE TABLE conversation_relay_positions (link TEXT NOT NULL REFERENCES conversation_links(id), source TEXT NOT NULL, target TEXT NOT NULL, position_json TEXT NOT NULL, seen_json TEXT NOT NULL, pending_json TEXT NOT NULL, delivered_turn TEXT, receipts_json TEXT NOT NULL DEFAULT '{}', failure TEXT, PRIMARY KEY(link,source));
         CREATE TABLE provider_deferrals (project TEXT PRIMARY KEY, until TEXT NOT NULL);
         ALTER TABLE runtime_generations ADD COLUMN legacy_evidence TEXT;
         ALTER TABLE reflections DROP COLUMN sign_off_reflected;
         ALTER TABLE reflections DROP COLUMN native_issue;
         DROP TABLE IF EXISTS conversation_turns;
         DROP TABLE IF EXISTS connector_watermarks;
         ALTER TABLE connected_conversations DROP COLUMN turns_pruned;
         CREATE TABLE conversation_messages (company TEXT NOT NULL, connector TEXT NOT NULL, conversation TEXT NOT NULL, message TEXT NOT NULL, sender TEXT NOT NULL, sender_name TEXT, sender_email TEXT, sender_is_admin INTEGER NOT NULL DEFAULT 0, is_direct INTEGER NOT NULL DEFAULT 0, written_us INTEGER NOT NULL, written_at TEXT NOT NULL, arrived_at TEXT NOT NULL, admitted_at TEXT, state TEXT NOT NULL, text TEXT NOT NULL, content TEXT, boundary TEXT, failure TEXT, unavailable_since TEXT, attempted_at TEXT, dispatch_command_id TEXT, dispatch_write_at TEXT, observed_run_id TEXT, turn TEXT, turn_ended_at TEXT, send_unknown_at TEXT, failed_turns INTEGER NOT NULL DEFAULT 0, retry_at TEXT, terminal_error_queued_at TEXT, superseded_at TEXT, admission_position INTEGER, PRIMARY KEY (company, connector, conversation, message));
         CREATE TABLE conversation_answers (company TEXT NOT NULL, connector TEXT NOT NULL, conversation TEXT NOT NULL, turn TEXT NOT NULL, piece INTEGER NOT NULL, source_message TEXT, posted_at TEXT, provider_post_id TEXT, PRIMARY KEY (company, connector, conversation, turn, piece));
         CREATE TABLE conversation_refusals (id INTEGER PRIMARY KEY);
         CREATE TABLE conversation_context_receipts (id INTEGER PRIMARY KEY);
         CREATE TABLE conversation_relay (id INTEGER PRIMARY KEY);
         CREATE TABLE conversation_missed_identities (id INTEGER PRIMARY KEY);
         CREATE TABLE connector_read_back_seed (company TEXT NOT NULL, connector TEXT NOT NULL, first_seen INTEGER, PRIMARY KEY (company, connector));
         INSERT INTO conversation_messages(company, connector, conversation, message, sender, sender_name, sender_email, sender_is_admin, is_direct, written_us, written_at, arrived_at, state, text, boundary, dispatch_command_id, failed_turns)
         VALUES ('acme', 'settled-conn', 'D1', 'm1', 'USTEVEN', 'Steven', 'steven@example.com', 1, 1, 1699999000000000, '2026-11-18T00:00:00Z', '2026-11-18T00:00:00Z', 'answered', 'Done', 'b1', 'cmd-1', 0);
         INSERT INTO conversation_answers(company, connector, conversation, turn, piece, source_message, posted_at, provider_post_id) VALUES ('acme', 'settled-conn', 'D1', 't1', 0, 'm1', '2026-11-18T00:01:00Z', 'p1');
         INSERT INTO conversation_messages(company, connector, conversation, message, sender, sender_name, sender_email, sender_is_admin, is_direct, written_us, written_at, arrived_at, state, text, failed_turns)
         VALUES ('acme', 'unsettled-conn', 'D2', 'm2', 'USTEVEN', 'Steven', 'steven@example.com', 0, 1, 1699999500000000, '2026-11-18T00:00:00Z', '2026-11-18T00:00:00Z', 'pending', 'Still waiting', 1);
         ALTER TABLE todos RENAME COLUMN retired_agent TO agent;
         ALTER TABLE todos RENAME COLUMN retired_tier TO tier;
         PRAGMA user_version=50;",
    )
    .unwrap();
    drop(db);
    let refused_v50 = project.todo(["list"]).failure();
    insta::assert_snapshot!(
        shown(&String::from_utf8_lossy(&refused_v50.get_output().stderr)),
        @"instrukt: the state database at [DB] is at schema version 50, older than the [CURRENT] this instrukt requires; migrate it with `instrukt install`"
    );
    // Symlinked legacy connector-read-back.sqlite is refused during v50->v51
    // pre-migration read without touching target.
    let outside_target = env.path("outside-read-back-target");
    std::fs::write(&outside_target, "do not touch").unwrap();
    let saved_rb = env.path("saved-connector-read-back.sqlite");
    std::fs::rename(&legacy_rb, &saved_rb).unwrap();
    std::os::unix::fs::symlink(&outside_target, &legacy_rb).unwrap();
    env.upgrade().failure();
    assert_eq!(
        std::fs::read_to_string(&outside_target).unwrap(),
        "do not touch"
    );
    std::fs::remove_file(&legacy_rb).unwrap();
    std::fs::rename(&saved_rb, &legacy_rb).unwrap();

    env.upgrade().success();
    assert!(
        !legacy_rb.exists(),
        "legacy connector-read-back.sqlite must be unlinked post-commit"
    );
    assert!(
        !legacy_rb_wal.exists(),
        "legacy connector-read-back.sqlite-wal must be unlinked post-commit"
    );
    let db = Connection::open(&file).unwrap();
    assert_eq!(
        db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        instrukt_core::state_db::schema_version()
    );
    for retired in [
        "conversation_messages",
        "conversation_answers",
        "conversation_refusals",
        "conversation_context_receipts",
        "conversation_relay",
        "conversation_missed_identities",
        "connector_read_back_seed",
    ] {
        let present: u32 = db
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [retired],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(present, 0, "v51 must drop retired table {retired}");
    }
    let settled_wm: Option<i64> = db
        .query_row(
            "SELECT watermark_us FROM connector_watermarks WHERE company='acme' AND connector='settled-conn'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(settled_wm, Some(1_700_000_000_000_000));
    let unsettled_wm: Option<i64> = db
        .query_row(
            "SELECT watermark_us FROM connector_watermarks WHERE company='acme' AND connector='unsettled-conn'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        unsettled_wm,
        Some(1_699_999_500_000_000),
        "unsettled connector watermark must clamp to oldest unsettled written_us"
    );
    let backfilled_status: String = db
        .query_row(
            "SELECT attempt_status FROM conversation_turns WHERE company='acme' AND connector='settled-conn' AND message='m1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(backfilled_status, "settled");

    // Once already at v51, post-upgrade satellite cleanup skips symlinks
    // without touching their targets.
    std::os::unix::fs::symlink(&outside_target, &legacy_rb).unwrap();
    env.upgrade().success();
    assert_eq!(
        std::fs::read_to_string(&outside_target).unwrap(),
        "do not touch"
    );
    assert!(std::fs::symlink_metadata(&legacy_rb).is_ok());
    std::fs::remove_file(&legacy_rb).unwrap();

    // Golden forward migration v57 -> v58: an old-shape v57 `holds` table
    // carrying both a released hold row and a current hold row migrates with
    // exact `rowid` order, `needs_human = 1`, `needs_human_by = set_by`,
    // `needs_human_at = set_at`, and loads cleanly through the real binary
    // and new `HoldRecord` model (`instrukt todo show` + `--json`).
    drop(db);
    project
        .todo([
            "create",
            "v57-held",
            "Carry existing holds over as person waits.",
            "--kind",
            "change",
            "--approved",
        ])
        .success();
    let db = Connection::open(&file).unwrap();
    let v57_todo_id: String = db
        .query_row("SELECT id FROM todos WHERE slug = 'v57-held'", [], |row| {
            row.get(0)
        })
        .unwrap();
    db.execute_batch(
        "DROP TABLE IF EXISTS outside_pull_requests;
         CREATE TABLE withdrawal_intents (todo_id TEXT PRIMARY KEY REFERENCES todos(id) ON DELETE CASCADE, branch TEXT, branch_head TEXT, worktrees TEXT NOT NULL, workspace_path TEXT NOT NULL, workspace TEXT NOT NULL, branch_state TEXT NOT NULL DEFAULT 'pending', started_at TEXT NOT NULL);
         CREATE TABLE connector_states (company TEXT NOT NULL, connector TEXT NOT NULL, state TEXT NOT NULL, failure TEXT, updated_at TEXT NOT NULL, PRIMARY KEY (company, connector));
         ALTER TABLE connected_conversations ADD COLUMN needs_explicit_rollover INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE mcp_sign_ins ADD COLUMN link TEXT;
         ALTER TABLE mcp_sign_ins ADD COLUMN link_sent_at TEXT;
         ALTER TABLE mcp_sign_ins ADD COLUMN told_at TEXT;
         ALTER TABLE runtime_bindings DROP COLUMN last_start_attempt_at;
         CREATE TABLE poll_deferrals (project TEXT NOT NULL PRIMARY KEY, until TEXT NOT NULL, cause TEXT);
         CREATE TABLE runtime_key_locks (runtime TEXT NOT NULL, semantic_key TEXT NOT NULL, project TEXT, owner TEXT NOT NULL, acquired_at TEXT NOT NULL, PRIMARY KEY (runtime, semantic_key));
         DROP TABLE agent_availability;
         CREATE TABLE agent_availability (agent TEXT NOT NULL, model TEXT NOT NULL DEFAULT '', status TEXT NOT NULL, status_until TEXT, reason TEXT, PRIMARY KEY (agent, model));
         CREATE TABLE agent_quota (agent TEXT NOT NULL, model TEXT NOT NULL DEFAULT '', status TEXT NOT NULL, status_until TEXT, reason TEXT, PRIMARY KEY (agent, model));
         DROP TABLE holds;
         CREATE TABLE holds (todo_id TEXT NOT NULL REFERENCES todos(id) ON DELETE CASCADE, source TEXT NOT NULL, reason TEXT NOT NULL, set_by TEXT NOT NULL, set_at TEXT NOT NULL, released_at TEXT, released_by TEXT);
         CREATE UNIQUE INDEX holds_current ON holds(todo_id) WHERE released_at IS NULL;
         CREATE INDEX holds_todo ON holds (todo_id);
         ALTER TABLE conversation_turns DROP COLUMN reply_reference;
         ALTER TABLE reflections DROP COLUMN native_issue;
         ALTER TABLE runtime_generations ADD COLUMN legacy_evidence TEXT;
         DROP TABLE IF EXISTS github_surface_cursors;
         CREATE TABLE github_mention_cursors (todo_id TEXT NOT NULL REFERENCES todos (id) ON DELETE CASCADE, scope_key TEXT NOT NULL, target_number INTEGER NOT NULL, last_comment_key TEXT NOT NULL, last_comment_at TEXT NOT NULL, PRIMARY KEY (todo_id, scope_key));
         CREATE TABLE review_input_cursors (project TEXT NOT NULL, pull_request INTEGER NOT NULL, scope_key TEXT NOT NULL, last_comment_key TEXT NOT NULL, last_comment_at TEXT NOT NULL, PRIMARY KEY (project, pull_request, scope_key));
         PRAGMA user_version=57;",
    )
    .unwrap();
    db.execute(
        "INSERT INTO holds (rowid, todo_id, source, reason, set_by, set_at, released_at, released_by)
         VALUES (?1, ?2, 'manual', 'earlier wait', '{\"person\":\"Alice\"}', '2026-11-01T10:00:00Z', '2026-11-01T11:00:00Z', '{\"person\":\"Bob\"}')",
        instrukt_core::state_db::rusqlite::params![10_i64, &v57_todo_id],
    )
    .unwrap();
    db.execute(
        "INSERT INTO holds (rowid, todo_id, source, reason, set_by, set_at, released_at, released_by)
         VALUES (?1, ?2, 'automatic', 'waiting on release', '{\"person\":\"instrukt runner\"}', '2026-11-02T12:00:00Z', NULL, NULL)",
        instrukt_core::state_db::rusqlite::params![20_i64, &v57_todo_id],
    )
    .unwrap();
    drop(db);

    let refused_v57 = project.todo(["list"]).failure();
    insta::assert_snapshot!(
        shown(&String::from_utf8_lossy(&refused_v57.get_output().stderr)),
        @"instrukt: the state database at [DB] is at schema version 57, older than the [CURRENT] this instrukt requires; migrate it with `instrukt install`"
    );
    env.upgrade().success();
    let db = Connection::open(&file).unwrap();
    assert_eq!(
        db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        instrukt_core::state_db::schema_version()
    );
    #[derive(Debug, PartialEq, Eq)]
    struct MigratedHold {
        rowid: i64,
        reason: String,
        needs_human: i64,
        needs_human_by: String,
        needs_human_at: String,
        set_by: String,
        set_at: String,
        released_at: Option<String>,
    }
    let migrated_holds: Vec<MigratedHold> = {
        let mut stmt = db
            .prepare(
                "SELECT rowid, reason, needs_human, needs_human_by, needs_human_at, set_by, set_at, released_at
                 FROM holds WHERE todo_id = ?1 ORDER BY rowid",
            )
            .unwrap();
        stmt.query_map([&v57_todo_id], |row| {
            Ok(MigratedHold {
                rowid: row.get(0)?,
                reason: row.get(1)?,
                needs_human: row.get(2)?,
                needs_human_by: row.get(3)?,
                needs_human_at: row.get(4)?,
                set_by: row.get(5)?,
                set_at: row.get(6)?,
                released_at: row.get(7)?,
            })
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
    };
    assert_eq!(
        migrated_holds,
        vec![
            MigratedHold {
                rowid: 10,
                reason: "earlier wait".into(),
                needs_human: 1,
                needs_human_by: "{\"person\":\"Alice\"}".into(),
                needs_human_at: "2026-11-01T10:00:00Z".into(),
                set_by: "{\"person\":\"Alice\"}".into(),
                set_at: "2026-11-01T10:00:00Z".into(),
                released_at: Some("2026-11-01T11:00:00Z".into()),
            },
            MigratedHold {
                rowid: 20,
                reason: "waiting on release".into(),
                needs_human: 1,
                needs_human_by: "{\"person\":\"instrukt runner\"}".into(),
                needs_human_at: "2026-11-02T12:00:00Z".into(),
                set_by: "{\"person\":\"instrukt runner\"}".into(),
                set_at: "2026-11-02T12:00:00Z".into(),
                released_at: None,
            },
        ]
    );
    drop(db);

    let shown_migrated = project.todo(["show", "v57-held"]).success();
    let shown_text = String::from_utf8(shown_migrated.get_output().stdout.clone()).unwrap();
    let hold_section: String = shown_text
        .lines()
        .filter(|line| {
            line.starts_with("record status:")
                || line.starts_with("hold:")
                || line.starts_with("released holds:")
                || line.starts_with("  earlier wait")
        })
        .collect::<Vec<_>>()
        .join("\n");
    insta::assert_snapshot!(hold_section, @r#"
    record status: held
    hold: waiting on release (automatic, waits on person, by instrukt runner, 2026-11-02T12:00:00Z)
    released holds:
      earlier wait (released 2026-11-01T11:00:00Z by Bob)
    "#);
    let shown_json_out = project.todo(["show", "v57-held", "--json"]).success();
    let shown_json: serde_json::Value =
        serde_json::from_slice(&shown_json_out.get_output().stdout).unwrap();
    assert_eq!(
        shown_json["ledger"]["hold_reason"],
        serde_json::json!("waiting on release")
    );
    assert_eq!(
        shown_json["ledger"]["hold_needs_human"],
        serde_json::json!(true)
    );
    let db = Connection::open(&file).unwrap();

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

#[test]
fn v51_database_migrates_to_v52_backfilling_approval_source_action_and_sign_off_reflected() {
    let project = support::Project::new();
    let home = Home::at_user_home(project.env.home().to_path_buf());
    std::fs::create_dir_all(home.state_dir()).unwrap();
    let db_path = home.state_db_file();
    if db_path.exists() {
        std::fs::remove_file(&db_path).unwrap();
    }
    let conn = Connection::open(&db_path).unwrap();
    conn.execute_batch(include_str!(
        "../../../instrukt-core/src/state_db/schema-v45.sql"
    ))
    .unwrap();
    conn.execute_batch(
        "DROP TABLE company_issuers;
         DROP TABLE event_attempts; DROP TABLE event_parking; DROP TABLE handled_events;
         DROP TABLE consumer_cursors; DROP TABLE consumer_outcomes; DROP TABLE consumer_sources;
         CREATE TABLE worktree_submissions (
             project TEXT NOT NULL, worktree TEXT NOT NULL, submission_id TEXT NOT NULL,
             branch TEXT NOT NULL, head TEXT NOT NULL, session TEXT, submitted_at TEXT NOT NULL,
             PRIMARY KEY (project, worktree)
         );
         ALTER TABLE stamps ADD COLUMN source_comment_key TEXT;
         DROP INDEX IF EXISTS stamps_decision_source;
         ALTER TABLE stamps DROP COLUMN source_comment;
         CREATE UNIQUE INDEX stamps_decision_source_key
            ON stamps (todo_id, source_comment_key)
          WHERE source_comment_key IS NOT NULL;
         DROP TABLE inbound_commands;
         ALTER TABLE reflections DROP COLUMN comments_since;
         ALTER TABLE runtime_inputs ADD COLUMN dispatch_command_id TEXT;
         CREATE TABLE github_mention_cursors (
             todo_id TEXT NOT NULL REFERENCES todos (id) ON DELETE CASCADE,
             scope_key TEXT NOT NULL, target_number INTEGER NOT NULL,
             last_comment_key TEXT NOT NULL, last_comment_at TEXT NOT NULL,
             PRIMARY KEY (todo_id, scope_key)
         );
         DROP TABLE review_asks;
         ALTER TABLE connected_conversations ADD COLUMN turns_pruned INTEGER NOT NULL DEFAULT 0;
         DROP TABLE conversation_messages;
         DROP TABLE conversation_context_receipts;
         DROP TABLE conversation_answers;
         DROP TABLE conversation_refusals;
         DROP TABLE conversation_missed_identities;
         DROP TABLE connector_read_back_seed;
         DROP TABLE conversation_relay;
         CREATE TABLE conversation_turns (
             company             TEXT NOT NULL,
             connector           TEXT NOT NULL,
             conversation        TEXT NOT NULL,
             message             TEXT NOT NULL,
             dispatch_command_id TEXT,
             attempt_status      TEXT NOT NULL CHECK (attempt_status IN ('dispatched', 'retry_pending', 'settled')),
             retry_count         INTEGER NOT NULL DEFAULT 0,
             boundary            TEXT,
             packet_ref          TEXT,
             sender              TEXT,
             sender_name         TEXT,
             sender_email        TEXT,
             sender_is_admin     INTEGER NOT NULL DEFAULT 0,
             is_direct           INTEGER NOT NULL DEFAULT 0,
             observed_run_id     TEXT,
             replied_at          TEXT,
             provider_post_id    TEXT,
             settled_at          TEXT,
             failure             TEXT,
             updated_at          TEXT NOT NULL,
             PRIMARY KEY (company, connector, conversation, message)
         );
         INSERT INTO todos (id, project, slug, kind, status, created_at, created_by, revision, catch_up, sequence)
         VALUES ('33333333333333333333333333333333', 'demo', 'v51-item', 'feature', 'active',
                 '2026-12-01T00:00:00Z', '{\"person\":\"dev\"}', 1, 'skip', 1);
         INSERT INTO stamps (todo_id, sequence, fact, at, actor, model_provenance, evidence, source_comment_key)
         VALUES ('33333333333333333333333333333333', 1, 'approval', '2026-12-01T00:01:00Z',
                 '{\"github\":\"alice\"}', 'outside_session',
                 '{\"gate\":\"prd\",\"by\":\"human\",\"target\":\"sha256:bbb\",\"carried_from\":null,\"decision_words\":\"approved\",\"source_comment_url\":\"https://github.com/acme/demo/issues/4#issuecomment-1\",\"writers\":[\"alice\"]}',
                 'issue-comment:1');
         INSERT INTO reflections (todo_id, issue_number, issue_id, pending, pull_closed)
         VALUES ('33333333333333333333333333333333', 4, 400, 0, 0);
         PRAGMA user_version = 51;",
    )
    .unwrap();
    drop(conn);

    // Unmigrated v51 database is refused until `instrukt install` migrates it through v52 and v53.
    project.todo(["show", "v51-item"]).failure();
    project.env.upgrade().success();

    // After upgrade, real binary loads the strict Approval record cleanly.
    insta::assert_snapshot!(project.ok(["show", "v51-item"]), @"
    v51-item · feature · active
    identity: 33333333333333333333333333333333
    record status: active
    created: 2026-12-01T00:00:00Z by dev
    revision: 1
    reflection: reflected to GitHub
    issue: #4
    claim: not held
    hold: none
    artifacts:
      none
    stamps:
      #1 2026-12-01T00:01:00Z prd approved by a human — sha256:bbb, source https://github.com/acme/demo/issues/4#issuecomment-1, writers alice — words: approved — by @alice (issue-comment:1)
    ");

    let db = Connection::open(&db_path).unwrap();
    let version: u32 = db
        .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
        .unwrap();
    assert_eq!(version, instrukt_core::state_db::schema_version());
    let evidence_json: String = db
        .query_row(
            "SELECT evidence FROM stamps WHERE todo_id = '33333333333333333333333333333333' AND sequence = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let evidence: serde_json::Value = serde_json::from_str(&evidence_json).unwrap();
    assert!(
        evidence
            .as_object()
            .unwrap()
            .get("source_action")
            .is_some_and(serde_json::Value::is_null),
        "v52 migration must backfill explicit null source_action on existing approval stamps"
    );
    let sign_off_reflected: i64 = db
        .query_row(
            "SELECT sign_off_reflected FROM reflections WHERE todo_id = '33333333333333333333333333333333'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(sign_off_reflected, 0);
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
        "../../../instrukt-core/src/state_db/schema-v45.sql"
    ))
    .unwrap();
    conn.execute_batch(
        "DROP TABLE company_issuers;
         DROP TABLE event_attempts; DROP TABLE event_parking; DROP TABLE handled_events;
         DROP TABLE consumer_cursors; DROP TABLE consumer_outcomes; DROP TABLE consumer_sources;
         CREATE TABLE worktree_submissions (
             project TEXT NOT NULL, worktree TEXT NOT NULL, submission_id TEXT NOT NULL,
             branch TEXT NOT NULL, head TEXT NOT NULL, session TEXT, submitted_at TEXT NOT NULL,
             PRIMARY KEY (project, worktree)
         );
         ALTER TABLE stamps ADD COLUMN source_comment_key TEXT;
         DROP INDEX IF EXISTS stamps_decision_source;
         ALTER TABLE stamps DROP COLUMN source_comment;
         CREATE UNIQUE INDEX stamps_decision_source_key
            ON stamps (todo_id, source_comment_key)
          WHERE source_comment_key IS NOT NULL;
         DROP TABLE inbound_commands;
         ALTER TABLE reflections DROP COLUMN comments_since;
         ALTER TABLE runtime_inputs ADD COLUMN dispatch_command_id TEXT;
         CREATE TABLE github_mention_cursors (
             todo_id TEXT NOT NULL REFERENCES todos (id) ON DELETE CASCADE,
             scope_key TEXT NOT NULL, target_number INTEGER NOT NULL,
             last_comment_key TEXT NOT NULL, last_comment_at TEXT NOT NULL,
             PRIMARY KEY (todo_id, scope_key)
         );
         DROP TABLE review_asks;
         CREATE TABLE review_settlements (project TEXT NOT NULL, commit_id TEXT NOT NULL, standing TEXT NOT NULL, cause TEXT, changed_at TEXT NOT NULL, PRIMARY KEY (project, commit_id));
         CREATE TABLE review_versions (project TEXT NOT NULL, commit_id TEXT NOT NULL, version INTEGER NOT NULL, verdict TEXT NOT NULL, reviewer TEXT, model TEXT, recorded_at TEXT NOT NULL, findings TEXT, PRIMARY KEY (project, commit_id, version));
         CREATE TABLE review_exemptions (project TEXT NOT NULL, commit_id TEXT NOT NULL, basis TEXT NOT NULL, recorded_at TEXT NOT NULL, PRIMARY KEY (project, commit_id));
         CREATE TABLE review_derived_approvals (project TEXT NOT NULL, commit_id TEXT NOT NULL, derived_from TEXT NOT NULL, recorded_at TEXT NOT NULL, PRIMARY KEY (project, commit_id));
         ALTER TABLE connected_conversations ADD COLUMN turns_pruned INTEGER NOT NULL DEFAULT 0;
         CREATE TABLE conversation_turns (company TEXT NOT NULL, connector TEXT NOT NULL, conversation TEXT NOT NULL, turn TEXT NOT NULL, source_message TEXT, packet_ref TEXT, started_at TEXT NOT NULL, ended_at TEXT, PRIMARY KEY (company, connector, conversation, turn));
         CREATE TABLE connector_watermarks (company TEXT NOT NULL, connector TEXT NOT NULL, watermark_us INTEGER NOT NULL, PRIMARY KEY (company, connector));
         DROP TABLE conversation_messages;
         DROP TABLE conversation_context_receipts;
         DROP TABLE conversation_answers;
         DROP TABLE conversation_refusals;
         DROP TABLE conversation_missed_identities;
         DROP TABLE connector_read_back_seed;
         DROP TABLE conversation_relay;
         ALTER TABLE reflections ADD COLUMN sign_off_reflected INTEGER NOT NULL DEFAULT 0;
         CREATE TABLE review_gates (project TEXT NOT NULL, pull_request INTEGER NOT NULL, cause TEXT NOT NULL, asked_by TEXT, owner_actor TEXT, source_ref TEXT NOT NULL, head_commit TEXT NOT NULL, involved_at TEXT NOT NULL, todo_id TEXT, PRIMARY KEY (project, pull_request));
         CREATE TABLE review_owner_approvals (id INTEGER PRIMARY KEY, project TEXT NOT NULL, pull_request INTEGER NOT NULL, head_commit TEXT NOT NULL, owner_actor TEXT NOT NULL, source_kind TEXT NOT NULL, source_ref TEXT NOT NULL, source_url TEXT, writers TEXT NOT NULL, decision_words TEXT, carried_from_head TEXT, carried_by_session TEXT, recorded_at TEXT NOT NULL, UNIQUE (project, pull_request, head_commit));
         CREATE TABLE review_pull_heads (project TEXT NOT NULL, pull_request INTEGER NOT NULL, head_commit TEXT NOT NULL, todo_id TEXT, observed_at TEXT NOT NULL, PRIMARY KEY (project, pull_request, head_commit));
         CREATE TABLE review_input_cursors (project TEXT NOT NULL, pull_request INTEGER NOT NULL, scope_key TEXT NOT NULL, last_comment_key TEXT NOT NULL, last_comment_at TEXT NOT NULL, PRIMARY KEY (project, pull_request, scope_key));
         ALTER TABLE mcp_registrations ADD COLUMN signed_return INTEGER CHECK (signed_return IN (0, 1));
         ALTER TABLE mcp_sign_ins ADD COLUMN issuer_proof TEXT CHECK (issuer_proof IN ('named_return', 'accepted', 'signed_return'));
         ALTER TABLE mcp_sign_ins ADD COLUMN issuer TEXT;
         ALTER TABLE mcp_sign_ins ADD COLUMN key_set TEXT;
         ALTER TABLE mcp_sign_ins ADD COLUMN id_token_algorithms TEXT;
         CREATE TABLE outside_call_counts (hour_utc TEXT NOT NULL, service TEXT NOT NULL, scope TEXT NOT NULL, resource TEXT NOT NULL, caller TEXT NOT NULL, charged INTEGER NOT NULL, count INTEGER NOT NULL, PRIMARY KEY (hour_utc, service, scope, resource, caller, charged));
         CREATE TABLE outside_allowance_marks (service TEXT NOT NULL, scope TEXT NOT NULL, resource TEXT NOT NULL, reset_at TEXT NOT NULL, limit_total INTEGER NOT NULL, remaining INTEGER NOT NULL, trigger_caller TEXT NOT NULL, marked_at TEXT NOT NULL, notified_at TEXT, PRIMARY KEY (service, scope, resource, reset_at));
         CREATE TABLE read_heads (project TEXT NOT NULL, subject_kind TEXT NOT NULL, subject_key TEXT NOT NULL, head TEXT NOT NULL, observed_at TEXT NOT NULL, PRIMARY KEY (project, subject_kind, subject_key));
         CREATE TABLE review_publications (project TEXT NOT NULL, commit_id TEXT NOT NULL, destination_kind TEXT NOT NULL, pull_request INTEGER NOT NULL, verdict TEXT NOT NULL, name TEXT NOT NULL, moment TEXT NOT NULL, status_state TEXT, status_description TEXT, review_url TEXT, written_at TEXT NOT NULL, PRIMARY KEY (project, commit_id, destination_kind, pull_request));
         ALTER TABLE wakeups ADD COLUMN last_sweep_at TEXT;",
    )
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
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    conn.pragma_update(None, "user_version", 55).unwrap();
}

// spec: project/instrukt/spec/feature/work/state-database UC-SD7
#[test]
fn upgrading_state_database_encrypts_stored_credentials_in_place_and_in_backups() {
    use std::io::Read as _;
    use std::os::unix::fs::PermissionsExt as _;

    use instrukt_core::config::GLOBAL_SCHEMA_VERSION;
    use instrukt_core::state_db::{
        CredentialAad, StateCredentialKey, StoredCredentialKind, classify_stored_credential,
        quick_check,
    };

    const LIVE_ACCESS: &str = "sd7-live-access-token-plaintext-9911";
    const LIVE_REFRESH: &str = "sd7-live-refresh-token-plaintext-8822";
    const LIVE_SECRET: &str = "sd7-live-dcr-secret-plaintext-7733";
    const LIVE_VERIFIER: &str = "sd7-live-pkce-verifier-plaintext-6644";
    const EARLIER_ACCESS: &str = "sd7-earlier-backup-access-plaintext-5511";
    const EARLIER_REFRESH: &str = "sd7-earlier-backup-refresh-plaintext-4422";
    const EARLIER_SECRET: &str = "sd7-earlier-backup-secret-plaintext-3333";
    const EARLIER_VERIFIER: &str = "sd7-earlier-backup-verifier-plaintext-2244";

    let project = support::Project::new();
    let home = Home::at_user_home(project.env.home().to_path_buf());
    std::fs::create_dir_all(home.state_dir()).unwrap();
    let db_path = home.state_db_file();
    if db_path.exists() {
        std::fs::remove_file(&db_path).unwrap();
    }
    seed_v55_with_plaintext_credentials(
        &db_path,
        "retained-live-todo",
        LIVE_ACCESS,
        LIVE_REFRESH,
        LIVE_SECRET,
        LIVE_VERIFIER,
    );

    // Seed an earlier pre-migration backup copy holding plaintext credentials.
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
    // Switch earlier backup to DELETE mode as pre-migrate backups are stored.
    {
        let conn = Connection::open(&earlier_backup_db).unwrap();
        conn.pragma_update(None, "journal_mode", "DELETE").unwrap();
    }

    let secrets_before = std::fs::read(home.secrets_file()).ok();
    assert!(
        StateCredentialKey::load(&home).is_err(),
        "INSTRUKT_STATE_KEY must not exist before upgrade"
    );
    let live_bytes_before = std::fs::read(&db_path).unwrap();
    let earlier_bytes_before = std::fs::read(&earlier_backup_db).unwrap();

    // 1. `instrukt install --check` reports both the older live DB and the earlier
    //    plaintext pre-migration backup without modifying disk or creating/modifying secrets.env.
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
                .replace(db_path.to_str().unwrap(), "[DB]")
                .replace(earlier_backup_db.to_str().unwrap(), "[EARLIER_BACKUP]")
        })
        .filter(|f| f.contains("[DB]") || f.contains("[EARLIER_BACKUP]"))
        .collect();
    insta::assert_json_snapshot!(upgrade_findings, @r#"
    [
      "the state database ([DB]): schema version 55 is older than this build's 66; run `instrukt install` to back it up and migrate it",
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
    assert_eq!(std::fs::read(&db_path).unwrap(), live_bytes_before);
    assert_eq!(
        std::fs::read(&earlier_backup_db).unwrap(),
        earlier_bytes_before
    );

    // 2. `instrukt install` advances live DB to schema 56, encrypts all 4 columns,
    //    preserves retained work records, and eliminates plaintext on disk.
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

    let live_conn = Connection::open(&db_path).unwrap();
    assert_eq!(
        live_conn
            .pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
            .unwrap(),
        instrukt_core::state_db::schema_version()
    );
    let retained_count: i64 = live_conn
        .query_row(
            "SELECT count(*) FROM todos WHERE slug = 'retained-live-todo'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(retained_count, 1);
    let (enc_access, enc_refresh): (String, String) = live_conn
        .query_row(
            "SELECT access_token, refresh_token FROM mcp_logins WHERE company='acme' AND person='alice@example.com' AND server='drive'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let enc_secret: String = live_conn
        .query_row(
            "SELECT client_secret FROM mcp_registrations WHERE return_id='ret-sd7'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let enc_verifier: String = live_conn
        .query_row(
            "SELECT code_verifier FROM mcp_sign_ins WHERE state_digest='sd7-digest'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    drop(live_conn);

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
        LIVE_ACCESS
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
        LIVE_REFRESH
    );
    assert_eq!(
        key.decrypt(
            CredentialAad::McpRegistrationClientSecret {
                return_id: "ret-sd7",
            },
            &enc_secret
        )
        .unwrap(),
        LIVE_SECRET
    );
    assert_eq!(
        key.decrypt(
            CredentialAad::McpSignInCodeVerifier {
                state_digest: "sd7-digest",
            },
            &enc_verifier
        )
        .unwrap(),
        LIVE_VERIFIER
    );

    // 3. Zero plaintext bytes remain in live state/instrukt.db, its WAL, the new
    //    pre-migration backup copy, or the earlier pre-migration backup copy.
    let live_raw = std::fs::read(&db_path).unwrap();
    let wal_path = home.state_dir().join("instrukt.db-wal");
    let wal_raw = std::fs::read(&wal_path).unwrap_or_default();
    assert!(
        wal_raw.is_empty(),
        "post-v56 WAL must be truncated to 0 bytes, found {} bytes",
        wal_raw.len()
    );
    for plain in [LIVE_ACCESS, LIVE_REFRESH, LIVE_SECRET, LIVE_VERIFIER] {
        assert!(!contains_subslice(&live_raw, plain.as_bytes()));
    }

    let backups_root = home.root().join("backups");
    let new_backup_dir = std::fs::read_dir(&backups_root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p != &earlier_backup_dir)
        .expect("upgrade must create a new pre-migration backup directory");
    let new_backup_db = new_backup_dir.join("state/instrukt.db");

    for (
        copy_path,
        expected_slug,
        expected_access,
        expected_refresh,
        expected_secret,
        expected_verifier,
    ) in [
        (
            &new_backup_db,
            "retained-live-todo",
            LIVE_ACCESS,
            LIVE_REFRESH,
            LIVE_SECRET,
            LIVE_VERIFIER,
        ),
        (
            &earlier_backup_db,
            "retained-earlier-todo",
            EARLIER_ACCESS,
            EARLIER_REFRESH,
            EARLIER_SECRET,
            EARLIER_VERIFIER,
        ),
    ] {
        quick_check(copy_path).unwrap();
        assert_eq!(
            std::fs::symlink_metadata(copy_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        let raw = std::fs::read(copy_path).unwrap();
        for plain in [
            expected_access,
            expected_refresh,
            expected_secret,
            expected_verifier,
        ] {
            assert!(
                !contains_subslice(&raw, plain.as_bytes()),
                "plaintext leaked in backup copy {}",
                copy_path.display()
            );
        }
        let conn = Connection::open(copy_path).unwrap();
        assert_eq!(
            conn.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
                .unwrap(),
            55
        );
        let work_rows: i64 = conn
            .query_row(
                "SELECT count(*) FROM todos WHERE slug = ?1",
                [expected_slug],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(work_rows, 1);
        let (acc, refr): (String, String) = conn
            .query_row(
                "SELECT access_token, refresh_token FROM mcp_logins WHERE company='acme'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            key.decrypt(
                CredentialAad::McpLoginAccessToken {
                    company: "acme",
                    person: "alice@example.com",
                    server: "drive",
                },
                &acc
            )
            .unwrap(),
            expected_access
        );
        assert_eq!(
            key.decrypt(
                CredentialAad::McpLoginRefreshToken {
                    company: "acme",
                    person: "alice@example.com",
                    server: "drive",
                },
                &refr
            )
            .unwrap(),
            expected_refresh
        );
    }

    // 4. Restoring the encrypted earlier v55 backup onto the schema-56 build migrates
    //    cleanly to v56 with ZERO double-encryption.
    for side in ["-wal", "-shm", "-journal"] {
        let _ = std::fs::remove_file(home.state_dir().join(format!("instrukt.db{side}")));
    }
    std::fs::copy(&earlier_backup_db, &db_path).unwrap();
    project.env.upgrade().success();
    let restored_conn = Connection::open(&db_path).unwrap();
    assert_eq!(
        restored_conn
            .pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
            .unwrap(),
        instrukt_core::state_db::schema_version()
    );
    let (restored_access, restored_refresh): (String, String) = restored_conn
        .query_row(
            "SELECT access_token, refresh_token FROM mcp_logins WHERE company='acme'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    drop(restored_conn);
    assert_eq!(
        key.decrypt(
            CredentialAad::McpLoginAccessToken {
                company: "acme",
                person: "alice@example.com",
                server: "drive",
            },
            &restored_access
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
            &restored_refresh
        )
        .unwrap(),
        EARLIER_REFRESH
    );

    // 5. Subsequent `instrukt backup run` archives carry zero plaintext inside the
    //    snapshotted state/instrukt.db alongside secrets.env.
    //    Pin an `a`-`f` machine id so `_validated/<mid>/...` sorts before
    //    `<mid>/...` in FakeS3's lexicographic key listing.
    let backup_machine_id = "fedcba9876543210fedcba9876543210";
    std::fs::write(home.machine_id_file(), format!("{backup_machine_id}\n")).unwrap();
    let s3 = instrukt_test_support::s3::FakeS3::start().unwrap();
    let identity = age::x25519::Identity::generate();
    let recipient = identity.to_public().to_string();
    let notify_script = project.env.path("notify-sd7.sh");
    std::fs::write(&notify_script, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&notify_script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let global_yaml = format!(
        "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  runtime: t3\n  notify: {}\nbackup:\n  endpoint: {}\n  region: auto\n  bucket: home-backups\n  access_key_id: ${{BACKUP_ACCESS_KEY_ID}}\n  secret_access_key: ${{BACKUP_SECRET_ACCESS_KEY}}\n  age_recipient: {recipient}\n  keep: 3\n",
        notify_script.display(),
        s3.endpoint()
    );
    std::fs::write(home.global_config(), global_yaml).unwrap();
    project
        .env
        .instrukt(&project.env.path(""))
        .args(["secrets", "set", "BACKUP_ACCESS_KEY_ID"])
        .write_stdin("AKIA_SD7_TEST")
        .assert()
        .success();
    project
        .env
        .instrukt(&project.env.path(""))
        .args(["secrets", "set", "BACKUP_SECRET_ACCESS_KEY"])
        .write_stdin("SECRET_SD7_TEST")
        .assert()
        .success();
    project
        .env
        .run(&project.env.path(""), ["backup", "run"])
        .success();

    let live_prefix = format!("{backup_machine_id}/");
    let archive_key = s3
        .keys()
        .into_iter()
        .find(|k| k.starts_with(&live_prefix) && k.ends_with(".tar.zst.age"))
        .expect("backup run must upload encrypted .tar.zst.age archive");
    let ciphertext = s3.get_bytes(&archive_key).unwrap();
    let decryptor = age::Decryptor::new(ciphertext.as_slice()).unwrap();
    let age_reader = decryptor
        .decrypt(std::iter::once(&identity as &dyn age::Identity))
        .unwrap();
    let zstd_reader = zstd::stream::read::Decoder::new(age_reader).unwrap();
    let mut tar_archive = tar::Archive::new(zstd_reader);
    let mut archived_db = None;
    let mut archived_secrets = None;
    for entry in tar_archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let name = entry.path().unwrap().display().to_string();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        if name.ends_with("state/instrukt.db") {
            archived_db = Some(bytes);
        } else if name.ends_with("secrets.env") {
            archived_secrets = Some(bytes);
        }
    }
    let archived_db = archived_db.expect("backup archive must include state/instrukt.db");
    let archived_secrets = archived_secrets.expect("backup archive must include secrets.env");
    for plain in [
        EARLIER_ACCESS,
        EARLIER_REFRESH,
        EARLIER_SECRET,
        EARLIER_VERIFIER,
    ] {
        assert!(
            !contains_subslice(&archived_db, plain.as_bytes()),
            "offsite backup archive leaked plaintext credential in state/instrukt.db"
        );
    }
    // Verify archived secrets.env + archived state/instrukt.db restore cleanly together.
    let restored_root = project.env.path("archived-restore");
    let restored_home = Home::at_user_home(restored_root);
    std::fs::create_dir_all(restored_home.state_dir()).unwrap();
    std::fs::write(restored_home.secrets_file(), &archived_secrets).unwrap();
    std::fs::set_permissions(
        restored_home.secrets_file(),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    std::fs::write(restored_home.state_db_file(), &archived_db).unwrap();
    let archived_key = StateCredentialKey::load(&restored_home).unwrap();
    let (arch_acc, arch_refr): (String, String) = Connection::open(restored_home.state_db_file())
        .unwrap()
        .query_row(
            "SELECT access_token, refresh_token FROM mcp_logins WHERE company='acme'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        archived_key
            .decrypt(
                CredentialAad::McpLoginAccessToken {
                    company: "acme",
                    person: "alice@example.com",
                    server: "drive",
                },
                &arch_acc
            )
            .unwrap(),
        EARLIER_ACCESS
    );
    assert_eq!(
        archived_key
            .decrypt(
                CredentialAad::McpLoginRefreshToken {
                    company: "acme",
                    person: "alice@example.com",
                    server: "drive",
                },
                &arch_refr
            )
            .unwrap(),
        EARLIER_REFRESH
    );
}
