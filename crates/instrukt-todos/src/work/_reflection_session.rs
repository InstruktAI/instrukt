//! The runner's per-tick GitHub reflection pass (`github-record`,
//! `work-dispatch` "Execution contract"): the single path that acquires
//! `state/reflection.lock`, reads inbound human controls (`hold` label
//! actions and `/instrukt` commands) before pickup, and publishes work
//! branches and flushes pending reflection after pickup.
//!
//! One [`ReflectionSession`] spans a single tick: cached installation
//! credentials stay live across passes until near expiry, configuration change,
//! or a `401`/non-rate-limit `403` refusal, and any command-wide failure
//! (`Remote::Unavailable` or `Remote::Client { down: Some(_) }`) recorded
//! during `pull_inbound` stays on the session into `flush_pass` so zero
//! further GitHub requests are sent on that tick (`github-apps`,
//! "Installation credentials").

use std::collections::{BTreeSet, HashMap, HashSet};

use instrukt_core::config::{BoardRef, Configuration, REVIEW_ROLE};
use instrukt_core::git;
use instrukt_core::github;
use instrukt_core::ids::SessionRef;
use instrukt_runner::interfaces::{
    ConfirmedCoreviewWake, ConfirmedMentionHandover, GitHubReach, InboundPull, MentionStandingMap,
    PendingCoreviewWake, ProjectRef, ReflectionReport,
};
use instrukt_runner::validators::{RequestValidators, surface_mention_key};

use super::_apps::Clock;
use super::_error::WorkError;
use super::_github::{GitHub, GitHubError};
use super::_reflect;
use super::_session::{PendingReason, ReflectionStatus, Session, describe, status_of};
use super::_store::{self, ReflectionLock};
use super::Work;
use crate::evidence::TodoStatus;

pub(super) enum Remote {
    Client {
        gh: Box<GitHub>,
        /// Set when GitHub stopped answering during this pass.
        down: Option<GitHubError>,
    },
    Unavailable(PendingReason),
}

/// Runner-only GitHub reflection pass for one project on one tick.
pub(super) struct ReflectionSession<'w> {
    pub(super) session: Session<'w>,
    /// The project's default branch as this pass found it.
    base: String,
    api_url: String,
    pub(super) repository: String,
    clock: Clock,
    pub(super) remote: Option<Remote>,
    /// Why this pass's flush could not take the reflection lock:
    /// another process reflected for longer than the bounded wait.
    reflection_busy: Option<String>,
    /// A cockpit setup failure retained independently of item reflection.
    board_setup_failure: Option<String>,
    /// Whether this pass is a sweep, which also tries again what GitHub
    /// answered it cannot find.
    sweep: bool,
    /// Todos whose inbound `on-hold` or `needs-sign-off` events could not be
    /// fully read or verified during this pass's `pull_inbound`, so
    /// `flush_pass` preserves their remote bidirectional labels rather than
    /// overwriting an unverified edit.
    pub(super) defer_bidirectional_labels: HashSet<super::_model::TodoId>,
    /// Ordered waking-surface state held in memory until runner confirms or
    /// defers waking mention handovers into `runtime_inputs`.
    pub(super) pending_surface_watermarks: Vec<super::_github_mentions::PendingSurfaceState>,
    /// Co-review waking-surface state held in memory until runner confirms or
    /// defers PR co-review wakes.
    pub(super) pending_coreview_surfaces: Vec<super::review::_coreview::PendingCoreviewSurface>,
    /// Reflected todo PR numbers observed open on GitHub during this pass.
    observed_open_todo_pulls: BTreeSet<u64>,
    /// Reflected todo PR numbers observed closed or merged on GitHub during this pass.
    observed_closed_todo_pulls: BTreeSet<u64>,
}

impl<'w> ReflectionSession<'w> {
    /// Opens a reflection pass for `project`, deferring client construction
    /// until the first GitHub need and performing no GitHub I/O. Takes no
    /// writer lock unless the loaded snapshot contains a structural holder
    /// that already qualifies for completion, in which case all eligible open
    /// groups are converged in one short local transaction before inbound
    /// selection, pickup, or flush (`dependencies-and-holds`, `github-record`).
    pub(super) fn begin(work: &'w Work, project: &ProjectRef) -> Result<Self, WorkError> {
        let (mut session, api_url, repository) = Session::open_parts(work, project, false)?;
        let base = session.default_branch()?;
        let group_nodes: Vec<super::_graph::GroupNode> = session
            .items
            .iter()
            .map(|it| super::_graph::GroupNode::of(&it.record))
            .collect();
        if !super::_graph::completable_holders(&group_nodes, &BTreeSet::new(), None).is_empty()
            && !session
                .store
                .complete_qualifying_holders(session.now)?
                .is_empty()
        {
            session.reload()?;
        }
        // Anchored here, before any capability lock wait, so a wait for it
        // is part of every GitHub answer's elapsed time.
        let clock = Clock::starting(session.now);
        Ok(Self {
            session,
            base,
            api_url,
            repository,
            clock,
            remote: None,
            reflection_busy: None,
            board_setup_failure: None,
            sweep: false,
            defer_bidirectional_labels: HashSet::new(),
            pending_surface_watermarks: Vec::new(),
            pending_coreview_surfaces: Vec::new(),
            observed_open_todo_pulls: BTreeSet::new(),
            observed_closed_todo_pulls: BTreeSet::new(),
        })
    }

    /// Reads people's inbound controls (`on-hold` label actions, output-label
    /// drift, and `@<author_slug>` mentions across issue and PR surfaces)
    /// before `pickup`.
    ///
    /// Runs in 3 lock-isolated phases (`state/instrukt.db` + direct `octocrab`):
    /// - Phase 1 holds `reflection.lock` (never `state/writer.lock` during I/O)
    ///   while reading label controls, fetching conditional comment/review
    ///   surfaces (with pre-sort batched GraphQL `PullRequestReview.updatedAt`),
    ///   short-circuiting already-enqueued waking typo-edits via `runtime_inputs`,
    ///   posting non-waking fixed replies and authenticated collaborators-only
    ///   refusals (`Bot::matches`), and committing waking-safe Phase 1 surface
    ///   cursors + `request_validators` updates in one short local
    ///   `state/writer.lock` transaction before dropping `reflection.lock`.
    /// - Phase 2 runs stateless safety screening (`is_safe`) with zero locks
    ///   held (neither `reflection.lock` nor `state/writer.lock`).
    /// - Phase 2b & Phase 3 re-acquire `reflection.lock` (still outside
    ///   `state/writer.lock` during `octocrab` reads/POSTs), re-check live todo
    ///   status lock-free, check verified project-App comments on GitHub
    ///   (`Bot::matches`) before posting owed escalation notices, and return
    ///   ready waking mentions for runner handover and post-handover cursor/ETag
    ///   finalization.
    pub(super) fn pull_inbound(
        &mut self,
        standing: &MentionStandingMap,
        scope: &instrukt_runner::interfaces::ReflectionScope,
    ) -> Result<InboundPull, WorkError> {
        self.sweep = matches!(scope, instrukt_runner::interfaces::ReflectionScope::Sweep);
        self.session.reload()?;
        let live: Vec<usize> = (0..self.session.items.len())
            .filter(|&index| {
                let item = &self.session.items[index];
                let Some(issue) = &item.reflection.issue else {
                    return false;
                };
                if matches!(
                    item.record.status,
                    TodoStatus::Delivered | TodoStatus::Removed
                ) {
                    return false;
                }
                match scope {
                    instrukt_runner::interfaces::ReflectionScope::Sweep => true,
                    instrukt_runner::interfaces::ReflectionScope::Notices(numbers) => {
                        numbers.contains(&issue.number)
                            || item
                                .reflection
                                .pull
                                .is_some_and(|pull| numbers.contains(&pull))
                    }
                }
            })
            .collect();
        if live.is_empty() {
            return Ok(InboundPull::default());
        }
        let lock = match ReflectionLock::acquire(self.session.home()) {
            Ok(lock) => lock,
            Err(WorkError::Fs(busy @ instrukt_core::fsx::FsError::LockTimeout { .. })) => {
                tracing::warn!(
                    event = "work_reflection_busy",
                    project = %self.session.project.slug,
                    error = %busy,
                    "another reflection holds the reflection lock; skipping inbound pull for this tick"
                );
                return Ok(InboundPull {
                    incomplete: true,
                    ..InboundPull::default()
                });
            }
            Err(error) => return Err(error),
        };
        self.ensure_remote()?;
        for &index in &live {
            if self.down_reason().is_some() {
                break;
            }
            self.pull_through(&lock, index)?;
        }
        let phase1 =
            super::_github_mentions::collect_and_handle_phase1(self, &lock, &live, standing)?;
        let coreview = self.pull_coreview_inbound(&live);
        let incomplete = self.down_reason().is_some();
        drop(lock);
        if phase1.is_empty() {
            return Ok(InboundPull {
                mentions: Vec::new(),
                coreview,
                incomplete,
            });
        }
        let screened = super::_github_mentions::screen_waking_candidates(
            self.session.home(),
            &self.session.work.screening_gate,
            &self.session.work.github.meter(),
            phase1,
        )?;
        let lock = match ReflectionLock::acquire(self.session.home()) {
            Ok(lock) => lock,
            Err(WorkError::Fs(busy @ instrukt_core::fsx::FsError::LockTimeout { .. })) => {
                tracing::warn!(
                    event = "work_reflection_busy",
                    project = %self.session.project.slug,
                    error = %busy,
                    "another reflection holds the reflection lock after screening; deferring waking mentions to next tick"
                );
                return Ok(InboundPull {
                    mentions: Vec::new(),
                    coreview,
                    incomplete: true,
                });
            }
            Err(error) => return Err(error),
        };
        let ready = super::_github_mentions::finalize_waking_mentions(self, &lock, screened)?;
        drop(lock);
        Ok(InboundPull {
            mentions: ready,
            coreview,
            incomplete,
        })
    }

    fn pull_coreview_inbound(&mut self, live: &[usize]) -> Vec<PendingCoreviewWake> {
        self.pending_coreview_surfaces.clear();
        self.observed_open_todo_pulls.clear();
        self.observed_closed_todo_pulls.clear();
        let Some(Remote::Client { gh, down: None }) = &self.remote else {
            return Vec::new();
        };
        let gh = gh.as_ref();
        let validators = RequestValidators::for_home(self.session.home());
        let mut pulls = Vec::new();
        for &index in live {
            let item = &self.session.items[index];
            let Some(pull_number) = item.reflection.pull else {
                continue;
            };
            let key = surface_mention_key(item.record.id.as_str(), "pull", pull_number);
            let (head, base) = match super::review::_coreview::fetch_open_pull_commits(
                gh,
                &validators,
                &self.session.project.slug,
                &key,
                pull_number,
            ) {
                Ok(Some(commits)) => {
                    self.observed_open_todo_pulls.insert(pull_number);
                    commits
                }
                Ok(None) => {
                    self.observed_closed_todo_pulls.insert(pull_number);
                    continue;
                }
                Err(error) => {
                    tracing::warn!(
                        event = "todo_coreview_pull_meta_failed",
                        project = %self.session.project.slug,
                        pull = pull_number,
                        error = %error
                    );
                    continue;
                }
            };
            let target_reviewer = todo_target_reviewer(
                self.session.home(),
                &self.session.project.slug,
                &item.record,
                &head,
            );
            pulls.push(super::review::_coreview::ObservedPull {
                pull_number,
                head,
                base,
                todo_id: Some(item.record.id.as_str().to_owned()),
                todo_slug: Some(item.record.slug.clone()),
                target_reviewer,
            });
        }
        if pulls.is_empty() {
            return Vec::new();
        }
        let project_bot = match self.session.work.github.project_bot() {
            Ok(bot) => bot,
            Err(error) => {
                tracing::warn!(
                    event = "todo_coreview_setup_unavailable",
                    project = %self.session.project.slug,
                    stage = "project_bot",
                    error = %error
                );
                return Vec::new();
            }
        };
        let reviewer_bot = match self
            .session
            .work
            .github
            .review_identities()
            .map(|id| id.reviewer)
        {
            Ok(bot) => bot,
            Err(error) => {
                tracing::warn!(
                    event = "todo_coreview_setup_unavailable",
                    project = %self.session.project.slug,
                    stage = "reviewer_bot",
                    error = %error
                );
                return Vec::new();
            }
        };
        let reviewer_slug = match self.session.work.github.author_app_slug(Some(REVIEW_ROLE)) {
            Ok(slug) => slug,
            Err(error) => {
                tracing::warn!(
                    event = "todo_coreview_setup_unavailable",
                    project = %self.session.project.slug,
                    stage = "reviewer_app_slug",
                    error = %error
                );
                return Vec::new();
            }
        };
        let configured_app_logins = match self.session.work.github.configured_app_logins() {
            Ok(logins) => logins,
            Err(error) => {
                tracing::warn!(
                    event = "todo_coreview_setup_unavailable",
                    project = %self.session.project.slug,
                    stage = "configured_app_logins",
                    error = %error
                );
                return Vec::new();
            }
        };
        let configured_approvers: Vec<String> =
            match Configuration::load(self.session.home(), Some(&self.session.project.root)) {
                Ok(cfg) => match cfg.github_approvers() {
                    Ok(list) => list.into_iter().map(str::to_owned).collect(),
                    Err(error) => {
                        tracing::warn!(
                            event = "todo_coreview_config_unreadable",
                            project = %self.session.project.slug,
                            stage = "github_approvers",
                            error = %error
                        );
                        return Vec::new();
                    }
                },
                Err(error) => {
                    tracing::warn!(
                        event = "todo_coreview_config_unreadable",
                        project = %self.session.project.slug,
                        stage = "configuration_load",
                        error = %error
                    );
                    return Vec::new();
                }
            };
        let review_project = super::review::project(
            self.session.project.slug.clone(),
            &self.session.project.root,
        );
        match super::review::_coreview::observe_pull_coreview(
            &super::review::_coreview::CoreviewObserveRequest {
                home: self.session.home(),
                project: &review_project,
                gh,
                project_bot: &project_bot,
                reviewer_bot: &reviewer_bot,
                reviewer_slug: &reviewer_slug,
                configured_app_logins: &configured_app_logins,
                configured_approvers: &configured_approvers,
                pulls: &pulls,
                now: self.session.now,
            },
        ) {
            Ok(observation) => {
                self.pending_coreview_surfaces = observation.pending_surfaces;
                observation
                    .wakes
                    .into_iter()
                    .map(|wake| PendingCoreviewWake {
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
                    .collect()
            }
            Err(error) => {
                tracing::warn!(
                    event = "todo_coreview_observation_failed",
                    project = %self.session.project.slug,
                    error = %error
                );
                Vec::new()
            }
        }
    }

    pub(super) fn confirm_mention_handovers(
        &mut self,
        confirmed: &[ConfirmedMentionHandover],
    ) -> Result<(), WorkError> {
        super::_github_mentions::confirm_mention_handovers(self, confirmed)
    }

    pub(super) fn confirm_coreview_handovers(
        &mut self,
        confirmed: &[ConfirmedCoreviewWake],
    ) -> Result<(), WorkError> {
        let pending = std::mem::take(&mut self.pending_coreview_surfaces);
        if pending.is_empty() {
            return Ok(());
        }
        let set: BTreeSet<(u64, instrukt_runner::events::CoreviewSurface, String)> = confirmed
            .iter()
            .map(|c| (c.pull_request, c.surface_kind, c.comment_key.clone()))
            .collect();
        super::review::_coreview::confirm_coreview_handovers(
            self.session.home(),
            &self.session.project.slug,
            &pending,
            &set,
        )
        .map_err(|error| WorkError::refused(error.to_string()))
    }

    /// Reloads local items (picking up `pickup`'s writes), publishes work
    /// branches outside `reflection.lock`, then flushes pending reflection
    /// under `reflection.lock`, returning the pass report.
    pub(super) fn finish(mut self) -> Result<ReflectionReport, WorkError> {
        self.flush_pass()?;
        // Todo-only projects (`review.automatic = false`) never run
        // `review::publish`, so their reflection pass executes co-review
        // pruning and aged commit-history retirement here strictly outside
        // `reflection.lock`. Projects with `review.automatic = true` delegate
        // full-repository co-review lifecycle maintenance to `review::publish`.
        match self.session.config.review_automatic() {
            Ok(false) => {
                let review_project = super::review::project(
                    self.session.project.slug.clone(),
                    &self.session.project.root,
                );
                if let Err(error) = super::review::maintain_coreview_lifecycle(
                    self.session.home(),
                    &review_project,
                    &self.observed_open_todo_pulls,
                    &self.observed_closed_todo_pulls,
                    self.session.now,
                ) {
                    tracing::warn!(
                        event = "todo_coreview_lifecycle_failed",
                        project = %self.session.project.slug,
                        error = %error
                    );
                }
            }
            Ok(true) => {}
            Err(error) => {
                tracing::warn!(
                    event = "todo_coreview_config_unreadable",
                    project = %self.session.project.slug,
                    stage = "review_automatic",
                    error = %error
                );
            }
        }
        if let Some(cause) = &self.board_setup_failure {
            return Err(WorkError::refused(format!(
                "cockpit setup pending: {cause}"
            )));
        }
        let reach = match self.down_reason() {
            None => GitHubReach::Reachable,
            Some(PendingReason::RateLimited { until }) => GitHubReach::RateLimited { until },
            Some(_) => GitHubReach::Unreachable,
        };
        let pending = self
            .session
            .items
            .iter()
            .filter(|item| matches!(status_of(item), ReflectionStatus::Pending(_)))
            .map(|item| item.record.slug.clone())
            .collect();
        Ok(ReflectionReport { reach, pending })
    }

    /// Initializes `self.remote` on first GitHub need, preserving any client
    /// or command-wide failure already established on this pass.
    fn ensure_remote(&mut self) -> Result<(), WorkError> {
        if self.remote.is_some() {
            return Ok(());
        }
        let remote = match unavailable(self.session.work) {
            Some(reason) => Remote::Unavailable(reason),
            None => match GitHub::for_app(
                self.session.work.github.clone(),
                &self.api_url,
                &self.repository,
                None,
                github::Operation::Record,
                self.clock,
            ) {
                Ok(gh) => Remote::Client {
                    gh: Box::new(gh),
                    down: None,
                },
                Err(err) => Remote::Unavailable(reason_of(&err)),
            },
        };
        self.remote = Some(remote);
        Ok(())
    }

    pub(super) fn down_reason(&self) -> Option<PendingReason> {
        match self.remote.as_ref() {
            Some(Remote::Unavailable(reason)) => Some(reason.clone()),
            Some(Remote::Client {
                down: Some(err), ..
            }) => Some(reason_of(err)),
            _ => None,
        }
    }

    /// Publishes work branches outside `reflection.lock`, then flushes
    /// pending reflection of every stored item of the project under
    /// `reflection.lock`. Persists command-wide reach/unavailable/rate-limit
    /// failure causes onto every pending/owed item in `reflections.failure`
    /// without issuing further GitHub requests once down.
    fn flush_pass(&mut self) -> Result<(), WorkError> {
        self.session.reload()?;
        // Publication runs outside the reflection lock so a git push never
        // holds it.
        self.publish()?;
        let lock = match ReflectionLock::acquire(self.session.home()) {
            Ok(lock) => lock,
            Err(WorkError::Fs(busy @ instrukt_core::fsx::FsError::LockTimeout { .. })) => {
                tracing::warn!(
                    event = "work_reflection_busy",
                    project = %self.session.project.slug,
                    error = %busy,
                    "another reflection holds the reflection lock; this flush reflects nothing and leaves what is unconfirmed to a later flush"
                );
                self.reflection_busy = Some(busy.to_string());
                for row in self.session.store.items()? {
                    self.session.learned(Some(row));
                }
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        self.ensure_remote()?;
        // Read the project's stored items once for card planning, target
        // binding lookup, and flush iteration; bindings learned earlier in the
        // pass reach later rows immediately and later targets link on the next pass.
        let items = self.session.store.items()?;
        let irreversible_sign_off = self.session.config.workflow_irreversible_sign_off()?;
        // The todos whose card this pass owes: only they carry a setup failure.
        let mut owing: Vec<_> = Vec::new();
        // Whether setup created or repaired an owned field, which owes every
        // card, also when a later setup step failed.
        let mut repaired = false;
        let (board, board_error) = if self.down_reason().is_some() {
            (None, None)
        } else {
            let wanted = self.wanted_cards(&items, irreversible_sign_off);
            let every: Vec<_> = wanted
                .iter()
                .map(|(item, _)| item.record.id.clone())
                .collect();
            // Until the board is known, a card is owed when it is owed on any
            // board: it is not on one yet, or its last update failed.
            owing = wanted
                .iter()
                .filter(|(item, _)| {
                    item.reflection.board_item.is_none() || item.reflection.board_failure.is_some()
                })
                .map(|(item, _)| item.record.id.clone())
                .collect();
            let board_result = (|| {
                // A board the developer names in the project layer leads; otherwise
                // the one this computer recorded. Setup reconciles either with
                // GitHub, finding an existing board before creating one.
                let configured = self.session.config.board()?;
                let recorded = self.session.store.recorded_board()?;
                let known = configured
                    .clone()
                    .or_else(|| recorded.as_deref().and_then(BoardRef::parse));
                let Some(Remote::Client { gh, down: None }) = self.remote.as_ref() else {
                    return Ok(None);
                };
                // The board is a display: a pass that owes no card leaves it
                // untouched once its board is recorded.
                let unrecorded = recorded.is_none()
                    || configured.as_ref().is_some_and(|named| {
                        recorded.as_deref() != Some(named.to_string().as_str())
                    });
                owing = wanted
                    .iter()
                    .filter(|(item, needs_you)| {
                        known.as_ref().is_none_or(|known| {
                            _reflect::card_owed(item, known, *needs_you, self.sweep)
                        })
                    })
                    .map(|(item, _)| item.record.id.clone())
                    .collect();
                if known.is_some() && !unrecorded && owing.is_empty() {
                    return Ok(None);
                }
                let account = gh.for_role(None, github::Operation::Board);
                let board = super::_board::setup(&account, gh, known.as_ref())?;
                // The reference is the machine's record: reflection never writes
                // the committed project layer.
                if configured.as_ref() != Some(&board)
                    && recorded.as_deref() != Some(&board.to_string())
                {
                    self.session.store.record_board(&board.to_string())?;
                }
                repaired = super::_board::repair_fields(&account, &board)?;
                super::_board::configure(&account, &board)?;
                // A named board is recorded once its setup succeeded.
                if configured.as_ref() == Some(&board)
                    && recorded.as_deref() != Some(&board.to_string())
                {
                    self.session.store.record_board(&board.to_string())?;
                }
                Ok(Some((board, repaired)))
            })();
            match board_result {
                Ok(board) => (board, None),
                Err(error) => {
                    if repaired {
                        owing = every;
                    }
                    if let WorkError::GitHub(
                        gh_error @ (GitHubError::RateLimited { .. }
                        | GitHubError::App(github::AppError::RateLimited { .. })),
                    ) = &error
                    {
                        self.note(gh_error.clone());
                    }
                    tracing::warn!(event="work_board_setup_pending", error=%error);
                    (None, Some(error.to_string()))
                }
            }
        };
        self.board_setup_failure = board_error.clone();
        let mut link_cache: HashMap<SessionRef, Option<String>> = HashMap::new();
        let mut catalog = super::_native_issue::TargetCatalog::from_items(&items, &self.repository);
        let mut validated: HashMap<u64, super::_native_issue::EndpointCheck> = HashMap::new();
        for loaded in items {
            let id = loaded.record.id.clone();
            let mut reflected = loaded.clone();
            if let Some(error) = &board_error
                && owing.contains(&id)
            {
                reflected.reflection.board_failure = Some(error.clone());
            }
            // The card is written only when owed: a repair of the owned fields
            // owes every card.
            let card = match &board {
                Some((board, repaired))
                    if reflected.reflection.issue.is_some() || reflected.reflection.pending =>
                {
                    let needs_you = self.needs_you(&reflected, irreversible_sign_off);
                    (*repaired || _reflect::card_owed(&reflected, board, needs_you, self.sweep))
                        .then_some((board, needs_you))
                }
                _ => None,
            };
            let waiting_sign_off = crate::workflow::waiting_for_irreversibility_sign_off(
                &super::_ports::to_evidence(reflected.record.clone(), Vec::new()),
                irreversible_sign_off,
            );
            let preserve_remote_bidirectional_labels =
                self.defer_bidirectional_labels.contains(&id);
            let sign_off_sync_owed = reflected.reflection.issue.is_some()
                && reflected.reflection.sign_off_reflected != waiting_sign_off
                && !preserve_remote_bidirectional_labels;
            let native_sync_owed = reflected
                .reflection
                .issue
                .filter(|_| reflected.record.is_live())
                .is_some_and(|issue| {
                    super::_native_issue::plan_native(
                        &reflected.record,
                        &reflected.reflection.native_issue,
                        &self.repository,
                        issue,
                        &catalog,
                    )
                    .has_work()
                });
            if !reflected.reflection.pending && !native_sync_owed {
                reflected.reflection.failure = None;
            }
            let issue_write_owed =
                reflected.reflection.pending || sign_off_sync_owed || native_sync_owed;
            let pull_request_due = _reflect::pull_request_due(&reflected, &self.base, self.sweep);
            let adopted_delivery_owed = reflected.record.delivery.is_some()
                && super::intake::adopted_source_for_todo(
                    self.session.work,
                    &self.session.project.slug,
                    &reflected.record.id,
                )
                .ok()
                .flatten()
                .is_some_and(|src| src.delivery_closed_at.is_none());
            let owed =
                issue_write_owed || pull_request_due || card.is_some() || adopted_delivery_owed;
            if owed {
                if let Some(reason) = self.down_reason() {
                    reflected.reflection.failure = Some(describe(&reason));
                } else {
                    let orchestrator_link = if issue_write_owed
                        && let Some(session) = reflected.record.orchestrator_session()
                    {
                        self.orchestrator_link_for(&mut link_cache, session)
                    } else {
                        None
                    };
                    let mut flush_opts = _reflect::FlushOptions {
                        board: card.map(|(board, _)| board),
                        needs_you: card.is_some_and(|(_, needs_you)| needs_you),
                        irreversible_sign_off,
                        waiting_sign_off,
                        preserve_remote_bidirectional_labels,
                        sign_off_sync_owed,
                        native_sync_owed,
                        pull_request_due,
                        orchestrator_link,
                        native: super::_native_issue::NativeFlushContext {
                            catalog: &catalog,
                            validated: &mut validated,
                        },
                    };
                    let result = match self.remote.as_ref() {
                        Some(Remote::Client { gh, down: None }) => Some(_reflect::flush(
                            gh,
                            &mut reflected,
                            &self.session.project.root,
                            &self.base,
                            &mut flush_opts,
                        )),
                        _ => None,
                    };
                    if let Some(Err(err)) = result {
                        if err.is_reach() {
                            let reason = reason_of(&err);
                            self.note(err);
                            reflected.reflection.failure = Some(describe(&reason));
                        } else {
                            tracing::warn!(
                                event = "work_reflection_pending",
                                project = %self.session.project.slug,
                                todo = %reflected.record.slug,
                                error = %err,
                                "reflection failed; the local record keeps the change"
                            );
                            reflected.reflection.failure = Some(err.to_string());
                        }
                    } else if adopted_delivery_owed
                        && let Some(delivery) = &reflected.record.delivery
                        && let Ok(author_gh) = super::_github::GitHub::for_app(
                            self.session.work.github_access(),
                            &self.api_url,
                            &self.repository,
                            Some("todo-owner"),
                            instrukt_core::github::Operation::Author,
                            self.clock,
                        )
                        && let Err(err) = super::intake::close_delivered_source_pr(
                            self.session.work,
                            &author_gh,
                            &self.session.project.slug,
                            &self.repository,
                            &reflected.record,
                            delivery.commit.as_str(),
                            self.session.now,
                        )
                    {
                        tracing::warn!(
                            event = "adopted_source_pr_close_pending",
                            project = %self.session.project.slug,
                            todo = %reflected.record.slug,
                            error = %err,
                            "closing adopted source pull request failed; will retry on next flush"
                        );
                    }
                    if let Some(error) = &board_error
                        && owing.contains(&id)
                    {
                        reflected.reflection.board_failure = Some(error.clone());
                    }
                }
            }
            // A row this flush left as it was may still be news to the
            // session: another process can have reflected it already.
            let row = if _store::stored(&reflected) != _store::stored(&loaded) {
                self.session.store.commit_reflection(&loaded, &reflected)?
            } else {
                Some(loaded)
            };
            if let Some(updated) = row.as_ref() {
                catalog.update_from_item(updated, &self.repository);
            }
            self.session.learned(row);
        }
        drop(lock);
        Ok(())
    }

    fn orchestrator_link_for<'a>(
        &self,
        cache: &'a mut HashMap<SessionRef, Option<String>>,
        session: &SessionRef,
    ) -> Option<&'a str> {
        cache
            .entry(session.clone())
            .or_insert_with(|| {
                let work = self.session.work;
                work.runtimes()
                    .adapter_if_registered(session.runtime.as_str(), work.env())
                    .and_then(|adapter| adapter.publishable_thread_link(session))
            })
            .as_deref()
    }

    /// Whether a todo's card shows `Needs you`: true when an active hold waits
    /// on a person (without projecting approval history), or when a current
    /// human approval gate waits.
    fn needs_you(&self, item: &super::_store::LocalItem, irreversible_sign_off: bool) -> bool {
        let owner_gate = super::_ports::owner_gate_for_todo(
            self.session.home(),
            &self.session.project,
            item.reflection.pull,
        )
        .ok()
        .flatten();
        let hold_needs_human = item.record.hold.as_ref().is_some_and(|h| h.needs_human);
        let Ok(needs) = super::_ports::waits_on_person(
            super::_envelope::record_status(&item.record),
            hold_needs_human,
            || {
                Ok::<_, std::convert::Infallible>(crate::workflow::waiting_for_human_approval(
                    &super::_ports::to_evidence_with_gate(
                        item.record.clone(),
                        Vec::new(),
                        owner_gate,
                    ),
                    irreversible_sign_off,
                ))
            },
        );
        needs
    }

    /// Each stored todo that has a card, or is about to get one with its
    /// issue, with whether that card shows `Needs you`.
    fn wanted_cards(
        &self,
        items: &[super::_store::LocalItem],
        irreversible_sign_off: bool,
    ) -> Vec<(super::_store::LocalItem, bool)> {
        let mut wanted = Vec::new();
        for item in items {
            if item.reflection.issue.is_some() || item.reflection.pending {
                let needs_you = self.needs_you(item, irreversible_sign_off);
                wanted.push((item.clone(), needs_you));
            }
        }
        wanted
    }

    /// Publishes the work branch of each repository todo still owed it
    /// (`github-record`, Issues and visible work), outside `reflection.lock`.
    fn publish(&mut self) -> Result<(), WorkError> {
        let remote = github::tracked_remote(&self.session.project.root, &self.base)?;
        for index in 0..self.session.items.len() {
            let item = &self.session.items[index];
            let owed = super::_envelope::is_repository_work(item.record.kind)
                && item.record.delivery.is_none()
                && item.record.status != TodoStatus::Removed;
            let Some(branch) = item.record.branch.clone().filter(|_| owed) else {
                if item.reflection.publication_outstanding.is_some() {
                    self.session
                        .amend(index, |r| r.publication_outstanding = None)?;
                }
                continue;
            };
            let head = match git::run(
                &self.session.project.root,
                [
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{branch}^{{commit}}"),
                ],
            ) {
                Ok(head) => instrukt_core::ids::CommitSha::parse(head.trim())
                    .map_err(|e| WorkError::refused(e.to_string()))?,
                Err(git::GitError::Failed { .. }) => continue,
                Err(error) => return Err(error.into()),
            };
            if item.reflection.published_head.as_ref() == Some(&head)
                && item.reflection.publication_outstanding.is_none()
            {
                continue;
            }
            let Some(remote) = remote.as_deref() else {
                let why = format!(
                    "the default branch `{}` tracks no remote, so branch `{branch}` is not published",
                    self.base
                );
                if item.reflection.publication_outstanding.as_deref() != Some(why.as_str()) {
                    self.session
                        .amend(index, |r| r.publication_outstanding = Some(why.clone()))?;
                }
                continue;
            };
            match super::_publication::push(&self.session.project.root, remote, &branch) {
                super::_publication::Pushed::Published => {
                    tracing::info!(
                        event = "work_branch_published",
                        project = %self.session.project.slug,
                        todo = %self.session.items[index].record.slug,
                        branch,
                        head = %head,
                        "the work branch is on the remote"
                    );
                    self.session.amend(index, |r| {
                        r.published_head = Some(head.clone());
                        r.publication_outstanding = None;
                    })?;
                }
                super::_publication::Pushed::Diverged => {
                    let why = format!(
                        "branch `{branch}` on `{remote}` moved where this computer's branch cannot follow it, so its commits are not published; the branch on `{remote}` is left as it is"
                    );
                    if self.session.items[index]
                        .reflection
                        .publication_outstanding
                        .as_deref()
                        == Some(why.as_str())
                    {
                        tracing::debug!(event = "work_branch_diverged", project = %self.session.project.slug, todo = %self.session.items[index].record.slug, branch, "the remote work branch is still moved");
                        continue;
                    }
                    tracing::warn!(
                        event = "work_branch_diverged",
                        project = %self.session.project.slug,
                        todo = %self.session.items[index].record.slug,
                        branch,
                        "the remote work branch moved; publication is left to the developer"
                    );
                    self.session
                        .amend(index, |r| r.publication_outstanding = Some(why.clone()))?;
                }
                super::_publication::Pushed::Unreached(reason) => {
                    let why = format!(
                        "branch `{branch}` could not reach `{remote}` ({reason}); the next tick publishes it"
                    );
                    if self.session.items[index]
                        .reflection
                        .publication_outstanding
                        .as_deref()
                        == Some(why.as_str())
                    {
                        tracing::debug!(event = "work_branch_unpublished", project = %self.session.project.slug, todo = %self.session.items[index].record.slug, branch, reason, "the work branch still cannot reach its remote");
                        continue;
                    }
                    tracing::warn!(
                        event = "work_branch_unpublished",
                        project = %self.session.project.slug,
                        todo = %self.session.items[index].record.slug,
                        branch,
                        reason,
                        "the work branch could not reach its remote; the next tick tries again"
                    );
                    self.session
                        .amend(index, |r| r.publication_outstanding = Some(why.clone()))?;
                }
            }
        }
        Ok(())
    }

    /// Records that GitHub stopped answering during this pass; host-lifetime
    /// rate-limit waits live in the shared `instrukt_outside::Gate`.
    pub(super) fn note(&mut self, err: GitHubError) {
        if err.is_reach() {
            tracing::warn!(
                event = "work_github_unavailable",
                project = %self.session.project.slug,
                error = %err,
                "GitHub is not answering; the local record continues"
            );
            if let Some(Remote::Client { down, .. }) = self.remote.as_mut() {
                *down = Some(err);
            }
        } else {
            tracing::warn!(
                event = "work_github_read_failed",
                project = %self.session.project.slug,
                error = %err,
                "a GitHub read failed"
            );
        }
    }
}

/// Why GitHub cannot be reached for `work`, read from this computer alone
/// (App credentials that cannot be used). `None` when a client can be built;
/// runtime rate-limit waits are enforced by `instrukt_outside::Gate`.
fn unavailable(work: &Work) -> Option<PendingReason> {
    work.github
        .validate()
        .err()
        .map(|err| reason_of(&GitHubError::from(err)))
}

fn reason_of(err: &GitHubError) -> PendingReason {
    match err {
        GitHubError::Unreachable(_) | GitHubError::TransportInterrupted(_) => {
            PendingReason::Unreachable
        }
        GitHubError::App(github::AppError::Unreachable) => PendingReason::Unreachable,
        GitHubError::App(github::AppError::RateLimited { until }) => {
            PendingReason::RateLimited { until: *until }
        }
        GitHubError::RateLimited { until } => PendingReason::RateLimited { until: *until },
        GitHubError::Unauthorized { .. } => PendingReason::Unauthorized,
        other => PendingReason::Failed(other.to_string()),
    }
}

/// Resolves the target reviewer session for a reflected todo PR at `head`:
/// latest `build_review` verdict session on `head`, else active `build-reviewer`
/// binding session, else standing head verdict reviewer on `head`.
fn todo_target_reviewer(
    home: &instrukt_core::home::Home,
    project: &instrukt_core::ids::ProjectSlug,
    record: &super::_model::TodoRecord,
    head: &instrukt_core::ids::CommitSha,
) -> Option<instrukt_core::ids::SessionRef> {
    if let Some(session) = record.stamps.iter().rev().find_map(|stamp| {
        if let crate::evidence::StampFact::BuildVerdict { target, .. } = &stamp.fact
            && target == head
            && let crate::evidence::Actor::Session(session) = &stamp.actor
        {
            Some(session.clone())
        } else {
            None
        }
    }) {
        return Some(session);
    }
    if let Some(session) = record.bindings.iter().rev().find_map(|binding| {
        if binding.role.as_str() == "build-reviewer" && binding.attempt.released_at.is_none() {
            binding.session.clone()
        } else {
            None
        }
    }) {
        return Some(session);
    }
    match super::review::evidence(home, project, head) {
        Ok(ev) => ev.current().map(|version| version.reviewer.clone()),
        Err(error) => {
            tracing::warn!(
                event = "todo_coreview_reviewer_evidence_failed",
                project = %project,
                head = %head,
                error = %error
            );
            None
        }
    }
}
