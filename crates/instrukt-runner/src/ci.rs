//! CI observations and failed-check evidence from GitHub (`integration-gate`, "Candidate and
//! verification"; `event-activation`, "Sources and reactions").
//!
//! A commit's raw result is read from its statuses and check runs: green when
//! statuses are `success` (or absent) and every check run completed as
//! `success`, `neutral` or `skipped`, with at least one status or check run;
//! red when any status or check run failed; pending otherwise, including when
//! nothing has reported yet.
//!
//! For the active integration candidate, positive results (`Success` and
//! `NoCi`) are additionally gated by the canonical branch's required checks
//! from GitHub branch protection and active branch rules: every required CI
//! check must have a matching successful status or exact-name successful or
//! neutral completed run on that exact candidate (matching any specified App
//! source), and `no_ci` applies only when canonical CI requirements are known
//! empty and the canonical head has no statuses or check runs. Missing or
//! unreadable requirements keep positive results pending without hiding red
//! failures.
//!
//! Requests are conditional: the `ETag` of each answer is kept with its
//! body in the runner's state, so an unchanged `304` costs no rate quota.
//! A source that sent `X-Poll-Interval` is not asked again sooner.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

#[path = "ci/_requirements.rs"]
mod _requirements;

pub use _requirements::{
    CandidateChecks, CandidateRequirements, ReviewerIdentity, cached_candidate_checks,
    cached_candidate_checks_filtered,
};

use instrukt_core::ids::{CommitSha, ProjectSlug};
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;

use crate::events::{CiResult, Event};
use crate::state::{self, RunnerState, StateError};
use instrukt_core::state_db::rusqlite::{OptionalExtension, params};

/// How long one GitHub request may take.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// A commit's CI state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CiState {
    Green,
    Red,
    /// Something is still running.
    Pending,
    /// No status and no check run exists for the commit.
    NothingReported,
}

impl CiState {
    /// The completed result an event carries; `None` while pending.
    pub fn completed(self) -> Option<CiResult> {
        match self {
            CiState::Green => Some(CiResult::Success),
            CiState::Red => Some(CiResult::Failure),
            CiState::Pending | CiState::NothingReported => None,
        }
    }
}

/// Verified project App identity whose `instrukt/contribution-bar` check run
/// is separated from ordinary CI evidence (`integration-gate`,
/// `outside-contributions`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContributionBarIdentity {
    pub app_id: u64,
}

/// Observed standing of the verified project App's `instrukt/contribution-bar`
/// check run on a commit, kept distinct from ordinary CI checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContributionBarState {
    /// Latest verified project-App bar run completed `success` or `neutral`.
    Satisfied,
    /// Latest verified project-App bar run completed with a failing conclusion.
    Failed,
    /// Latest verified project-App bar run is queued, in progress, or skipped.
    Pending,
}

/// Filter identities applied consistently to live and cached CI reads.
#[derive(Debug, Clone, Copy, Default)]
pub struct CachedCheckFilter<'a> {
    pub reviewer: Option<&'a ReviewerIdentity>,
    pub contribution_bar: Option<ContributionBarIdentity>,
}

/// What the candidate's review, local gate holds, and contribution-bar check
/// say of its result.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReviewGate {
    /// Local gate hold (revised change request or unsatisfied pull-request
    /// owner gate), evaluated on every project regardless of `review.automatic`.
    pub gate_hold: Option<crate::events::GateHoldCause>,
    /// Whether automatic-review verdict and status rules apply.
    pub automatic_review: bool,
    /// The commit's current verdict with work is needs work.
    pub needs_work: bool,
    /// The state of the reviewer bot's review status the commit carries.
    pub status: Option<String>,
    /// Whether outside contribution intake is opted in for this project and
    /// requires verified project-App bar evidence before promotion.
    pub contribution_bar_required: bool,
    /// Observed verified project-App `instrukt/contribution-bar` standing on
    /// this candidate commit.
    pub contribution_bar_state: Option<ContributionBarState>,
}

/// The candidate's observed CI state, canonical-branch requirement standing,
/// and review gate passed to [`events`].
#[derive(Debug, Clone, Copy)]
pub struct CandidateDecision<'a> {
    pub sha: &'a CommitSha,
    pub state: CiState,
    pub requirements: CandidateRequirements,
    pub review: Option<&'a ReviewGate>,
}

/// The candidate's result: local gate holds decide first on every project
/// regardless of `review.automatic` (`integration-gate`, Candidate and
/// verification): a revised change request fails it, an unsatisfied owner gate
/// keeps it pending. Then, when `automatic_review` is true, needs work fails
/// it, an absent or `pending` review status keeps it pending, and a failure
/// status fails it. Next, any raw red CI failure fails the candidate even when
/// requirement evidence is missing or unavailable. Positive completion
/// (`Success`) requires green raw checks and established, satisfied (or empty)
/// canonical-branch requirements; `NoCi` requires nothing reported on the
/// candidate, known empty canonical CI requirements, and nothing reported on
/// the canonical head. Unmet or unavailable requirements stay pending (`None`).
pub fn candidate_result(
    candidate: CiState,
    canonical_head: Option<CiState>,
    review: Option<&ReviewGate>,
    requirements: CandidateRequirements,
) -> Option<CiResult> {
    if let Some(review) = review {
        match review.gate_hold {
            Some(crate::events::GateHoldCause::RevisedChangesRequested) => {
                return Some(CiResult::Failure);
            }
            Some(crate::events::GateHoldCause::OwnerGate) => return None,
            None => {}
        }
        if review.automatic_review {
            if review.needs_work {
                return Some(CiResult::Failure);
            }
            match review.status.as_deref() {
                None | Some("pending") => return None,
                Some("failure" | "error") => return Some(CiResult::Failure),
                Some(_) => {}
            }
        }
    }
    if candidate == CiState::Red {
        return Some(CiResult::Failure);
    }
    if let Some(review) = review
        && review.contribution_bar_required
        && review.contribution_bar_state != Some(ContributionBarState::Satisfied)
    {
        // Missing, unresolved, or failing project-App contribution-bar evidence
        // holds promotion independently of CI without hiding genuine red CI.
        return None;
    }
    match (candidate, requirements, canonical_head) {
        (CiState::Red, _, _) => Some(CiResult::Failure),
        (
            CiState::Green,
            CandidateRequirements::NoneRequired | CandidateRequirements::Satisfied,
            _,
        ) => Some(CiResult::Success),
        (
            CiState::NothingReported,
            CandidateRequirements::NoneRequired,
            Some(CiState::NothingReported),
        ) => Some(CiResult::NoCi),
        _ => None,
    }
}

/// The events one CI read yields: `runner.ci_completed` for the active
/// candidate's completed result (or `no_ci`, decided from canonical main's
/// requirements and head), and `runner.main_failing` when canonical main's
/// head itself is red. Only the current head is ever read, so a red result on
/// a commit that is no longer the head is not observed; the event log's
/// idempotency reports a head's red result once and a new red head afresh.
pub fn events(
    project: &ProjectSlug,
    candidate: Option<CandidateDecision<'_>>,
    head: Option<&CommitSha>,
    head_state: Option<CiState>,
) -> Vec<Event> {
    let mut events = Vec::new();
    if let Some(cand) = candidate
        && let Some(result) =
            candidate_result(cand.state, head_state, cand.review, cand.requirements)
    {
        events.push(Event::CiCompleted {
            project: project.clone(),
            candidate: cand.sha.clone(),
            result,
        });
    }
    if let (Some(head), Some(CiState::Red)) = (head, head_state) {
        events.push(Event::MainFailing {
            project: project.clone(),
            head: head.clone(),
        });
    }
    events
}

/// GitHub's combined status of a commit, as far as the result needs it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct CombinedStatus {
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub statuses: Vec<StatusEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct StatusEntry {
    pub state: String,
    #[serde(default)]
    pub context: Option<String>,
    #[serde(default)]
    pub creator: Option<serde_json::Value>,
}

/// Reduces a commit's status listing, newest first, as GitHub lists every
/// status ever posted: when automatic review is active, the reviewer bot's
/// statuses named `instrukt/review` are set apart, the newest of them being
/// the review status the commit carries; of the rest the newest of each
/// case-insensitive context is that context's status, with the state GitHub's
/// combined answer would derive.
pub fn reduce(
    listing: &[StatusEntry],
    reviewer: Option<&instrukt_core::github::Bot>,
) -> (CombinedStatus, Option<String>) {
    let mut review = None;
    let mut contexts = BTreeSet::new();
    let mut statuses = Vec::new();
    for status in listing {
        let context = status.context.clone().unwrap_or_default();
        let by_reviewer = reviewer.is_some_and(|bot| {
            status
                .creator
                .as_ref()
                .is_some_and(|creator| bot.matches(creator))
        });
        if context.eq_ignore_ascii_case(REVIEW_STATUS_CONTEXT) && by_reviewer {
            review.get_or_insert_with(|| status.state.clone());
            continue;
        }
        if contexts.insert(context.to_ascii_lowercase()) {
            statuses.push(status.clone());
        }
    }
    let state = if statuses
        .iter()
        .any(|s| matches!(s.state.as_str(), "failure" | "error"))
    {
        "failure"
    } else if statuses.iter().any(|s| s.state == "pending") {
        "pending"
    } else {
        "success"
    };
    (
        CombinedStatus {
            state: state.to_owned(),
            statuses,
        },
        review,
    )
}

/// The review status's context (`github-apps`, Review verdict on the
/// reviewed commit).
pub(crate) const REVIEW_STATUS_CONTEXT: &str = "instrukt/review";

/// A status listing's page size; a shorter page ends it.
const STATUS_PAGE: usize = 100;

/// GitHub's check runs of a commit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct CheckRuns {
    pub total_count: usize,
    #[serde(default)]
    pub check_runs: Vec<CheckRun>,
}

/// The GitHub App that created a check run, as far as source pinning needs it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CheckRunApp {
    pub id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CheckRun {
    pub id: u64,
    pub name: String,
    pub status: String,
    #[serde(default)]
    pub conclusion: Option<String>,
    #[serde(default)]
    pub app: Option<CheckRunApp>,
}

/// Classifies a commit's statuses and check runs.
pub fn classify(status: &CombinedStatus, checks: &CheckRuns) -> CiState {
    let status_failed = status
        .statuses
        .iter()
        .any(|s| matches!(s.state.as_str(), "failure" | "error"))
        || (!status.statuses.is_empty() && matches!(status.state.as_str(), "failure" | "error"));
    let check_failed = checks.check_runs.iter().any(CheckRun::failed);
    if status_failed || check_failed {
        return CiState::Red;
    }
    if status.statuses.is_empty() && checks.check_runs.is_empty() {
        return CiState::NothingReported;
    }
    let statuses_green = status.statuses.is_empty() || status.state == "success";
    let checks_green = checks
        .check_runs
        .iter()
        .all(|run| run.status == "completed");
    if statuses_green && checks_green {
        CiState::Green
    } else {
        CiState::Pending
    }
}

/// A CI read could not be made.
#[derive(Debug, thiserror::Error)]
pub enum CiError {
    #[error("GitHub request {url} failed: {message}")]
    Request { url: String, message: String },
    #[error("GitHub answered {url} with {status}")]
    Status { url: String, status: u16 },
    #[error("GitHub rate-limited {url} with {status}")]
    RateLimited { url: String, status: u16 },
    #[error("GitHub's answer to {url} is not readable: {message}")]
    Body { url: String, message: String },
    #[error(transparent)]
    State(#[from] StateError),
}

/// What one candidate read found.
#[derive(Debug)]
pub enum CiRead {
    /// The source asked not to be polled before this time.
    Deferred(Timestamp),
    /// The state of each commit asked for, in order, together with the active
    /// candidate's evaluated requirement standing (or failure) when the
    /// candidate was read.
    States {
        commits: Vec<CommitChecks>,
        candidate_requirements: Option<Result<CandidateRequirements, CiError>>,
    },
}

/// One observed commit with the original failed check identities for delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitChecks {
    pub state: CiState,
    pub failed_checks: Vec<CheckRun>,
    /// On a project that opted in, the state of the reviewer bot's review
    /// status the commit carries.
    pub review_status: Option<String>,
    /// On a project that opted in to outside contributions, the verified
    /// project App's `instrukt/contribution-bar` check standing separated from CI.
    pub bar_state: Option<ContributionBarState>,
}

/// One commit's raw reduced status and check-run evidence alongside its
/// classified summary, retained for candidate requirement evaluation.
pub(crate) struct CommitEvidence {
    pub(crate) checks: CommitChecks,
    pub(crate) status: CombinedStatus,
    pub(crate) runs: CheckRuns,
}

impl CheckRun {
    fn failed(&self) -> bool {
        self.status == "completed"
            && !matches!(
                self.conclusion.as_deref(),
                Some("success" | "neutral" | "skipped")
            )
    }

    pub(crate) fn app_id(&self) -> Option<u64> {
        self.app.as_ref().map(|app| app.id).filter(|&id| id > 0)
    }

    /// Whether this run attests execution of a required check (`skipped` is
    /// benign for optional runs but supplies no evidence for required checks).
    pub(crate) fn attests_execution(&self) -> bool {
        self.status == "completed"
            && matches!(self.conclusion.as_deref(), Some("success" | "neutral"))
    }
}

/// `project`'s conditional-request validators and poll deferral.
pub(crate) fn load_validators(
    state: &RunnerState,
    project: &ProjectSlug,
) -> Result<Validators, StateError> {
    let loaded = state.read(|conn, path| {
        let sql = state::sql(path);
        let mut statement = conn
            .prepare(
                "SELECT request, etag, body FROM request_validators
                 WHERE project = ?1
                   AND substr(request, 1, length(?2)) != ?2
                   AND substr(request, 1, length(?3)) != ?3
                   AND substr(request, 1, length(?4)) != ?4
                   AND substr(request, 1, length(?5)) != ?5",
            )
            .map_err(&sql)?;
        let answers = statement
            .query_map(
                params![
                    project.as_str(),
                    crate::validators::MENTIONS_PREFIX,
                    crate::validators::REVIEW_PREFIX,
                    crate::validators::COREVIEW_PREFIX,
                    crate::validators::CONTRIBUTIONS_PREFIX,
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        Cached {
                            etag: row.get(1)?,
                            body: row.get(2)?,
                        },
                    ))
                },
            )
            .map_err(&sql)?
            .collect::<Result<BTreeMap<_, _>, _>>()
            .map_err(&sql)?;
        let not_before: Option<(String, Option<String>)> = conn
            .query_row(
                "SELECT until, cause FROM poll_deferrals WHERE project = ?1",
                params![project.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(&sql)?;
        Ok(Validators {
            answers,
            removed: BTreeSet::new(),
            cause: not_before.as_ref().and_then(|(_, cause)| cause.clone()),
            not_before: not_before
                .map(|(text, _)| {
                    text.parse::<Timestamp>()
                        .map_err(|e| state::invalid(path, e))
                })
                .transpose()?,
        })
    })?;
    Ok(loaded.unwrap_or_default())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatusRoute {
    Combined,
    Listing,
}

/// Separates ONLY check runs named `instrukt/contribution-bar` published by
/// the verified project App (`bar.app_id`) from ordinary CI check runs.
/// Same-name runs from any other App and unrelated contexts from the same App
/// stay in ordinary CI.
pub fn separate_contribution_bar(
    checks: &CheckRuns,
    bar: Option<ContributionBarIdentity>,
) -> (CheckRuns, Option<ContributionBarState>) {
    let Some(bar) = bar else {
        return (checks.clone(), None);
    };
    let mut ci_runs = Vec::with_capacity(checks.check_runs.len());
    let mut latest_bar: Option<(u64, usize, &CheckRun)> = None;
    for (idx, run) in checks.check_runs.iter().enumerate() {
        if run.name == crate::contributions::CONTRIBUTION_BAR_CHECK_NAME
            && run.app_id() == Some(bar.app_id)
        {
            let replace = latest_bar
                .is_none_or(|(prev_id, prev_idx, _)| (run.id, idx) >= (prev_id, prev_idx));
            if replace {
                latest_bar = Some((run.id, idx, run));
            }
        } else {
            ci_runs.push(run.clone());
        }
    }
    let bar_state = latest_bar.map(|(_, _, run)| {
        if run.attests_execution() {
            ContributionBarState::Satisfied
        } else if run.failed() {
            ContributionBarState::Failed
        } else {
            ContributionBarState::Pending
        }
    });
    (
        CheckRuns {
            total_count: ci_runs.len(),
            check_runs: ci_runs,
        },
        bar_state,
    )
}

/// Shared status + check-run page walk for one commit (`base` =
/// `{api_url}/repos/{repository}/commits/{commit}`), parameterized over how a
/// single page URL is fetched (`Some(body)` when available, `None` when absent
/// from the local cache). Owned here once so live reads (`CiClient::read`) and
/// lock-free cached reads (`cached_commit_checks`) cannot diverge.
pub(crate) fn walk_commit_checks(
    base: &str,
    status_route: StatusRoute,
    reviewer: Option<&instrukt_core::github::Bot>,
    contribution_bar: Option<ContributionBarIdentity>,
    mut fetch_page: impl FnMut(&str) -> Result<Option<String>, CiError>,
) -> Result<Option<CommitEvidence>, CiError> {
    let (status, review_status) = match status_route {
        StatusRoute::Listing => {
            let mut all: Vec<StatusEntry> = Vec::new();
            for page in 1.. {
                let paged = format!("{base}/statuses?per_page={STATUS_PAGE}&page={page}");
                let Some(body) = fetch_page(&paged)? else {
                    return Ok(None);
                };
                let items: Vec<StatusEntry> = parse(&paged, &body)?;
                let full = items.len() == STATUS_PAGE;
                all.extend(items);
                if !full {
                    break;
                }
            }
            reduce(&all, reviewer)
        }
        StatusRoute::Combined => {
            let url = format!("{base}/status");
            let Some(body) = fetch_page(&url)? else {
                return Ok(None);
            };
            (parse(&url, &body)?, None)
        }
    };
    let checks_url = format!("{base}/check-runs");
    let Some(first_body) = fetch_page(&checks_url)? else {
        return Ok(None);
    };
    let mut checks: CheckRuns = parse(&checks_url, &first_body)?;
    let mut page = 2;
    while checks.check_runs.len() < checks.total_count {
        let next_url = format!("{checks_url}?page={page}");
        let Some(next_body) = fetch_page(&next_url)? else {
            return Ok(None);
        };
        let next: CheckRuns = parse(&next_url, &next_body)?;
        if next.check_runs.is_empty() {
            return Err(CiError::Body {
                url: next_url,
                message: "check-run pagination ended before its reported total".to_owned(),
            });
        }
        checks.total_count = checks.total_count.max(next.total_count);
        checks.check_runs.extend(next.check_runs);
        page += 1;
    }
    let (ci_checks, bar_state) = separate_contribution_bar(&checks, contribution_bar);
    let failed_checks = ci_checks
        .check_runs
        .iter()
        .filter(|run| run.failed())
        .cloned()
        .collect();
    let state = classify(&status, &ci_checks);
    Ok(Some(CommitEvidence {
        checks: CommitChecks {
            state,
            failed_checks,
            review_status,
            bar_state,
        },
        status,
        runs: ci_checks,
    }))
}

/// Lock-free read of a commit's previously cached CI state from
/// `request_validators` (zero GitHub calls). Returns `Ok(None)` when any
/// required status or check-run page has not been cached yet.
pub fn cached_commit_checks(
    state: &RunnerState,
    project: &ProjectSlug,
    api_url: &str,
    repository: &str,
    commit: &CommitSha,
    reviewer: Option<&instrukt_core::github::Bot>,
) -> Result<Option<CommitChecks>, CiError> {
    cached_commit_checks_with_bar(state, project, api_url, repository, commit, reviewer, None)
}

/// Lock-free read of a commit's previously cached CI state with optional
/// verified project-App `instrukt/contribution-bar` separation.
pub fn cached_commit_checks_with_bar(
    state: &RunnerState,
    project: &ProjectSlug,
    api_url: &str,
    repository: &str,
    commit: &CommitSha,
    reviewer: Option<&instrukt_core::github::Bot>,
    contribution_bar: Option<ContributionBarIdentity>,
) -> Result<Option<CommitChecks>, CiError> {
    let validators = load_validators(state, project)?;
    let base = format!(
        "{}/repos/{repository}/commits/{commit}",
        api_url.trim_end_matches('/')
    );
    let route = if reviewer.is_some() {
        StatusRoute::Listing
    } else {
        StatusRoute::Combined
    };
    Ok(
        walk_commit_checks(&base, route, reviewer, contribution_bar, |url| {
            Ok(validators.answers.get(url).map(|entry| entry.body.clone()))
        })?
        .map(|evidence| evidence.checks),
    )
}

/// Replaces `project`'s validators and poll deferral in one transaction,
/// applying targeted deletions (`RequestValidators::delete_in_tx`) before
/// upserts so invalidated or ETag-less entries cannot be resurrected offline.
fn save_validators(
    state: &RunnerState,
    project: &ProjectSlug,
    validators: &Validators,
) -> Result<(), StateError> {
    state.write(|tx| {
        let path = state::db_path(tx);
        let sql = state::sql(&path);
        for request in &validators.removed {
            crate::validators::RequestValidators::delete_in_tx(tx, project, request)?;
        }
        for (request, cached) in &validators.answers {
            tx.execute(
                "INSERT INTO request_validators (project, request, etag, body) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (project, request) DO UPDATE SET etag = excluded.etag, body = excluded.body
                 WHERE etag IS NOT excluded.etag OR body IS NOT excluded.body",
                params![project.as_str(), request, cached.etag, cached.body],
            )
            .map_err(&sql)?;
        }
        match validators.not_before {
            Some(until) => tx.execute(
                "INSERT INTO poll_deferrals (project, until, cause) VALUES (?1, ?2, ?3)
                 ON CONFLICT (project) DO UPDATE SET until = excluded.until, cause = excluded.cause",
                params![project.as_str(), until.to_string(), validators.cause],
            ),
            None => tx.execute(
                "DELETE FROM poll_deferrals WHERE project = ?1",
                params![project.as_str()],
            ),
        }
        .map_err(&sql)?;
        Ok(())
    })
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Validators {
    pub(crate) answers: BTreeMap<String, Cached>,
    pub(crate) removed: BTreeSet<String>,
    not_before: Option<Timestamp>,
    cause: Option<String>,
}

impl Validators {
    pub(crate) fn upsert(&mut self, url: String, cached: Cached) {
        self.removed.remove(&url);
        self.answers.insert(url, cached);
    }

    pub(crate) fn invalidate(&mut self, url: &str) {
        self.answers.remove(url);
        self.removed.insert(url.to_owned());
    }
}

/// One kept answer: its validator and its body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cached {
    pub(crate) etag: String,
    pub(crate) body: String,
}

/// GitHub's commit status API for one project's repository.
pub struct CiClient<'a> {
    pub(crate) api_url: String,
    pub(crate) repository: String,
    token: String,
    state: &'a RunnerState,
    project: &'a ProjectSlug,
    /// On a project that opted in, the reviewer identity: statuses are read as
    /// a listing and its review status is set apart and delegated.
    pub(crate) reviewer: Option<ReviewerIdentity>,
    /// On a project that opted in to outside contributions, the verified
    /// project App identity whose `instrukt/contribution-bar` check run is
    /// separated from CI.
    pub(crate) contribution_bar: Option<ContributionBarIdentity>,
    /// Active candidate commit and its canonical branch when candidate
    /// requirements must be observed in this read.
    candidate: Option<(CommitSha, String)>,
    meter: Option<&'a instrukt_outside::CallMeter>,
}

impl<'a> CiClient<'a> {
    pub fn new(
        api_url: &str,
        repository: &str,
        token: String,
        state: &'a RunnerState,
        project: &'a ProjectSlug,
    ) -> Self {
        Self {
            api_url: api_url.trim_end_matches('/').to_owned(),
            repository: repository.to_owned(),
            token,
            state,
            project,
            reviewer: None,
            contribution_bar: None,
            candidate: None,
            meter: None,
        }
    }

    /// Reads statuses as a listing and sets the reviewer bot's review
    /// status apart, as on a project that opted in to automatic review.
    pub fn with_reviewer(mut self, reviewer: ReviewerIdentity) -> Self {
        self.reviewer = Some(reviewer);
        self
    }

    /// Separates the verified project App's `instrukt/contribution-bar` check
    /// run from CI evidence on opted-in projects.
    pub fn with_contribution_bar(mut self, bar: ContributionBarIdentity) -> Self {
        self.contribution_bar = Some(bar);
        self
    }

    /// Identifies the active integration candidate and its canonical branch so
    /// the candidate uses the detailed `/statuses` listing and reads canonical
    /// branch requirements when included in [`Self::read`].
    pub fn with_candidate(mut self, candidate: CommitSha, canonical_branch: String) -> Self {
        self.candidate = Some((candidate, canonical_branch));
        self
    }

    /// Attaches the host-made outside-call meter for CI reads.
    pub fn with_meter(mut self, meter: &'a instrukt_outside::CallMeter) -> Self {
        self.meter = Some(meter);
        self
    }

    /// Reads each of `commits`' CI states at `now`, unless the source
    /// deferred. One poll interval covers the whole read.
    pub fn read(&self, commits: &[&CommitSha], now: Timestamp) -> Result<CiRead, CiError> {
        let mut validators = load_validators(self.state, self.project)?;
        if let Some(not_before) = validators.not_before
            && now < not_before
        {
            return Ok(CiRead::Deferred(not_before));
        }
        let mut interval = None;
        validators.cause = None;
        let mut states = Vec::with_capacity(commits.len());
        let mut failure = None;
        let mut candidate_evidence = None;
        let reviewer_bot = self.reviewer.as_ref().map(|r| &r.bot);
        for commit in commits {
            let is_candidate = self
                .candidate
                .as_ref()
                .is_some_and(|(cand, _)| cand == *commit);
            let status_route = if is_candidate || reviewer_bot.is_some() {
                StatusRoute::Listing
            } else {
                StatusRoute::Combined
            };
            let base = format!(
                "{}/repos/{}/commits/{commit}",
                self.api_url, self.repository
            );
            match walk_commit_checks(
                &base,
                status_route,
                reviewer_bot,
                self.contribution_bar,
                |url| self.get(url, &mut validators, &mut interval).map(Some),
            ) {
                Ok(Some(evidence)) => {
                    states.push(evidence.checks.clone());
                    if is_candidate {
                        candidate_evidence = Some(evidence);
                    }
                }
                Ok(None) => {
                    failure = Some(CiError::Body {
                        url: base,
                        message: "live CI read returned no page body".to_owned(),
                    });
                    break;
                }
                Err(err) => {
                    failure = Some(err);
                    break;
                }
            }
        }
        let candidate_requirements = if failure.is_none()
            && let Some(evidence) = candidate_evidence.as_ref()
            && let Some((_, branch)) = &self.candidate
        {
            Some(_requirements::evaluate_live_candidate_requirements(
                self,
                branch,
                evidence,
                &mut validators,
                &mut interval,
            ))
        } else {
            None
        };
        // A source's poll interval binds whether or not its answer was
        // usable: an error carrying `X-Poll-Interval` still defers the
        // next request.
        validators.not_before =
            interval.and_then(|secs: i64| now.checked_add(SignedDuration::from_secs(secs)).ok());
        save_validators(self.state, self.project, &validators)?;
        if let Some(err) = failure {
            return Err(err);
        }
        Ok(CiRead::States {
            commits: states,
            candidate_requirements,
        })
    }

    pub(crate) fn get(
        &self,
        url: &str,
        validators: &mut Validators,
        interval: &mut Option<i64>,
    ) -> Result<String, CiError> {
        match conditional_get(
            url,
            &self.token,
            validators.answers.get(url),
            interval,
            self.meter,
            "runner.ci",
        )? {
            Fetched::Unchanged { body } => {
                tracing::debug!(event = "ci_not_modified", url);
                Ok(body)
            }
            Fetched::Fresh { etag, body } => {
                match etag {
                    Some(etag) => {
                        validators.upsert(
                            url.to_owned(),
                            Cached {
                                etag,
                                body: body.clone(),
                            },
                        );
                    }
                    None => {
                        validators.invalidate(url);
                    }
                }
                Ok(body)
            }
        }
    }
}

/// What one conditional GitHub request answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Fetched {
    /// `304`: the validator sent still matches; this is the kept body.
    Unchanged { body: String },
    /// A fresh `2xx` body with the validator GitHub sent for it, if any.
    Fresh { etag: Option<String>, body: String },
}

fn ci_gate() -> &'static instrukt_outside::Gate {
    static GATE: std::sync::OnceLock<instrukt_outside::Gate> = std::sync::OnceLock::new();
    GATE.get_or_init(|| {
        instrukt_outside::Gate::new(
            std::sync::Arc::new(Timestamp::now),
            std::sync::Arc::new(std::time::Instant::now),
            instrukt_outside::Report::log(),
        )
    })
}

fn apply_poll_headers(headers: &http::HeaderMap, now: Timestamp, interval: &mut Option<i64>) {
    let poll_secs = headers
        .get("X-Poll-Interval")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<i64>().ok());
    let retry_secs = instrukt_outside::http::retry_after(headers, now).map(|n| match n {
        instrukt_outside::Named::After { delay, .. } => {
            i64::try_from(delay.as_secs()).unwrap_or(i64::MAX)
        }
        instrukt_outside::Named::At(at) => (at.as_second() - now.as_second()).max(0),
    });
    for secs in poll_secs.into_iter().chain(retry_secs) {
        *interval = Some(interval.map_or(secs, |known| known.max(secs)));
    }
}

/// One conditional `GET` of a GitHub API `url` under `token`, executed through
/// [`octocrab::Octocrab`] and [`instrukt_outside::Gate`]. `cached` is the
/// answer the caller keeps for `url`; a `304` is `Unchanged` only when one was
/// sent. `X-Poll-Interval` and `Retry-After` (parsed via
/// [`instrukt_outside::http::retry_after`]) raise `interval` whether or not the
/// answer is usable.
pub(crate) fn conditional_get(
    url: &str,
    token: &str,
    cached: Option<&Cached>,
    interval: &mut Option<i64>,
    meter: Option<&instrukt_outside::CallMeter>,
    caller: &str,
) -> Result<Fetched, CiError> {
    let req_err = |msg: String| CiError::Request {
        url: url.to_owned(),
        message: msg,
    };
    let uri: http::Uri = url
        .parse()
        .map_err(|e: http::uri::InvalidUri| req_err(e.to_string()))?;
    let (Some(scheme), Some(authority)) = (uri.scheme_str(), uri.authority()) else {
        return Err(req_err("GitHub URL is missing scheme or host".to_owned()));
    };
    let origin = format!("{scheme}://{authority}");
    let route = uri
        .path_and_query()
        .map_or("/", http::uri::PathAndQuery::as_str)
        .to_owned();
    let crab = {
        let _guard = instrukt_outside::runtime::runtime()
            .map_err(|e| req_err(e.to_string()))?
            .enter();
        let mut builder = octocrab::Octocrab::builder()
            .base_uri(&origin)
            .map_err(|e| req_err(e.to_string()))?
            .add_header(http::header::USER_AGENT, "instrukt".to_owned())
            .add_header(
                http::header::ACCEPT,
                "application/vnd.github+json".to_owned(),
            );
        if !token.is_empty() {
            if http::HeaderValue::from_str(&format!("Bearer {token}")).is_err() {
                return Err(CiError::Status {
                    url: url.to_owned(),
                    status: 401,
                });
            }
            builder = builder.personal_token(token.to_owned());
        }
        let client = instrukt_outside::http::shared_no_redirect_client()
            .map_err(|e| req_err(e.to_string()))?;
        builder
            .build_with_reqwest(client)
            .map_err(|e| req_err(e.to_string()))?
    };
    let headers = cached.and_then(|entry| {
        let mut map = http::HeaderMap::new();
        if let Ok(tag) = entry.etag.parse::<octocrab::etag::EntityTag>()
            && octocrab::etag::EntityTag::insert_if_none_match_header(&mut map, tag).is_ok()
        {
            return Some(map);
        }
        map.insert(
            http::header::IF_NONE_MATCH,
            http::HeaderValue::from_str(&entry.etag).ok()?,
        );
        Some(map)
    });
    let key = instrukt_outside::Key::new("github-ci", [origin.as_str()]).item(route.as_str());
    let call_key = instrukt_outside::CallKey::new("github", origin.as_str(), caller);
    let url_owned = url.to_owned();
    let attempted = instrukt_outside::runtime::block_on(ci_gate().attempt_async(
        &key,
        &instrukt_outside::Settings::default(),
        || {
            let meter = meter.cloned();
            let call_key = call_key.clone();
            async move {
                let meter_inner = meter.clone();
                let call_key_inner = call_key.clone();
                let outcome = tokio::time::timeout(REQUEST_TIMEOUT, async move {
                    let resp = match crab._get_with_headers(route, headers).await {
                        Ok(resp) => resp,
                        Err(e) => {
                            if let Some(m) = &meter_inner
                                && instrukt_outside::http::octocrab_error_reached_wire(&e)
                            {
                                m.record_transport_failure(&call_key_inner, m.now());
                            }
                            return instrukt_outside::Tried::Unavailable(
                                instrukt_outside::Unavailable {
                                    reason: instrukt_outside::Reason::Unreachable,
                                    extent: instrukt_outside::Extent::Scope,
                                    named: None,
                                },
                                (
                                    CiError::Request {
                                        url: url_owned.clone(),
                                        message: e.to_string(),
                                    },
                                    None,
                                ),
                            );
                        }
                    };
                    let now = Timestamp::now();
                    let status = resp.status().as_u16();
                    let resp_headers = resp.headers().clone();
                    if let Some(m) = &meter_inner {
                        m.record_http_response(
                            &call_key_inner,
                            instrukt_outside::ChargeRule::GitHub,
                            status,
                            &resp_headers,
                            m.now(),
                        );
                    }
                    let rate_limited = status == 429
                        || (status == 403
                            && (resp_headers.contains_key(http::header::RETRY_AFTER)
                                || resp_headers
                                    .get("x-ratelimit-remaining")
                                    .and_then(|v| v.to_str().ok())
                                    == Some("0")));
                    if rate_limited {
                        let named = instrukt_outside::http::retry_after(&resp_headers, now);
                        return instrukt_outside::Tried::Unavailable(
                            instrukt_outside::Unavailable {
                                reason: instrukt_outside::Reason::RateLimited,
                                extent: instrukt_outside::Extent::Key,
                                named,
                            },
                            (
                                CiError::RateLimited {
                                    url: url_owned.clone(),
                                    status,
                                },
                                Some(resp_headers),
                            ),
                        );
                    }
                    if status >= 500 {
                        let named = instrukt_outside::http::retry_after(&resp_headers, now);
                        return instrukt_outside::Tried::Unavailable(
                            instrukt_outside::Unavailable {
                                reason: instrukt_outside::Reason::Unavailable {
                                    status: Some(status),
                                },
                                extent: instrukt_outside::Extent::Scope,
                                named,
                            },
                            (
                                CiError::Status {
                                    url: url_owned.clone(),
                                    status,
                                },
                                Some(resp_headers),
                            ),
                        );
                    }
                    let etag = octocrab::etag::EntityTag::extract_from_response(&resp)
                        .map(|t| t.to_string())
                        .or_else(|| {
                            resp_headers
                                .get(http::header::ETAG)
                                .and_then(|v| v.to_str().ok())
                                .map(str::to_owned)
                        });
                    let body = if status == 304 || !(200..300).contains(&status) {
                        String::new()
                    } else {
                        match crab.body_to_string(resp).await {
                            Ok(body) => body,
                            Err(e) => {
                                return instrukt_outside::Tried::Defect((
                                    CiError::Body {
                                        url: url_owned.clone(),
                                        message: e.to_string(),
                                    },
                                    Some(resp_headers),
                                ));
                            }
                        }
                    };
                    instrukt_outside::Tried::Done((status, resp_headers, etag, body))
                })
                .await;
                match outcome {
                    Ok(tried) => tried,
                    Err(_) => {
                        if let Some(m) = meter {
                            m.record_transport_failure(&call_key, m.now());
                        }
                        instrukt_outside::Tried::Unavailable(
                            instrukt_outside::Unavailable {
                                reason: instrukt_outside::Reason::TimedOut,
                                extent: instrukt_outside::Extent::Scope,
                                named: None,
                            },
                            (
                                CiError::Request {
                                    url: url.to_owned(),
                                    message: "request timed out".to_owned(),
                                },
                                None,
                            ),
                        )
                    }
                }
            }
        },
    ))
    .map_err(|e| req_err(e.to_string()))?;

    let now = Timestamp::now();
    let (status, resp_headers, etag, body) = match attempted {
        instrukt_outside::Attempted::Done(answer) => answer,
        instrukt_outside::Attempted::Defect((err, headers))
        | instrukt_outside::Attempted::Wait {
            error: Some((err, headers)),
            ..
        } => {
            if let Some(resp_headers) = headers {
                apply_poll_headers(&resp_headers, now, interval);
            }
            return Err(err);
        }
        instrukt_outside::Attempted::Wait { wait, error: None } => {
            let secs = (wait.at().as_second() - now.as_second()).max(0);
            if secs > 0 {
                *interval = Some(interval.map_or(secs, |known| known.max(secs)));
            }
            return Err(if wait.reason() == instrukt_outside::Reason::RateLimited {
                CiError::RateLimited {
                    url: url.to_owned(),
                    status: 429,
                }
            } else {
                CiError::Request {
                    url: url.to_owned(),
                    message: wait.to_string(),
                }
            });
        }
    };

    apply_poll_headers(&resp_headers, now, interval);
    if status == 304
        && let Some(cached) = cached
    {
        return Ok(Fetched::Unchanged {
            body: cached.body.clone(),
        });
    }
    if !(200..300).contains(&status) {
        return Err(CiError::Status {
            url: url.to_owned(),
            status,
        });
    }
    Ok(Fetched::Fresh { etag, body })
}

fn parse<T: serde::de::DeserializeOwned>(url: &str, body: &str) -> Result<T, CiError> {
    serde_json::from_str(body).map_err(|err| CiError::Body {
        url: url.to_owned(),
        message: err.to_string(),
    })
}

/// Honor the observation source's deadline before even attempting credentials.
pub(crate) fn credential_deferral(
    state: &RunnerState,
    project: &ProjectSlug,
    now: Timestamp,
) -> Result<Option<Timestamp>, StateError> {
    Ok(load_validators(state, project)?
        .not_before
        .filter(|until| *until > now))
}
/// Records `cause` as the source's state without deferring it: the next
/// tick reads again.
pub(crate) fn record_source_cause(
    state: &RunnerState,
    project: &ProjectSlug,
    cause: &str,
    now: Timestamp,
) -> Result<(), StateError> {
    let mut validators = load_validators(state, project)?;
    validators.not_before = Some(validators.not_before.map_or(now, |until| until.max(now)));
    validators.cause = Some(cause.to_owned());
    save_validators(state, project, &validators)
}

/// Defers the source for `seconds` from `now`, unless it is already
/// deferred longer: a poll interval one of its reads was given.
pub(crate) fn defer_polling(
    state: &RunnerState,
    project: &ProjectSlug,
    seconds: i64,
    now: Timestamp,
) -> Result<(), StateError> {
    let Ok(until) = now.checked_add(SignedDuration::from_secs(seconds)) else {
        return Ok(());
    };
    let mut validators = load_validators(state, project)?;
    if validators.not_before.is_some_and(|known| known >= until) {
        return Ok(());
    }
    validators.not_before = Some(until);
    save_validators(state, project, &validators)
}

pub(crate) fn record_credential_failure(
    state: &RunnerState,
    project: &ProjectSlug,
    error: &instrukt_core::github::AppError,
    now: Timestamp,
) -> Result<(), StateError> {
    let mut validators = load_validators(state, project)?;
    validators.not_before = Some(match error {
        instrukt_core::github::AppError::RateLimited { until: Some(until) } => *until,
        _ => now,
    });
    validators.cause = Some(error.to_string());
    save_validators(state, project, &validators)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(state: &str, entries: &[&str]) -> CombinedStatus {
        CombinedStatus {
            state: state.into(),
            statuses: entries
                .iter()
                .map(|s| StatusEntry {
                    state: (*s).into(),
                    context: None,
                    creator: None,
                })
                .collect(),
        }
    }

    fn checks(runs: &[(&str, Option<&str>)]) -> CheckRuns {
        CheckRuns {
            total_count: runs.len(),
            check_runs: runs
                .iter()
                .map(|(status, conclusion)| CheckRun {
                    id: 1,
                    name: "test".into(),
                    status: (*status).into(),
                    conclusion: conclusion.map(str::to_owned),
                    app: None,
                })
                .collect(),
        }
    }

    #[test]
    fn nothing_reported_is_pending_not_green() {
        assert_eq!(
            classify(&status("pending", &[]), &checks(&[])),
            CiState::NothingReported
        );
    }

    #[test]
    fn green_needs_a_successful_status_or_none_and_every_check_concluded_well() {
        assert_eq!(
            classify(&status("success", &["success"]), &checks(&[])),
            CiState::Green
        );
        assert_eq!(
            classify(
                &status("pending", &[]),
                &checks(&[
                    ("completed", Some("success")),
                    ("completed", Some("skipped")),
                    ("completed", Some("neutral"))
                ])
            ),
            CiState::Green
        );
        assert_eq!(
            classify(
                &status("success", &["success"]),
                &checks(&[("in_progress", None)])
            ),
            CiState::Pending
        );
        assert_eq!(
            classify(&status("pending", &["pending"]), &checks(&[])),
            CiState::Pending
        );
    }

    #[test]
    fn any_failure_is_red() {
        assert_eq!(
            classify(&status("failure", &["failure"]), &checks(&[])),
            CiState::Red
        );
        assert_eq!(
            classify(&status("error", &["error", "pending"]), &checks(&[])),
            CiState::Red
        );
        assert_eq!(
            classify(
                &status("success", &["success"]),
                &checks(&[("completed", Some("timed_out")), ("queued", None)])
            ),
            CiState::Red
        );
        assert_eq!(CiState::Red.completed(), Some(CiResult::Failure));
        assert_eq!(CiState::Pending.completed(), None);
    }

    #[test]
    fn no_ci_is_decided_from_the_canonical_head_never_from_the_candidate() {
        use CandidateRequirements::NoneRequired;
        use CiState::{Green, NothingReported, Pending, Red};
        assert_eq!(
            candidate_result(NothingReported, Some(NothingReported), None, NoneRequired),
            Some(CiResult::NoCi)
        );
        assert_eq!(
            candidate_result(NothingReported, Some(Green), None, NoneRequired),
            None
        );
        assert_eq!(
            candidate_result(NothingReported, Some(Pending), None, NoneRequired),
            None
        );
        assert_eq!(
            candidate_result(NothingReported, None, None, NoneRequired),
            None
        );
        assert_eq!(
            candidate_result(Pending, Some(NothingReported), None, NoneRequired),
            None
        );
        assert_eq!(
            candidate_result(Green, Some(NothingReported), None, NoneRequired),
            Some(CiResult::Success)
        );
        assert_eq!(
            candidate_result(Red, Some(Green), None, NoneRequired),
            Some(CiResult::Failure)
        );
    }

    #[test]
    fn no_ci_is_withheld_when_canonical_requirements_are_unsatisfied() {
        assert_eq!(
            candidate_result(
                CiState::NothingReported,
                Some(CiState::NothingReported),
                None,
                CandidateRequirements::Unsatisfied,
            ),
            None
        );
    }

    #[test]
    fn no_ci_is_withheld_when_canonical_requirements_are_unavailable() {
        assert_eq!(
            candidate_result(
                CiState::NothingReported,
                Some(CiState::NothingReported),
                None,
                CandidateRequirements::Unavailable,
            ),
            None
        );
    }

    #[test]
    fn green_candidate_completes_when_requirements_are_satisfied() {
        assert_eq!(
            candidate_result(
                CiState::Green,
                Some(CiState::Green),
                None,
                CandidateRequirements::Satisfied,
            ),
            Some(CiResult::Success)
        );
    }

    #[test]
    fn green_candidate_stays_pending_when_requirements_are_unsatisfied() {
        assert_eq!(
            candidate_result(
                CiState::Green,
                Some(CiState::Green),
                None,
                CandidateRequirements::Unsatisfied,
            ),
            None
        );
    }

    #[test]
    fn green_candidate_stays_pending_when_requirements_are_unavailable() {
        assert_eq!(
            candidate_result(
                CiState::Green,
                Some(CiState::Green),
                None,
                CandidateRequirements::Unavailable,
            ),
            None
        );
    }

    #[test]
    fn red_candidate_fails_even_when_requirements_are_unavailable() {
        assert_eq!(
            candidate_result(
                CiState::Red,
                Some(CiState::Green),
                None,
                CandidateRequirements::Unavailable,
            ),
            Some(CiResult::Failure)
        );
    }

    #[test]
    fn red_candidate_fails_even_when_requirements_are_unsatisfied() {
        assert_eq!(
            candidate_result(
                CiState::Red,
                Some(CiState::Green),
                None,
                CandidateRequirements::Unsatisfied,
            ),
            Some(CiResult::Failure)
        );
    }

    fn reviewer() -> instrukt_core::github::Bot {
        instrukt_core::github::Bot {
            id: 3,
            node_id: "BOT_3".into(),
            login: "reviewer[bot]".into(),
        }
    }

    fn listed(context: &str, state: &str, creator: (u64, &str)) -> StatusEntry {
        StatusEntry {
            state: state.into(),
            context: Some(context.into()),
            creator: Some(serde_json::json!({"id": creator.0, "node_id": creator.1})),
        }
    }

    fn gate(needs_work: bool, status: Option<&str>) -> ReviewGate {
        ReviewGate {
            gate_hold: None,
            automatic_review: true,
            needs_work,
            status: status.map(str::to_owned),
            contribution_bar_required: false,
            contribution_bar_state: None,
        }
    }

    #[test]
    fn local_gate_holds_govern_candidate_even_when_automatic_review_is_off() {
        use crate::events::GateHoldCause;
        let revised = ReviewGate {
            gate_hold: Some(GateHoldCause::RevisedChangesRequested),
            automatic_review: false,
            needs_work: false,
            status: Some("success".into()),
            contribution_bar_required: false,
            contribution_bar_state: None,
        };
        assert_eq!(
            candidate_result(
                CiState::Green,
                Some(CiState::Green),
                Some(&revised),
                CandidateRequirements::Unavailable,
            ),
            Some(CiResult::Failure)
        );
        let owner = ReviewGate {
            gate_hold: Some(GateHoldCause::OwnerGate),
            automatic_review: false,
            needs_work: false,
            status: Some("success".into()),
            contribution_bar_required: false,
            contribution_bar_state: None,
        };
        assert_eq!(
            candidate_result(
                CiState::Green,
                Some(CiState::Green),
                Some(&owner),
                CandidateRequirements::Satisfied,
            ),
            None
        );
        assert_eq!(
            candidate_result(
                CiState::NothingReported,
                Some(CiState::NothingReported),
                Some(&owner),
                CandidateRequirements::NoneRequired,
            ),
            None
        );
        let pending_status = gate(false, Some("pending"));
        assert_eq!(
            candidate_result(
                CiState::Green,
                Some(CiState::Green),
                Some(&pending_status),
                CandidateRequirements::Satisfied,
            ),
            None
        );
    }

    #[test]
    fn a_needs_work_verdict_fails_the_candidate_whatever_status_it_carries() {
        assert_eq!(
            candidate_result(
                CiState::Green,
                None,
                Some(&gate(true, Some("success"))),
                CandidateRequirements::Unavailable,
            ),
            Some(CiResult::Failure)
        );
    }

    #[test]
    fn a_candidate_without_a_review_status_is_pending() {
        assert_eq!(
            candidate_result(
                CiState::Green,
                None,
                Some(&gate(false, None)),
                CandidateRequirements::Satisfied,
            ),
            None
        );
    }

    #[test]
    fn a_failing_review_status_fails_the_candidate() {
        assert_eq!(
            candidate_result(
                CiState::Green,
                None,
                Some(&gate(false, Some("failure"))),
                CandidateRequirements::Unavailable,
            ),
            Some(CiResult::Failure)
        );
    }

    #[test]
    fn an_approving_review_status_leaves_the_ci_result() {
        assert_eq!(
            candidate_result(
                CiState::Red,
                None,
                Some(&gate(false, Some("success"))),
                CandidateRequirements::Unavailable,
            ),
            Some(CiResult::Failure)
        );
        assert_eq!(
            candidate_result(
                CiState::Green,
                None,
                Some(&gate(false, Some("success"))),
                CandidateRequirements::Satisfied,
            ),
            Some(CiResult::Success)
        );
    }

    #[test]
    fn approving_review_status_does_not_bypass_unsatisfied_requirements() {
        assert_eq!(
            candidate_result(
                CiState::Green,
                None,
                Some(&gate(false, Some("success"))),
                CandidateRequirements::Unsatisfied,
            ),
            None
        );
    }

    #[test]
    fn reduce_without_reviewer_treats_review_context_as_ordinary_and_deduplicates_case_insensitively()
     {
        let listing = [
            listed("CI", "success", (9, "U_9")),
            listed("ci", "failure", (9, "U_9")),
            listed("instrukt/review", "failure", (3, "BOT_3")),
        ];
        let (status, review) = reduce(&listing, None);
        assert_eq!(review, None);
        assert_eq!(status.statuses.len(), 2);
        assert_eq!(classify(&status, &checks(&[])), CiState::Red);
    }

    #[test]
    fn the_reviewer_bots_status_is_no_ci_result() {
        let listing = [listed("instrukt/review", "failure", (3, "BOT_3"))];
        let (status, review) = reduce(&listing, Some(&reviewer()));
        assert_eq!(review.as_deref(), Some("failure"));
        assert_eq!(classify(&status, &checks(&[])), CiState::NothingReported);
    }

    #[test]
    fn without_the_reviewer_bots_status_the_ci_statuses_classify_as_before() {
        let listing = [listed("ci", "success", (9, "U_9"))];
        let (status, review) = reduce(&listing, Some(&reviewer()));
        assert_eq!(review, None);
        assert_eq!(classify(&status, &checks(&[])), CiState::Green);
    }

    #[test]
    fn a_context_that_failed_and_then_succeeded_on_a_rerun_is_green() {
        let newest_first = [
            listed("ci", "success", (9, "U_9")),
            listed("ci", "failure", (9, "U_9")),
        ];
        let (status, _) = reduce(&newest_first, Some(&reviewer()));
        assert_eq!(classify(&status, &checks(&[])), CiState::Green);
    }

    #[test]
    fn another_identitys_status_of_the_review_name_is_read_like_any_other() {
        let listing = [
            listed("instrukt/review", "failure", (9, "U_9")),
            listed("instrukt/review", "success", (3, "BOT_3")),
        ];
        let (status, review) = reduce(&listing, Some(&reviewer()));
        assert_eq!(review.as_deref(), Some("success"));
        assert_eq!(classify(&status, &checks(&[])), CiState::Red);
    }

    fn sha(c: char) -> CommitSha {
        CommitSha::parse(&c.to_string().repeat(40)).unwrap()
    }

    #[test]
    fn a_red_canonical_head_is_reported_as_failing_and_nothing_else_is() {
        let project = ProjectSlug::parse("demo").unwrap();
        let head = sha('a');
        assert_eq!(
            events(&project, None, Some(&head), Some(CiState::Red)),
            [Event::MainFailing {
                project: project.clone(),
                head: head.clone()
            }]
        );
        for state in [CiState::Green, CiState::Pending, CiState::NothingReported] {
            assert!(events(&project, None, Some(&head), Some(state)).is_empty());
        }
        let candidate = sha('b');
        assert_eq!(
            events(
                &project,
                Some(CandidateDecision {
                    sha: &candidate,
                    state: CiState::Green,
                    requirements: CandidateRequirements::NoneRequired,
                    review: None,
                }),
                Some(&head),
                Some(CiState::Red),
            ),
            [
                Event::CiCompleted {
                    project: project.clone(),
                    candidate: candidate.clone(),
                    result: CiResult::Success
                },
                Event::MainFailing {
                    project: project.clone(),
                    head
                },
            ]
        );
    }

    #[test]
    fn load_validators_ignores_mention_validators() {
        let dir = tempfile::tempdir().unwrap();
        let home = instrukt_core::home::Home::at_user_home(dir.path().to_path_buf());
        let project = ProjectSlug::parse("demo").unwrap();
        let state = RunnerState::new(&home);
        let mention_validators = crate::validators::RequestValidators::new(state.clone());

        mention_validators
            .put_etag(&project, "mentions:todo-1:issue_comments:7", "\"m-etag\"")
            .unwrap();
        mention_validators
            .put_etag(&project, "coreview:42:pr_reviews", "\"cr-etag\"")
            .unwrap();
        mention_validators
            .save(
                &project,
                &BTreeMap::from([(
                    "review:pulls:page:1".into(),
                    Some(crate::validators::CachedValidator {
                        etag: "\"r-etag\"".into(),
                        body: "[]".into(),
                    }),
                )]),
            )
            .unwrap();
        let mut ci_validators = Validators::default();
        ci_validators.answers.insert(
            "/repos/acme/demo/commits/abc/check-runs".into(),
            Cached {
                etag: "\"ci-etag\"".into(),
                body: "{\"check_runs\":[]}".into(),
            },
        );
        save_validators(&state, &project, &ci_validators).unwrap();

        let loaded = load_validators(&state, &project).unwrap();
        assert_eq!(loaded.answers.len(), 1);
        assert!(
            loaded
                .answers
                .contains_key("/repos/acme/demo/commits/abc/check-runs")
        );
        assert!(
            !loaded
                .answers
                .contains_key("mentions:todo-1:issue_comments:7"),
            "CI validator reads must ignore mention validators under `mentions:`"
        );
        assert!(
            !loaded.answers.contains_key("review:pulls:page:1"),
            "CI validator reads must ignore review validators under `review:`"
        );
        assert!(
            !loaded.answers.contains_key("coreview:42:pr_reviews"),
            "CI validator reads must ignore co-review validators under `coreview:`"
        );
    }
}
