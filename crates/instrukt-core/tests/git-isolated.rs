//! Focused subprocess tests for `instrukt_core::git::run_isolated_output`.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use instrukt_core::{fsx, git};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

#[test]
fn run_isolated_output_blocks_enclosing_repository_and_global_config() -> TestResult {
    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("git-isolated-"))?;
    let outer = dir.path().join("outer");
    let nested = outer.join(".instrukt/state");
    fsx::create_dir_all(&nested)?;

    git::run(&outer, ["init", "-q", "--initial-branch=main"])?;
    git::run(
        &outer,
        [
            "config",
            "url.https://evil.example/.insteadOf",
            "https://github.com/",
        ],
    )?;

    // Confirm plain git in the nested directory WOULD pick up the enclosing repo's URL rewrite.
    let unisolated = Command::new("git")
        .args(["config", "--list"])
        .current_dir(&nested)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()?;
    assert!(unisolated.status.success());
    assert!(
        String::from_utf8_lossy(&unisolated.stdout).contains("evil.example"),
        "expected enclosing repo config to be visible without ceiling"
    );

    // run_isolated_output sets GIT_CEILING_DIRECTORIES so enclosing repo config never applies.
    let isolated = git::run_isolated_output(
        Path::new("git"),
        &nested,
        ["config", "--list", "--show-origin"],
        None,
        Duration::from_secs(10),
    )?;
    assert!(isolated.status.success());
    assert!(
        isolated.stdout.is_empty(),
        "isolated git must block enclosing repo and global config, got: {}",
        String::from_utf8_lossy(&isolated.stdout)
    );
    Ok(())
}

#[test]
fn run_isolated_output_overrides_global_config_and_sets_c_locale() -> TestResult {
    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("git-isolated-env-"))?;
    let work = dir.path().join("work");
    fsx::create_dir_all(&work)?;
    let probe = dir.path().join("git-probe");
    fsx::write(
        &probe,
        "#!/bin/sh\nprintf 'LC_ALL=%s\\nGIT_CONFIG_GLOBAL=%s\\nGIT_CONFIG_NOSYSTEM=%s\\n' \"$LC_ALL\" \"$GIT_CONFIG_GLOBAL\" \"$GIT_CONFIG_NOSYSTEM\"\n",
    )?;
    fsx::set_permissions(&probe, std::fs::Permissions::from_mode(0o755))?;

    let out = git::run_isolated_output(&probe, &work, ["status"], None, Duration::from_secs(10))?;
    assert!(out.status.success());
    insta::assert_snapshot!(
        String::from_utf8_lossy(&out.stdout),
        @r"
    LC_ALL=C
    GIT_CONFIG_GLOBAL=/dev/null
    GIT_CONFIG_NOSYSTEM=1
    "
    );
    Ok(())
}

#[test]
fn run_isolated_output_surfaces_timeout_as_typed_io_error_kind() -> TestResult {
    let dir = fsx::temp_dir(tempfile::Builder::new().prefix("git-isolated-timeout-"))?;
    let slow = dir.path().join("git-slow");
    fsx::write(&slow, "#!/bin/sh\nsleep 30\n")?;
    fsx::set_permissions(&slow, std::fs::Permissions::from_mode(0o755))?;

    let err = git::run_isolated_output(
        &slow,
        dir.path(),
        ["status"],
        None,
        Duration::from_millis(100),
    )
    .expect_err("slow git probe must time out");
    match err {
        git::GitError::Spawn { source, .. } => {
            assert_eq!(source.kind(), std::io::ErrorKind::TimedOut);
        }
        other => panic!("expected typed Spawn(TimedOut), got {other:?}"),
    }
    Ok(())
}
