//! Unbound golden v62 -> v63 state-database migration test
//! (`project/instrukt/spec/feature/work/state-database`).
//!
//! Exercises the real upgrade path (`StoreDb::open_migrating`) and current typed
//! readers across work (`session_bindings`, `contribution_settlements`), runner
//! (`read_heads`, `current_contribution_offer_in_tx`), and runtime
//! (`RuntimeStart` `worktree.resolution` across all six tables).

use std::collections::BTreeSet;
use std::sync::Arc;

use instrukt_core::config::Env;
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_core::state_db::rusqlite::{Connection, params};
use instrukt_core::state_db::{StateDb, Store, StoreDb};
use instrukt_runner::interfaces::{AssignmentKind, TaskRunAuthorization};
use instrukt_runner::state::{
    ContributionObservationRecord, ReadSubjectKind, RunnerState, current_contribution_offer_in_tx,
    load_read_heads, prune_read_heads, record_read_heads, upsert_contribution_observation,
};
use instrukt_runtime::{RuntimeRegistry, RuntimeStart, WorktreeResolution};
use instrukt_todos::work::Work;
use jiff::Timestamp;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn rewind_to_v62(conn: &Connection) -> TestResult {
    conn.execute_batch(
        "DROP TABLE IF EXISTS contribution_settlements;
         DROP TABLE IF EXISTS read_heads;
         CREATE TABLE read_heads (
             project      TEXT NOT NULL,
             subject_kind TEXT NOT NULL CHECK (subject_kind IN ('candidate', 'canonical', 'dependency', 'proposal')),
             subject_key  TEXT NOT NULL,
             head         TEXT NOT NULL,
             observed_at  TEXT NOT NULL,
             PRIMARY KEY (project, subject_kind, subject_key)
         );
         PRAGMA user_version = 62;",
    )?;
    Ok(())
}

fn legacy_request_with_worktree(key: &str, branch: &str, base: &str) -> String {
    serde_json::json!({
        "checkout": "/repo/demo",
        "key": key,
        "title": "Demo work",
        "brief": "Assignment.",
        "worktree": {
            "from": "origin/main",
            "base": base,
            "branch": branch
        }
    })
    .to_string()
}

fn legacy_request_without_worktree(key: &str) -> String {
    serde_json::json!({
        "checkout": "/repo/demo",
        "key": key,
        "title": "Standing work",
        "brief": "Assignment.",
        "worktree": null
    })
    .to_string()
}

#[test]
fn golden_v62_database_migrates_to_v63_preserving_prior_records_and_enforcing_settlement_uniqueness()
-> TestResult {
    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("instrukt-v62-v63-"))?;
    let home = Home::at_user_home(dir.path().join("home"));
    let db_store = Store::state(&home);
    let parent = db_store
        .file
        .parent()
        .ok_or("state db path has no parent")?;
    fsx::create_dir_all(parent)?;

    // Create a clean store, rewind to genuine v62 shape, and populate golden v62 rows.
    let v62_db = StoreDb::open_migrating(&db_store)?;
    let conn = v62_db.conn();
    rewind_to_v62(conn)?;

    let sha_a = "a".repeat(40);
    let sha_b = "b".repeat(40);
    let sha_c = "c".repeat(40);
    let sha_d = "d".repeat(40);
    let sha_e = "e".repeat(40);

    // 1. Existing todos + v60 session_bindings (one pending worktree driver lacking
    //    `placement_resolution`, plus one v59 task binding with `task_run`).
    let pending_driver_evidence = serde_json::json!({
        "role": "todo-orchestrator",
        "session": null,
        "worktree": null,
        "runtime": "t3",
        "native_placement": null,
        "assignment": "driver",
        "occurrence": null,
        "attempt": 1,
        "semantic_key": "instrukt:todo:demo/11111111111111111111111111111111:todo-orchestrator:1",
        "native_assignment": null,
        "lane": "work",
        "start_from": "origin/main",
        "no_start_reason": null,
        "branch": "ordinary/work",
        "base_head": sha_a,
        "completion_sequence": null,
        "completed_head": null,
        "failure_reason": null,
        "failure_head": null,
        "failure_workspace": null,
        "failed_at": null,
        "released_at": null
    })
    .to_string();
    let task_binding_evidence = serde_json::json!({
        "role": "task-runner",
        "session": "t3:task-1",
        "worktree": null,
        "runtime": "t3",
        "native_placement": null,
        "assignment": "task",
        "occurrence": "2030-01-06T09:00:00Z",
        "attempt": 1,
        "semantic_key": "instrukt:task:demo/22222222222222222222222222222222:2030-01-06T09%3A00%3A00Z",
        "native_assignment": null,
        "lane": "task_run",
        "start_from": null,
        "no_start_reason": null,
        "branch": null,
        "base_head": null,
        "completion_sequence": null,
        "completed_head": null,
        "failure_reason": null,
        "failure_head": null,
        "failure_workspace": null,
        "failed_at": null,
        "released_at": null,
        "task_run": {"kind": "prior_executor"}
    })
    .to_string();

    conn.execute_batch(&format!(
        "INSERT INTO todos (id, project, slug, kind, status, created_at, created_by, revision, catch_up, sequence)
         VALUES
           ('11111111111111111111111111111111', 'demo', 'ordinary', 'change', 'active', '2030-01-06T08:00:00Z', '{{\"person\":\"dev\"}}', 1, 'skip', 1),
           ('22222222222222222222222222222222', 'demo', 'recurring', 'task', 'active', '2030-01-06T08:00:00Z', '{{\"person\":\"dev\"}}', 1, 'once', 1);
         INSERT INTO session_bindings (todo_id, role, attempt, semantic_key, runtime, session, evidence)
         VALUES
           ('11111111111111111111111111111111', 'todo-orchestrator', 1,
            'instrukt:todo:demo/11111111111111111111111111111111:todo-orchestrator:1', 't3', NULL, '{pending_driver_evidence}'),
           ('22222222222222222222222222222222', 'task-runner', 1,
            'instrukt:task:demo/22222222222222222222222222222222:2030-01-06T09%3A00%3A00Z', 't3', 't3:task-1', '{task_binding_evidence}');
         INSERT INTO conversation_turns (
             company, connector, conversation, message, attempt_status, updated_at, reply_reference
         ) VALUES ('acme', 'teams', 'conv-1', 'msg-1', 'settled', '2030-01-06T09:00:00Z', 'reply-ref-42');
         INSERT INTO read_heads (project, subject_kind, subject_key, head, observed_at)
         VALUES
           ('demo', 'candidate', 'integrate', '{sha_a}', '2030-01-06T09:00:00Z'),
           ('demo', 'canonical', 'main', '{sha_b}', '2030-01-06T09:00:00Z'),
           ('demo', 'dependency', 'renovate/dep', '{sha_c}', '2030-01-06T09:00:00Z'),
           ('demo', 'proposal', 'proposal/one', '{sha_d}', '2030-01-06T09:00:00Z');"
    ))?;

    // 2. Legacy RuntimeStart request JSON across all six tables (including worktree
    //    objects without `resolution`, null worktrees, and NULL requests).
    let req_wt = legacy_request_with_worktree("k-wt", "ordinary/work", &sha_a);
    let req_null_wt = legacy_request_without_worktree("k-standing");
    conn.execute(
        "INSERT INTO runtime_bindings (runtime, semantic_key, kind, project, subject, session, checkout, accepted, request)
         VALUES ('t3', 'k-wt', 'todo', 'demo', 'ordinary', 't3:s1', '/repo/demo', 1, ?1)",
        params![req_wt],
    )?;
    conn.execute(
        "INSERT INTO runtime_bindings (runtime, semantic_key, kind, project, subject, session, checkout, accepted, request)
         VALUES ('t3', 'k-null-req', 'todo', 'demo', 'ordinary', 't3:s2', '/repo/demo', 1, NULL)",
        [],
    )?;
    conn.execute(
        "INSERT INTO runtime_generations (runtime, semantic_key, generation, session, request, checkout, accepted)
         VALUES ('t3', 'k-wt', 1, 't3:s1', ?1, '/repo/demo', 1)",
        params![req_wt],
    )?;
    conn.execute(
        "INSERT INTO procedure_responsibilities (responsibility, procedure, exact_home, generation, semantic_key, checkout, declaration, request)
         VALUES ('resp-1', 'acme/procedure/p', 'project:demo', 1, 'k-standing', '/repo/demo', '{}', ?1)",
        params![req_null_wt],
    )?;
    conn.execute(
        "INSERT INTO procedure_generations (responsibility, generation, semantic_key, session, declaration, request, terminal)
         VALUES ('resp-1', 1, 'k-standing', 't3:s3', '{}', ?1, 'replaced')",
        params![req_wt],
    )?;
    conn.execute(
        "INSERT INTO manual_standing_reservations (responsibility, token, caller, home, declaration, request)
         VALUES ('resp-2', 'tok-1', 'dev', 'project:demo', '{}', ?1)",
        params![req_wt],
    )?;
    conn.execute(
        "INSERT INTO connected_conversations (company, connector, conversation, semantic_key, request)
         VALUES ('acme', 'slack', 'C1', 'k-conv', ?1)",
        params![req_null_wt],
    )?;
    conn.execute(
        "INSERT INTO connected_conversations (company, connector, conversation, semantic_key, request)
         VALUES ('acme', 'slack', 'C2', 'k-conv-null', NULL)",
        [],
    )?;
    drop(v62_db);

    // 3. Run the production upgrade and reopen through StateDb.
    drop(StoreDb::open_migrating(&db_store)?);
    let db = StateDb::open(&home)?;
    let version: u32 = db
        .conn()
        .pragma_query_value(None, "user_version", |row| row.get(0))?;
    assert_eq!(version, 63);

    // 4. Verify v60 reply_reference survived untouched.
    let reply_ref: Option<String> = db.conn().query_row(
        "SELECT reply_reference FROM conversation_turns WHERE company='acme' AND connector='teams' AND message='msg-1'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(reply_ref.as_deref(), Some("reply-ref-42"));

    // 5. Verify all six request tables decode cleanly through strict RuntimeStart
    //    (with `resolution = Unspecified` for worktrees, `None` for null worktrees,
    //    and `NULL` preserved).
    for (table, key_col, key_val, expect_wt) in [
        ("runtime_bindings", "semantic_key", "k-wt", true),
        ("runtime_generations", "semantic_key", "k-wt", true),
        (
            "procedure_responsibilities",
            "responsibility",
            "resp-1",
            false,
        ),
        ("procedure_generations", "responsibility", "resp-1", true),
        (
            "manual_standing_reservations",
            "responsibility",
            "resp-2",
            true,
        ),
        ("connected_conversations", "conversation", "C1", false),
    ] {
        let raw: String = db.conn().query_row(
            &format!("SELECT request FROM {table} WHERE {key_col} = ?1"),
            params![key_val],
            |row| row.get(0),
        )?;
        let parsed: RuntimeStart = serde_json::from_str(&raw)?;
        if expect_wt {
            let wt = parsed.worktree.ok_or("expected migrated worktree")?;
            assert_eq!(wt.from(), "origin/main");
            assert_eq!(wt.branch, "ordinary/work");
            assert_eq!(wt.base(), sha_a);
            assert_eq!(wt.resolution(), WorktreeResolution::Unspecified);
        } else {
            assert!(parsed.worktree.is_none());
        }
    }
    let null_binding_req: Option<String> = db.conn().query_row(
        "SELECT request FROM runtime_bindings WHERE semantic_key = 'k-null-req'",
        [],
        |row| row.get(0),
    )?;
    assert!(null_binding_req.is_none());
    let null_conv_req: Option<String> = db.conn().query_row(
        "SELECT request FROM connected_conversations WHERE conversation = 'C2'",
        [],
        |row| row.get(0),
    )?;
    assert!(null_conv_req.is_none());

    // 6. Verify work's typed reader loads the migrated pending driver placement and
    //    v59 task binding cleanly.
    let project = ProjectSlug::parse("demo")?;
    let now: Timestamp = "2030-01-06T10:00:00Z".parse()?;
    let work = Work::new(
        home.clone(),
        Env::default(),
        Arc::new(move || now),
        RuntimeRegistry::new(),
    );
    let items = work.stored_work(&project)?;
    assert_eq!(items.len(), 2);
    let ordinary = items
        .iter()
        .find(|r| r.slug.as_str() == "ordinary")
        .ok_or("missing ordinary todo")?;
    assert_eq!(ordinary.bindings.len(), 1);
    assert_eq!(
        ordinary.bindings[0].attempt.placement_resolution,
        Some(WorktreeResolution::Unspecified)
    );
    let recurring = items
        .iter()
        .find(|r| r.slug.as_str() == "recurring")
        .ok_or("missing recurring todo")?;
    assert_eq!(
        recurring.bindings[0].attempt.assignment,
        AssignmentKind::Task
    );
    assert_eq!(
        recurring.bindings[0].attempt.task_run,
        Some(TaskRunAuthorization::PriorExecutor)
    );
    assert_eq!(recurring.bindings[0].attempt.placement_resolution, None);

    // 7. Verify read_heads preserved all 4 prior rows and supports Contribution + pruning.
    let runner_state = RunnerState::new(&home);
    let heads = load_read_heads(&runner_state, &project)?;
    assert_eq!(heads.len(), 4);
    let contrib_sha = CommitSha::parse(&sha_e)?;
    record_read_heads(
        &runner_state,
        &project,
        &[(ReadSubjectKind::Contribution, "acme/demo#7", &contrib_sha)],
        now,
    )?;
    let heads = load_read_heads(&runner_state, &project)?;
    assert_eq!(
        heads.get(&(ReadSubjectKind::Contribution, "acme/demo#7".into())),
        Some(&contrib_sha)
    );
    prune_read_heads(
        &runner_state,
        &project,
        ReadSubjectKind::Contribution,
        &BTreeSet::new(),
    )?;
    let heads = load_read_heads(&runner_state, &project)?;
    assert_eq!(heads.len(), 4);

    // 8. Verify runner's transaction-scoped current-offer query and settlement
    //    uniqueness constraints on real SQLite.
    let cmp_digest = instrukt_core::ids::ComparisonDigest::parse(
        "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    )?;
    let offer_id = instrukt_core::ids::OfferId::parse("0123456789abcdef")?;
    let mut obs = ContributionObservationRecord {
        project: project.clone(),
        repository: "acme/demo".into(),
        pull_request: 7,
        comparison_digest: cmp_digest.clone(),
        head_sha: CommitSha::parse(&sha_e)?,
        comparison_base_sha: CommitSha::parse(&sha_b)?,
        target_branch: "main".into(),
        source_url: "https://github.com/acme/demo/pull/7".into(),
        contributor_login: "outside-dev".into(),
        bar_passed: true,
        check_run_id: Some(900),
        offer: None,
        updated_at: now,
    };
    upsert_contribution_observation(&runner_state, &obs)?;
    let none_yet =
        runner_state.write(|tx| current_contribution_offer_in_tx(tx, &project, "acme/demo", 7))?;
    assert!(none_yet.is_none());

    obs.offer = Some(instrukt_runner::state::PublishedOffer {
        offer_id: offer_id.clone(),
        comment_id: 501,
        comment_key: "issue-comment:501".into(),
        comment_url: Some("https://github.com/acme/demo/pull/7#issuecomment-501".into()),
        published_at: now,
    });
    upsert_contribution_observation(&runner_state, &obs)?;
    let current_offer = runner_state
        .write(|tx| current_contribution_offer_in_tx(tx, &project, "acme/demo", 7))?
        .ok_or("expected confirmed current offer")?;
    assert_eq!(current_offer.offer.offer_id, offer_id);
    assert_eq!(current_offer.head_sha.as_str(), sha_e);

    drop(db);
    runner_state.write::<_, instrukt_runner::state::StateError>(|tx| {
        tx.execute(
            "INSERT INTO contribution_settlements (
                 project, repository, pull_request, decision, offer_id, comparison_digest,
                 head_sha, comparison_base_sha, target_branch, source_url, contributor_login,
                 owner_actor, decision_comment_key, decision_writers, decided_at, todo_id,
                 input_digest, updated_at
             ) VALUES (
                 'demo', 'acme/demo', 7, 'adopt', ?3, ?4,
                 ?1, ?2, 'main', 'https://github.com/acme/demo/pull/7', 'outside-dev',
                 'owner-one', 'issue-comment:600', '[\"owner-one\"]', '2030-01-06T10:05:00Z',
                 '11111111111111111111111111111111', 'sha256:input1', '2030-01-06T10:05:00Z'
             )",
            params![sha_e, sha_b, offer_id.as_str(), cmp_digest.as_str()],
        )
        .map_err(|e| instrukt_core::state_db::StateDbError::Sqlite {
            path: db_store.file.clone(),
            source: e,
        })?;
        // Duplicate settlement on same (project, repository, pull_request) is rejected.
        let dup_pr = tx.execute(
            "INSERT INTO contribution_settlements (
                 project, repository, pull_request, decision, offer_id, comparison_digest,
                 head_sha, comparison_base_sha, target_branch, source_url, contributor_login,
                 owner_actor, decision_comment_key, decision_writers, decided_at, todo_id,
                 input_digest, updated_at
             ) VALUES (
                 'demo', 'acme/demo', 7, 'adopt', 'offer-abc', 'sha256:comp1',
                 ?1, ?2, 'main', 'https://github.com/acme/demo/pull/7', 'outside-dev',
                 'owner-one', 'issue-comment:601', '[\"owner-one\"]', '2030-01-06T10:06:00Z',
                 '22222222222222222222222222222222', 'sha256:input2', '2030-01-06T10:06:00Z'
             )",
            params![sha_e, sha_b],
        );
        assert!(dup_pr.is_err(), "duplicate settlement on same PR must fail");
        // Duplicate adoption binding the same todo_id from another PR is rejected.
        let dup_todo = tx.execute(
            "INSERT INTO contribution_settlements (
                 project, repository, pull_request, decision, offer_id, comparison_digest,
                 head_sha, comparison_base_sha, target_branch, source_url, contributor_login,
                 owner_actor, decision_comment_key, decision_writers, decided_at, todo_id,
                 input_digest, updated_at
             ) VALUES (
                 'demo', 'acme/demo', 8, 'adopt', 'offer-def', 'sha256:comp2',
                 ?1, ?2, 'main', 'https://github.com/acme/demo/pull/8', 'outside-dev',
                 'owner-one', 'issue-comment:602', '[\"owner-one\"]', '2030-01-06T10:06:00Z',
                 '11111111111111111111111111111111', 'sha256:input3', '2030-01-06T10:06:00Z'
             )",
            params![sha_e, sha_b],
        );
        assert!(
            dup_todo.is_err(),
            "duplicate adoption binding same todo_id must fail"
        );
        // Decline with a non-null todo_id is rejected; decline with NULL todo_id succeeds.
        let bad_decline = tx.execute(
            "INSERT INTO contribution_settlements (
                 project, repository, pull_request, decision, offer_id, comparison_digest,
                 head_sha, comparison_base_sha, target_branch, source_url, contributor_login,
                 owner_actor, decision_comment_key, decision_writers, decided_at, todo_id,
                 updated_at
             ) VALUES (
                 'demo', 'acme/demo', 9, 'decline', 'offer-ghi', 'sha256:comp3',
                 ?1, ?2, 'main', 'https://github.com/acme/demo/pull/9', 'outside-dev',
                 'owner-one', 'issue-comment:603', '[\"owner-one\"]', '2030-01-06T10:07:00Z',
                 '22222222222222222222222222222222', '2030-01-06T10:07:00Z'
             )",
            params![sha_e, sha_b],
        );
        assert!(bad_decline.is_err(), "decline with todo_id must fail");
        tx.execute(
            "INSERT INTO contribution_settlements (
                 project, repository, pull_request, decision, offer_id, comparison_digest,
                 head_sha, comparison_base_sha, target_branch, source_url, contributor_login,
                 owner_actor, decision_comment_key, decision_writers, decided_at, todo_id,
                 updated_at
             ) VALUES (
                 'demo', 'acme/demo', 9, 'decline', 'offer-ghi', 'sha256:comp3',
                 ?1, ?2, 'main', 'https://github.com/acme/demo/pull/9', 'outside-dev',
                 'owner-one', 'issue-comment:603', '[\"owner-one\"]', '2030-01-06T10:07:00Z',
                 NULL, '2030-01-06T10:07:00Z'
             )",
            params![sha_e, sha_b],
        )
        .map_err(|e| instrukt_core::state_db::StateDbError::Sqlite {
            path: db_store.file.clone(),
            source: e,
        })?;
        Ok(())
    })?;

    // Reopen work store and verify adopted_contribution hydrates onto the adopted TodoRecord.
    let items_after = work.stored_work(&project)?;
    let adopted = items_after
        .iter()
        .find(|r| r.slug.as_str() == "ordinary")
        .ok_or("missing ordinary todo")?
        .adopted_contribution
        .as_ref()
        .ok_or("expected adopted_contribution hydrated on TodoRecord")?;
    assert_eq!(adopted.repository, "acme/demo");
    assert_eq!(adopted.pull_request, 7);
    assert_eq!(adopted.offer_id, offer_id);
    assert_eq!(adopted.head.as_str(), sha_e);
    assert_eq!(adopted.comparison_base.as_str(), sha_b);
    assert_eq!(adopted.owner_actor, "owner-one");

    // Purging the adopted todo cascades and removes its adopted settlement row,
    // while keeping declined settlement rows (`todo_id IS NULL`) intact.
    runner_state.write::<_, instrukt_runner::state::StateError>(|tx| {
        tx.execute(
            "DELETE FROM todos WHERE id = '11111111111111111111111111111111'",
            [],
        )
        .map_err(|e| instrukt_core::state_db::StateDbError::Sqlite {
            path: db_store.file.clone(),
            source: e,
        })?;
        let adopted_left: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM contribution_settlements WHERE pull_request = 7",
                [],
                |r| r.get(0),
            )
            .map_err(|e| instrukt_core::state_db::StateDbError::Sqlite {
                path: db_store.file.clone(),
                source: e,
            })?;
        assert_eq!(
            adopted_left, 0,
            "deleting an adopted todo must cascade-delete its contribution_settlements row"
        );
        let decline_left: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM contribution_settlements WHERE pull_request = 9",
                [],
                |r| r.get(0),
            )
            .map_err(|e| instrukt_core::state_db::StateDbError::Sqlite {
                path: db_store.file.clone(),
                source: e,
            })?;
        assert_eq!(
            decline_left, 1,
            "declined settlement row with NULL todo_id must survive unrelated todo purge"
        );
        Ok(())
    })?;
    Ok(())
}

#[test]
fn v63_migration_refuses_malformed_worktree_shape_without_masking_it() -> TestResult {
    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("instrukt-v63-invalid-"))?;
    let home = Home::at_user_home(dir.path().join("home"));
    let db_store = Store::state(&home);
    let parent = db_store
        .file
        .parent()
        .ok_or("state db path has no parent")?;
    fsx::create_dir_all(parent)?;

    let v62_db = StoreDb::open_migrating(&db_store)?;
    let conn = v62_db.conn();
    rewind_to_v62(conn)?;
    conn.execute(
        "INSERT INTO runtime_bindings (runtime, semantic_key, kind, project, subject, session, checkout, accepted, request)
         VALUES ('t3', 'k-bad', 'todo', 'demo', 'broken', 't3:s1', '/repo/demo', 1, '{\"worktree\":\"not-an-object\"}')",
        [],
    )?;
    drop(v62_db);

    let err = StoreDb::open_migrating(&db_store);
    assert!(
        err.is_err(),
        "v63 migration must fail rather than mask an invalid prior worktree shape"
    );
    Ok(())
}
