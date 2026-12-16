//! Focused checks for the Git source and persistent CI event log.
use std::path::Path;
use std::process::Command;

use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_runner::event_log::DbEventLog;
use instrukt_runner::events::{AppendOutcome, CiResult, Event, GateHoldCause, HeldGateFact};
use instrukt_runner::sources::{
    MainObserveOutcome, SourceError, SyncRefusal, observe_main, observe_main_gated,
    synchronize_main,
};
use instrukt_runner::state::RunnerState;

fn git(root: &Path, args: &[&str]) -> Result<String, Box<dyn std::error::Error>> {
    let output = Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()?;
    if !output.status.success() {
        return Err(format!("{args:?}: {output:?}").into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

#[test]
fn ci_observation_uses_the_remote_head_not_a_stale_tracking_ref()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let root = dir.path();
    git(
        root,
        &["init", "--bare", "--initial-branch=main", "origin.git"],
    )?;
    git(root, &["clone", "origin.git", "caller"])?;
    let caller = root.join("caller");
    git(&caller, &["config", "init.defaultBranch", "main"])?;
    git(
        &caller,
        &["commit", "--allow-empty", "-m", "first delivery"],
    )?;
    git(&caller, &["push", "origin", "main"])?;
    let previous = git(&caller, &["rev-parse", "origin/main"])?;
    git(root, &["clone", "origin.git", "integrator"])?;
    let integrator = root.join("integrator");
    git(
        &integrator,
        &["commit", "--allow-empty", "-m", "next delivery"],
    )?;
    let current = git(&integrator, &["rev-parse", "HEAD"])?;
    git(&integrator, &["push", "origin", "main"])?;

    assert_eq!(git(&caller, &["rev-parse", "origin/main"])?, previous);
    let observed = observe_main(&caller).unwrap();
    assert_eq!(
        observed.remote_main,
        Some(CommitSha::parse(&current).unwrap())
    );
    Ok(())
}

#[test]
fn a_repeated_main_failure_is_logged_once_but_a_new_head_is_new_evidence() {
    let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let home = Home::at_user_home(dir.path().to_path_buf());
    let project = ProjectSlug::parse("demo").unwrap();
    let failed = Event::MainFailing {
        project: project.clone(),
        head: CommitSha::parse(&"a".repeat(40)).unwrap(),
    };
    let next = Event::MainFailing {
        project,
        head: CommitSha::parse(&"b".repeat(40)).unwrap(),
    };
    let first = DbEventLog::new(
        RunnerState::new(&home),
        "2030-01-01T00:00:00Z".parse().unwrap(),
    );
    assert_eq!(first.log(&failed).unwrap(), AppendOutcome::Appended);
    drop(first);

    let reopened = DbEventLog::new(
        RunnerState::new(&home),
        "2030-01-01T00:01:00Z".parse().unwrap(),
    );
    assert_eq!(reopened.log(&failed).unwrap(), AppendOutcome::AlreadyLogged);
    assert_eq!(reopened.log(&next).unwrap(), AppendOutcome::Appended);
}

#[test]
fn ci_completed_re_emits_once_after_each_intervening_candidate_hold() {
    let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let home = Home::at_user_home(dir.path().to_path_buf());
    let state = RunnerState::new(&home);
    let log = DbEventLog::new(state.clone(), "2026-12-07T12:00:00Z".parse().unwrap());
    let project = ProjectSlug::parse("demo").unwrap();
    let candidate = CommitSha::parse(&"a".repeat(40)).unwrap();

    let green = Event::CiCompleted {
        project: project.clone(),
        candidate: candidate.clone(),
        result: CiResult::Success,
    };
    let hold_pr2 = Event::CandidateHeld {
        project: project.clone(),
        candidate: candidate.clone(),
        commits: Vec::new(),
        gate_holds: vec![HeldGateFact {
            commit: candidate.clone(),
            cause: GateHoldCause::OwnerGate,
            pull_request: Some(2),
        }],
    };
    let hold_pr3 = Event::CandidateHeld {
        project: project.clone(),
        candidate: candidate.clone(),
        commits: Vec::new(),
        gate_holds: vec![HeldGateFact {
            commit: candidate.clone(),
            cause: GateHoldCause::OwnerGate,
            pull_request: Some(3),
        }],
    };

    assert_eq!(log.log(&green).unwrap(), AppendOutcome::Appended);
    assert_eq!(log.log(&green).unwrap(), AppendOutcome::AlreadyLogged);

    assert_eq!(log.log(&hold_pr2).unwrap(), AppendOutcome::Appended);
    assert_eq!(log.log(&green).unwrap(), AppendOutcome::Appended);
    assert_eq!(log.log(&green).unwrap(), AppendOutcome::AlreadyLogged);

    assert_eq!(log.log(&hold_pr3).unwrap(), AppendOutcome::Appended);
    assert_eq!(log.log(&green).unwrap(), AppendOutcome::Appended);
    assert_eq!(log.log(&green).unwrap(), AppendOutcome::AlreadyLogged);

    let ci_ids: Vec<String> = state
        .read(|conn, _| {
            let mut stmt = conn
                .prepare("SELECT id FROM events WHERE name = ?1 ORDER BY seq ASC")
                .unwrap();
            let rows = stmt
                .query_map([Event::CI_COMPLETED], |row| row.get(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            Ok(rows)
        })
        .unwrap()
        .unwrap();
    assert_eq!(ci_ids.len(), 3);
    let unique: std::collections::BTreeSet<&String> = ci_ids.iter().collect();
    assert_eq!(unique.len(), 3);
}

#[test]
fn observe_main_gated_waits_on_unreachable_remote_and_defects_on_missing_repo()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
    let repo = dir.path().join("repo");
    instrukt_core::fsx::create_dir_all(&repo)?;
    git(&repo, &["init", "--initial-branch=main"])?;
    git(&repo, &["commit", "--allow-empty", "-m", "init"])?;

    // Grab an unused localhost port so HTTP connection is immediately refused.
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    drop(listener);
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            &format!("http://127.0.0.1:{port}/repo.git"),
        ],
    )?;

    let now: jiff::Timestamp = "2026-12-08T10:00:00Z".parse()?;
    let gate = instrukt_outside::Gate::new(
        std::sync::Arc::new(move || now),
        std::sync::Arc::new(std::time::Instant::now),
        instrukt_outside::Report::log(),
    );

    // First attempt fails with connection refused -> Waiting with error.
    let first = observe_main_gated(&repo, &gate);
    assert!(
        matches!(first, MainObserveOutcome::Waiting { error: Some(_) }),
        "expected Waiting with error on connection refused, got: {first:?}"
    );
    // Second immediate attempt inside backoff window waits without calling git.
    let second = observe_main_gated(&repo, &gate);
    assert!(
        matches!(second, MainObserveOutcome::Waiting { error: None }),
        "expected gate-held Waiting without error, got: {second:?}"
    );

    // Missing local repo path is a defect, not temporary unavailability.
    let missing = dir.path().join("does-not-exist.git");
    git(
        &repo,
        &[
            "remote",
            "set-url",
            "origin",
            &missing.display().to_string(),
        ],
    )?;
    let defect = observe_main_gated(&repo, &gate);
    assert!(
        matches!(defect, MainObserveOutcome::Defect(_)),
        "expected Defect on nonexistent remote repo, got: {defect:?}"
    );
    Ok(())
}

#[test]
fn synchronize_main_maps_fast_forward_failure_into_structured_refusal()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
    let root = dir.path();
    git(
        root,
        &["init", "--bare", "--initial-branch=main", "origin.git"],
    )?;
    git(root, &["clone", "origin.git", "local"])?;
    let local = root.join("local");
    git(&local, &["config", "init.defaultBranch", "main"])?;
    instrukt_core::fsx::write(local.join(".gitignore"), "generated.txt\n")?;
    git(&local, &["add", ".gitignore"])?;
    git(&local, &["commit", "-m", "ignore generated.txt"])?;
    git(&local, &["push", "origin", "main"])?;

    // Advance origin/main by force-tracking generated.txt.
    git(root, &["clone", "origin.git", "upstream"])?;
    let upstream = root.join("upstream");
    instrukt_core::fsx::write(upstream.join("generated.txt"), "from upstream\n")?;
    git(&upstream, &["add", "-f", "generated.txt"])?;
    git(&upstream, &["commit", "-m", "track generated.txt"])?;
    git(&upstream, &["push", "origin", "main"])?;

    // Place an ignored generated.txt locally: git status stays clean, but
    // `git merge --ff-only --no-overwrite-ignore` refuses to overwrite it.
    instrukt_core::fsx::write(local.join("generated.txt"), "local ignored content\n")?;
    let observed = observe_main(&local)?;
    let err = synchronize_main(&local, &observed)
        .err()
        .ok_or("expected sync refusal")?;
    assert!(
        matches!(
            err,
            SourceError::Sync {
                refusal: SyncRefusal::FastForwardFailed(_),
                ..
            }
        ),
        "expected FastForwardFailed refusal, got: {err:?}"
    );
    Ok(())
}

#[test]
fn synchronize_main_reports_advanced_on_fast_forward_and_up_to_date_when_current()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
    let root = dir.path();
    git(
        root,
        &["init", "--bare", "--initial-branch=main", "origin.git"],
    )?;
    git(root, &["clone", "origin.git", "local"])?;
    let local = root.join("local");
    git(&local, &["config", "init.defaultBranch", "main"])?;
    instrukt_core::fsx::write(local.join("README.md"), "v1\n")?;
    git(&local, &["add", "README.md"])?;
    git(&local, &["commit", "-m", "v1"])?;
    git(&local, &["push", "origin", "main"])?;
    let first = CommitSha::parse(&git(&local, &["rev-parse", "HEAD"])?)?;

    let observed = observe_main(&local)?;
    assert_eq!(
        synchronize_main(&local, &observed)?,
        instrukt_runner::sources::MainSyncOutcome::UpToDate
    );

    git(root, &["clone", "origin.git", "upstream"])?;
    let upstream = root.join("upstream");
    instrukt_core::fsx::write(upstream.join("README.md"), "v2\n")?;
    git(&upstream, &["add", "README.md"])?;
    git(&upstream, &["commit", "-m", "v2"])?;
    git(&upstream, &["push", "origin", "main"])?;
    let second = CommitSha::parse(&git(&upstream, &["rev-parse", "HEAD"])?)?;

    let observed = observe_main(&local)?;
    assert_eq!(
        synchronize_main(&local, &observed)?,
        instrukt_runner::sources::MainSyncOutcome::Advanced {
            previous: first,
            head: second,
        }
    );
    assert_eq!(
        synchronize_main(&local, &observed)?,
        instrukt_runner::sources::MainSyncOutcome::UpToDate
    );
    Ok(())
}

#[test]
fn observe_main_gated_defects_on_missing_remote_canonical_branch_and_allows_no_remote()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
    let root = dir.path();
    let local = root.join("local");
    instrukt_core::fsx::create_dir_all(&local)?;
    git(&local, &["init", "--initial-branch=main"])?;
    git(&local, &["commit", "--allow-empty", "-m", "init"])?;

    let now: jiff::Timestamp = "2026-12-08T10:00:00Z".parse()?;
    let gate = instrukt_outside::Gate::new(
        std::sync::Arc::new(move || now),
        std::sync::Arc::new(std::time::Instant::now),
        instrukt_outside::Report::log(),
    );

    // Without a configured origin remote, observation succeeds with no remote main.
    let no_remote = observe_main_gated(&local, &gate);
    assert!(
        matches!(
            no_remote,
            MainObserveOutcome::Observed(ref obs) if obs.remote_main.is_none() && obs.candidate.is_none()
        ),
        "expected Observed(None) without origin remote, got: {no_remote:?}"
    );

    // With a configured origin remote whose canonical branch is absent, observation defects.
    git(
        root,
        &["init", "--bare", "--initial-branch=main", "origin.git"],
    )?;
    let origin = root.join("origin.git");
    git(
        &local,
        &[
            "remote",
            "add",
            "origin",
            origin.to_str().ok_or("utf8 origin path")?,
        ],
    )?;
    let missing_branch = observe_main_gated(&local, &gate);
    assert!(
        matches!(missing_branch, MainObserveOutcome::Defect(_)),
        "expected Defect when configured origin lacks canonical branch, got: {missing_branch:?}"
    );
    Ok(())
}

#[test]
fn cached_candidate_checks_requires_complete_status_check_rules_and_producer_pages()
-> Result<(), Box<dyn std::error::Error>> {
    use instrukt_runner::ci::{CandidateRequirements, CiState, cached_candidate_checks};
    use instrukt_runner::validators::{CachedValidator, RequestValidators};
    use std::collections::BTreeMap;

    let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(dir.path().to_path_buf());
    let state = RunnerState::new(&home);
    let validators = RequestValidators::new(state.clone());
    let project = ProjectSlug::parse("demo")?;
    let api = "https://api.github.test";
    let repo = "acme/demo";
    let sha = CommitSha::parse(&"c".repeat(40))?;
    let base = format!("{api}/repos/{repo}/commits/{sha}");
    let cached = |body: String| {
        Some(CachedValidator {
            etag: "\"e\"".into(),
            body,
        })
    };

    // 1. Pre-upgrade combined-status-only cache cannot establish candidate eligibility.
    validators.save(
        &project,
        &BTreeMap::from([
            (
                format!("{base}/status"),
                cached(
                    r#"{"state":"success","statuses":[{"state":"success","context":"ci/bot"}]}"#
                        .into(),
                ),
            ),
            (
                format!("{base}/check-runs"),
                cached(r#"{"total_count":0,"check_runs":[]}"#.into()),
            ),
        ]),
    )?;
    assert_eq!(
        cached_candidate_checks(&state, &project, api, repo, &sha, "release/1.0", None)?,
        None
    );

    // 2. Full candidate statuses + 2-page check-runs + branch + full rules page 1 without page 2
    //    must fail closed as Unavailable.
    let page1_runs: Vec<serde_json::Value> = (1..=30)
        .map(|id| {
            serde_json::json!({
                "id": id, "name": format!("other-{id}"), "status": "completed", "conclusion": "success"
            })
        })
        .collect();
    let page1_rules: Vec<serde_json::Value> = (0..100)
        .map(|_| serde_json::json!({"type": "deletion"}))
        .collect();
    let rules_p1 = format!("{api}/repos/{repo}/rules/branches/release%2F1.0?per_page=100&page=1");
    let rules_p2 = format!("{api}/repos/{repo}/rules/branches/release%2F1.0?per_page=100&page=2");
    let app_url = format!("{api}/apps/ci-bot");

    validators.save(
        &project,
        &BTreeMap::from([
            (
                format!("{base}/statuses?per_page=100&page=1"),
                cached(
                    serde_json::json!([{
                        "state": "success",
                        "context": "ci/bot-status",
                        "creator": {"id": 77, "node_id": "BOT_77", "login": "ci-bot[bot]", "type": "Bot"}
                    }])
                    .to_string(),
                ),
            ),
            (
                format!("{base}/check-runs"),
                cached(
                    serde_json::json!({"total_count": 31, "check_runs": page1_runs}).to_string(),
                ),
            ),
            (
                format!("{base}/check-runs?page=2"),
                cached(
                    serde_json::json!({
                        "total_count": 31,
                        "check_runs": [{
                            "id": 31,
                            "name": "later-page-check",
                            "status": "completed",
                            "conclusion": "success",
                            "app": {"id": 15368}
                        }]
                    })
                    .to_string(),
                ),
            ),
            (
                format!("{api}/repos/{repo}/branches/release%2F1.0"),
                cached(
                    serde_json::json!({
                        "protected": true,
                        "protection": {
                            "enabled": true,
                            "required_status_checks": {
                                "enforcement_level": "everyone",
                                "contexts": ["later-page-check"],
                                "checks": [{"context": "later-page-check", "app_id": 15368}]
                            }
                        }
                    })
                    .to_string(),
                ),
            ),
            (rules_p1, cached(serde_json::Value::Array(page1_rules).to_string())),
        ]),
    )?;
    let missing_rules_p2 =
        cached_candidate_checks(&state, &project, api, repo, &sha, "release/1.0", None)?
            .ok_or("commit pages exist")?;
    assert_eq!(missing_rules_p2.checks.state, CiState::Green);
    assert_eq!(
        missing_rules_p2.requirements,
        CandidateRequirements::Unavailable,
        "missing second rules page must fail closed"
    );

    // 3. Adding rules page 2 with a pinned status requirement without cached App identity
    //    remains Unavailable.
    validators.save(
        &project,
        &BTreeMap::from([(
            rules_p2,
            cached(
                serde_json::json!([{
                    "type": "required_status_checks",
                    "parameters": {
                        "required_status_checks": [
                            {"context": "ci/bot-status", "integration_id": 42}
                        ]
                    }
                }])
                .to_string(),
            ),
        )]),
    )?;
    let missing_app =
        cached_candidate_checks(&state, &project, api, repo, &sha, "release/1.0", None)?
            .ok_or("commit pages exist")?;
    assert_eq!(missing_app.requirements, CandidateRequirements::Unavailable);

    // 4. Adding matching cached App identity satisfies both the later-page run and pinned status.
    validators.save(
        &project,
        &BTreeMap::from([(
            app_url.clone(),
            cached(serde_json::json!({"id": 42, "slug": "ci-bot"}).to_string()),
        )]),
    )?;
    let complete = cached_candidate_checks(&state, &project, api, repo, &sha, "release/1.0", None)?
        .ok_or("commit pages exist")?;
    assert_eq!(complete.requirements, CandidateRequirements::Satisfied);

    // 5. Removing cached App identity immediately prevents positive reevaluation.
    validators.delete(&project, &app_url)?;
    let invalidated =
        cached_candidate_checks(&state, &project, api, repo, &sha, "release/1.0", None)?
            .ok_or("commit pages exist")?;
    assert_eq!(invalidated.requirements, CandidateRequirements::Unavailable);
    Ok(())
}
