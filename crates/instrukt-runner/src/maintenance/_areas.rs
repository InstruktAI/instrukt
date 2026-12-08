//! Maintenance-attention area adapters reading owner contracts (`publication`,
//! `repository`, `reclamation`, `proposals`, `review_readiness`, `backup`,
//! `self_update`) and feeding the shared transition evaluator
//! (`project/instrukt/spec/domain/runner`, *Maintenance attention*).

use instrukt_core::config::Module;
use instrukt_core::git;
use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::interfaces::{
    BackupStanding, BackupStandingError, HomeBackupStanding as _, ReviewReadiness,
    SelfUpdateStanding as _, UpdateStanding, UpdateStandingError, UpdateStandingStatus,
};
use instrukt_core::publication::PublishedRecord;
use instrukt_core::repository::{
    GenerationOutcome, Hook, HookRunRecord, SyncOutcome, hooks_status,
};

use crate::runner::Considered;
use crate::self_update::_state::redact_error;
use crate::sources::CANONICAL_REMOTE;

use super::{
    BackupObstructionStanding, BackupStalled, EvalContext, GraphHandoffStalled,
    ProposalBlockedItem, ProposalsStalled, PublicationOutcome, PublicationStalled,
    ReclamationOwedItem, ReclamationStalled, ReviewReadinessStalled, SelfUpdateStage,
    SelfUpdateStalled, UpkeepArea, UpkeepFact, UpkeepObservation, evaluate, stuck_state_digest,
};

/// Observes `publication` and `graph_handoff` upkeep for one considered project
/// after the canonical checkout step.
pub fn observe_project_hooks(cx: &EvalContext<'_>, considered: &Considered) {
    if !cx.runtime_active {
        return;
    }
    let project = &considered.project;
    let status = match hooks_status(cx.home, &project.root) {
        Ok(status) => status,
        Err(error) => {
            tracing::warn!(
                event = "maintenance_hooks_status_unreadable",
                project = %project.slug,
                error = %error
            );
            return;
        }
    };
    let runs: Vec<&HookRunRecord> = status
        .hooks
        .iter()
        .filter_map(|hook| hook.last_run.as_ref())
        .collect();

    observe_publication(cx, &project.slug, &project.root, &runs);
    observe_graph_handoff(cx, considered, &runs);
}

fn observe_publication(
    cx: &EvalContext<'_>,
    project: &ProjectSlug,
    root: &std::path::Path,
    runs: &[&HookRunRecord],
) {
    let branch = match git::default_branch(root, CANONICAL_REMOTE) {
        Ok(branch) => branch,
        Err(error) => {
            tracing::warn!(
                event = "maintenance_publication_branch_unreadable",
                project = %project,
                error = %error
            );
            return;
        }
    };
    let canonical_head = match git::run(
        root,
        ["rev-parse", "--verify", &format!("refs/heads/{branch}")],
    ) {
        Ok(head) => head,
        Err(error) => {
            tracing::warn!(
                event = "maintenance_publication_head_unreadable",
                project = %project,
                branch = %branch,
                error = %error
            );
            return;
        }
    };
    let published = match PublishedRecord::load(cx.home, project) {
        Ok(record) => record.map(|rec| rec.commit.as_str().to_owned()),
        Err(error) => {
            tracing::warn!(
                event = "maintenance_published_record_unreadable",
                project = %project,
                error = %error
            );
            return;
        }
    };
    if let Some(obs) = classify_publication(project, &canonical_head, published, runs) {
        evaluate(cx, UpkeepArea::Publication, Some(project), obs);
    }
}

fn observe_graph_handoff(cx: &EvalContext<'_>, considered: &Considered, runs: &[&HookRunRecord]) {
    let project = &considered.project.slug;
    match considered.config.module_enabled(Module::Todos) {
        Ok(true) => {
            let obs = classify_graph_handoff(project, runs);
            evaluate(cx, UpkeepArea::GraphHandoff, Some(project), obs);
        }
        Ok(false) => {}
        Err(error) => {
            tracing::warn!(
                event = "maintenance_blueprint_config_unreadable",
                project = %project,
                error = %error
            );
        }
    }
}

/// Pure classifier for the `publication` upkeep area. Returns `None` while any
/// hook-started sync is `SyncOutcome::Running` so an in-flight post-merge sync
/// never opens or clears an obstruction prematurely.
pub fn classify_publication(
    project: &ProjectSlug,
    canonical_head: &str,
    published: Option<String>,
    runs: &[&HookRunRecord],
) -> Option<UpkeepObservation> {
    if runs
        .iter()
        .any(|run| matches!(run.sync, Some(SyncOutcome::Running)))
    {
        return None;
    }
    if published.as_deref() == Some(canonical_head) {
        return Some(UpkeepObservation::Clear);
    }
    let latest_sync = runs
        .iter()
        .filter(|run| run.sync.is_some())
        .max_by_key(|run| run.started_at_ms)
        .and_then(|run| run.sync.as_ref());

    let (outcome, exit_code, failure) = match latest_sync {
        Some(SyncOutcome::Running) => return None,
        Some(SyncOutcome::Finished {
            exit_code: Some(0), ..
        }) => (PublicationOutcome::Succeeded, Some(0i64), None),
        Some(SyncOutcome::Finished {
            exit_code, message, ..
        }) => (
            PublicationOutcome::Failed,
            exit_code.map(i64::from),
            message.as_deref().map(redact_error),
        ),
        Some(SyncOutcome::TimedOut { after_secs, .. }) => (
            PublicationOutcome::TimedOut,
            None,
            Some(format!("sync timed out after {after_secs}s")),
        ),
        Some(SyncOutcome::NotStarted { error }) => (
            PublicationOutcome::NotStarted,
            None,
            Some(redact_error(error)),
        ),
        None => (PublicationOutcome::None, None, None),
    };

    let code_str = exit_code.map(|c| c.to_string()).unwrap_or_default();
    let stuck_state = stuck_state_digest(&[outcome.as_str(), &code_str]);
    Some(UpkeepObservation::stuck(
        stuck_state.clone(),
        UpkeepFact::PublicationStalled(PublicationStalled {
            project: project.clone(),
            stuck_state,
            revision: canonical_head.to_owned(),
            published,
            outcome,
            exit_code,
            failure,
        }),
    ))
}

/// Pure classifier for the `graph_handoff` upkeep area over `post-merge` and
/// `post-rewrite` hook runs carrying `graph_generation`.
pub fn classify_graph_handoff(project: &ProjectSlug, runs: &[&HookRunRecord]) -> UpkeepObservation {
    let latest = runs
        .iter()
        .filter(|run| {
            matches!(run.hook, Hook::PostMerge | Hook::PostRewrite)
                && run.graph_generation.is_some()
        })
        .max_by_key(|run| run.started_at_ms)
        .and_then(|run| run.graph_generation.as_ref());

    match latest {
        Some(GenerationOutcome::Failed { sha, error }) => {
            let stuck_state = stuck_state_digest(&["graph_handoff_failed"]);
            UpkeepObservation::stuck(
                stuck_state.clone(),
                UpkeepFact::GraphHandoffStalled(GraphHandoffStalled {
                    project: project.clone(),
                    stuck_state,
                    revision: sha.as_str().to_owned(),
                    failure: redact_error(error),
                }),
            )
        }
        Some(GenerationOutcome::Started { .. }) | None => UpkeepObservation::Clear,
    }
}

/// Pure classifier for one complete, non-incomplete reclamation pass of
/// `project`. Returns `None` when `incomplete` is true so partial or transient
/// failures never shrink or falsely clear an open obstruction.
pub fn classify_reclamation(
    project: &ProjectSlug,
    mut owed: Vec<ReclamationOwedItem>,
    incomplete: bool,
) -> Option<UpkeepObservation> {
    if incomplete {
        return None;
    }
    owed.sort();
    owed.dedup();
    if owed.is_empty() {
        return Some(UpkeepObservation::Clear);
    }
    let mut parts: Vec<&str> = Vec::with_capacity(owed.len() * 2);
    for item in &owed {
        parts.push(item.what.as_str());
        parts.push(item.cause.as_str());
    }
    let stuck_state = stuck_state_digest(&parts);
    Some(UpkeepObservation::stuck(
        stuck_state.clone(),
        UpkeepFact::ReclamationStalled(ReclamationStalled {
            project: project.clone(),
            stuck_state,
            owed,
        }),
    ))
}

/// Evaluates a completed project's `reclamation` pass against the event log.
pub fn observe_reclamation(
    cx: &EvalContext<'_>,
    project: &ProjectSlug,
    owed: Vec<ReclamationOwedItem>,
    incomplete: bool,
) {
    if let Some(obs) = classify_reclamation(project, owed, incomplete) {
        evaluate(cx, UpkeepArea::Reclamation, Some(project), obs);
    }
}

/// Pure classifier for one complete company-home `proposals` pass. Returns
/// `None` whenever `incomplete` is true (e.g. `CannotAsk` on readiness,
/// `heads_pull`, or `open_proposal`) so outages never falsely clear or shrink
/// the blocked set. `stuck_state` is derived strictly from the sorted set of
/// `(target, cause)` pairs, excluding free-text `finding`.
pub fn classify_proposals(
    project: &ProjectSlug,
    mut blocked: Vec<ProposalBlockedItem>,
    incomplete: bool,
) -> Option<UpkeepObservation> {
    if incomplete {
        return None;
    }
    if blocked.is_empty() {
        return Some(UpkeepObservation::Clear);
    }
    blocked.sort_by(|a, b| {
        a.target
            .cmp(&b.target)
            .then_with(|| a.cause.cmp(&b.cause))
            .then_with(|| a.finding.cmp(&b.finding))
    });
    blocked.dedup_by(|a, b| a.target == b.target && a.cause == b.cause);
    let mut parts: Vec<&str> = Vec::with_capacity(blocked.len() * 2);
    for item in &blocked {
        parts.push(item.target.as_str());
        parts.push(item.cause.as_str());
    }
    let stuck_state = stuck_state_digest(&parts);
    Some(UpkeepObservation::stuck(
        stuck_state.clone(),
        UpkeepFact::ProposalsStalled(ProposalsStalled {
            project: project.clone(),
            stuck_state,
            blocked,
        }),
    ))
}

/// Evaluates a completed company-home `proposals` pass against the event log.
pub fn observe_proposals(
    cx: &EvalContext<'_>,
    project: &ProjectSlug,
    blocked: Vec<ProposalBlockedItem>,
    incomplete: bool,
) {
    if let Some(obs) = classify_proposals(project, blocked, incomplete) {
        evaluate(cx, UpkeepArea::Proposals, Some(project), obs);
    }
}

/// Pure classifier for the `review_readiness` upkeep area. `CannotAsk` or
/// `None` stays unobserved; `Unmet` uses a constant `stuck_state` excluding
/// free-text finding wording.
pub fn classify_review_readiness(
    project: &ProjectSlug,
    readiness: Option<&ReviewReadiness>,
) -> Option<UpkeepObservation> {
    match readiness {
        Some(ReviewReadiness::Met { .. }) => Some(UpkeepObservation::Clear),
        Some(ReviewReadiness::Unmet(finding)) => {
            let stuck_state = stuck_state_digest(&["review_readiness_unmet"]);
            Some(UpkeepObservation::stuck(
                stuck_state.clone(),
                UpkeepFact::ReviewReadinessStalled(ReviewReadinessStalled {
                    project: project.clone(),
                    stuck_state,
                    finding: redact_error(finding),
                }),
            ))
        }
        Some(ReviewReadiness::CannotAsk(_)) | None => None,
    }
}

/// Evaluates `review_readiness` for an opted-in project during its GitHub pass.
pub fn observe_review_readiness(
    cx: &EvalContext<'_>,
    project: &ProjectSlug,
    readiness: Option<&ReviewReadiness>,
) {
    if let Some(obs) = classify_review_readiness(project, readiness) {
        evaluate(cx, UpkeepArea::ReviewReadiness, Some(project), obs);
    }
}

/// Pure classifier for the installation `backup` upkeep area. Unconfigured,
/// never-run, and unreadable global-config states stay unobserved; unreadable
/// backup bookkeeping (`home.backup_state_file()`) counts as stuck
/// (`standing: bookkeeping_unreadable`). `stuck_state` depends on `standing`
/// only, excluding free-text `failure`.
pub fn classify_backup(
    home: &Home,
    result: Result<BackupStanding, BackupStandingError>,
) -> Option<UpkeepObservation> {
    match result {
        Ok(BackupStanding::Unconfigured | BackupStanding::NeverRun { .. }) => None,
        Ok(BackupStanding::Ok { .. }) => Some(UpkeepObservation::Clear),
        Ok(BackupStanding::Stale { last_success, .. }) => {
            let standing = BackupObstructionStanding::Stale;
            let stuck_state = stuck_state_digest(&[standing.as_str()]);
            Some(UpkeepObservation::stuck(
                stuck_state.clone(),
                UpkeepFact::BackupStalled(BackupStalled {
                    stuck_state,
                    standing,
                    stale: true,
                    last_success: Some(last_success.at),
                    failure: None,
                }),
            ))
        }
        Ok(BackupStanding::Failed {
            stale,
            last_success,
            last_error,
            ..
        }) => {
            let standing = BackupObstructionStanding::Failed;
            let stuck_state = stuck_state_digest(&[standing.as_str()]);
            Some(UpkeepObservation::stuck(
                stuck_state.clone(),
                UpkeepFact::BackupStalled(BackupStalled {
                    stuck_state,
                    standing,
                    stale,
                    last_success: last_success.map(|s| s.at),
                    failure: Some(redact_error(&last_error)),
                }),
            ))
        }
        Err(err) if err.path == home.backup_state_file() => {
            let standing = BackupObstructionStanding::BookkeepingUnreadable;
            let stuck_state = stuck_state_digest(&[standing.as_str()]);
            Some(UpkeepObservation::stuck(
                stuck_state.clone(),
                UpkeepFact::BackupStalled(BackupStalled {
                    stuck_state,
                    standing,
                    stale: false,
                    last_success: None,
                    failure: Some(redact_error(&err.reason)),
                }),
            ))
        }
        Err(err) => {
            tracing::warn!(
                event = "maintenance_backup_config_unreadable",
                path = %err.path.display(),
                reason = %err.reason
            );
            None
        }
    }
}

/// Pure classifier for the installation `self_update` upkeep area.
/// `Failed` with `Some(stage)` is stuck with `stuck_state = (stage, active_release)`;
/// `Failed` without a stage, `Pending`, `NeverChecked`, and `Err` stay unobserved;
/// `Ok` and `Held` clear.
pub fn classify_self_update(
    result: Result<UpdateStanding, UpdateStandingError>,
) -> Option<UpkeepObservation> {
    let Ok(standing) = result else {
        return None;
    };
    match standing.standing {
        UpdateStandingStatus::Failed => {
            let Some(stage) = standing.failure_stage else {
                tracing::warn!(
                    event = "maintenance_self_update_missing_stage",
                    active_release = %standing.active_release
                );
                return None;
            };
            let stage = SelfUpdateStage::from(stage);
            let stuck_state = stuck_state_digest(&[stage.as_str(), &standing.active_release]);
            let failure = redact_error(
                standing
                    .last_error
                    .as_deref()
                    .unwrap_or("self-update failed"),
            );
            Some(UpkeepObservation::stuck(
                stuck_state.clone(),
                UpkeepFact::SelfUpdateStalled(SelfUpdateStalled {
                    stuck_state,
                    stage,
                    active_release: standing.active_release,
                    failure,
                }),
            ))
        }
        UpdateStandingStatus::Ok | UpdateStandingStatus::Held => Some(UpkeepObservation::Clear),
        UpdateStandingStatus::Pending | UpdateStandingStatus::NeverChecked => None,
    }
}

/// Observes both installation upkeep areas (`backup` and `self_update`) on
/// each wake, including checkout-free platform hosts with zero projects.
pub fn observe_installation(cx: &EvalContext<'_>) {
    if !cx.runtime_active {
        return;
    }
    let backup = crate::backup::Standing.standing(cx.home, cx.now);
    if let Some(obs) = classify_backup(cx.home, backup) {
        evaluate(cx, UpkeepArea::Backup, None, obs);
    }
    let self_update = crate::self_update::Standing.standing(cx.home);
    if let Some(obs) = classify_self_update(self_update) {
        evaluate(cx, UpkeepArea::SelfUpdate, None, obs);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use instrukt_core::ids::CommitSha;

    use super::*;

    fn slug() -> ProjectSlug {
        ProjectSlug::parse("acme").unwrap()
    }

    fn hook_run(
        hook: Hook,
        started_at_ms: u64,
        sync: Option<SyncOutcome>,
        graph_generation: Option<GenerationOutcome>,
    ) -> HookRunRecord {
        HookRunRecord {
            schema_version: 3,
            repository: PathBuf::from("/repo/.git"),
            hook,
            run: format!("run-{started_at_ms}"),
            started_at_ms,
            sync,
            graph_generation,
            staging: None,
        }
    }

    #[test]
    fn publication_running_is_not_observed_and_matching_head_is_clear() {
        let project = slug();
        let head = "a".repeat(40);
        let running = hook_run(Hook::PostMerge, 100, Some(SyncOutcome::Running), None);
        assert_eq!(
            classify_publication(&project, &head, Some("b".repeat(40)), &[&running]),
            None
        );

        let failed = hook_run(
            Hook::PostMerge,
            100,
            Some(SyncOutcome::Finished {
                finished_at_ms: 110,
                exit_code: Some(1),
                message: Some("boom".into()),
            }),
            None,
        );
        assert_eq!(
            classify_publication(&project, &head, Some(head.clone()), &[&failed]),
            Some(UpkeepObservation::Clear)
        );
    }

    #[test]
    fn publication_classifies_all_lagging_outcomes_with_revision_invariant_stuck_state() {
        let project = slug();
        let rev1 = "1".repeat(40);
        let rev2 = "2".repeat(40);
        let old = "0".repeat(40);

        let failed1 = hook_run(
            Hook::PostMerge,
            100,
            Some(SyncOutcome::Finished {
                finished_at_ms: 110,
                exit_code: Some(2),
                message: Some("validation failed".into()),
            }),
            None,
        );
        let obs_rev1 = classify_publication(&project, &rev1, Some(old.clone()), &[&failed1]);
        let obs_rev2 = classify_publication(&project, &rev2, Some(old.clone()), &[&failed1]);
        let (
            Some(UpkeepObservation::Stuck {
                stuck_state: s1,
                fact: f1,
            }),
            Some(UpkeepObservation::Stuck {
                stuck_state: s2, ..
            }),
        ) = (obs_rev1, obs_rev2)
        else {
            panic!("expected stuck observations");
        };
        // stuck_state depends on (outcome, exit_code) only — invariant across revision advances.
        assert_eq!(s1, s2);
        assert!(matches!(
            *f1,
            UpkeepFact::PublicationStalled(PublicationStalled {
                outcome: PublicationOutcome::Failed,
                exit_code: Some(2),
                ..
            })
        ));

        let timed_out = hook_run(
            Hook::PostMerge,
            200,
            Some(SyncOutcome::TimedOut {
                finished_at_ms: 800,
                after_secs: 600,
            }),
            None,
        );
        let not_started = hook_run(
            Hook::PostMerge,
            300,
            Some(SyncOutcome::NotStarted {
                error: "spawn failed".into(),
            }),
            None,
        );
        let succeeded = hook_run(
            Hook::PostMerge,
            400,
            Some(SyncOutcome::Finished {
                finished_at_ms: 410,
                exit_code: Some(0),
                message: None,
            }),
            None,
        );

        let check_outcome = |runs: &[&HookRunRecord], expected: PublicationOutcome| {
            let Some(UpkeepObservation::Stuck { fact, .. }) =
                classify_publication(&project, &rev1, Some(old.clone()), runs)
            else {
                panic!("expected stuck for {expected:?}");
            };
            match *fact {
                UpkeepFact::PublicationStalled(p) => assert_eq!(p.outcome, expected),
                other => panic!("unexpected fact: {other:?}"),
            }
        };
        check_outcome(&[&failed1, &timed_out], PublicationOutcome::TimedOut);
        check_outcome(&[&timed_out, &not_started], PublicationOutcome::NotStarted);
        check_outcome(&[&not_started, &succeeded], PublicationOutcome::Succeeded);
        check_outcome(&[], PublicationOutcome::None);
    }

    #[test]
    fn graph_handoff_tracks_latest_post_merge_or_post_rewrite_generation_outcome() {
        let project = slug();
        let sha1 = CommitSha::parse(&"1".repeat(40)).unwrap();
        let sha2 = CommitSha::parse(&"2".repeat(40)).unwrap();

        let failed = hook_run(
            Hook::PostMerge,
            100,
            None,
            Some(GenerationOutcome::Failed {
                sha: sha1.clone(),
                error: "worker unavailable".into(),
            }),
        );
        let started = hook_run(
            Hook::PostRewrite,
            200,
            None,
            Some(GenerationOutcome::Started { sha: sha2 }),
        );
        // Unrelated hook (e.g., pre-push) is ignored.
        let prepush_failed = hook_run(
            Hook::PrePush,
            300,
            None,
            Some(GenerationOutcome::Failed {
                sha: sha1,
                error: "ignored".into(),
            }),
        );

        assert!(matches!(
            classify_graph_handoff(&project, &[&failed]),
            UpkeepObservation::Stuck { .. }
        ));
        assert_eq!(
            classify_graph_handoff(&project, &[&failed, &started, &prepush_failed]),
            UpkeepObservation::Clear
        );
        assert_eq!(
            classify_graph_handoff(&project, &[]),
            UpkeepObservation::Clear
        );
    }

    #[test]
    fn reclamation_incomplete_is_unobserved_and_owed_set_is_order_invariant() {
        use super::super::ReclamationCause;

        let project = slug();
        let a = ReclamationOwedItem {
            what: "wt-a".into(),
            cause: ReclamationCause::Locked,
        };
        let b = ReclamationOwedItem {
            what: "wt-b".into(),
            cause: ReclamationCause::Uncommitted,
        };

        assert_eq!(classify_reclamation(&project, vec![a.clone()], true), None);
        assert_eq!(classify_reclamation(&project, vec![], true), None);
        assert_eq!(
            classify_reclamation(&project, vec![], false),
            Some(UpkeepObservation::Clear)
        );

        let Some(UpkeepObservation::Stuck {
            stuck_state: s1, ..
        }) = classify_reclamation(&project, vec![b.clone(), a.clone(), a.clone()], false)
        else {
            panic!("expected stuck");
        };
        let Some(UpkeepObservation::Stuck {
            stuck_state: s2, ..
        }) = classify_reclamation(&project, vec![a, b], false)
        else {
            panic!("expected stuck");
        };
        assert_eq!(s1, s2);
    }

    #[test]
    fn proposals_and_review_readiness_exclude_finding_text_and_respect_cannot_ask() {
        use std::sync::Arc;

        use instrukt_core::github::{Bot, Credential};

        use super::super::ProposalBlockCause;

        let project = slug();
        let item_a1 = ProposalBlockedItem {
            target: "knowledge/pricing".into(),
            cause: ProposalBlockCause::OpeningRefused,
            finding: "422 validation failed (attempt 1)".into(),
        };
        let item_a2 = ProposalBlockedItem {
            target: "knowledge/pricing".into(),
            cause: ProposalBlockCause::OpeningRefused,
            finding: "422 validation failed (different wording)".into(),
        };

        // Incomplete pass stays unobserved even when partial blocked items exist.
        assert_eq!(
            classify_proposals(&project, vec![item_a1.clone()], true),
            None
        );
        assert_eq!(classify_proposals(&project, vec![], true), None);
        assert_eq!(
            classify_proposals(&project, vec![], false),
            Some(UpkeepObservation::Clear)
        );

        // stuck_state depends only on (target, cause), ignoring finding text variations.
        let Some(UpkeepObservation::Stuck {
            stuck_state: p1, ..
        }) = classify_proposals(&project, vec![item_a1], false)
        else {
            panic!("expected proposals stuck");
        };
        let Some(UpkeepObservation::Stuck {
            stuck_state: p2, ..
        }) = classify_proposals(&project, vec![item_a2], false)
        else {
            panic!("expected proposals stuck");
        };
        assert_eq!(p1, p2);

        // review_readiness: CannotAsk and None are unobserved; Met clears; Unmet uses constant stuck_state.
        assert_eq!(classify_review_readiness(&project, None), None);
        assert_eq!(
            classify_review_readiness(&project, Some(&ReviewReadiness::CannotAsk("503".into()))),
            None
        );
        let cred = Arc::new(Credential::new(
            "tok".into(),
            Bot {
                id: 1,
                node_id: "MDQ6".into(),
                login: "bot[bot]".into(),
            },
            "2026-12-08T12:00:00Z".parse().unwrap(),
        ));
        assert_eq!(
            classify_review_readiness(&project, Some(&ReviewReadiness::Met { observation: cred })),
            Some(UpkeepObservation::Clear)
        );
        let Some(UpkeepObservation::Stuck {
            stuck_state: r1, ..
        }) =
            classify_review_readiness(&project, Some(&ReviewReadiness::Unmet("reason one".into())))
        else {
            panic!("expected review_readiness stuck");
        };
        let Some(UpkeepObservation::Stuck {
            stuck_state: r2, ..
        }) =
            classify_review_readiness(&project, Some(&ReviewReadiness::Unmet("reason two".into())))
        else {
            panic!("expected review_readiness stuck");
        };
        assert_eq!(r1, r2);
    }

    #[test]
    fn backup_and_self_update_classifiers_cover_all_standings_and_error_paths() {
        use instrukt_core::config::ReleaseChannel;
        use instrukt_core::interfaces::{BackupSuccess, UpdateAssessment, UpdateFailureStage};
        use jiff::Timestamp;

        let home = Home::at_user_home(PathBuf::from("/tmp/fake-home"));
        let now: Timestamp = "2026-12-08T10:00:00Z".parse().unwrap();
        let success = BackupSuccess {
            at: now,
            generation: "gen-1".into(),
        };

        assert_eq!(
            classify_backup(&home, Ok(BackupStanding::Unconfigured)),
            None
        );
        assert_eq!(
            classify_backup(&home, Ok(BackupStanding::NeverRun { admitted: true })),
            None
        );
        assert_eq!(
            classify_backup(
                &home,
                Ok(BackupStanding::Ok {
                    admitted: true,
                    last_attempt_at: now,
                    last_success: success.clone(),
                })
            ),
            Some(UpkeepObservation::Clear)
        );
        let Some(UpkeepObservation::Stuck {
            fact: stale_fact, ..
        }) = classify_backup(
            &home,
            Ok(BackupStanding::Stale {
                admitted: true,
                last_attempt_at: now,
                last_success: success.clone(),
            }),
        )
        else {
            panic!("expected backup stale stuck");
        };
        assert!(matches!(
            *stale_fact,
            UpkeepFact::BackupStalled(BackupStalled {
                standing: BackupObstructionStanding::Stale,
                stale: true,
                ..
            })
        ));
        let Some(UpkeepObservation::Stuck {
            stuck_state: f1, ..
        }) = classify_backup(
            &home,
            Ok(BackupStanding::Failed {
                admitted: true,
                stale: false,
                last_attempt_at: now,
                last_success: Some(success),
                last_error: "err one".into(),
            }),
        )
        else {
            panic!("expected backup failed stuck");
        };
        let Some(UpkeepObservation::Stuck {
            stuck_state: f2, ..
        }) = classify_backup(
            &home,
            Ok(BackupStanding::Failed {
                admitted: true,
                stale: true,
                last_attempt_at: now,
                last_success: None,
                last_error: "err two".into(),
            }),
        )
        else {
            panic!("expected backup failed stuck");
        };
        assert_eq!(f1, f2);
        let Some(UpkeepObservation::Stuck {
            fact: book_fact, ..
        }) = classify_backup(
            &home,
            Err(BackupStandingError {
                path: home.backup_state_file(),
                reason: "invalid json".into(),
            }),
        )
        else {
            panic!("expected bookkeeping_unreadable stuck");
        };
        assert!(matches!(
            *book_fact,
            UpkeepFact::BackupStalled(BackupStalled {
                standing: BackupObstructionStanding::BookkeepingUnreadable,
                ..
            })
        ));
        assert_eq!(
            classify_backup(
                &home,
                Err(BackupStandingError {
                    path: home.global_config(),
                    reason: "bad yaml".into(),
                })
            ),
            None
        );

        let make_update =
            |standing: UpdateStandingStatus, stage: Option<UpdateFailureStage>, release: &str| {
                UpdateStanding {
                    channel: ReleaseChannel::Stable,
                    active_release: release.into(),
                    standing,
                    assessment: UpdateAssessment::NotAssessed,
                    held_release: None,
                    last_checked_at: None,
                    last_attempt_at: None,
                    last_success_at: None,
                    last_assessed_at: None,
                    assessed_release: None,
                    failure_stage: stage,
                    last_error: Some("failure detail".into()),
                }
            };
        assert_eq!(
            classify_self_update(Ok(make_update(
                UpdateStandingStatus::NeverChecked,
                None,
                "0.1.0"
            ))),
            None
        );
        assert_eq!(
            classify_self_update(Ok(make_update(
                UpdateStandingStatus::Pending,
                None,
                "0.1.0"
            ))),
            None
        );
        assert_eq!(
            classify_self_update(Ok(make_update(UpdateStandingStatus::Failed, None, "0.1.0"))),
            None
        );
        assert_eq!(
            classify_self_update(Err(UpdateStandingError {
                path: home.global_config(),
                reason: "unreadable".into(),
            })),
            None
        );
        assert_eq!(
            classify_self_update(Ok(make_update(UpdateStandingStatus::Ok, None, "0.1.0"))),
            Some(UpkeepObservation::Clear)
        );
        assert_eq!(
            classify_self_update(Ok(make_update(UpdateStandingStatus::Held, None, "0.1.0"))),
            Some(UpkeepObservation::Clear)
        );
        let Some(UpkeepObservation::Stuck {
            stuck_state: u1, ..
        }) = classify_self_update(Ok(make_update(
            UpdateStandingStatus::Failed,
            Some(UpdateFailureStage::Converge),
            "0.1.0",
        )))
        else {
            panic!("expected self_update stuck");
        };
        let Some(UpkeepObservation::Stuck {
            stuck_state: u2, ..
        }) = classify_self_update(Ok(make_update(
            UpdateStandingStatus::Failed,
            Some(UpdateFailureStage::Converge),
            "0.2.0",
        )))
        else {
            panic!("expected self_update stuck");
        };
        assert_ne!(u1, u2);
    }
}
