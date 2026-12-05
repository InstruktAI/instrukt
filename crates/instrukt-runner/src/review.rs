//! Automatic review's requests as the runner holds them
//! (`project/instrukt/spec/feature/runner/pull-request-review`, "One review
//! per commit"): what work reads when it admits a verdict. Each answer comes
//! from delivery's own records, the selected runtime or the history store,
//! read without a lock.

mod _asks;
mod _eligibility;
mod _held;
mod _observation;
pub(crate) use _observation::store as observation_store;
mod _presence;
mod _proposals;
mod _requests;

use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::home::Home;
use instrukt_core::ids::CommitSha;
use jiff::Timestamp;

use crate::event_log::DbEventLog;
use crate::events::Event;
use crate::interfaces::{AutomaticReview, ProjectRef};
use crate::state::RunnerState;

pub use _held::{HeldCandidate, HeldCommit, PresenceAnswer, SessionPresence};
pub use _proposals::ProposalReports;
pub(crate) use _requests::live;
pub use _requests::{Disposition, Request, Standing, observed_red, requests};

/// A review answer could not be read.
#[derive(Debug, thiserror::Error)]
pub enum ReviewReadError {
    #[error(transparent)]
    State(#[from] crate::state::StateError),
    #[error("a review request's record is unreadable: {0}")]
    Record(String),
}

/// One opted-in project's review observation in a pass, with the
/// observation credential readiness issued.
pub(crate) struct ReviewPass<'a> {
    pub home: &'a Home,
    /// The active integration candidate, when there is one.
    pub candidate: Option<&'a CommitSha>,
    pub state: &'a RunnerState,
    pub log: &'a DbEventLog,
    pub project: &'a ProjectRef,
    pub api_url: &'a str,
    pub repository: &'a str,
    pub token: &'a str,
    pub port: &'a dyn AutomaticReview,
    /// Work's session bindings, as input delivery passes them: whose
    /// threads delivery sends nothing.
    pub work: Option<&'a dyn crate::interfaces::SessionBindings>,
    /// The moment the wake began.
    pub now: Timestamp,
    /// The operator's clock, read again where publication's credential is
    /// issued: the pass's own requests come first.
    pub clock: &'a dyn Fn() -> Timestamp,
    /// The company the runner hosts, whose lookups answer a company home's
    /// knowledge proposals; none carries none.
    pub company: Option<&'a dyn crate::interfaces::CompanyPorts>,
    /// What this process already raised of knowledge proposals.
    pub reports: &'a ProposalReports,
    /// The project's configuration, runtime registry, and environment.
    pub config: &'a instrukt_core::config::Configuration,
    pub env: &'a instrukt_core::config::Env,
    pub runtimes: &'a crate::runtime::RuntimeRegistry,
}

/// The remote the project's checkout is fetched from.
const REMOTE: &str = "origin";

/// Automatic review's part of the GitHub pass, on a project this pass
/// admitted: its pull requests are observed with the observation
/// credential readiness issued, and publication issues its own credential
/// on `clock`.
#[allow(
    clippy::too_many_arguments,
    reason = "one pass over the project's resolved GitHub source"
)]
pub(crate) fn pass(
    cx: &crate::runner::RunnerContext<'_>,
    state: &RunnerState,
    log: &DbEventLog,
    considered: &crate::runner::Considered,
    candidate: Option<&CommitSha>,
    token: &str,
    api_url: &str,
    repository: &str,
    clock: &dyn Fn() -> Timestamp,
    now: Timestamp,
) {
    let project = &considered.project;
    let Some(port) = &cx.wiring.review else {
        return;
    };
    let pass = ReviewPass {
        home: cx.home,
        candidate,
        state,
        log,
        project,
        api_url,
        repository,
        token,
        port: port.as_ref(),
        work: cx.wiring.work.as_ref().map(|work| work.bindings.as_ref()),
        now,
        clock,
        company: cx.wiring.company.as_deref(),
        reports: cx.reports,
        config: &considered.config,
        env: cx.env,
        runtimes: &cx.wiring.runtimes,
    };
    if let Err(error) = observe(&pass) {
        tracing::warn!(event = "review_observation_failed", project = %project.slug, error = %error);
    }
}

/// Observes the project's open pull requests and asks for the reviews that
/// are owed (`pull-request-review`, Which heads are reviewed, Review
/// requests, One review per commit).
pub(crate) fn observe(pass: &ReviewPass<'_>) -> Result<(), String> {
    let project = &pass.project.slug;
    // A company home's knowledge proposals are opened before the listing,
    // so a pull request opened in this pass is listed and reviewed in it;
    // their pruning fetch stands in for the pass's own.
    let proposals = pass.company.filter(|_| {
        instrukt_core::publication::is_company_repository(&pass.project.root).unwrap_or_else(
            |error| {
                tracing::warn!(event = "proposal_home_unknown", project = %project, error = %error);
                false
            },
        )
    });
    let mut fetched = false;
    if let Some(company) = proposals {
        _proposals::open(pass, company)?;
        fetched = true;
    }
    let mut interval = None;
    let listed = _observation::open_pulls(
        pass.home,
        project,
        pass.api_url,
        pass.repository,
        pass.token,
        &mut interval,
    );
    if let Some(seconds) = interval
        && let Err(error) = crate::ci::defer_polling(pass.state, project, seconds, pass.now)
    {
        tracing::warn!(event = "ci_observation_state_failed", error = %error);
    }
    let pulls = listed.map_err(|error| error.to_string())?;
    let identities = pass.port.identities()?;
    let todo_pulls = pass.port.todo_pulls(project)?;
    let mut heads: BTreeMap<CommitSha, Vec<_eligibility::Eligible>> = BTreeMap::new();
    for pull in &pulls {
        match _eligibility::eligibility(pull, pass.repository, &identities, &todo_pulls) {
            Ok(eligible) => heads
                .entry(eligible.head.clone())
                .or_default()
                .push(eligible),
            Err(reason) => {
                tracing::debug!(event = "review_pull_ineligible", project = %project, pull = pull["number"].as_u64(), reason = ?reason);
            }
        }
    }
    let eligible: Vec<(u64, CommitSha)> = heads
        .iter()
        .flat_map(|(head, at)| at.iter().map(move |pull| (pull.number, head.clone())))
        .collect();
    if let Some(company) = proposals {
        let pulls: Vec<&_eligibility::Eligible> = heads.values().flatten().collect();
        _proposals::hand_off(pass, company, &pulls);
        _proposals::report(pass, company);
    }
    let recognised = match pass.port.publish(
        project,
        pass.repository,
        &eligible,
        pass.candidate,
        pass.now,
        pass.clock,
    ) {
        Ok(recognised) => recognised,
        Err(error) => {
            tracing::warn!(event = "review_publication_failed", project = %project, error = %error);
            BTreeSet::new()
        }
    };
    // The candidate's coverage is derived before any pull request's head is
    // asked for: a covered candidate carries its derived approval, so a pull
    // request at the same head starts no review of it (`github-apps`,
    // Verdict publication).
    let finding = match pass.candidate {
        Some(candidate) => derive_candidate(pass, candidate, &eligible)?,
        None => None,
    };
    let mut owed = BTreeSet::new();
    for (head, mut at_head) in heads {
        if recognised.contains(&head) || pass.port.carries_verdict(project, &head)? {
            continue;
        }
        owed.insert(head.clone());
        let requests = requests(pass.state, project, &head).map_err(|e| e.to_string())?;
        if requests.iter().any(_requests::live) || !_requests::due(&requests, pass.now) {
            continue;
        }
        at_head.sort_by_key(|eligible| eligible.number);
        emit(pass, &head, Some(&at_head[0]), requests.len(), &mut fetched)?;
    }
    _requests::end_unowed(pass.state, project, &owed).map_err(|error| error.to_string())?;
    _asks::sync(pass.state, project, pass.now).map_err(|error| error.to_string())?;
    match (pass.candidate, &finding) {
        (Some(candidate), Some(crate::interfaces::CandidateFinding::Held(held))) => {
            _asks::act(pass, candidate, held)?;
            if held.owes_review() {
                ask_candidate(pass, candidate, &mut fetched)?;
            }
        }
        // A derivation that finds no held candidate, or no candidate at all.
        (_, Some(_)) | (None, None) => _asks::presence_status(pass.home, project, None),
        (Some(_), None) => {}
    }
    if let Err(error) = _asks::retire(pass.state, project, &pass.project.root, REMOTE) {
        tracing::warn!(event = "review_ask_retirement_failed", project = %project, error = %error);
    }
    if let Some(owed) = owed_candidates(pass.candidate, finding.as_ref()) {
        _requests::end_unowed_candidates(pass.state, project, &owed).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The candidate commits still owed a review after this pass, whose queued
/// requests stay; every other queued candidate request ends
/// (`pull-request-review`, One review per commit: a queued request ends when
/// its commit stops being owed). Without an active candidate, or with one
/// whose request is selected or handed over, none is; nor is a held
/// candidate waiting on an author of ours. Nothing is decided while the
/// repository or the runtime cannot answer.
fn owed_candidates(
    candidate: Option<&CommitSha>,
    finding: Option<&crate::interfaces::CandidateFinding>,
) -> Option<BTreeSet<CommitSha>> {
    use crate::interfaces::CandidateFinding;
    match (candidate, finding) {
        (_, Some(CandidateFinding::CannotAnswer(_))) => None,
        (Some(candidate), Some(CandidateFinding::Held(held))) if held.owes_review() => {
            Some(BTreeSet::from([candidate.clone()]))
        }
        (_, Some(CandidateFinding::Held(held))) if held.asks.is_empty() => None,
        _ => Some(BTreeSet::new()),
    }
}

/// Work's finding on the active candidate, derived while no request of it
/// is selected or handed over (`integration-gate`, Review coverage of a
/// candidate); none while one is.
fn derive_candidate(
    pass: &ReviewPass<'_>,
    candidate: &CommitSha,
    eligible: &[(u64, CommitSha)],
) -> Result<Option<crate::interfaces::CandidateFinding>, String> {
    let project = &pass.project.slug;
    let requests = requests(pass.state, project, candidate).map_err(|e| e.to_string())?;
    if requests
        .iter()
        .any(|r| matches!(r.standing, Standing::Selected | Standing::HandedOver))
    {
        return Ok(None);
    }
    let pulls: Vec<u64> = eligible
        .iter()
        .filter(|(_, head)| head == candidate)
        .map(|(number, _)| *number)
        .collect();
    let presence = _presence::RuntimePresence::new(
        pass.home,
        pass.env,
        pass.runtimes,
        pass.state,
        pass.work,
        project,
        pass.now,
    );
    let query = crate::interfaces::CandidateQuery {
        project: pass.project,
        repository: pass.repository,
        candidate,
        pulls: &pulls,
        presence: &presence,
    };
    let finding = pass.port.candidate(&query, pass.now, pass.clock)?;
    tracing::info!(event = "review_candidate_derived", project = %project, candidate = %candidate, finding = ?finding);
    Ok(Some(finding))
}

/// Asks for an uncovered candidate (`pull-request-review`, Candidate
/// requests), unless a request of it is live or the next is not due yet.
fn ask_candidate(
    pass: &ReviewPass<'_>,
    candidate: &CommitSha,
    fetched: &mut bool,
) -> Result<(), String> {
    let requests =
        requests(pass.state, &pass.project.slug, candidate).map_err(|e| e.to_string())?;
    if !requests.iter().any(_requests::live) && _requests::due(&requests, pass.now) {
        emit(pass, candidate, None, requests.len(), fetched)?;
    }
    Ok(())
}

/// Emits the next review request of `head`: addressed to `pull` for a pull
/// request's head, to the integration branch for a candidate. The project's
/// checkout is fetched once per pass first.
fn emit(
    pass: &ReviewPass<'_>,
    head: &CommitSha,
    pull: Option<&_eligibility::Eligible>,
    previous: usize,
    fetched: &mut bool,
) -> Result<(), String> {
    let project = &pass.project.slug;
    if !*fetched {
        // The request's commits must be present where its consumer runs.
        instrukt_core::git::run(&pass.project.root, ["fetch", "--quiet", REMOTE])
            .map_err(|error| error.to_string())?;
        *fetched = true;
    }
    let base_branch = pull.map(|pull| pull.base_branch.as_str());
    let Some(base) = pinned_base(&pass.project.root, head, base_branch)? else {
        tracing::info!(event = "review_request_unpinned", project = %project, head = %head, "no merge base with the canonical branch or the pull request's base branch");
        return Ok(());
    };
    let number = previous as u64 + 1;
    let request = Event::ReviewNeeded {
        project: project.clone(),
        pull_request: pull.map(|pull| pull.number),
        head_branch: pull.map(|pull| pull.head_branch.clone()),
        base_branch: base_branch.map(str::to_owned),
        head: head.clone(),
        base,
        request: number,
    };
    pass.log.log(&request).map_err(|error| error.to_string())?;
    tracing::info!(event = "review_request_emitted", project = %project, head = %head, pull = pull.map(|p| p.number), request = number);
    Ok(())
}

/// The pinned base of `head` in the repository at `root`: its merge base
/// with the canonical branch, else with `base_branch`; none when it shares
/// history with neither.
fn pinned_base(
    root: &std::path::Path,
    head: &CommitSha,
    base_branch: Option<&str>,
) -> Result<Option<CommitSha>, String> {
    let canonical = instrukt_core::git::default_branch(root, REMOTE).map_err(|e| e.to_string())?;
    for branch in std::iter::once(canonical.as_str()).chain(base_branch) {
        // A branch name from GitHub reaches git as one argument behind a
        // fixed prefix, never as an option or through a shell.
        let tracked = format!("refs/remotes/{REMOTE}/{branch}");
        let output =
            instrukt_core::git::run_output(root, ["merge-base", head.as_str(), tracked.as_str()])
                .map_err(|error| error.to_string())?;
        if output.status.success()
            && let Ok(base) = CommitSha::parse(String::from_utf8_lossy(&output.stdout).trim())
        {
            return Ok(Some(base));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interfaces::CandidateFinding;

    fn sha(c: char) -> CommitSha {
        CommitSha::parse(&c.to_string().repeat(40)).unwrap()
    }

    #[test]
    fn without_an_active_candidate_no_candidate_is_owed_a_review() {
        assert_eq!(owed_candidates(None, None), Some(BTreeSet::new()));
    }

    #[test]
    fn a_candidate_whose_request_is_in_flight_leaves_no_other_candidate_owed() {
        assert_eq!(
            owed_candidates(Some(&sha('a')), None),
            Some(BTreeSet::new())
        );
    }

    fn held(asks: usize, answered: bool) -> CandidateFinding {
        let session = instrukt_core::ids::SessionRef::parse("t3:author").unwrap();
        CandidateFinding::Held(HeldCandidate {
            commits: vec![HeldCommit {
                commit: sha('b'),
                sessions: Vec::new(),
            }],
            asks: (0..asks).map(|_| (sha('b'), session.clone())).collect(),
            answered,
        })
    }

    #[test]
    fn a_held_candidate_waiting_on_an_author_is_owed_no_review() {
        let candidate = sha('a');
        for answered in [true, false] {
            assert_eq!(
                owed_candidates(Some(&candidate), Some(&held(1, answered))),
                Some(BTreeSet::new())
            );
        }
    }

    #[test]
    fn nothing_is_decided_while_a_held_candidates_sessions_are_unanswered() {
        assert_eq!(
            owed_candidates(Some(&sha('a')), Some(&held(0, false))),
            None
        );
    }

    #[test]
    fn only_an_uncovered_candidate_no_author_of_ours_can_decide_is_owed_a_review() {
        let candidate = sha('a');
        assert_eq!(
            owed_candidates(Some(&candidate), Some(&held(0, true))),
            Some(BTreeSet::from([candidate.clone()]))
        );
        for covered in [CandidateFinding::Covered, CandidateFinding::Settled] {
            assert_eq!(
                owed_candidates(Some(&candidate), Some(&covered)),
                Some(BTreeSet::new())
            );
        }
    }

    #[test]
    fn nothing_is_decided_while_the_repository_cannot_answer() {
        assert_eq!(
            owed_candidates(
                Some(&sha('a')),
                Some(&CandidateFinding::CannotAnswer("busy".into()))
            ),
            None
        );
    }
}
