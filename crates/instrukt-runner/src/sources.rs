//! Event sources (`event-activation`, "Sources and reactions"): state read
//! on each tick and translated into instrukt's event vocabulary.
//!
//! - Watched upstream refs, read with `git ls-remote` (no API quota). The
//!   first observation of a ref records its revision; a later different
//!   revision is a change.
//! - Local main against remote main, with local git and no API call.
//! - The active integrate candidate: the fetched `origin/integrate` head
//!   while remote canonical main does not contain it.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::time::Duration;

use instrukt_core::config::{WatchPurpose, WatchedRef};
use instrukt_core::git::{self, GitError};
use instrukt_core::ids::{CommitSha, ProjectSlug};

use crate::event_log::DbEventLog;
use crate::events::Event;
use crate::events::{EventLog, EventLogError};
use crate::process::{Invocation, ProcessError};
use crate::state::{self, RunnerState, StateError};
use instrukt_core::state_db::rusqlite::params;
use jiff::Timestamp;

/// How long `git ls-remote` may take for one watched ref.
const LS_REMOTE_TIMEOUT: Duration = Duration::from_secs(60);

/// The remote whose branches are the project's canonical ones.
pub const CANONICAL_REMOTE: &str = "origin";

/// The branch integration candidates are pushed to.
pub const INTEGRATE_BRANCH: &str = "integrate";

/// Why a canonical checkout could not be mechanically fast-forwarded to
/// observed remote main.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncRefusal {
    LocalChanges,
    WrongBranch,
    Diverged,
    FastForwardFailed(String),
}

impl std::fmt::Display for SyncRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LocalChanges => f.write_str(
                "project checkout is dirty; preserve its changes and retry after their owner clears the checkout",
            ),
            Self::WrongBranch => f.write_str(
                "project checkout is not on canonical main; restore its intended placement before retrying",
            ),
            Self::Diverged => f.write_str(
                "local main is not an ancestor of remote main; preserve its history and reconcile in a reviewed worktree",
            ),
            Self::FastForwardFailed(detail) => write!(f, "fast-forward failed: {detail}"),
        }
    }
}

/// A source could not be read.
#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    #[error("`git ls-remote {remote} {git_ref}` in {dir}: {detail}")]
    LsRemote {
        dir: String,
        remote: String,
        git_ref: String,
        detail: String,
    },
    #[error("`git fetch {remote}` in {dir}: {detail}")]
    Fetch {
        dir: String,
        remote: String,
        detail: String,
    },
    #[error("cannot synchronize canonical checkout {dir}: {refusal}")]
    Sync { dir: String, refusal: SyncRefusal },
    #[error(transparent)]
    Process(#[from] ProcessError),
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    State(#[from] StateError),
    #[error(transparent)]
    Log(#[from] EventLogError),
}

/// Outcome of one outside-gated canonical-main observation attempt.
#[derive(Debug)]
pub enum MainObserveOutcome {
    Observed(MainObservation),
    Waiting { error: Option<SourceError> },
    Defect(SourceError),
}

/// The revision `git_ref` has on `remote`, as `git ls-remote` reports it;
/// `None` when the remote has no such ref.
pub fn ls_remote(
    root: &Path,
    remote: &str,
    git_ref: &str,
) -> Result<Option<CommitSha>, SourceError> {
    let done = Invocation::program("git", &["ls-remote", "--", remote, git_ref])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .cwd(root)
        .run(LS_REMOTE_TIMEOUT)?;
    if !done.success {
        return Err(SourceError::LsRemote {
            dir: root.display().to_string(),
            remote: remote.to_owned(),
            git_ref: git_ref.to_owned(),
            detail: done.stderr.trim().to_owned(),
        });
    }
    Ok(done
        .stdout
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .find(|(_, name)| *name == git_ref)
        .and_then(|(sha, _)| CommitSha::parse(sha).ok()))
}

fn is_contained_in_main(
    root: &Path,
    revision: &CommitSha,
    remote_main: &CommitSha,
) -> Result<bool, GitError> {
    if revision == remote_main {
        return Ok(true);
    }
    if !git::answers(root, ["cat-file", "-e", revision.as_str()])? {
        return Ok(false);
    }
    git::answers(
        root,
        [
            "merge-base",
            "--is-ancestor",
            revision.as_str(),
            remote_main.as_str(),
        ],
    )
}

/// The changes of `project`'s watched refs since the last tick.
/// Upstream watches emit `runner.upstream_changed` on revisions after the
/// first observation; integration watches emit `runner.branch_submitted` on
/// first observation and subsequent revisions not yet contained in remote
/// canonical main, clearing their stored observation when the remote branch
/// disappears. Events and observations commit together in one transaction.
pub fn upstream_changes(
    state: &RunnerState,
    log: &DbEventLog,
    project: &ProjectSlug,
    root: &Path,
    watched: &[WatchedRef],
    remote_main: Option<&CommitSha>,
    now: Timestamp,
) -> Result<(), SourceError> {
    let known = state
        .read(|conn, path| {
            let sql = state::sql(path);
            let mut statement = conn
                .prepare("SELECT remote, ref, revision FROM watched_refs WHERE project = ?1")
                .map_err(&sql)?;
            let rows = statement
                .query_map(params![project.as_str()], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
                .map_err(&sql)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(&sql)?;
            rows.into_iter()
                .map(|(remote, git_ref, revision)| {
                    let sha = CommitSha::parse(&revision).map_err(|e| state::invalid(path, e))?;
                    Ok((format!("{remote} {git_ref}"), sha))
                })
                .collect::<Result<BTreeMap<_, _>, StateError>>()
        })?
        .unwrap_or_default();
    let mut observations: Vec<(&WatchedRef, CommitSha, Option<Event>)> = Vec::new();
    let mut cleared: Vec<&WatchedRef> = Vec::new();
    for watch in watched {
        let key = format!("{} {}", watch.remote, watch.git_ref);
        match watch.purpose {
            WatchPurpose::Upstream => {
                let observed = match ls_remote(root, &watch.remote, &watch.git_ref) {
                    Ok(Some(sha)) => sha,
                    Ok(None) => {
                        tracing::warn!(event = "upstream_ref_absent", project = %project, remote = %watch.remote, git_ref = %watch.git_ref);
                        continue;
                    }
                    Err(err) => {
                        tracing::warn!(event = "upstream_unreadable", project = %project, remote = %watch.remote, git_ref = %watch.git_ref, error = %err);
                        continue;
                    }
                };
                match known.get(&key) {
                    Some(previous) if previous == &observed => continue,
                    Some(_) => {
                        let event = Event::UpstreamChanged {
                            project: project.clone(),
                            remote: watch.remote.clone(),
                            r#ref: watch.git_ref.clone(),
                            revision: observed.clone(),
                        };
                        observations.push((watch, observed, Some(event)));
                    }
                    None => {
                        tracing::info!(event = "upstream_ref_first_observed", project = %project, remote = %watch.remote, git_ref = %watch.git_ref, revision = %observed);
                        observations.push((watch, observed, None));
                    }
                }
            }
            WatchPurpose::Integration => {
                let Some(main_sha) = remote_main else {
                    continue;
                };
                let observed = match ls_remote(root, &watch.remote, &watch.git_ref) {
                    Ok(Some(sha)) => sha,
                    Ok(None) => {
                        if known.contains_key(&key) {
                            tracing::debug!(event = "integration_branch_absent", project = %project, remote = %watch.remote, git_ref = %watch.git_ref);
                            cleared.push(watch);
                        }
                        continue;
                    }
                    Err(err) => {
                        tracing::warn!(event = "integration_branch_unreadable", project = %project, remote = %watch.remote, git_ref = %watch.git_ref, error = %err);
                        continue;
                    }
                };
                if known.get(&key) == Some(&observed) {
                    continue;
                }
                match is_contained_in_main(root, &observed, main_sha) {
                    Ok(true) => {
                        tracing::debug!(event = "integration_branch_already_in_main", project = %project, remote = %watch.remote, git_ref = %watch.git_ref, revision = %observed);
                        observations.push((watch, observed, None));
                    }
                    Ok(false) => {
                        let event = Event::BranchSubmitted {
                            project: project.clone(),
                            remote: watch.remote.clone(),
                            r#ref: watch.git_ref.clone(),
                            revision: observed.clone(),
                        };
                        observations.push((watch, observed, Some(event)));
                    }
                    Err(err) => {
                        tracing::warn!(event = "integration_branch_ancestry_unreadable", project = %project, remote = %watch.remote, git_ref = %watch.git_ref, revision = %observed, error = %err);
                        continue;
                    }
                }
            }
        }
    }
    if observations.is_empty() && cleared.is_empty() {
        return Ok(());
    }
    state.write(|tx| {
        let path = state::db_path(tx);
        for watch in &cleared {
            tx.execute(
                "DELETE FROM watched_refs WHERE project = ?1 AND remote = ?2 AND ref = ?3",
                params![project.as_str(), watch.remote, watch.git_ref],
            )
            .map_err(state::sql(&path))?;
        }
        for (watch, observed, event) in &observations {
            if let Some(event) = event {
                log.append(tx, event)?;
            }
            tx.execute(
                "INSERT INTO watched_refs (project, remote, ref, revision, observed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (project, remote, ref) DO UPDATE SET revision = excluded.revision,
                    observed_at = excluded.observed_at",
                params![
                    project.as_str(),
                    watch.remote,
                    watch.git_ref,
                    observed.as_str(),
                    now.to_string()
                ],
            )
            .map_err(state::sql(&path))?;
        }
        Ok::<_, SourceError>(())
    })
}

/// What local git says about a project's main and its candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MainObservation {
    /// The canonical branch resolved for `CANONICAL_REMOTE` (including names
    /// with slashes).
    pub canonical_branch: String,
    pub remote_main: Option<CommitSha>,
    /// The active integrate candidate.
    pub candidate: Option<CommitSha>,
}

/// Reads the remote's current canonical main and
/// `integrate` heads, and the active candidate. The remote heads are the
/// remote's own answer (`git ls-remote`), never a tracking ref a fetch may
/// not have refreshed; the commits are then fetched into their tracking
/// refs so ancestry can be judged against them.
pub fn observe_main(root: &Path) -> Result<MainObservation, SourceError> {
    let branch = git::default_branch(root, CANONICAL_REMOTE)?;
    let (remote_main, integrate) = remote_heads(root, &branch)?;
    let candidate = match (integrate, &remote_main) {
        (Some(head), Some(main)) => {
            let promoted = git::succeeds(
                root,
                ["merge-base", "--is-ancestor", head.as_str(), main.as_str()],
            )?;
            (!promoted).then_some(head)
        }
        (Some(head), None) => Some(head),
        (None, _) => None,
    };
    Ok(MainObservation {
        canonical_branch: branch,
        remote_main,
        candidate,
    })
}

/// Observes remote canonical main through one attempt on `gate`, keyed by the
/// project's canonical remote (`project/instrukt/spec/domain/runner`,
/// *Mechanical canonical checkout maintenance*). Temporary unavailability
/// waits under the outside gate and is never returned as a defect.
pub fn observe_main_gated(root: &Path, gate: &instrukt_outside::Gate) -> MainObserveOutcome {
    let scope = canonical_remote_scope(root);
    let key = instrukt_outside::Key::new("git", [scope]);
    match gate.attempt(
        &key,
        &instrukt_outside::Settings::default(),
        || match observe_main(root) {
            Ok(observed) => instrukt_outside::Tried::Done(observed),
            Err(error) => classify_git_error(error),
        },
    ) {
        instrukt_outside::Attempted::Done(observed) => MainObserveOutcome::Observed(observed),
        instrukt_outside::Attempted::Wait { error, .. } => MainObserveOutcome::Waiting { error },
        instrukt_outside::Attempted::Defect(error) => MainObserveOutcome::Defect(error),
    }
}

fn canonical_remote_scope(root: &Path) -> String {
    match git::run(root, ["remote", "get-url", CANONICAL_REMOTE]) {
        Ok(url) => {
            let trimmed = url.trim();
            if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                instrukt_outside::http::redact_url(trimmed)
            } else {
                trimmed.to_owned()
            }
        }
        Err(_) => root.display().to_string(),
    }
}

fn classify_git_error(error: SourceError) -> instrukt_outside::Tried<MainObservation, SourceError> {
    match &error {
        SourceError::Process(ProcessError::Timeout { .. }) => instrukt_outside::Tried::Unavailable(
            instrukt_outside::Unavailable {
                reason: instrukt_outside::Reason::TimedOut,
                extent: instrukt_outside::Extent::Scope,
                named: None,
            },
            error,
        ),
        SourceError::LsRemote { detail, .. } | SourceError::Fetch { detail, .. } => {
            if let Some(reason) = classify_git_remote_stderr(detail) {
                instrukt_outside::Tried::Unavailable(
                    instrukt_outside::Unavailable {
                        reason,
                        extent: instrukt_outside::Extent::Scope,
                        named: None,
                    },
                    error,
                )
            } else {
                instrukt_outside::Tried::Defect(error)
            }
        }
        _ => instrukt_outside::Tried::Defect(error),
    }
}

/// Classifies C-locale Git remote stderr under the Git service rules of
/// `project/instrukt/spec/domain/runner`: timeouts, DNS/host resolution or
/// connection failures, and HTTP `429` or `5xx` answers are temporary
/// unavailability; every other failure is a defect (`None`).
pub(crate) fn classify_git_remote_stderr(stderr: &str) -> Option<instrukt_outside::Reason> {
    let lower = stderr.to_ascii_lowercase();
    if let Some(status) = extract_http_error_status(&lower) {
        return match status {
            429 => Some(instrukt_outside::Reason::RateLimited),
            500..=599 => Some(instrukt_outside::Reason::Unavailable {
                status: Some(status),
            }),
            _ => None,
        };
    }
    if lower.contains("timed out") {
        return Some(instrukt_outside::Reason::TimedOut);
    }
    const UNREACHABLE_MARKERS: &[&str] = &[
        "could not resolve host",
        "could not resolve hostname",
        "temporary failure in name resolution",
        "name or service not known",
        "nodename nor servname provided",
        "failed to connect to",
        "couldn't connect to server",
        "could not connect to server",
        "connection refused",
        "connection reset by peer",
        "network is unreachable",
        "no route to host",
    ];
    if UNREACHABLE_MARKERS
        .iter()
        .any(|marker| lower.contains(marker))
    {
        return Some(instrukt_outside::Reason::Unreachable);
    }
    None
}

fn extract_http_error_status(lower: &str) -> Option<u16> {
    for prefix in ["returned error: ", "http ", "status "] {
        let mut rest = lower;
        while let Some(pos) = rest.find(prefix) {
            let after = &rest[pos + prefix.len()..];
            let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
            if digits.len() == 3
                && let Ok(code) = digits.parse::<u16>()
                && (400..=599).contains(&code)
            {
                return Some(code);
            }
            rest = after;
        }
    }
    None
}

/// Current dependency-update heads, selected by literal project prefixes.
/// Branch discovery uses Git just like canonical-head observation, without API quota.
pub(crate) fn dependency_heads(
    root: &Path,
    prefixes: &[String],
) -> Result<Vec<(String, CommitSha)>, SourceError> {
    if prefixes.is_empty() {
        return Ok(Vec::new());
    }
    let done = Invocation::program("git", &["ls-remote", "--heads", "--", CANONICAL_REMOTE])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .cwd(root)
        .run(LS_REMOTE_TIMEOUT)?;
    if !done.success {
        return Err(SourceError::LsRemote {
            dir: root.display().to_string(),
            remote: CANONICAL_REMOTE.to_owned(),
            git_ref: "refs/heads/*".to_owned(),
            detail: done.stderr,
        });
    }
    let mut heads = Vec::new();
    for (sha, branch) in done.stdout.lines().filter_map(|line| line.split_once('\t')) {
        let Some(branch) = branch.strip_prefix("refs/heads/") else {
            continue;
        };
        if prefixes.iter().any(|prefix| branch.starts_with(prefix)) {
            let sha = CommitSha::parse(sha).map_err(|error| SourceError::LsRemote {
                dir: root.display().to_string(),
                remote: CANONICAL_REMOTE.to_owned(),
                git_ref: branch.to_owned(),
                detail: error.to_string(),
            })?;
            heads.push((branch.to_owned(), sha));
        }
    }
    Ok(heads)
}

/// Outcome of synchronizing a project's canonical checkout against observed
/// remote main.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MainSyncOutcome {
    /// Canonical main was already at remote main (or no remote main exists).
    UpToDate,
    /// Canonical main fast-forwarded from `previous` to `head`.
    Advanced {
        previous: CommitSha,
        head: CommitSha,
    },
}

/// Advance the canonical checkout mechanically; Git's post-merge hook publishes
/// the new docs and hands its revision to blueprint. Never switch or force a checkout.
pub fn synchronize_main(
    root: &Path,
    observed: &MainObservation,
) -> Result<MainSyncOutcome, SourceError> {
    let Some(remote) = &observed.remote_main else {
        return Ok(MainSyncOutcome::UpToDate);
    };
    let branch = git::default_branch(root, CANONICAL_REMOTE)?;
    let local = git::run(
        root,
        ["rev-parse", "--verify", &format!("refs/heads/{branch}")],
    )?;
    if local == remote.as_str() {
        return Ok(MainSyncOutcome::UpToDate);
    }
    let previous = CommitSha::parse(&local).map_err(|error| {
        SourceError::Git(GitError::Failed {
            dir: root.to_path_buf(),
            args: format!("rev-parse --verify refs/heads/{branch}"),
            status: "invalid commit sha".into(),
            stderr: error.to_string(),
        })
    })?;
    let refused = |refusal: SyncRefusal| SourceError::Sync {
        dir: root.display().to_string(),
        refusal,
    };
    if !git::succeeds(
        root,
        ["merge-base", "--is-ancestor", &local, remote.as_str()],
    )? {
        return Err(refused(SyncRefusal::Diverged));
    }
    let sym = git::run_output(root, ["symbolic-ref", "--quiet", "--short", "HEAD"])?;
    match sym.status.code() {
        Some(0) => {
            let checked_out = String::from_utf8_lossy(&sym.stdout);
            if checked_out.trim() != branch {
                return Err(refused(SyncRefusal::WrongBranch));
            }
        }
        Some(1) => return Err(refused(SyncRefusal::WrongBranch)),
        _ => {
            return Err(SourceError::Git(GitError::Failed {
                dir: root.to_path_buf(),
                args: "symbolic-ref --quiet --short HEAD".into(),
                status: sym.status.to_string(),
                stderr: String::from_utf8_lossy(&sym.stderr).trim().to_owned(),
            }));
        }
    }
    let status = read_porcelain_status(root).map_err(|error| match error {
        GitError::Failed { status, .. } => refused(SyncRefusal::FastForwardFailed(format!(
            "working-tree status check refused by git ({status})"
        ))),
        other => SourceError::Git(other),
    })?;
    if status.has_malformed_record
        || status
            .entries
            .iter()
            .any(|entry| !entry.is_untracked() || !entry.utf8_valid)
    {
        return Err(refused(SyncRefusal::LocalChanges));
    }
    if !status.entries.is_empty() {
        let blocking = blocking_entries(root, status, &local, remote.as_str()).map_err(
            |error| match error {
                GitError::Failed { status, .. } => refused(SyncRefusal::FastForwardFailed(
                    format!("incoming-path diff check refused by git ({status})"),
                )),
                other => SourceError::Git(other),
            },
        )?;
        if !blocking.is_empty() {
            return Err(refused(SyncRefusal::LocalChanges));
        }
    }
    git::run(
        root,
        [
            "merge",
            "--ff-only",
            "--no-overwrite-ignore",
            remote.as_str(),
        ],
    )
    .map_err(|error| refused(SyncRefusal::FastForwardFailed(error.to_string())))?;
    tracing::info!(event = "canonical_checkout_advanced", dir = %root.display(), commit = %remote);
    Ok(MainSyncOutcome::Advanced {
        previous,
        head: remote.clone(),
    })
}

/// One parsed entry from `git status --porcelain=v1 -z --untracked-files=all`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PorcelainEntry {
    pub(crate) index_status: u8,
    pub(crate) worktree_status: u8,
    pub(crate) path: String,
    pub(crate) orig_path: Option<String>,
    pub(crate) utf8_valid: bool,
}

impl PorcelainEntry {
    pub(crate) fn is_untracked(&self) -> bool {
        self.index_status == b'?' && self.worktree_status == b'?'
    }
}

/// Parsed output of `git status --porcelain=v1 -z --untracked-files=all`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PorcelainStatus {
    pub(crate) entries: Vec<PorcelainEntry>,
    /// True if any non-empty porcelain record was malformed; callers treat
    /// this as blocking (fail closed).
    pub(crate) has_malformed_record: bool,
}

/// Reads working-tree status in NUL-delimited porcelain v1 format, including
/// every untracked file path.
pub(crate) fn read_porcelain_status(root: &Path) -> Result<PorcelainStatus, GitError> {
    let bytes = git::run_bytes(
        root,
        ["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )?;
    Ok(parse_porcelain_z(&bytes))
}

/// Parses `git status --porcelain=v1 -z` bytes.
pub(crate) fn parse_porcelain_z(bytes: &[u8]) -> PorcelainStatus {
    let mut records = bytes.split(|b| *b == 0);
    let mut entries = Vec::new();
    let mut has_malformed_record = false;
    while let Some(rec) = records.next() {
        if rec.is_empty() {
            continue;
        }
        if rec.len() < 4 || rec[2] != b' ' {
            has_malformed_record = true;
            continue;
        }
        let x = rec[0];
        let y = rec[1];
        let path_bytes = &rec[3..];
        let (path, mut utf8_valid) = match std::str::from_utf8(path_bytes) {
            Ok(text) => (text.to_owned(), true),
            Err(_) => (String::from_utf8_lossy(path_bytes).into_owned(), false),
        };
        let orig_path = if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') {
            records.next().map(|orig| match std::str::from_utf8(orig) {
                Ok(text) => text.to_owned(),
                Err(_) => {
                    utf8_valid = false;
                    String::from_utf8_lossy(orig).into_owned()
                }
            })
        } else {
            None
        };
        entries.push(PorcelainEntry {
            index_status: x,
            worktree_status: y,
            path,
            orig_path,
            utf8_valid,
        });
    }
    PorcelainStatus {
        entries,
        has_malformed_record,
    }
}

/// Returns the subset of `status.entries` that block fast-forwarding
/// `local_head` to `remote_main`: all tracked, staged, unmerged, or
/// non-UTF-8 entries, plus untracked entries that collide (exact path or
/// directory/file prefix) with incoming paths in `local_head..remote_main`.
pub(crate) fn blocking_entries(
    root: &Path,
    status: PorcelainStatus,
    local_head: &str,
    remote_main: &str,
) -> Result<Vec<PorcelainEntry>, GitError> {
    let mut blocking = Vec::new();
    let mut untracked = Vec::new();
    for entry in status.entries {
        if entry.is_untracked() && entry.utf8_valid {
            untracked.push(entry);
        } else {
            blocking.push(entry);
        }
    }
    if untracked.is_empty() {
        return Ok(blocking);
    }
    let Some(incoming) = incoming_diff_paths(root, local_head, remote_main)? else {
        // Non-UTF-8 incoming path: fail closed by treating all untracked
        // entries as blocking.
        blocking.extend(untracked);
        return Ok(blocking);
    };
    let index = IncomingPathIndex::new(&incoming, repo_ignores_case(root));
    for entry in untracked {
        if index.collides(&entry.path) {
            blocking.push(entry);
        }
    }
    Ok(blocking)
}

/// Paths present in `remote_main` that differ from `local_head` (added,
/// modified, or type-changed — excluding purely deleted paths, which cannot
/// collide with untracked files when no tracked changes are present).
/// Returns `Ok(None)` if any incoming path is not valid UTF-8.
fn incoming_diff_paths(
    root: &Path,
    local_head: &str,
    remote_main: &str,
) -> Result<Option<Vec<String>>, GitError> {
    let bytes = git::run_bytes(
        root,
        [
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            "--diff-filter=d",
            local_head,
            remote_main,
        ],
    )?;
    let mut paths = Vec::new();
    for rec in bytes.split(|b| *b == 0) {
        if rec.is_empty() {
            continue;
        }
        let Ok(path) = std::str::from_utf8(rec) else {
            return Ok(None);
        };
        paths.push(path.to_owned());
    }
    Ok(Some(paths))
}

/// Whether the repository configures case-insensitive path matching
/// (`core.ignorecase = true`, e.g., on APFS/HFS+ macOS filesystems).
/// Fails closed to `true` if the config value cannot be read cleanly.
fn repo_ignores_case(root: &Path) -> bool {
    match git::run_output(root, ["config", "--type=bool", "--get", "core.ignorecase"]) {
        Ok(out) => match out.status.code() {
            Some(0) => String::from_utf8_lossy(&out.stdout).trim() == "true",
            // Exit 1 means the key is unset; Git defaults core.ignorecase to false.
            Some(1) => false,
            _ => true,
        },
        Err(_) => true,
    }
}

/// Index of incoming committed paths for exact and directory/file prefix
/// collision checks against untracked working-tree paths.
struct IncomingPathIndex {
    exact: HashSet<String>,
    ancestors: HashSet<String>,
    ignore_case: bool,
}

impl IncomingPathIndex {
    fn new(incoming: &[String], ignore_case: bool) -> Self {
        let mut exact = HashSet::with_capacity(incoming.len());
        let mut ancestors = HashSet::new();
        for raw in incoming {
            let normalized = normalize_path(raw, ignore_case);
            if normalized.is_empty() {
                continue;
            }
            for (idx, byte) in normalized.bytes().enumerate() {
                if byte == b'/' {
                    ancestors.insert(normalized[..idx].to_owned());
                }
            }
            exact.insert(normalized);
        }
        Self {
            exact,
            ancestors,
            ignore_case,
        }
    }

    fn collides(&self, untracked: &str) -> bool {
        let normalized = normalize_path(untracked, self.ignore_case);
        if normalized.is_empty() {
            return true;
        }
        if self.exact.contains(&normalized) || self.ancestors.contains(&normalized) {
            return true;
        }
        for (idx, byte) in normalized.bytes().enumerate() {
            if byte == b'/' && self.exact.contains(&normalized[..idx]) {
                return true;
            }
        }
        false
    }
}

fn normalize_path(path: &str, ignore_case: bool) -> String {
    let trimmed = path.trim_end_matches('/');
    if ignore_case {
        trimmed.to_lowercase()
    } else {
        trimmed.to_owned()
    }
}

/// How many times a sample of the remote's heads is taken before the
/// tick gives the observation up.
const SAMPLE_ATTEMPTS: u32 = 3;

/// What follows a sampling attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sampling {
    /// The sampled commits are available locally; judge them.
    Observed,
    /// A sampled commit could not be fetched (the ref moved on); sample
    /// again.
    Resample,
    /// The bound is spent; this tick's observation failed and the next
    /// tick retries.
    GiveUp,
}

/// The step after attempt `attempt` (from 1) whose sampled commits were
/// `fetched` or not.
pub fn after_sample(attempt: u32, fetched: bool) -> Sampling {
    match (fetched, attempt < SAMPLE_ATTEMPTS) {
        (true, _) => Sampling::Observed,
        (false, true) => Sampling::Resample,
        (false, false) => Sampling::GiveUp,
    }
}

/// The canonical remote's current heads of `branch` and `integrate`, as
/// it answers now; `(None, None)` when the project has no canonical remote.
/// The sampled commits themselves — never whatever the branch names by the
/// time of a later fetch — are fetched and recorded in the tracking refs,
/// so the commits judged are exactly the commits observed. A sampled
/// commit that is no longer available is sampled afresh, a bounded number
/// of times.
fn remote_heads(
    root: &Path,
    branch: &str,
) -> Result<(Option<CommitSha>, Option<CommitSha>), SourceError> {
    let remotes = git::run(root, ["remote"])?;
    if !remotes
        .lines()
        .any(|remote| remote.trim() == CANONICAL_REMOTE)
    {
        return Ok((None, None));
    }
    let mut attempt = 1;
    loop {
        let (main, integrate) = sample(root, branch)?;
        if main.is_none() {
            return Err(SourceError::LsRemote {
                dir: root.display().to_string(),
                remote: CANONICAL_REMOTE.to_owned(),
                git_ref: format!("refs/heads/{branch}"),
                detail: format!("remote `{CANONICAL_REMOTE}` has no `refs/heads/{branch}`"),
            });
        }
        let sampled: Vec<&CommitSha> = main.iter().chain(integrate.iter()).collect();
        let fetched = fetch_commits(root, &sampled)?;
        match after_sample(attempt, fetched) {
            Sampling::Observed => {
                for (sha, name) in [(&main, branch), (&integrate, INTEGRATE_BRANCH)] {
                    if let Some(sha) = sha {
                        git::run(
                            root,
                            [
                                "update-ref",
                                &format!("refs/remotes/{CANONICAL_REMOTE}/{name}"),
                                sha.as_str(),
                            ],
                        )?;
                    }
                }
                return Ok((main, integrate));
            }
            Sampling::Resample => {
                tracing::debug!(event = "remote_heads_resampled", attempt);
                attempt += 1;
            }
            Sampling::GiveUp => {
                tracing::warn!(event = "remote_heads_unstable", attempts = attempt, dir = %root.display());
                return Err(SourceError::LsRemote {
                    dir: root.display().to_string(),
                    remote: CANONICAL_REMOTE.to_owned(),
                    git_ref: format!("refs/heads/{branch} refs/heads/{INTEGRATE_BRANCH}"),
                    detail: format!(
                        "the sampled heads kept moving before they could be fetched ({attempt} attempts); the next tick observes again"
                    ),
                });
            }
        }
    }
}

/// One `git ls-remote` sample of the canonical branch and `integrate`.
fn sample(
    root: &Path,
    branch: &str,
) -> Result<(Option<CommitSha>, Option<CommitSha>), SourceError> {
    let main_ref = format!("refs/heads/{branch}");
    let integrate_ref = format!("refs/heads/{INTEGRATE_BRANCH}");
    let done = Invocation::program(
        "git",
        &[
            "ls-remote",
            "--",
            CANONICAL_REMOTE,
            &main_ref,
            &integrate_ref,
        ],
    )
    .env("GIT_TERMINAL_PROMPT", "0")
    .env("LC_ALL", "C")
    .cwd(root)
    .run(LS_REMOTE_TIMEOUT)?;
    if !done.success {
        return Err(SourceError::LsRemote {
            dir: root.display().to_string(),
            remote: CANONICAL_REMOTE.to_owned(),
            git_ref: format!("{main_ref} {integrate_ref}"),
            detail: done.stderr.trim().to_owned(),
        });
    }
    let head = |name: &str| {
        done.stdout
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .find(|(_, listed)| *listed == name)
            .and_then(|(sha, _)| CommitSha::parse(sha).ok())
    };
    Ok((head(&main_ref), head(&integrate_ref)))
}

/// Makes `commits` available locally, fetching by object id those not
/// present yet; `Ok(false)` ONLY when the remote indicates a sampled commit
/// is no longer advertised/served (ref moved), while transport/auth/other
/// fetch failures return `Err(SourceError::Fetch { .. })`.
fn fetch_commits(root: &Path, commits: &[&CommitSha]) -> Result<bool, SourceError> {
    let mut missing = Vec::new();
    for commit in commits {
        // `cat-file -e` on a full id answers presence without resolving a
        // name: any failure means the object is not here (yet).
        let present = git::run_output(root, ["cat-file", "-e", commit.as_str()])?
            .status
            .success();
        if !present {
            missing.push(commit.as_str());
        }
    }
    if missing.is_empty() {
        return Ok(true);
    }
    let mut args = vec![
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-write-fetch-head",
        "--",
        CANONICAL_REMOTE,
    ];
    args.extend(missing.iter().copied());
    let fetched = Invocation::program("git", &args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .cwd(root)
        .run(LS_REMOTE_TIMEOUT)?;
    if fetched.success {
        return Ok(true);
    }
    let stderr = fetched.stderr.trim();
    if is_moved_ref_stderr(stderr) {
        tracing::debug!(event = "sampled_commit_unfetchable", stderr = %stderr);
        return Ok(false);
    }
    Err(SourceError::Fetch {
        dir: root.display().to_string(),
        remote: CANONICAL_REMOTE.to_owned(),
        detail: stderr.to_owned(),
    })
}

fn is_moved_ref_stderr(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("not our ref")
        || lower.contains("unadvertised object")
        || lower.contains("couldn't find remote ref")
        || lower.contains("no such ref")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabling_dependency_observation_needs_no_remote() {
        let dir = tempfile::tempdir().unwrap();
        assert!(dependency_heads(dir.path(), &[]).unwrap().is_empty());
    }

    #[test]
    fn a_sample_that_cannot_be_fetched_is_retaken_then_given_up_at_the_bound() {
        assert_eq!(after_sample(1, true), Sampling::Observed);
        assert_eq!(after_sample(1, false), Sampling::Resample);
        assert_eq!(after_sample(SAMPLE_ATTEMPTS - 1, false), Sampling::Resample);
        assert_eq!(after_sample(SAMPLE_ATTEMPTS, false), Sampling::GiveUp);
        assert_eq!(after_sample(SAMPLE_ATTEMPTS, true), Sampling::Observed);
    }

    #[test]
    fn git_remote_stderr_rules_separate_temporary_unavailability_from_defects() {
        assert_eq!(
            classify_git_remote_stderr(
                "fatal: unable to access 'https://github.com/org/repo.git/': Could not resolve host: github.com"
            ),
            Some(instrukt_outside::Reason::Unreachable)
        );
        assert_eq!(
            classify_git_remote_stderr(
                "fatal: unable to access 'http://127.0.0.1:9/repo.git/': Failed to connect to 127.0.0.1 port 9: Connection refused"
            ),
            Some(instrukt_outside::Reason::Unreachable)
        );
        assert_eq!(
            classify_git_remote_stderr(
                "fatal: unable to access 'https://github.com/org/repo.git/': Operation timed out after 30001 milliseconds"
            ),
            Some(instrukt_outside::Reason::TimedOut)
        );
        assert_eq!(
            classify_git_remote_stderr(
                "error: RPC failed; HTTP 429 curl 22 The requested URL returned error: 429"
            ),
            Some(instrukt_outside::Reason::RateLimited)
        );
        assert_eq!(
            classify_git_remote_stderr(
                "fatal: unable to access 'https://github.com/org/repo.git/': The requested URL returned error: 503"
            ),
            Some(instrukt_outside::Reason::Unavailable { status: Some(503) })
        );
        assert_eq!(
            classify_git_remote_stderr(
                "fatal: unable to access 'https://github.com/org/repo.git/': The requested URL returned error: 403"
            ),
            None
        );
        assert_eq!(
            classify_git_remote_stderr(
                "remote: Repository not found.\nfatal: repository not found"
            ),
            None
        );
        assert_eq!(
            classify_git_remote_stderr(
                "fatal: Authentication failed for 'https://github.com/org/repo.git/'"
            ),
            None
        );
        assert!(is_moved_ref_stderr(
            "fatal: remote error: upload-pack: not our ref deadbeef"
        ));
        assert!(is_moved_ref_stderr(
            "error: Server does not allow request for unadvertised object deadbeef"
        ));
        assert!(!is_moved_ref_stderr(
            "fatal: unable to access 'http://127.0.0.1:9/repo.git/': Connection refused"
        ));
    }

    #[test]
    fn incoming_path_index_detects_exact_prefix_trailing_slash_and_case_collisions() {
        let incoming = vec![
            "README.md".to_owned(),
            "docs/global/README.md".to_owned(),
            "dir/nested/file.txt".to_owned(),
            "replaced_dir".to_owned(),
        ];

        let sensitive = IncomingPathIndex::new(&incoming, false);
        assert!(!sensitive.collides("docs/global/index.yaml"));
        assert!(!sensitive.collides("docs/local/index.yaml"));
        assert!(!sensitive.collides("replaced_dir_sibling.txt"));
        assert!(!sensitive.collides("readme.md"));
        assert!(sensitive.collides("README.md"));
        assert!(sensitive.collides("dir"));
        assert!(sensitive.collides("dir/"));
        assert!(sensitive.collides("dir/nested"));
        assert!(sensitive.collides("dir/nested/"));
        assert!(sensitive.collides("replaced_dir/child.txt"));
        assert!(sensitive.collides("replaced_dir/a/b.txt"));
        assert!(sensitive.collides(""));

        let insensitive = IncomingPathIndex::new(&incoming, true);
        assert!(insensitive.collides("readme.md"));
        assert!(insensitive.collides("Docs/Global/readme.md"));
        assert!(insensitive.collides("DIR/Nested/"));
        assert!(insensitive.collides("REPLACED_DIR/child.txt"));
        assert!(!insensitive.collides("Docs/Global/index.yaml"));
    }

    #[test]
    fn parse_porcelain_z_marks_malformed_and_non_utf8_records_fail_closed() {
        let ok = parse_porcelain_z(b" M a.txt\0?? b.txt\0");
        assert!(!ok.has_malformed_record);
        assert_eq!(ok.entries.len(), 2);
        assert!(!ok.entries[0].is_untracked());
        assert!(ok.entries[1].is_untracked());
        assert!(ok.entries[1].utf8_valid);

        let malformed = parse_porcelain_z(b"bad\0");
        assert!(malformed.has_malformed_record);
        assert!(malformed.entries.is_empty());

        let non_utf8 = parse_porcelain_z(b"?? \xff.txt\0");
        assert!(!non_utf8.has_malformed_record);
        assert_eq!(non_utf8.entries.len(), 1);
        assert!(non_utf8.entries[0].is_untracked());
        assert!(!non_utf8.entries[0].utf8_valid);
    }
}
