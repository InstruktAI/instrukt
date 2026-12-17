//! Isolated, checkout-free Git comparison for untrusted outside pull requests
//! (`project/instrukt/spec/feature/runner/outside-contributions`).
//!
//! Fetches only the configured base repository's numeric pull ref
//! (`refs/pull/<n>/head`) and target branch ref (`refs/heads/<target>`) into a
//! disposable private bare repository with explicitly stripped environment,
//! config, credentials, hooks, filters, external diff, textconv, attributes,
//! and submodule recursion. Reads machine-delimited path/mode pairs and raw
//! blob bytes with bounded time, count, and memory, cleaning up on all exits.

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use base64::Engine as _;

use crate::fsx;
use crate::ids::CommitSha;

/// Resource bounds guarding every isolated comparison invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComparisonLimits {
    pub timeout: Duration,
    pub max_files: usize,
    pub max_blob_bytes: usize,
    pub max_total_bytes: usize,
    pub max_commits: usize,
    pub max_commit_messages_bytes: usize,
}

impl Default for ComparisonLimits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            max_files: 10_000,
            max_blob_bytes: 16 * 1024 * 1024,
            max_total_bytes: 64 * 1024 * 1024,
            max_commits: 1_000,
            max_commit_messages_bytes: 4 * 1024 * 1024,
        }
    }
}

/// Inputs for one checkout-free isolated comparison against the configured base
/// repository.
pub struct IsolatedComparisonRequest<'a> {
    pub remote_url: &'a str,
    pub pull_number: u64,
    pub expected_head: &'a CommitSha,
    pub target_branch: &'a str,
    /// Optional scoped installation token for HTTPS/HTTP reads against private
    /// repositories. Passed solely in child process env (`GIT_CONFIG_COUNT`),
    /// never written to disk or argv.
    pub auth_token: Option<&'a str>,
    pub limits: ComparisonLimits,
}

/// Typed Git tree entry mode for one side of a changed path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryMode {
    Absent,
    RegularFile,
    ExecutableFile,
    Symlink,
    Gitlink,
    Other(String),
}

impl EntryMode {
    fn parse(raw: &str) -> Self {
        match raw {
            "000000" => Self::Absent,
            "100644" => Self::RegularFile,
            "100755" => Self::ExecutableFile,
            "120000" => Self::Symlink,
            "160000" => Self::Gitlink,
            other => Self::Other(other.to_owned()),
        }
    }

    pub fn is_present(&self) -> bool {
        !matches!(self, Self::Absent)
    }

    pub fn is_gitlink(&self) -> bool {
        matches!(self, Self::Gitlink)
    }

    pub fn is_symlink(&self) -> bool {
        matches!(self, Self::Symlink)
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Absent => "000000",
            Self::RegularFile => "100644",
            Self::ExecutableFile => "100755",
            Self::Symlink => "120000",
            Self::Gitlink => "160000",
            Self::Other(raw) => raw.as_str(),
        }
    }
}

/// Raw object content read from Git for one side of a changed entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryContent {
    Absent,
    Blob(Vec<u8>),
    /// Un-traversed submodule commit OID (raw 40-byte hex identity).
    Gitlink(CommitSha),
    /// Mode-only change where both sides point to the exact same object ID.
    UnchangedBlob,
}

/// One path-by-path changed entry from `git diff-tree --no-renames -z`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedEntry {
    pub path: String,
    pub status: char,
    pub old_mode: EntryMode,
    pub new_mode: EntryMode,
    pub old_oid: Option<CommitSha>,
    pub new_oid: Option<CommitSha>,
    pub old_content: EntryContent,
    pub new_content: EntryContent,
}

/// Complete isolated comparison result between the unique merge base and the
/// verified proposal head commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IsolatedComparison {
    pub head: CommitSha,
    pub target: CommitSha,
    pub merge_base: CommitSha,
    pub entries: Vec<ChangedEntry>,
    pub commit_messages: Vec<String>,
}

/// Why an isolated comparison could not produce a complete verdict and must
/// leave work owed rather than returning a partial result.
#[derive(Debug, thiserror::Error)]
pub enum ComparisonError {
    #[error("invalid comparison input: {0}")]
    InvalidInput(String),
    #[error("pull request head moved before fetch (expected {expected}, observed {observed})")]
    HeadMoved {
        expected: CommitSha,
        observed: CommitSha,
    },
    #[error("proposal head and target branch share no common merge base")]
    NoCommonMergeBase,
    #[error("proposal head and target branch have {count} merge bases (ambiguous history)")]
    AmbiguousMergeBase { count: usize },
    #[error("proposal contains a non-UTF-8 or lossy path name")]
    LossyPath,
    #[error("isolated comparison exceeded resource bound: {0}")]
    ResourceLimit(String),
    #[error("isolated comparison incomplete: {0}")]
    Incomplete(String),
}

fn validate_target_branch(branch: &str) -> Result<(), ComparisonError> {
    if branch.is_empty()
        || branch.starts_with('-')
        || branch.starts_with('/')
        || branch.ends_with('/')
        || branch.contains("..")
        || branch.contains("@{")
        || branch.contains('\\')
        || branch.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(ComparisonError::InvalidInput(format!(
            "unsafe target branch name `{branch}`"
        )));
    }
    Ok(())
}

fn remote_uses_local_transport(remote_url: &str) -> bool {
    remote_url.starts_with("file://")
        || remote_url.starts_with('/')
        || Path::new(remote_url).is_dir()
}

fn remote_uses_http(remote_url: &str) -> bool {
    remote_url.starts_with("https://") || remote_url.starts_with("http://")
}

/// Builds an explicitly isolated `git` command in `dir`: clears all inherited
/// environment variables except `PATH`, disables global/system/user config,
/// credential helpers, hooks, filters, attributes, external diff, textconv,
/// symlinks, fsmonitor, and submodule recursion.
fn isolated_git<I, S>(
    dir: &Path,
    args: I,
    allow_file_protocol: bool,
    http_auth_token: Option<&str>,
) -> Command
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut cmd = Command::new("git");
    cmd.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        cmd.env("PATH", path);
    }
    cmd.env("LC_ALL", "C");
    cmd.env("GIT_CONFIG_NOSYSTEM", "1");
    cmd.env("GIT_CONFIG_GLOBAL", "/dev/null");
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd.env("GIT_ASKPASS", "");
    cmd.env("SSH_ASKPASS", "");
    cmd.env("GIT_SSH_COMMAND", "false");
    if let Some(token) = http_auth_token {
        let encoded =
            base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{token}"));
        cmd.env("GIT_CONFIG_COUNT", "1");
        cmd.env("GIT_CONFIG_KEY_0", "http.extraHeader");
        cmd.env(
            "GIT_CONFIG_VALUE_0",
            format!("Authorization: Basic {encoded}"),
        );
    }
    cmd.current_dir(dir);
    cmd.args([
        "-c",
        "protocol.allow=never",
        "-c",
        "protocol.https.allow=always",
        "-c",
        "protocol.http.allow=always",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.symlinks=false",
        "-c",
        "core.quotePath=false",
        "-c",
        "core.attributesFile=/dev/null",
        "-c",
        "diff.external=",
        "-c",
        "diff.textconv=false",
        "-c",
        "diff.mnemonicPrefix=false",
        "-c",
        "filter.lfs.process=",
        "-c",
        "filter.lfs.smudge=",
        "-c",
        "filter.lfs.clean=",
        "-c",
        "credential.helper=",
        "-c",
        "fetch.recurseSubmodules=no",
        "-c",
        "submodule.recurse=false",
        "-c",
        "transfer.fsckObjects=true",
        "-c",
        "fetch.fsckObjects=true",
    ]);
    if allow_file_protocol {
        cmd.args(["-c", "protocol.file.allow=always"]);
    }
    for arg in args {
        cmd.arg(arg);
    }
    cmd
}

fn run_isolated_bytes<I, S>(
    dir: &Path,
    args: I,
    allow_file_protocol: bool,
    http_auth_token: Option<&str>,
    timeout: Duration,
    stage: &str,
) -> Result<Vec<u8>, ComparisonError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut cmd = isolated_git(dir, args, allow_file_protocol, http_auth_token);
    let output = crate::process::output(&mut cmd, None, timeout).map_err(|error| {
        if matches!(error, crate::process::ProcessError::Timeout { .. }) {
            ComparisonError::ResourceLimit(format!("{stage}: {error}"))
        } else {
            ComparisonError::Incomplete(format!("{stage}: {error}"))
        }
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ComparisonError::Incomplete(format!(
            "{stage} exited {}: {}",
            output.status,
            stderr.trim()
        )));
    }
    Ok(output.stdout)
}

fn parse_commit_oid(raw: &str, stage: &str) -> Result<CommitSha, ComparisonError> {
    CommitSha::parse(raw.trim())
        .map_err(|err| ComparisonError::Incomplete(format!("{stage}: invalid commit OID: {err}")))
}

fn parse_optional_oid(raw: &str, stage: &str) -> Result<Option<CommitSha>, ComparisonError> {
    if raw.bytes().all(|b| b == b'0') {
        return Ok(None);
    }
    parse_commit_oid(raw, stage).map(Some)
}

/// Runs one checkout-free isolated comparison for `request` inside a disposable
/// private bare repository that is removed on all exits.
pub fn compare_pull_isolated(
    request: &IsolatedComparisonRequest<'_>,
) -> Result<IsolatedComparison, ComparisonError> {
    if request.pull_number == 0 {
        return Err(ComparisonError::InvalidInput(
            "pull_number must be positive".into(),
        ));
    }
    if request.remote_url.trim().is_empty() {
        return Err(ComparisonError::InvalidInput(
            "remote_url must be non-empty".into(),
        ));
    }
    validate_target_branch(request.target_branch)?;

    let allow_file = remote_uses_local_transport(request.remote_url);
    let http_token = remote_uses_http(request.remote_url)
        .then_some(request.auth_token)
        .flatten();

    let bare_dir = fsx::temp_dir(tempfile::Builder::new().prefix("instrukt-contrib-cmp-"))
        .map_err(|err| ComparisonError::Incomplete(format!("create private bare dir: {err}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fsx::set_permissions(bare_dir.path(), std::fs::Permissions::from_mode(0o700)).map_err(
            |err| ComparisonError::Incomplete(format!("restrict private bare dir mode: {err}")),
        )?;
    }

    let timeout = request.limits.timeout;
    run_isolated_bytes(
        bare_dir.path(),
        ["init", "--bare", "--quiet"],
        false,
        None,
        timeout,
        "git init --bare",
    )?;

    let pull_refspec = format!("+refs/pull/{}/head:refs/cmp/head", request.pull_number);
    let target_refspec = format!("+refs/heads/{}:refs/cmp/target", request.target_branch);
    run_isolated_bytes(
        bare_dir.path(),
        [
            "fetch",
            "--no-tags",
            "--no-recurse-submodules",
            "--no-auto-gc",
            "--quiet",
            "--",
            request.remote_url,
            &pull_refspec,
            &target_refspec,
        ],
        allow_file,
        http_token,
        timeout,
        "git fetch",
    )?;

    let head_out = run_isolated_bytes(
        bare_dir.path(),
        ["rev-parse", "--verify", "refs/cmp/head^{commit}"],
        false,
        None,
        timeout,
        "verify head commit",
    )?;
    let head_str = String::from_utf8(head_out)
        .map_err(|_| ComparisonError::Incomplete("head rev-parse output not UTF-8".into()))?;
    let head = parse_commit_oid(&head_str, "verify head commit")?;
    if &head != request.expected_head {
        return Err(ComparisonError::HeadMoved {
            expected: request.expected_head.clone(),
            observed: head,
        });
    }

    let target_out = run_isolated_bytes(
        bare_dir.path(),
        ["rev-parse", "--verify", "refs/cmp/target^{commit}"],
        false,
        None,
        timeout,
        "verify target commit",
    )?;
    let target_str = String::from_utf8(target_out)
        .map_err(|_| ComparisonError::Incomplete("target rev-parse output not UTF-8".into()))?;
    let target = parse_commit_oid(&target_str, "verify target commit")?;

    let merge_base_out = run_isolated_bytes(
        bare_dir.path(),
        ["merge-base", "--all", target.as_str(), head.as_str()],
        false,
        None,
        timeout,
        "git merge-base --all",
    )?;
    let merge_base_text = String::from_utf8(merge_base_out)
        .map_err(|_| ComparisonError::Incomplete("merge-base output not UTF-8".into()))?;
    let bases: Vec<&str> = merge_base_text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let merge_base = match bases.as_slice() {
        [] => return Err(ComparisonError::NoCommonMergeBase),
        [only] => parse_commit_oid(only, "merge-base")?,
        many => {
            return Err(ComparisonError::AmbiguousMergeBase { count: many.len() });
        }
    };

    let diff_raw = run_isolated_bytes(
        bare_dir.path(),
        [
            "diff-tree",
            "-r",
            "--raw",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--no-abbrev",
            "-z",
            merge_base.as_str(),
            head.as_str(),
        ],
        false,
        None,
        timeout,
        "git diff-tree",
    )?;
    let parsed_entries = parse_raw_diff_z(&diff_raw, request.limits.max_files)?;

    let mut total_bytes: usize = 0;
    let mut entries = Vec::with_capacity(parsed_entries.len());
    for raw in parsed_entries {
        let mode_only = raw.old_mode.is_present()
            && raw.new_mode.is_present()
            && !raw.old_mode.is_gitlink()
            && !raw.new_mode.is_gitlink()
            && raw.old_oid == raw.new_oid;

        let old_content = if mode_only {
            EntryContent::UnchangedBlob
        } else {
            read_entry_side(
                bare_dir.path(),
                &raw.old_mode,
                raw.old_oid.as_ref(),
                &request.limits,
                &mut total_bytes,
            )?
        };
        let new_content = if mode_only {
            EntryContent::UnchangedBlob
        } else {
            read_entry_side(
                bare_dir.path(),
                &raw.new_mode,
                raw.new_oid.as_ref(),
                &request.limits,
                &mut total_bytes,
            )?
        };
        entries.push(ChangedEntry {
            path: raw.path,
            status: raw.status,
            old_mode: raw.old_mode,
            new_mode: raw.new_mode,
            old_oid: raw.old_oid,
            new_oid: raw.new_oid,
            old_content,
            new_content,
        });
    }

    let commit_messages =
        read_commit_messages(bare_dir.path(), &merge_base, &head, &request.limits)?;

    Ok(IsolatedComparison {
        head,
        target,
        merge_base,
        entries,
        commit_messages,
    })
}

struct RawDiffEntry {
    old_mode: EntryMode,
    new_mode: EntryMode,
    old_oid: Option<CommitSha>,
    new_oid: Option<CommitSha>,
    status: char,
    path: String,
}

fn parse_raw_diff_z(bytes: &[u8], max_files: usize) -> Result<Vec<RawDiffEntry>, ComparisonError> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let mut parts = bytes.split(|&b| b == 0);
    let mut out = Vec::new();
    while let Some(meta) = parts.next() {
        if meta.is_empty() {
            continue;
        }
        let meta_str = std::str::from_utf8(meta)
            .map_err(|_| ComparisonError::Incomplete("diff-tree metadata not UTF-8".into()))?;
        let rest = meta_str.strip_prefix(':').ok_or_else(|| {
            ComparisonError::Incomplete(format!("unexpected diff-tree record `{meta_str}`"))
        })?;
        let fields: Vec<&str> = rest.split(' ').collect();
        if fields.len() != 5 {
            return Err(ComparisonError::Incomplete(format!(
                "unexpected diff-tree field count in `{meta_str}`"
            )));
        }
        let old_mode = EntryMode::parse(fields[0]);
        let new_mode = EntryMode::parse(fields[1]);
        let old_oid = parse_optional_oid(fields[2], "diff-tree old_oid")?;
        let new_oid = parse_optional_oid(fields[3], "diff-tree new_oid")?;
        let status = fields[4].chars().next().ok_or_else(|| {
            ComparisonError::Incomplete("diff-tree missing status character".into())
        })?;
        let path_bytes = parts
            .next()
            .ok_or_else(|| ComparisonError::Incomplete("diff-tree missing NUL path".into()))?;
        let path = std::str::from_utf8(path_bytes)
            .map_err(|_| ComparisonError::LossyPath)?
            .to_owned();
        if path.is_empty() {
            return Err(ComparisonError::Incomplete("diff-tree empty path".into()));
        }
        out.push(RawDiffEntry {
            old_mode,
            new_mode,
            old_oid,
            new_oid,
            status,
            path,
        });
        if out.len() > max_files {
            return Err(ComparisonError::ResourceLimit(format!(
                "changed file count exceeds limit of {max_files}"
            )));
        }
    }
    Ok(out)
}

fn read_entry_side(
    bare_dir: &Path,
    mode: &EntryMode,
    oid: Option<&CommitSha>,
    limits: &ComparisonLimits,
    total_bytes: &mut usize,
) -> Result<EntryContent, ComparisonError> {
    if !mode.is_present() {
        return Ok(EntryContent::Absent);
    }
    let oid = oid.ok_or_else(|| {
        ComparisonError::Incomplete("present diff-tree entry missing object ID".into())
    })?;
    if mode.is_gitlink() {
        return Ok(EntryContent::Gitlink(oid.clone()));
    }
    let size_out = run_isolated_bytes(
        bare_dir,
        ["cat-file", "-s", oid.as_str()],
        false,
        None,
        limits.timeout,
        "git cat-file -s",
    )?;
    let size_text = String::from_utf8(size_out)
        .map_err(|_| ComparisonError::Incomplete("cat-file -s output not UTF-8".into()))?;
    let size: usize = size_text
        .trim()
        .parse()
        .map_err(|err| ComparisonError::Incomplete(format!("invalid blob size: {err}")))?;
    if size > limits.max_blob_bytes {
        return Err(ComparisonError::ResourceLimit(format!(
            "blob {oid} size {size} exceeds max_blob_bytes {}",
            limits.max_blob_bytes
        )));
    }
    *total_bytes = total_bytes
        .checked_add(size)
        .ok_or_else(|| ComparisonError::ResourceLimit("total comparison bytes overflow".into()))?;
    if *total_bytes > limits.max_total_bytes {
        return Err(ComparisonError::ResourceLimit(format!(
            "total comparison bytes {} exceed max_total_bytes {}",
            *total_bytes, limits.max_total_bytes
        )));
    }
    let blob = run_isolated_bytes(
        bare_dir,
        ["cat-file", "blob", oid.as_str()],
        false,
        None,
        limits.timeout,
        "git cat-file blob",
    )?;
    if blob.len() != size {
        return Err(ComparisonError::Incomplete(format!(
            "blob {oid} read {} bytes, expected {size}",
            blob.len()
        )));
    }
    Ok(EntryContent::Blob(blob))
}

fn read_commit_messages(
    bare_dir: &Path,
    merge_base: &CommitSha,
    head: &CommitSha,
    limits: &ComparisonLimits,
) -> Result<Vec<String>, ComparisonError> {
    let range = format!("{}..{}", merge_base.as_str(), head.as_str());
    let max_count_arg = format!("--max-count={}", limits.max_commits.saturating_add(1));
    let raw = run_isolated_bytes(
        bare_dir,
        ["rev-list", &max_count_arg, "--format=%B%x00", &range],
        false,
        None,
        limits.timeout,
        "git rev-list messages",
    )?;
    if raw.len() > limits.max_commit_messages_bytes {
        return Err(ComparisonError::ResourceLimit(format!(
            "commit messages size {} exceeds limit {}",
            raw.len(),
            limits.max_commit_messages_bytes
        )));
    }
    let mut messages = Vec::new();
    for chunk in raw.split(|&b| b == 0) {
        // `git rev-list --format=%B%x00` emits `commit <sha>\n<body>\0\n`, so the
        // chunk after the final NUL is a single trailing newline.
        let trimmed = chunk.strip_prefix(b"\n").unwrap_or(chunk);
        if trimmed.is_empty() {
            continue;
        }
        let body = if let Some(rest) = trimmed.strip_prefix(b"commit ") {
            match rest.iter().position(|&b| b == b'\n') {
                Some(nl) => &rest[nl + 1..],
                None => continue,
            }
        } else {
            trimmed
        };
        let text = String::from_utf8(body.to_vec())
            .map_err(|_| ComparisonError::Incomplete("commit message is not valid UTF-8".into()))?;
        messages.push(text);
        if messages.len() > limits.max_commits {
            return Err(ComparisonError::ResourceLimit(format!(
                "commit count exceeds limit of {}",
                limits.max_commits
            )));
        }
    }
    Ok(messages)
}

/// Resolves the remote URL for isolated comparison and custody fetch: keeps
/// local paths, `file://` URLs, and HTTP(S) origins directly, and maps SSH
/// origins to HTTPS so isolated Git never inherits user SSH credentials.
pub fn comparison_remote_url(project_root: &Path, repository: &str) -> Result<String, String> {
    let raw = super::run(project_root, ["remote", "get-url", "origin"])
        .map_err(|error| format!("cannot read origin remote URL: {error}"))?;
    let trimmed = raw.trim();
    if trimmed.starts_with("file://")
        || trimmed.starts_with('/')
        || Path::new(trimmed).is_dir()
        || trimmed.starts_with("https://")
        || trimmed.starts_with("http://")
    {
        Ok(trimmed.to_owned())
    } else {
        Ok(format!("https://github.com/{repository}.git"))
    }
}

/// Fetches one exact pull-request head commit from `remote_url` into a private
/// local pin ref (`pin_ref`) inside `repo_root` using isolated Git transport
/// and verifies that the pinned commit matches `expected_head`.
pub fn pin_pull_head_isolated(
    repo_root: &Path,
    remote_url: &str,
    pull_number: u64,
    expected_head: &CommitSha,
    pin_ref: &str,
    auth_token: Option<&str>,
    timeout: Duration,
) -> Result<(), ComparisonError> {
    if pull_number == 0 || !pin_ref.starts_with("refs/instrukt/") {
        return Err(ComparisonError::InvalidInput(format!(
            "unsafe pin parameters: pr={pull_number}, ref={pin_ref}"
        )));
    }
    let allow_file = remote_uses_local_transport(remote_url);
    let http_token = remote_uses_http(remote_url).then_some(auth_token).flatten();
    let refspec = format!("+refs/pull/{pull_number}/head:{pin_ref}");
    run_isolated_bytes(
        repo_root,
        [
            "fetch",
            "--no-tags",
            "--no-recurse-submodules",
            "--no-auto-gc",
            "--quiet",
            "--",
            remote_url,
            &refspec,
        ],
        allow_file,
        http_token,
        timeout,
        "git fetch pin",
    )?;
    let pinned_out = run_isolated_bytes(
        repo_root,
        ["rev-parse", "--verify", &format!("{pin_ref}^{{commit}}")],
        false,
        None,
        timeout,
        "verify pinned commit",
    )?;
    let pinned_str = String::from_utf8(pinned_out)
        .map_err(|_| ComparisonError::Incomplete("pinned rev-parse output not UTF-8".into()))?;
    let pinned = parse_commit_oid(&pinned_str, "verify pinned commit")?;
    if &pinned != expected_head {
        // Best-effort cleanup of the mismatched private pin ref; returning
        // `HeadMoved` remains the governing outcome even if cleanup fails.
        if let Err(cleanup_err) = delete_pin_ref_if_matching(repo_root, pin_ref, &pinned, timeout) {
            tracing::warn!(
                event = "contribution_pin_cleanup_failed",
                pin_ref,
                expected = %expected_head,
                observed = %pinned,
                error = %cleanup_err
            );
        }
        return Err(ComparisonError::HeadMoved {
            expected: expected_head.clone(),
            observed: pinned,
        });
    }
    Ok(())
}

/// Deletes `pin_ref` in `repo_root` only if it still points to `expected_oid`
/// (exact compare-and-delete, never releasing a winning pin that moved).
pub fn delete_pin_ref_if_matching(
    repo_root: &Path,
    pin_ref: &str,
    expected_oid: &CommitSha,
    timeout: Duration,
) -> Result<(), ComparisonError> {
    if !pin_ref.starts_with("refs/instrukt/") {
        return Err(ComparisonError::InvalidInput(format!(
            "refusing to delete non-private ref `{pin_ref}`"
        )));
    }
    let mut cmd = isolated_git(
        repo_root,
        ["update-ref", "-d", pin_ref, expected_oid.as_str()],
        false,
        None,
    );
    let output = crate::process::output(&mut cmd, None, timeout)
        .map_err(|err| ComparisonError::Incomplete(format!("delete pin ref: {err}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("cannot lock ref") || stderr.contains("does not exist") {
            return Ok(());
        }
        return Err(ComparisonError::Incomplete(format!(
            "delete pin ref failed: {}",
            stderr.trim()
        )));
    }
    Ok(())
}
