//! Automatic review's requests as the runner holds them
//! (`project/instrukt/spec/feature/runner/pull-request-review`, "One review
//! per commit"): what work reads when it admits a verdict. Each answer comes
//! from delivery's own records, the selected runtime or the history store,
//! read without a lock.

mod _asks;
mod _eligibility;
mod _held;
mod _observation;
pub(crate) use _observation::{OpenPullsRequest, load_cached_open_pulls, open_pulls};
mod _prepare;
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
pub(crate) use _prepare::{PreparedReview, partition_pulls, prepare, publish_trigger_from};
pub use _presence::RuntimePresence;
pub use _proposals::ProposalReports;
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
    pub meter: &'a instrukt_outside::CallMeter,
    pub gate: &'a instrukt_outside::Gate,
    pub credentials: Option<&'a dyn crate::interfaces::GitHubCredentials>,
    /// Whether configuration admitted contributor pull-request intake for this
    /// project (`AdmittedProject.contributor_intake`).
    pub contributor_intake: bool,
}

/// The remote the project's checkout is fetched from.
const REMOTE: &str = "origin";

/// Outcome of one automatic-review pass, sharing the loaded open pull requests
/// with dependency-update observation so one round lists GitHub PRs at most once.
pub(crate) struct PassOutcome {
    pub(crate) completed: bool,
    pub(crate) pulls: Option<Vec<serde_json::Value>>,
    pub(crate) pulls_refreshed: bool,
}

/// Automatic review's part of the GitHub pass, on a project this pass
/// admitted: consumes [`PreparedReview`] without repeating Git fetches or
/// local reads. When `force_listing` is true (e.g. a newly discovered
/// dependency branch needs PR metadata), the conditional open-PR listing runs
/// once and its result is returned for reuse.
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
    prepared: PreparedReview,
    force_listing: bool,
    trigger: &mut crate::runner::RoundTrigger<'_>,
    gate: &instrukt_outside::Gate,
    clock: &dyn Fn() -> Timestamp,
) -> PassOutcome {
    let project = &considered.project;
    let Some(port) = &cx.wiring.review else {
        trigger
            .owed
            .retain_review_notices(trigger.notices, trigger.sweep);
        return PassOutcome {
            completed: false,
            pulls: None,
            pulls_refreshed: false,
        };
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
        now: log.now(),
        clock,
        company: cx.wiring.company.as_deref(),
        reports: cx.reports,
        config: &considered.config,
        env: cx.env,
        runtimes: &cx.wiring.runtimes,
        meter: cx.meter,
        gate,
        credentials: cx.wiring.github_credentials.as_deref(),
        contributor_intake: considered.contributor_intake,
    };
    match observe(&pass, prepared, force_listing, trigger) {
        Ok(outcome) => outcome,
        Err(error) => {
            trigger
                .owed
                .retain_review_notices(trigger.notices, trigger.sweep);
            tracing::warn!(event = "review_observation_failed", project = %project.slug, error = %error);
            PassOutcome {
                completed: false,
                pulls: None,
                pulls_refreshed: false,
            }
        }
    }
}

/// Observes the project's open pull requests and asks for the reviews that
/// are owed (`pull-request-review`, Which heads are reviewed, Review
/// requests, One review per commit).
pub(crate) fn observe(
    pass: &ReviewPass<'_>,
    prepared: PreparedReview,
    force_listing: bool,
    trigger: &mut crate::runner::RoundTrigger<'_>,
) -> Result<PassOutcome, String> {
    let project = &pass.project.slug;
    let proposals = pass.company.filter(|_| prepared.is_company_repo);
    let mut fetched = false;
    let mut proposal_obs = None;
    let mut pulls_changed = false;
    if proposals.is_some()
        && let Some(plan_result) = prepared.proposal_plan
    {
        let plan = plan_result?;
        let (obs, changed) = _proposals::open(pass, plan, trigger)?;
        proposal_obs = Some(obs);
        pulls_changed = changed;
        fetched = true;
    }
    let need_listing = trigger.sweep
        || !trigger.notices.pull_requests.is_empty()
        || pulls_changed
        || trigger.owed.review_listing
        || force_listing;
    let pulls_refreshed = need_listing;
    let pulls = if need_listing {
        let mut interval = None;
        let listed = _observation::open_pulls(
            &_observation::OpenPullsRequest {
                state: pass.state,
                project,
                api_url: pass.api_url,
                repository: pass.repository,
                token: pass.token,
                gate: pass.gate,
                meter: pass.meter,
                caller: "runner.review.observe",
            },
            &mut interval,
        );
        if let Some(seconds) = interval
            && let Ok(until) = pass
                .now
                .checked_add(jiff::SignedDuration::from_secs(seconds))
        {
            pass.gate.pace_until(
                &crate::ci::source_gate_key(project),
                instrukt_outside::Reason::RateLimited,
                until,
            );
        }
        match listed {
            Ok(pulls) => {
                trigger.owed.review_listing = false;
                pulls
            }
            Err(error) => {
                if let Some(credentials) = pass.credentials {
                    match error {
                        crate::ci::CiError::Status { status, .. } => {
                            credentials.observe_http_status(
                                pass.repository,
                                instrukt_core::github::Operation::ReviewObserve,
                                status,
                                false,
                            );
                        }
                        crate::ci::CiError::RateLimited { status, .. } => {
                            credentials.observe_http_status(
                                pass.repository,
                                instrukt_core::github::Operation::ReviewObserve,
                                status,
                                true,
                            );
                        }
                        _ => {}
                    }
                }
                trigger.owed.review_listing = true;
                return Err(error.to_string());
            }
        }
    } else if let Some(cached) = prepared.cached_pulls {
        cached
    } else {
        _observation::load_cached_open_pulls(pass.state, project)
            .map_err(|error| error.to_string())?
    };
    let identities = match prepared.identities {
        Some(identities) => identities,
        None => pass.port.identities()?,
    };
    let todo_pulls = match prepared.todo_pulls {
        Some(todo_pulls) => todo_pulls,
        None => pass.port.todo_pulls(project)?,
    };
    let adopted_pulls = match prepared.adopted_pulls {
        Some(adopted) => adopted,
        None => pass.port.adopted_pulls(project)?,
    };
    let (heads, outside_pulls) = partition_pulls(
        project,
        &pulls,
        pass.repository,
        &identities,
        &todo_pulls,
        &adopted_pulls,
    );
    let eligible: Vec<(u64, CommitSha)> = heads
        .iter()
        .flat_map(|(head, at)| at.iter().map(move |pull| (pull.number, head.clone())))
        .collect();
    observe_pull_coreview(pass, &heads, trigger);
    let publish_trigger = publish_trigger_from(trigger);
    if pass.contributor_intake {
        let mut intake_notices = trigger.notices.pull_requests.clone();
        intake_notices.extend(trigger.notices.review_pulls.iter().copied());
        intake_notices.extend(trigger.notices.issues.iter().copied());
        match pass.port.run_intake_pass(
            &crate::interfaces::IntakePass {
                project: pass.project,
                api_url: pass.api_url,
                repository: pass.repository,
                outside_pulls: &outside_pulls,
                sweep: trigger.sweep,
                notice_pulls: &intake_notices,
            },
            pass.now,
        ) {
            Ok(escalations) => {
                let notify_configured = matches!(
                    pass.config.runner_notify(),
                    Ok(instrukt_core::config::Notify::Command(_)
                        | instrukt_core::config::Notify::Connector(_))
                );
                if notify_configured && !escalations.is_empty() {
                    emit_outside_pr_attention(pass, project, &escalations);
                }
            }
            Err(error) => {
                tracing::warn!(
                    event = "contributor_intake_pass_failed",
                    project = %project,
                    error = %error
                );
            }
        }
    }
    let recognised = match pass.port.publish(
        &crate::interfaces::PublishPass {
            project: pass.project,
            repository: pass.repository,
            eligible: &eligible,
            candidate: pass.candidate,
            trigger: &publish_trigger,
            contributor_intake: pass.contributor_intake,
        },
        pass.now,
        pass.clock,
    ) {
        Ok(recognised) => recognised,
        Err(error) => {
            tracing::warn!(event = "review_publication_failed", project = %project, error = %error);
            BTreeSet::new()
        }
    };
    for (head, at_head) in &heads {
        if recognised.contains(head) || pass.port.carries_verdict(project, head)? {
            continue;
        }
        let head_requests = requests(pass.state, project, head).map_err(|e| e.to_string())?;
        if head_requests
            .iter()
            .any(|r| matches!(r.standing, Standing::Selected | Standing::HandedOver))
        {
            continue;
        }
        ensure_fetched(&pass.project.root, &mut fetched)?;
        let mut pulls_for_head: Vec<u64> = at_head.iter().map(|pull| pull.number).collect();
        pulls_for_head.sort_unstable();
        pulls_for_head.dedup();
        pass.port.derive_pull_head(
            &crate::interfaces::PullHeadQuery {
                project: pass.project,
                repository: pass.repository,
                head,
                pulls: &pulls_for_head,
                trigger: &publish_trigger,
            },
            pass.now,
            pass.clock,
        )?;
    }
    if let Some(company) = proposals {
        let pulls: Vec<&_eligibility::Eligible> = heads.values().flatten().collect();
        if let Some(mut obs) = proposal_obs {
            _proposals::hand_off(pass, company, &pulls, &mut obs);
            let maintenance_cx = crate::maintenance::EvalContext::new(
                pass.home,
                pass.state,
                pass.config,
                pass.now,
                crate::maintenance::AnnouncePolicy::DeferToWake,
            );
            crate::maintenance::observe_proposals(
                &maintenance_cx,
                project,
                obs.blocked,
                obs.incomplete,
            );
        }
        _proposals::report(pass, company);
    }
    // The candidate's coverage is derived before any pull request's head is
    // asked for: a covered candidate carries its derived approval, so a pull
    // request at the same head starts no review of it (`github-apps`,
    // Verdict publication).
    let finding = match pass.candidate {
        Some(candidate) => derive_candidate(pass, candidate, &eligible, &publish_trigger)?,
        None => None,
    };
    let mut owed = BTreeSet::new();
    for (head, mut at_head) in heads {
        if recognised.contains(&head) || pass.port.carries_verdict(project, &head)? {
            continue;
        }
        owed.insert(head.clone());
        let requests = requests(pass.state, project, &head).map_err(|e| e.to_string())?;
        if !requests.is_empty() {
            continue;
        }
        at_head.sort_by_key(|eligible| eligible.number);
        emit(pass, &head, Some(&at_head[0]), &mut fetched)?;
    }
    _requests::end_unowed(pass.state, project, &owed).map_err(|error| error.to_string())?;
    match (pass.candidate, &finding) {
        (Some(candidate), Some(crate::interfaces::CandidateFinding::Held(held))) => {
            _asks::act(pass, candidate, held)?;
            if held.owes_review() {
                ask_candidate(pass, candidate, &mut fetched)?;
            }
        }
        (Some(candidate), Some(crate::interfaces::CandidateFinding::HeldByGate(gate_holds))) => {
            _asks::presence_status(pass.home, project, None);
            pass.log
                .log(&Event::CandidateHeld {
                    project: project.clone(),
                    candidate: candidate.clone(),
                    commits: Vec::new(),
                    gate_holds: gate_holds.clone(),
                })
                .map_err(|error| error.to_string())?;
        }
        // A derivation that finds no held candidate, or no candidate at all.
        (_, Some(_)) | (None, None) => _asks::presence_status(pass.home, project, None),
        (Some(_), None) => {}
    }
    if let Some(owed) = owed_candidates(pass.candidate, finding.as_ref()) {
        _requests::end_unowed_candidates(pass.state, project, &owed).map_err(|e| e.to_string())?;
    }
    let completed = trigger.owed.review_sweep_finished();
    Ok(PassOutcome {
        completed,
        pulls: Some(pulls),
        pulls_refreshed,
    })
}

/// Observes pull-request co-review input on open eligible pull requests and
/// routes coordinates-only wakes through [`RuntimePresence`] into
/// `runner.review_input_received` or `runner.review_successor_needed`.
///
/// On a sweep round, every open eligible pull request is observed; between
/// sweeps, only pull requests named by a review/issue change notice or
/// retained in `trigger.owed.coreview_pulls` are observed.
fn observe_pull_coreview(
    pass: &ReviewPass<'_>,
    heads: &BTreeMap<CommitSha, Vec<_eligibility::Eligible>>,
    trigger: &mut crate::runner::RoundTrigger<'_>,
) {
    let project = &pass.project.slug;
    let eligible_numbers: BTreeSet<u64> =
        heads.values().flatten().map(|pull| pull.number).collect();
    trigger
        .owed
        .coreview_pulls
        .retain(|number| eligible_numbers.contains(number));
    let wanted_numbers: Option<BTreeSet<u64>> = if trigger.sweep {
        None
    } else {
        let selected: BTreeSet<u64> = trigger
            .notices
            .review_pulls
            .iter()
            .chain(trigger.notices.issues.iter())
            .chain(trigger.owed.coreview_pulls.iter())
            .copied()
            .filter(|number| eligible_numbers.contains(number))
            .collect();
        if selected.is_empty() {
            return;
        }
        Some(selected)
    };
    let mut observed = Vec::new();
    for (head, pulls) in heads {
        let matching: Vec<&_eligibility::Eligible> = pulls
            .iter()
            .filter(|pull| {
                wanted_numbers
                    .as_ref()
                    .is_none_or(|wanted| wanted.contains(&pull.number))
            })
            .collect();
        if matching.is_empty() {
            continue;
        }
        let active_session = match requests(pass.state, project, head) {
            Ok(reqs) => reqs
                .into_iter()
                .rev()
                .find(|req| req.standing == Standing::HandedOver)
                .and_then(|req| req.session),
            Err(error) => {
                tracing::warn!(
                    event = "coreview_requests_unreadable",
                    project = %project,
                    head = %head,
                    error = %error
                );
                None
            }
        };
        for pull in matching {
            observed.push(crate::interfaces::CoreviewObservedPull {
                pull_request: pull.number,
                head: head.clone(),
                base: pull.base.clone(),
                target_reviewer: active_session.clone(),
            });
        }
    }
    if observed.is_empty() {
        return;
    }
    let attempted_pulls: Vec<u64> = observed.iter().map(|pull| pull.pull_request).collect();
    let coreview = match pass
        .port
        .observe_coreview(pass.project, &observed, pass.now, pass.clock)
    {
        Ok(coreview) => coreview,
        Err(error) => {
            trigger.owed.coreview_failed(attempted_pulls, &error);
            tracing::warn!(
                event = "coreview_observation_failed",
                project = %project,
                error = %error
            );
            return;
        }
    };
    for number in &attempted_pulls {
        trigger.owed.coreview_pulls.remove(number);
    }
    let pending_keys: Vec<_> = coreview
        .wakes
        .iter()
        .map(|wake| {
            (
                wake.pull_request,
                wake.surface_kind,
                wake.comment_key.clone(),
            )
        })
        .collect();
    let confirmed = if coreview.wakes.is_empty() {
        Vec::new()
    } else {
        let presence = _presence::RuntimePresence::new(
            pass.home,
            pass.env,
            pass.runtimes,
            pass.state,
            pass.work,
            project,
            pass.now,
        );
        route_coreview_wakes(project, pass.log, &presence, coreview.wakes).0
    };
    for (pull_request, surface_kind, comment_key) in pending_keys {
        if !confirmed.iter().any(|c| {
            c.pull_request == pull_request
                && c.surface_kind == surface_kind
                && c.comment_key == comment_key
        }) {
            trigger.owed.coreview_pulls.insert(pull_request);
        }
    }
    if let Err(error) = coreview.handover.confirm(&confirmed) {
        tracing::warn!(
            event = "coreview_handover_confirm_failed",
            project = %project,
            error = %error
        );
    }
}

/// Routes coordinates-only co-review wakes through `presence` into
/// `runner.review_input_received` (`Held`) or `runner.review_successor_needed`
/// (`NotHeld`), leaving `CannotSay` unconfirmed so cursors do not advance and
/// the next tick retries. Returns `(confirmed, newly_appended_count)`.
pub(crate) fn route_coreview_wakes(
    project: &instrukt_core::ids::ProjectSlug,
    log: &DbEventLog,
    presence: &dyn SessionPresence,
    wakes: Vec<crate::interfaces::PendingCoreviewWake>,
) -> (Vec<crate::interfaces::ConfirmedCoreviewWake>, usize) {
    let mut confirmed = Vec::new();
    let mut appended = 0usize;
    for wake in wakes {
        let answer = presence.presence(&wake.target_reviewer.to_string());
        let event = match answer {
            PresenceAnswer::Held => Event::ReviewInputReceived {
                project: project.clone(),
                pull_request: wake.pull_request,
                head: wake.head,
                base: wake.base,
                todo: wake.todo_slug,
                comment_key: wake.comment_key.clone(),
                surface_kind: wake.surface_kind,
                thread_key: wake.thread_key,
                diff_path: wake.diff_path,
                diff_line: wake.diff_line,
                target_session: wake.target_reviewer,
            },
            PresenceAnswer::NotHeld => Event::ReviewSuccessorNeeded {
                project: project.clone(),
                pull_request: wake.pull_request,
                head: wake.head,
                base: wake.base,
                todo: wake.todo_slug,
                comment_key: wake.comment_key.clone(),
                surface_kind: wake.surface_kind,
                thread_key: wake.thread_key,
                diff_path: wake.diff_path,
                diff_line: wake.diff_line,
                original_session: wake.target_reviewer,
            },
            PresenceAnswer::CannotSay => {
                tracing::warn!(
                    event = "coreview_presence_unanswered",
                    project = %project,
                    pull_request = wake.pull_request,
                    comment_key = %wake.comment_key,
                    session = %wake.target_reviewer,
                    "failing closed without advancing co-review cursor"
                );
                continue;
            }
        };
        match log.log(&event) {
            Ok(outcome) => {
                if outcome == crate::events::AppendOutcome::Appended {
                    appended += 1;
                }
                confirmed.push(crate::interfaces::ConfirmedCoreviewWake {
                    pull_request: wake.pull_request,
                    surface_kind: wake.surface_kind,
                    comment_key: wake.comment_key,
                });
            }
            Err(error) => {
                tracing::warn!(
                    event = "coreview_event_log_failed",
                    project = %project,
                    pull_request = wake.pull_request,
                    comment_key = %wake.comment_key,
                    error = %error
                );
            }
        }
    }
    (confirmed, appended)
}

/// Records local `OperatorAttentionRequested` occurrences for assessed,
/// un-notified outside pull requests so the retained `operator-alert` consumer
/// delivers them with retry and records `notified_at` only after delivery.
fn emit_outside_pr_attention(
    pass: &ReviewPass<'_>,
    project: &instrukt_core::ids::ProjectSlug,
    escalations: &[crate::interfaces::OutsidePrEscalation],
) {
    let source = match instrukt_core::machine::machine_id(pass.home) {
        Ok(id) => id.to_string(),
        Err(err) => {
            tracing::warn!(
                event = "contributor_intake_machine_id_failed",
                project = %project,
                error = %err
            );
            return;
        }
    };
    let context = crate::events::EmissionContext {
        source,
        time: pass.now,
        project_owner: crate::events::EventHomeOwner::Unresolved,
        caller_session: None,
    };
    for esc in escalations {
        let short = &esc.head_sha.as_str()[..12.min(esc.head_sha.as_str().len())];
        let digest_prefix = &esc.proposal_digest[..8.min(esc.proposal_digest.len())];
        let flag_label = if esc.screening_flagged {
            " [screening flagged]"
        } else {
            ""
        };
        let summary = format!(
            "Outside PR #{} ({short}) assessed — recommendation: {}{flag_label}. Run `instrukt review outside show {}` to inspect.",
            esc.pr_number, esc.recommendation, esc.pr_number
        );
        let episode = format!(
            "outside-pr:{}/{}:{}:{}",
            project,
            esc.pr_number,
            esc.head_sha.as_str(),
            digest_prefix
        );
        let envelope = match (crate::events::OperatorAttentionRequested {
            session: None,
            role: None,
            home: Some(crate::standing::BindingHome::Project(project.clone())),
            episode,
            summary,
            run_id: None,
            deep_link: Some(esc.pr_url.clone()),
            computer_name: None,
        })
        .envelope(&context)
        {
            Ok(env) => env,
            Err(err) => {
                tracing::warn!(
                    event = "contributor_intake_attention_envelope_failed",
                    project = %project,
                    pull = esc.pr_number,
                    error = %err
                );
                continue;
            }
        };
        if let Err(err) = pass.state.write::<_, crate::state::StateError>(|tx| {
            let _ = crate::event_log::record_on(
                tx,
                &envelope,
                crate::transport::EventScope::Local,
                pass.now,
            )?;
            Ok(())
        }) {
            tracing::warn!(
                event = "contributor_intake_attention_record_failed",
                project = %project,
                pull = esc.pr_number,
                error = %err
            );
        }
    }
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
    publish_trigger: &crate::interfaces::PublishTrigger,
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
        trigger: publish_trigger,
    };
    let finding = pass.port.candidate(&query, pass.now, pass.clock)?;
    tracing::info!(event = "review_candidate_derived", project = %project, candidate = %candidate, finding = ?finding);
    Ok(Some(finding))
}

/// Asks once for an uncovered candidate (`pull-request-review`, Candidate
/// requests) if no request has been emitted for it yet.
fn ask_candidate(
    pass: &ReviewPass<'_>,
    candidate: &CommitSha,
    fetched: &mut bool,
) -> Result<(), String> {
    let requests =
        requests(pass.state, &pass.project.slug, candidate).map_err(|e| e.to_string())?;
    if requests.is_empty() {
        emit(pass, candidate, None, fetched)?;
    }
    Ok(())
}

/// Fetches `origin` once per review pass so commits and canonical refs exist locally.
fn ensure_fetched(root: &std::path::Path, fetched: &mut bool) -> Result<(), String> {
    if !*fetched {
        // The request's commits must be present where its consumer runs.
        instrukt_core::git::run(root, ["fetch", "--quiet", REMOTE])
            .map_err(|error| error.to_string())?;
        *fetched = true;
    }
    Ok(())
}

/// Emits the review request of `head`: addressed to `pull` for a pull
/// request's head, to the integration branch for a candidate. The project's
/// checkout is fetched once per pass first.
fn emit(
    pass: &ReviewPass<'_>,
    head: &CommitSha,
    pull: Option<&_eligibility::Eligible>,
    fetched: &mut bool,
) -> Result<(), String> {
    let project = &pass.project.slug;
    ensure_fetched(&pass.project.root, fetched)?;
    let base_branch = pull.map(|pull| pull.base_branch.as_str());
    let Some(base) = pinned_base(&pass.project.root, head, base_branch)? else {
        tracing::info!(event = "review_request_unpinned", project = %project, head = %head, "no merge base with the canonical branch or the pull request's base branch");
        return Ok(());
    };
    let request = Event::ReviewNeeded {
        project: project.clone(),
        pull_request: pull.map(|pull| pull.number),
        head_branch: pull.map(|pull| pull.head_branch.clone()),
        base_branch: base_branch.map(str::to_owned),
        head: head.clone(),
        base,
        request: 1,
    };
    pass.log.log(&request).map_err(|error| error.to_string())?;
    tracing::info!(event = "review_request_emitted", project = %project, head = %head, pull = pull.map(|p| p.number), request = 1);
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
    use crate::interfaces::{CandidateFinding, CoreviewFailure};
    use crate::runner::ProjectOwedSources;

    fn sha(c: char) -> CommitSha {
        CommitSha::parse(&c.to_string().repeat(40)).unwrap()
    }

    #[test]
    fn a_failed_co_review_read_never_repeats_the_projects_sweep() {
        let unready = CoreviewFailure::Unready("no repository".into());
        let unfinished = CoreviewFailure::Unfinished("no answer".into());
        let mut owed = ProjectOwedSources::default();
        owed.coreview_failed([4, 7], &unfinished);
        assert_eq!(owed.coreview_pulls, BTreeSet::from([4, 7]));
        assert!(owed.review_sweep_finished());
        // Only a repair ends this one: a sweep asks again, no round does.
        owed.coreview_failed([7], &unready);
        assert_eq!(owed.coreview_pulls, BTreeSet::from([4]));
        assert!(owed.review_sweep_finished());
    }

    #[test]
    fn an_unfinished_listing_repeats_the_projects_sweep() {
        let owed = ProjectOwedSources {
            review_listing: true,
            ..Default::default()
        };
        assert!(!owed.review_sweep_finished());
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

    #[test]
    fn route_coreview_wakes_dispatches_held_not_held_and_fails_closed_on_cannot_say() {
        use instrukt_core::ids::{ProjectSlug, SessionRef};
        struct MapPresence(std::collections::HashMap<String, PresenceAnswer>);
        impl SessionPresence for MapPresence {
            fn presence(&self, session: &str) -> PresenceAnswer {
                self.0
                    .get(session)
                    .copied()
                    .unwrap_or(PresenceAnswer::CannotSay)
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let state = RunnerState::new(&home);
        let now: Timestamp = "2026-12-06T12:00:00Z".parse().unwrap();
        let log = DbEventLog::new(state.clone(), now);
        let project = ProjectSlug::parse("demo").unwrap();

        let make_wake = |comment: &str, session: &str| crate::interfaces::PendingCoreviewWake {
            pull_request: 12,
            head: sha('a'),
            base: sha('b'),
            todo_slug: None,
            comment_key: comment.into(),
            surface_kind: crate::events::CoreviewSurface::PrReviews,
            thread_key: "pr:12".into(),
            diff_path: None,
            diff_line: None,
            target_reviewer: SessionRef::parse(session).unwrap(),
        };
        let presence = MapPresence(std::collections::HashMap::from([
            ("t3:live".into(), PresenceAnswer::Held),
            ("t3:gone".into(), PresenceAnswer::NotHeld),
            ("t3:unknown".into(), PresenceAnswer::CannotSay),
        ]));
        let (confirmed, appended) = route_coreview_wakes(
            &project,
            &log,
            &presence,
            vec![
                make_wake("pr_review:1", "t3:live"),
                make_wake("pr_review:2", "t3:gone"),
                make_wake("pr_review:3", "t3:unknown"),
            ],
        );
        assert_eq!(appended, 2);
        assert_eq!(confirmed.len(), 2);
        assert!(confirmed.iter().any(|c| c.comment_key == "pr_review:1"));
        assert!(confirmed.iter().any(|c| c.comment_key == "pr_review:2"));
        assert!(!confirmed.iter().any(|c| c.comment_key == "pr_review:3"));

        let types: Vec<String> = state
            .read(|conn, path| {
                let mut stmt = conn
                    .prepare("SELECT name FROM events ORDER BY seq ASC")
                    .map_err(crate::state::sql(path))?;
                stmt.query_map([], |row| row.get(0))
                    .map_err(crate::state::sql(path))?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(crate::state::sql(path))
            })
            .unwrap()
            .unwrap();
        assert_eq!(
            types,
            vec![Event::REVIEW_INPUT_RECEIVED, Event::REVIEW_SUCCESSOR_NEEDED]
        );

        // Re-routing an input already delivered via `runner.review_successor_needed`
        // to a live successor must deduplicate in the event log (`appended == 0`)
        // while confirming handover so the surface cursor advances cleanly.
        let (reconfirmed, reappended) = route_coreview_wakes(
            &project,
            &log,
            &presence,
            vec![make_wake("pr_review:2", "t3:live")],
        );
        assert_eq!(reappended, 0);
        insta::assert_debug_snapshot!(reconfirmed, @r#"
        [
            ConfirmedCoreviewWake {
                pull_request: 12,
                surface_kind: PrReviews,
                comment_key: "pr_review:2",
            },
        ]
        "#);
    }
}
