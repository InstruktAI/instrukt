//! When the runner wakes a task's preparing conversation, and when it leaves
//! it alone: the runner's wake-up over the real work record
//! (`project/instrukt/spec/feature/runner/task-timing`). Which occurrence is
//! due at a given time is `instrukt_runner::timing`'s own.

use crate::computer::{Computer, at, slug};
use instrukt_core::ids::SessionRef;
use instrukt_core::state_db::rusqlite::params;
use instrukt_runner::interfaces::{
    AutomaticHolds as _, Claimant, Claims as _, HoldCause, TodoKind,
};
use instrukt_runtime::SessionState;
use instrukt_todos::evidence::TaskResult;
use instrukt_todos::work::{StampRequest, UpdateRequest};

const EVERY_QUARTER: Option<&str> = Some("cron:*/15 * * * *");

fn picked_up() -> Computer {
    Computer::new("enabled: true")
}

#[test]
fn a_failure_held_before_the_runner_stopped_is_reported_once_by_the_next_wake() {
    let computer = picked_up();
    let preparer = computer.approved_task("sync", EVERY_QUARTER, &[]);
    computer.wake("2030-01-06T09:00:20Z");
    computer
        .report_outcome(&preparer, "sync", TaskResult::Error, None)
        .unwrap();
    // The runner recorded the hold and stopped before it told anyone.
    let failed = HoldCause::TaskFailed {
        reason: "the target refused our credentials".into(),
        occurrence: at("2030-01-06T09:00:00Z"),
        session: Some(preparer.clone()),
    };
    computer
        .work()
        .set_automatic_hold(&computer.project, &slug("sync"), &failed)
        .unwrap();

    computer.wake("2030-01-06T09:15:20Z");
    computer.wake("2030-01-06T09:30:20Z");

    assert_eq!(computer.notified(), [preparer.to_string()]);
    assert_eq!(computer.runtime.received(&preparer).len(), 1);
}

/// A recurring task whose first run succeeded and whose second is under way.
fn second_run_under_way() -> (Computer, SessionRef) {
    let computer = picked_up();
    let preparer = computer.approved_task("sync", EVERY_QUARTER, &[]);
    computer.wake("2030-01-06T09:00:20Z");
    computer
        .report_outcome(&preparer, "sync", TaskResult::Success, None)
        .unwrap();
    computer.wake("2030-01-06T09:15:20Z");
    assert_eq!(computer.runtime.received(&preparer).len(), 2);
    (computer, preparer)
}

#[test]
fn a_finished_run_reporting_its_outcome_again_leaves_the_next_run_under_way() {
    let (computer, preparer) = second_run_under_way();
    let before = computer.record("sync");

    let repeated = computer.report_outcome(
        &preparer,
        "sync",
        TaskResult::Success,
        Some("2030-01-06T09:00:00Z"),
    );

    insta::assert_snapshot!(repeated.unwrap_err(), @"this outcome is stale or not this session's: that occurrence already has its outcome; an outcome is recorded by the session running the current occurrence");
    assert_eq!(computer.record("sync"), before);
    computer.wake("2030-01-06T09:30:20Z");
    assert_eq!(computer.runtime.received(&preparer).len(), 2);
}

#[test]
fn a_finished_run_starting_again_leaves_the_next_run_under_way() {
    let (computer, preparer) = second_run_under_way();
    let before = computer.record("sync");
    let start = StampRequest::TaskFiringStarted {
        occurrence: Some(at("2030-01-06T09:00:00Z")),
    };

    let replayed = computer.stamp(&computer.work_as(&preparer), "sync", &start);

    insta::assert_snapshot!(replayed.unwrap_err(), @"this firing start is stale: that occurrence already has its outcome; a start is recorded for the current occurrence only");
    assert_eq!(computer.record("sync"), before);
    computer
        .report_outcome(&preparer, "sync", TaskResult::Success, None)
        .unwrap();
}

#[test]
fn a_wake_the_runtime_rejected_is_sent_again_for_its_own_occurrence() {
    let computer = picked_up();
    let preparer = computer.approved_task("sync", EVERY_QUARTER, &[]);
    computer.runtime.reject_commands(true);

    computer.wake("2030-01-06T09:00:20Z");
    assert!(computer.started_runs("sync").is_empty());
    computer.runtime.reject_commands(false);
    computer.wake("2030-01-06T09:15:20Z");

    assert_eq!(computer.runtime.received(&preparer).len(), 1);
    assert_eq!(
        computer.started_runs("sync"),
        [at("2030-01-06T09:00:00Z")],
        "the occurrence that was due first"
    );
}

#[test]
fn a_task_approved_before_its_prerequisite_was_delivered_waits_for_it() {
    let computer = picked_up();
    let first = computer.approved_task("first", None, &[]);
    let second = computer.approved_task("second", None, &["first"]);

    computer.wake("2030-01-06T09:00:20Z");
    assert_eq!(computer.runtime.received(&first).len(), 1);
    assert!(computer.runtime.received(&second).is_empty());
    computer
        .report_outcome(&first, "first", TaskResult::Success, None)
        .unwrap();
    computer.wake("2030-01-06T09:01:20Z");

    assert_eq!(computer.runtime.received(&second).len(), 1);
}

#[test]
fn a_task_whose_prerequisite_was_delivered_waits_for_its_approval() {
    let computer = picked_up();
    let first = computer.approved_task("first", None, &[]);
    let second = computer.prepared_task("second", None, &["first"]);
    computer.wake("2030-01-06T09:00:20Z");
    computer
        .report_outcome(&first, "first", TaskResult::Success, None)
        .unwrap();

    computer.wake("2030-01-06T09:01:20Z");
    assert!(computer.runtime.received(&second).is_empty());
    computer.approve("second");
    computer.wake("2030-01-06T09:02:20Z");

    assert_eq!(computer.runtime.received(&second).len(), 1);
}

#[test]
fn a_held_task_is_woken_once_its_hold_is_released() {
    let computer = picked_up();
    let preparer = computer.approved_task("report", None, &[]);
    computer.hold("report");

    computer.wake("2030-01-06T09:00:20Z");
    assert!(computer.runtime.received(&preparer).is_empty());
    let release = UpdateRequest {
        release: true,
        ..UpdateRequest::default()
    };
    computer.update("report", release);
    computer.wake("2030-01-06T09:01:20Z");

    assert_eq!(computer.runtime.received(&preparer).len(), 1);
}

#[test]
fn a_task_waits_while_its_projects_tasks_are_not_picked_up() {
    let computer = Computer::new("enabled: true, work: {task: false}");
    let preparer = computer.approved_task("report", None, &[]);

    computer.wake("2030-01-06T09:00:20Z");
    assert!(computer.runtime.received(&preparer).is_empty());
    computer.set_autostart("enabled: true");
    computer.wake("2030-01-06T09:01:20Z");

    assert_eq!(computer.runtime.received(&preparer).len(), 1);
}

#[test]
fn a_preparer_waiting_for_its_developer_is_woken_once_it_rests() {
    let computer = picked_up();
    let preparer = computer.approved_task("report", None, &[]);
    computer.runtime.set(&preparer, SessionState::NeedsInput);

    computer.wake("2030-01-06T09:00:20Z");
    assert!(computer.runtime.received(&preparer).is_empty());
    computer.runtime.set(&preparer, SessionState::InputReady);
    computer.wake("2030-01-06T09:01:20Z");

    assert_eq!(computer.runtime.received(&preparer).len(), 1);
}

#[test]
fn a_task_another_conversation_works_on_is_left_to_it() {
    let computer = picked_up();
    let preparer = computer.prepared_task("report", None, &[]);
    let other = computer.runtime.open("other");
    computer
        .work_as(&other)
        .record_claim(
            &computer.project,
            &slug("report"),
            &Claimant::Session(other.clone()),
        )
        .unwrap();
    computer.approve("report");

    computer.wake("2030-01-06T09:00:20Z");

    assert!(computer.runtime.received(&preparer).is_empty());
}

#[test]
fn a_task_the_runner_had_prepared_wakes_that_conversation() {
    let computer = picked_up();
    computer.create("report", TodoKind::Task, None, &[]);
    computer.wake("2030-01-06T09:00:20Z");
    let [(preparer, _)] = &computer.runtime.started()[..] else {
        unreachable!("one conversation prepares the task");
    };
    computer.write_plan(preparer, "report", "Collect and post.");
    computer.unclaim(preparer, "report");
    computer.runtime.set(preparer, SessionState::InputReady);
    computer.approve("report");

    computer.wake("2030-01-06T09:01:20Z");

    assert_eq!(computer.runtime.received(preparer).len(), 1);
    assert_eq!(computer.runtime.started().len(), 1);
}

#[test]
fn a_task_wakes_the_conversation_its_preparation_was_handed_to() {
    let computer = picked_up();
    let (lead, preparer) = computer.delegated_task("report");

    computer.wake("2030-01-06T09:00:20Z");

    assert!(computer.runtime.received(&lead).is_empty());
    assert_eq!(computer.runtime.received(&preparer).len(), 1);
    assert_eq!(
        computer.started_runs("report"),
        [at("2030-01-06T09:00:20Z")]
    );
}

/// Nobody was woken for `name` or started in its place, and the coordinator
/// was told.
fn assert_stalled(computer: &Computer, name: &str, preparer: &SessionRef) {
    computer.wake("2030-01-06T09:15:20Z");
    assert!(computer.runtime.received(preparer).is_empty());
    assert!(computer.runtime.started().is_empty());
    assert_eq!(computer.stalled(name), 1);
}

#[test]
fn a_task_whose_preparer_is_ambiguous_wakes_nobody_and_is_reported() {
    let computer = picked_up();
    let (_, preparer) = computer.delegated_task("report");
    // Retained evidence that names two conversations.
    let other = computer.runtime.open("thread:child");
    computer
        .db()
        .conn()
        .execute(
            "UPDATE session_bindings SET session=?1, evidence=json_set(evidence,'$.session',?1)
             WHERE role='task-preparer'",
            [other.to_string()],
        )
        .unwrap();

    assert_stalled(&computer, "report", &preparer);

    assert!(computer.runtime.received(&other).is_empty());
}

#[test]
fn a_run_an_earlier_version_started_and_never_confirmed_is_not_run_again() {
    let computer = picked_up();
    let preparer = computer.approved_task("sync", EVERY_QUARTER, &[]);
    let id = computer.record("sync").id;
    computer
        .db()
        .conn()
        .execute(
            "INSERT INTO runtime_bindings(runtime,semantic_key,kind,project,subject,session,checkout,accepted,generation)
             VALUES ('t3',?1,'task','demo',?2,'t3:executor',?3,0,1)",
            params![
                format!("instrukt:task:demo/{id}:2030-01-06T09%3A00%3A00Z"),
                id.as_str(),
                computer.project.root.to_str().unwrap(),
            ],
        )
        .unwrap();

    assert_stalled(&computer, "sync", &preparer);
}

/// The evidence an earlier version left of a run of `name` at 09:00 in a
/// conversation of its own, which ended or was still open.
fn earlier_run(computer: &Computer, name: &str, ended: bool) {
    let record = computer.record(name);
    let occurrence = "2030-01-06T09:00:00Z";
    let key = format!(
        "instrukt:task:demo/{}:{}",
        record.id,
        occurrence.replace(':', "%3A")
    );
    let released = ended.then_some("2030-01-06T09:02:00Z");
    let evidence = serde_json::json!({
        "role": "task-runner",
        "session": "t3:executor",
        "worktree": null,
        "runtime": "t3",
        "native_placement": null,
        "assignment": "task",
        "occurrence": occurrence,
        "attempt": 1,
        "semantic_key": key,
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
        "released_at": released,
        "task_run": {"kind": "prior_executor"}
    });
    let db = computer.db();
    db.conn()
        .execute(
            "INSERT INTO session_bindings (todo_id, role, attempt, semantic_key, runtime, session, released_at, evidence)
             VALUES (?1, 'task-runner', 1, ?2, 't3', 't3:executor', ?3, ?4)",
            params![record.id.as_str(), key, released, evidence.to_string()],
        )
        .unwrap();
    let mut sequence = record.sequence;
    let mut stamp = |fact: &str, evidence: serde_json::Value| {
        sequence += 1;
        db.conn()
            .execute(
                "INSERT INTO stamps (todo_id, sequence, fact, at, actor, role, model_provenance, evidence)
                 VALUES (?1, ?2, ?3, '2030-01-06T09:00:05Z', '{\"session\":\"t3:executor\"}', 'task-runner', 'reported', ?4)",
                params![record.id.as_str(), sequence, fact, evidence.to_string()],
            )
            .unwrap();
    };
    stamp(
        "task_firing_started",
        serde_json::json!({"occurrence": occurrence}),
    );
    if ended {
        stamp(
            "task_outcome",
            serde_json::json!({"occurrence": occurrence, "result": "success", "reason": null}),
        );
    }
    db.conn()
        .execute(
            "UPDATE todos SET sequence=?2 WHERE id=?1",
            params![record.id.as_str(), sequence],
        )
        .unwrap();
}

#[test]
fn a_run_an_earlier_version_left_open_is_not_run_again() {
    let computer = picked_up();
    let preparer = computer.approved_task("sync", EVERY_QUARTER, &[]);
    earlier_run(&computer, "sync", false);

    assert_stalled(&computer, "sync", &preparer);
}

#[test]
fn a_recurring_task_goes_on_after_a_run_an_earlier_version_finished() {
    let computer = picked_up();
    let preparer = computer.approved_task("sync", EVERY_QUARTER, &[]);
    earlier_run(&computer, "sync", true);

    computer.wake("2030-01-06T09:15:20Z");

    assert_eq!(computer.stalled("sync"), 0);
    assert_eq!(computer.runtime.received(&preparer).len(), 1);
    assert_eq!(
        computer.started_runs("sync"),
        [at("2030-01-06T09:00:00Z"), at("2030-01-06T09:15:00Z")]
    );
}

#[test]
fn a_one_off_task_an_earlier_version_finished_is_done() {
    let computer = picked_up();
    let preparer = computer.approved_task("report", Some("2030-01-06T09:00:00Z"), &[]);
    earlier_run(&computer, "report", true);

    computer.wake("2030-01-06T09:15:20Z");

    assert_eq!(computer.stalled("report"), 0);
    assert!(computer.runtime.received(&preparer).is_empty());
}
