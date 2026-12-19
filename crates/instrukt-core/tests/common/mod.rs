//! Isolated Git fixture helper for `instrukt-core` integration tests.
//!
//! `instrukt-core` cannot depend on `instrukt-test-support` (which depends on
//! `instrukt-core`), so integration tests in this crate isolate disposable
//! repositories here without widening `instrukt_core::git`'s production API.

use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use instrukt_core::git::{GitError, strip_repository_env};
use instrukt_core::process;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);
const FIXTURE_NAME: &str = "Fixture";
const FIXTURE_EMAIL: &str = "fixture@example.invalid";

/// Runs `git <args>` in `dir` with repository variables stripped, user/system
/// Git configuration and templates excluded, signing and incidental hooks
/// disabled, and a synthetic fixture commit identity supplied.
pub fn git<I, S>(dir: &Path, args: I) -> Result<String, GitError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let args: Vec<OsString> = args.into_iter().map(|a| a.as_ref().to_owned()).collect();
    let args_text = args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    let mut command = Command::new("git");
    strip_repository_env(&mut command)
        .current_dir(dir)
        .env_remove("GIT_CONFIG_SYSTEM")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TEMPLATE_DIR", "")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", FIXTURE_NAME)
        .env("GIT_AUTHOR_EMAIL", FIXTURE_EMAIL)
        .env("GIT_COMMITTER_NAME", FIXTURE_NAME)
        .env("GIT_COMMITTER_EMAIL", FIXTURE_EMAIL)
        .args([
            "-c",
            &format!("user.name={FIXTURE_NAME}"),
            "-c",
            &format!("user.email={FIXTURE_EMAIL}"),
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "tag.gpgsign=false",
            "-c",
            "init.templateDir=",
            "-c",
            "maintenance.auto=false",
            "-c",
            "gc.auto=0",
        ])
        .args(&args);
    let output =
        process::output(&mut command, None, COMMAND_TIMEOUT).map_err(|error| GitError::Spawn {
            dir: dir.to_path_buf(),
            source: std::io::Error::other(error),
        })?;
    if !output.status.success() {
        return Err(GitError::Failed {
            dir: dir.to_path_buf(),
            args: args_text,
            status: output.status.to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        });
    }
    let text = String::from_utf8(output.stdout).map_err(|_| GitError::NotUtf8 {
        dir: dir.to_path_buf(),
        args: args_text,
    })?;
    Ok(text.trim_end_matches(['\r', '\n']).to_owned())
}
