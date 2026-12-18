//! Project-App check run aggregation and publication for outside contributions
//! (`project/instrukt/spec/feature/runner/outside-contributions`, "The contribution bar").
//!
//! Defines the single public check run name [`CONTRIBUTION_BAR_CHECK_NAME`] used
//! by publication, CI observation filtering, and tests. Aggregates all current
//! applicable outside comparisons per `(repository, sha)`: any known miss fails
//! the head (naming affected PR numbers and fixed requirement identifiers),
//! unresolved or incomplete comparisons prevent success, each passing PR stays
//! individually eligible for assessment, and inapplicable project heads receive
//! one `neutral` run.

use std::collections::{BTreeMap, BTreeSet};

use instrukt_core::ids::{CommitSha, ProjectSlug};
use jiff::Timestamp;

use super::_bar::BarMiss;
use super::_pass::ContributionPassResult;
use crate::interfaces::{
    CheckRunConclusion, CheckRunPublishRequest, CheckRunStatus, ContributionGitHub,
    ContributionIdentity, ContributionPortError, ObservedCheckRun,
};
use crate::state::{
    ContributionObservationRecord, PublishedCheckState, PublishedContributionCheck, RunnerState,
    upsert_contribution_check, upsert_contribution_observation,
};

/// The single public GitHub Check Run name published by the verified project App
/// for outside contribution intake (`outside-contributions`, "The contribution bar").
pub const CONTRIBUTION_BAR_CHECK_NAME: &str = "instrukt/contribution-bar";

/// Deterministic `external_id` binding a check run to `(repository, sha)` for
/// verified recovery after uncertain or interrupted publications.
pub fn check_external_id(repository: &str, sha: &CommitSha) -> String {
    format!("instrukt:contribution-bar:{repository}:{sha}")
}

/// One applicable outside-PR input to per-SHA check aggregation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadCheckInput {
    /// Complete mechanical evaluation for `pull_number`.
    Evaluated {
        pull_number: u64,
        changed_bytes: u64,
        max_changed_bytes: u64,
        misses: Vec<BarMiss>,
    },
    /// Mechanical bar already known passed from a durable unchanged observation.
    Passed { pull_number: u64 },
    /// Comparison could not complete and remains owed.
    Incomplete { pull_number: u64 },
    /// Pull request lacked required identity/metadata to classify.
    Unresolved {
        pull_number: Option<u64>,
        reason: String,
    },
}

/// Aggregated check-run publication decision for one `(repository, sha)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AggregatedHeadCheck {
    pub status: CheckRunStatus,
    pub conclusion: Option<CheckRunConclusion>,
    pub title: String,
    pub summary: String,
}

/// Reduces all applicable outside comparisons sharing one `(repository, sha)`
/// into a single deterministic check-run verdict.
pub fn aggregate_head_check(inputs: &[HeadCheckInput]) -> AggregatedHeadCheck {
    let mut miss_lines: Vec<(u64, String)> = Vec::new();
    let mut passing_prs: Vec<u64> = Vec::new();
    let mut incomplete_prs: Vec<u64> = Vec::new();
    let mut unresolved_notes: Vec<String> = Vec::new();

    for input in inputs {
        match input {
            HeadCheckInput::Evaluated {
                pull_number,
                misses,
                ..
            } => {
                if misses.is_empty() {
                    passing_prs.push(*pull_number);
                } else {
                    for miss in misses {
                        miss_lines.push((*pull_number, miss.requirement_id(*pull_number)));
                    }
                }
            }
            HeadCheckInput::Passed { pull_number } => {
                passing_prs.push(*pull_number);
            }
            HeadCheckInput::Incomplete { pull_number } => {
                incomplete_prs.push(*pull_number);
            }
            HeadCheckInput::Unresolved {
                pull_number,
                reason,
            } => {
                let label = pull_number
                    .map(|n| format!("PR #{n}"))
                    .unwrap_or_else(|| "an open pull request".to_owned());
                unresolved_notes.push(format!("{label}: {reason}"));
            }
        }
    }

    miss_lines.sort();
    miss_lines.dedup();
    passing_prs.sort_unstable();
    passing_prs.dedup();
    incomplete_prs.sort_unstable();
    incomplete_prs.dedup();
    unresolved_notes.sort();
    unresolved_notes.dedup();

    if !miss_lines.is_empty() {
        let mut summary = String::from("Unmet mechanical contribution-bar requirements:\n");
        for (_, line) in &miss_lines {
            summary.push_str("- ");
            summary.push_str(line);
            summary.push('\n');
        }
        if !incomplete_prs.is_empty() {
            let list = incomplete_prs
                .iter()
                .map(|n| format!("#{n}"))
                .collect::<Vec<_>>()
                .join(", ");
            summary.push_str(&format!("\nComparisons still outstanding for PR {list}.\n"));
        }
        return AggregatedHeadCheck {
            status: CheckRunStatus::Completed,
            conclusion: Some(CheckRunConclusion::Failure),
            title: "Contribution bar not met".to_owned(),
            summary,
        };
    }

    if !incomplete_prs.is_empty() || !unresolved_notes.is_empty() {
        let mut summary =
            String::from("Outside contribution comparison is still outstanding for this head:\n");
        for pr in &incomplete_prs {
            summary.push_str(&format!("- PR #{pr}: comparison incomplete\n"));
        }
        for note in &unresolved_notes {
            summary.push_str(&format!("- {note}\n"));
        }
        return AggregatedHeadCheck {
            status: CheckRunStatus::InProgress,
            conclusion: None,
            title: "Contribution bar check in progress".to_owned(),
            summary,
        };
    }

    if !passing_prs.is_empty() {
        let list = passing_prs
            .iter()
            .map(|n| format!("#{n}"))
            .collect::<Vec<_>>()
            .join(", ");
        return AggregatedHeadCheck {
            status: CheckRunStatus::Completed,
            conclusion: Some(CheckRunConclusion::Success),
            title: "Contribution bar met".to_owned(),
            summary: format!("Mechanical contribution-bar requirements met for PR {list}."),
        };
    }

    AggregatedHeadCheck {
        status: CheckRunStatus::Completed,
        conclusion: Some(CheckRunConclusion::Neutral),
        title: "Contribution bar not applicable".to_owned(),
        summary: "No outside contribution comparison applies to this head.".to_owned(),
    }
}

/// Finds an existing check run published strictly by the verified project App
/// with the exact [`CONTRIBUTION_BAR_CHECK_NAME`] and `external_id`. Never
/// matches a lookalike run from another App.
pub fn find_verified_run<'a>(
    runs: &'a [ObservedCheckRun],
    project_app_id: u64,
    external_id: &str,
) -> Option<&'a ObservedCheckRun> {
    runs.iter()
        .filter(|run| {
            run.name == CONTRIBUTION_BAR_CHECK_NAME
                && run.app_id == Some(project_app_id)
                && run.external_id.as_deref() == Some(external_id)
        })
        .max_by_key(|run| run.id)
}

fn run_matches_aggregated(run: &ObservedCheckRun, desired: &AggregatedHeadCheck) -> bool {
    run.status == desired.status.as_str()
        && run.conclusion.as_deref() == desired.conclusion.map(CheckRunConclusion::as_str)
        && run.output_title.as_deref() == Some(desired.title.as_str())
        && run.output_summary.as_deref() == Some(desired.summary.as_str())
}

/// Planned GitHub action for one `(repository, sha)` check run derived from
/// instrukt's own stored per-SHA check record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckPublishAction {
    /// Stored confirmed record already matches `desired`; make zero GitHub calls.
    Skip { existing_id: u64 },
    /// Stored confirmed record (or fallback PR observation ID) differs from
    /// `desired`; update that run in place with one PATCH and zero GETs.
    Update { existing_id: u64 },
    /// No prior check record exists for this head; create directly with one
    /// POST and zero prior check-run listings.
    Create,
    /// Instrukt cannot know whether a prior creation succeeded (previous POST
    /// failed with a transient/unknown outcome, or check store was unreadable);
    /// list check runs once to correlate by verified App and `external_id`.
    RecoverOrCreate,
}

fn decide_check_action(
    cached: Option<&PublishedContributionCheck>,
    fallback_existing_id: Option<u64>,
    desired: &AggregatedHeadCheck,
    checks_unreadable: bool,
) -> CheckPublishAction {
    match cached.map(|rec| &rec.state) {
        Some(PublishedCheckState::Confirmed {
            check_run_id,
            status,
            conclusion,
            title,
            summary,
        }) => {
            if *status == desired.status
                && *conclusion == desired.conclusion
                && title == &desired.title
                && summary == &desired.summary
            {
                CheckPublishAction::Skip {
                    existing_id: *check_run_id,
                }
            } else {
                CheckPublishAction::Update {
                    existing_id: *check_run_id,
                }
            }
        }
        Some(PublishedCheckState::Uncertain) => CheckPublishAction::RecoverOrCreate,
        None => {
            if let Some(existing_id) = fallback_existing_id {
                CheckPublishAction::Update { existing_id }
            } else if checks_unreadable {
                CheckPublishAction::RecoverOrCreate
            } else {
                CheckPublishAction::Create
            }
        }
    }
}

/// Inputs for publishing aggregated outside-contribution and neutral check runs
/// after one observation/comparison pass.
pub(crate) struct CheckPublishContext<'a> {
    pub(crate) state: &'a RunnerState,
    pub(crate) project: &'a ProjectSlug,
    pub(crate) repository: &'a str,
    pub(crate) identity: &'a ContributionIdentity,
    pub(crate) port: &'a dyn ContributionGitHub,
    pub(crate) candidate: Option<&'a CommitSha>,
    pub(crate) published_checks: &'a mut BTreeMap<CommitSha, PublishedContributionCheck>,
    pub(crate) checks_unreadable: bool,
    pub(crate) now: Timestamp,
    pub(crate) clock: &'a dyn Fn() -> Timestamp,
}

/// Publishes aggregated `instrukt/contribution-bar` check runs for every
/// affected outside head and one `neutral` run for each new inapplicable project
/// head (trusted, dependency, todo, own-App, or active integrate candidate).
/// Uses instrukt's stored per-SHA check records so unchanged heads cost zero
/// calls and brand-new heads cost one creation with zero prior listings.
/// Returns `true` when every required publication succeeded or was already current.
pub(crate) fn publish_checks(
    ctx: &mut CheckPublishContext<'_>,
    pass_result: &ContributionPassResult,
    records_by_pr: &mut BTreeMap<u64, ContributionObservationRecord>,
) -> bool {
    let mut completed = true;

    // 1. Group active outside comparisons and incomplete/unresolved pulls by SHA.
    let mut outside_by_sha: BTreeMap<CommitSha, Vec<HeadCheckInput>> = BTreeMap::new();
    let mut prs_by_sha: BTreeMap<CommitSha, Vec<u64>> = BTreeMap::new();
    let mut dirty_shas: BTreeSet<CommitSha> = pass_result.removed_shas.clone();

    for compared in &pass_result.compared {
        let sha = compared.comparison.head.clone();
        outside_by_sha
            .entry(sha.clone())
            .or_default()
            .push(HeadCheckInput::Evaluated {
                pull_number: compared.candidate.number,
                changed_bytes: compared.evaluation.changed_bytes,
                max_changed_bytes: compared.evaluation.max_changed_bytes,
                misses: compared.evaluation.misses.clone(),
            });
        prs_by_sha
            .entry(sha.clone())
            .or_default()
            .push(compared.candidate.number);
        dirty_shas.insert(sha);
    }

    for unchanged in &pass_result.unchanged {
        let sha = unchanged.head_sha.clone();
        outside_by_sha
            .entry(sha.clone())
            .or_default()
            .push(HeadCheckInput::Passed {
                pull_number: unchanged.pull_request,
            });
        prs_by_sha
            .entry(sha.clone())
            .or_default()
            .push(unchanged.pull_request);
        if unchanged.check_run_id.is_none() {
            dirty_shas.insert(sha);
        }
    }

    for (pr, sha) in &pass_result.incomplete_pull_shas {
        outside_by_sha
            .entry(sha.clone())
            .or_default()
            .push(HeadCheckInput::Incomplete { pull_number: *pr });
        dirty_shas.insert(sha.clone());
    }

    for (pr, sha_opt, reason) in &pass_result.unresolved_pull_shas {
        if let Some(sha) = sha_opt {
            outside_by_sha
                .entry(sha.clone())
                .or_default()
                .push(HeadCheckInput::Unresolved {
                    pull_number: *pr,
                    reason: reason.clone(),
                });
            dirty_shas.insert(sha.clone());
        }
    }

    // 2. Decide skip, update, create, or recovery from instrukt's stored per-SHA
    //    check record for every dirty outside SHA.
    for (sha, inputs) in &outside_by_sha {
        if !dirty_shas.contains(sha) {
            continue;
        }
        let desired = aggregate_head_check(inputs);
        let fallback_id = prs_by_sha.get(sha).and_then(|prs| {
            prs.iter()
                .find_map(|pr| records_by_pr.get(pr)?.check_run_id)
        });
        let action = decide_check_action(
            ctx.published_checks.get(sha),
            fallback_id,
            &desired,
            ctx.checks_unreadable,
        );
        let published_id = match action {
            CheckPublishAction::Skip { existing_id } => existing_id,
            _ => {
                let ext_id = check_external_id(ctx.repository, sha);
                match execute_check_action(ctx, sha, &ext_id, &desired, action) {
                    Ok((id, wrote)) => {
                        if wrote {
                            tracing::info!(
                                event = "contribution_check_published",
                                project = %ctx.project,
                                repository = %ctx.repository,
                                head = %sha,
                                check_run_id = id,
                                status = desired.status.as_str(),
                                conclusion = desired
                                    .conclusion
                                    .map(CheckRunConclusion::as_str)
                                    .unwrap_or("none"),
                            );
                        }
                        if !save_confirmed_check(ctx, sha, id, &desired) {
                            completed = false;
                        }
                        id
                    }
                    Err(error) => {
                        tracing::warn!(
                            event = "contribution_check_publish_failed",
                            project = %ctx.project,
                            sha = %sha,
                            error = %error
                        );
                        if matches!(action, CheckPublishAction::Create) && error.is_transient() {
                            save_uncertain_check(ctx, sha);
                        }
                        completed = false;
                        continue;
                    }
                }
            }
        };

        // Persist confirmed check_run_id on every active outside observation at this SHA.
        if let Some(prs) = prs_by_sha.get(sha) {
            for pr in prs {
                if let Some(rec) = records_by_pr.get_mut(pr)
                    && rec.check_run_id != Some(published_id)
                {
                    rec.check_run_id = Some(published_id);
                    rec.updated_at = ctx.now;
                    if let Err(error) = upsert_contribution_observation(ctx.state, rec) {
                        tracing::warn!(
                            event = "contribution_check_id_save_failed",
                            project = %ctx.project,
                            pull = pr,
                            error = %error
                        );
                        completed = false;
                    }
                }
            }
        }
    }

    // 3. Publish one `neutral` check run for each inapplicable project head
    //    (trusted/dependency/todo/own-App PR heads and active integrate candidate),
    //    skipping unchanged recorded heads with zero outside calls.
    let mut neutral_heads: BTreeSet<CommitSha> = pass_result.non_outside_heads.clone();
    if let Some(cand) = ctx.candidate {
        neutral_heads.insert(cand.clone());
    }
    // Exclude any SHA that currently carries an outside contribution comparison.
    neutral_heads.retain(|sha| !outside_by_sha.contains_key(sha));

    let neutral_desired = aggregate_head_check(&[]);
    for sha in &neutral_heads {
        let action = decide_check_action(
            ctx.published_checks.get(sha),
            None,
            &neutral_desired,
            ctx.checks_unreadable,
        );
        if matches!(action, CheckPublishAction::Skip { .. }) {
            continue;
        }
        let ext_id = check_external_id(ctx.repository, sha);
        match execute_check_action(ctx, sha, &ext_id, &neutral_desired, action) {
            Ok((id, wrote)) => {
                if wrote {
                    tracing::info!(
                        event = "contribution_neutral_check_published",
                        project = %ctx.project,
                        repository = %ctx.repository,
                        head = %sha,
                        check_run_id = id,
                    );
                }
                if !save_confirmed_check(ctx, sha, id, &neutral_desired) {
                    completed = false;
                }
            }
            Err(error) => {
                tracing::warn!(
                    event = "contribution_neutral_check_failed",
                    project = %ctx.project,
                    sha = %sha,
                    error = %error
                );
                if matches!(action, CheckPublishAction::Create) && error.is_transient() {
                    save_uncertain_check(ctx, sha);
                }
                completed = false;
            }
        }
    }

    completed
}

fn save_confirmed_check(
    ctx: &mut CheckPublishContext<'_>,
    sha: &CommitSha,
    check_run_id: u64,
    desired: &AggregatedHeadCheck,
) -> bool {
    let record = PublishedContributionCheck {
        project: ctx.project.clone(),
        repository: ctx.repository.to_owned(),
        head_sha: sha.clone(),
        state: PublishedCheckState::Confirmed {
            check_run_id,
            status: desired.status,
            conclusion: desired.conclusion,
            title: desired.title.clone(),
            summary: desired.summary.clone(),
        },
        last_seen_at: ctx.now,
    };
    if let Err(error) = upsert_contribution_check(ctx.state, &record) {
        tracing::warn!(
            event = "contribution_check_record_save_failed",
            project = %ctx.project,
            sha = %sha,
            error = %error
        );
        return false;
    }
    ctx.published_checks.insert(sha.clone(), record);
    true
}

fn save_uncertain_check(ctx: &mut CheckPublishContext<'_>, sha: &CommitSha) {
    let record = PublishedContributionCheck {
        project: ctx.project.clone(),
        repository: ctx.repository.to_owned(),
        head_sha: sha.clone(),
        state: PublishedCheckState::Uncertain,
        last_seen_at: ctx.now,
    };
    if let Err(error) = upsert_contribution_check(ctx.state, &record) {
        tracing::warn!(
            event = "contribution_check_uncertain_save_failed",
            project = %ctx.project,
            sha = %sha,
            error = %error
        );
        return;
    }
    ctx.published_checks.insert(sha.clone(), record);
}

/// Executes a planned check-run write for `(repository, sha)`, listing live
/// GitHub check runs strictly on [`CheckPublishAction::RecoverOrCreate`].
/// Returns `(check_run_id, wrote)` where `wrote` is `false` when recovery
/// correlated an already-matching run on GitHub.
fn execute_check_action(
    ctx: &CheckPublishContext<'_>,
    sha: &CommitSha,
    ext_id: &str,
    desired: &AggregatedHeadCheck,
    action: CheckPublishAction,
) -> Result<(u64, bool), ContributionPortError> {
    let existing_id = match action {
        CheckPublishAction::Skip { existing_id } => return Ok((existing_id, false)),
        CheckPublishAction::Create => None,
        CheckPublishAction::Update { existing_id } => Some(existing_id),
        CheckPublishAction::RecoverOrCreate => {
            let runs = ctx.port.list_check_runs(
                ctx.repository,
                sha,
                CONTRIBUTION_BAR_CHECK_NAME,
                ctx.clock,
            )?;
            if let Some(found) = find_verified_run(&runs, ctx.identity.project_app_id, ext_id) {
                if run_matches_aggregated(found, desired) {
                    return Ok((found.id, false));
                }
                Some(found.id)
            } else {
                None
            }
        }
    };

    let request = CheckRunPublishRequest {
        existing_id,
        name: CONTRIBUTION_BAR_CHECK_NAME.to_owned(),
        head_sha: sha.clone(),
        external_id: ext_id.to_owned(),
        status: desired.status,
        conclusion: desired.conclusion,
        title: desired.title.clone(),
        summary: desired.summary.clone(),
        text: None,
    };
    let published = ctx
        .port
        .publish_check_run(ctx.repository, &request, ctx.clock)?;
    Ok((published.id, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_prs_on_same_sha_fail_together_then_pass_when_failing_pr_removed() {
        let passing = HeadCheckInput::Evaluated {
            pull_number: 12,
            changed_bytes: 20,
            max_changed_bytes: 100,
            misses: Vec::new(),
        };
        let failing = HeadCheckInput::Evaluated {
            pull_number: 11,
            changed_bytes: 20,
            max_changed_bytes: 100,
            misses: vec![BarMiss::MissingSection {
                heading: "## Verification".into(),
            }],
        };

        let combined = aggregate_head_check(&[passing.clone(), failing]);
        assert_eq!(combined.status, CheckRunStatus::Completed);
        assert_eq!(combined.conclusion, Some(CheckRunConclusion::Failure));
        insta::assert_snapshot!(combined.summary, @r"
        Unmet mechanical contribution-bar requirements:
        - PR #11: required-section `## Verification`
        ");

        // Removing the failing PR recomputes the shared SHA to Success.
        let after_removal = aggregate_head_check(&[passing]);
        assert_eq!(after_removal.status, CheckRunStatus::Completed);
        assert_eq!(after_removal.conclusion, Some(CheckRunConclusion::Success));
        insta::assert_snapshot!(
            after_removal.summary,
            @"Mechanical contribution-bar requirements met for PR #12."
        );
    }

    #[test]
    fn incomplete_comparison_prevents_success_but_known_miss_still_fails() {
        let passing = HeadCheckInput::Passed { pull_number: 5 };
        let incomplete = HeadCheckInput::Incomplete { pull_number: 6 };
        let pending = aggregate_head_check(&[passing, incomplete.clone()]);
        assert_eq!(pending.status, CheckRunStatus::InProgress);
        assert_eq!(pending.conclusion, None);

        let failing = HeadCheckInput::Evaluated {
            pull_number: 7,
            changed_bytes: 500,
            max_changed_bytes: 100,
            misses: vec![BarMiss::SizeExceeded {
                changed_bytes: 500,
                max_changed_bytes: 100,
            }],
        };
        let failed = aggregate_head_check(&[failing, incomplete]);
        assert_eq!(failed.status, CheckRunStatus::Completed);
        assert_eq!(failed.conclusion, Some(CheckRunConclusion::Failure));
        insta::assert_snapshot!(failed.summary, @r"
        Unmet mechanical contribution-bar requirements:
        - PR #7: size-limit (500 changed bytes exceeds 100 byte limit)

        Comparisons still outstanding for PR #6.
        ");
    }

    #[test]
    fn two_missing_headings_appear_as_two_distinct_requirements() {
        let failing = HeadCheckInput::Evaluated {
            pull_number: 9,
            changed_bytes: 10,
            max_changed_bytes: 100,
            misses: vec![
                BarMiss::MissingSection {
                    heading: "## Problem".into(),
                },
                BarMiss::MissingSection {
                    heading: "## Verification".into(),
                },
            ],
        };
        let result = aggregate_head_check(&[failing]);
        assert_eq!(result.conclusion, Some(CheckRunConclusion::Failure));
        insta::assert_snapshot!(result.summary, @r"
        Unmet mechanical contribution-bar requirements:
        - PR #9: required-section `## Problem`
        - PR #9: required-section `## Verification`
        ");
    }

    #[test]
    fn run_matches_aggregated_accepts_identical_verdict() {
        let desired = aggregate_head_check(&[HeadCheckInput::Incomplete { pull_number: 4 }]);
        let observed = ObservedCheckRun {
            id: 42,
            name: CONTRIBUTION_BAR_CHECK_NAME.into(),
            head_sha: "a".repeat(40),
            external_id: Some("ext".into()),
            status: desired.status.as_str().into(),
            conclusion: desired.conclusion.map(|c| c.as_str().into()),
            app_id: Some(1),
            app_slug: Some("project-app".into()),
            output_title: Some(desired.title.clone()),
            output_summary: Some(desired.summary.clone()),
        };
        assert!(run_matches_aggregated(&observed, &desired));
    }

    #[test]
    fn run_matches_aggregated_rejects_changed_summary() {
        let desired = aggregate_head_check(&[HeadCheckInput::Passed { pull_number: 4 }]);
        let stale = ObservedCheckRun {
            id: 42,
            name: CONTRIBUTION_BAR_CHECK_NAME.into(),
            head_sha: "a".repeat(40),
            external_id: Some("ext".into()),
            status: CheckRunStatus::InProgress.as_str().into(),
            conclusion: None,
            app_id: Some(1),
            app_slug: Some("project-app".into()),
            output_title: Some("Contribution bar check in progress".into()),
            output_summary: Some("old summary".into()),
        };
        assert!(!run_matches_aggregated(&stale, &desired));
    }

    #[test]
    fn no_applicable_comparison_yields_neutral() {
        let neutral = aggregate_head_check(&[]);
        assert_eq!(neutral.status, CheckRunStatus::Completed);
        assert_eq!(neutral.conclusion, Some(CheckRunConclusion::Neutral));
    }

    #[test]
    fn find_verified_run_ignores_lookalike_from_other_app() {
        let runs = vec![
            ObservedCheckRun {
                id: 10,
                name: CONTRIBUTION_BAR_CHECK_NAME.into(),
                head_sha: "a".repeat(40),
                external_id: Some("ext-1".into()),
                status: "completed".into(),
                conclusion: Some("success".into()),
                app_id: Some(999),
                app_slug: Some("lookalike-app".into()),
                output_title: None,
                output_summary: None,
            },
            ObservedCheckRun {
                id: 11,
                name: CONTRIBUTION_BAR_CHECK_NAME.into(),
                head_sha: "a".repeat(40),
                external_id: Some("ext-1".into()),
                status: "completed".into(),
                conclusion: Some("failure".into()),
                app_id: Some(1),
                app_slug: Some("project-app".into()),
                output_title: None,
                output_summary: None,
            },
        ];
        let found = find_verified_run(&runs, 1, "ext-1");
        assert_eq!(found.map(|r| r.id), Some(11));
        assert_eq!(find_verified_run(&runs, 2, "ext-1"), None);
    }

    fn confirmed_check_record(
        id: u64,
        desired: &AggregatedHeadCheck,
    ) -> Result<PublishedContributionCheck, Box<dyn std::error::Error>> {
        Ok(PublishedContributionCheck {
            project: ProjectSlug::parse("demo")?,
            repository: "acme/demo".into(),
            head_sha: CommitSha::parse(&"a".repeat(40))?,
            state: PublishedCheckState::Confirmed {
                check_run_id: id,
                status: desired.status,
                conclusion: desired.conclusion,
                title: desired.title.clone(),
                summary: desired.summary.clone(),
            },
            last_seen_at: "2026-12-17T10:00:00Z".parse()?,
        })
    }

    #[test]
    fn decide_check_action_creates_when_no_record_exists() {
        let desired = aggregate_head_check(&[]);
        assert_eq!(
            decide_check_action(None, None, &desired, false),
            CheckPublishAction::Create
        );
    }

    #[test]
    fn decide_check_action_skips_when_confirmed_record_matches_desired()
    -> Result<(), Box<dyn std::error::Error>> {
        let desired = aggregate_head_check(&[HeadCheckInput::Incomplete { pull_number: 4 }]);
        let record = confirmed_check_record(42, &desired)?;
        assert_eq!(
            decide_check_action(Some(&record), None, &desired, false),
            CheckPublishAction::Skip { existing_id: 42 }
        );
        Ok(())
    }

    #[test]
    fn decide_check_action_updates_when_confirmed_record_differs_from_desired()
    -> Result<(), Box<dyn std::error::Error>> {
        let prior = aggregate_head_check(&[HeadCheckInput::Incomplete { pull_number: 4 }]);
        let desired = aggregate_head_check(&[HeadCheckInput::Passed { pull_number: 4 }]);
        let record = confirmed_check_record(42, &prior)?;
        assert_eq!(
            decide_check_action(Some(&record), None, &desired, false),
            CheckPublishAction::Update { existing_id: 42 }
        );
        Ok(())
    }

    #[test]
    fn decide_check_action_recovers_when_prior_creation_outcome_was_uncertain()
    -> Result<(), Box<dyn std::error::Error>> {
        let desired = aggregate_head_check(&[HeadCheckInput::Passed { pull_number: 4 }]);
        let uncertain = PublishedContributionCheck {
            project: ProjectSlug::parse("demo")?,
            repository: "acme/demo".into(),
            head_sha: CommitSha::parse(&"a".repeat(40))?,
            state: PublishedCheckState::Uncertain,
            last_seen_at: "2026-12-17T10:00:00Z".parse()?,
        };
        assert_eq!(
            decide_check_action(Some(&uncertain), None, &desired, false),
            CheckPublishAction::RecoverOrCreate
        );
        Ok(())
    }

    #[test]
    fn decide_check_action_updates_from_fallback_id_when_check_record_missing() {
        let desired = aggregate_head_check(&[HeadCheckInput::Passed { pull_number: 4 }]);
        assert_eq!(
            decide_check_action(None, Some(77), &desired, false),
            CheckPublishAction::Update { existing_id: 77 }
        );
    }

    #[test]
    fn decide_check_action_recovers_when_check_store_was_unreadable() {
        let desired = aggregate_head_check(&[]);
        assert_eq!(
            decide_check_action(None, None, &desired, true),
            CheckPublishAction::RecoverOrCreate
        );
    }
}
