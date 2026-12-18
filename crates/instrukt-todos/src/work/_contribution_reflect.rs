//! Outward GitHub disposition reflection for settled outside contributions
//! (`project/instrukt/spec/feature/work/contribution-adoption`).
//!
//! Runs inside the existing reflection pass under `ReflectionLock` after todo
//! issues have been reflected, NEVER holding `writer.lock` across GitHub HTTP
//! calls. Uses the `contribution_settlements_outstanding` index and verified
//! project-App bot markers to reconcile remote success before local
//! confirmation:
//!
//! - **Adopt**: posts one link comment naming the reflected todo issue and
//!   explaining that later fork pushes are not read, leaving the source PR open.
//! - **Decline**: posts one decline notice, rechecks live PR head before
//!   closing, re-observes after closing, and reopens if a close overtook a
//!   newer push so the replacement head re-enters intake.
//! - **Deliver**: driven strictly from `Work::deliver` evidence
//!   (`status == Delivered` and `delivery.commit`, never hold or withdrawal),
//!   even after the source PR leaves open listings: posts the delivery link
//!   naming the actual delivered SHA and closes the source PR if still open.

use std::collections::HashMap;

use instrukt_core::github::Bot;
use instrukt_core::home::Home;
use instrukt_core::ids::CommitSha;
use instrukt_runner::interfaces::{
    ContributionComment, ContributionGitHub, PullState, PullStateAction,
};
use jiff::Timestamp;

use super::_contribution_github::WorkContributionGitHub;
use super::_error::WorkError;
use super::_reflection_session::ReflectionSession;
use super::_store::LocalItem;
use super::_store_contributions::{
    ContributionSettlementRecord, DeliveryDispositionUpdate, DispositionState, SettlementDecision,
    load_outstanding_settlements, mark_decline_reopen_pending, mark_settlement_closed,
    mark_settlement_delivered, mark_settlement_noticed, reopen_superseded_decline,
};
use crate::evidence::TodoStatus;

/// Machine-readable marker prefixes embedded by code in project-App
/// disposition notices so reconciliation and tests never restate literals.
pub const ADOPTED_MARKER_PREFIX: &str = "<!-- instrukt:contribution:adopted:";
pub const DECLINED_MARKER_PREFIX: &str = "<!-- instrukt:contribution:declined:";
pub const DELIVERED_MARKER_PREFIX: &str = "<!-- instrukt:contribution:delivered:";

fn adopted_marker(todo_id: &str, offer_id: &instrukt_core::ids::OfferId) -> String {
    format!("{ADOPTED_MARKER_PREFIX}{todo_id}:{offer_id} -->")
}

fn declined_marker(offer_id: &instrukt_core::ids::OfferId, head: &CommitSha) -> String {
    format!("{DECLINED_MARKER_PREFIX}{offer_id}:{head} -->")
}

fn delivered_marker(todo_id: &str, commit: &CommitSha) -> String {
    format!("{DELIVERED_MARKER_PREFIX}{todo_id}:{commit} -->")
}

/// Finds an existing comment authored by the verified `project_bot` carrying
/// the exact `marker`. Ignores spoofed markers from any other user or bot.
fn find_verified_marker<'a>(
    comments: &'a [ContributionComment],
    project_bot: &Bot,
    marker: &str,
) -> Option<&'a ContributionComment> {
    comments.iter().rev().find(|comment| {
        comment.author_id == Some(project_bot.id)
            && comment.author_node_id.as_deref() == Some(project_bot.node_id.as_str())
            && comment.body.contains(marker)
    })
}

fn render_adopted_notice(
    settlement: &ContributionSettlementRecord,
    todo_id: &str,
    issue_number: u64,
) -> String {
    let marker = adopted_marker(todo_id, &settlement.offer_id);
    let issue_url = format!(
        "https://github.com/{}/issues/{issue_number}",
        settlement.repository
    );
    format!(
        "{marker}\n\
         Adopted at `{head}` by `{owner}` (offer `{offer}`).\n\n\
         Work continues on {issue_url} (#{issue_number}).\n\n\
         This pull request remains open until the adopted change is delivered to `{target}`. \
         Later pushes to the contributor's fork branch are not read by instrukt; further work \
         continues on the adopted todo's own branch.\n",
        head = settlement.head_sha,
        owner = settlement.owner_actor,
        offer = settlement.offer_id,
        target = settlement.target_branch,
    )
}

fn render_declined_notice(settlement: &ContributionSettlementRecord) -> String {
    let marker = declined_marker(&settlement.offer_id, &settlement.head_sha);
    format!(
        "{marker}\n\
         Declined at `{head}` by `{owner}` (offer `{offer}`).\n\n\
         This proposal will not be adopted.\n",
        head = settlement.head_sha,
        owner = settlement.owner_actor,
        offer = settlement.offer_id,
    )
}

fn render_delivered_notice(
    settlement: &ContributionSettlementRecord,
    todo_id: &str,
    issue_number: Option<u64>,
    delivery_commit: &CommitSha,
) -> String {
    let marker = delivered_marker(todo_id, delivery_commit);
    let commit_url = format!(
        "https://github.com/{}/commit/{delivery_commit}",
        settlement.repository
    );
    let issue_line = match issue_number {
        Some(n) => format!(
            "\n\nTracked in https://github.com/{}/issues/{n} (#{n}).",
            settlement.repository
        ),
        None => String::new(),
    };
    format!(
        "{marker}\n\
         Delivered to `{target}` in [`{delivery_commit}`]({commit_url}) \
         (preserving adopted commit `{head}`).{issue_line}\n",
        target = settlement.target_branch,
        head = settlement.head_sha,
    )
}

/// Reflects all outstanding outside-contribution dispositions for the current
/// project during `ReflectionSession::flush_pass`.
pub(super) fn reflect_dispositions(reflection: &ReflectionSession<'_>) -> Result<(), WorkError> {
    if reflection.down_reason().is_some() {
        return Ok(());
    }
    let home = reflection.session.home();
    let project = &reflection.session.project.slug;
    let outstanding = load_outstanding_settlements(home, project)?;
    if outstanding.is_empty() {
        return Ok(());
    }
    let port = WorkContributionGitHub::new(reflection.session.work.github.clone());
    let items = reflection.session.store.items()?;
    let by_id: HashMap<&str, &LocalItem> = items
        .iter()
        .map(|item| (item.record.id.as_str(), item))
        .collect();
    let now = reflection.session.now;
    let clock = reflection.clock;
    let clock_fn = move || clock.now();
    for settlement in &outstanding {
        let item = settlement
            .todo_id
            .as_deref()
            .and_then(|id| by_id.get(id).copied());
        if let Err(err) = reflect_one_settlement(home, &port, settlement, item, now, &clock_fn) {
            tracing::warn!(
                event = "contribution_disposition_reflect_pending",
                project = %project,
                pull = settlement.pull_request,
                decision = ?settlement.decision,
                error = %err
            );
        }
    }
    Ok(())
}

/// Reflects one outstanding settlement row against `port`, updating SQLite in
/// short transactions only after remote replies confirm each step.
pub(crate) fn reflect_one_settlement(
    home: &Home,
    port: &dyn ContributionGitHub,
    settlement: &ContributionSettlementRecord,
    item: Option<&LocalItem>,
    now: Timestamp,
    clock: &dyn Fn() -> Timestamp,
) -> Result<(), WorkError> {
    let identity = port
        .project_identity()
        .map_err(|err| WorkError::refused(err.to_string()))?;
    match settlement.decision {
        SettlementDecision::Adopt => reflect_adopted(
            home,
            port,
            &identity.project_bot,
            settlement,
            item,
            now,
            clock,
        ),
        SettlementDecision::Decline => {
            reflect_declined(home, port, &identity.project_bot, settlement, now, clock)
        }
    }
}

fn reflect_adopted(
    home: &Home,
    port: &dyn ContributionGitHub,
    project_bot: &Bot,
    settlement: &ContributionSettlementRecord,
    item: Option<&LocalItem>,
    now: Timestamp,
    clock: &dyn Fn() -> Timestamp,
) -> Result<(), WorkError> {
    let Some(todo_id) = settlement.todo_id.as_deref() else {
        return Ok(());
    };
    let Some(item) = item else {
        return Ok(());
    };
    let repo = settlement.repository.as_str();
    let pr = settlement.pull_request;

    // 1. Adoption link notice (once, as soon as the reflected issue exists).
    if settlement.disposition_state == DispositionState::Pending
        && let Some(issue) = item.reflection.issue
    {
        let marker = adopted_marker(todo_id, &settlement.offer_id);
        let comments = port
            .list_pr_comments(repo, pr, clock)
            .map_err(|err| WorkError::refused(err.to_string()))?;
        let (comment_id, comment_url) =
            if let Some(existing) = find_verified_marker(&comments, project_bot, &marker) {
                (existing.id, existing.html_url.clone())
            } else {
                let body = render_adopted_notice(settlement, todo_id, issue.number);
                let published = port
                    .post_notice(repo, pr, &body, clock)
                    .map_err(|err| WorkError::refused(err.to_string()))?;
                (published.comment_id, published.html_url)
            };
        mark_settlement_noticed(
            home,
            &settlement.project,
            repo,
            pr,
            comment_id,
            &comment_url,
            now,
        )?;
        tracing::info!(
            event = "contribution_adoption_noticed",
            project = %settlement.project,
            repository = %repo,
            pull = pr,
            head = %settlement.head_sha,
            comment_id,
        );
    }

    // 2. Delivery notice & closure: strictly driven by `Work::deliver`
    //    evidence (`status == Delivered` and `delivery.commit`). Neither hold
    //    nor withdrawal (`Removed`) triggers delivery.
    if item.record.status == TodoStatus::Delivered
        && let Some(delivery) = &item.record.delivery
    {
        let marker = delivered_marker(todo_id, &delivery.commit);
        let comments = port
            .list_pr_comments(repo, pr, clock)
            .map_err(|err| WorkError::refused(err.to_string()))?;
        let delivery_comment_id =
            if let Some(existing) = find_verified_marker(&comments, project_bot, &marker) {
                existing.id
            } else {
                let body = render_delivered_notice(
                    settlement,
                    todo_id,
                    item.reflection.issue.map(|i| i.number),
                    &delivery.commit,
                );
                let published = port
                    .post_notice(repo, pr, &body, clock)
                    .map_err(|err| WorkError::refused(err.to_string()))?;
                published.comment_id
            };
        let live = port
            .fetch_pull(repo, pr, clock)
            .map_err(|err| WorkError::refused(err.to_string()))?;
        if live.state == PullState::Open {
            port.set_pull_state(repo, pr, PullStateAction::Close, clock)
                .map_err(|err| WorkError::refused(err.to_string()))?;
            tracing::info!(
                event = "contribution_pull_closed",
                project = %settlement.project,
                repository = %repo,
                pull = pr,
                head = %settlement.head_sha,
                reason = "delivered",
            );
        }
        mark_settlement_delivered(
            home,
            &DeliveryDispositionUpdate {
                project: &settlement.project,
                repository: repo,
                pull_request: pr,
                delivery_commit: &delivery.commit,
                delivery_comment_id,
                now,
            },
        )?;
        tracing::info!(
            event = "contribution_delivery_noticed",
            project = %settlement.project,
            repository = %repo,
            pull = pr,
            head = %settlement.head_sha,
            delivery_commit = %delivery.commit,
            comment_id = delivery_comment_id,
        );
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeclineStep {
    /// Decline already reached a terminal or non-decline disposition state.
    Done,
    /// Head moved before work closed the PR (or PR is already open/merged after
    /// a displaced close): clear the superseded decline without reopening.
    ClearSuperseded,
    /// Work's own decline close is on record (`ReopenPending`) and a push moved
    /// the head while the PR is still closed unmerged: reopen and clear only
    /// once open is confirmed.
    ReopenThenClearSuperseded,
    /// Head still matches and PR is open: post notice, close, and re-observe.
    CloseAndReobserve,
    /// Head still matches and PR is already closed: post notice and mark closed.
    MarkClosed,
}

fn decide_decline_step(
    disposition: DispositionState,
    expected_head: &CommitSha,
    live: &instrukt_runner::interfaces::ObservedContributionPull,
) -> DeclineStep {
    let head_moved = live.head_sha.as_ref() != Some(expected_head);
    match disposition {
        DispositionState::ReopenPending => {
            if head_moved && live.state == PullState::Closed && !live.merged {
                DeclineStep::ReopenThenClearSuperseded
            } else if head_moved {
                DeclineStep::ClearSuperseded
            } else if live.state == PullState::Open {
                DeclineStep::CloseAndReobserve
            } else {
                DeclineStep::MarkClosed
            }
        }
        DispositionState::Pending => {
            if head_moved {
                DeclineStep::ClearSuperseded
            } else if live.state == PullState::Open {
                DeclineStep::CloseAndReobserve
            } else {
                DeclineStep::MarkClosed
            }
        }
        DispositionState::Noticed | DispositionState::Closed | DispositionState::Delivered => {
            DeclineStep::Done
        }
    }
}

fn ensure_decline_notice(
    port: &dyn ContributionGitHub,
    project_bot: &Bot,
    settlement: &ContributionSettlementRecord,
    clock: &dyn Fn() -> Timestamp,
) -> Result<(u64, String), WorkError> {
    if let (Some(id), Some(url)) = (
        settlement.notice_comment_id,
        settlement.notice_comment_url.as_deref(),
    ) {
        return Ok((id, url.to_owned()));
    }
    let repo = settlement.repository.as_str();
    let pr = settlement.pull_request;
    let marker = declined_marker(&settlement.offer_id, &settlement.head_sha);
    let comments = port
        .list_pr_comments(repo, pr, clock)
        .map_err(|err| WorkError::refused(err.to_string()))?;
    if let Some(existing) = find_verified_marker(&comments, project_bot, &marker) {
        return Ok((existing.id, existing.html_url.clone()));
    }
    let body = render_declined_notice(settlement);
    let published = port
        .post_notice(repo, pr, &body, clock)
        .map_err(|err| WorkError::refused(err.to_string()))?;
    tracing::info!(
        event = "contribution_decline_noticed",
        project = %settlement.project,
        repository = %repo,
        pull = pr,
        head = %settlement.head_sha,
        comment_id = published.comment_id,
    );
    Ok((published.comment_id, published.html_url))
}

fn reopen_displaced_decline(
    home: &Home,
    port: &dyn ContributionGitHub,
    settlement: &ContributionSettlementRecord,
    clock: &dyn Fn() -> Timestamp,
) -> Result<(), WorkError> {
    let repo = settlement.repository.as_str();
    let pr = settlement.pull_request;
    let reopened = match port.set_pull_state(repo, pr, PullStateAction::Reopen, clock) {
        Ok(view) => view,
        Err(err) => {
            tracing::warn!(
                event = "contribution_decline_reopen_failed",
                project = %settlement.project,
                repository = %repo,
                pull = pr,
                head = %settlement.head_sha,
                error = %err,
            );
            return Err(WorkError::refused(err.to_string()));
        }
    };
    if reopened.state != PullState::Open {
        tracing::warn!(
            event = "contribution_decline_reopen_failed",
            project = %settlement.project,
            repository = %repo,
            pull = pr,
            head = %settlement.head_sha,
            error = "pull request remained closed after reopen request",
        );
        return Err(WorkError::refused(
            "pull request remained closed after reopen request",
        ));
    }
    tracing::info!(
        event = "contribution_pull_reopened",
        project = %settlement.project,
        repository = %repo,
        pull = pr,
        head = %settlement.head_sha,
    );
    reopen_superseded_decline(home, &settlement.project, repo, pr, &settlement.head_sha)?;
    Ok(())
}

fn reflect_declined(
    home: &Home,
    port: &dyn ContributionGitHub,
    project_bot: &Bot,
    settlement: &ContributionSettlementRecord,
    now: Timestamp,
    clock: &dyn Fn() -> Timestamp,
) -> Result<(), WorkError> {
    if !matches!(
        settlement.disposition_state,
        DispositionState::Pending | DispositionState::ReopenPending
    ) {
        return Ok(());
    }
    let repo = settlement.repository.as_str();
    let pr = settlement.pull_request;

    // Recheck live PR head and state BEFORE posting or closing: a push that
    // arrived before work closed the PR clears the superseded decline without
    // ever undoing a human close; only work's own recorded displaced close
    // (`ReopenPending`) triggers corrective reopen.
    let live = port
        .fetch_pull(repo, pr, clock)
        .map_err(|err| WorkError::refused(err.to_string()))?;
    match decide_decline_step(settlement.disposition_state, &settlement.head_sha, &live) {
        DeclineStep::Done => Ok(()),
        DeclineStep::ClearSuperseded => {
            reopen_superseded_decline(home, &settlement.project, repo, pr, &settlement.head_sha)?;
            Ok(())
        }
        DeclineStep::ReopenThenClearSuperseded => {
            reopen_displaced_decline(home, port, settlement, clock)
        }
        DeclineStep::CloseAndReobserve => {
            let (comment_id, comment_url) =
                ensure_decline_notice(port, project_bot, settlement, clock)?;
            let closed_view = port
                .set_pull_state(repo, pr, PullStateAction::Close, clock)
                .map_err(|err| WorkError::refused(err.to_string()))?;
            let displaced = if closed_view.head_sha.as_ref() != Some(&settlement.head_sha) {
                true
            } else {
                let reobserved = port
                    .fetch_pull(repo, pr, clock)
                    .map_err(|err| WorkError::refused(err.to_string()))?;
                reobserved.head_sha.as_ref() != Some(&settlement.head_sha)
            };
            if displaced {
                mark_decline_reopen_pending(
                    home,
                    &settlement.project,
                    repo,
                    pr,
                    comment_id,
                    &comment_url,
                    now,
                )?;
                return reopen_displaced_decline(home, port, settlement, clock);
            }
            tracing::info!(
                event = "contribution_pull_closed",
                project = %settlement.project,
                repository = %repo,
                pull = pr,
                head = %settlement.head_sha,
                reason = "declined",
            );
            mark_settlement_closed(
                home,
                &settlement.project,
                repo,
                pr,
                comment_id,
                &comment_url,
                now,
            )?;
            Ok(())
        }
        DeclineStep::MarkClosed => {
            let (comment_id, comment_url) =
                ensure_decline_notice(port, project_bot, settlement, clock)?;
            mark_settlement_closed(
                home,
                &settlement.project,
                repo,
                pr,
                comment_id,
                &comment_url,
                now,
            )?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeSet, VecDeque};
    use std::sync::{Arc, Mutex};

    use instrukt_core::github::Bot;
    use instrukt_core::github::Credential;
    use instrukt_core::ids::{ProjectSlug, TodoSlug};
    use instrukt_core::interfaces::{ContributionReadinessReport, OperationReadiness};
    use instrukt_core::state_db::StateDb;
    use instrukt_runner::interfaces::{
        CheckRunPublishRequest, ContributionIdentity, ContributionPortError, ObservedCheckRun,
        ObservedContributionPull, PublishedNotice, TodoKind,
    };

    use super::*;
    use crate::evidence::{Actor, ContentDigest};
    use crate::work::_model::{Delivery, TodoId};
    use crate::work::_ops::{NewRecordInit, build_new_record};
    use crate::work::_store::ReflectionState;
    use crate::work::_store_contributions::{
        DeclineSettlementInput, insert_decline_settlement_in_tx, load_settlement_for_source,
    };

    const HEAD_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const HEAD_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const BASE_A: &str = "1111111111111111111111111111111111111111";
    const DELIVERED_SHA: &str = "cccccccccccccccccccccccccccccccccccccccc";

    struct StubContributionPort {
        bot: Bot,
        comments: Mutex<Vec<ContributionComment>>,
        pulls: Mutex<VecDeque<ObservedContributionPull>>,
        state_actions: Mutex<Vec<PullStateAction>>,
        posted: Mutex<Vec<String>>,
        delay_hook: Option<Arc<dyn Fn() + Send + Sync>>,
    }

    impl StubContributionPort {
        fn new(pulls: Vec<ObservedContributionPull>) -> Self {
            Self {
                bot: Bot {
                    id: 7001,
                    node_id: "BOT_7001".into(),
                    login: "project-bot[bot]".into(),
                },
                comments: Mutex::new(Vec::new()),
                pulls: Mutex::new(pulls.into()),
                state_actions: Mutex::new(Vec::new()),
                posted: Mutex::new(Vec::new()),
                delay_hook: None,
            }
        }
    }

    impl ContributionGitHub for StubContributionPort {
        fn readiness(&self, _repository: &str, _now: Timestamp) -> ContributionReadinessReport {
            ContributionReadinessReport {
                project_app_id: Some(1),
                project_bot: Some(self.bot.clone()),
                read: OperationReadiness::Met,
                check: OperationReadiness::Met,
                notice: OperationReadiness::Met,
                disposition: OperationReadiness::Met,
            }
        }

        fn project_identity(&self) -> Result<ContributionIdentity, ContributionPortError> {
            Ok(ContributionIdentity {
                project_app_id: 1,
                project_bot: self.bot.clone(),
                configured_bots: vec![self.bot.clone()],
            })
        }

        fn read_token(
            &self,
            _repository: &str,
            _now: Timestamp,
        ) -> Result<Arc<Credential>, ContributionPortError> {
            Err(ContributionPortError::Unavailable("unused".into()))
        }

        fn todo_pulls(
            &self,
            _project: &ProjectSlug,
        ) -> Result<BTreeSet<u64>, ContributionPortError> {
            Ok(BTreeSet::new())
        }

        fn settled_pulls(
            &self,
            _project: &ProjectSlug,
            _repository: &str,
        ) -> Result<BTreeSet<u64>, ContributionPortError> {
            Ok(BTreeSet::new())
        }

        fn list_check_runs(
            &self,
            _repository: &str,
            _sha: &CommitSha,
            _check_name: &str,
            _clock: &dyn Fn() -> Timestamp,
        ) -> Result<Vec<ObservedCheckRun>, ContributionPortError> {
            Ok(Vec::new())
        }

        fn publish_check_run(
            &self,
            _repository: &str,
            _request: &CheckRunPublishRequest,
            _clock: &dyn Fn() -> Timestamp,
        ) -> Result<ObservedCheckRun, ContributionPortError> {
            Err(ContributionPortError::Unavailable("unused".into()))
        }

        fn resolve_owners(
            &self,
            _repository: &str,
            _configured_approvers: &[String],
            _clock: &dyn Fn() -> Timestamp,
        ) -> Result<Vec<String>, ContributionPortError> {
            Ok(Vec::new())
        }

        fn fetch_pull(
            &self,
            _repository: &str,
            _pull_request: u64,
            _clock: &dyn Fn() -> Timestamp,
        ) -> Result<ObservedContributionPull, ContributionPortError> {
            if let Some(hook) = &self.delay_hook {
                hook();
            }
            let mut q = self
                .pulls
                .lock()
                .map_err(|_| ContributionPortError::Unavailable("lock".into()))?;
            if q.len() > 1 {
                q.pop_front()
            } else {
                q.front().cloned()
            }
            .ok_or_else(|| ContributionPortError::Unavailable("no pull seeded".into()))
        }

        fn post_notice(
            &self,
            _repository: &str,
            pull_request: u64,
            body: &str,
            _clock: &dyn Fn() -> Timestamp,
        ) -> Result<PublishedNotice, ContributionPortError> {
            if let Some(hook) = &self.delay_hook {
                hook();
            }
            let mut posted = self
                .posted
                .lock()
                .map_err(|_| ContributionPortError::Unavailable("lock".into()))?;
            posted.push(body.to_owned());
            let id = 900 + posted.len() as u64;
            let url = format!("https://github.com/acme/demo/pull/{pull_request}#issuecomment-{id}");
            let mut comments = self
                .comments
                .lock()
                .map_err(|_| ContributionPortError::Unavailable("lock".into()))?;
            comments.push(ContributionComment {
                id,
                node_id: format!("IC_{id}"),
                body: body.to_owned(),
                html_url: url.clone(),
                author_login: self.bot.login.clone(),
                author_id: Some(self.bot.id),
                author_node_id: Some(self.bot.node_id.clone()),
                author_is_bot: true,
                created_at: "2026-12-17T12:00:00Z".into(),
                updated_at: "2026-12-17T12:00:00Z".into(),
            });
            Ok(PublishedNotice {
                comment_id: id,
                node_id: format!("IC_{id}"),
                html_url: url,
                created_at: "2026-12-17T12:00:00Z".into(),
            })
        }

        fn list_pr_comments(
            &self,
            _repository: &str,
            _pull_request: u64,
            _clock: &dyn Fn() -> Timestamp,
        ) -> Result<Vec<ContributionComment>, ContributionPortError> {
            let comments = self
                .comments
                .lock()
                .map_err(|_| ContributionPortError::Unavailable("lock".into()))?;
            Ok(comments.clone())
        }

        fn set_pull_state(
            &self,
            _repository: &str,
            _pull_request: u64,
            action: PullStateAction,
            _clock: &dyn Fn() -> Timestamp,
        ) -> Result<ObservedContributionPull, ContributionPortError> {
            let mut actions = self
                .state_actions
                .lock()
                .map_err(|_| ContributionPortError::Unavailable("lock".into()))?;
            actions.push(action);
            let q = self
                .pulls
                .lock()
                .map_err(|_| ContributionPortError::Unavailable("lock".into()))?;
            let mut pull = q
                .front()
                .cloned()
                .ok_or_else(|| ContributionPortError::Unavailable("no pull seeded".into()))?;
            pull.state = match action {
                PullStateAction::Close => PullState::Closed,
                PullStateAction::Reopen => PullState::Open,
            };
            Ok(pull)
        }
    }

    fn pull_view(number: u64, state: PullState, head: &CommitSha) -> ObservedContributionPull {
        ObservedContributionPull {
            number,
            state,
            draft: false,
            merged: false,
            title: "Outside change".into(),
            body: "body".into(),
            html_url: format!("https://github.com/acme/demo/pull/{number}"),
            head_sha: Some(head.clone()),
            head_ref: "contrib".into(),
            head_repo_full_name: Some("outsider/demo".into()),
            head_is_fork: true,
            base_ref: "main".into(),
            base_sha: CommitSha::parse(BASE_A).ok(),
            author_login: Some("outsider".into()),
            author_id: Some(12),
            author_node_id: Some("U_12".into()),
            author_is_bot: false,
            author_association: Some("FIRST_TIME_CONTRIBUTOR".into()),
            updated_at: "2026-12-17T12:00:00Z".into(),
        }
    }

    #[test]
    fn already_closed_source_and_racing_close_reopen_plus_concurrent_local_write()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        let project = ProjectSlug::parse("demo")?;
        let head_a = CommitSha::parse(HEAD_A)?;
        let head_b = CommitSha::parse(HEAD_B)?;
        let base_a = CommitSha::parse(BASE_A)?;
        let now: Timestamp = "2026-12-17T12:00:00Z".parse()?;
        let clock = move || now;

        let offer_10 = instrukt_core::ids::OfferId::parse("0000000000000010")?;
        let offer_11 = instrukt_core::ids::OfferId::parse("0000000000000011")?;
        let offer_12 = instrukt_core::ids::OfferId::parse("0000000000000012")?;
        let cmp_10 = instrukt_core::ids::ComparisonDigest::parse(
            "sha256:1010101010101010101010101010101010101010101010101010101010101010",
        )?;
        let cmp_11 = instrukt_core::ids::ComparisonDigest::parse(
            "sha256:1111111111111111111111111111111111111111111111111111111111111111",
        )?;
        let cmp_12 = instrukt_core::ids::ComparisonDigest::parse(
            "sha256:1212121212121212121212121212121212121212121212121212121212121212",
        )?;
        // 1. Decline on an ALREADY-CLOSED source PR with pre-existing verified
        //    bot notice reconciles cleanly without duplicate comments or close call.
        {
            let mut db = StateDb::open(&home)?;
            let tx = db.transaction()?;
            insert_decline_settlement_in_tx(
                &tx,
                &home.state_db_file(),
                &DeclineSettlementInput {
                    project: &project,
                    repository: "acme/demo",
                    pull_request: 10,
                    offer_id: &offer_10,
                    comparison_digest: &cmp_10,
                    head_sha: &head_a,
                    comparison_base_sha: &base_a,
                    target_branch: "main",
                    source_url: "https://github.com/acme/demo/pull/10",
                    contributor_login: "outsider",
                    owner_actor: "owner-alice",
                    decision_comment_key: "issuecomment:10",
                    decision_comment_url: None,
                    decision_writers: &["owner-alice".into()],
                    decided_at: now,
                    now,
                },
            )?;
            tx.commit()?;
        }
        let port_closed =
            StubContributionPort::new(vec![pull_view(10, PullState::Closed, &head_a)]);
        // Seed a spoofed marker from another user AND a verified bot marker.
        if let Ok(mut comments) = port_closed.comments.lock() {
            comments.push(ContributionComment {
                id: 500,
                node_id: "IC_500".into(),
                body: declined_marker(&offer_10, &head_a),
                html_url: "https://github.com/acme/demo/pull/10#issuecomment-500".into(),
                author_login: "outsider".into(),
                author_id: Some(99),
                author_node_id: Some("U_99".into()),
                author_is_bot: false,
                created_at: "2026-12-17T12:00:00Z".into(),
                updated_at: "2026-12-17T12:00:00Z".into(),
            });
            comments.push(ContributionComment {
                id: 501,
                node_id: "IC_501".into(),
                body: declined_marker(&offer_10, &head_a),
                html_url: "https://github.com/acme/demo/pull/10#issuecomment-501".into(),
                author_login: port_closed.bot.login.clone(),
                author_id: Some(port_closed.bot.id),
                author_node_id: Some(port_closed.bot.node_id.clone()),
                author_is_bot: true,
                created_at: "2026-12-17T12:00:00Z".into(),
                updated_at: "2026-12-17T12:00:00Z".into(),
            });
        }
        let settlement_10 = load_settlement_for_source(&home, &project, "acme/demo", 10)?
            .ok_or("missing settlement 10")?;
        reflect_one_settlement(&home, &port_closed, &settlement_10, None, now, &clock)?;
        assert!(
            port_closed
                .posted
                .lock()
                .map(|v| v.is_empty())
                .unwrap_or(false),
            "verified prior bot marker must reconcile without duplicate post"
        );
        assert!(
            port_closed
                .state_actions
                .lock()
                .map(|v| v.is_empty())
                .unwrap_or(false),
            "already-closed source PR needs no close call"
        );
        let settled_10 = load_settlement_for_source(&home, &project, "acme/demo", 10)?
            .ok_or("missing settled 10")?;
        assert_eq!(settled_10.disposition_state, DispositionState::Closed);
        assert_eq!(settled_10.notice_comment_id, Some(501));

        // 2. Racing decline close that overtakes a newer push (`head_b`)
        //    triggers `Reopen` and clears the superseded decline row, while a
        //    concurrent local SQLite write succeeds during the delayed reply!
        {
            let mut db = StateDb::open(&home)?;
            let tx = db.transaction()?;
            insert_decline_settlement_in_tx(
                &tx,
                &home.state_db_file(),
                &DeclineSettlementInput {
                    project: &project,
                    repository: "acme/demo",
                    pull_request: 11,
                    offer_id: &offer_11,
                    comparison_digest: &cmp_11,
                    head_sha: &head_a,
                    comparison_base_sha: &base_a,
                    target_branch: "main",
                    source_url: "https://github.com/acme/demo/pull/11",
                    contributor_login: "outsider",
                    owner_actor: "owner-alice",
                    decision_comment_key: "issuecomment:11",
                    decision_comment_url: None,
                    decision_writers: &["owner-alice".into()],
                    decided_at: now,
                    now,
                },
            )?;
            tx.commit()?;
        }
        let home_for_hook = home.clone();
        let project_for_hook = project.clone();
        let concurrent_wrote = Arc::new(Mutex::new(false));
        let wrote_flag = Arc::clone(&concurrent_wrote);
        let mut port_race = StubContributionPort::new(vec![
            // First fetch before close: still head_a (open).
            pull_view(11, PullState::Open, &head_a),
            // Re-observation after close: head_b arrived during the close!
            pull_view(11, PullState::Closed, &head_b),
        ]);
        port_race.delay_hook = Some(Arc::new(move || {
            // Simulate a concurrent local SQLite write while remote HTTP is in flight.
            if let Ok(mut db) = StateDb::open(&home_for_hook)
                && let Ok(tx) = db.transaction()
            {
                let _ = instrukt_runner::validators::RequestValidators::put_etag_in_tx(
                    &tx,
                    &project_for_hook,
                    "contributions:concurrent-check",
                    "\"etag-concurrent\"",
                );
                if tx.commit().is_ok()
                    && let Ok(mut flag) = wrote_flag.lock()
                {
                    *flag = true;
                }
            }
        }));
        let settlement_11 = load_settlement_for_source(&home, &project, "acme/demo", 11)?
            .ok_or("missing settlement 11")?;
        reflect_one_settlement(&home, &port_race, &settlement_11, None, now, &clock)?;
        assert!(
            concurrent_wrote.lock().map(|v| *v).unwrap_or(false),
            "concurrent local SQLite write must succeed while remote reflection awaits GitHub"
        );
        let actions = port_race
            .state_actions
            .lock()
            .map(|v| v.clone())
            .unwrap_or_default();
        assert_eq!(
            actions,
            vec![PullStateAction::Close, PullStateAction::Reopen],
            "close overtaking a newer push must reopen the replacement PR"
        );
        assert!(
            load_settlement_for_source(&home, &project, "acme/demo", 11)?.is_none(),
            "superseded decline must be cleared so replacement head re-enters intake"
        );

        // 3. Adopted delivery against an already-closed source PR still posts
        //    the delivery link and marks `delivered` without error.
        let todo_id = TodoId::parse(&"ab".repeat(16)).ok_or("todo id")?;
        let delivered_sha = CommitSha::parse(DELIVERED_SHA)?;
        let mut record = build_new_record(NewRecordInit {
            id: todo_id.clone(),
            project: project.clone(),
            slug: TodoSlug::parse("adopted-delivered")?,
            kind: TodoKind::Change,
            status: TodoStatus::Delivered,
            created: now,
            created_by: Actor::GitHub {
                login: "owner-alice".into(),
            },
            human_involved: None,
            content: "local input".into(),
            hold: None,
            after: Vec::new(),
            schedule: None,
            catch_up: Default::default(),
            branch: Some("adopted-delivered/work".into()),
            adopted_contribution: Some(crate::evidence::AdoptedContribution {
                repository: "acme/demo".into(),
                pull_request: 12,
                source_url: "https://github.com/acme/demo/pull/12".into(),
                offer_id: offer_12,
                comparison_digest: cmp_12,
                head: head_a.clone(),
                comparison_base: base_a.clone(),
                target_branch: "main".into(),
                contributor_login: "outsider".into(),
                owner_actor: "owner-alice".into(),
                decision_comment_key: "issuecomment:12".into(),
                decision_comment_url: None,
                decision_writers: vec!["owner-alice".into()],
                decided_at: now,
                input_digest: ContentDigest::of("local input"),
            }),
        });
        record.delivery = Some(Delivery {
            commit: delivered_sha.clone(),
            at: now,
            by: Actor::Person { name: "int".into() },
        });
        let item = LocalItem {
            record,
            reflection: ReflectionState::default(),
        };
        {
            let mut db = StateDb::open(&home)?;
            let tx = db.transaction()?;
            tx.execute(
                "INSERT INTO todos (id, project, slug, kind, status, created_at, created_by, revision, catch_up, sequence)
                 VALUES (?1, ?2, ?3, 'feature', 'active', ?4, '{\"github\":\"owner-alice\"}', 1, 'skip', 1)",
                instrukt_core::state_db::rusqlite::params![
                    item.record.id.as_str(),
                    project.as_str(),
                    item.record.slug.as_str(),
                    now.to_string(),
                ],
            )?;
            super::super::_store_contributions::save_adopted_contribution(
                &tx,
                &home.state_db_file(),
                &item.record,
            )?;
            tx.commit()?;
        }
        let port_delivered =
            StubContributionPort::new(vec![pull_view(12, PullState::Closed, &head_a)]);
        let settlement_12 = load_settlement_for_source(&home, &project, "acme/demo", 12)?
            .ok_or("missing settlement 12")?;
        reflect_one_settlement(
            &home,
            &port_delivered,
            &settlement_12,
            Some(&item),
            now,
            &clock,
        )?;
        let posted = port_delivered
            .posted
            .lock()
            .map(|v| v.clone())
            .unwrap_or_default();
        assert_eq!(posted.len(), 1);
        insta::assert_snapshot!(posted[0], @r"
        <!-- instrukt:contribution:delivered:abababababababababababababababab:cccccccccccccccccccccccccccccccccccccccc -->
        Delivered to `main` in [`cccccccccccccccccccccccccccccccccccccccc`](https://github.com/acme/demo/commit/cccccccccccccccccccccccccccccccccccccccc) (preserving adopted commit `aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa`).
        ");
        let done = load_settlement_for_source(&home, &project, "acme/demo", 12)?
            .ok_or("missing done 12")?;
        assert_eq!(done.disposition_state, DispositionState::Delivered);
        assert_eq!(done.delivery_commit, Some(delivered_sha));
        Ok(())
    }

    #[test]
    fn pending_decline_clears_without_reopen_when_human_closed_at_newer_head()
    -> Result<(), Box<dyn std::error::Error>> {
        let head_a = CommitSha::parse(HEAD_A)?;
        let head_b = CommitSha::parse(HEAD_B)?;
        let closed_by_other = pull_view(13, PullState::Closed, &head_b);
        assert_eq!(
            decide_decline_step(DispositionState::Pending, &head_a, &closed_by_other),
            DeclineStep::ClearSuperseded
        );
        Ok(())
    }

    #[test]
    fn pending_decline_clears_when_open_at_newer_head() -> Result<(), Box<dyn std::error::Error>> {
        let head_a = CommitSha::parse(HEAD_A)?;
        let head_b = CommitSha::parse(HEAD_B)?;
        let open_displaced = pull_view(13, PullState::Open, &head_b);
        assert_eq!(
            decide_decline_step(DispositionState::Pending, &head_a, &open_displaced),
            DeclineStep::ClearSuperseded
        );
        Ok(())
    }

    #[test]
    fn reopen_pending_decline_reopens_when_closed_unmerged_at_newer_head()
    -> Result<(), Box<dyn std::error::Error>> {
        let head_a = CommitSha::parse(HEAD_A)?;
        let head_b = CommitSha::parse(HEAD_B)?;
        let closed_displaced = pull_view(13, PullState::Closed, &head_b);
        assert_eq!(
            decide_decline_step(DispositionState::ReopenPending, &head_a, &closed_displaced),
            DeclineStep::ReopenThenClearSuperseded
        );
        Ok(())
    }

    #[test]
    fn reopen_pending_decline_clears_when_already_open_at_newer_head()
    -> Result<(), Box<dyn std::error::Error>> {
        let head_a = CommitSha::parse(HEAD_A)?;
        let head_b = CommitSha::parse(HEAD_B)?;
        let already_open = pull_view(13, PullState::Open, &head_b);
        assert_eq!(
            decide_decline_step(DispositionState::ReopenPending, &head_a, &already_open),
            DeclineStep::ClearSuperseded
        );
        Ok(())
    }

    #[test]
    fn pending_decline_closes_open_matching_head() -> Result<(), Box<dyn std::error::Error>> {
        let head_a = CommitSha::parse(HEAD_A)?;
        assert_eq!(
            decide_decline_step(
                DispositionState::Pending,
                &head_a,
                &pull_view(13, PullState::Open, &head_a)
            ),
            DeclineStep::CloseAndReobserve
        );
        Ok(())
    }

    #[test]
    fn pending_decline_marks_closed_matching_head() -> Result<(), Box<dyn std::error::Error>> {
        let head_a = CommitSha::parse(HEAD_A)?;
        assert_eq!(
            decide_decline_step(
                DispositionState::Pending,
                &head_a,
                &pull_view(13, PullState::Closed, &head_a)
            ),
            DeclineStep::MarkClosed
        );
        Ok(())
    }
}
