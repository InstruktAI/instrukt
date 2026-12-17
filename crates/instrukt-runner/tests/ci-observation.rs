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

struct CachedCandidateFixture {
    _dir: tempfile::TempDir,
    state: RunnerState,
    validators: instrukt_runner::validators::RequestValidators,
    project: ProjectSlug,
    sha: CommitSha,
}

impl CachedCandidateFixture {
    const API: &'static str = "https://api.github.test";
    const REPO: &'static str = "acme/demo";
    const BRANCH: &'static str = "release/1.0";

    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        let state = RunnerState::new(&home);
        let validators = instrukt_runner::validators::RequestValidators::new(state.clone());
        Ok(Self {
            _dir: dir,
            state,
            validators,
            project: ProjectSlug::parse("demo")?,
            sha: CommitSha::parse(&"c".repeat(40))?,
        })
    }

    fn base(&self) -> String {
        format!("{}/repos/{}/commits/{}", Self::API, Self::REPO, self.sha)
    }

    fn cached(body: String) -> Option<instrukt_runner::validators::CachedValidator> {
        Some(instrukt_runner::validators::CachedValidator {
            etag: "\"e\"".into(),
            body,
        })
    }

    fn seed_commit_and_rules_page1(&self) -> Result<(), Box<dyn std::error::Error>> {
        use std::collections::BTreeMap;

        let base = self.base();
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
        let rules_p1 = format!(
            "{}/repos/{}/rules/branches/release%2F1.0?per_page=100&page=1",
            Self::API,
            Self::REPO
        );
        self.validators.save(
            &self.project,
            &BTreeMap::from([
                (
                    format!("{base}/statuses?per_page=100&page=1"),
                    Self::cached(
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
                    Self::cached(
                        serde_json::json!({"total_count": 31, "check_runs": page1_runs})
                            .to_string(),
                    ),
                ),
                (
                    format!("{base}/check-runs?page=2"),
                    Self::cached(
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
                    format!(
                        "{}/repos/{}/branches/release%2F1.0",
                        Self::API,
                        Self::REPO
                    ),
                    Self::cached(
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
                (
                    rules_p1,
                    Self::cached(serde_json::Value::Array(page1_rules).to_string()),
                ),
            ]),
        )?;
        Ok(())
    }

    fn seed_rules_page2(&self) -> Result<(), Box<dyn std::error::Error>> {
        use std::collections::BTreeMap;

        let rules_p2 = format!(
            "{}/repos/{}/rules/branches/release%2F1.0?per_page=100&page=2",
            Self::API,
            Self::REPO
        );
        self.validators.save(
            &self.project,
            &BTreeMap::from([(
                rules_p2,
                Self::cached(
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
        Ok(())
    }

    fn seed_app_record(&self) -> Result<(), Box<dyn std::error::Error>> {
        use std::collections::BTreeMap;

        self.validators.save(
            &self.project,
            &BTreeMap::from([(
                format!("{}/apps/ci-bot", Self::API),
                Self::cached(serde_json::json!({"id": 42, "slug": "ci-bot"}).to_string()),
            )]),
        )?;
        Ok(())
    }

    fn read(
        &self,
    ) -> Result<Option<instrukt_runner::ci::CandidateChecks>, instrukt_runner::ci::CiError> {
        instrukt_runner::ci::cached_candidate_checks(
            &self.state,
            &self.project,
            Self::API,
            Self::REPO,
            &self.sha,
            Self::BRANCH,
            None,
        )
    }
}

#[test]
fn cached_candidate_checks_returns_none_for_combined_status_only_cache()
-> Result<(), Box<dyn std::error::Error>> {
    use std::collections::BTreeMap;

    let fixture = CachedCandidateFixture::new()?;
    let base = fixture.base();
    fixture.validators.save(
        &fixture.project,
        &BTreeMap::from([
            (
                format!("{base}/status"),
                CachedCandidateFixture::cached(
                    r#"{"state":"success","statuses":[{"state":"success","context":"ci/bot"}]}"#
                        .into(),
                ),
            ),
            (
                format!("{base}/check-runs"),
                CachedCandidateFixture::cached(r#"{"total_count":0,"check_runs":[]}"#.into()),
            ),
        ]),
    )?;
    assert_eq!(fixture.read()?, None);
    Ok(())
}

#[test]
fn cached_candidate_checks_fails_closed_when_second_rules_page_is_missing()
-> Result<(), Box<dyn std::error::Error>> {
    use instrukt_runner::ci::{CandidateRequirements, CiState};

    let fixture = CachedCandidateFixture::new()?;
    fixture.seed_commit_and_rules_page1()?;
    let missing_rules_p2 = fixture.read()?.ok_or("commit pages exist")?;
    assert_eq!(missing_rules_p2.checks.state, CiState::Green);
    assert_eq!(
        missing_rules_p2.requirements,
        CandidateRequirements::Unavailable,
        "missing second rules page must fail closed"
    );
    Ok(())
}

#[test]
fn cached_candidate_checks_fails_closed_when_pinned_app_record_is_missing()
-> Result<(), Box<dyn std::error::Error>> {
    use instrukt_runner::ci::CandidateRequirements;

    let fixture = CachedCandidateFixture::new()?;
    fixture.seed_commit_and_rules_page1()?;
    fixture.seed_rules_page2()?;
    let missing_app = fixture.read()?.ok_or("commit pages exist")?;
    assert_eq!(missing_app.requirements, CandidateRequirements::Unavailable);
    Ok(())
}

#[test]
fn cached_candidate_checks_satisfies_when_commit_rules_and_app_pages_are_complete()
-> Result<(), Box<dyn std::error::Error>> {
    use instrukt_runner::ci::{CandidateRequirements, CiState};

    let fixture = CachedCandidateFixture::new()?;
    fixture.seed_commit_and_rules_page1()?;
    fixture.seed_rules_page2()?;
    fixture.seed_app_record()?;
    let complete = fixture.read()?.ok_or("commit pages exist")?;
    assert_eq!(complete.checks.state, CiState::Green);
    assert_eq!(complete.requirements, CandidateRequirements::Satisfied);
    Ok(())
}

#[test]
fn contribution_bar_separation_preserves_ci_no_ci_namesakes_and_unresolved_hold()
-> Result<(), Box<dyn std::error::Error>> {
    use std::collections::BTreeMap;

    use instrukt_runner::ci::{
        CachedCheckFilter, CandidateRequirements, CiState, ContributionBarIdentity,
        ContributionBarState, ReviewGate, cached_candidate_checks_filtered, candidate_result,
    };
    use instrukt_runner::contributions::CONTRIBUTION_BAR_CHECK_NAME;

    let project_app = ContributionBarIdentity { app_id: 1 };
    let filter = CachedCheckFilter {
        reviewer: None,
        contribution_bar: Some(project_app),
    };

    // 1. Bar-only neutral from verified project App: supplies NO CI (`NothingReported`),
    //    delegates ONLY the project-App-pinned bar requirement -> `NoCi` on clean main.
    let fx = CachedCandidateFixture::new()?;
    let base = fx.base();
    fx.validators.save(
        &fx.project,
        &BTreeMap::from([
            (
                format!("{base}/statuses?per_page=100&page=1"),
                CachedCandidateFixture::cached("[]".into()),
            ),
            (
                format!("{base}/check-runs"),
                CachedCandidateFixture::cached(
                    serde_json::json!({
                        "total_count": 1,
                        "check_runs": [{
                            "id": 100,
                            "name": CONTRIBUTION_BAR_CHECK_NAME,
                            "status": "completed",
                            "conclusion": "neutral",
                            "app": {"id": 1}
                        }]
                    })
                    .to_string(),
                ),
            ),
            (
                format!(
                    "{}/repos/{}/branches/release%2F1.0",
                    CachedCandidateFixture::API,
                    CachedCandidateFixture::REPO
                ),
                CachedCandidateFixture::cached(
                    serde_json::json!({
                        "protected": true,
                        "protection": {
                            "enabled": true,
                            "required_status_checks": {
                                "enforcement_level": "everyone",
                                "contexts": [],
                                "checks": [{"context": CONTRIBUTION_BAR_CHECK_NAME, "app_id": 1}]
                            }
                        }
                    })
                    .to_string(),
                ),
            ),
            (
                format!(
                    "{}/repos/{}/rules/branches/release%2F1.0?per_page=100&page=1",
                    CachedCandidateFixture::API,
                    CachedCandidateFixture::REPO
                ),
                CachedCandidateFixture::cached("[]".into()),
            ),
        ]),
    )?;
    let bar_only = cached_candidate_checks_filtered(
        &fx.state,
        &fx.project,
        CachedCandidateFixture::API,
        CachedCandidateFixture::REPO,
        &fx.sha,
        CachedCandidateFixture::BRANCH,
        filter,
    )?
    .ok_or("bar-only cache")?;
    assert_eq!(bar_only.checks.state, CiState::NothingReported);
    assert_eq!(
        bar_only.checks.bar_state,
        Some(ContributionBarState::Satisfied)
    );
    assert_eq!(bar_only.requirements, CandidateRequirements::NoneRequired);
    let gate = ReviewGate {
        contribution_bar_required: true,
        contribution_bar_state: bar_only.checks.bar_state,
        ..ReviewGate::default()
    };
    assert_eq!(
        candidate_result(
            bar_only.checks.state,
            Some(CiState::NothingReported),
            Some(&gate),
            bar_only.requirements,
        ),
        Some(CiResult::NoCi)
    );

    // 2. Genuine CI failure still reports Red/Failure even when project-App bar is pending.
    fx.validators.save(
        &fx.project,
        &BTreeMap::from([(
            format!("{base}/check-runs"),
            CachedCandidateFixture::cached(
                serde_json::json!({
                    "total_count": 2,
                    "check_runs": [
                        {
                            "id": 101,
                            "name": CONTRIBUTION_BAR_CHECK_NAME,
                            "status": "in_progress",
                            "conclusion": null,
                            "app": {"id": 1}
                        },
                        {
                            "id": 102,
                            "name": "ci/unit-tests",
                            "status": "completed",
                            "conclusion": "failure",
                            "app": {"id": 999}
                        }
                    ]
                })
                .to_string(),
            ),
        )]),
    )?;
    let genuine_red = cached_candidate_checks_filtered(
        &fx.state,
        &fx.project,
        CachedCandidateFixture::API,
        CachedCandidateFixture::REPO,
        &fx.sha,
        CachedCandidateFixture::BRANCH,
        filter,
    )?
    .ok_or("red cache")?;
    assert_eq!(genuine_red.checks.state, CiState::Red);
    assert_eq!(
        genuine_red.checks.bar_state,
        Some(ContributionBarState::Pending)
    );
    assert_eq!(genuine_red.checks.failed_checks.len(), 1);
    assert_eq!(genuine_red.checks.failed_checks[0].name, "ci/unit-tests");
    let pending_bar_gate = ReviewGate {
        contribution_bar_required: true,
        contribution_bar_state: genuine_red.checks.bar_state,
        ..ReviewGate::default()
    };
    assert_eq!(
        candidate_result(
            genuine_red.checks.state,
            Some(CiState::Green),
            Some(&pending_bar_gate),
            genuine_red.requirements,
        ),
        Some(CiResult::Failure)
    );

    // 3. Same-name check run from a DIFFERENT App is NOT separated (stays normal CI)
    //    and does NOT satisfy project-App bar_state (holds green candidate).
    // 4. Unrelated context from the SAME project App is NOT separated (stays normal CI).
    fx.validators.save(
        &fx.project,
        &BTreeMap::from([
            (
                format!("{base}/check-runs"),
                CachedCandidateFixture::cached(
                    serde_json::json!({
                        "total_count": 2,
                        "check_runs": [
                            {
                                "id": 201,
                                "name": CONTRIBUTION_BAR_CHECK_NAME,
                                "status": "completed",
                                "conclusion": "success",
                                "app": {"id": 555}
                            },
                            {
                                "id": 202,
                                "name": "project-lint",
                                "status": "completed",
                                "conclusion": "success",
                                "app": {"id": 1}
                            }
                        ]
                    })
                    .to_string(),
                ),
            ),
            (
                format!(
                    "{}/repos/{}/branches/release%2F1.0",
                    CachedCandidateFixture::API,
                    CachedCandidateFixture::REPO
                ),
                CachedCandidateFixture::cached(
                    serde_json::json!({
                        "protected": true,
                        "protection": {
                            "enabled": true,
                            "required_status_checks": {
                                "enforcement_level": "everyone",
                                "contexts": [],
                                "checks": [
                                    {"context": CONTRIBUTION_BAR_CHECK_NAME, "app_id": 555},
                                    {"context": "project-lint", "app_id": 1},
                                    {"context": CONTRIBUTION_BAR_CHECK_NAME, "app_id": 1}
                                ]
                            }
                        }
                    })
                    .to_string(),
                ),
            ),
        ]),
    )?;
    let namesake_and_unrelated = cached_candidate_checks_filtered(
        &fx.state,
        &fx.project,
        CachedCandidateFixture::API,
        CachedCandidateFixture::REPO,
        &fx.sha,
        CachedCandidateFixture::BRANCH,
        filter,
    )?
    .ok_or("namesake cache")?;
    assert_eq!(namesake_and_unrelated.checks.state, CiState::Green);
    assert_eq!(namesake_and_unrelated.checks.bar_state, None);
    assert_eq!(
        namesake_and_unrelated.requirements,
        CandidateRequirements::Satisfied,
        "other-App namesake and same-App unrelated context stay normal CI requirements"
    );
    // 5. Unresolved bar on a green candidate holds promotion (`None`) until project App reports.
    let unresolved_gate = ReviewGate {
        contribution_bar_required: true,
        contribution_bar_state: None,
        ..ReviewGate::default()
    };
    assert_eq!(
        candidate_result(
            namesake_and_unrelated.checks.state,
            Some(CiState::Green),
            Some(&unresolved_gate),
            namesake_and_unrelated.requirements,
        ),
        None
    );
    let satisfied_gate = ReviewGate {
        contribution_bar_required: true,
        contribution_bar_state: Some(ContributionBarState::Satisfied),
        ..ReviewGate::default()
    };
    assert_eq!(
        candidate_result(
            namesake_and_unrelated.checks.state,
            Some(CiState::Green),
            Some(&satisfied_gate),
            namesake_and_unrelated.requirements,
        ),
        Some(CiResult::Success)
    );
    Ok(())
}
