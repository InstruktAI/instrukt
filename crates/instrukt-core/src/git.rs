//! The `git` CLI as every context reaches it.
//!
//! instrukt talks to git only through the `git` executable (architecture
//! overview, "External surfaces"). This module runs it in a given directory
//! and returns its output; what a context asks of git stays in that context.

mod _worktrees;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub use _worktrees::{
    MoveAsideKeep, MoveRemoveOutcome, OriginBranchOutcome, Worktree, WorktreeKept,
    WorktreeMoveError, canonical_path, delete_local_branch_cas, delete_origin_branch_safe,
    move_aside_and_remove, parse_worktrees, path_exists, ref_tip, staging_path, worktree_kept,
    worktrees,
};

const COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// The variables through which git locates a repository (`git rev-parse
/// --local-env-vars`). Git exports them to hooks; every call here names its
/// directory instead, so inherited values would aim it at another
/// repository.
const REPOSITORY_ENV: [&str; 15] = [
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
];

/// A git invocation failed to start or exited non-zero.
#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("cannot run git in {dir}: {source}")]
    Spawn {
        dir: PathBuf,
        source: std::io::Error,
    },
    #[error("`git {args}` failed in {dir} ({status}): {stderr}")]
    Failed {
        dir: PathBuf,
        args: String,
        status: String,
        stderr: String,
    },
    #[error("`git {args}` printed non-UTF-8 output in {dir}")]
    NotUtf8 { dir: PathBuf, args: String },
}

/// Runs `git <args>` in `dir`; returns stdout with one trailing newline
/// removed. A non-zero exit is an error carrying stderr.
pub fn run<I, S>(dir: &Path, args: I) -> Result<String, GitError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let (args_text, output) = raw(dir, args)?;
    stdout_text(dir, args_text, output)
}

/// Each commit `revisions` select, with the sessions its `Session:` trailers
/// name.
pub fn commit_sessions(
    dir: &Path,
    revisions: &[&str],
) -> Result<Vec<(String, Vec<String>)>, GitError> {
    let mut args = vec![
        "log",
        "--format=%H%x1f%(trailers:key=Session,valueonly,separator=%x1e)%x1d",
    ];
    args.extend(revisions);
    Ok(run(dir, args)?
        .split('\u{1d}')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            let (sha, sessions) = entry.split_once('\u{1f}').unwrap_or((entry, ""));
            let sessions = sessions
                .split('\u{1e}')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            (sha.trim().to_owned(), sessions)
        })
        .collect())
}

/// Runs `git <args>` in `dir` for a command that runs the repository's
/// hooks, such as `commit`: as plain git, it waits for the hooks however
/// long they take, so no limit meant for git's own reads applies. Returns
/// stdout with one trailing newline removed; a non-zero exit is an error
/// carrying stderr.
pub fn run_with_hooks<I, S>(dir: &Path, args: I) -> Result<String, GitError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let (args_text, mut command) = command(dir, args);
    let output =
        crate::process::output_to_end(&mut command, None).map_err(|error| GitError::Spawn {
            dir: dir.to_path_buf(),
            source: std::io::Error::other(error),
        })?;
    stdout_text(dir, args_text, output)
}

/// A successful command's stdout with one trailing newline removed; a
/// non-zero exit is an error carrying stderr.
fn stdout_text(dir: &Path, args_text: String, output: Output) -> Result<String, GitError> {
    if !output.status.success() {
        return Err(failed(dir, args_text, &output));
    }
    let mut text = String::from_utf8(output.stdout).map_err(|_| GitError::NotUtf8 {
        dir: dir.to_path_buf(),
        args: args_text,
    })?;
    if text.ends_with('\n') {
        text.pop();
    }
    Ok(text)
}

/// Runs one of git's predicate commands (`merge-base --is-ancestor`,
/// `diff --quiet`) in `dir`: exit 0 is `true`, exit 1 is `false`, any other
/// status is an error carrying stderr.
pub fn succeeds<I, S>(dir: &Path, args: I) -> Result<bool, GitError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let (args_text, output) = raw(dir, args)?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(failed(dir, args_text, &output)),
    }
}

/// Runs one of git's predicate commands in `dir` where a negative answer
/// decides something that cannot be taken back (`cat-file -e`,
/// `merge-base --is-ancestor`): exit 0 is `true`, exit 1 with nothing on
/// stderr is `false`, and anything else is an error carrying stderr. Git
/// also exits 1 when it could not read what it was asked about, such as an
/// unavailable alternate object directory, and says so on stderr; that is
/// no answer.
pub fn answers<I, S>(dir: &Path, args: I) -> Result<bool, GitError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let (args_text, output) = raw(dir, args)?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) if output.stderr.iter().all(u8::is_ascii_whitespace) => Ok(false),
        _ => Err(failed(dir, args_text, &output)),
    }
}

/// Runs `git <args>` in `dir` and returns stdout as bytes, for blobs that
/// need not be text.
pub fn run_bytes<I, S>(dir: &Path, args: I) -> Result<Vec<u8>, GitError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let (args_text, output) = raw(dir, args)?;
    if !output.status.success() {
        return Err(failed(dir, args_text, &output));
    }
    Ok(output.stdout)
}

/// Runs `git <args>` in `dir` with `input` on its standard input and
/// returns stdout as bytes (`cat-file --batch` and other streaming
/// commands). A non-zero exit is an error carrying stderr.
pub fn run_with_input<I, S>(dir: &Path, args: I, input: &[u8]) -> Result<Vec<u8>, GitError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    run_on_index(dir, None, args, input)
}

/// Runs `git <args>` in `dir` with `input` on its standard input against
/// the index file `index` rather than the repository's own: the index a
/// commit is being made from, which git names to its hooks in
/// `GIT_INDEX_FILE`. `None` uses the repository's own index. Returns stdout
/// as bytes; a non-zero exit is an error carrying stderr.
pub fn run_on_index<I, S>(
    dir: &Path,
    index: Option<&Path>,
    args: I,
    input: &[u8],
) -> Result<Vec<u8>, GitError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let (args_text, mut command) = command(dir, args);
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    let output =
        crate::process::output(&mut command, Some(input), COMMAND_TIMEOUT).map_err(|error| {
            GitError::Spawn {
                dir: dir.into(),
                source: std::io::Error::other(error),
            }
        })?;
    if !output.status.success() {
        return Err(failed(dir, args_text, &output));
    }
    Ok(output.stdout)
}

/// Writes the committed tree of `commit` in the repository at `root` to the
/// directory `tree` through the private index file `index`: the
/// repository's own index, working trees and hooks are untouched.
pub fn check_out_tree(
    root: &Path,
    commit: &str,
    index: &Path,
    tree: &Path,
) -> Result<(), GitError> {
    let prefix = format!("{}/", tree.display());
    let tree_ish = format!("{commit}^{{tree}}");
    run_on_index(root, Some(index), ["read-tree", tree_ish.as_str()], &[])?;
    run_on_index(
        root,
        Some(index),
        [
            "checkout-index",
            "--all",
            "--force",
            "--prefix",
            prefix.as_str(),
        ],
        &[],
    )?;
    Ok(())
}

/// Runs `git <args>` in `dir` and returns its whole output whatever its
/// exit status, for commands whose standard output says what failed
/// (`push --porcelain`). Only a git that cannot be started is an error.
pub fn run_output<I, S>(dir: &Path, args: I) -> Result<Output, GitError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    raw(dir, args).map(|(_, output)| output)
}

/// The top-level directory of the working tree containing `dir`, or `None`
/// when git positively reports that `dir` is not inside a working tree.
/// Any other failure (a corrupt configuration, an unreadable repository) is
/// an error.
pub fn worktree_root(dir: &Path) -> Result<Option<PathBuf>, GitError> {
    let args = ["rev-parse", "--show-toplevel"];
    let (args_text, output) = raw(dir, args)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("not a git repository")
            || stderr.contains("this operation must be run in a work tree")
        {
            return Ok(None);
        }
        return Err(failed(dir, args_text, &output));
    }
    let text = String::from_utf8(output.stdout).map_err(|_| GitError::NotUtf8 {
        dir: dir.to_path_buf(),
        args: args_text,
    })?;
    Ok(Some(PathBuf::from(text.trim_end_matches('\n'))))
}

/// Whether `path` is a worktree `git worktree list --porcelain` lists in
/// `checkout` on `branch`.
pub fn registered_worktree(checkout: &Path, path: &Path, branch: &str) -> Result<bool, GitError> {
    let listing = run(checkout, ["worktree", "list", "--porcelain"])?;
    Ok(listed_worktree(&listing, path, branch))
}

fn listed_worktree(listing: &str, path: &Path, branch: &str) -> bool {
    listing.split("\n\n").any(|entry| {
        entry
            .lines()
            .any(|line| line == format!("worktree {}", path.display()))
            && entry
                .lines()
                .any(|line| line == format!("branch refs/heads/{branch}"))
    })
}

/// Removes from `command` the variables through which git locates a
/// repository, for a process started from inside a git hook that must find
/// its repository from its own working directory.
pub fn strip_repository_env(command: &mut Command) -> &mut Command {
    for var in REPOSITORY_ENV {
        command.env_remove(var);
    }
    command
}

/// The default branch when neither the remote nor git's configuration names
/// one.
pub const FALLBACK_DEFAULT_BRANCH: &str = "main";

/// A repository's default branch as seen through `remote`: the branch the
/// remote-tracking `refs/remotes/<remote>/HEAD` names, else the configured
/// `init.defaultBranch`, else `main`. This is the one rule every context
/// uses for "main" (publication's canonical main, docs' behind-main
/// warning, repository's hook routing); never the checked-out branch.
pub fn default_branch(dir: &Path, remote: &str) -> Result<String, GitError> {
    let remote_head = format!("refs/remotes/{remote}/HEAD");
    let target = run(
        dir,
        ["for-each-ref", "--format=%(symref)", remote_head.as_str()],
    )?;
    match named_by_remote_head(target.trim(), remote) {
        Some(branch) => Ok(branch.to_owned()),
        None => configured_default_branch(dir),
    }
}

/// The [`default_branch`] of `dir` through `remote` and the commit that local
/// branch stands at, `None` when it has none: both from one listing of the
/// refs, so the commit is the one the branch had when it was named.
pub fn default_branch_tip(dir: &Path, remote: &str) -> Result<(String, Option<String>), GitError> {
    let refs = RefListing::read(dir, remote, &["refs/heads"])?;
    let branch = refs.default_branch(dir)?;
    let tip = refs.tip(&format!("refs/heads/{branch}")).map(str::to_owned);
    Ok((branch, tip))
}

/// Refs of one repository and what `remote` says its default branch is, as
/// one git call found them together.
#[derive(Debug, Clone)]
pub struct RefListing {
    remote: String,
    /// Each ref's name, the commit it stands at and the ref it points to when
    /// it is symbolic.
    refs: Vec<(String, String, String)>,
}

impl RefListing {
    /// Lists the refs `names` name or lead to, and `remote`'s `HEAD`.
    pub fn read(dir: &Path, remote: &str, names: &[&str]) -> Result<Self, GitError> {
        let head = format!("refs/remotes/{remote}/HEAD");
        let mut args = vec![
            "for-each-ref",
            "--format=%(refname) %(objectname) %(symref)",
            head.as_str(),
        ];
        args.extend(names);
        let refs = run(dir, args)?
            .lines()
            .filter_map(|line| {
                let mut fields = line.split(' ').map(str::to_owned);
                Some((fields.next()?, fields.next()?, fields.next()?))
            })
            .collect();
        Ok(Self {
            remote: remote.to_owned(),
            refs,
        })
    }

    /// The commit the listed ref `name` stands at.
    pub fn tip(&self, name: &str) -> Option<&str> {
        self.refs
            .iter()
            .find(|(listed, ..)| listed == name)
            .map(|(_, tip, _)| tip.as_str())
    }

    /// [`default_branch`] of `dir`, the repository listed, without asking for
    /// the remote's `HEAD` again.
    pub fn default_branch(&self, dir: &Path) -> Result<String, GitError> {
        match self.remote_default() {
            Some((branch, _)) => Ok(branch.to_owned()),
            None => configured_default_branch(dir),
        }
    }

    /// The branch the remote's `HEAD` names and the commit it was last seen
    /// at there; `None` when it names none.
    pub fn remote_default(&self) -> Option<(&str, &str)> {
        let head = format!("refs/remotes/{}/HEAD", self.remote);
        let (_, tip, target) = self.refs.iter().find(|(name, ..)| *name == head)?;
        Some((named_by_remote_head(target, &self.remote)?, tip))
    }
}

/// The branch `target`, what `refs/remotes/<remote>/HEAD` points at, names.
fn named_by_remote_head<'a>(target: &'a str, remote: &str) -> Option<&'a str> {
    target
        .strip_prefix("refs/remotes/")?
        .strip_prefix(remote)?
        .strip_prefix('/')
        .filter(|branch| !branch.is_empty())
}

fn configured_default_branch(dir: &Path) -> Result<String, GitError> {
    let configured = run(
        dir,
        ["config", "--default", "", "--get", "init.defaultBranch"],
    )?;
    let configured = configured.trim();
    Ok(if configured.is_empty() {
        FALLBACK_DEFAULT_BRANCH.to_owned()
    } else {
        configured.to_owned()
    })
}

fn failed(dir: &Path, args: String, output: &Output) -> GitError {
    GitError::Failed {
        dir: dir.to_path_buf(),
        args,
        status: output.status.to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
    }
}

/// The `git <args>` command for `dir`, with the repository-locating
/// variables removed, and its arguments as text for error messages.
fn command<I, S>(dir: &Path, args: I) -> (String, Command)
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let args: Vec<_> = args.into_iter().map(|a| a.as_ref().to_owned()).collect();
    let args_text = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ");
    let mut command = Command::new("git");
    strip_repository_env(&mut command)
        .args(&args)
        .current_dir(dir);
    (args_text, command)
}

/// Runs `git <args>` that talk to a remote in `dir`, under the same limit
/// as [`run`], with the computer's own credentials and never asking for any
/// on a terminal: a remote those credentials do not reach answers as a
/// failure. Returns stdout with one trailing newline removed.
pub fn run_remote<I, S>(dir: &Path, args: I) -> Result<String, GitError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let (args_text, output) = raw_remote(dir, args)?;
    stdout_text(dir, args_text, output)
}

/// [`run_remote`] answering git's whole output, whatever its status.
pub fn run_output_remote<I, S>(dir: &Path, args: I) -> Result<Output, GitError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    raw_remote(dir, args).map(|(_, output)| output)
}

/// Environment variables that can redirect Git credentials, proxies, hooks,
/// templates, or helper commands and must not influence isolated canonical
/// Git operations.
const ISOLATED_STRIP_ENV: [&str; 14] = [
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "GIT_SSH",
    "GIT_SSH_COMMAND",
    "GIT_PROXY_COMMAND",
    "GIT_EXTERNAL_DIFF",
    "GIT_PAGER",
    "GIT_EDITOR",
    "GIT_SEQUENCE_EDITOR",
    "GIT_TEMPLATE_DIR",
    "GIT_EXEC_PATH",
    "GIT_CONFIG_GLOBAL",
    "GIT_CEILING_DIRECTORIES",
    "GIT_DISCOVERY_ACROSS_FILESYSTEM",
];

/// Runs an explicit `git_bin` executable in `dir` with repository, credential,
/// proxy, template, enclosing-repository, and inherited-config environment
/// stripped, under a supervised process group bounded by `timeout`.
///
/// External `git` is required because canonical repository discovery, object
/// transport, and commit-graph checks speak Git's wire protocol and object
/// format directly.
pub fn run_isolated_output<I, S>(
    git_bin: &Path,
    dir: &Path,
    args: I,
    path_env: Option<&str>,
    timeout: std::time::Duration,
) -> Result<Output, GitError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let canonical_dir = std::fs::canonicalize(dir).map_err(|source| GitError::Spawn {
        dir: dir.to_path_buf(),
        source,
    })?;
    let mut command = Command::new(git_bin);
    strip_repository_env(&mut command);
    for var in ISOLATED_STRIP_ENV {
        command.env_remove(var);
    }
    if let Some(path) = path_env {
        command.env("PATH", path);
    }
    if let Some(parent) = canonical_dir.parent() {
        command.env("GIT_CEILING_DIRECTORIES", parent);
    }
    command
        .args(args)
        .current_dir(&canonical_dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("LC_ALL", "C");
    crate::process::output(&mut command, None, timeout).map_err(|error| {
        let source = match error {
            crate::process::ProcessError::Timeout { .. } => {
                std::io::Error::new(std::io::ErrorKind::TimedOut, error)
            }
            crate::process::ProcessError::Spawn { source, .. }
            | crate::process::ProcessError::Io { source, .. } => source,
        };
        GitError::Spawn {
            dir: canonical_dir,
            source,
        }
    })
}

fn raw_remote<I, S>(dir: &Path, args: I) -> Result<(String, Output), GitError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let (args_text, mut command) = command(dir, args);
    command.env("GIT_TERMINAL_PROMPT", "0");
    let output = crate::process::output(&mut command, None, COMMAND_TIMEOUT).map_err(|error| {
        GitError::Spawn {
            dir: dir.to_path_buf(),
            source: std::io::Error::other(error),
        }
    })?;
    Ok((args_text, output))
}

fn raw<I, S>(dir: &Path, args: I) -> Result<(String, Output), GitError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let (args_text, mut command) = command(dir, args);
    let output = crate::process::output(&mut command, None, COMMAND_TIMEOUT).map_err(|error| {
        GitError::Spawn {
            dir: dir.to_path_buf(),
            source: std::io::Error::other(error),
        }
    })?;
    Ok((args_text, output))
}

/// Splits one `git cat-file --batch` record off `output`: its contents and
/// what follows it.
pub fn next_batch_blob(output: &[u8]) -> Option<(&[u8], &[u8])> {
    let newline = output.iter().position(|b| *b == b'\n')?;
    let header = std::str::from_utf8(output.get(..newline)?).ok()?;
    let size: usize = header.rsplit(' ').next()?.parse().ok()?;
    let start = newline + 1;
    let contents = output.get(start..start + size)?;
    let after = output.get(start + size + 1..)?;
    Some((contents, after))
}

/// Runs `git <args>` in `dir` for colocated `instrukt-core` tests with
/// repository variables stripped, user/system Git configuration and templates
/// excluded, signing and incidental hooks disabled, and a synthetic fixture
/// commit identity supplied.
#[cfg(test)]
pub(crate) fn run_test_isolated<I, S>(dir: &Path, args: I) -> Result<String, GitError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    const FIXTURE_NAME: &str = "Fixture";
    const FIXTURE_EMAIL: &str = "fixture@example.invalid";

    let args: Vec<_> = args.into_iter().map(|a| a.as_ref().to_owned()).collect();
    let args_text = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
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
    let output = crate::process::output(&mut command, None, COMMAND_TIMEOUT).map_err(|error| {
        GitError::Spawn {
            dir: dir.to_path_buf(),
            source: std::io::Error::other(error),
        }
    })?;
    stdout_text(dir, args_text, output)
}

#[cfg(test)]
mod tests {
    use super::{listed_worktree, next_batch_blob};
    use std::path::Path;

    #[test]
    fn batch_output_splits_into_blobs() {
        let output = b"aaa blob 3\nabc\nbbb blob 0\n\n";
        let (first, rest) = next_batch_blob(output).unwrap();
        assert_eq!(first, b"abc");
        let (second, rest) = next_batch_blob(rest).unwrap();
        assert_eq!(second, b"");
        assert!(rest.is_empty());
    }

    #[test]
    fn listed_worktree_matches_both_path_and_branch() {
        let porcelain = "\
worktree /repo
HEAD 1111111111111111111111111111111111111111
branch refs/heads/main

worktree /repo-wt
HEAD 2222222222222222222222222222222222222222
branch refs/heads/slug/work
";
        assert!(listed_worktree(
            porcelain,
            Path::new("/repo-wt"),
            "slug/work"
        ));
        assert!(!listed_worktree(porcelain, Path::new("/repo-wt"), "main"));
        assert!(!listed_worktree(
            porcelain,
            Path::new("/other"),
            "slug/work"
        ));
    }
}
