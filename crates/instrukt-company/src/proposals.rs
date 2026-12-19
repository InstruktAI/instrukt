//! Knowledge proposals (`project/instrukt/spec/domain/company`, Knowledge
//! proposal): which commits a company's conversation sessions make in the
//! company's repository were asked for by an administrator of the company,
//! recorded once each commit is made, and whether a head is an admitted
//! proposal, which the runner carries to review and integration with no
//! person moving it.
//!
//! The recording reads the speaker of the committing session's turn in
//! progress through [`crate::conversations::speaker`], the lookup every
//! speaker decision of this context uses. Nothing the agent writes makes a
//! commit a proposal. Admission compares recorded facts and paths; it judges
//! no text.

mod _store;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use instrukt_core::config::{
    COMPANY_DOCUMENT, CONFIG_FILE_NAME, CompanyIdentity, Configuration, Env,
};
use instrukt_core::git;
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_runner::interfaces::{
    CompanyError, ProposalSource, ProposalStoreCondition, UnestablishedProposal,
};
use instrukt_runner::mcp::Speaker;
use instrukt_runner::runtime::RuntimeRegistry;
use jiff::Timestamp;

use crate::conversations::SpeakerError;
use _store::Recorded;
use _store::{Asked, Entry};

/// How long the recording asks the speaker lookup again after a retryable error
/// before it records the commit unestablished.
const SPEAKER_RETRY: Duration = Duration::from_secs(5);

/// Maximum per-attempt live observation timeout so >=2 attempts fit inside `SPEAKER_RETRY`.
const SPEAKER_ATTEMPT_CAP: Duration = Duration::from_secs(3);

/// The pause between two speaker lookups.
const SPEAKER_PAUSE: Duration = Duration::from_millis(250);

/// The remote whose tracking branches a proposal's head and the canonical
/// branch are read from.
const REMOTE: &str = "origin";

/// What the speaker lookup's answer makes of a commit in the repository of
/// the company `company`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SpeakerDecision {
    /// No proposal: no speaker, another company's, or no administrator.
    NotAProposal,
    /// An administrator of the company asked for it.
    Proposal(Speaker),
    /// A transient lookup failure that may succeed on retry.
    Retry(String),
    /// A deterministic refusal that will not clear on retry.
    Failed(String),
}

/// Decides what `answer`, the speaker lookup's, makes of a commit in the
/// repository of `company`. An administrator is admitted in a direct
/// message and a channel alike. Retryable errors (`Unbound`,
/// `RuntimeObservation`, `Store`) are retried; deterministic errors abort
/// immediately without spinning.
fn decide_speaker(
    answer: Result<Option<Speaker>, SpeakerError>,
    company: &ProjectSlug,
) -> SpeakerDecision {
    match answer {
        Ok(None) => SpeakerDecision::NotAProposal,
        Ok(Some(speaker)) if speaker.company != *company || !speaker.is_admin => {
            SpeakerDecision::NotAProposal
        }
        Ok(Some(speaker)) => SpeakerDecision::Proposal(speaker),
        Err(error) if error.is_retryable() => SpeakerDecision::Retry(error.to_string()),
        Err(error) => SpeakerDecision::Failed(error.to_string()),
    }
}

/// Whether a head is an admitted proposal, and if not, why.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Admission {
    /// The head satisfies the source's admission rules and every path it
    /// changes is company knowledge.
    Admitted,
    /// It adds no commit to the canonical branch.
    NothingToAdmit,
    /// This commit is no recorded proposal.
    NotAProposal(String),
    /// This path is no company knowledge.
    OutsideKnowledge(PathBuf),
}

/// One changed path and its git entry modes across `canonical...head`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ChangedPath {
    path: PathBuf,
    old_mode: String,
    new_mode: String,
}

fn is_regular_git_mode(mode: &str) -> bool {
    matches!(mode, "100644" | "100755")
}

fn is_regular_change_mode(old_mode: &str, new_mode: &str) -> bool {
    is_regular_git_mode(new_mode) || (new_mode == "000000" && is_regular_git_mode(old_mode))
}

/// Company-owned admission rule for `sources/<64 lowercase ASCII hex>.yaml`
/// beside `publication::is_company_knowledge`: checks path shape and git entry
/// mode only (never file contents), refusing nested paths, symlinks (`120000`),
/// submodules (`160000`), and non-regular modes while admitting regular adds,
/// modifies, and clean deletions of regular files.
fn is_company_source_record(path: &Path, old_mode: &str, new_mode: &str) -> bool {
    let mut components = path.components();
    let (Some(Component::Normal(dir)), Some(Component::Normal(file)), None) =
        (components.next(), components.next(), components.next())
    else {
        return false;
    };
    if dir != "sources" {
        return false;
    }
    let Some(name) = file.to_str() else {
        return false;
    };
    let Some(hex) = name.strip_suffix(".yaml") else {
        return false;
    };
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return false;
    }
    is_regular_change_mode(old_mode, new_mode)
}

/// Admits regular-file changes to root company configuration (`company.yaml`,
/// `instrukt.yaml`) for trusted human pull requests, refusing symlinks and
/// submodules.
fn is_company_config_file(path: &Path, old_mode: &str, new_mode: &str) -> bool {
    (path == Path::new(COMPANY_DOCUMENT) || path == Path::new(CONFIG_FILE_NAME))
        && is_regular_change_mode(old_mode, new_mode)
}

/// Parses NUL-delimited `git diff --raw --no-renames -z` output into
/// `(old_mode, new_mode, path)` entries without quoting ambiguity.
fn parse_raw_diff_z(output: &str) -> Result<Vec<ChangedPath>, String> {
    if output.is_empty() {
        return Ok(Vec::new());
    }
    let mut tokens = output.split('\0');
    let mut entries = Vec::new();
    while let Some(meta) = tokens.next() {
        if meta.is_empty() {
            if tokens.next().is_some() {
                return Err("malformed git diff --raw -z output: unexpected empty record".into());
            }
            break;
        }
        let Some(rest) = meta.strip_prefix(':') else {
            return Err(format!(
                "malformed git diff --raw -z metadata header: `{meta}`"
            ));
        };
        let fields: Vec<&str> = rest.split_whitespace().collect();
        if fields.len() < 5 {
            return Err(format!(
                "malformed git diff --raw -z metadata fields: `{meta}`"
            ));
        }
        let old_mode = fields[0].to_owned();
        let new_mode = fields[1].to_owned();
        let Some(path) = tokens.next().filter(|p| !p.is_empty()) else {
            return Err(format!(
                "malformed git diff --raw -z output: missing path after `{meta}`"
            ));
        };
        entries.push(ChangedPath {
            path: PathBuf::from(path),
            old_mode,
            new_mode,
        });
    }
    Ok(entries)
}

/// Decides whether a head adding `commits` to the canonical branch and
/// changing `changes` satisfies the non-empty-diff and company path guard.
/// When `allow_config` is `true` (trusted human pull requests only), regular-file
/// changes to `company.yaml` and `instrukt.yaml` are admitted alongside company
/// knowledge and `sources/<64-hex>.yaml`.
fn paths_admission(commits: &[String], changes: &[ChangedPath], allow_config: bool) -> Admission {
    if commits.is_empty() {
        return Admission::NothingToAdmit;
    }
    match changes.iter().find(|change| {
        !instrukt_core::publication::is_company_knowledge(&change.path)
            && !is_company_source_record(&change.path, &change.old_mode, &change.new_mode)
            && !(allow_config
                && is_company_config_file(&change.path, &change.old_mode, &change.new_mode))
    }) {
        Some(change) => Admission::OutsideKnowledge(change.path.clone()),
        None => Admission::Admitted,
    }
}

/// Decides whether a head adding `commits` to the canonical branch and
/// changing `changes` satisfies the non-empty-diff and strict company-knowledge
/// (plus `sources/<64-hex>.yaml` regular-file) path guard.
#[cfg(test)]
fn knowledge_paths_admission(commits: &[String], changes: &[ChangedPath]) -> Admission {
    paths_admission(commits, changes, false)
}

/// Decides whether a head adding `commits` to the canonical branch and
/// changing `changes` is admitted for a trusted human pull request (company
/// knowledge, `sources/<64-hex>.yaml`, plus regular-file `company.yaml` and
/// `instrukt.yaml`).
fn trusted_human_paths_admission(commits: &[String], changes: &[ChangedPath]) -> Admission {
    paths_admission(commits, changes, true)
}

/// Decides whether a head adding `commits` to the canonical branch and
/// changing `changes` is admitted as a recorded local proposal, given what the
/// store recorded.
fn admission(
    commits: &[String],
    recorded: &BTreeMap<String, Recorded>,
    changes: &[ChangedPath],
) -> Admission {
    if commits.is_empty() {
        return Admission::NothingToAdmit;
    }
    if let Some(commit) = commits
        .iter()
        .find(|commit| recorded.get(*commit) != Some(&Recorded::Proposal))
    {
        return Admission::NotAProposal(commit.clone());
    }
    paths_admission(commits, changes, false)
}

/// What the repository says of one recorded commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Holding {
    /// The remote-tracking canonical branch contains it.
    pub contained: bool,
    /// A local branch, a remote-tracking branch or a worktree's `HEAD`
    /// holds it.
    pub held: bool,
}

/// The recorded commits a recording retires: each the remote-tracking
/// canonical branch contains, or nothing holds any more.
fn retired(facts: &[(String, Holding)]) -> Vec<String> {
    facts
        .iter()
        .filter(|(_, holding)| holding.contained || !holding.held)
        .map(|(commit, _)| commit.clone())
        .collect()
}

/// The company's recording of each commit made in its repository, which
/// the `post-commit` hook run invokes. It decides everything and never
/// fails the commit.
pub struct Recording {
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    runtimes: RuntimeRegistry,
}

impl Recording {
    /// A recording that stamps each entry with `clock`'s time and asks the
    /// committing turn's speaker through the adapter `runtimes` supplies for
    /// the selected runtime.
    pub fn new(clock: Arc<dyn Fn() -> Timestamp + Send + Sync>, runtimes: RuntimeRegistry) -> Self {
        Self { clock, runtimes }
    }

    /// Records the commit just made at `root` as a knowledge proposal when
    /// an administrator of the repository's company asked for it in the
    /// committing session's turn, or as unestablished when the speaker
    /// cannot be established. `env` is the hook's environment, which the
    /// committing session's is. A failure is reported to the log and on
    /// `stderr`, the commit's standard error, and leaves the commit
    /// unrecorded, waiting for a person.
    pub fn record(&self, home: &Home, root: &Path, env: &Env, stderr: &mut dyn Write) {
        match self.try_record(home, root, env, stderr) {
            Ok(()) => {}
            Err(Unrecorded::Store(cause)) => report(
                stderr,
                Severity::Defect,
                "knowledge_proposal_store_failed",
                "the knowledge-proposal store could not record the commit, so it waits for a person",
                &cause,
            ),
            Err(Unrecorded::Other(cause)) => report(
                stderr,
                Severity::Warning,
                "knowledge_proposal_not_recorded",
                "the commit is not recorded as a knowledge proposal and waits for a person",
                &cause,
            ),
        }
    }

    fn try_record(
        &self,
        home: &Home,
        root: &Path,
        env: &Env,
        stderr: &mut dyn Write,
    ) -> Result<(), Unrecorded> {
        let other = |error: &dyn std::fmt::Display| Unrecorded::Other(error.to_string());
        if !instrukt_core::publication::is_company_repository(root).map_err(|e| other(&e))? {
            return Ok(());
        }
        let inspection = home.clone();
        let global = Configuration::load_global(&inspection).map_err(|e| other(&e))?;
        let Some(session) = global.caller(env).map_err(|e| other(&e))? else {
            return Ok(());
        };
        let identity = identity(root).map_err(Unrecorded::Other)?;
        let runtime = global.runner_runtime().map_err(|e| other(&e))?;
        let adapter = self
            .runtimes
            .adapter(runtime.name(), env)
            .map_err(|e| other(&e))?;
        let first = Instant::now();
        let asked = loop {
            let remaining = SPEAKER_RETRY
                .saturating_sub(first.elapsed())
                .max(Duration::from_millis(1));
            let timeout = remaining.min(SPEAKER_ATTEMPT_CAP);
            let answer = crate::conversations::speaker_within(
                &inspection,
                &session,
                adapter.as_ref(),
                timeout,
            );
            match decide_speaker(answer, &identity.key) {
                SpeakerDecision::NotAProposal => return Ok(()),
                SpeakerDecision::Proposal(speaker) => break (Some(speaker), None),
                SpeakerDecision::Retry(cause)
                    if first.elapsed() + SPEAKER_PAUSE < SPEAKER_RETRY =>
                {
                    tracing::warn!(
                        event = "knowledge_proposal_speaker_retry",
                        session = %session,
                        cause = %cause,
                        "the speaker of the committing turn could not be established; asking again"
                    );
                    std::thread::sleep(SPEAKER_PAUSE);
                }
                SpeakerDecision::Retry(cause) | SpeakerDecision::Failed(cause) => {
                    break (None, Some(cause));
                }
            }
        };
        let commit = head(root).map_err(Unrecorded::Other)?;
        let entry = match asked {
            (Some(speaker), _) => Entry {
                company: identity.key.clone(),
                commit,
                branch: branch(root),
                connector: speaker.connector.clone(),
                conversation: speaker.conversation.clone(),
                session: session.to_string(),
                recorded_at: (self.clock)(),
                asked: Asked::Administrator {
                    identity: speaker.identity.clone(),
                    name: speaker.name.clone(),
                    is_direct: speaker.is_direct,
                },
            },
            (None, cause) => {
                let cause = cause.unwrap_or_default();
                report(
                    stderr,
                    Severity::Warning,
                    "knowledge_proposal_unestablished",
                    "the speaker of the committing turn could not be established, so the commit is recorded unestablished and waits for a person",
                    &cause,
                );
                Entry {
                    company: identity.key.clone(),
                    commit,
                    branch: branch(root),
                    connector: None,
                    conversation: None,
                    session: session.to_string(),
                    recorded_at: (self.clock)(),
                    asked: Asked::Unestablished { cause },
                }
            }
        };
        // Write the commit's atomic JSON file first (failing closed on an
        // unmigrated legacy database or store error without running retirement),
        // then unlink any standing commits retired by the repository's refs.
        _store::write_entry(home, &entry).map_err(|e| Unrecorded::Store(e.to_string()))?;
        let retired_count =
            match retirement(home, &identity.key, root, &entry.commit).and_then(|retire| {
                let count = retire.len();
                _store::retire(home, &identity.key, &retire)
                    .map(|()| count)
                    .map_err(|e| e.to_string())
            }) {
                Ok(count) => count,
                Err(cause) => {
                    report(
                        stderr,
                        Severity::Warning,
                        "knowledge_proposal_retirement_skipped",
                        "no recorded proposal was retired this time",
                        &cause,
                    );
                    0
                }
            };
        let outcome = match entry.asked {
            Asked::Administrator { .. } => "proposal",
            Asked::Unestablished { .. } => "unestablished",
        };
        tracing::info!(
            event = "knowledge_proposal_recorded",
            company = %entry.company,
            commit = %entry.commit,
            outcome,
            retired = retired_count,
            "a commit was recorded in the knowledge-proposal store"
        );
        Ok(())
    }
}

/// Why a commit was left unrecorded.
enum Unrecorded {
    /// The local proposal store could not be opened or written: a defect of
    /// the part, not an outage (`project/instrukt/spec/domain/company`).
    Store(String),
    /// Anything else the recording could not establish.
    Other(String),
}

/// How a report is logged: a recoverable condition, or a defect to fix.
#[derive(Clone, Copy)]
enum Severity {
    Warning,
    Defect,
}

impl instrukt_core::interfaces::ProposalRecording for Recording {
    fn record(&self, home: &Home, root: &Path, env: &Env, stderr: &mut dyn Write) {
        Recording::record(self, home, root, env, stderr);
    }
}

/// Reports `summary`, fixed words, with its `cause` to the log under
/// `event`, the cause as a field of its own, and as one line on the commit's
/// standard error.
fn report(
    stderr: &mut dyn Write,
    severity: Severity,
    event: &'static str,
    summary: &'static str,
    cause: &str,
) {
    match severity {
        Severity::Warning => tracing::warn!(event, cause, "{summary}"),
        Severity::Defect => tracing::error!(event, cause, "{summary}"),
    }
    if let Err(error) = writeln!(stderr, "instrukt: {summary}: {cause}") {
        tracing::debug!(event = "knowledge_proposal_report_unwritten", error = %error);
    }
}

/// The company identity the repository at `root` declares in its project
/// layer.
fn identity(root: &Path) -> Result<CompanyIdentity, String> {
    let path = root.join(CONFIG_FILE_NAME);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    };
    instrukt_core::config::company_identity(bytes.as_deref()).map_err(|e| e.to_string())
}

fn head(root: &Path) -> Result<CommitSha, String> {
    let text = git::run(root, ["rev-parse", "HEAD"]).map_err(|e| e.to_string())?;
    CommitSha::parse(text.trim()).map_err(|e| e.to_string())
}

/// The branch the commit was made on; `None` on a detached `HEAD`.
fn branch(root: &Path) -> Option<String> {
    git::run(root, ["branch", "--show-current"])
        .ok()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
}

/// The remote-tracking canonical branch, when the repository has fetched
/// one.
fn canonical(root: &Path) -> Result<Option<String>, String> {
    let branch = git::default_branch(root, REMOTE).map_err(|e| e.to_string())?;
    let reference = format!("refs/remotes/{REMOTE}/{branch}");
    let exists = git::succeeds(
        root,
        ["show-ref", "--verify", "--quiet", reference.as_str()],
    )
    .map_err(|e| e.to_string())?;
    Ok(exists.then_some(reference))
}

/// Whether `commit` is an object the repository holds.
fn present(root: &Path, commit: &str) -> Result<bool, String> {
    git::answers(root, ["cat-file", "-e", &format!("{commit}^{{commit}}")])
        .map_err(|e| e.to_string())
}

fn contains(root: &Path, commit: &str, descendant: &str) -> Result<bool, String> {
    git::answers(root, ["merge-base", "--is-ancestor", commit, descendant])
        .map_err(|e| e.to_string())
}

/// Every worktree's `HEAD` commit.
fn worktree_heads(root: &Path) -> Result<Vec<String>, String> {
    let listing = git::run(root, ["worktree", "list", "--porcelain"]).map_err(|e| e.to_string())?;
    Ok(listing
        .lines()
        .filter_map(|line| line.strip_prefix("HEAD "))
        .map(|sha| sha.trim().to_owned())
        .collect())
}

/// What the repository at `root` says of `commit`.
fn holding(
    root: &Path,
    commit: &str,
    canonical: Option<&str>,
    heads: &[String],
) -> Result<Holding, String> {
    if !present(root, commit)? {
        return Ok(Holding {
            contained: false,
            held: false,
        });
    }
    let contained = match canonical {
        Some(canonical) => contains(root, commit, canonical)?,
        None => false,
    };
    let refs = git::run(
        root,
        [
            "for-each-ref",
            "--count=1",
            "--format=%(refname)",
            "--contains",
            commit,
            "refs/heads",
            "refs/remotes",
        ],
    )
    .map_err(|e| e.to_string())?;
    let mut held = !refs.trim().is_empty();
    for head in heads {
        if held {
            break;
        }
        held = contains(root, commit, head)?;
    }
    Ok(Holding { contained, held })
}

/// The recorded commits of `company` (excluding `keep`) a recording now retires.
fn retirement(
    home: &Home,
    company: &ProjectSlug,
    root: &Path,
    keep: &CommitSha,
) -> Result<Vec<String>, String> {
    let recorded = _store::read(home, company).map_err(|e| e.to_string())?;
    if recorded.is_empty() {
        return Ok(Vec::new());
    }
    let canonical = canonical(root)?;
    let heads = worktree_heads(root)?;
    let mut facts = Vec::new();
    for commit in recorded
        .keys()
        .filter(|commit| commit.as_str() != keep.as_str())
    {
        facts.push((
            commit.clone(),
            holding(root, commit, canonical.as_deref(), &heads)?,
        ));
    }
    Ok(retired(&facts))
}

fn lookup_error(error: impl std::fmt::Display) -> CompanyError {
    CompanyError(error.to_string())
}

/// Whether `head` is an admitted proposal of the company repository at
/// `root`, against its remote-tracking canonical branch, for `source`.
pub(crate) fn admitted(
    home: &Home,
    root: &Path,
    head: &CommitSha,
    source: ProposalSource,
) -> Result<bool, CompanyError> {
    let identity = identity(root).map_err(lookup_error)?;
    let Some(canonical) = canonical(root).map_err(lookup_error)? else {
        return Ok(false);
    };
    let range = format!("{canonical}..{head}");
    let commits: Vec<String> = git::run(root, ["rev-list", range.as_str()])
        .map_err(lookup_error)?
        .lines()
        .map(str::to_owned)
        .collect();
    let changed = format!("{canonical}...{head}");
    let raw = git::run(
        root,
        ["diff", "--raw", "--no-renames", "-z", changed.as_str()],
    )
    .map_err(lookup_error)?;
    let changes = parse_raw_diff_z(&raw).map_err(lookup_error)?;
    let decision = match source {
        ProposalSource::Recorded => {
            let recorded = _store::read(home, &identity.key).map_err(lookup_error)?;
            admission(&commits, &recorded, &changes)
        }
        ProposalSource::TrustedHumanPullRequest => {
            trusted_human_paths_admission(&commits, &changes)
        }
    };
    Ok(decision == Admission::Admitted)
}

/// The unestablished entries of the company repository at `root` whose
/// commit a remote-tracking branch holds.
pub(crate) fn unestablished(
    home: &Home,
    root: &Path,
) -> Result<Vec<UnestablishedProposal>, CompanyError> {
    let identity = identity(root).map_err(lookup_error)?;
    let recorded = _store::read(home, &identity.key).map_err(lookup_error)?;
    let mut found = Vec::new();
    for (commit, recorded) in recorded {
        let Recorded::Unestablished(cause) = recorded else {
            continue;
        };
        if !present(root, &commit).map_err(lookup_error)? {
            continue;
        }
        let remotes = git::run(
            root,
            [
                "for-each-ref",
                "--count=1",
                "--format=%(refname)",
                "--contains",
                commit.as_str(),
                "refs/remotes",
            ],
        )
        .map_err(lookup_error)?;
        if remotes.trim().is_empty() {
            continue;
        }
        found.push(UnestablishedProposal {
            company: identity.key.clone(),
            commit: CommitSha::parse(&commit).map_err(lookup_error)?,
            cause,
        });
    }
    Ok(found)
}

/// The condition of the proposal store of the company repository at `root`,
/// derived without mutating disk.
pub(crate) fn condition(home: &Home, root: &Path) -> Result<ProposalStoreCondition, CompanyError> {
    let identity = identity(root).map_err(lookup_error)?;
    Ok(_store::condition(home, &identity.key))
}

pub(crate) use _store::LegacyProposalStore;

/// Legacy per-company `knowledge-proposals.db` / sidecar / lock files waiting
/// for backup-first migration at the upgrade boundary.
pub(crate) fn pending_legacy_stores(home: &Home) -> Result<Vec<LegacyProposalStore>, CompanyError> {
    _store::pending_legacy_stores(home).map_err(lookup_error)
}

/// Migrates every pending row of `company`'s legacy `knowledge-proposals.db`
/// into per-commit JSON files and removes the retired database, sidecar, and
/// lock files.
pub(crate) fn migrate_legacy_store(
    home: &Home,
    company: &ProjectSlug,
) -> Result<usize, CompanyError> {
    _store::migrate_legacy_store(home, company).map_err(lookup_error)
}
