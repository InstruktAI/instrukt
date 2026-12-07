//! Focused checks for the Git source and persistent CI event log.
use std::path::Path;
use std::process::Command;

use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_runner::event_log::DbEventLog;
use instrukt_runner::events::{AppendOutcome, Event};
use instrukt_runner::sources::observe_main;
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
