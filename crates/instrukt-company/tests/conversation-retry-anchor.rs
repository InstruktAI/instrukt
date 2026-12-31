//! Focused crate integration test verifying that company conversation retry
//! scheduling samples `scheduled_at` strictly before committing the observable
//! `retry_count` increment in SQLite.

use std::sync::Arc;
use std::time::Duration;

use instrukt_company::conversations::{AttemptStatus, FAILED_RETRY_DELAY};
use instrukt_core::ids::{InputId, RunId};
use instrukt_core::state_db::StateDb;
use instrukt_runner::consumers::KeyedOutcome;
use instrukt_runner::runtime::{
    ObservedTurn, Presence, SessionState, Thread, ThreadLifecycle, TurnState,
};
use jiff::{SignedDuration, Timestamp};
use tokio::sync::watch;

#[path = "support/handler.rs"]
mod handler;
#[path = "support/index.rs"]
mod index;
#[path = "support/publisher.rs"]
mod publisher;
#[path = "support/runtime.rs"]
mod runtime;

use handler::{company_home, delivery, handle_until, host};
use runtime::{FakeRuntimeAdapter, FakeRuntimeConfig};

#[test]
fn conversation_handler_anchors_retry_scheduled_at_before_committing_retry_pending() {
    let (_root, home) = company_home("").unwrap();
    let t0: Timestamp = "2030-01-01T10:08:00Z".parse().unwrap();
    let fake_adapter = Arc::new(FakeRuntimeAdapter::new(FakeRuntimeConfig::default()));

    // Reactive clock: returns t0 while retry_count == 0 and jumps +10 min the
    // instant mark_retry_pending commits retry_count > 0, simulating an observer
    // advancing INSTRUKT_NOW immediately upon observing the SQLite increment.
    let clock_home = home.clone();
    let clock: Arc<dyn Fn() -> Timestamp + Send + Sync> = Arc::new(move || {
        let committed_retry = StateDb::open(&clock_home)
            .ok()
            .and_then(|db| {
                let count: i64 = db
                    .conn()
                    .query_row(
                        "SELECT retry_count FROM conversation_turns WHERE company='acme' AND connector='slack' AND conversation='D26' AND message='m1'",
                        [],
                        |r| r.get(0),
                    )
                    .ok()?;
                Some(count > 0)
            })
            .unwrap_or(false);
        if committed_retry {
            t0 + SignedDuration::from_mins(10)
        } else {
            t0
        }
    });

    let hosted = host(&home, &fake_adapter, clock).unwrap();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    // Pass 1: establish the conversation binding and dispatched turn through the public handler.
    rt.block_on(handle_until(
        &hosted.handler,
        delivery("D26", "m1", 1, t0).unwrap(),
        "the started session",
        || !fake_adapter.created.lock().unwrap().is_empty(),
    ))
    .unwrap();
    let session = fake_adapter.created.lock().unwrap()[0].clone();
    let cmd_id = fake_adapter.created_command_ids.lock().unwrap()[0].clone();

    // Pass 2: the dispatched turn ends in failure at t0; the reactive clock jumps +10 min on commit.
    *fake_adapter.override_thread.lock().unwrap() = Some(Thread {
        session,
        project_id: Some("proj-1".into()),
        title: Some("Acme".into()),
        lifecycle: ThreadLifecycle::from_observation(
            SessionState::InputReady,
            Presence::Present,
            None,
        )
        .unwrap(),
        branch: None,
        worktree: None,
        provider: None,
        model: None,
        interrupted: false,
        settled: false,
        settled_at: None,
        native_status: SessionState::InputReady.as_str().to_owned(),
        run_id: None,
        recent_turns: vec![ObservedTurn {
            run_id: RunId::parse("run-1").unwrap(),
            input_id: Some(InputId::parse(&cmd_id).unwrap()),
            continues: None,
            state: TurnState::Failed {
                started_at: Some(t0),
                completed_at: t0,
            },
        }],
        activity: None,
    });
    let (_shutdown_tx, shutdown_rx) = watch::channel(false);
    let outcome = rt.block_on(
        hosted
            .handler
            .handle(delivery("D26", "m1", 3, t0).unwrap(), shutdown_rx),
    );
    drop(hosted);

    // Retry delay derives from JetStream's delivery count (`delivered = 3` ->
    // `FAILED_RETRY_DELAY * 2^(3 - 1) = 480s`) rather than the DB `retry_count`
    // (`0`), while `scheduled_at` is sampled at `t0` before `mark_retry_pending`.
    let expected_delay = Duration::from_secs((FAILED_RETRY_DELAY * 4).as_secs().max(0) as u64);
    assert_eq!(
        outcome,
        KeyedOutcome::RetryAfter {
            delay: expected_delay,
            scheduled_at: t0,
        }
    );

    let db = StateDb::open(&home).unwrap();
    let (status, retry_count, updated_at): (String, i64, String) = db
        .conn()
        .query_row(
            "SELECT attempt_status, retry_count, updated_at FROM conversation_turns WHERE company='acme' AND connector='slack' AND conversation='D26' AND message='m1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        AttemptStatus::parse(&status),
        Some(AttemptStatus::RetryPending)
    );
    assert_eq!(retry_count, 1);
    assert_eq!(updated_at.parse::<Timestamp>().unwrap(), t0);
}
