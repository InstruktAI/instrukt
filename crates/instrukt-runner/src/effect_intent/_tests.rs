//! Contract scenarios for `project/instrukt/spec/feature/runner/external-effect-intent`
//! (`UC-EEI1`–`UC-EEI4`, `UC-EEI6`, `UC-EEI7`). Exercised through the published
//! `effect_intent` API against real isolated SQLite stores with deterministic
//! timestamps and OS advisory locks.

use instrukt_core::fsx::LockGuard;
use instrukt_core::home::{Home, Opening};
use jiff::Timestamp;

use super::{
    BeginOutcome, EffectIntent, EffectIntentError, EffectIntentStore, EffectKey, HistoryFilter,
    NewEffectIntent, PendingFilter, PendingIntent, RetiredOutcome, ScopeRetirement, SettledIntent,
    Settlement, SettlementSource, get, list_by_scope, list_history, list_pending,
};

fn ts(rfc3339: &str) -> Timestamp {
    rfc3339.parse().unwrap()
}

fn key(system: &str, target: &str, kind: &str, idempotency_key: &str) -> EffectKey {
    EffectKey::new(system, target, kind, idempotency_key).unwrap()
}

fn expected_pending(
    intent: &NewEffectIntent,
    attempt_count: u32,
    created_at: Timestamp,
    last_attempt_at: Timestamp,
    last_error: Option<&str>,
) -> PendingIntent {
    PendingIntent {
        key: intent.key().clone(),
        reconciliation_marker: intent.reconciliation_marker().to_owned(),
        target_surface: intent.target_surface().to_owned(),
        scope_key: intent.scope_key().map(str::to_owned),
        metadata: intent.metadata().map(str::to_owned),
        attempt_count,
        created_at,
        last_attempt_at,
        last_error: last_error.map(str::to_owned),
    }
}

fn expected_settled(
    intent: &NewEffectIntent,
    settlement: &Settlement,
    attempt_count: u32,
    created_at: Timestamp,
    last_attempt_at: Timestamp,
    settled_at: Timestamp,
) -> SettledIntent {
    SettledIntent {
        key: intent.key().clone(),
        reconciliation_marker: intent.reconciliation_marker().to_owned(),
        target_surface: intent.target_surface().to_owned(),
        scope_key: intent.scope_key().map(str::to_owned),
        metadata: intent.metadata().map(str::to_owned),
        attempt_count,
        created_at,
        last_attempt_at,
        source: settlement.source(),
        external_id: settlement.external_id().map(str::to_owned),
        receipt_metadata: settlement.receipt_metadata().map(str::to_owned),
        settled_at,
    }
}

fn parse_json(raw: Option<&str>) -> serde_json::Value {
    serde_json::from_str(raw.expect("expected JSON payload")).unwrap()
}

// spec: project/instrukt/spec/feature/runner/external-effect-intent UC-EEI1
#[test]
fn recording_pre_effect_intent_and_suppressing_duplicate_writes_after_settlement() {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::at_user_home(dir.path().to_path_buf());

    // Malformed identity and payload inputs are refused before touching storage.
    assert!(matches!(
        EffectKey::new(" github", "owner/repo#1", "mention.reply", "k1"),
        Err(EffectIntentError::InvalidInput { .. })
    ));
    assert!(matches!(
        EffectKey::new("github", "owner/repo#1", "mention.reply", ""),
        Err(EffectIntentError::InvalidInput { .. })
    ));
    let effect_key = key("github", "owner/repo#10", "mention.refusal", "actor:alice");
    assert!(matches!(
        NewEffectIntent::new(effect_key.clone(), "", "github:issue:owner/repo#10"),
        Err(EffectIntentError::InvalidInput { .. })
    ));
    assert!(matches!(
        NewEffectIntent::new(effect_key.clone(), "m1", "github:issue\n10"),
        Err(EffectIntentError::InvalidInput { .. })
    ));
    assert!(!home.effect_intents_db_file().exists());

    let t1 = ts("2026-12-05T01:00:00Z");
    let t2 = ts("2026-12-05T01:00:05Z");
    let t3 = ts("2026-12-05T01:01:00Z");
    let t4 = ts("2026-12-05T01:02:00Z");

    let intent = NewEffectIntent::new(
        effect_key.clone(),
        "<!-- instrukt:refusal:actor:alice -->",
        "github:issue:owner/repo#10:comments",
    )
    .unwrap()
    .with_scope_key("repo:owner/repo")
    .unwrap()
    .with_metadata("{\"issue\":10,\"actor_id\":1}")
    .unwrap();
    let replay_intent = NewEffectIntent::new(
        effect_key.clone(),
        "<!-- instrukt:different-marker -->",
        "github:issue:owner/repo#10:other-surface",
    )
    .unwrap()
    .with_scope_key("repo:owner/other")
    .unwrap()
    .with_metadata("{\"issue\":10,\"actor_id\":2}")
    .unwrap();

    // 1. Record durable pending intent before executing external write.
    let recorded = {
        let mut store = EffectIntentStore::open(&home).unwrap();
        store.begin(&intent, t1).unwrap()
    };
    let pending = match recorded {
        BeginOutcome::Recorded(pending) => pending,
        other => panic!("expected Recorded, got {other:?}"),
    };
    let expected_p = expected_pending(&intent, 1, t1, t1, None);
    assert_eq!(pending, expected_p);
    assert!(!pending.reconciliation_marker.is_empty());
    assert!(!pending.target_surface.is_empty());
    assert_ne!(pending.reconciliation_marker, pending.target_surface);
    assert_ne!(
        pending.reconciliation_marker,
        replay_intent.reconciliation_marker()
    );
    assert_ne!(pending.target_surface, replay_intent.target_surface());
    assert_ne!(pending.scope_key.as_deref(), replay_intent.scope_key());
    assert_ne!(pending.metadata.as_deref(), replay_intent.metadata());
    assert_eq!(
        parse_json(pending.metadata.as_deref()),
        serde_json::json!({ "issue": 10, "actor_id": 1 })
    );

    // Persisted durably across store handles before the external call runs,
    // and queryable under the caller-supplied scope key.
    assert_eq!(
        get(&home, &effect_key).unwrap(),
        Some(EffectIntent::Pending(expected_p.clone()))
    );
    assert_eq!(
        list_by_scope(&home, "github", "repo:owner/repo").unwrap(),
        vec![EffectIntent::Pending(expected_p)]
    );

    // 2. Direct settlement after confirmed external write.
    let settlement = Settlement::direct(
        Some("gh-comment-101"),
        Some("{\"comment_id\":101,\"landed\":true}"),
    )
    .unwrap();
    let duplicate_settlement = Settlement::direct(
        Some("gh-comment-999"),
        Some("{\"comment_id\":999,\"landed\":false}"),
    )
    .unwrap();
    let settled = {
        let mut store = EffectIntentStore::open(&home).unwrap();
        store.settle(&effect_key, &settlement, t2).unwrap()
    };
    let expected_s = expected_settled(&intent, &settlement, 1, t1, t1, t2);
    assert_eq!(settled, expected_s);
    assert_eq!(settled.source, SettlementSource::Direct);
    assert!(
        settled
            .external_id
            .as_deref()
            .is_some_and(|s| !s.is_empty())
    );
    assert_ne!(
        settled.external_id.as_deref(),
        duplicate_settlement.external_id()
    );
    assert_ne!(
        settled.receipt_metadata.as_deref(),
        duplicate_settlement.receipt_metadata()
    );
    assert_eq!(
        parse_json(settled.receipt_metadata.as_deref()),
        serde_json::json!({ "comment_id": 101, "landed": true })
    );

    // 3. Subsequent round encounters the same key: returns existing settled
    //    receipt directly without repeating or overwriting it.
    let replayed = {
        let mut store = EffectIntentStore::open(&home).unwrap();
        store.begin(&replay_intent, t3).unwrap()
    };
    assert_eq!(replayed, BeginOutcome::AlreadySettled(expected_s.clone()));
    assert_eq!(
        get(&home, &effect_key).unwrap(),
        Some(EffectIntent::Settled(expected_s.clone()))
    );

    // Settling an already-settled intent is refused rather than overwriting.
    let err = {
        let mut store = EffectIntentStore::open(&home).unwrap();
        store
            .settle(&effect_key, &duplicate_settlement, t4)
            .unwrap_err()
    };
    assert!(matches!(
        err,
        EffectIntentError::AlreadySettled {
            ref key,
            ref external_id,
        } if key == &effect_key && external_id == &expected_s.external_id
    ));
    assert_eq!(
        get(&home, &effect_key).unwrap(),
        Some(EffectIntent::Settled(expected_s))
    );
}

// spec: project/instrukt/spec/feature/runner/external-effect-intent UC-EEI2
#[test]
fn crash_recovery_reconciles_landed_unsettled_intent_without_duplication() {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::at_user_home(dir.path().to_path_buf());
    let t1 = ts("2026-12-05T02:00:00Z");
    let t2 = ts("2026-12-05T02:01:00Z");
    let t3 = ts("2026-12-05T02:02:00Z");

    // Crash leaves intent pending; recovery discovers original marker & target surface,
    // confirms the effect already landed, and settles as Reconciled.
    let key_reconcile = key(
        "github",
        "owner/repo#42",
        "mention.escalation",
        "comment:777",
    );
    let intent = NewEffectIntent::new(
        key_reconcile.clone(),
        "<!-- instrukt:screening:777 -->",
        "github:pr:owner/repo#42:timeline",
    )
    .unwrap()
    .with_scope_key("pr:owner/repo#42")
    .unwrap();
    let retry_attempt_with_new_payload = NewEffectIntent::new(
        key_reconcile.clone(),
        "<!-- instrukt:mutated-marker -->",
        "github:pr:owner/repo#42:review-comments",
    )
    .unwrap();

    let mut store = EffectIntentStore::open(&home).unwrap();
    let original_pending = match store.begin(&intent, t1).unwrap() {
        BeginOutcome::Recorded(p) => p,
        other => panic!("expected Recorded, got {other:?}"),
    };
    let expected_p = expected_pending(&intent, 1, t1, t1, None);
    assert_eq!(original_pending, expected_p);
    assert_ne!(
        original_pending.reconciliation_marker,
        original_pending.target_surface
    );
    assert_ne!(
        original_pending.reconciliation_marker,
        retry_attempt_with_new_payload.reconciliation_marker()
    );
    assert_ne!(
        original_pending.target_surface,
        retry_attempt_with_new_payload.target_surface()
    );

    // Re-encountering the same key preserves original marker and target surface.
    let re_encountered = store.begin(&retry_attempt_with_new_payload, t2).unwrap();
    assert_eq!(
        re_encountered,
        BeginOutcome::AlreadyPending(expected_p.clone())
    );
    drop(store);

    // Discovery via filtered list_pending surfaces the unsettled intent with its exact surface.
    let found_pending = list_pending(
        &home,
        &PendingFilter {
            system: Some("github"),
            target: Some("owner/repo#42"),
            kind: Some("mention.escalation"),
            scope_key: Some("pr:owner/repo#42"),
        },
    )
    .unwrap();
    assert_eq!(found_pending, vec![expected_p]);

    // Targeted lookup on the recorded target surface confirms it landed -> settle Reconciled.
    let settlement = Settlement::reconciled(
        Some("gh-comment-202"),
        Some("{\"comment_id\":202,\"matched\":true}"),
    )
    .unwrap();
    let distinct_settlement = Settlement::reconciled(
        Some("gh-comment-299"),
        Some("{\"comment_id\":299,\"matched\":false}"),
    )
    .unwrap();
    let mut store = EffectIntentStore::open(&home).unwrap();
    let reconciled = store.settle(&key_reconcile, &settlement, t3).unwrap();
    let expected_r = expected_settled(&intent, &settlement, 1, t1, t1, t3);
    assert_eq!(reconciled, expected_r);
    assert_eq!(reconciled.source, SettlementSource::Reconciled);
    assert!(
        reconciled
            .external_id
            .as_deref()
            .is_some_and(|s| !s.is_empty())
    );
    assert_ne!(
        reconciled.external_id.as_deref(),
        distinct_settlement.external_id()
    );
    assert_eq!(
        parse_json(reconciled.receipt_metadata.as_deref()),
        serde_json::json!({ "comment_id": 202, "matched": true })
    );
    drop(store);

    assert_eq!(
        get(&home, &key_reconcile).unwrap(),
        Some(EffectIntent::Settled(expected_r))
    );
    assert!(
        list_pending(
            &home,
            &PendingFilter {
                system: Some("github"),
                target: Some("owner/repo#42"),
                ..Default::default()
            }
        )
        .unwrap()
        .is_empty()
    );
}

// spec: project/instrukt/spec/feature/runner/external-effect-intent UC-EEI6
#[test]
fn crash_recovery_retries_and_settles_absent_unsettled_intent() {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::at_user_home(dir.path().to_path_buf());
    let t1 = ts("2026-12-05T02:10:00Z");
    let t2 = ts("2026-12-05T02:11:00Z");
    let t3 = ts("2026-12-05T02:12:00Z");
    let t4 = ts("2026-12-05T02:13:00Z");
    let t5 = ts("2026-12-05T02:14:00Z");

    let key_retry = key("github", "owner/repo#43", "mention.reply", "comment:888");
    let intent = NewEffectIntent::new(
        key_retry.clone(),
        "<!-- instrukt:reply:888 -->",
        "github:issue:owner/repo#43:comments",
    )
    .unwrap();

    let mut store = EffectIntentStore::open(&home).unwrap();
    assert_eq!(
        store.begin(&intent, t1).unwrap(),
        BeginOutcome::Recorded(expected_pending(&intent, 1, t1, t1, None))
    );

    let failed = store
        .record_failure(&key_retry, "{\"http_status\":502}", t2)
        .unwrap();
    assert_eq!(failed.attempt_count, 1);
    assert_eq!(failed.last_attempt_at, t2);
    assert_eq!(failed.reconciliation_marker, intent.reconciliation_marker());
    assert_eq!(failed.target_surface, intent.target_surface());
    assert_eq!(
        parse_json(failed.last_error.as_deref()),
        serde_json::json!({ "http_status": 502 })
    );
    drop(store);

    assert_eq!(
        get(&home, &key_retry).unwrap(),
        Some(EffectIntent::Pending(failed))
    );

    let mut store = EffectIntentStore::open(&home).unwrap();
    let retried = store.record_retry(&key_retry, t3).unwrap();
    assert_eq!(retried, expected_pending(&intent, 2, t1, t3, None));

    let settlement = Settlement::direct(Some("gh-comment-203"), None).unwrap();
    let distinct_settlement = Settlement::direct(Some("gh-comment-298"), None).unwrap();
    let settled = store.settle(&key_retry, &settlement, t4).unwrap();
    let expected_s = expected_settled(&intent, &settlement, 2, t1, t3, t4);
    assert_eq!(settled, expected_s);
    assert!(
        settled
            .external_id
            .as_deref()
            .is_some_and(|s| !s.is_empty())
    );
    assert_ne!(
        settled.external_id.as_deref(),
        distinct_settlement.external_id()
    );

    // Post-settlement retries/failures are refused; unrecorded keys return NotFound.
    assert!(matches!(
        store.record_retry(&key_retry, t5),
        Err(EffectIntentError::AlreadySettled {
            ref key,
            ref external_id,
        }) if key == &key_retry && external_id == &expected_s.external_id
    ));
    assert!(matches!(
        store.record_failure(&key_retry, "late error", t5),
        Err(EffectIntentError::AlreadySettled { .. })
    ));
    let missing_key = key("github", "owner/repo#999", "mention.reply", "missing");
    assert!(matches!(
        store.record_retry(&missing_key, t5),
        Err(EffectIntentError::NotFound { ref key }) if key == &missing_key
    ));
    drop(store);

    assert_eq!(
        get(&home, &key_retry).unwrap(),
        Some(EffectIntent::Settled(expected_s))
    );
}

// spec: project/instrukt/spec/feature/runner/external-effect-intent UC-EEI7
#[test]
fn crash_recovery_cancels_unneeded_intent_into_history_and_allows_fresh_begin() {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::at_user_home(dir.path().to_path_buf());
    let t1 = ts("2026-12-05T02:20:00Z");
    let t2 = ts("2026-12-05T02:21:00Z");
    let t3 = ts("2026-12-05T02:22:00Z");
    let t4 = ts("2026-12-05T02:23:00Z");
    let t5 = ts("2026-12-05T02:24:00Z");
    let t6 = ts("2026-12-05T02:25:00Z");

    let key_cancel = key("github", "owner/repo#44", "mention.reply", "comment:999");
    let intent = NewEffectIntent::new(
        key_cancel.clone(),
        "<!-- instrukt:reply:999 -->",
        "github:issue:owner/repo#44:comments",
    )
    .unwrap()
    .with_scope_key("issue:owner/repo#44")
    .unwrap();

    let mut store = EffectIntentStore::open(&home).unwrap();
    assert_eq!(
        store.begin(&intent, t1).unwrap(),
        BeginOutcome::Recorded(expected_pending(&intent, 1, t1, t1, None))
    );
    let failed = store
        .record_failure(&key_cancel, "{\"http_status\":404}", t2)
        .unwrap();
    assert_eq!(
        parse_json(failed.last_error.as_deref()),
        serde_json::json!({ "http_status": 404 })
    );

    let cancelled = store
        .cancel_pending(&key_cancel, "{\"target_deleted\":true}", t3)
        .unwrap();
    assert_eq!(cancelled.key, key_cancel);
    assert_eq!(
        cancelled.reconciliation_marker,
        intent.reconciliation_marker()
    );
    assert_eq!(cancelled.target_surface, intent.target_surface());
    assert_eq!(cancelled.scope_key.as_deref(), intent.scope_key());
    assert_eq!(cancelled.last_error, failed.last_error);
    assert_eq!(cancelled.retired_at, t3);
    match &cancelled.outcome {
        RetiredOutcome::Cancelled { reason } => {
            assert_eq!(
                parse_json(Some(reason.as_str())),
                serde_json::json!({ "target_deleted": true })
            );
        }
        other => panic!("expected Cancelled outcome, got {other:?}"),
    }
    drop(store);

    assert_eq!(get(&home, &key_cancel).unwrap(), None);
    let history = list_history(
        &home,
        &HistoryFilter {
            system: Some("github"),
            target: Some("owner/repo#44"),
            kind: Some("mention.reply"),
            idempotency_key: Some("comment:999"),
            scope_key: Some("issue:owner/repo#44"),
            limit: None,
        },
    )
    .unwrap();
    assert_eq!(history, vec![cancelled]);

    // Later valid request for the same key begins fresh without colliding with retired history,
    // settles cleanly, and then refuses cancellation.
    let mut store = EffectIntentStore::open(&home).unwrap();
    let rearmed = match store.begin(&intent, t4).unwrap() {
        BeginOutcome::Recorded(p) => p,
        other => panic!("expected fresh Recorded after cancellation, got {other:?}"),
    };
    assert_eq!(rearmed, expected_pending(&intent, 1, t4, t4, None));

    let settlement = Settlement::direct(Some("gh-comment-204"), None).unwrap();
    let settled = store.settle(&key_cancel, &settlement, t5).unwrap();
    let expected_s = expected_settled(&intent, &settlement, 1, t4, t4, t5);
    assert_eq!(settled, expected_s);
    assert!(matches!(
        store.cancel_pending(&key_cancel, "no longer needed", t6),
        Err(EffectIntentError::AlreadySettled {
            ref key,
            ref external_id,
        }) if key == &key_cancel && external_id == &expected_s.external_id
    ));
}

// spec: project/instrukt/spec/feature/runner/external-effect-intent UC-EEI3
#[test]
fn scope_retirement_and_bounded_history_pruning_preserve_active_state() {
    let dir = tempfile::tempdir().unwrap();
    let home = Home::at_user_home(dir.path().to_path_buf());
    let t1 = ts("2026-12-05T03:00:00Z");
    let t2 = ts("2026-12-05T03:01:00Z");
    let t3 = ts("2026-12-05T03:02:00Z");
    let t4 = ts("2026-12-05T03:03:00Z");
    let t5 = ts("2026-12-05T03:04:00Z");
    let t6 = ts("2026-12-05T03:05:00Z");

    let k_closed_s1 = key("github", "owner/repo#50", "mention.reply", "c1");
    let k_closed_s2 = key("github", "owner/repo#50", "mention.reply", "c2");
    let k_closed_pending = key("github", "owner/repo#50", "mention.reply", "c3");
    let k_active_settled = key("github", "owner/repo#51", "mention.reply", "c4");
    let k_single_settled = key("github", "owner/repo#52", "mention.reply", "c5");

    let mut store = EffectIntentStore::open(&home).unwrap();
    for (k, scope) in [
        (&k_closed_s1, "todo:closed"),
        (&k_closed_s2, "todo:closed"),
        (&k_closed_pending, "todo:closed"),
        (&k_active_settled, "todo:active"),
        (&k_single_settled, "todo:single"),
    ] {
        let intent = NewEffectIntent::new(
            k.clone(),
            &format!("marker:{}", k.idempotency_key()),
            "github:issue:comments",
        )
        .unwrap()
        .with_scope_key(scope)
        .unwrap();
        store.begin(&intent, t1).unwrap();
    }
    let single_settlement = Settlement::direct(Some("gh-521"), None).unwrap();
    let active_settlement = Settlement::direct(Some("gh-511"), None).unwrap();
    for (k, settlement) in [
        (
            &k_closed_s1,
            Settlement::direct(Some("gh-501"), None).unwrap(),
        ),
        (
            &k_closed_s2,
            Settlement::direct(Some("gh-502"), None).unwrap(),
        ),
        (&k_active_settled, active_settlement.clone()),
        (&k_single_settled, single_settlement.clone()),
    ] {
        store.settle(k, &settlement, t2).unwrap();
    }
    drop(store);

    assert_eq!(
        list_by_scope(&home, "github", "todo:closed").unwrap().len(),
        3
    );

    // Retiring a single intent that is still pending is refused.
    let mut store = EffectIntentStore::open(&home).unwrap();
    assert!(matches!(
        store.retire(&k_closed_pending, t3),
        Err(EffectIntentError::StillPending { ref key }) if key == &k_closed_pending
    ));

    // Retiring the closed scope moves only its settled rows into retired history,
    // preserving its pending row and all rows in other active scopes.
    let summary = store.retire_scope("github", "todo:closed", t3).unwrap();
    assert_eq!(
        summary,
        ScopeRetirement {
            retired_settled: 2,
            kept_pending: 1,
        }
    );

    // Single-entry retirement at a later timestamp t5 adds a third history row.
    let single_retired = store.retire(&k_single_settled, t5).unwrap();
    assert_eq!(single_retired.key, k_single_settled);
    assert_eq!(single_retired.retired_at, t5);
    assert_eq!(
        single_retired.outcome,
        RetiredOutcome::Settled {
            source: single_settlement.source(),
            external_id: single_settlement.external_id().map(str::to_owned),
            receipt_metadata: None,
            settled_at: t2,
        }
    );
    assert_ne!(
        single_settlement.external_id(),
        active_settlement.external_id()
    );
    drop(store);

    assert_eq!(get(&home, &k_closed_s1).unwrap(), None);
    assert_eq!(get(&home, &k_closed_s2).unwrap(), None);
    assert_eq!(get(&home, &k_single_settled).unwrap(), None);
    assert!(get(&home, &k_closed_pending).unwrap().unwrap().is_pending());
    assert!(get(&home, &k_active_settled).unwrap().unwrap().is_settled());
    assert_eq!(
        list_by_scope(&home, "github", "todo:closed").unwrap().len(),
        1
    );
    assert_eq!(
        list_history(&home, &HistoryFilter::default())
            .unwrap()
            .len(),
        3
    );

    // Bounded history pruning deletes only expired history rows in bounded batches
    // and never touches active pending or settled rows.
    let mut store = EffectIntentStore::open(&home).unwrap();
    assert_eq!(store.prune_history(t4, 0).unwrap(), 0);
    assert_eq!(store.prune_history(t4, 1).unwrap(), 1);
    assert_eq!(store.prune_history(t4, 10).unwrap(), 1);
    drop(store);

    let remaining_history = list_history(&home, &HistoryFilter::default()).unwrap();
    assert_eq!(remaining_history.len(), 1);
    assert_eq!(remaining_history[0].key, k_single_settled);

    // Even pruning past all retired entries leaves active pending and settled rows intact.
    let mut store = EffectIntentStore::open(&home).unwrap();
    assert_eq!(store.prune_history(t6, 100).unwrap(), 1);
    drop(store);

    assert!(
        list_history(&home, &HistoryFilter::default())
            .unwrap()
            .is_empty()
    );
    assert!(get(&home, &k_closed_pending).unwrap().unwrap().is_pending());
    assert!(get(&home, &k_active_settled).unwrap().unwrap().is_settled());
}

// spec: project/instrukt/spec/feature/runner/external-effect-intent UC-EEI4
#[test]
fn write_isolation_from_state_database_and_sidecar_free_lock_free_reads() {
    let t1 = ts("2026-12-05T04:00:00Z");
    let t2 = ts("2026-12-05T04:01:00Z");
    let t3 = ts("2026-12-05T04:02:00Z");
    let t4 = ts("2026-12-05T04:03:00Z");

    // 4. Quiet reader on a fresh isolated home with an absent store returns empty state
    //    without creating the database file, lock file, or SQLite sidecars.
    let empty_dir = tempfile::tempdir().unwrap();
    let quiet_empty = Home::at_user_home(empty_dir.path().to_path_buf()).opened(Opening::Quiet);
    let probe_key = key("github", "owner/repo#60", "mention.reply", "absent");
    assert_eq!(get(&quiet_empty, &probe_key).unwrap(), None);
    assert!(
        list_pending(&quiet_empty, &PendingFilter::default())
            .unwrap()
            .is_empty()
    );
    assert!(
        list_by_scope(&quiet_empty, "github", "scope:none")
            .unwrap()
            .is_empty()
    );
    assert!(
        list_history(&quiet_empty, &HistoryFilter::default())
            .unwrap()
            .is_empty()
    );
    assert!(!quiet_empty.effect_intents_db_file().exists());
    assert!(!quiet_empty.effect_intents_lock_file().exists());
    assert!(
        !quiet_empty
            .state_dir()
            .join("effect-intents.db-wal")
            .exists()
    );
    assert!(
        !quiet_empty
            .state_dir()
            .join("effect-intents.db-shm")
            .exists()
    );

    // 1. Hold state/writer.lock via non-re-entrant OS lock (`LockGuard::try_acquire`, NOT
    //    process-re-entrant `WriterLock::acquire`): all external-effect intent writes commit
    //    cleanly under state/effect-intents.lock without waiting for or touching writer.lock.
    let dir = tempfile::tempdir().unwrap();
    let home = Home::at_user_home(dir.path().to_path_buf());
    std::fs::create_dir_all(home.state_dir()).unwrap();
    let _writer_lock_held = LockGuard::try_acquire(&home.writer_lock_file())
        .unwrap()
        .expect("writer.lock must be acquirable for isolation test");

    let k_settled = key("github", "owner/repo#61", "mention.reply", "iso-1");
    let k_pending = key("github", "owner/repo#61", "mention.reply", "iso-2");
    let k_retire = key("github", "owner/repo#61", "mention.reply", "iso-3");

    {
        let mut store = EffectIntentStore::open(&home).unwrap();

        // 2. While EffectIntentStore is open, state/effect-intents.lock is held exclusively.
        assert!(
            LockGuard::try_acquire(&home.effect_intents_lock_file())
                .unwrap()
                .is_none(),
            "EffectIntentStore must hold state/effect-intents.lock exclusively while open"
        );

        for (k, marker) in [
            (&k_settled, "m:iso-1"),
            (&k_pending, "m:iso-2"),
            (&k_retire, "m:iso-3"),
        ] {
            let intent = NewEffectIntent::new(k.clone(), marker, "github:issue:owner/repo#61")
                .unwrap()
                .with_scope_key("scope:iso")
                .unwrap();
            store.begin(&intent, t1).unwrap();
        }
        store
            .settle(
                &k_settled,
                &Settlement::direct(Some("gh-601"), None).unwrap(),
                t2,
            )
            .unwrap();
        store
            .settle(
                &k_retire,
                &Settlement::direct(Some("gh-603"), None).unwrap(),
                t2,
            )
            .unwrap();
        store.retire(&k_retire, t3).unwrap();
        assert_eq!(store.prune_history(t2, 10).unwrap(), 0);
    }

    // 3. Drop EffectIntentStore, then hold state/effect-intents.lock via non-re-entrant OS lock
    //    and verify every lock-free read observes committed state without acquiring the lock.
    let _effect_lock_held = LockGuard::try_acquire(&home.effect_intents_lock_file())
        .unwrap()
        .expect("effect-intents.lock must be released when EffectIntentStore drops");

    assert!(get(&home, &k_settled).unwrap().unwrap().is_settled());
    assert_eq!(
        list_pending(&home, &PendingFilter::default())
            .unwrap()
            .into_iter()
            .map(|p| p.key)
            .collect::<Vec<_>>(),
        vec![k_pending.clone()]
    );
    assert_eq!(
        list_by_scope(&home, "github", "scope:iso").unwrap().len(),
        2
    );
    assert_eq!(
        list_history(&home, &HistoryFilter::default())
            .unwrap()
            .into_iter()
            .map(|r| r.key)
            .collect::<Vec<_>>(),
        vec![k_retire]
    );
    drop(_effect_lock_held);

    // Pruning after releasing lock still completes while writer.lock remains held.
    let mut store = EffectIntentStore::open(&home).unwrap();
    assert_eq!(store.prune_history(t4, 10).unwrap(), 1);
}
