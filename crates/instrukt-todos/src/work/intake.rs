//! Contributor pull-request intake (`project/instrukt/spec/feature/runner/contributor-pull-requests`):
//! staged, bounded handling of outside pull requests (from forks or untrusted
//! authors) owned by the Work context.
//!
//! Stages:
//! 1. Model-free mechanical checks + `instrukt/contributor-bar` required status
//!    check (with bot findings comment on failure; zero model calls and silent
//!    to owners on failure).
//! 2. Stateless untrusted-text screening (`instrukt_screening::is_safe`).
//! 3. Capability-free structured assessment (`instrukt_screening::call`).
//! 4. Private owner notification (reference + exact head SHA + screening flag
//!    + recommendation + PR link; zero untrusted model prose in alerts/comments).
//! 5. Explicit owner adopt (bound to exact decided head SHA -> `change` todo
//!    preserving contributor authorship) or decline (close PR, zero local build),
//!    and closing the outside PR on todo delivery.

mod _adopt;
mod _assess;
mod _github;
mod _mechanical;
mod _store;

use std::collections::BTreeSet;

use instrukt_core::config::inspect_global_screening;
use instrukt_core::github::Operation;
use instrukt_core::ids::{CommitSha, ProjectSlug, TodoSlug};
use instrukt_outside::OrderedBudget;
use instrukt_runner::interfaces::ProjectRef;
use jiff::Timestamp;

use super::_apps::Clock;
use super::_error::WorkError;
use super::_github::GitHub;
use super::_model::TodoId;
use super::Work;

pub use _adopt::{adopted_pr_ref, resolve_adopted_placement};
pub(crate) use _github::publish_not_outside_status;
pub use _mechanical::{
    CONTRIBUTOR_BAR_STATUS_CONTEXT, MAX_DIFF_FILES, MAX_DIFF_LINES, MAX_PAYLOAD_BYTES,
    ProposalSnapshot, PullFile, Stage1Evaluation, Stage1Status, evaluate_stage1,
    load_required_template_headings,
};
pub use _store::{
    AdoptedSource, Assessment, DecisionKind, IntakeStore, OutsidePrRecord, Recommendation,
};

/// One outside pull request observed by the runner's shared conditional listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedOutsidePull {
    pub number: u64,
    pub head: CommitSha,
}

/// Private owner escalation emitted when a head finishes Stages 1–3 cleanly.
/// Contains only structured reference fields and never raw model prose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerEscalation {
    pub pr_number: u64,
    pub head_sha: CommitSha,
    pub proposal_digest: String,
    pub pr_url: String,
    pub screening_flagged: bool,
    pub recommendation: Recommendation,
}

/// Inputs to one Work-owned contributor intake pass.
pub struct IntakeRunInput<'a> {
    pub project: &'a ProjectRef,
    pub api_url: &'a str,
    pub repository: &'a str,
    pub outside_pulls: &'a [ObservedOutsidePull],
    pub sweep: bool,
    pub notice_pulls: &'a BTreeSet<u64>,
}

/// Summary returned by one contributor intake pass.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct IntakePassReport {
    pub escalations: Vec<OwnerEscalation>,
}

/// Result of an explicit owner adoption.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdoptionOutcome {
    pub pr_number: u64,
    pub head_sha: CommitSha,
    pub todo_slug: TodoSlug,
    pub todo_id: TodoId,
    pub review_base_sha: CommitSha,
}

/// Returns all outside PR numbers permanently excluded for `project` because
/// they were already adopted into a todo.
pub fn adopted_pulls(work: &Work, project: &ProjectSlug) -> Result<BTreeSet<u64>, WorkError> {
    IntakeStore::new(work.home()).adopted_pulls(project)
}

/// Returns whether any currently open outside PR owes GitHub or assessment
/// work, or an adopted PR owes its continuation comment retry.
pub fn has_owed_intake(
    work: &Work,
    project: &ProjectSlug,
    outside_pulls: &[(u64, CommitSha)],
) -> Result<bool, WorkError> {
    IntakeStore::new(work.home()).has_owed_work(project, outside_pulls)
}

/// Looks up the adopted source PR for `todo_id`, if any.
pub fn adopted_source_for_todo(
    work: &Work,
    project: &ProjectSlug,
    todo_id: &TodoId,
) -> Result<Option<AdoptedSource>, WorkError> {
    IntakeStore::new(work.home()).adopted_source_for_todo(project, todo_id)
}

/// Lists all tracked outside pull requests for `project`.
pub fn list(work: &Work, project: &ProjectSlug) -> Result<Vec<OutsidePrRecord>, WorkError> {
    IntakeStore::new(work.home()).list(project)
}

/// Shows one tracked outside pull request record for `project` (specific head
/// if supplied, otherwise the latest tracked head for `pr_number`).
pub fn show(
    work: &Work,
    project: &ProjectSlug,
    pr_number: u64,
    head: Option<&CommitSha>,
) -> Result<Option<OutsidePrRecord>, WorkError> {
    let store = IntakeStore::new(work.home());
    match head {
        Some(sha) => store.get(project, pr_number, sha),
        None => store.latest_for_pr(project, pr_number),
    }
}

/// Runs one contributor intake pass for an opted-in project over the outside
/// PRs observed in the runner's shared conditional open-PR listing.
///
/// Makes zero GitHub API calls on idle rounds when nothing changed (no sweep,
/// no webhook notice naming the PR, no newly observed head or owed Stage 1–3
/// work, and no pending adoption comment retry).
pub fn run_pass(
    work: &Work,
    input: &IntakeRunInput<'_>,
    now: Timestamp,
) -> Result<IntakePassReport, WorkError> {
    let project = input.project;
    let api_url = input.api_url;
    let repository = input.repository;
    let outside_pulls = input.outside_pulls;
    let sweep = input.sweep;
    let notice_pulls = input.notice_pulls;

    let store = IntakeStore::new(work.home());
    let mut report = IntakePassReport::default();

    // Pure local classification first (zero GitHub calls): decide which open
    // outside PRs actually owe GitHub reads/writes on this round and collect
    // any assessed, un-notified heads whose escalation can be emitted locally.
    let mut github_targets: Vec<&ObservedOutsidePull> = Vec::new();
    for outside in outside_pulls {
        if store.is_pr_adopted(&project.slug, outside.number)? {
            continue;
        }
        let existing = store.get(&project.slug, outside.number, &outside.head)?;
        if existing.as_ref().is_some_and(|r| r.decision.is_some()) {
            continue;
        }
        let owes_pipeline = match &existing {
            None => true,
            Some(r) => {
                r.status_published_digest.as_deref() != Some(r.proposal_digest.as_str())
                    || (r.stage1_status == Stage1Status::Passed && r.assessment.is_none())
            }
        };
        if sweep || notice_pulls.contains(&outside.number) || owes_pipeline {
            github_targets.push(outside);
        } else if let Some(record) = existing
            && record.notified_at.is_none()
            && let Some(assessment) = &record.assessment
        {
            report.escalations.push(OwnerEscalation {
                pr_number: outside.number,
                head_sha: outside.head.clone(),
                proposal_digest: record.proposal_digest,
                pr_url: record.pr_url,
                screening_flagged: record.screening_flagged.unwrap_or(false),
                recommendation: assessment.recommendation,
            });
        }
    }

    let pending_adoption_comments: Vec<OutsidePrRecord> = store
        .list(&project.slug)?
        .into_iter()
        .filter(|row| {
            row.decision == Some(DecisionKind::Adopted)
                && !row.adoption_comment_posted
                && row.adopted_todo_slug.is_some()
        })
        .collect();

    if github_targets.is_empty() && pending_adoption_comments.is_empty() {
        return Ok(report);
    }

    let config = instrukt_core::config::Configuration::load(work.home(), Some(&project.root))?;
    let required_headings = load_required_template_headings(&project.root);
    let clock = Clock::starting(now);
    let read_gh = GitHub::for_app(
        work.github_access(),
        api_url,
        repository,
        None,
        Operation::ReviewObserve,
        clock,
    )?;
    let reviewer_gh = GitHub::for_app(
        work.github_access(),
        api_url,
        repository,
        Some(instrukt_core::config::REVIEW_ROLE),
        Operation::Review,
        clock,
    )?;
    let author_gh = GitHub::for_app(
        work.github_access(),
        api_url,
        repository,
        Some("todo-owner"),
        Operation::Author,
        clock,
    )?;
    // Fail closed on GitHub comment command scanning if the configured author
    // App slug cannot be resolved (never guess a hard-coded handle).
    let author_handle = work.github_access().author_app_slug(None).ok();
    let approvers: Vec<String> = config
        .github_approvers()?
        .into_iter()
        .map(str::to_owned)
        .collect();

    for outside in github_targets {
        if store.is_pr_adopted(&project.slug, outside.number)? {
            continue;
        }
        // Fetch live coherent snapshot from GitHub API (zero local fork git ops).
        let Some(snapshot) = _github::fetch_pr_snapshot(&read_gh, outside.number, &outside.head)?
        else {
            continue;
        };
        let eval = evaluate_stage1(&snapshot, &required_headings);
        let record = store.upsert_stage1(_store::Stage1Upsert {
            project: &project.slug,
            pr_number: outside.number,
            head_sha: &outside.head,
            proposal_digest: &eval.proposal_digest,
            base_sha: &snapshot.base_sha,
            pr_title: &snapshot.title,
            pr_author: &snapshot.author_login,
            pr_url: &snapshot.html_url,
            status: eval.status,
            findings: &eval.findings,
            now,
        })?;

        if record.decision.is_some() {
            continue;
        }

        // Publish Stage 1 required check status (and findings comment on failure)
        // whenever this proposal_digest has not been published yet.
        if record.status_published_digest.as_deref() != Some(eval.proposal_digest.as_str()) {
            let comment_id = _github::publish_stage1_status(
                &reviewer_gh,
                outside.number,
                &outside.head,
                &eval,
                record.findings_comment_id,
            )?;
            store.mark_status_published(
                &project.slug,
                outside.number,
                &outside.head,
                &eval.proposal_digest,
                comment_id,
                now,
            )?;
        }

        // Mechanically failing or incomplete heads stop at Stage 1: zero model
        // calls and silent to the owner until a passing head is pushed.
        if eval.status != Stage1Status::Passed {
            continue;
        }

        // Stage 2 (screening) + Stage 3 (capability-free assessment) once per
        // unique `(head_sha, proposal_digest)`.
        let record = if record.assessment.is_none() {
            let admission = inspect_global_screening(work.home())?;
            let meter = work.github_access().meter();
            let outcome = _assess::screen_and_assess(
                &admission,
                &eval.canonical_payload,
                &work.screening_gate,
                Some((&meter, "work.intake.assess")),
                OrderedBudget::SinglePass,
                &|| false,
            );
            match outcome {
                _assess::ScreenAndAssessOutcome::Assessed {
                    screening_flagged,
                    assessment,
                } => {
                    store.save_assessment(_store::AssessmentUpdate {
                        project: &project.slug,
                        pr_number: outside.number,
                        head_sha: &outside.head,
                        proposal_digest: &eval.proposal_digest,
                        screening_flagged,
                        assessment: &assessment,
                        now,
                    })?;
                    store
                        .get(&project.slug, outside.number, &outside.head)?
                        .unwrap_or(record)
                }
                _assess::ScreenAndAssessOutcome::Deferred { reason } => {
                    tracing::warn!(
                        event = "contributor_intake_assessment_deferred",
                        project = %project.slug,
                        pull = outside.number,
                        head = %outside.head,
                        reason = %reason
                    );
                    continue;
                }
            }
        } else {
            record
        };

        // Stage 4: report private reference-only owner escalation for any
        // assessed head not yet confirmed delivered by the retained
        // `operator-alert` consumer (never mark `notified_at` before delivery).
        if record.notified_at.is_none()
            && let Some(assessment) = &record.assessment
        {
            report.escalations.push(OwnerEscalation {
                pr_number: outside.number,
                head_sha: outside.head.clone(),
                proposal_digest: record.proposal_digest.clone(),
                pr_url: record.pr_url.clone(),
                screening_flagged: record.screening_flagged.unwrap_or(false),
                recommendation: assessment.recommendation,
            });
        }

        // Stage 5: scan for an owner-verified GitHub comment command on this
        // assessed, undecided PR (`@<author-handle> adopt|decline <40-hex-sha>`).
        let assessed_at = record.assessed_at.as_deref().unwrap_or(&record.updated_at);
        if let Some(handle) = author_handle.as_deref()
            && let Some(cmd) = _github::find_verified_owner_command(
                &read_gh,
                outside.number,
                &outside.head,
                handle,
                &approvers,
                assessed_at,
            )?
        {
            let source = format!("github:{}", cmd.comment_key);
            match cmd.decision {
                DecisionKind::Adopted => {
                    let (todo, _base) = _adopt::adopt_into_todo(
                        work,
                        project,
                        &record,
                        None,
                        Some(&cmd.owner_login),
                        &source,
                        now,
                    )?;
                    if _github::post_adoption_comment(
                        &author_gh,
                        outside.number,
                        &outside.head,
                        todo.slug.as_str(),
                        None,
                    )
                    .is_ok()
                    {
                        store.mark_adoption_comment_posted(
                            &project.slug,
                            outside.number,
                            &outside.head,
                            now,
                        )?;
                    }
                }
                DecisionKind::Declined => {
                    _github::post_decline_and_close(
                        &author_gh,
                        outside.number,
                        Some(&cmd.owner_login),
                        cmd.reason.as_deref(),
                    )?;
                    store.record_decline(
                        &project.slug,
                        outside.number,
                        &outside.head,
                        &cmd.owner_login,
                        &source,
                        now,
                    )?;
                }
            }
        }
    }

    // Retry any adoption comment that failed after local adoption committed.
    for row in pending_adoption_comments {
        if let Some(slug) = &row.adopted_todo_slug
            && _github::post_adoption_comment(
                &author_gh,
                row.pr_number,
                &row.head_sha,
                slug.as_str(),
                None,
            )
            .is_ok()
        {
            store.mark_adoption_comment_posted(&project.slug, row.pr_number, &row.head_sha, now)?;
        }
    }

    Ok(report)
}

/// Explicit local CLI owner adoption of an assessed outside PR head into a
/// tracked `change` todo. Live-verifies head SHA and `proposal_digest` against
/// GitHub before fetching or creating anything locally.
pub fn adopt_via_cli(
    work: &Work,
    project: &ProjectRef,
    pr_number: u64,
    head_sha: &CommitSha,
    slug_override: Option<TodoSlug>,
    actor: Option<&str>,
    now: Timestamp,
) -> Result<AdoptionOutcome, WorkError> {
    let store = IntakeStore::new(work.home());
    let record = store
        .get(&project.slug, pr_number, head_sha)?
        .ok_or_else(|| {
            WorkError::refused(format!(
                "no tracked outside PR #{pr_number} at exact head `{head_sha}`; run observation first"
            ))
        })?;
    if record.stage1_status != Stage1Status::Passed || record.assessment.is_none() {
        return Err(WorkError::refused(format!(
            "outside PR #{pr_number} at `{head_sha}` has not completed mechanical checks and assessment"
        )));
    }
    let (api_url, repository) = resolve_project_github(work, project)?;
    let clock = Clock::starting(now);
    let read_gh = GitHub::for_app(
        work.github_access(),
        &api_url,
        &repository,
        None,
        Operation::ReviewObserve,
        clock,
    )?;
    let Some(live) = _github::fetch_pr_snapshot(&read_gh, pr_number, head_sha)? else {
        return Err(WorkError::refused(format!(
            "outside PR #{pr_number} is no longer open at exact head `{head_sha}`"
        )));
    };
    let required_headings = load_required_template_headings(&project.root);
    let live_eval = evaluate_stage1(&live, &required_headings);
    if live_eval.proposal_digest != record.proposal_digest {
        return Err(WorkError::refused(format!(
            "outside PR #{pr_number} description or diff changed since assessment; wait for re-assessment before adopting"
        )));
    }

    let (todo, review_base_sha) =
        _adopt::adopt_into_todo(work, project, &record, slug_override, actor, "cli", now)?;
    let author_gh = GitHub::for_app(
        work.github_access(),
        &api_url,
        &repository,
        Some("todo-owner"),
        Operation::Author,
        clock,
    )?;
    if _github::post_adoption_comment(&author_gh, pr_number, head_sha, todo.slug.as_str(), None)
        .is_ok()
    {
        store.mark_adoption_comment_posted(&project.slug, pr_number, head_sha, now)?;
    }

    Ok(AdoptionOutcome {
        pr_number,
        head_sha: head_sha.clone(),
        todo_slug: todo.slug,
        todo_id: todo.id,
        review_base_sha,
    })
}

/// Explicit local CLI owner decline of an outside PR head: posts the decline
/// comment, closes the outside PR on GitHub, and records the decision with
/// zero local git fetch or todo creation.
pub fn decline_via_cli(
    work: &Work,
    project: &ProjectRef,
    pr_number: u64,
    head_sha: &CommitSha,
    actor: Option<&str>,
    reason: Option<&str>,
    now: Timestamp,
) -> Result<(), WorkError> {
    let store = IntakeStore::new(work.home());
    let record = store
        .get(&project.slug, pr_number, head_sha)?
        .ok_or_else(|| {
            WorkError::refused(format!(
                "no tracked outside PR #{pr_number} at exact head `{head_sha}`"
            ))
        })?;
    if record.decision.is_some() {
        return Err(WorkError::refused(format!(
            "outside PR #{pr_number} at `{head_sha}` already has a recorded decision"
        )));
    }
    let (api_url, repository) = resolve_project_github(work, project)?;
    let clock = Clock::starting(now);
    let author_gh = GitHub::for_app(
        work.github_access(),
        &api_url,
        &repository,
        Some("todo-owner"),
        Operation::Author,
        clock,
    )?;
    _github::post_decline_and_close(&author_gh, pr_number, actor, reason)?;
    store.record_decline(
        &project.slug,
        pr_number,
        head_sha,
        actor.unwrap_or("cli-owner"),
        "cli",
        now,
    )?;
    Ok(())
}

/// Closes the source outside pull request linked to a delivered todo, if one
/// exists and has not yet been closed on delivery. Called during delivery
/// reflection (`work/_reflect.rs` / `_reflection_session.rs`).
pub(crate) fn close_delivered_source_pr(
    work: &Work,
    author_gh: &GitHub,
    project: &ProjectSlug,
    repository: &str,
    todo: &super::TodoRecord,
    delivered_commit: &str,
    now: Timestamp,
) -> Result<bool, WorkError> {
    let store = IntakeStore::new(work.home());
    let Some(source) = store.adopted_source_for_todo(project, &todo.id)? else {
        return Ok(false);
    };
    if source.delivery_closed_at.is_some() {
        return Ok(false);
    }
    _github::post_delivery_and_close(
        author_gh,
        source.pr_number,
        &source.pr_url,
        repository,
        todo.slug.as_str(),
        delivered_commit,
    )?;
    store.mark_delivery_closed(project, &todo.id, now)?;
    Ok(true)
}

fn resolve_project_github(
    work: &Work,
    project: &ProjectRef,
) -> Result<(String, String), WorkError> {
    let config = instrukt_core::config::Configuration::load(work.home(), Some(&project.root))?;
    let api_url = instrukt_core::github::api_url(work.home())?;
    let repository = match instrukt_core::github::code_host(&config, &api_url, &project.root)? {
        instrukt_core::github::CodeHost::GitHub { repository } => repository,
        instrukt_core::github::CodeHost::Elsewhere { reason } => {
            return Err(WorkError::refused(format!(
                "project `{}` is not hosted on GitHub: {reason}",
                project.slug
            )));
        }
    };
    Ok((api_url, repository))
}
