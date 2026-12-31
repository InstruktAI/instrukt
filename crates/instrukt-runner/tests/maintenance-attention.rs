//! Isolated-store integration tests for maintenance-attention event-log
//! standing lookup, restart survival, concurrent duplicate idempotency, and
//! `runner.runtime` gating (`project/instrukt/spec/domain/runner`).

use std::error::Error;

use instrukt_core::config::{Configuration, GLOBAL_SCHEMA_VERSION};
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::machine::machine_id;
use instrukt_core::state_db::StateDbError;
use instrukt_runner::event_log::{self, LastStanding};
use instrukt_runner::events::{
    EmissionContext, EventEnvelope, EventHomeOwner, EventRef, ReferenceKind,
};
use instrukt_runner::maintenance::{
    AnnouncePolicy, BackupObstructionStanding, BackupStalled, CheckoutRefusal, CheckoutStalled,
    EvalContext, ObserveOutcome, ReviewReadinessStalled, UpkeepArea, UpkeepFact, UpkeepObservation,
    decide_transition, evaluate, observe_checkout_sync_error, read_local_standing,
};
use instrukt_runner::sources::{
    MainObservation, SourceError, SyncRefusal, observe_main, synchronize_main,
};
use instrukt_runner::state::{RunnerState, StateError};
use instrukt_test_support::repo;
use jiff::Timestamp;

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

fn write_global_config(home: &Home, body: &str) -> TestResult {
    fsx::create_dir_all(home.root())?;
    fsx::write(home.global_config(), body)?;
    Ok(())
}

fn configured_runtime(home: &Home) -> TestResult<Configuration> {
    write_global_config(
        home,
        &format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  runtime: t3\n"),
    )?;
    Ok(Configuration::load_global(home)?)
}

fn unconfigured_runtime(home: &Home) -> TestResult<Configuration> {
    write_global_config(home, &format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n"))?;
    Ok(Configuration::load_global(home)?)
}

fn count_events(state: &RunnerState) -> TestResult<usize> {
    Ok(state
        .read(|conn, path| {
            let count: i64 = conn
                .query_row("SELECT COUNT(*) FROM events", [], |row| row.get(0))
                .map_err(StateDbError::sqlite(path))?;
            Ok(count as usize)
        })?
        .unwrap_or(0))
}

fn list_event_types_and_ids(state: &RunnerState) -> TestResult<Vec<(String, String)>> {
    Ok(state
        .read(|conn, path| {
            let mut stmt = conn
                .prepare("SELECT name, id FROM events ORDER BY seq ASC")
                .map_err(StateDbError::sqlite(path))?;
            let rows = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(StateDbError::sqlite(path))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(StateDbError::sqlite(path))?;
            Ok(rows)
        })?
        .unwrap_or_default())
}

#[test]
fn project_and_install_standing_survive_restart_and_suppress_repeats() -> TestResult {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    let config = configured_runtime(&home)?;
    let now: Timestamp = "2026-12-08T10:00:00Z".parse()?;
    let slug = ProjectSlug::parse("acme")?;

    let stuck_project = || {
        UpkeepObservation::stuck(
            "unmet-v1".into(),
            UpkeepFact::ReviewReadinessStalled(ReviewReadinessStalled {
                project: slug.clone(),
                stuck_state: "unmet-v1".into(),
                finding: "app not installed".into(),
            }),
        )
    };

    // First wake emits stalled.
    let state1 = RunnerState::new(&home);
    let cx1 = EvalContext::new(&home, &state1, &config, now, AnnouncePolicy::DeferToWake);
    assert!(evaluate(
        &cx1,
        UpkeepArea::ReviewReadiness,
        Some(&slug),
        stuck_project(),
    ));

    // Fresh RunnerState simulating runner restart sees same stuck_state and suppresses.
    let state2 = RunnerState::new(&home);
    let cx2 = EvalContext::new(&home, &state2, &config, now, AnnouncePolicy::DeferToWake);
    assert!(!evaluate(
        &cx2,
        UpkeepArea::ReviewReadiness,
        Some(&slug),
        stuck_project(),
    ));
    assert_eq!(count_events(&state2)?, 1);

    // Clear emits recovered once, and a second clear emits nothing.
    assert!(evaluate(
        &cx2,
        UpkeepArea::ReviewReadiness,
        Some(&slug),
        UpkeepObservation::Clear,
    ));
    assert!(!evaluate(
        &cx2,
        UpkeepArea::ReviewReadiness,
        Some(&slug),
        UpkeepObservation::Clear,
    ));

    // Recurrence emits a new stalled event with a distinct occurrence ID.
    assert!(evaluate(
        &cx2,
        UpkeepArea::ReviewReadiness,
        Some(&slug),
        stuck_project(),
    ));
    let rows = list_event_types_and_ids(&state2)?;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].0, UpkeepArea::ReviewReadiness.stalled_type());
    assert_eq!(rows[1].0, UpkeepArea::ReviewReadiness.recovered_type());
    assert_eq!(rows[2].0, UpkeepArea::ReviewReadiness.stalled_type());
    assert_ne!(rows[0].1, rows[2].1);

    // Installation area (project IS NULL) tracks its own standing independently.
    let stuck_backup = || {
        UpkeepObservation::stuck(
            "stale".into(),
            UpkeepFact::BackupStalled(BackupStalled {
                stuck_state: "stale".into(),
                standing: BackupObstructionStanding::Stale,
                stale: true,
                last_success: Some(now),
                failure: None,
            }),
        )
    };
    assert!(evaluate(&cx2, UpkeepArea::Backup, None, stuck_backup()));
    assert!(!evaluate(&cx2, UpkeepArea::Backup, None, stuck_backup()));
    assert!(evaluate(
        &cx2,
        UpkeepArea::Backup,
        None,
        UpkeepObservation::Clear,
    ));
    assert_eq!(count_events(&state2)?, 5);
    Ok(())
}

#[test]
fn latest_standing_ignores_other_sources() -> TestResult {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    let config = configured_runtime(&home)?;
    let now: Timestamp = "2026-12-08T10:00:00Z".parse()?;
    let state = RunnerState::new(&home);
    let local_id = machine_id(&home)?.to_string();
    let cx = EvalContext::new(&home, &state, &config, now, AnnouncePolicy::DeferToWake);

    // Emit local backup stalled first.
    assert!(evaluate(
        &cx,
        UpkeepArea::Backup,
        None,
        UpkeepObservation::stuck(
            "failed".into(),
            UpkeepFact::BackupStalled(BackupStalled {
                stuck_state: "failed".into(),
                standing: BackupObstructionStanding::Failed,
                stale: false,
                last_success: None,
                failure: Some("bucket error".into()),
            }),
        ),
    ));

    // Materialize a newer backup.recovered row from a different computer.
    let remote_ctx = EmissionContext {
        source: "other-computer".into(),
        time: now,
        project_owner: EventHomeOwner::None,
        caller_session: None,
    };
    let remote_fact = UpkeepFact::InstallRecovered {
        area: UpkeepArea::Backup,
        payload: instrukt_runner::maintenance::InstallUpkeepRecovered {
            stuck_state: "failed".into(),
        },
    };
    let remote_env: EventEnvelope =
        remote_fact.envelope(&remote_ctx, "remote-recovery-id".into())?;
    let encoded = remote_env.encode()?;
    let db_path = home.state_db_file();
    state.write::<_, StateError>(|tx| {
        tx.execute(
            "INSERT INTO events (seq, id, name, project, payload, envelope, idempotency_key, logged_at, publication_scope, publication_state)
             VALUES ((SELECT COALESCE(MAX(seq), 0) + 1 FROM events), ?1, ?2, NULL, '{}', ?3, ?1, ?4, 'local', 'confirmed')",
            instrukt_core::state_db::rusqlite::params![
                remote_env.id,
                remote_env.event_type,
                encoded,
                now.to_string()
            ],
        )
        .map_err(StateDbError::sqlite(&db_path))?;
        Ok(())
    })?;

    // Local computer's standing must still see its own Stuck fact by stepping past the remote row.
    let expected_subject = EventRef::new(ReferenceKind::Install, &format!("{local_id}/instrukt"))?;
    let standing = event_log::latest_upkeep_standing(
        &state,
        UpkeepArea::Backup.stalled_type(),
        UpkeepArea::Backup.recovered_type(),
        None,
        &local_id,
        &expected_subject,
    )?;
    assert!(matches!(
        standing,
        LastStanding::Stuck { ref stuck_state, .. } if stuck_state == "failed"
    ));
    Ok(())
}

#[test]
fn concurrent_duplicate_transition_inserts_once_and_unconfigured_runtime_appends_nothing()
-> TestResult {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    let unconfigured = unconfigured_runtime(&home)?;
    let now: Timestamp = "2026-12-08T10:00:00Z".parse()?;
    let slug = ProjectSlug::parse("acme")?;
    let state = RunnerState::new(&home);

    let obs = || {
        UpkeepObservation::stuck(
            "unmet".into(),
            UpkeepFact::ReviewReadinessStalled(ReviewReadinessStalled {
                project: slug.clone(),
                stuck_state: "unmet".into(),
                finding: "missing app".into(),
            }),
        )
    };

    // Unconfigured runner.runtime appends nothing and creates no events.
    let cx_unconfigured = EvalContext::new(
        &home,
        &state,
        &unconfigured,
        now,
        AnnouncePolicy::DeferToWake,
    );
    assert!(!evaluate(
        &cx_unconfigured,
        UpkeepArea::ReviewReadiness,
        Some(&slug),
        obs(),
    ));
    assert_eq!(count_events(&state)?, 0);

    // Unreadable runner.runtime (invalid type) fails closed and appends nothing.
    write_global_config(
        &home,
        &format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner:\n  runtime:\n    nested: true\n"
        ),
    )?;
    let invalid_runtime = Configuration::load_global(&home)?;
    let cx_invalid = EvalContext::new(
        &home,
        &state,
        &invalid_runtime,
        now,
        AnnouncePolicy::DeferToWake,
    );
    assert!(!evaluate(
        &cx_invalid,
        UpkeepArea::ReviewReadiness,
        Some(&slug),
        obs(),
    ));
    assert_eq!(count_events(&state)?, 0);

    // Concurrent writers racing on the same initial observation produce one row.
    let configured = configured_runtime(&home)?;
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    std::thread::scope(|scope| {
        for _ in 0..2 {
            let barrier = std::sync::Arc::clone(&barrier);
            let home = home.clone();
            let state = state.clone();
            let configured = configured.clone();
            let slug = slug.clone();
            scope.spawn(move || {
                barrier.wait();
                let cx =
                    EvalContext::new(&home, &state, &configured, now, AnnouncePolicy::DeferToWake);
                evaluate(
                    &cx,
                    UpkeepArea::ReviewReadiness,
                    Some(&slug),
                    UpkeepObservation::stuck(
                        "unmet".into(),
                        UpkeepFact::ReviewReadinessStalled(ReviewReadinessStalled {
                            project: slug.clone(),
                            stuck_state: "unmet".into(),
                            finding: "missing app".into(),
                        }),
                    ),
                );
            });
        }
    });
    let db_log = event_log::DbEventLog::new(state.clone(), now);
    assert_eq!(db_log.unconfirmed()?.len(), 1);
    assert_eq!(count_events(&state)?, 1);
    Ok(())
}

fn observe_stalled_checkout(
    slug: &ProjectSlug,
    local: &std::path::Path,
) -> TestResult<CheckoutStalled> {
    let observed = observe_main(local)?;
    let error = synchronize_main(local, &observed)
        .err()
        .ok_or("expected canonical sync refusal")?;
    let obs = observe_checkout_sync_error(slug, local, &observed, &error)
        .ok_or("expected checkout stuck observation")?;
    match obs {
        UpkeepObservation::Stuck { fact, .. } => match *fact {
            UpkeepFact::CheckoutStalled(stalled) => Ok(stalled),
            other => Err(format!("expected CheckoutStalled, got {other:?}").into()),
        },
        UpkeepObservation::Clear => Err("expected Stuck observation".into()),
    }
}

#[test]
fn checkout_observation_distinguishes_superseded_unique_absent_and_untracked() -> TestResult {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let root = dir.path();
    let slug = ProjectSlug::parse("demo")?;
    repo::git(
        root,
        ["init", "--bare", "--initial-branch=main", "origin.git"],
    )?;
    repo::git(root, ["clone", "origin.git", "local"])?;
    let local = root.join("local");
    fsx::write(local.join("config.yaml"), "version: 1\n")?;
    fsx::write(local.join("obsolete.txt"), "bye\n")?;
    repo::git(&local, ["add", "config.yaml", "obsolete.txt"])?;
    repo::git(&local, ["commit", "-m", "initial"])?;
    repo::git(&local, ["push", "origin", "main"])?;

    repo::git(root, ["clone", "origin.git", "upstream"])?;
    let upstream = root.join("upstream");
    fsx::write(upstream.join("config.yaml"), "version: 2\n")?;
    repo::git(&upstream, ["rm", "obsolete.txt"])?;
    repo::git(&upstream, ["add", "config.yaml"])?;
    repo::git(&upstream, ["commit", "-m", "bump config and drop obsolete"])?;
    repo::git(&upstream, ["push", "origin", "main"])?;

    // 1. Local edit matches origin/main byte-for-byte -> remote_holds_changes == Some(true).
    fsx::write(local.join("config.yaml"), "version: 2\n")?;
    let stalled = observe_stalled_checkout(&slug, &local)?;
    assert_eq!(stalled.refusal, CheckoutRefusal::LocalChanges);
    assert_eq!(stalled.remote_holds_changes, Some(true));
    assert_eq!(stalled.failure, None);

    // 2. Also delete obsolete.txt locally (absent on both) -> still Some(true).
    fsx::remove_file(local.join("obsolete.txt"))?;
    let stalled = observe_stalled_checkout(&slug, &local)?;
    assert_eq!(stalled.remote_holds_changes, Some(true));

    // 3. Unique local edit differing from origin/main -> Some(false).
    fsx::write(local.join("config.yaml"), "version: 99\n")?;
    let stalled = observe_stalled_checkout(&slug, &local)?;
    assert_eq!(stalled.remote_holds_changes, Some(false));

    // 4. Restore superseded config.yaml, add untracked file absent on origin/main:
    //    tracked edits still block sync, and changed_paths/remote_holds_changes report
    //    the full working-tree status truthfully -> Some(false).
    fsx::write(local.join("config.yaml"), "version: 2\n")?;
    fsx::write(local.join("scratch.txt"), "human notes\n")?;
    let stalled = observe_stalled_checkout(&slug, &local)?;
    assert_eq!(stalled.remote_holds_changes, Some(false));

    // 5. Clear tracked edits while keeping non-colliding scratch.txt on disk, then collide
    //    on an untracked file added on origin/main: the refusal carries Git's exact error
    //    naming colliding.txt and does not blame unrelated scratch.txt.
    repo::git(&local, ["checkout", "--", "config.yaml", "obsolete.txt"])?;
    fsx::write(upstream.join("colliding.txt"), "remote content\n")?;
    repo::git(&upstream, ["add", "colliding.txt"])?;
    repo::git(&upstream, ["commit", "-m", "add colliding file"])?;
    repo::git(&upstream, ["push", "origin", "main"])?;
    fsx::write(local.join("colliding.txt"), "local unique\n")?;
    let stalled = observe_stalled_checkout(&slug, &local)?;
    assert_eq!(stalled.refusal, CheckoutRefusal::FastForwardFailed);
    assert!(stalled.changed_paths.is_empty());
    assert_eq!(stalled.remote_holds_changes, None);
    let failure = stalled
        .failure
        .as_deref()
        .ok_or("expected redacted Git refusal in failure")?;
    assert!(
        failure.contains("colliding.txt"),
        "expected failure to name colliding.txt, got: {failure}"
    );
    assert!(
        !failure.contains("scratch.txt"),
        "expected failure not to blame unrelated scratch.txt, got: {failure}"
    );
    Ok(())
}

#[test]
fn fast_forward_failed_stuck_state_tracks_blocking_files_and_ignores_unrelated_remote_advance()
-> TestResult {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let root = dir.path();
    let slug = ProjectSlug::parse("demo")?;
    repo::git(
        root,
        ["init", "--bare", "--initial-branch=main", "origin.git"],
    )?;
    repo::git(root, ["clone", "origin.git", "local"])?;
    let local = root.join("local");
    fsx::write(local.join("README.md"), "base\n")?;
    repo::git(&local, ["add", "README.md"])?;
    repo::git(&local, ["commit", "-m", "base"])?;
    repo::git(&local, ["push", "origin", "main"])?;

    // Two untracked leftovers sit on disk.
    fsx::write(local.join("a.yaml"), "legacy a\n")?;
    fsx::write(local.join("b.yaml"), "legacy b\n")?;

    // 1. Upstream starts tracking a.yaml -> FastForwardFailed naming a.yaml.
    repo::git(root, ["clone", "origin.git", "upstream"])?;
    let upstream = root.join("upstream");
    fsx::write(upstream.join("a.yaml"), "remote a\n")?;
    repo::git(&upstream, ["add", "a.yaml"])?;
    repo::git(&upstream, ["commit", "-m", "track a.yaml"])?;
    repo::git(&upstream, ["push", "origin", "main"])?;

    let stalled_a1 = observe_stalled_checkout(&slug, &local)?;
    assert_eq!(stalled_a1.refusal, CheckoutRefusal::FastForwardFailed);
    let failure_a1 = stalled_a1
        .failure
        .as_deref()
        .ok_or("missing failure for a.yaml")?;
    assert!(failure_a1.contains("a.yaml"), "got: {failure_a1}");
    assert!(!failure_a1.contains("b.yaml"), "got: {failure_a1}");

    // 2. Upstream advances with an unrelated commit while a.yaml still blocks ->
    //    stuck_state stays identical so no duplicate obstruction is published.
    fsx::write(upstream.join("unrelated.txt"), "v2\n")?;
    repo::git(&upstream, ["add", "unrelated.txt"])?;
    repo::git(&upstream, ["commit", "-m", "unrelated advance"])?;
    repo::git(&upstream, ["push", "origin", "main"])?;

    let stalled_a2 = observe_stalled_checkout(&slug, &local)?;
    assert_eq!(stalled_a2.refusal, CheckoutRefusal::FastForwardFailed);
    assert_eq!(stalled_a2.stuck_state, stalled_a1.stuck_state);

    // 3. Remove a.yaml and upstream starts tracking b.yaml ->
    //    distinct stuck_state so the new blocking file is published once.
    fsx::remove_file(local.join("a.yaml"))?;
    fsx::write(upstream.join("b.yaml"), "remote b\n")?;
    repo::git(&upstream, ["add", "b.yaml"])?;
    repo::git(&upstream, ["commit", "-m", "track b.yaml"])?;
    repo::git(&upstream, ["push", "origin", "main"])?;

    let stalled_b = observe_stalled_checkout(&slug, &local)?;
    assert_eq!(stalled_b.refusal, CheckoutRefusal::FastForwardFailed);
    let failure_b = stalled_b
        .failure
        .as_deref()
        .ok_or("missing failure for b.yaml")?;
    assert!(failure_b.contains("b.yaml"), "got: {failure_b}");
    assert_ne!(stalled_b.stuck_state, stalled_a1.stuck_state);
    Ok(())
}

#[test]
fn checkout_diverged_observation_reports_unique_commits_and_marks_failed_inspection() -> TestResult
{
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let root = dir.path();
    let slug = ProjectSlug::parse("demo")?;
    repo::git(
        root,
        ["init", "--bare", "--initial-branch=main", "origin.git"],
    )?;
    repo::git(root, ["clone", "origin.git", "local"])?;
    let local = root.join("local");
    fsx::write(local.join("file.txt"), "base\n")?;
    repo::git(&local, ["add", "file.txt"])?;
    repo::git(&local, ["commit", "-m", "base"])?;
    repo::git(&local, ["push", "origin", "main"])?;

    // Local makes a commit whose exact patch will also land on origin/main.
    fsx::write(local.join("file.txt"), "shared change\n")?;
    repo::git(&local, ["add", "file.txt"])?;
    repo::git(&local, ["commit", "-m", "local copy of change"])?;

    // Upstream lands the same patch with a different commit message/SHA.
    repo::git(root, ["clone", "origin.git", "upstream"])?;
    let upstream = root.join("upstream");
    fsx::write(upstream.join("file.txt"), "shared change\n")?;
    repo::git(&upstream, ["add", "file.txt"])?;
    repo::git(&upstream, ["commit", "-m", "upstream PR merge"])?;
    repo::git(&upstream, ["push", "origin", "main"])?;

    // Verified diverged observation with no unique patch reports empty unique_commits and no failure.
    let verified_empty = observe_stalled_checkout(&slug, &local)?;
    assert_eq!(verified_empty.refusal, CheckoutRefusal::Diverged);
    assert!(verified_empty.unique_commits.is_empty());
    assert_eq!(verified_empty.failure, None);

    // Failed inspection (missing remote_main) records diagnostic failure and distinct stuck_state.
    let failed_obs = observe_checkout_sync_error(
        &slug,
        &local,
        &MainObservation {
            canonical_branch: "main".to_owned(),
            remote_main: None,
            candidate: None,
        },
        &SourceError::Sync {
            dir: local.display().to_string(),
            refusal: SyncRefusal::Diverged,
        },
    )
    .ok_or("expected checkout observation on failed inspection")?;
    let UpkeepObservation::Stuck { fact, .. } = failed_obs else {
        return Err("expected Stuck observation".into());
    };
    let UpkeepFact::CheckoutStalled(failed) = *fact else {
        return Err("expected CheckoutStalled".into());
    };
    assert!(failed.failure.is_some());
    assert_ne!(failed.stuck_state, verified_empty.stuck_state);

    // Add a genuinely unique local commit -> reported in unique_commits.
    fsx::write(local.join("unique.txt"), "only local\n")?;
    repo::git(&local, ["add", "unique.txt"])?;
    repo::git(&local, ["commit", "-m", "unique local work"])?;
    let local_unique = repo::git(&local, ["rev-parse", "HEAD"])?;
    let with_unique = observe_stalled_checkout(&slug, &local)?;
    assert_eq!(with_unique.unique_commits, vec![local_unique]);
    assert_eq!(with_unique.failure, None);
    Ok(())
}

fn sample_backup_stuck(now: Timestamp) -> UpkeepObservation {
    UpkeepObservation::stuck(
        "stale-v1".into(),
        UpkeepFact::BackupStalled(BackupStalled {
            stuck_state: "stale-v1".into(),
            standing: BackupObstructionStanding::Stale,
            stale: true,
            last_success: Some(now),
            failure: None,
        }),
    )
}

fn insert_recovered_row(
    home: &Home,
    state: &RunnerState,
    now: Timestamp,
    source: &str,
    subject_id: &str,
    id: &str,
) -> TestResult {
    let db_path = home.state_db_file();
    let mut env = UpkeepFact::InstallRecovered {
        area: UpkeepArea::Backup,
        payload: instrukt_runner::maintenance::InstallUpkeepRecovered {
            stuck_state: "stale-v1".into(),
        },
    }
    .envelope(
        &EmissionContext {
            source: source.to_owned(),
            time: now,
            project_owner: EventHomeOwner::None,
            caller_session: None,
        },
        id.to_owned(),
    )?;
    env.subject = EventRef::new(ReferenceKind::Install, subject_id)?;
    let encoded = env.encode()?;
    state.write::<_, StateError>(|tx| {
        tx.execute(
            "INSERT INTO events (seq, id, name, project, payload, envelope, idempotency_key, logged_at, publication_scope, publication_state)
             VALUES ((SELECT COALESCE(MAX(seq), 0) + 1 FROM events), ?1, ?2, NULL, '{}', ?3, ?1, ?4, 'local', 'confirmed')",
            instrukt_core::state_db::rusqlite::params![
                env.id,
                env.event_type,
                encoded,
                now.to_string()
            ],
        )
        .map_err(StateDbError::sqlite(&db_path))?;
        Ok(())
    })?;
    Ok(())
}

#[test]
fn fallible_standing_observation_open_clear_and_reopen_chains_predecessors() -> TestResult {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    let now: Timestamp = "2026-12-08T10:00:00Z".parse()?;
    let state = RunnerState::new(&home);

    // Initial standing is NotStuck; Clear returns Unchanged without writing.
    let initial = read_local_standing(&home, &state, UpkeepArea::Backup, None)?;
    assert_eq!(initial.standing, LastStanding::NotStuck { last_id: None });
    assert_eq!(
        initial.commit_observation(
            &home,
            &state,
            now,
            AnnouncePolicy::DeferToWake,
            UpkeepObservation::Clear,
        )?,
        ObserveOutcome::Unchanged
    );
    assert_eq!(count_events(&state)?, 0);

    // Opening a stall commits one occurrence and updates standing to Stuck.
    let ObserveOutcome::Committed {
        occurrence_id: first_stall_id,
    } = initial.commit_observation(
        &home,
        &state,
        now,
        AnnouncePolicy::DeferToWake,
        sample_backup_stuck(now),
    )?
    else {
        return Err("expected first stall commit".into());
    };

    let while_open = read_local_standing(&home, &state, UpkeepArea::Backup, None)?;
    assert_eq!(
        while_open.standing,
        LastStanding::Stuck {
            stalled_id: first_stall_id.clone(),
            stuck_state: "stale-v1".into(),
        }
    );
    assert_eq!(
        while_open.commit_observation(
            &home,
            &state,
            now,
            AnnouncePolicy::DeferToWake,
            sample_backup_stuck(now),
        )?,
        ObserveOutcome::Unchanged
    );

    // Clearance commits one recovery linked to the open stall.
    let ObserveOutcome::Committed {
        occurrence_id: recovered_id,
    } = while_open.commit_observation(
        &home,
        &state,
        now,
        AnnouncePolicy::DeferToWake,
        UpkeepObservation::Clear,
    )?
    else {
        return Err("expected recovery commit".into());
    };
    let after_clear = read_local_standing(&home, &state, UpkeepArea::Backup, None)?;
    assert_eq!(
        after_clear.standing,
        LastStanding::NotStuck {
            last_id: Some(recovered_id.clone()),
        }
    );

    // Reopening produces a fresh predecessor-chained occurrence ID sensitive to subject and predecessor.
    let ObserveOutcome::Committed {
        occurrence_id: second_stall_id,
    } = after_clear.commit_observation(
        &home,
        &state,
        now,
        AnnouncePolicy::DeferToWake,
        sample_backup_stuck(now),
    )?
    else {
        return Err("expected reopened stall commit".into());
    };
    assert_ne!(first_stall_id, second_stall_id);

    let instrukt_runner::maintenance::Transition::Emit {
        occurrence_id: expected_id,
        ..
    } = decide_transition(
        UpkeepArea::Backup,
        None,
        &after_clear.subject,
        &LastStanding::NotStuck {
            last_id: Some(recovered_id.clone()),
        },
        sample_backup_stuck(now),
    )
    else {
        return Err("expected recurrence transition".into());
    };
    assert_eq!(second_stall_id, expected_id);

    let other_subject = EventRef::new(ReferenceKind::Install, "different-box/instrukt")?;
    let instrukt_runner::maintenance::Transition::Emit {
        occurrence_id: other_subject_id,
        ..
    } = decide_transition(
        UpkeepArea::Backup,
        None,
        &other_subject,
        &LastStanding::NotStuck {
            last_id: Some(recovered_id),
        },
        sample_backup_stuck(now),
    )
    else {
        return Err("expected other-subject transition".into());
    };
    assert_ne!(second_stall_id, other_subject_id);

    let instrukt_runner::maintenance::Transition::Emit {
        occurrence_id: other_predecessor_id,
        ..
    } = decide_transition(
        UpkeepArea::Backup,
        None,
        &after_clear.subject,
        &LastStanding::NotStuck {
            last_id: Some("different-predecessor".into()),
        },
        sample_backup_stuck(now),
    )
    else {
        return Err("expected other-predecessor transition".into());
    };
    assert_ne!(second_stall_id, other_predecessor_id);
    Ok(())
}

#[test]
fn fallible_standing_observation_ignores_other_emitter_rows() -> TestResult {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    let now: Timestamp = "2026-12-08T10:00:00Z".parse()?;
    let state = RunnerState::new(&home);
    let local_id = machine_id(&home)?.to_string();

    let initial = read_local_standing(&home, &state, UpkeepArea::Backup, None)?;
    let ObserveOutcome::Committed {
        occurrence_id: stall_id,
    } = initial.commit_observation(
        &home,
        &state,
        now,
        AnnouncePolicy::DeferToWake,
        sample_backup_stuck(now),
    )?
    else {
        return Err("expected stall commit".into());
    };

    insert_recovered_row(
        &home,
        &state,
        now,
        "other-computer",
        &format!("{local_id}/instrukt"),
        "remote-rec-id",
    )?;
    let standing = read_local_standing(&home, &state, UpkeepArea::Backup, None)?;
    assert_eq!(
        standing.standing,
        LastStanding::Stuck {
            stalled_id: stall_id,
            stuck_state: "stale-v1".into(),
        }
    );
    Ok(())
}

#[test]
fn fallible_standing_observation_ignores_other_subject_rows() -> TestResult {
    let dir = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    let now: Timestamp = "2026-12-08T10:00:00Z".parse()?;
    let state = RunnerState::new(&home);
    let local_id = machine_id(&home)?.to_string();

    let initial = read_local_standing(&home, &state, UpkeepArea::Backup, None)?;
    let ObserveOutcome::Committed {
        occurrence_id: stall_id,
    } = initial.commit_observation(
        &home,
        &state,
        now,
        AnnouncePolicy::DeferToWake,
        sample_backup_stuck(now),
    )?
    else {
        return Err("expected stall commit".into());
    };

    insert_recovered_row(
        &home,
        &state,
        now,
        &local_id,
        "other-computer/instrukt",
        "other-subject-rec-id",
    )?;
    let standing = read_local_standing(&home, &state, UpkeepArea::Backup, None)?;
    assert_eq!(
        standing.standing,
        LastStanding::Stuck {
            stalled_id: stall_id,
            stuck_state: "stale-v1".into(),
        }
    );
    Ok(())
}
