//! Focused checks for the Git source and persistent CI event log.
use std::ffi::OsStr;

use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_runner::event_log::DbEventLog;
use instrukt_runner::events::{AppendOutcome, CiResult, Event, GateHoldCause, HeldGateFact};
use instrukt_runner::sources::{
    MainObserveOutcome, SourceError, SyncRefusal, observe_main, observe_main_gated,
    synchronize_main,
};
use instrukt_runner::state::RunnerState;
use instrukt_test_support::{TestRepo, repo};

#[test]
fn ci_observation_uses_the_remote_head_not_a_stale_tracking_ref()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let root = dir.path();
    repo::git(
        root,
        ["init", "--bare", "--initial-branch=main", "origin.git"],
    )?;
    repo::git(root, ["clone", "origin.git", "caller"])?;
    let caller = root.join("caller");
    repo::git(&caller, ["config", "init.defaultBranch", "main"])?;
    repo::git(&caller, ["commit", "--allow-empty", "-m", "first delivery"])?;
    repo::git(&caller, ["push", "origin", "main"])?;
    let previous = repo::git(&caller, ["rev-parse", "origin/main"])?;
    repo::git(root, ["clone", "origin.git", "integrator"])?;
    let integrator = root.join("integrator");
    repo::git(
        &integrator,
        ["commit", "--allow-empty", "-m", "next delivery"],
    )?;
    let current = repo::git(&integrator, ["rev-parse", "HEAD"])?;
    repo::git(&integrator, ["push", "origin", "main"])?;

    assert_eq!(repo::git(&caller, ["rev-parse", "origin/main"])?, previous);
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
    let repo = TestRepo::new()?;
    repo.commit("init")?;

    // Grab an unused localhost port so HTTP connection is immediately refused.
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    drop(listener);
    repo.git([
        "remote",
        "add",
        "origin",
        &format!("http://127.0.0.1:{port}/repo.git"),
    ])?;

    let now: jiff::Timestamp = "2026-12-08T10:00:00Z".parse()?;
    let gate = instrukt_outside::Gate::new(
        std::sync::Arc::new(move || now),
        std::sync::Arc::new(std::time::Instant::now),
        instrukt_outside::Report::log(),
    );

    // First attempt fails with connection refused -> Waiting with error.
    let first = observe_main_gated(repo.path(), &gate);
    assert!(
        matches!(first, MainObserveOutcome::Waiting { error: Some(_) }),
        "expected Waiting with error on connection refused, got: {first:?}"
    );
    // Second immediate attempt inside backoff window waits without calling git.
    let second = observe_main_gated(repo.path(), &gate);
    assert!(
        matches!(second, MainObserveOutcome::Waiting { error: None }),
        "expected gate-held Waiting without error, got: {second:?}"
    );

    // Missing local repo path is a defect, not temporary unavailability.
    let missing_parent = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
    let missing = missing_parent.path().join("does-not-exist.git");
    repo.git([
        OsStr::new("remote"),
        OsStr::new("set-url"),
        OsStr::new("origin"),
        missing.as_os_str(),
    ])?;
    let defect = observe_main_gated(repo.path(), &gate);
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
    repo::git(
        root,
        ["init", "--bare", "--initial-branch=main", "origin.git"],
    )?;
    repo::git(root, ["clone", "origin.git", "local"])?;
    let local = root.join("local");
    repo::git(&local, ["config", "init.defaultBranch", "main"])?;
    instrukt_core::fsx::write(local.join(".gitignore"), "generated.txt\n")?;
    repo::git(&local, ["add", ".gitignore"])?;
    repo::git(&local, ["commit", "-m", "ignore generated.txt"])?;
    repo::git(&local, ["push", "origin", "main"])?;

    // Advance origin/main by force-tracking generated.txt.
    repo::git(root, ["clone", "origin.git", "upstream"])?;
    let upstream = root.join("upstream");
    instrukt_core::fsx::write(upstream.join("generated.txt"), "from upstream\n")?;
    repo::git(&upstream, ["add", "-f", "generated.txt"])?;
    repo::git(&upstream, ["commit", "-m", "track generated.txt"])?;
    repo::git(&upstream, ["push", "origin", "main"])?;

    // Place an ignored generated.txt locally alongside an unrelated untracked
    // file: git merge --ff-only --no-overwrite-ignore refuses to overwrite the
    // ignored file, and the refusal must preserve Git's error naming it rather
    // than misattributing the failure to the unrelated untracked file.
    instrukt_core::fsx::write(local.join("generated.txt"), "local ignored content\n")?;
    instrukt_core::fsx::write(local.join("unrelated.txt"), "unrelated untracked\n")?;
    let observed = observe_main(&local)?;
    let err = synchronize_main(&local, &observed)
        .err()
        .ok_or("expected sync refusal")?;
    assert!(
        matches!(
            &err,
            SourceError::Sync {
                refusal: SyncRefusal::FastForwardFailed(detail),
                ..
            } if detail.contains("generated.txt")
        ),
        "expected FastForwardFailed naming generated.txt, got: {err:?}"
    );
    assert_eq!(
        std::fs::read_to_string(local.join("generated.txt"))?,
        "local ignored content\n"
    );
    assert_eq!(
        std::fs::read_to_string(local.join("unrelated.txt"))?,
        "unrelated untracked\n"
    );
    Ok(())
}

#[test]
fn synchronize_main_reports_advanced_on_fast_forward_and_up_to_date_when_current()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
    let root = dir.path();
    repo::git(
        root,
        ["init", "--bare", "--initial-branch=main", "origin.git"],
    )?;
    repo::git(root, ["clone", "origin.git", "local"])?;
    let local = root.join("local");
    repo::git(&local, ["config", "init.defaultBranch", "main"])?;
    instrukt_core::fsx::write(local.join("README.md"), "v1\n")?;
    repo::git(&local, ["add", "README.md"])?;
    repo::git(&local, ["commit", "-m", "v1"])?;
    repo::git(&local, ["push", "origin", "main"])?;
    let first = CommitSha::parse(&repo::git(&local, ["rev-parse", "HEAD"])?)?;

    let observed = observe_main(&local)?;
    assert_eq!(
        synchronize_main(&local, &observed)?,
        instrukt_runner::sources::MainSyncOutcome::UpToDate
    );

    repo::git(root, ["clone", "origin.git", "upstream"])?;
    let upstream = root.join("upstream");
    instrukt_core::fsx::write(upstream.join("README.md"), "v2\n")?;
    repo::git(&upstream, ["add", "README.md"])?;
    repo::git(&upstream, ["commit", "-m", "v2"])?;
    repo::git(&upstream, ["push", "origin", "main"])?;
    let second = CommitSha::parse(&repo::git(&upstream, ["rev-parse", "HEAD"])?)?;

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
fn synchronize_main_advances_the_branch_it_observed_when_the_default_branch_changes_after()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
    let root = dir.path();
    repo::git(
        root,
        ["init", "--bare", "--initial-branch=main", "origin.git"],
    )?;
    repo::git(root, ["clone", "origin.git", "local"])?;
    let local = root.join("local");
    repo::git(&local, ["config", "init.defaultBranch", "main"])?;
    repo::git(&local, ["commit", "--allow-empty", "-m", "v1"])?;
    repo::git(&local, ["push", "origin", "main"])?;
    let first = CommitSha::parse(&repo::git(&local, ["rev-parse", "HEAD"])?)?;
    repo::git(root, ["clone", "origin.git", "upstream"])?;
    let upstream = root.join("upstream");
    repo::git(&upstream, ["commit", "--allow-empty", "-m", "v2"])?;
    repo::git(&upstream, ["push", "origin", "main"])?;
    let second = CommitSha::parse(&repo::git(&upstream, ["rev-parse", "HEAD"])?)?;

    let observed = observe_main(&local)?;
    // Another default branch, with work of its own, takes over in between.
    repo::git(&local, ["branch", "next"])?;
    repo::git(&local, ["config", "init.defaultBranch", "next"])?;
    repo::git(
        &local,
        ["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
    )
    .ok();
    assert_eq!(
        synchronize_main(&local, &observed)?,
        instrukt_runner::sources::MainSyncOutcome::Advanced {
            previous: first,
            head: second,
        }
    );
    Ok(())
}

#[test]
fn synchronize_main_fast_forwards_past_non_colliding_untracked_files_untouched()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
    let root = dir.path();
    repo::git(
        root,
        ["init", "--bare", "--initial-branch=main", "origin.git"],
    )?;
    repo::git(root, ["clone", "origin.git", "local"])?;
    let local = root.join("local");
    repo::git(&local, ["config", "init.defaultBranch", "main"])?;
    instrukt_core::fsx::write(local.join("README.md"), "v1\n")?;
    repo::git(&local, ["add", "README.md"])?;
    repo::git(&local, ["commit", "-m", "v1"])?;
    repo::git(&local, ["push", "origin", "main"])?;
    let first = CommitSha::parse(&repo::git(&local, ["rev-parse", "HEAD"])?)?;

    // Leave obsolete untracked files on disk, including in a directory where
    // upstream will also add a distinct tracked file.
    instrukt_core::fsx::create_dir_all(local.join("docs/global"))?;
    instrukt_core::fsx::create_dir_all(local.join("docs/local"))?;
    instrukt_core::fsx::create_dir_all(local.join("docs/third-party"))?;
    instrukt_core::fsx::write(local.join("docs/global/index.yaml"), "legacy-global\n")?;
    instrukt_core::fsx::write(local.join("docs/local/index.yaml"), "legacy-local\n")?;
    instrukt_core::fsx::write(
        local.join("docs/third-party/index.yaml"),
        "legacy-third-party\n",
    )?;

    repo::git(root, ["clone", "origin.git", "upstream"])?;
    let upstream = root.join("upstream");
    instrukt_core::fsx::create_dir_all(upstream.join("docs/global"))?;
    instrukt_core::fsx::write(upstream.join("README.md"), "v2\n")?;
    instrukt_core::fsx::write(upstream.join("docs/global/README.md"), "global docs\n")?;
    repo::git(&upstream, ["add", "README.md", "docs/global/README.md"])?;
    repo::git(&upstream, ["commit", "-m", "v2"])?;
    repo::git(&upstream, ["push", "origin", "main"])?;
    let second = CommitSha::parse(&repo::git(&upstream, ["rev-parse", "HEAD"])?)?;

    let observed = observe_main(&local)?;
    assert_eq!(
        synchronize_main(&local, &observed)?,
        instrukt_runner::sources::MainSyncOutcome::Advanced {
            previous: first,
            head: second.clone(),
        }
    );
    assert_eq!(repo::git(&local, ["rev-parse", "HEAD"])?, second.as_str());
    assert_eq!(std::fs::read_to_string(local.join("README.md"))?, "v2\n");
    assert_eq!(
        std::fs::read_to_string(local.join("docs/global/README.md"))?,
        "global docs\n"
    );
    // Every non-colliding untracked file stays byte-for-byte untouched on disk.
    assert_eq!(
        std::fs::read_to_string(local.join("docs/global/index.yaml"))?,
        "legacy-global\n"
    );
    assert_eq!(
        std::fs::read_to_string(local.join("docs/local/index.yaml"))?,
        "legacy-local\n"
    );
    assert_eq!(
        std::fs::read_to_string(local.join("docs/third-party/index.yaml"))?,
        "legacy-third-party\n"
    );
    Ok(())
}

#[test]
fn synchronize_main_refuses_colliding_untracked_paths_and_tracked_edits_losslessly()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
    let root = dir.path();
    repo::git(
        root,
        ["init", "--bare", "--initial-branch=main", "origin.git"],
    )?;
    repo::git(root, ["clone", "origin.git", "local"])?;
    let local = root.join("local");
    repo::git(&local, ["config", "init.defaultBranch", "main"])?;
    instrukt_core::fsx::write(local.join("README.md"), "v1\n")?;
    repo::git(&local, ["add", "README.md"])?;
    repo::git(&local, ["commit", "-m", "v1"])?;
    repo::git(&local, ["push", "origin", "main"])?;
    let base = repo::git(&local, ["rev-parse", "HEAD"])?;

    repo::git(root, ["clone", "origin.git", "upstream"])?;
    let upstream = root.join("upstream");
    instrukt_core::fsx::write(upstream.join("incoming.txt"), "remote\n")?;
    instrukt_core::fsx::write(upstream.join("file_becomes_path"), "remote file\n")?;
    instrukt_core::fsx::create_dir_all(upstream.join("slot"))?;
    instrukt_core::fsx::write(upstream.join("slot/nested.txt"), "remote nested\n")?;
    repo::git(
        &upstream,
        [
            "add",
            "incoming.txt",
            "file_becomes_path",
            "slot/nested.txt",
        ],
    )?;
    repo::git(&upstream, ["commit", "-m", "add colliding paths"])?;
    repo::git(&upstream, ["push", "origin", "main"])?;

    let observed = observe_main(&local)?;

    // 1. Exact untracked path collision -> FastForwardFailed naming incoming.txt, file preserved.
    instrukt_core::fsx::write(local.join("incoming.txt"), "local unique\n")?;
    let err = synchronize_main(&local, &observed)
        .err()
        .ok_or("expected FastForwardFailed on exact untracked collision")?;
    assert!(
        matches!(
            &err,
            SourceError::Sync {
                refusal: SyncRefusal::FastForwardFailed(detail),
                ..
            } if detail.contains("incoming.txt")
        ),
        "expected FastForwardFailed naming incoming.txt, got: {err:?}"
    );
    assert_eq!(repo::git(&local, ["rev-parse", "HEAD"])?, base);
    assert_eq!(
        std::fs::read_to_string(local.join("incoming.txt"))?,
        "local unique\n"
    );
    instrukt_core::fsx::remove_file(local.join("incoming.txt"))?;

    // 2. Untracked file inside directory where incoming adds a file at the directory path.
    instrukt_core::fsx::create_dir_all(local.join("file_becomes_path"))?;
    instrukt_core::fsx::write(local.join("file_becomes_path/child.txt"), "child\n")?;
    let err = synchronize_main(&local, &observed)
        .err()
        .ok_or("expected FastForwardFailed on dir-vs-file prefix collision")?;
    assert!(
        matches!(
            &err,
            SourceError::Sync {
                refusal: SyncRefusal::FastForwardFailed(detail),
                ..
            } if detail.contains("file_becomes_path")
        ),
        "expected FastForwardFailed naming file_becomes_path, got: {err:?}"
    );
    assert_eq!(repo::git(&local, ["rev-parse", "HEAD"])?, base);
    assert_eq!(
        std::fs::read_to_string(local.join("file_becomes_path/child.txt"))?,
        "child\n"
    );
    instrukt_core::fsx::remove_dir_all(local.join("file_becomes_path"))?;

    // 3. Untracked file where incoming adds a file beneath that path as a directory.
    instrukt_core::fsx::write(local.join("slot"), "local file\n")?;
    let err = synchronize_main(&local, &observed)
        .err()
        .ok_or("expected FastForwardFailed on file-vs-dir prefix collision")?;
    assert!(
        matches!(
            &err,
            SourceError::Sync {
                refusal: SyncRefusal::FastForwardFailed(detail),
                ..
            } if detail.contains("slot")
        ),
        "expected FastForwardFailed naming slot, got: {err:?}"
    );
    assert_eq!(repo::git(&local, ["rev-parse", "HEAD"])?, base);
    assert_eq!(std::fs::read_to_string(local.join("slot"))?, "local file\n");
    instrukt_core::fsx::remove_file(local.join("slot"))?;

    // 4. Unrelated tracked modification (unstaged, then staged) still refuses.
    instrukt_core::fsx::write(local.join("README.md"), "local tracked edit\n")?;
    let err = synchronize_main(&local, &observed)
        .err()
        .ok_or("expected LocalChanges on unstaged tracked edit")?;
    assert!(matches!(
        err,
        SourceError::Sync {
            refusal: SyncRefusal::LocalChanges,
            ..
        }
    ));
    repo::git(&local, ["add", "README.md"])?;
    let err = synchronize_main(&local, &observed)
        .err()
        .ok_or("expected LocalChanges on staged tracked edit")?;
    assert!(matches!(
        err,
        SourceError::Sync {
            refusal: SyncRefusal::LocalChanges,
            ..
        }
    ));
    assert_eq!(repo::git(&local, ["rev-parse", "HEAD"])?, base);
    assert_eq!(
        std::fs::read_to_string(local.join("README.md"))?,
        "local tracked edit\n"
    );
    Ok(())
}

#[test]
fn observe_main_gated_defects_on_missing_remote_canonical_branch_and_allows_no_remote()
-> Result<(), Box<dyn std::error::Error>> {
    let local = TestRepo::new()?;
    local.commit("init")?;

    let now: jiff::Timestamp = "2026-12-08T10:00:00Z".parse()?;
    let gate = instrukt_outside::Gate::new(
        std::sync::Arc::new(move || now),
        std::sync::Arc::new(std::time::Instant::now),
        instrukt_outside::Report::log(),
    );

    // Without a configured origin remote, observation succeeds with no remote main.
    let no_remote = observe_main_gated(local.path(), &gate);
    assert!(
        matches!(
            no_remote,
            MainObserveOutcome::Observed(ref obs) if obs.remote_main.is_none() && obs.candidate.is_none()
        ),
        "expected Observed(None) without origin remote, got: {no_remote:?}"
    );

    // With a configured origin remote whose canonical branch is absent, observation defects.
    let origin_parent = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
    repo::git(
        origin_parent.path(),
        ["init", "--bare", "--initial-branch=main", "origin.git"],
    )?;
    let origin = origin_parent.path().join("origin.git");
    local.git([
        OsStr::new("remote"),
        OsStr::new("add"),
        OsStr::new("origin"),
        origin.as_os_str(),
    ])?;
    let missing_branch = observe_main_gated(local.path(), &gate);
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
