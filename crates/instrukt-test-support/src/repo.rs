//! Disposable Git repositories and isolated Git invocations for workspace tests.

use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use instrukt_core::fsx;
use instrukt_core::git::{GitError, strip_repository_env};
use instrukt_core::process;
use tempfile::TempDir;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);
const FIXTURE_NAME: &str = "Fixture";
const FIXTURE_EMAIL: &str = "fixture@example.invalid";

/// A temporary Git repository initialized on `main`, removed on drop.
pub struct TestRepo {
    dir: TempDir,
}

impl TestRepo {
    /// Creates a new disposable Git repository on branch `main`.
    pub fn new() -> Result<Self, GitError> {
        let dir = temp_dir()?;
        git(dir.path(), ["init", "--quiet", "--initial-branch=main"])?;
        Ok(Self { dir })
    }

    /// The repository's root directory.
    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Stages the repository tree, commits (allowing an empty commit), and
    /// returns the resulting `HEAD` SHA.
    pub fn commit(&self, message: &str) -> Result<String, GitError> {
        self.git(["add", "--all"])?;
        self.git(["commit", "--quiet", "--allow-empty", "-m", message])?;
        self.git(["rev-parse", "HEAD"])
    }

    /// Runs an isolated fixture Git command in this repository.
    pub fn git<I, S>(&self, args: I) -> Result<String, GitError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        git(self.path(), args)
    }
}

/// Runs `git <args>` in `dir` with repository variables stripped, user/system
/// Git configuration and templates excluded, signing and incidental hooks
/// disabled, and a synthetic fixture commit identity supplied.
pub fn git<I, S>(dir: &Path, args: I) -> Result<String, GitError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let args: Vec<OsString> = args.into_iter().map(|a| a.as_ref().to_owned()).collect();
    let args_text = format_args(&args);
    let mut command = protected_git();
    command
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
    run_checked(&mut command, dir, args_text)
}

/// Clones `source` into `destination` in a clean machine environment free of
/// Instrukt (minimal system `PATH`, empty global config, disabled system
/// config, and inherited `HOME`), preserving the standalone checkout check.
pub fn clean_clone(source: &Path, destination: &Path) -> Result<(), GitError> {
    let empty_home = temp_dir()?;
    let args = [
        OsString::from("clone"),
        OsString::from("--quiet"),
        source.as_os_str().to_owned(),
        destination.as_os_str().to_owned(),
    ];
    let args_text = format_args(&args);
    let mut command = protected_git();
    command
        .args(&args)
        .env_clear()
        .env("GIT_CONFIG_GLOBAL", empty_home.path().join(".gitconfig"))
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1");
    if let Some(home) = std::env::var_os("HOME") {
        command.env("HOME", home);
    }
    run_checked(&mut command, destination, args_text)?;
    Ok(())
}

/// Builds `git` immediately protected by [`strip_repository_env`].
///
/// `instrukt_core::git::run` strips repository variables but intentionally
/// inherits the user's Git identity and configuration and keeps its command
/// builder private; fixture operations need per-child isolation without adding
/// test-only configuration knobs to production Git.
fn protected_git() -> Command {
    let mut command = Command::new("git");
    strip_repository_env(&mut command);
    command
}

fn temp_dir() -> Result<TempDir, GitError> {
    fsx::temp_dir(&tempfile::Builder::new()).map_err(|error| GitError::Spawn {
        dir: std::env::temp_dir(),
        source: std::io::Error::new(
            error.kind(),
            format!("create temporary git fixture directory: {error}"),
        ),
    })
}

fn format_args(args: &[OsString]) -> String {
    args.iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

fn run_checked(command: &mut Command, dir: &Path, args_text: String) -> Result<String, GitError> {
    let output =
        process::output(command, None, COMMAND_TIMEOUT).map_err(|error| GitError::Spawn {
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
