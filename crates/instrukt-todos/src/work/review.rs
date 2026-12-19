//! Review evidence for exact commits no todo's record carries
//! (`project/instrukt/spec/feature/work/github-apps`, Review evidence,
//! Admission of review evidence, Review evidence storage): head verdicts
//! with their versions, exemptions, and the answer runner and workflow read
//! on a commit.

mod _admission;
mod _candidate;
pub(crate) mod _coreview;
pub(crate) mod _coreview_store;
mod _legacy;
mod _moment;
mod _publication;
mod _publication_pass;
mod _publication_store;
mod _recognition;
mod _store;
mod _transfer;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use instrukt_core::git;
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug, SessionRef};
use instrukt_runner::state::RunnerState;
use jiff::Timestamp;

pub use _coreview::{
    CoreviewObservation, ObservedPull, OwnerApproveMode, OwnerApproveRequest, PendingCoreviewInput,
    PendingCoreviewSurface, ReadContextEntry, ReadCoreviewItem, ReviewReadResult,
    ReviewReplyOutcome, ReviewReplyRequest, confirm_coreview_handovers,
    observe_pull_coreview_for_project, read_review_inputs, record_owner_approval, reply_review,
};
pub use _coreview_store::{
    GateCause, OwnerApprovalRecord, OwnerApprovalSourceKind, PullHeadRecord, ReviewGateRecord,
    head_lacks_owner_approval, maintain_coreview_lifecycle, prune_coreview_state,
};
pub use _legacy::review_migration;
pub use _moment::Moment;
#[cfg(test)]
pub(crate) use _publication::BODY_LIMIT;
pub use _publication::Published;
pub(crate) use _publication::shortened;
pub use _store::Derived;
pub use _transfer::Statement;

use _store::Held;

use crate::evidence::ContentDigest;

/// The remote whose canonical branch evidence is judged against.
const REMOTE: &str = "origin";

/// A review's outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Verdict {
    Approve,
    NeedsWork,
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Approve => "approve",
            Verdict::NeedsWork => "needs_work",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "approve" => Some(Verdict::Approve),
            "needs_work" => Some(Verdict::NeedsWork),
            _ => None,
        }
    }
}

/// Where a head verdict is on this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// It is the commit's verdict here.
    Stands,
    /// An export handed it off.
    HandedOff,
    /// An import set it aside for another.
    SetAside,
}

impl Standing {
    pub fn as_str(self) -> &'static str {
        match self {
            Standing::Stands => "stands",
            Standing::HandedOff => "handed_off",
            Standing::SetAside => "set_aside",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "stands" => Some(Standing::Stands),
            "handed_off" => Some(Standing::HandedOff),
            "set_aside" => Some(Standing::SetAside),
            _ => None,
        }
    }
}

/// One version of a head verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub number: u64,
    pub verdict: Verdict,
    /// The SHA-256 of the report as supplied: the version's name.
    pub name: ContentDigest,
    pub report: String,
    pub reviewer: SessionRef,
    /// The session that entered the verdict on the reviewer's behalf.
    pub entered_by: Option<SessionRef>,
    /// The pinned base the review started from.
    pub base: CommitSha,
    pub base_on_canonical: bool,
    /// The review request it answers.
    pub request: Option<u64>,
    /// The reviewed commits that name no authoring session.
    pub unattributed: Vec<CommitSha>,
    pub moment: Moment,
    pub recorded_at: Timestamp,
    /// The computer it was recorded on.
    pub recorded_on: String,
}

/// One head verdict of a commit with its versions, oldest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settlement {
    pub standing: Standing,
    /// What handed it off or set it aside.
    pub cause: Option<String>,
    pub changed_at: Timestamp,
    pub versions: Vec<Version>,
}

/// A commit's exemption.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exemption {
    pub commit: CommitSha,
    pub basis: String,
    pub declared_by: Option<SessionRef>,
    /// Whether the commit names an authoring session.
    pub names_session: bool,
    pub recorded_at: Timestamp,
    pub recorded_on: String,
}

/// Everything this computer holds of a commit's review evidence.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommitEvidence {
    pub settlements: Vec<Settlement>,
    pub exemption: Option<Exemption>,
    /// Its derived approval: standing, or withdrawn with the commit found
    /// uncovered.
    pub derived: Option<Derived>,
}

impl CommitEvidence {
    /// Whether the commit carries a verdict here: a head verdict that
    /// stands, or a derived approval that was not withdrawn
    /// (`github-apps`, Review evidence).
    pub fn carries_verdict(&self) -> bool {
        self.current().is_some() || self.derived.as_ref().is_some_and(|d| d.withdrawn.is_none())
    }

    /// The current version of the head verdict that stands here.
    pub fn current(&self) -> Option<&Version> {
        self.settlements
            .iter()
            .find(|settlement| settlement.standing == Standing::Stands)
            .and_then(|settlement| settlement.versions.last())
    }
}

/// A review command was refused or could not complete.
#[derive(Debug, thiserror::Error)]
pub enum ReviewError {
    #[error("{0}")]
    Refused(String),
    #[error(
        "legacy review store {} still exists; run `instrukt install` to back up and migrate it into state/instrukt.db",
        .0.display()
    )]
    LegacyStorePresent(PathBuf),
    #[error("the review evidence store holds an unreadable {0}")]
    Record(String),
    #[error(transparent)]
    Store(#[from] instrukt_core::state_db::StoreError),
    #[error(transparent)]
    Sql(#[from] instrukt_core::state_db::rusqlite::Error),
    #[error(transparent)]
    Git(#[from] git::GitError),
    #[error(transparent)]
    Runner(#[from] instrukt_runner::review::ReviewReadError),
    #[error(transparent)]
    Machine(#[from] instrukt_core::machine::MachineError),
}

fn refused(message: impl Into<String>) -> ReviewError {
    ReviewError::Refused(message.into())
}

/// A project's repository as review evidence reads it.
#[derive(Debug, Clone)]
pub struct ReviewProject {
    pub slug: ProjectSlug,
    pub root: PathBuf,
}

impl ReviewProject {
    /// The full id of commit `text` in this repository; refused otherwise.
    fn commit(&self, text: &str) -> Result<CommitSha, ReviewError> {
        let not_here = || {
            refused(format!(
                "`{text}` is not the full id of a commit in project {}'s repository; give the 40-character commit id",
                self.slug
            ))
        };
        let sha = CommitSha::parse(text).map_err(|_| not_here())?;
        // `rev-parse --verify --quiet` exits 1 for an id the repository does
        // not hold or that names no commit; `cat-file -e` exits 128 there.
        let object = format!("{sha}^{{commit}}");
        if !git::succeeds(
            &self.root,
            ["rev-parse", "--verify", "--quiet", object.as_str()],
        )? {
            return Err(not_here());
        }
        Ok(sha)
    }

    /// The canonical branch as this checkout knows it: the remote-tracking
    /// branch when it exists, else the local one.
    fn canonical(&self) -> Result<String, ReviewError> {
        let branch = git::default_branch(&self.root, REMOTE)?;
        let remote = format!("refs/remotes/{REMOTE}/{branch}");
        Ok(
            if git::succeeds(
                &self.root,
                ["rev-parse", "--verify", "--quiet", remote.as_str()],
            )? {
                remote
            } else {
                branch
            },
        )
    }

    /// Whether this repository holds `commit`: evidence is kept for commits
    /// it does not hold, as an import may bring them or `git gc` may prune
    /// an unmerged one.
    fn holds(&self, commit: &CommitSha) -> Result<bool, ReviewError> {
        Ok(git::succeeds(
            &self.root,
            ["cat-file", "-e", commit.as_str()],
        )?)
    }

    /// Whether a branch of the project, local or fetched from the remote,
    /// still reaches `commit`.
    fn reached(&self, commit: &CommitSha) -> Result<bool, ReviewError> {
        let remote = format!("refs/remotes/{REMOTE}");
        Ok(!git::run(
            &self.root,
            [
                "for-each-ref",
                "--count=1",
                "--format=%(refname)",
                "--contains",
                commit.as_str(),
                "refs/heads",
                remote.as_str(),
            ],
        )?
        .trim()
        .is_empty())
    }

    fn contains(&self, ancestor: &str, descendant: &str) -> Result<bool, ReviewError> {
        Ok(git::succeeds(
            &self.root,
            ["merge-base", "--is-ancestor", ancestor, descendant],
        )?)
    }

    fn merge_base(&self, a: &str, b: &str) -> Result<Option<CommitSha>, ReviewError> {
        let output = git::run_output(&self.root, ["merge-base", a, b])?;
        Ok(output
            .status
            .success()
            .then(|| CommitSha::parse(String::from_utf8_lossy(&output.stdout).trim()).ok())
            .flatten())
    }

    /// Each commit after `base` up to `head` with the sessions its
    /// `Session:` trailers name.
    fn sessions_in(
        &self,
        base: &CommitSha,
        head: &CommitSha,
    ) -> Result<Vec<(CommitSha, Vec<String>)>, ReviewError> {
        if base == head {
            commit_sessions(&self.root, &["-1", head.as_str()])
        } else {
            commit_sessions(&self.root, &[&format!("{base}..{head}")])
        }
    }

    /// The sessions `commit`'s `Session:` trailers name.
    fn sessions_of(&self, commit: &CommitSha) -> Result<Vec<String>, ReviewError> {
        Ok(commit_sessions(&self.root, &["-1", commit.as_str()])?
            .into_iter()
            .next()
            .map(|(_, sessions)| sessions)
            .unwrap_or_default())
    }
}

/// The commits selected by Git and the sessions named in their trailers.
pub(crate) fn commit_sessions(
    root: &Path,
    revisions: &[&str],
) -> Result<Vec<(CommitSha, Vec<String>)>, ReviewError> {
    let mut args = vec![
        "log",
        "--format=%H%x1f%(trailers:key=Session,valueonly,separator=%x1e)%x1d",
    ];
    args.extend(revisions);
    let text = git::run(root, args)?;
    text.split('\u{1d}')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            let (sha, sessions) = entry.split_once('\u{1f}').unwrap_or((entry, ""));
            let sha = CommitSha::parse(sha.trim())
                .map_err(|_| ReviewError::Record(format!("commit id `{sha}` from git")))?;
            let sessions = sessions
                .split('\u{1e}')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            Ok((sha, sessions))
        })
        .collect()
}

/// A head verdict offered for recording.
#[derive(Debug, Clone)]
pub struct RecordRequest {
    pub head: String,
    pub base: String,
    pub verdict: Verdict,
    pub report: String,
    /// The calling session, when one resolves.
    pub caller: Option<SessionRef>,
}

/// What a recording admitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded {
    pub head: CommitSha,
    pub version: u64,
    pub name: ContentDigest,
    pub moment: Moment,
    pub base: CommitSha,
    pub reviewer: SessionRef,
    pub recorded_at: Timestamp,
}

/// Admits and records a head verdict (`instrukt review record`). Every read
/// that may wait happens before `state/writer.lock` is taken; the transaction
/// reads the commit's state again and writes the verdict version in
/// `state/instrukt.db`.
pub fn record(
    home: &Home,
    project: &ReviewProject,
    request: &RecordRequest,
    presence: &dyn instrukt_runner::review::SessionPresence,
    clock: &dyn Fn() -> Timestamp,
) -> Result<Recorded, ReviewError> {
    use instrukt_runner::review::PresenceAnswer;
    let head = project.commit(&request.head)?;
    let Some(reviewer) = request.caller.clone() else {
        return Err(refused(
            "no session resolves for this caller; record a verdict from the reviewing agent session the selected runtime recognises",
        ));
    };
    if request.report.trim().is_empty() {
        return Err(refused(
            "the report is missing; supply the complete review report with --report",
        ));
    }
    let state = RunnerState::new(home);
    let requests = instrukt_runner::review::requests(&state, &project.slug, &head)?;
    let held = held_here(home, &project.slug, &head)?;
    let (canonical, pinned) = pinned_base(project, &head, &held, &requests)?;
    let report_name = ContentDigest::of(&request.report);
    let answers = match &held {
        Held::HandedOff { export } => return Err(handed_off(&head, export)),
        Held::Stands { current, .. } => {
            if project.contains(head.as_str(), &canonical)? {
                return Err(refused(format!(
                    "the canonical branch {canonical} already contains {head}; a verdict revision is admitted only before the commit reaches the canonical branch"
                )));
            }
            if current.verdict == request.verdict && current.name == report_name {
                return Err(refused(format!(
                    "revision of {head} changes neither verdict nor report; answers and rejected co-review points use `instrukt review reply` without recording a new version"
                )));
            }
            if current.reviewer != reviewer {
                match presence.presence(&current.reviewer.to_string()) {
                    PresenceAnswer::NotHeld => {}
                    PresenceAnswer::Held => {
                        return Err(refused(format!(
                            "{head} is settled by session {}'s verdict, which is still held by the runtime; see `instrukt review show {head}`",
                            current.reviewer
                        )));
                    }
                    PresenceAnswer::CannotSay => {
                        return Err(refused(format!(
                            "cannot confirm whether session {} is absent; failing closed on revision order for {head}",
                            current.reviewer
                        )));
                    }
                }
            }
            None
        }
        Held::Nothing => _admission::answered_request(&requests, &reviewer),
    };
    let Some(pinned) = pinned else {
        return Err(refused(format!(
            "{head} shares no history with the canonical branch {canonical}; there is no pinned base to review it from"
        )));
    };
    let base = project.commit(&request.base)?;
    if base != pinned && !project.contains(base.as_str(), pinned.as_str())? {
        return Err(refused(format!(
            "--base {base} is neither the pinned base {pinned} nor one of its ancestors; review from {pinned}"
        )));
    }
    let base_on_canonical = project.contains(pinned.as_str(), &canonical)?;
    let commits = project.sessions_in(&pinned, &head)?;
    let reviewer_ref = reviewer.to_string();
    let naming: Vec<String> = commits
        .iter()
        .filter(|(_, sessions)| sessions.contains(&reviewer_ref))
        .map(|(sha, _)| sha.to_string())
        .collect();
    if !naming.is_empty() {
        return Err(refused(format!(
            "session {reviewer} authored reviewed commits {}; the review needs a session none of them names",
            naming.join(", ")
        )));
    }
    let unattributed = commits
        .iter()
        .filter(|(_, sessions)| sessions.is_empty())
        .map(|(sha, _)| sha.clone())
        .collect();
    let recorded_on = instrukt_core::machine::machine_id(home)?.to_string();
    let aged = aged_history(home, project, clock())?;
    let mut db = _store::open(home)?;
    let recorded = db.write(|tx| {
        let now = clock();
        let held_now = _store::held(tx, &project.slug, &head)?;
        if held_now != held {
            return Err(refused(format!(
                "{head}'s verdict changed while this one was offered; see `instrukt review show {head}` and offer it again"
            )));
        }
        let (settlement_id, number, over) = match &held_now {
            Held::Stands {
                settlement,
                current,
            } => (*settlement, current.number + 1, Some(current.moment)),
            Held::Nothing => (_store::settle(tx, &project.slug, &head, now)?, 1, None),
            Held::HandedOff { export } => return Err(handed_off(&head, export)),
        };
        let version = Version {
            number,
            verdict: request.verdict,
            name: ContentDigest::of(&request.report),
            report: request.report.clone(),
            reviewer: reviewer.clone(),
            entered_by: None,
            base: pinned.clone(),
            base_on_canonical,
            request: answers,
            unattributed,
            moment: Moment::decided(now, over),
            recorded_at: now,
            recorded_on,
        };
        _store::add_version(tx, settlement_id, &version)?;
        _store::retire(tx, retention_cutoff(now), &aged)?;
        Ok::<_, ReviewError>(Recorded {
            head: head.clone(),
            version: number,
            name: version.name,
            moment: version.moment,
            base: version.base,
            reviewer: version.reviewer,
            recorded_at: version.recorded_at,
        })
    })?;
    tracing::info!(event = "review_verdict_admitted", project = %project.slug, head = %recorded.head, version = recorded.version, verdict = request.verdict.as_str(), request = ?answers);
    Ok(recorded)
}

/// What this computer holds of `head`'s verdict, read without a lock.
fn held_here(home: &Home, project: &ProjectSlug, head: &CommitSha) -> Result<Held, ReviewError> {
    Ok(match _store::reader(home)? {
        Some(conn) => _store::held(&conn, project, head)?,
        None => Held::Nothing,
    })
}

/// The canonical branch and the pinned base `head`'s verdict is admitted
/// against (`github-apps`, Admission of review evidence, Range): `None`
/// when the head shares no history with the canonical branch.
fn pinned_base(
    project: &ReviewProject,
    head: &CommitSha,
    held: &Held,
    requests: &[instrukt_runner::review::Request],
) -> Result<(String, Option<CommitSha>), ReviewError> {
    let canonical = project.canonical()?;
    let merge_base = project.merge_base(head.as_str(), &canonical)?;
    let pinned = _admission::pinned_base(held, requests, merge_base.as_ref());
    Ok((canonical, pinned))
}

fn handed_off(head: &CommitSha, export: &str) -> ReviewError {
    refused(format!(
        "{head}'s verdict was handed off by export {export}; record on the computer that imported it, or import here a file that carries the commit's verdict"
    ))
}

/// The cutoff before which history is retired: the work record's recovery
/// window.
pub(super) fn retention_cutoff(now: Timestamp) -> Timestamp {
    now.checked_sub(super::_session::RECOVERY_WINDOW)
        .unwrap_or(Timestamp::MIN)
}

/// The commits of `project` whose evidence aged past the retention period,
/// as git shows them to be history: those the canonical branch contains,
/// and those no branch reaches any more. A commit this repository does not
/// hold is reached by no branch.
fn aged_history(
    home: &Home,
    project: &ReviewProject,
    now: Timestamp,
) -> Result<_store::Aged, ReviewError> {
    let mut aged = _store::Aged::default();
    let Some(conn) = _store::reader(home)? else {
        return Ok(aged);
    };
    let canonical = project.canonical()?;
    for commit in _store::aged_commits(&conn, &project.slug, retention_cutoff(now))? {
        if !project.holds(&commit)? {
            aged.unreached.push((project.slug.clone(), commit));
        } else if project.contains(commit.as_str(), &canonical)? {
            aged.contained.push((project.slug.clone(), commit));
        } else if !project.reached(&commit)? {
            aged.unreached.push((project.slug.clone(), commit));
        }
    }
    Ok(aged)
}

/// An exemption offered for recording.
#[derive(Debug, Clone)]
pub struct ExemptRequest {
    pub commit: String,
    pub basis: String,
    pub caller: Option<SessionRef>,
}

/// Admits and records an exemption (`instrukt review exempt`).
pub fn exempt(
    home: &Home,
    project: &ReviewProject,
    request: &ExemptRequest,
    clock: &dyn Fn() -> Timestamp,
) -> Result<Exemption, ReviewError> {
    let commit = project.commit(&request.commit)?;
    if request.basis.trim().is_empty() {
        return Err(refused(
            "the basis is missing; state with --basis why the commit owes no independent review",
        ));
    }
    let canonical = project.canonical()?;
    if project.contains(commit.as_str(), &canonical)? {
        return Err(refused(format!(
            "the canonical branch {canonical} already contains {commit}; an exemption is recorded only for a commit it does not contain"
        )));
    }
    let authors = project.sessions_of(&commit)?;
    let caller = request.caller.as_ref().map(ToString::to_string);
    if !authors.is_empty() && !caller.as_ref().is_some_and(|c| authors.contains(c)) {
        return Err(refused(format!(
            "{commit} names its authoring session {}; only that session's exemption is admitted",
            authors.join(", ")
        )));
    }
    let exemption = Exemption {
        commit: commit.clone(),
        basis: request.basis.clone(),
        declared_by: request.caller.clone(),
        names_session: !authors.is_empty(),
        recorded_at: clock(),
        recorded_on: instrukt_core::machine::machine_id(home)?.to_string(),
    };
    let aged = aged_history(home, project, clock())?;
    let mut db = _store::open(home)?;
    db.write(|tx| {
        if let Some(held) = _store::exemption(tx, &project.slug, &commit)? {
            return Err(refused(format!(
                "{commit} is already exempted ({}); see `instrukt review show {commit}`",
                held.basis
            )));
        }
        _store::exempt(tx, &project.slug, &exemption)?;
        _store::retire(tx, retention_cutoff(exemption.recorded_at), &aged)?;
        Ok::<_, ReviewError>(())
    })?;
    tracing::info!(event = "review_exemption_admitted", project = %project.slug, commit = %commit, names_session = exemption.names_session);
    Ok(exemption)
}

/// What this computer holds of `commit`'s review evidence, read without a
/// lock.
pub fn evidence(
    home: &Home,
    project: &ProjectSlug,
    commit: &CommitSha,
) -> Result<CommitEvidence, ReviewError> {
    let mut evidence = CommitEvidence::default();
    if let Some(conn) = _store::reader(home)? {
        evidence.settlements = _store::settlements(&conn, project, commit)?;
        evidence.exemption = _store::exemption(&conn, project, commit)?;
        evidence.derived = _store::derived_of(&conn, project, commit)?;
    }
    Ok(evidence)
}

/// The derived approval of `candidate`, withdrawn or not.
fn derived_approval(
    home: &Home,
    project: &ProjectSlug,
    candidate: &CommitSha,
) -> Result<Option<Derived>, ReviewError> {
    match _store::reader(home)? {
        Some(conn) => _store::derived_of(&conn, project, candidate),
        None => Ok(None),
    }
}

/// Every derived approval of `project` that was not withdrawn.
fn standing_derived(home: &Home, project: &ProjectSlug) -> Result<Vec<Derived>, ReviewError> {
    match _store::reader(home)? {
        Some(conn) => _store::standing_derived(&conn, project),
        None => Ok(Vec::new()),
    }
}

/// The repository `root` of `project`, as review evidence reads it.
pub fn project(slug: ProjectSlug, root: &Path) -> ReviewProject {
    ReviewProject {
        slug,
        root: root.to_path_buf(),
    }
}

/// Work's answers for automatic review, as the runner asks them.
pub struct ReviewWork {
    home: Home,
    access: std::sync::Arc<super::GitHubAccess>,
    records: Option<std::sync::Arc<dyn crate::evidence::WorkEvidence>>,
    work: Option<std::sync::Arc<super::Work>>,
}

impl ReviewWork {
    /// Work's answers, reading todos' records through `records` when the
    /// todos module is available.
    pub fn new(
        home: Home,
        access: std::sync::Arc<super::GitHubAccess>,
        records: Option<std::sync::Arc<dyn crate::evidence::WorkEvidence>>,
    ) -> Self {
        Self {
            home,
            access,
            records,
            work: None,
        }
    }

    /// Attaches the full [`super::Work`] handle so automatic review can also
    /// run contributor pull-request intake on opted-in projects.
    pub fn with_work(mut self, work: std::sync::Arc<super::Work>) -> Self {
        self.work = Some(work);
        self
    }
}

struct ReviewCoreviewHandover {
    home: Home,
    project: ProjectSlug,
    pending_surfaces: Vec<_coreview::PendingCoreviewSurface>,
}

impl instrukt_runner::interfaces::CoreviewHandover for ReviewCoreviewHandover {
    fn confirm(
        self: Box<Self>,
        confirmed: &[instrukt_runner::interfaces::ConfirmedCoreviewWake],
    ) -> Result<(), String> {
        let set: BTreeSet<(u64, instrukt_runner::events::CoreviewSurface, String)> = confirmed
            .iter()
            .map(|c| (c.pull_request, c.surface_kind, c.comment_key.clone()))
            .collect();
        _coreview::confirm_coreview_handovers(
            &self.home,
            &self.project,
            &self.pending_surfaces,
            &set,
        )
        .map_err(|error| error.to_string())
    }
}

impl instrukt_runner::interfaces::AutomaticReview for ReviewWork {
    fn readiness(
        &self,
        repository: &str,
        now: Timestamp,
    ) -> instrukt_core::interfaces::ReviewReadiness {
        use instrukt_core::interfaces::AutomaticReviewReadiness as _;
        self.access.review_readiness(repository, now)
    }

    fn proposal_readiness(
        &self,
        repository: &str,
        now: Timestamp,
    ) -> instrukt_core::interfaces::ReviewReadiness {
        use instrukt_core::interfaces::ProposalReadiness as _;
        self.access.proposal_readiness(repository, now)
    }

    fn heads_pull(
        &self,
        repository: &str,
        head: &CommitSha,
        clock: &dyn Fn() -> Timestamp,
    ) -> instrukt_runner::interfaces::ProposalAnswer<bool> {
        super::_proposals::heads_pull(&self.access, repository, head, clock)
    }

    fn open_proposal(
        &self,
        proposal: &instrukt_runner::interfaces::ProposalPull<'_>,
        clock: &dyn Fn() -> Timestamp,
    ) -> instrukt_runner::interfaces::ProposalAnswer<instrukt_runner::interfaces::ProposalOpening>
    {
        super::_proposals::open(&self.access, proposal, clock)
    }

    fn observe_coreview(
        &self,
        project: &instrukt_runner::interfaces::ProjectRef,
        pulls: &[instrukt_runner::interfaces::CoreviewObservedPull],
        now: Timestamp,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<instrukt_runner::interfaces::CoreviewPass, String> {
        let review_project = self::project(project.slug.clone(), &project.root);
        let mut observed = Vec::new();
        for pull in pulls {
            let held = evidence(&self.home, &project.slug, &pull.head)
                .map_err(|error| error.to_string())?;
            let current = held.current();
            let base = pull
                .base
                .clone()
                .or_else(|| current.map(|version| version.base.clone()));
            let Some(base) = base else {
                continue;
            };
            let target_reviewer = current
                .map(|version| version.reviewer.clone())
                .or_else(|| pull.target_reviewer.clone());
            observed.push(_coreview::ObservedPull {
                pull_number: pull.pull_request,
                head: pull.head.clone(),
                base,
                todo_id: None,
                todo_slug: None,
                target_reviewer,
            });
        }
        let result = _coreview::observe_pull_coreview_for_project(
            &self.home,
            &review_project,
            &self.access,
            &observed,
            now,
            clock,
        )
        .map_err(|error| error.to_string())?;
        let wakes = result
            .wakes
            .into_iter()
            .map(|wake| instrukt_runner::interfaces::PendingCoreviewWake {
                pull_request: wake.pull_request,
                head: wake.head,
                base: wake.base,
                todo_slug: wake.todo_slug,
                comment_key: wake.comment_key,
                surface_kind: wake.surface_kind,
                thread_key: wake.thread_key,
                diff_path: wake.diff_path,
                diff_line: wake.diff_line,
                target_reviewer: wake.target_reviewer,
            })
            .collect();
        Ok(instrukt_runner::interfaces::CoreviewPass {
            wakes,
            handover: Box::new(ReviewCoreviewHandover {
                home: self.home.clone(),
                project: project.slug.clone(),
                pending_surfaces: result.pending_surfaces,
            }),
        })
    }

    fn approved_head(
        &self,
        project: &ProjectSlug,
        pull_request: u64,
        head: &CommitSha,
        owner_approval_required: bool,
    ) -> Result<Option<CommitSha>, String> {
        let held = evidence(&self.home, project, head).map_err(|error| error.to_string())?;
        let base = if let Some(version) = approving(&held) {
            Some(version.base.clone())
        } else if held.current().is_none()
            && let Some(derived) = held.derived.as_ref().filter(|d| d.withdrawn.is_none())
        {
            Some(CommitSha::parse(&derived.canonical).map_err(|error| error.to_string())?)
        } else {
            None
        };
        let Some(base) = base else {
            return Ok(None);
        };
        if _coreview_store::head_lacks_owner_approval(
            &self.home,
            project,
            pull_request,
            head,
            owner_approval_required,
        )
        .map_err(|error| error.to_string())?
        {
            return Ok(None);
        }
        Ok(Some(base))
    }

    fn identities(&self) -> Result<instrukt_runner::interfaces::ReviewIdentities, String> {
        self.access
            .review_identities()
            .map_err(|error| error.to_string())
    }

    fn todo_pulls(&self, project: &ProjectSlug) -> Result<std::collections::BTreeSet<u64>, String> {
        let read = instrukt_core::state_db::StateRead::open(&self.home)
            .map_err(|error| error.to_string())?;
        let Some(db) = read else {
            return Ok(std::collections::BTreeSet::new());
        };
        let mut statement = db
            .conn()
            .prepare(
                "SELECT r.pull_number FROM reflections r JOIN todos t ON t.id = r.todo_id
                 WHERE t.project = ?1 AND r.pull_number IS NOT NULL",
            )
            .map_err(|error| error.to_string())?;
        statement
            .query_map([project.as_str()], |row| row.get::<_, u64>(0))
            .map_err(|error| error.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|error| error.to_string())
    }

    fn carries_verdict(&self, project: &ProjectSlug, head: &CommitSha) -> Result<bool, String> {
        let evidence = evidence(&self.home, project, head).map_err(|error| error.to_string())?;
        Ok(evidence.carries_verdict())
    }

    fn needs_work(&self, project: &ProjectSlug, commit: &CommitSha) -> Result<bool, String> {
        Ok(evidence(&self.home, project, commit)
            .map_err(|error| error.to_string())?
            .current()
            .is_some_and(|version| version.verdict == Verdict::NeedsWork))
    }

    fn candidate_gate_holds(
        &self,
        project: &instrukt_runner::interfaces::ProjectRef,
        candidate: &CommitSha,
        owner_approval_required: bool,
    ) -> Result<Vec<instrukt_runner::events::HeldGateFact>, String> {
        _candidate::candidate_gate_holds(self, project, candidate, owner_approval_required)
    }

    fn candidate(
        &self,
        query: &instrukt_runner::interfaces::CandidateQuery<'_>,
        now: Timestamp,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<instrukt_runner::interfaces::CandidateFinding, String> {
        _candidate::candidate_finding(self, query, now, clock).map_err(|error| error.to_string())
    }

    fn derive_pull_head(
        &self,
        query: &instrukt_runner::interfaces::PullHeadQuery<'_>,
        now: Timestamp,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<bool, String> {
        _candidate::derive_pull_head(self, query, now, clock).map_err(|error| error.to_string())
    }

    fn has_owed_publications(
        &self,
        project: &instrukt_runner::interfaces::ProjectRef,
        eligible: &[(u64, CommitSha)],
        candidate: Option<&CommitSha>,
        trigger: &instrukt_runner::interfaces::PublishTrigger,
    ) -> Result<bool, String> {
        _publication_pass::has_owed_publications(self, project, eligible, candidate, trigger)
            .map_err(|error| error.to_string())
    }

    fn publish(
        &self,
        pass: &instrukt_runner::interfaces::PublishPass<'_>,
        now: Timestamp,
        clock: &dyn Fn() -> Timestamp,
    ) -> Result<BTreeSet<CommitSha>, String> {
        _publication_pass::publish(&self.home, &self.access, pass, now, clock)
            .map_err(|error| error.to_string())
    }

    fn adopted_pulls(&self, project: &ProjectSlug) -> Result<BTreeSet<u64>, String> {
        super::intake::IntakeStore::new(&self.home)
            .adopted_pulls(project)
            .map_err(|error| error.to_string())
    }

    fn has_owed_intake(
        &self,
        project: &ProjectSlug,
        outside_pulls: &[instrukt_runner::interfaces::IntakePull],
    ) -> Result<bool, String> {
        let pairs: Vec<(u64, CommitSha)> = outside_pulls
            .iter()
            .map(|p| (p.number, p.head.clone()))
            .collect();
        super::intake::IntakeStore::new(&self.home)
            .has_owed_work(project, &pairs)
            .map_err(|error| error.to_string())
    }

    fn run_intake_pass(
        &self,
        pass: &instrukt_runner::interfaces::IntakePass<'_>,
        now: Timestamp,
    ) -> Result<Vec<instrukt_runner::interfaces::OutsidePrEscalation>, String> {
        let Some(work) = &self.work else {
            return Ok(Vec::new());
        };
        let pulls: Vec<super::intake::ObservedOutsidePull> = pass
            .outside_pulls
            .iter()
            .map(|p| super::intake::ObservedOutsidePull {
                number: p.number,
                head: p.head.clone(),
            })
            .collect();
        let report = super::intake::run_pass(
            work,
            &super::intake::IntakeRunInput {
                project: pass.project,
                api_url: pass.api_url,
                repository: pass.repository,
                outside_pulls: &pulls,
                sweep: pass.sweep,
                notice_pulls: pass.notice_pulls,
            },
            now,
        )
        .map_err(|error| error.to_string())?;
        Ok(report
            .escalations
            .into_iter()
            .map(|e| instrukt_runner::interfaces::OutsidePrEscalation {
                pr_number: e.pr_number,
                head_sha: e.head_sha,
                proposal_digest: e.proposal_digest,
                pr_url: e.pr_url,
                screening_flagged: e.screening_flagged,
                recommendation: e.recommendation.as_str().to_owned(),
            })
            .collect())
    }
}

/// What an export handed off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exported {
    pub digest: String,
    pub verdicts: usize,
    pub exemptions: usize,
    pub derived: usize,
    pub gates: usize,
    pub owner_approvals: usize,
    pub pull_heads: usize,
}

/// Writes one snapshot of `project`'s review evidence that stands here to
/// `to` and hands its verdicts off (`instrukt review export`). The file is
/// complete on disk before the hand-off commits, all under
/// `state/writer.lock`.
pub fn export(
    home: &Home,
    project: &ReviewProject,
    to: &Path,
    now: Timestamp,
) -> Result<Exported, ReviewError> {
    let slug = &project.slug;
    let derived = standing_derived(home, slug)?
        .into_iter()
        .map(|approval| _transfer::ExportedDerived {
            candidate: approval.candidate.to_string(),
            canonical: approval.canonical,
            coverage: approval.coverage,
            name: approval.name.to_string(),
            moment: approval.moment.text(),
        })
        .collect();
    // Filter merged `review_pull_heads` via Git strictly outside `state/writer.lock`.
    let canonical = project.canonical()?;
    let merged_heads: BTreeSet<CommitSha> = match _store::reader(home)? {
        Some(conn) => {
            let mut merged = BTreeSet::new();
            for row in _coreview_store::load_pull_heads(&conn, slug)? {
                if project.holds(&row.head_commit)?
                    && project.contains(row.head_commit.as_str(), &canonical)?
                {
                    merged.insert(row.head_commit);
                }
            }
            merged
        }
        None => BTreeSet::new(),
    };
    let mut db = _store::open(home)?;
    let standing = _store::standing(db.conn(), slug)?;
    let exemptions = _store::exemptions(db.conn(), slug)?;
    let gates = _coreview_store::load_gates(db.conn(), slug)?;
    let owner_approvals = _coreview_store::load_owner_approvals(db.conn(), slug)?;
    let pull_heads: Vec<_> = _coreview_store::load_pull_heads(db.conn(), slug)?
        .into_iter()
        .filter(|row| !merged_heads.contains(&row.head_commit))
        .collect();
    let export = _transfer::Export {
        project: slug.to_string(),
        computer: instrukt_core::machine::machine_id(home)?.to_string(),
        written_at: now.to_string(),
        verdicts: standing
            .iter()
            .map(|(head, version)| _transfer::ExportedVerdict {
                head: head.to_string(),
                number: version.number,
                verdict: version.verdict.as_str().to_owned(),
                name: version.name.to_string(),
                report: version.report.clone(),
                reviewer: version.reviewer.to_string(),
                entered_by: version.entered_by.as_ref().map(ToString::to_string),
                base: version.base.to_string(),
                base_on_canonical: version.base_on_canonical,
                request: version.request,
                unattributed: version
                    .unattributed
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
                moment: version.moment.text(),
                recorded_at: version.recorded_at.to_string(),
                recorded_on: version.recorded_on.clone(),
            })
            .collect(),
        exemptions: exemptions
            .iter()
            .map(|exemption| _transfer::ExportedExemption {
                commit: exemption.commit.to_string(),
                basis: exemption.basis.clone(),
                declared_by: exemption.declared_by.as_ref().map(ToString::to_string),
                names_session: exemption.names_session,
                recorded_at: exemption.recorded_at.to_string(),
                recorded_on: exemption.recorded_on.clone(),
            })
            .collect(),
        derived,
        gates: gates
            .iter()
            .map(|gate| _transfer::ExportedGate {
                pull_request: gate.pull_request,
                cause: gate.cause.as_str().to_owned(),
                asked_by: gate.asked_by.as_ref().map(ToString::to_string),
                owner_actor: gate.owner_actor.clone(),
                source_ref: gate.source_ref.clone(),
                head_commit: gate.head_commit.to_string(),
                involved_at: gate.involved_at.to_string(),
                todo_id: gate.todo_id.clone(),
            })
            .collect(),
        owner_approvals: owner_approvals
            .iter()
            .map(|approval| _transfer::ExportedOwnerApproval {
                pull_request: approval.pull_request,
                head_commit: approval.head_commit.to_string(),
                owner_actor: approval.owner_actor.clone(),
                source_kind: approval.source_kind.as_str().to_owned(),
                source_ref: approval.source_ref.clone(),
                source_url: approval.source_url.clone(),
                writers: approval.writers.clone(),
                decision_words: approval.decision_words.clone(),
                carried_from_head: approval.carried_from_head.as_ref().map(ToString::to_string),
                carried_by_session: approval
                    .carried_by_session
                    .as_ref()
                    .map(ToString::to_string),
                recorded_at: approval.recorded_at.to_string(),
            })
            .collect(),
        pull_heads: pull_heads
            .iter()
            .map(|head| _transfer::ExportedPullHead {
                pull_request: head.pull_request,
                head_commit: head.head_commit.to_string(),
                todo_id: head.todo_id.clone(),
                observed_at: head.observed_at.to_string(),
            })
            .collect(),
    };
    let (text, digest) =
        _transfer::write(&export).map_err(|error| ReviewError::Record(error.to_string()))?;
    {
        use std::os::unix::fs::PermissionsExt as _;
        instrukt_core::fsx::atomic_write_with_permissions(
            to,
            text.as_bytes(),
            std::fs::Permissions::from_mode(0o600),
        )
        .map_err(|error| {
            refused(format!(
                "cannot write the export to {}: {error}",
                to.display()
            ))
        })?;
    }
    db.write(|tx| _store::hand_off(tx, slug, &digest, now))?;
    tracing::info!(event = "review_evidence_exported", project = %slug, export = %digest, verdicts = export.verdicts.len(), gates = export.gates.len(), owner_approvals = export.owner_approvals.len(), pull_heads = export.pull_heads.len());
    Ok(Exported {
        digest,
        verdicts: export.verdicts.len(),
        exemptions: export.exemptions.len(),
        derived: export.derived.len(),
        gates: export.gates.len(),
        owner_approvals: export.owner_approvals.len(),
        pull_heads: export.pull_heads.len(),
    })
}

/// What an import did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Imported {
    pub standing: usize,
    pub unchanged: usize,
    pub set_aside: usize,
}

fn version_of(verdict: &_transfer::ExportedVerdict) -> Result<Version, ReviewError> {
    let bad = |what: &str| {
        refused(format!(
            "the export's verdict of {} has an unreadable {what}",
            verdict.head
        ))
    };
    let session = |text: &str| SessionRef::parse(text).map_err(|_| bad("session"));
    Ok(Version {
        number: verdict.number.max(1),
        verdict: Verdict::parse(&verdict.verdict).ok_or_else(|| bad("verdict"))?,
        name: ContentDigest::new(verdict.name.clone()),
        report: verdict.report.clone(),
        reviewer: session(&verdict.reviewer)?,
        entered_by: verdict.entered_by.as_deref().map(session).transpose()?,
        base: CommitSha::parse(&verdict.base).map_err(|_| bad("base"))?,
        base_on_canonical: verdict.base_on_canonical,
        request: verdict.request,
        unattributed: verdict
            .unattributed
            .iter()
            .map(|sha| CommitSha::parse(sha).map_err(|_| bad("commit")))
            .collect::<Result<_, _>>()?,
        moment: Moment::parse(&verdict.moment).ok_or_else(|| bad("moment"))?,
        recorded_at: verdict
            .recorded_at
            .parse()
            .map_err(|_| bad("recording time"))?,
        recorded_on: verdict.recorded_on.clone(),
    })
}

/// A derived approval an export carries, read as this computer keeps it.
fn derived_of_export(
    approval: &_transfer::ExportedDerived,
    now: Timestamp,
) -> Result<Derived, ReviewError> {
    let bad = |what: &str| {
        refused(format!(
            "the export's derived approval of {} has an unreadable {what}",
            approval.candidate
        ))
    };
    let canonical = CommitSha::parse(&approval.canonical).map_err(|_| bad("canonical head"))?;
    if ContentDigest::of(&approval.coverage).as_str() != approval.name {
        return Err(bad("name: it is not the digest of its coverage"));
    }
    Ok(Derived {
        candidate: CommitSha::parse(&approval.candidate).map_err(|_| bad("candidate"))?,
        canonical: canonical.to_string(),
        coverage: approval.coverage.clone(),
        name: ContentDigest::new(approval.name.clone()),
        moment: Moment::parse(&approval.moment).ok_or_else(|| bad("moment"))?,
        recorded_at: now,
        withdrawn: None,
        imported: true,
    })
}

/// Takes in the export at `file` (`instrukt review import`), commit by
/// commit, under `state/writer.lock`. Two different verdicts of one commit
/// refuse the import whole unless `statement` says which stands.
pub fn import(
    home: &Home,
    project: &ProjectSlug,
    file: &Path,
    statement: Option<Statement>,
    now: Timestamp,
) -> Result<Imported, ReviewError> {
    let text = std::fs::read_to_string(file)
        .map_err(|error| refused(format!("cannot read {}: {error}", file.display())))?;
    let (export, digest) = _transfer::read(&text).map_err(|why| {
        refused(format!(
            "{} is not an export this instrukt takes in ({why:?}); nothing changed",
            file.display()
        ))
    })?;
    if export.project != project.as_str() {
        return Err(refused(format!(
            "{} is an export of project {}, not {project}; nothing changed",
            file.display(),
            export.project
        )));
    }
    let versions = export
        .verdicts
        .iter()
        .map(|verdict| {
            Ok((
                CommitSha::parse(&verdict.head).map_err(|_| {
                    refused(format!("the export names `{}` as a commit", verdict.head))
                })?,
                version_of(verdict)?,
            ))
        })
        .collect::<Result<Vec<_>, ReviewError>>()?;
    let approvals = export
        .derived
        .iter()
        .map(|approval| derived_of_export(approval, now))
        .collect::<Result<Vec<_>, ReviewError>>()?;
    let gates = export
        .gates
        .iter()
        .map(|gate| {
            Ok(ReviewGateRecord {
                pull_request: gate.pull_request,
                cause: GateCause::parse(&gate.cause).ok_or_else(|| {
                    refused(format!(
                        "the export's gate for PR #{} has an unreadable cause",
                        gate.pull_request
                    ))
                })?,
                asked_by: gate
                    .asked_by
                    .as_deref()
                    .map(SessionRef::parse)
                    .transpose()
                    .map_err(|_| {
                        refused("the export's gate names an unreadable asked_by session")
                    })?,
                owner_actor: gate.owner_actor.clone(),
                source_ref: gate.source_ref.clone(),
                head_commit: CommitSha::parse(&gate.head_commit).map_err(|_| {
                    refused(format!(
                        "the export's gate for PR #{} names an unreadable commit",
                        gate.pull_request
                    ))
                })?,
                involved_at: gate
                    .involved_at
                    .parse()
                    .map_err(|_| refused("the export's gate has an unreadable timestamp"))?,
                todo_id: gate.todo_id.clone(),
            })
        })
        .collect::<Result<Vec<_>, ReviewError>>()?;
    let owner_approvals = export
        .owner_approvals
        .iter()
        .map(|approval| {
            Ok(OwnerApprovalRecord {
                pull_request: approval.pull_request,
                head_commit: CommitSha::parse(&approval.head_commit).map_err(|_| {
                    refused(format!(
                        "the export's owner approval for PR #{} names an unreadable commit",
                        approval.pull_request
                    ))
                })?,
                owner_actor: approval.owner_actor.clone(),
                source_kind: OwnerApprovalSourceKind::parse(&approval.source_kind).ok_or_else(
                    || {
                        refused(format!(
                            "the export's owner approval for PR #{} has an unreadable source_kind",
                            approval.pull_request
                        ))
                    },
                )?,
                source_ref: approval.source_ref.clone(),
                source_url: approval.source_url.clone(),
                writers: approval.writers.clone(),
                decision_words: approval.decision_words.clone(),
                carried_from_head: approval
                    .carried_from_head
                    .as_deref()
                    .map(CommitSha::parse)
                    .transpose()
                    .map_err(|_| {
                        refused("the export's owner approval names an unreadable carried_from_head")
                    })?,
                carried_by_session: approval
                    .carried_by_session
                    .as_deref()
                    .map(SessionRef::parse)
                    .transpose()
                    .map_err(|_| {
                        refused(
                            "the export's owner approval names an unreadable carried_by_session",
                        )
                    })?,
                recorded_at: approval.recorded_at.parse().map_err(|_| {
                    refused("the export's owner approval has an unreadable timestamp")
                })?,
            })
        })
        .collect::<Result<Vec<_>, ReviewError>>()?;
    let pull_heads = export
        .pull_heads
        .iter()
        .map(|head| {
            Ok(PullHeadRecord {
                pull_request: head.pull_request,
                head_commit: CommitSha::parse(&head.head_commit).map_err(|_| {
                    refused(format!(
                        "the export's pull head for PR #{} names an unreadable commit",
                        head.pull_request
                    ))
                })?,
                todo_id: head.todo_id.clone(),
                observed_at: head
                    .observed_at
                    .parse()
                    .map_err(|_| refused("the export's pull head has an unreadable timestamp"))?,
            })
        })
        .collect::<Result<Vec<_>, ReviewError>>()?;
    let mut db = _store::open(home)?;
    let imported = db.write(|tx| {
        let mut done = Imported::default();
        let mut two = Vec::new();
        let mut plan = Vec::new();
        for (head, version) in &versions {
            let held = _store::held(tx, project, head)?;
            let current = match &held {
                Held::Stands { settlement, current } => Some((*settlement, current.as_ref())),
                Held::Nothing | Held::HandedOff { .. } => None,
            };
            let rule = _transfer::rule(
                current.map(|(_, v)| v),
                version.verdict,
                version.name.as_str(),
                version.moment,
            );
            if rule == _transfer::Rule::Two {
                two.push(head.to_string());
            }
            plan.push((head, version, current.map(|(id, v)| (id, v.clone())), rule));
        }
        if !two.is_empty() && statement.is_none() {
            return Err(refused(format!(
                "this computer and the export hold two different verdicts of {}; nothing changed: state which stands with --standing imported or --standing held",
                two.join(", ")
            )));
        }
        let cause = |which: &str| format!("import {digest} with --standing {which}");
        for (head, version, current, rule) in plan {
            match (rule, current, statement) {
                (_transfer::Rule::Stands, _, _) => {
                    let id = _store::settle(tx, project, head, now)?;
                    _store::add_version(tx, id, version)?;
                    done.standing += 1;
                }
                (_transfer::Rule::Same { later }, Some((id, held)), _) => {
                    if let Some(later) = later {
                        _store::move_moment(tx, id, held.number, later)?;
                    }
                    _store::promote_version_number(tx, id, held.number, version.number)?;
                    done.unchanged += 1;
                }
                (_transfer::Rule::Two, Some((id, held)), Some(Statement::Imported)) => {
                    _store::set_aside(tx, id, &cause("imported"), now)?;
                    let standing = _store::settle(tx, project, head, now)?;
                    let mut version = version.clone();
                    version.moment = _transfer::chosen_moment(version.moment, held.moment, now);
                    _store::add_version(tx, standing, &version)?;
                    done.set_aside += 1;
                }
                (_transfer::Rule::Two, Some((id, held)), Some(Statement::Held)) => {
                    if !_store::set_aside_named(tx, project, head, version.name.as_str())? {
                        let aside = _store::arrive_set_aside(tx, project, head, &cause("held"), now)?;
                        _store::add_version(tx, aside, version)?;
                    }
                    let moment = _transfer::chosen_moment(held.moment, version.moment, now);
                    if moment != held.moment {
                        _store::move_moment(tx, id, held.number, moment)?;
                    }
                    done.set_aside += 1;
                }
                _ => {}
            }
        }
        for exemption in &export.exemptions {
            let commit = CommitSha::parse(&exemption.commit)
                .map_err(|_| refused(format!("the export names `{}` as a commit", exemption.commit)))?;
            if _store::exemption(tx, project, &commit)?.is_some() {
                continue;
            }
            _store::exempt(
                tx,
                project,
                &Exemption {
                    commit,
                    basis: exemption.basis.clone(),
                    declared_by: exemption
                        .declared_by
                        .as_deref()
                        .map(SessionRef::parse)
                        .transpose()
                        .map_err(|_| refused("the export names an unreadable declaring session"))?,
                    names_session: exemption.names_session,
                    recorded_at: exemption
                        .recorded_at
                        .parse()
                        .map_err(|_| refused("the export holds an unreadable exemption time"))?,
                    recorded_on: exemption.recorded_on.clone(),
                },
            )?;
        }
        for approval in &approvals {
            _store::import_approval(tx, project, approval)?;
        }
        for gate in &gates {
            _coreview_store::upsert_gate(tx, project, gate)?;
        }
        for approval in &owner_approvals {
            _coreview_store::upsert_owner_approval(tx, project, approval)?;
        }
        for head in &pull_heads {
            _coreview_store::upsert_pull_head(tx, project, head)?;
        }
        Ok::<_, ReviewError>(done)
    })?;
    tracing::info!(event = "review_evidence_imported", project = %project, export = %digest, standing = imported.standing, set_aside = imported.set_aside);
    Ok(imported)
}

/// A derived approval as the verdict its publication delivers.
fn derived_target(approval: &Derived) -> _recognition::Target {
    _recognition::Target {
        published: _publication::Published {
            verdict: Verdict::Approve,
            name: approval.name.clone(),
            moment: approval.moment,
        },
        body: Some(_publication::body(
            &approval.name,
            approval.moment,
            &approval.coverage,
            &approval.candidate,
        )),
        status_first: true,
        status_override: None,
    }
}

/// The current head verdict of `held` when it approves and its pinned base
/// covers the canonical branch: the one approval check coverage and the
/// proposal handoff both read.
pub(super) fn approving(held: &CommitEvidence) -> Option<&Version> {
    held.current()
        .filter(|version| version.verdict == Verdict::Approve && version.base_on_canonical)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A temporary home and a project repository whose canonical branch is
    /// `main`, with one commit on a side branch the canonical branch does
    /// not contain.
    struct Fixture {
        _dir: tempfile::TempDir,
        home: Home,
        project: ReviewProject,
        side: CommitSha,
    }

    fn git(root: &Path, args: &[&str]) -> String {
        git::run(root, args).unwrap()
    }

    fn commit(root: &Path, file: &str, message: &str) -> CommitSha {
        std::fs::write(root.join(file), message).unwrap();
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", message]);
        CommitSha::parse(&git(root, &["rev-parse", "HEAD"])).unwrap()
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["config", "user.name", "Test"],
            vec!["config", "user.email", "test@example.com"],
            vec!["config", "commit.gpgsign", "false"],
            vec!["config", "init.defaultBranch", "main"],
        ] {
            git(&root, &args);
        }
        commit(&root, "base.txt", "base");
        git(&root, &["checkout", "-qb", "side"]);
        let side = commit(&root, "side.txt", "side");
        git(&root, &["checkout", "-q", "main"]);
        let home = Home::at_user_home(dir.path().join("user"));
        std::fs::create_dir_all(home.root()).unwrap();
        Fixture {
            project: project(ProjectSlug::parse("demo").unwrap(), &root),
            home,
            _dir: dir,
            side,
        }
    }

    fn sha(c: char) -> CommitSha {
        CommitSha::parse(&c.to_string().repeat(40)).unwrap()
    }

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    fn version(at: Timestamp) -> Version {
        Version {
            number: 1,
            verdict: Verdict::Approve,
            name: ContentDigest::of("report"),
            report: "report".into(),
            reviewer: SessionRef::parse("t3:reviewer").unwrap(),
            entered_by: None,
            base: sha('b'),
            base_on_canonical: true,
            request: None,
            unattributed: Vec::new(),
            moment: Moment::decided(at, None),
            recorded_at: at,
            recorded_on: "elsewhere".into(),
        }
    }

    /// A head verdict of `head` recorded and last changed at `at`.
    fn settled(fixture: &Fixture, head: &CommitSha, at: Timestamp) {
        let mut db = _store::open(&fixture.home).unwrap();
        db.write(|tx| {
            let id = _store::settle(tx, &fixture.project.slug, head, at)?;
            _store::add_version(tx, id, &version(at))
        })
        .unwrap();
    }

    #[test]
    fn aged_evidence_of_a_commit_the_repository_does_not_hold_leaves_recording_working() {
        let fixture = fixture();
        settled(&fixture, &sha('d'), at("2026-10-01T00:00:00Z"));
        let exempted = exempt(
            &fixture.home,
            &fixture.project,
            &ExemptRequest {
                commit: fixture.side.to_string(),
                basis: "a typo fix".into(),
                caller: None,
            },
            &|| at("2026-11-24T00:00:00Z"),
        );
        assert!(exempted.is_ok(), "{exempted:?}");
        let held = evidence(&fixture.home, &fixture.project.slug, &sha('d')).unwrap();
        assert_eq!(
            held.current().map(|v| v.name.clone()),
            Some(ContentDigest::of("report")),
            "evidence of a commit this repository does not hold is kept"
        );
    }

    #[test]
    fn exempting_a_commit_the_repository_does_not_hold_is_the_repository_refusal() {
        let fixture = fixture();
        let exempted = exempt(
            &fixture.home,
            &fixture.project,
            &ExemptRequest {
                commit: sha('1').to_string(),
                basis: "a typo fix".into(),
                caller: None,
            },
            &|| at("2026-11-24T00:00:00Z"),
        );
        assert!(
            matches!(exempted, Err(ReviewError::Refused(_))),
            "{exempted:?}"
        );
    }

    #[test]
    fn recording_a_head_that_names_no_commit_is_the_repository_refusal() {
        let fixture = fixture();
        let tree = git(&fixture.project.root, &["rev-parse", "HEAD^{tree}"]);
        let resolved = fixture.project.commit(&tree);
        assert!(
            matches!(resolved, Err(ReviewError::Refused(_))),
            "{resolved:?}"
        );
        struct FixedPresence(instrukt_runner::review::PresenceAnswer);
        impl instrukt_runner::review::SessionPresence for FixedPresence {
            fn presence(&self, _: &str) -> instrukt_runner::review::PresenceAnswer {
                self.0
            }
        }
        let presence = FixedPresence(instrukt_runner::review::PresenceAnswer::NotHeld);
        let recorded = record(
            &fixture.home,
            &fixture.project,
            &RecordRequest {
                head: tree,
                base: fixture.side.to_string(),
                verdict: Verdict::Approve,
                report: "report".into(),
                caller: Some(SessionRef::parse("t3:reviewer").unwrap()),
            },
            &presence,
            &|| at("2026-11-24T00:00:00Z"),
        );
        assert!(
            matches!(recorded, Err(ReviewError::Refused(_))),
            "{recorded:?}"
        );
    }

    /// A derived approval of `candidate` as the tick records it at `at`.
    fn tick_derived(candidate: &CommitSha, at: Timestamp) -> Derived {
        let coverage = format!("{{\"candidate\": \"{candidate}\"}}");
        Derived {
            candidate: candidate.clone(),
            canonical: sha('b').to_string(),
            name: ContentDigest::of(&coverage),
            coverage,
            moment: Moment::decided(at, None),
            recorded_at: at,
            withdrawn: None,
            imported: false,
        }
    }

    /// Exports `project` from `from` and imports the file into `to`.
    fn transfer(from: &Home, to: &Home, project: &ReviewProject, now: Timestamp) -> PathBuf {
        let file = from.root().join("export.json");
        export(from, project, &file, now).unwrap();
        import(to, &project.slug, &file, None, now).unwrap();
        file
    }

    #[test]
    fn a_derived_approval_an_import_brought_is_read_withdrawn_and_carried_on() {
        let fixture = fixture();
        let project = &fixture.project.slug;
        let exporter = Home::at_user_home(fixture._dir.path().join("exporter"));
        std::fs::create_dir_all(exporter.root()).unwrap();
        let now = at("2026-11-24T00:00:00Z");
        let candidate = sha('c');
        let mut db = _store::open(&exporter).unwrap();
        db.write(|tx| _store::record_derived(tx, project, &tick_derived(&candidate, now)))
            .unwrap();
        drop(db);
        transfer(&exporter, &fixture.home, &fixture.project, now);

        let brought = derived_approval(&fixture.home, project, &candidate)
            .unwrap()
            .expect("the imported derived approval is read");
        assert!(brought.imported && brought.withdrawn.is_none());
        assert_eq!(brought.canonical, sha('b').to_string());
        assert_eq!(
            standing_derived(&fixture.home, project).unwrap(),
            std::slice::from_ref(&brought)
        );
        let again = fixture.home.root().join("again.json");
        assert_eq!(
            export(&fixture.home, &fixture.project, &again, now)
                .unwrap()
                .derived,
            1
        );

        let mut db = _store::open(&fixture.home).unwrap();
        db.write(|tx| _store::withdraw(tx, project, &brought, &sha('e'), now))
            .unwrap();
        drop(db);
        let withdrawn = derived_approval(&fixture.home, project, &candidate)
            .unwrap()
            .unwrap();
        assert_eq!(withdrawn.withdrawn, Some((now, sha('e').to_string())));
        assert!(
            withdrawn.imported,
            "the withdrawal keeps where it came from"
        );
        assert!(standing_derived(&fixture.home, project).unwrap().is_empty());
        let last = fixture.home.root().join("last.json");
        assert_eq!(
            export(&fixture.home, &fixture.project, &last, now)
                .unwrap()
                .derived,
            0
        );
    }

    #[test]
    fn an_export_whose_derived_approval_is_not_named_by_its_coverage_is_refused() {
        let fixture = fixture();
        let project = &fixture.project.slug;
        let now = at("2026-11-24T00:00:00Z");
        let export = _transfer::Export {
            project: project.to_string(),
            computer: "elsewhere".into(),
            written_at: now.to_string(),
            verdicts: Vec::new(),
            exemptions: Vec::new(),
            derived: vec![_transfer::ExportedDerived {
                candidate: sha('c').to_string(),
                canonical: sha('b').to_string(),
                coverage: "covered".into(),
                name: ContentDigest::of("something else").to_string(),
                moment: Moment::decided(now, None).text(),
            }],
            gates: Vec::new(),
            owner_approvals: Vec::new(),
            pull_heads: Vec::new(),
        };
        let (text, _) = _transfer::write(&export).unwrap();
        let file = fixture.home.root().join("bad.json");
        std::fs::write(&file, text).unwrap();
        assert!(matches!(
            import(&fixture.home, project, &file, None, now),
            Err(ReviewError::Refused(_))
        ));
        assert_eq!(
            derived_approval(&fixture.home, project, &sha('c')).unwrap(),
            None
        );
    }

    #[test]
    fn a_commits_evidence_gives_its_derived_approval_and_its_withdrawal() {
        let fixture = fixture();
        let project = &fixture.project.slug;
        let now = at("2026-11-24T00:00:00Z");
        let candidate = sha('c');
        let approval = tick_derived(&candidate, now);
        let mut db = _store::open(&fixture.home).unwrap();
        db.write(|tx| _store::record_derived(tx, project, &approval))
            .unwrap();
        drop(db);
        let held = evidence(&fixture.home, project, &candidate).unwrap();
        assert_eq!(held.derived, Some(approval.clone()));
        let mut db = _store::open(&fixture.home).unwrap();
        db.write(|tx| _store::withdraw(tx, project, &approval, &sha('e'), now))
            .unwrap();
        drop(db);
        let held = evidence(&fixture.home, project, &candidate).unwrap();
        assert_eq!(
            held.derived.and_then(|d| d.withdrawn),
            Some((now, sha('e').to_string()))
        );
    }

    #[test]
    fn a_standing_derived_approval_is_the_commits_verdict_and_a_withdrawn_one_is_not() {
        let fixture = fixture();
        let project = &fixture.project.slug;
        let now = at("2026-11-24T00:00:00Z");
        let candidate = sha('c');
        assert!(
            !evidence(&fixture.home, project, &candidate)
                .unwrap()
                .carries_verdict()
        );
        let approval = tick_derived(&candidate, now);
        let mut db = _store::open(&fixture.home).unwrap();
        db.write(|tx| _store::record_derived(tx, project, &approval))
            .unwrap();
        drop(db);
        assert!(
            evidence(&fixture.home, project, &candidate)
                .unwrap()
                .carries_verdict()
        );
        let mut db = _store::open(&fixture.home).unwrap();
        db.write(|tx| _store::withdraw(tx, project, &approval, &sha('e'), now))
            .unwrap();
        drop(db);
        assert!(
            !evidence(&fixture.home, project, &candidate)
                .unwrap()
                .carries_verdict()
        );
    }

    fn exempt_side(fixture: &Fixture, commit: &CommitSha, now: Timestamp) {
        exempt(
            &fixture.home,
            &fixture.project,
            &ExemptRequest {
                commit: commit.to_string(),
                basis: "a typo fix".into(),
                caller: None,
            },
            &|| now,
        )
        .unwrap();
    }

    #[test]
    fn a_handed_off_verdict_is_history_after_the_retention_period() {
        let fixture = fixture();
        let project = &fixture.project.slug;
        let old = at("2026-10-01T00:00:00Z");
        settled(&fixture, &fixture.side, old);
        let mut db = _store::open(&fixture.home).unwrap();
        db.write(|tx| _store::hand_off(tx, project, "sha256:file", old))
            .unwrap();
        drop(db);
        let held = |fixture: &Fixture| {
            _store::held(
                &_store::reader(&fixture.home).unwrap().unwrap(),
                project,
                &fixture.side,
            )
            .unwrap()
        };
        assert!(matches!(held(&fixture), Held::HandedOff { .. }));
        git(&fixture.project.root, &["checkout", "-qb", "other"]);
        let other = commit(&fixture.project.root, "other.txt", "other");
        exempt_side(&fixture, &other, at("2026-11-24T00:00:00Z"));
        assert_eq!(
            held(&fixture),
            Held::Nothing,
            "the commit admits a verdict again"
        );
    }

    #[test]
    fn an_exemption_of_a_commit_no_branch_reaches_any_more_is_history() {
        let fixture = fixture();
        let project = &fixture.project.slug;
        exempt_side(&fixture, &fixture.side, at("2026-10-01T00:00:00Z"));
        git(&fixture.project.root, &["branch", "-qD", "side"]);
        git(&fixture.project.root, &["checkout", "-qb", "other"]);
        let other = commit(&fixture.project.root, "other.txt", "other");
        exempt_side(&fixture, &other, at("2026-11-24T00:00:00Z"));
        assert_eq!(
            evidence(&fixture.home, project, &fixture.side)
                .unwrap()
                .exemption,
            None
        );
        assert!(
            evidence(&fixture.home, project, &other)
                .unwrap()
                .exemption
                .is_some()
        );
    }

    #[test]
    fn an_exemption_of_a_commit_a_branch_still_reaches_stays_current() {
        let fixture = fixture();
        let project = &fixture.project.slug;
        exempt_side(&fixture, &fixture.side, at("2026-10-01T00:00:00Z"));
        git(&fixture.project.root, &["checkout", "-qb", "other"]);
        let other = commit(&fixture.project.root, "other.txt", "other");
        exempt_side(&fixture, &other, at("2026-11-24T00:00:00Z"));
        assert!(
            evidence(&fixture.home, project, &fixture.side)
                .unwrap()
                .exemption
                .is_some()
        );
    }

    #[test]
    fn the_tick_retires_withdrawn_and_past_derived_approvals_and_keeps_the_candidates() {
        let fixture = fixture();
        let project = &fixture.project.slug;
        let old = at("2026-10-01T00:00:00Z");
        let (withdrawn, past, active) = (sha('c'), sha('d'), sha('e'));
        let mut db = _store::open(&fixture.home).unwrap();
        db.write(|tx| {
            for candidate in [&withdrawn, &past, &active] {
                _store::record_derived(tx, project, &tick_derived(candidate, old))?;
            }
            _store::withdraw(tx, project, &tick_derived(&withdrawn, old), &sha('f'), old)?;
            _store::retire_derived(
                tx,
                project,
                retention_cutoff(at("2026-11-24T00:00:00Z")),
                std::slice::from_ref(&active),
            )
        })
        .unwrap();
        drop(db);
        let held =
            |candidate: &CommitSha| derived_approval(&fixture.home, project, candidate).unwrap();
        assert_eq!(held(&withdrawn), None);
        assert_eq!(held(&past), None);
        assert!(held(&active).is_some());
    }

    fn write_test_review_home_config(home: &Home) {
        std::fs::write(
            home.root().join("instrukt.yaml"),
            format!(
                "schema_version: {}\ngithub:\n  api_url: http://127.0.0.1:1\n  project_app: project\n  apps:\n    project:\n      app_id: 1\n      slug: instrukt-project\n      bot:\n        id: 1\n        node_id: BOT_1\n        login: instrukt-project[bot]\n      private_key: \"${{TEST_APP_KEY}}\"\n    author:\n      app_id: 2\n      slug: instrukt-author\n      bot:\n        id: 2\n        node_id: BOT_2\n        login: instrukt-author[bot]\n      private_key: \"${{TEST_APP_KEY}}\"\n    reviewer:\n      app_id: 3\n      slug: instrukt-reviewer\n      bot:\n        id: 3\n        node_id: BOT_3\n        login: instrukt-reviewer[bot]\n      private_key: \"${{TEST_APP_KEY}}\"\n",
                instrukt_core::config::GLOBAL_SCHEMA_VERSION
            ),
        )
        .unwrap();
    }

    fn review_work_fixture() -> (
        Fixture,
        instrukt_runner::interfaces::ProjectRef,
        ReviewWork,
        CommitSha,
    ) {
        let fixture = fixture();
        write_test_review_home_config(&fixture.home);
        git(
            &fixture.project.root,
            &["update-ref", "refs/remotes/origin/main", "main"],
        );
        let main_head =
            CommitSha::parse(&git(&fixture.project.root, &["rev-parse", "main"])).unwrap();
        let project_ref = instrukt_runner::interfaces::ProjectRef {
            slug: fixture.project.slug.clone(),
            root: fixture.project.root.clone(),
        };
        let work = ReviewWork::new(
            fixture.home.clone(),
            std::sync::Arc::new(crate::work::GitHubAccess::new(fixture.home.clone())),
            None,
        );
        (fixture, project_ref, work, main_head)
    }

    #[test]
    fn has_owed_publications_ignores_missing_pr_head_commit() {
        use instrukt_runner::interfaces::{AutomaticReview as _, PublishTrigger};

        let (_fixture, project_ref, work, _) = review_work_fixture();
        assert!(
            !work
                .has_owed_publications(
                    &project_ref,
                    &[(99, sha('9'))],
                    None,
                    &PublishTrigger::default(),
                )
                .unwrap()
        );
    }

    #[test]
    fn has_owed_publications_reports_exempted_pr_head_without_sweep() {
        use instrukt_runner::interfaces::{AutomaticReview as _, PublishTrigger};

        let (fixture, project_ref, work, _) = review_work_fixture();
        let now = at("2026-11-24T00:00:00Z");
        exempt_side(&fixture, &fixture.side, now);
        assert!(
            work.has_owed_publications(
                &project_ref,
                &[(11, fixture.side.clone())],
                None,
                &PublishTrigger::default(),
            )
            .unwrap()
        );
    }

    #[test]
    fn derive_pull_head_skips_uncovered_head() {
        use instrukt_runner::interfaces::{AutomaticReview as _, PublishTrigger, PullHeadQuery};

        let (fixture, project_ref, work, _) = review_work_fixture();
        let now = at("2026-11-24T00:00:00Z");
        let trigger = PublishTrigger::default();
        let query = PullHeadQuery {
            project: &project_ref,
            repository: "acme/demo",
            head: &fixture.side,
            pulls: &[11],
            trigger: &trigger,
        };
        assert!(!work.derive_pull_head(&query, now, &|| now).unwrap());
        assert!(
            derived_approval(&fixture.home, &fixture.project.slug, &fixture.side)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn derive_pull_head_records_derived_approval_for_exempted_head() {
        use instrukt_runner::interfaces::{AutomaticReview as _, PublishTrigger, PullHeadQuery};

        let (fixture, project_ref, work, main_head) = review_work_fixture();
        let now = at("2026-11-24T00:00:00Z");
        let trigger = PublishTrigger::default();
        exempt_side(&fixture, &fixture.side, now);

        let query = PullHeadQuery {
            project: &project_ref,
            repository: "acme/demo",
            head: &fixture.side,
            pulls: &[11],
            trigger: &trigger,
        };
        assert!(work.derive_pull_head(&query, now, &|| now).unwrap());
        let recorded = derived_approval(&fixture.home, &fixture.project.slug, &fixture.side)
            .unwrap()
            .expect("derived approval recorded for exempted PR head");
        assert_eq!(recorded.canonical, main_head.as_str());
        assert!(recorded.withdrawn.is_none());
        assert!(
            work.carries_verdict(&fixture.project.slug, &fixture.side)
                .unwrap()
        );
    }

    #[test]
    fn derive_pull_head_skips_owner_gated_head() {
        use instrukt_runner::interfaces::{AutomaticReview as _, PublishTrigger, PullHeadQuery};

        let (fixture, project_ref, work, _) = review_work_fixture();
        let now = at("2026-11-24T00:00:00Z");
        let trigger = PublishTrigger::default();
        git(&fixture.project.root, &["checkout", "-qb", "gated", "main"]);
        let gated_head = commit(&fixture.project.root, "gated.txt", "gated");
        git(&fixture.project.root, &["checkout", "-q", "main"]);
        exempt_side(&fixture, &gated_head, now);
        let mut db = _store::open(&fixture.home).unwrap();
        db.write(|tx| {
            _coreview_store::upsert_pull_head(
                tx,
                &fixture.project.slug,
                &PullHeadRecord {
                    pull_request: 12,
                    head_commit: gated_head.clone(),
                    todo_id: None,
                    observed_at: now,
                },
            )?;
            _coreview_store::upsert_gate(
                tx,
                &fixture.project.slug,
                &ReviewGateRecord {
                    pull_request: 12,
                    cause: GateCause::OwnerInvolved,
                    asked_by: None,
                    owner_actor: Some("owner".into()),
                    source_ref: "comment:1".into(),
                    head_commit: gated_head.clone(),
                    involved_at: now,
                    todo_id: None,
                },
            )
        })
        .unwrap();
        drop(db);

        let query = PullHeadQuery {
            project: &project_ref,
            repository: "acme/demo",
            head: &gated_head,
            pulls: &[12],
            trigger: &trigger,
        };
        assert!(!work.derive_pull_head(&query, now, &|| now).unwrap());
        assert!(
            derived_approval(&fixture.home, &fixture.project.slug, &gated_head)
                .unwrap()
                .is_none()
        );
    }

    fn seed_standing_derived(fixture: &Fixture, head: &CommitSha, now: Timestamp) -> CommitSha {
        let approval = tick_derived(head, now);
        let expected_base = CommitSha::parse(&approval.canonical).unwrap();
        let mut db = _store::open(&fixture.home).unwrap();
        db.write(|tx| _store::record_derived(tx, &fixture.project.slug, &approval))
            .unwrap();
        expected_base
    }

    #[test]
    fn approved_head_accepts_standing_derived_approval() {
        use instrukt_runner::interfaces::AutomaticReview as _;

        let (fixture, _, work, _) = review_work_fixture();
        let now = at("2026-11-24T00:00:00Z");
        let expected_base = seed_standing_derived(&fixture, &fixture.side, now);
        assert_eq!(
            work.approved_head(&fixture.project.slug, 7, &fixture.side, false)
                .unwrap(),
            Some(expected_base)
        );
    }

    #[test]
    fn approved_head_holds_derived_approval_when_owner_approval_missing() {
        use instrukt_runner::interfaces::AutomaticReview as _;

        let (fixture, _, work, _) = review_work_fixture();
        let now = at("2026-11-24T00:00:00Z");
        seed_standing_derived(&fixture, &fixture.side, now);
        assert_eq!(
            work.approved_head(&fixture.project.slug, 7, &fixture.side, true)
                .unwrap(),
            None
        );
    }

    #[test]
    fn approved_head_accepts_derived_approval_once_owner_approved() {
        use instrukt_runner::interfaces::AutomaticReview as _;

        let (fixture, _, work, _) = review_work_fixture();
        let now = at("2026-11-24T00:00:00Z");
        let expected_base = seed_standing_derived(&fixture, &fixture.side, now);
        let mut db = _store::open(&fixture.home).unwrap();
        db.write(|tx| {
            _coreview_store::upsert_owner_approval(
                tx,
                &fixture.project.slug,
                &OwnerApprovalRecord {
                    pull_request: 7,
                    head_commit: fixture.side.clone(),
                    owner_actor: "owner".into(),
                    source_kind: OwnerApprovalSourceKind::NativeReview,
                    source_ref: "review:1".into(),
                    source_url: "https://github.com/acme/demo/pull/7#pullrequestreview-1".into(),
                    writers: vec!["owner".into()],
                    decision_words: "LGTM".into(),
                    carried_from_head: None,
                    carried_by_session: None,
                    recorded_at: now,
                },
            )
        })
        .unwrap();
        drop(db);

        assert_eq!(
            work.approved_head(&fixture.project.slug, 7, &fixture.side, true)
                .unwrap(),
            Some(expected_base)
        );
    }

    #[test]
    fn approved_head_ignores_derived_approval_when_standing_verdict_needs_work() {
        use instrukt_runner::interfaces::AutomaticReview as _;

        let (fixture, _, work, _) = review_work_fixture();
        let now = at("2026-11-24T00:00:00Z");
        seed_standing_derived(&fixture, &fixture.side, now);
        let mut needs_work = version(now);
        needs_work.verdict = Verdict::NeedsWork;
        let mut db = _store::open(&fixture.home).unwrap();
        db.write(|tx| {
            let id = _store::settle(tx, &fixture.project.slug, &fixture.side, now)?;
            _store::add_version(tx, id, &needs_work)
        })
        .unwrap();
        drop(db);

        assert_eq!(
            work.approved_head(&fixture.project.slug, 7, &fixture.side, false)
                .unwrap(),
            None
        );
    }
}
