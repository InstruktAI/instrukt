//! Lock-free 3-phase GitHub mention observation, context assembly, stateless
//! safety screening, direct `octocrab` project-App writes, and consolidated
//! `state/instrukt.db` bookkeeping
//! (`project/instrukt/spec/feature/work/github-record`).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use instrukt_core::config::{LlmAdmission, inspect_global_screening};
use instrukt_core::home::Home;
use instrukt_core::ids::TodoSlug;
use instrukt_outside::CallerWait;
use instrukt_runner::interfaces::{
    ConfirmedMentionHandover, GitHubContextEntry, GitHubContextEnvelope, MentionStanding,
    MentionStandingMap, PendingGitHubMention,
};
use instrukt_screening::{SafeOutcome, is_safe};
use serde_json::{Value, json};

use super::_error::WorkError;
use super::_github::{GitHub, GitHubError};
use super::_github_surfaces::{
    CollaboratorRole, CommentKey, CommentWriter, ConditionalList, ThreadRef,
    compare_entry_timestamps, entry_timestamp,
};
use super::_mentions::{
    ContextTrust, NonWakingReason, RawContextComment, SelectedContextWindow, StructuralHolderChild,
    WriterClass, classify_context_trust, classify_writers, format_collaborators_only_reply,
    format_non_waking_reply, format_screening_escalation_notice, mentions_handle,
    select_context_window, strip_html_comments,
};
use super::_mentions_db::{
    self, DedupeKind, DedupeReceipt, HandoverConfirmation, MentionOutcome, SeenReceipt,
    SurfaceUpdate, SurfaceValidator, ThreadCursor,
};
use super::_reflection_session::{ReflectionSession, Remote};
use super::_store::{LocalItem, ReflectionLock};
use crate::evidence::TodoStatus;

/// A surface watermark update held in memory until every waking mention on
/// that surface is confirmed handed over into `runtime_inputs`.
pub(super) struct PendingSurfaceWatermark {
    pub(super) todo_id: String,
    pub(super) surface_kind: String,
    pub(super) target_number: u64,
    pub(super) validator: SurfaceValidator,
    pub(super) pending_comment_keys: BTreeSet<String>,
}

struct SurfaceSnapshot {
    todo_id: String,
    surface_kind: &'static str,
    target_number: u64,
    validator: SurfaceValidator,
    incomplete: bool,
    held_back: bool,
    pending_waking: BTreeSet<String>,
}

#[derive(Debug, Clone)]
enum ReplyDestination {
    IssueComment {
        target_number: u64,
    },
    PrReviewCommentReply {
        pr_number: u64,
        top_level_comment_id: u64,
    },
}

struct WakingCandidate {
    todo_id: String,
    todo_slug: TodoSlug,
    target_label: String,
    surface_kind: &'static str,
    target_number: u64,
    thread_key: String,
    comment_key: String,
    comment_url: String,
    author_login: String,
    writers: Vec<String>,
    owners_only: bool,
    comment_created_at: String,
    stripped_body: String,
    context: SelectedContextWindow,
}

/// Output of Phase 1 carried into lock-free Phase 2 screening.
pub(super) struct Phase1Batch {
    waking_candidates: Vec<WakingCandidate>,
    waking_surfaces: Vec<SurfaceSnapshot>,
}

impl Phase1Batch {
    pub(super) fn is_empty(&self) -> bool {
        self.waking_candidates.is_empty() && self.waking_surfaces.is_empty()
    }
}

struct ScreenedWakingCandidate {
    candidate: WakingCandidate,
    envelope: Option<GitHubContextEnvelope>,
    flagged_escalations: Vec<(String, String, String)>,
}

/// Output of lock-free Phase 2 screening carried into Phase 2b / Phase 3.
pub(super) struct ScreenedBatch {
    candidates: Vec<ScreenedWakingCandidate>,
    waking_surfaces: Vec<SurfaceSnapshot>,
    held_surfaces: BTreeSet<(String, &'static str, u64)>,
}

/// Per-tick in-memory deduplication sets preventing duplicate posts within one
/// tick batch before receipts are committed to `state/instrukt.db`.
#[derive(Debug, Default)]
struct BatchDedupe {
    seen_in_tick: BTreeSet<(String, String)>,
    collab_only_in_tick: BTreeSet<(String, u64, String)>,
    escalated_in_tick: BTreeSet<(String, u64, String)>,
}

impl BatchDedupe {
    fn is_seen(&self, todo_id: &str, comment_key: &str) -> bool {
        self.seen_in_tick
            .contains(&(todo_id.to_owned(), comment_key.to_owned()))
    }

    fn mark_seen(&mut self, todo_id: &str, comment_key: &str) {
        self.seen_in_tick
            .insert((todo_id.to_owned(), comment_key.to_owned()));
    }

    fn needs_collaborators_only_post(
        &self,
        persisted_exists: bool,
        todo_id: &str,
        target_number: u64,
        author_login: &str,
    ) -> bool {
        !persisted_exists
            && !self.collab_only_in_tick.contains(&(
                todo_id.to_owned(),
                target_number,
                author_login.to_ascii_lowercase(),
            ))
    }

    fn mark_collaborators_only_posted(
        &mut self,
        todo_id: &str,
        target_number: u64,
        author_login: &str,
    ) {
        self.collab_only_in_tick.insert((
            todo_id.to_owned(),
            target_number,
            author_login.to_ascii_lowercase(),
        ));
    }

    fn needs_escalation_post(
        &self,
        persisted_exists: bool,
        todo_id: &str,
        target_number: u64,
        flagged_comment_key: &str,
    ) -> bool {
        !persisted_exists
            && !self.escalated_in_tick.contains(&(
                todo_id.to_owned(),
                target_number,
                flagged_comment_key.to_owned(),
            ))
    }

    fn mark_escalation_posted(
        &mut self,
        todo_id: &str,
        target_number: u64,
        flagged_comment_key: &str,
    ) {
        self.escalated_in_tick.insert((
            todo_id.to_owned(),
            target_number,
            flagged_comment_key.to_owned(),
        ));
    }
}

struct RawSurfaceItem {
    key: CommentKey,
    target_label: String,
    thread_key: String,
    thread_ref: ThreadRef,
    top_level_comment_id: Option<u64>,
    node_id: String,
    html_url: String,
    body: String,
    author_login: String,
    created_at: String,
    updated_at: String,
}

/// Phase 1 (holding `reflection.lock`, never `state/writer.lock` across
/// network I/O): reads per-surface comments/reviews conditionally, classifies
/// writers and standing, directly posts non-waking fixed replies (`SC-9`) and
/// once-per-person collaborators-only refusals (`SC-3`) with same-tick dedupe,
/// commits Phase 1 receipts in one short local `state/writer.lock` transaction
/// before returning, and hands waking candidates to lock-free Phase 2.
pub(super) fn collect_and_handle_phase1(
    pass: &mut ReflectionSession<'_>,
    _lock: &ReflectionLock,
    live_indices: &[usize],
    standing: &MentionStandingMap,
) -> Result<Phase1Batch, WorkError> {
    let mut batch = Phase1Batch {
        waking_candidates: Vec::new(),
        waking_surfaces: Vec::new(),
    };
    if pass.down_reason().is_some() {
        return Ok(batch);
    }
    let author_slug = match pass.session.work.github.author_app_slug(None) {
        Ok(slug) => slug,
        Err(err) => {
            pass.note(GitHubError::from(err));
            return Ok(batch);
        }
    };
    let configured_app_logins = match pass.session.work.github.configured_app_logins() {
        Ok(logins) => logins,
        Err(err) => {
            pass.note(GitHubError::from(err));
            return Ok(batch);
        }
    };
    let configured_approvers: Vec<String> = pass
        .session
        .config
        .github_approvers()
        .unwrap_or_default()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let home = pass.session.home().clone();
    let now = pass.session.now;
    let mut role_cache: BTreeMap<String, CollaboratorRole> = BTreeMap::new();
    let mut dedupe = BatchDedupe::default();
    let mut phase1_seen: Vec<SeenReceipt> = Vec::new();
    let mut phase1_dedupes: Vec<DedupeReceipt> = Vec::new();
    let mut phase1_surfaces: Vec<SurfaceUpdate> = Vec::new();

    for &index in live_indices {
        if pass.down_reason().is_some() {
            break;
        }
        if pass.session.uncommitted(index) {
            continue;
        }
        let item = pass.session.items[index].clone();
        let todo_id = item.record.id.as_str().to_owned();
        if _mentions_db::has_withdrawal_intent(&home, &todo_id)? {
            continue;
        }
        let Some(issue) = item.reflection.issue else {
            continue;
        };
        let seen_keys = _mentions_db::all_seen_keys(&home, &todo_id)?;
        let mut targets: Vec<(&'static str, u64)> = vec![("issue_comments", issue.number)];
        if let Some(pr) = item.reflection.pull {
            targets.push(("pr_issue_comments", pr));
            targets.push(("pr_reviews", pr));
            targets.push(("pr_review_comments", pr));
        }
        for (surface_kind, target_number) in targets {
            if pass.down_reason().is_some() {
                break;
            }
            let current_validator =
                _mentions_db::surface_validator(&home, &todo_id, surface_kind, target_number)?
                    .unwrap_or_default();
            let fetched = {
                let Some(Remote::Client { gh, down: None }) = pass.remote.as_ref() else {
                    break;
                };
                fetch_surface(gh, surface_kind, target_number, &current_validator)
            };
            let (raw_items, next_validator, incomplete) = match fetched {
                Ok(None) => continue,
                Ok(Some(res)) => res,
                Err(err) => {
                    pass.note(err);
                    continue;
                }
            };
            let mut snapshot = SurfaceSnapshot {
                todo_id: todo_id.clone(),
                surface_kind,
                target_number,
                validator: next_validator,
                incomplete,
                held_back: incomplete,
                pending_waking: BTreeSet::new(),
            };
            for raw in raw_items {
                if pass.down_reason().is_some() {
                    snapshot.held_back = true;
                    break;
                }
                let comment_key = raw.key.to_string();
                if seen_keys.contains(&comment_key) || dedupe.is_seen(&todo_id, &comment_key) {
                    continue;
                }
                if configured_app_logins
                    .iter()
                    .any(|login| login.eq_ignore_ascii_case(&raw.author_login))
                {
                    continue;
                }
                let stripped_body = strip_html_comments(&raw.body);
                if !mentions_handle(&stripped_body, &author_slug) {
                    continue;
                }
                let writers = {
                    let Some(Remote::Client { gh, down: None }) = pass.remote.as_ref() else {
                        snapshot.held_back = true;
                        break;
                    };
                    match gh.fetch_comment_writers(&raw.node_id) {
                        Ok(writers) => writers,
                        Err(GitHubError::IncompleteOrDeletedEditor { .. }) => Vec::new(),
                        Err(err) => {
                            pass.note(err);
                            snapshot.held_back = true;
                            break;
                        }
                    }
                };
                {
                    let Some(Remote::Client { gh, down: None }) = pass.remote.as_ref() else {
                        snapshot.held_back = true;
                        break;
                    };
                    if let Err(err) = ensure_roles(gh, &writers, &mut role_cache) {
                        pass.note(err);
                        snapshot.held_back = true;
                        break;
                    }
                }
                match classify_writers(&writers, &role_cache, &configured_approvers) {
                    WriterClass::Bot => {
                        dedupe.mark_seen(&todo_id, &comment_key);
                        phase1_seen.push(SeenReceipt {
                            todo_id: todo_id.clone(),
                            comment_key,
                            target_number,
                            thread_key: raw.thread_key,
                            comment_created_at: raw.created_at,
                            outcome: MentionOutcome::IgnoredBot,
                            now,
                        });
                    }
                    WriterClass::NonCollaborator => {
                        let author_lower = raw.author_login.to_ascii_lowercase();
                        let persisted = _mentions_db::dedupe_exists(
                            &home,
                            &todo_id,
                            DedupeKind::CollaboratorsOnly,
                            target_number,
                            &author_lower,
                        )?;
                        let posted = if dedupe.needs_collaborators_only_post(
                            persisted,
                            &todo_id,
                            target_number,
                            &raw.author_login,
                        ) {
                            let body = format_collaborators_only_reply(&raw.author_login);
                            let dest = ReplyDestination::IssueComment { target_number };
                            if post_project_reply(pass, &dest, &body) {
                                dedupe.mark_collaborators_only_posted(
                                    &todo_id,
                                    target_number,
                                    &raw.author_login,
                                );
                                phase1_dedupes.push(DedupeReceipt {
                                    todo_id: todo_id.clone(),
                                    kind: DedupeKind::CollaboratorsOnly,
                                    target_number,
                                    dedupe_key: author_lower,
                                    now,
                                });
                                true
                            } else {
                                false
                            }
                        } else {
                            true
                        };
                        if posted {
                            dedupe.mark_seen(&todo_id, &comment_key);
                            phase1_seen.push(SeenReceipt {
                                todo_id: todo_id.clone(),
                                comment_key,
                                target_number,
                                thread_key: raw.thread_key,
                                comment_created_at: raw.created_at,
                                outcome: MentionOutcome::CollaboratorsOnly,
                                now,
                            });
                        } else {
                            snapshot.held_back = true;
                        }
                    }
                    WriterClass::TrustedCollaborator { owners_only } => {
                        match classify_todo_standing(&item, &pass.session.items, standing) {
                            StandingDecision::Wake => {
                                let cursor =
                                    _mentions_db::thread_cursor(&home, &todo_id, &raw.thread_key)?;
                                let context = {
                                    let Some(Remote::Client { gh, down: None }) =
                                        pass.remote.as_ref()
                                    else {
                                        snapshot.held_back = true;
                                        break;
                                    };
                                    match assemble_thread_context(
                                        gh,
                                        &raw,
                                        cursor.as_ref(),
                                        &configured_app_logins,
                                        &mut role_cache,
                                    ) {
                                        Ok(context) => context,
                                        Err(err) => {
                                            pass.note(err);
                                            snapshot.held_back = true;
                                            break;
                                        }
                                    }
                                };
                                let writer_logins: Vec<String> = if writers.is_empty() {
                                    vec![raw.author_login.clone()]
                                } else {
                                    writers.iter().map(|w| w.login.clone()).collect()
                                };
                                dedupe.mark_seen(&todo_id, &comment_key);
                                snapshot.pending_waking.insert(comment_key.clone());
                                batch.waking_candidates.push(WakingCandidate {
                                    todo_id: todo_id.clone(),
                                    todo_slug: item.record.slug.clone(),
                                    target_label: raw.target_label,
                                    surface_kind,
                                    target_number,
                                    thread_key: raw.thread_key,
                                    comment_key,
                                    comment_url: raw.html_url,
                                    author_login: raw.author_login,
                                    writers: writer_logins,
                                    owners_only,
                                    comment_created_at: raw.created_at,
                                    stripped_body,
                                    context,
                                });
                            }
                            StandingDecision::FixedReply(reason) => {
                                let dest = match raw.top_level_comment_id {
                                    Some(top_level_comment_id) => {
                                        ReplyDestination::PrReviewCommentReply {
                                            pr_number: target_number,
                                            top_level_comment_id,
                                        }
                                    }
                                    None => ReplyDestination::IssueComment { target_number },
                                };
                                let body = format_non_waking_reply(&item.record.slug, &reason);
                                if post_project_reply(pass, &dest, &body) {
                                    dedupe.mark_seen(&todo_id, &comment_key);
                                    phase1_seen.push(SeenReceipt {
                                        todo_id: todo_id.clone(),
                                        comment_key,
                                        target_number,
                                        thread_key: raw.thread_key,
                                        comment_created_at: raw.created_at,
                                        outcome: MentionOutcome::FixedReply,
                                        now,
                                    });
                                } else {
                                    snapshot.held_back = true;
                                }
                            }
                            StandingDecision::Defer => {
                                snapshot.held_back = true;
                            }
                        }
                    }
                }
            }
            if !snapshot.incomplete && !snapshot.held_back {
                if snapshot.pending_waking.is_empty() {
                    phase1_surfaces.push(SurfaceUpdate {
                        todo_id: snapshot.todo_id,
                        surface_kind: snapshot.surface_kind.to_owned(),
                        target_number: snapshot.target_number,
                        validator: snapshot.validator,
                        now,
                    });
                } else {
                    batch.waking_surfaces.push(snapshot);
                }
            }
        }
    }

    _mentions_db::commit_phase1_receipts(&home, &phase1_seen, &phase1_dedupes, &phase1_surfaces)?;
    Ok(batch)
}

/// Phase 2 (zero locks held — neither `reflection.lock` nor `state/writer.lock`):
/// runs stateless safety screening (`is_safe`) on `Outside` context comments
/// for every waking candidate collected in Phase 1.
pub(super) fn screen_waking_candidates(
    home: &Home,
    screening_gate: &instrukt_outside::Gate,
    batch: Phase1Batch,
) -> Result<ScreenedBatch, WorkError> {
    let screening_admission = inspect_global_screening(home)?;
    let mut candidates = Vec::new();
    let mut held_surfaces: BTreeSet<(String, &'static str, u64)> = BTreeSet::new();

    for candidate in batch.waking_candidates {
        let surface_id = (
            candidate.todo_id.clone(),
            candidate.surface_kind,
            candidate.target_number,
        );
        match screen_context_window(
            &screening_admission,
            screening_gate,
            &candidate.context,
            &candidate.todo_slug,
        ) {
            ScreenWindowResult::Held => {
                held_surfaces.insert(surface_id);
            }
            ScreenWindowResult::Ready {
                envelope,
                flagged_escalations,
            } => {
                candidates.push(ScreenedWakingCandidate {
                    candidate,
                    envelope,
                    flagged_escalations,
                });
            }
        }
    }

    Ok(ScreenedBatch {
        candidates,
        waking_surfaces: batch.waking_surfaces,
        held_surfaces,
    })
}

/// Phase 2b & Phase 3 (holding re-acquired `reflection.lock`, never
/// `state/writer.lock` during `octocrab` POST): re-checks persisted
/// `github_mention_dedupe` and `withdrawal_intents` lock-free (`L-2`),
/// deduplicates escalations within the batch, posts owed escalation notices
/// directly, commits Phase 2b escalation dedupe receipts in one short local
/// `state/writer.lock` transaction, and returns ready `PendingGitHubMention`
/// items for runner handover.
pub(super) fn finalize_waking_mentions(
    pass: &mut ReflectionSession<'_>,
    _lock: &ReflectionLock,
    screened: ScreenedBatch,
) -> Result<Vec<PendingGitHubMention>, WorkError> {
    let home = pass.session.home().clone();
    let now = pass.session.now;
    let mut dedupe = BatchDedupe::default();
    let mut phase2b_dedupes: Vec<DedupeReceipt> = Vec::new();
    let mut held_surfaces = screened.held_surfaces;
    let mut ready: Vec<PendingGitHubMention> = Vec::new();
    let mut ready_keys: BTreeSet<(String, &'static str, u64, String)> = BTreeSet::new();

    for item in screened.candidates {
        let candidate = item.candidate;
        let surface_id = (
            candidate.todo_id.clone(),
            candidate.surface_kind,
            candidate.target_number,
        );
        if !_mentions_db::todo_accepts_waking_mention(&home, &candidate.todo_id)? {
            held_surfaces.insert(surface_id);
            continue;
        }
        let mut all_escalated = true;
        for (flagged_key, flagged_url, flagged_author) in item.flagged_escalations {
            let persisted = _mentions_db::dedupe_exists(
                &home,
                &candidate.todo_id,
                DedupeKind::ScreeningEscalation,
                candidate.target_number,
                &flagged_key,
            )?;
            if dedupe.needs_escalation_post(
                persisted,
                &candidate.todo_id,
                candidate.target_number,
                &flagged_key,
            ) {
                let body = format_screening_escalation_notice(&flagged_url, &flagged_author);
                let dest = ReplyDestination::IssueComment {
                    target_number: candidate.target_number,
                };
                if post_project_reply(pass, &dest, &body) {
                    dedupe.mark_escalation_posted(
                        &candidate.todo_id,
                        candidate.target_number,
                        &flagged_key,
                    );
                    phase2b_dedupes.push(DedupeReceipt {
                        todo_id: candidate.todo_id.clone(),
                        kind: DedupeKind::ScreeningEscalation,
                        target_number: candidate.target_number,
                        dedupe_key: flagged_key,
                        now,
                    });
                } else {
                    all_escalated = false;
                }
            }
        }
        if !all_escalated {
            held_surfaces.insert(surface_id);
            continue;
        }
        ready_keys.insert((
            candidate.todo_id.clone(),
            candidate.surface_kind,
            candidate.target_number,
            candidate.comment_key.clone(),
        ));
        ready.push(PendingGitHubMention {
            todo_id: candidate.todo_id,
            todo_slug: candidate.todo_slug,
            target_label: candidate.target_label,
            comment_key: candidate.comment_key,
            comment_url: candidate.comment_url,
            author_login: candidate.author_login,
            writers: candidate.writers,
            owners_only: candidate.owners_only,
            comment_created_at: candidate.comment_created_at,
            stripped_body: candidate.stripped_body,
            context: item.envelope,
            thread_key: candidate.thread_key,
            target_number: candidate.target_number,
            surface_kind: candidate.surface_kind.to_owned(),
        });
    }

    _mentions_db::commit_dedupe_receipts(&home, &phase2b_dedupes)?;

    for mut surface in screened.waking_surfaces {
        let surface_id = (
            surface.todo_id.clone(),
            surface.surface_kind,
            surface.target_number,
        );
        if surface.incomplete || surface.held_back || held_surfaces.contains(&surface_id) {
            continue;
        }
        surface.pending_waking.retain(|key| {
            ready_keys.contains(&(
                surface.todo_id.clone(),
                surface.surface_kind,
                surface.target_number,
                key.clone(),
            ))
        });
        if !surface.pending_waking.is_empty() {
            pass.pending_surface_watermarks
                .push(PendingSurfaceWatermark {
                    todo_id: surface.todo_id,
                    surface_kind: surface.surface_kind.to_owned(),
                    target_number: surface.target_number,
                    validator: surface.validator,
                    pending_comment_keys: surface.pending_waking,
                });
        }
    }

    Ok(ready)
}

/// Called strictly AFTER runner commits `runtime_inputs` for waking mentions.
/// Atomically records `github_mentions_seen` (`handed_over`), advances
/// `github_mention_cursors`, and advances any waking surface watermark whose
/// waking mentions are all confirmed in one short local `state/writer.lock`
/// transaction.
pub(super) fn confirm_mention_handovers(
    pass: &mut ReflectionSession<'_>,
    confirmed: &[ConfirmedMentionHandover],
) -> Result<(), WorkError> {
    if confirmed.is_empty() {
        return Ok(());
    }
    let home = pass.session.home().clone();
    let now = pass.session.now;
    let mut handovers = Vec::with_capacity(confirmed.len());

    for handover in confirmed {
        handovers.push(HandoverConfirmation {
            todo_id: handover.todo_id.clone(),
            comment_key: handover.comment_key.clone(),
            target_number: handover.target_number,
            thread_key: handover.thread_key.clone(),
            comment_created_at: handover.comment_created_at.clone(),
            now,
        });
        for pending in &mut pass.pending_surface_watermarks {
            if pending.todo_id == handover.todo_id
                && pending.surface_kind == handover.surface_kind
                && pending.target_number == handover.target_number
            {
                pending.pending_comment_keys.remove(&handover.comment_key);
            }
        }
    }

    let mut remaining = Vec::new();
    let mut completed_surfaces = Vec::new();
    for pending in std::mem::take(&mut pass.pending_surface_watermarks) {
        if pending.pending_comment_keys.is_empty() {
            completed_surfaces.push(SurfaceUpdate {
                todo_id: pending.todo_id,
                surface_kind: pending.surface_kind,
                target_number: pending.target_number,
                validator: pending.validator,
                now,
            });
        } else {
            remaining.push(pending);
        }
    }
    pass.pending_surface_watermarks = remaining;

    _mentions_db::confirm_handovers(&home, &handovers, &completed_surfaces)
}

fn post_project_reply(
    pass: &mut ReflectionSession<'_>,
    destination: &ReplyDestination,
    body: &str,
) -> bool {
    if pass.down_reason().is_some() {
        return false;
    }
    let posted = {
        let Some(Remote::Client { gh, down: None }) = pass.remote.as_ref() else {
            return false;
        };
        match destination {
            ReplyDestination::IssueComment { target_number } => gh.post(
                &format!("/issues/{target_number}/comments"),
                &json!({ "body": body }),
            ),
            ReplyDestination::PrReviewCommentReply {
                pr_number,
                top_level_comment_id,
            } => gh.post_pr_review_comment_reply(*pr_number, *top_level_comment_id, body),
        }
    };
    match posted {
        Ok(_) => true,
        Err(err) => {
            pass.note(err);
            false
        }
    }
}

enum StandingDecision {
    Wake,
    FixedReply(NonWakingReason),
    Defer,
}

fn classify_todo_standing(
    item: &LocalItem,
    items: &[LocalItem],
    standing: &MentionStandingMap,
) -> StandingDecision {
    match item.record.status {
        TodoStatus::StructuralHolder => {
            let mut children: Vec<StructuralHolderChild> = items
                .iter()
                .filter(|other| {
                    other.record.status != TodoStatus::Removed
                        && other
                            .record
                            .group
                            .as_ref()
                            .is_some_and(|group| group.id == item.record.id)
                })
                .map(|other| StructuralHolderChild {
                    slug: other.record.slug.clone(),
                    issue_number: other.reflection.issue.map(|issue| issue.number),
                })
                .collect();
            children.sort_by(|a, b| {
                (a.issue_number.is_none(), a.issue_number, a.slug.as_str()).cmp(&(
                    b.issue_number.is_none(),
                    b.issue_number,
                    b.slug.as_str(),
                ))
            });
            return StandingDecision::FixedReply(NonWakingReason::StructuralHolder { children });
        }
        TodoStatus::Iceboxed => return StandingDecision::FixedReply(NonWakingReason::Iceboxed),
        TodoStatus::Delivered | TodoStatus::Removed => return StandingDecision::Defer,
        TodoStatus::Active => {}
    }
    if let Some(hold) = &item.record.hold {
        return StandingDecision::FixedReply(NonWakingReason::Held {
            reason: Some(hold.reason.clone()),
        });
    }
    match standing.get(&item.record.slug) {
        Some(MentionStanding::OrchestratorAvailable { .. }) => StandingDecision::Wake,
        Some(MentionStanding::WaitingOnPrerequisites(unmet)) => {
            StandingDecision::FixedReply(NonWakingReason::WaitingOnPrerequisites(unmet.clone()))
        }
        Some(MentionStanding::NotStartedYet { kind }) => {
            StandingDecision::FixedReply(NonWakingReason::AutostartWithheld { kind: *kind })
        }
        Some(MentionStanding::ScheduledTask) => {
            StandingDecision::FixedReply(NonWakingReason::ScheduledTask)
        }
        Some(MentionStanding::Finalized) => {
            StandingDecision::FixedReply(NonWakingReason::Finalized)
        }
        None => StandingDecision::Defer,
    }
}

fn fetch_surface(
    gh: &GitHub,
    surface_kind: &'static str,
    target_number: u64,
    validator: &SurfaceValidator,
) -> Result<Option<(Vec<RawSurfaceItem>, SurfaceValidator, bool)>, GitHubError> {
    let response = match surface_kind {
        "issue_comments" | "pr_issue_comments" => gh.list_issue_comments_conditional(
            target_number,
            validator.etag.as_deref(),
            validator.since_ts.as_deref(),
        )?,
        "pr_reviews" => gh.list_pr_reviews_conditional(target_number, validator.etag.as_deref())?,
        "pr_review_comments" => gh.list_pr_review_comments_conditional(
            target_number,
            validator.etag.as_deref(),
            validator.since_ts.as_deref(),
        )?,
        _ => return Ok(None),
    };
    let ConditionalList::Fresh {
        items,
        etag,
        incomplete,
        ..
    } = response
    else {
        return Ok(None);
    };
    let mut parsed = Vec::new();
    let mut max_updated: Option<String> = validator.since_ts.clone();
    for item in &items {
        if let Some(raw) = decode_surface_item(surface_kind, target_number, item) {
            if surface_kind != "pr_reviews"
                && max_updated
                    .as_deref()
                    .is_none_or(|prev| raw.updated_at.as_str() > prev)
            {
                max_updated = Some(raw.updated_at.clone());
            }
            parsed.push(raw);
        }
    }
    let next_validator = SurfaceValidator {
        etag,
        since_ts: if surface_kind == "pr_reviews" {
            None
        } else {
            max_updated
        },
    };
    Ok(Some((parsed, next_validator, incomplete)))
}

fn decode_surface_item(
    surface_kind: &'static str,
    target_number: u64,
    value: &Value,
) -> Option<RawSurfaceItem> {
    let id = value["id"].as_u64()?;
    let node_id = value["node_id"]
        .as_str()
        .filter(|s| !s.is_empty())?
        .to_owned();
    let html_url = value["html_url"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| value["url"].as_str())?
        .to_owned();
    let author_login = value["user"]["login"]
        .as_str()
        .filter(|s| !s.is_empty())?
        .to_owned();
    let body = value["body"].as_str().unwrap_or_default().to_owned();
    let created_at = value["created_at"]
        .as_str()
        .or_else(|| value["submitted_at"].as_str())
        .unwrap_or_default()
        .to_owned();
    let updated_at = value["updated_at"]
        .as_str()
        .or_else(|| value["submitted_at"].as_str())
        .unwrap_or(&created_at)
        .to_owned();
    match surface_kind {
        "issue_comments" => Some(RawSurfaceItem {
            key: CommentKey::IssueComment(id),
            target_label: format!("issue #{target_number}"),
            thread_key: format!("issue:{target_number}"),
            thread_ref: ThreadRef::Issue(target_number),
            top_level_comment_id: None,
            node_id,
            html_url,
            body,
            author_login,
            created_at,
            updated_at,
        }),
        "pr_issue_comments" => Some(RawSurfaceItem {
            key: CommentKey::IssueComment(id),
            target_label: format!("PR #{target_number}"),
            thread_key: format!("pr:{target_number}"),
            thread_ref: ThreadRef::PullConversation(target_number),
            top_level_comment_id: None,
            node_id,
            html_url,
            body,
            author_login,
            created_at,
            updated_at,
        }),
        "pr_reviews" => Some(RawSurfaceItem {
            key: CommentKey::PrReview(id),
            target_label: format!("PR #{target_number} review"),
            thread_key: format!("pr:{target_number}"),
            thread_ref: ThreadRef::PullConversation(target_number),
            top_level_comment_id: None,
            node_id,
            html_url,
            body,
            author_login,
            created_at,
            updated_at,
        }),
        "pr_review_comments" => {
            let top_level = value["in_reply_to_id"].as_u64().unwrap_or(id);
            Some(RawSurfaceItem {
                key: CommentKey::PrReviewComment(id),
                target_label: format!("PR #{target_number} review thread"),
                thread_key: format!("pr-thread:{target_number}:{top_level}"),
                thread_ref: ThreadRef::PullReviewThread {
                    pr_number: target_number,
                    top_level_comment_id: top_level,
                },
                top_level_comment_id: Some(top_level),
                node_id,
                html_url,
                body,
                author_login,
                created_at,
                updated_at,
            })
        }
        _ => None,
    }
}

fn ensure_roles(
    gh: &GitHub,
    writers: &[CommentWriter],
    cache: &mut BTreeMap<String, CollaboratorRole>,
) -> Result<(), GitHubError> {
    for writer in writers {
        if writer.is_bot {
            continue;
        }
        let lower = writer.login.to_ascii_lowercase();
        if cache.contains_key(&lower) {
            continue;
        }
        let role = gh.collaborator_role(&writer.login)?;
        cache.insert(lower, role);
    }
    Ok(())
}

fn assemble_thread_context(
    gh: &GitHub,
    trigger: &RawSurfaceItem,
    cursor: Option<&ThreadCursor>,
    configured_app_logins: &[String],
    role_cache: &mut BTreeMap<String, CollaboratorRole>,
) -> Result<SelectedContextWindow, GitHubError> {
    let raw_thread = gh.fetch_thread_comments(&trigger.thread_ref)?;
    let trigger_key = trigger.key.to_string();
    let trigger_present = raw_thread.iter().any(|(k, _)| *k == trigger.key);
    let mut chronological: Vec<RawContextComment> = Vec::with_capacity(raw_thread.len());

    for (key, entry) in &raw_thread {
        let comment_key = key.to_string();
        let created_at = entry_timestamp(entry).to_owned();

        // Stop at the triggering sentinel; never fetch writers for entries
        // posted after the triggering comment or native review.
        if comment_key == trigger_key {
            chronological.push(RawContextComment {
                comment_key,
                comment_url: String::new(),
                author_login: String::new(),
                is_instrukt: false,
                created_at,
                raw_body: String::new(),
                trust: ContextTrust::Direct,
            });
            break;
        }
        if !trigger_present
            && !trigger.created_at.is_empty()
            && compare_entry_timestamps(&created_at, &trigger.created_at).is_ge()
        {
            continue;
        }
        let raw_body = entry["body"].as_str().unwrap_or_default().to_owned();
        if matches!(key, CommentKey::PrReview(_)) && raw_body.trim().is_empty() {
            continue;
        }
        let Some(author_login) = entry["user"]["login"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let is_instrukt = configured_app_logins
            .iter()
            .any(|login| login.eq_ignore_ascii_case(author_login));
        let html_url = entry["html_url"]
            .as_str()
            .or_else(|| entry["url"].as_str())
            .unwrap_or_default()
            .to_owned();

        let trust = if let Some(node_id) = entry["node_id"].as_str().filter(|s| !s.is_empty()) {
            match gh.fetch_comment_writers(node_id) {
                Ok(writers) => {
                    ensure_roles(gh, &writers, role_cache)?;
                    classify_context_trust(&writers, role_cache, configured_app_logins)
                }
                Err(GitHubError::IncompleteOrDeletedEditor { .. }) => ContextTrust::Outside,
                Err(err) => return Err(err),
            }
        } else {
            ContextTrust::Outside
        };

        chronological.push(RawContextComment {
            comment_key,
            comment_url: html_url,
            author_login: author_login.to_owned(),
            is_instrukt,
            created_at,
            raw_body,
            trust,
        });
    }

    Ok(select_context_window(
        chronological,
        cursor,
        &trigger_key,
        &trigger.created_at,
    ))
}

enum ScreenWindowResult {
    Held,
    Ready {
        envelope: Option<GitHubContextEnvelope>,
        flagged_escalations: Vec<(String, String, String)>,
    },
}

fn screen_context_window(
    admission: &LlmAdmission,
    gate: &instrukt_outside::Gate,
    window: &SelectedContextWindow,
    todo_slug: &TodoSlug,
) -> ScreenWindowResult {
    let mut entries = Vec::with_capacity(window.comments.len());
    let mut flagged_escalations = Vec::new();

    for comment in &window.comments {
        match comment.trust {
            ContextTrust::Direct => {
                entries.push(GitHubContextEntry::Comment {
                    comment_key: comment.comment_key.clone(),
                    comment_url: comment.comment_url.clone(),
                    speaker: comment.author_login.clone(),
                    is_instrukt: comment.is_instrukt,
                    created_at: comment.created_at.clone(),
                    body: comment.stripped_body.clone(),
                });
            }
            ContextTrust::Outside => {
                match is_safe(
                    admission,
                    &comment.stripped_body,
                    gate,
                    CallerWait::Within(Duration::ZERO),
                    &|| false,
                ) {
                    Ok(SafeOutcome::Safe) => {
                        entries.push(GitHubContextEntry::Comment {
                            comment_key: comment.comment_key.clone(),
                            comment_url: comment.comment_url.clone(),
                            speaker: comment.author_login.clone(),
                            is_instrukt: comment.is_instrukt,
                            created_at: comment.created_at.clone(),
                            body: comment.stripped_body.clone(),
                        });
                    }
                    Ok(SafeOutcome::Unsafe { cause, .. }) => {
                        tracing::info!(
                            event = "github_mention_context_comment_withheld",
                            todo = %todo_slug,
                            comment_key = %comment.comment_key,
                            cause = ?cause,
                            "withholding flagged outside comment from agent context"
                        );
                        entries.push(GitHubContextEntry::Withheld {
                            comment_key: comment.comment_key.clone(),
                            comment_url: comment.comment_url.clone(),
                            author_login: comment.author_login.clone(),
                        });
                        flagged_escalations.push((
                            comment.comment_key.clone(),
                            comment.comment_url.clone(),
                            comment.author_login.clone(),
                        ));
                    }
                    Ok(SafeOutcome::Waiting(wait)) => {
                        tracing::debug!(
                            event = "github_mention_screening_waiting",
                            todo = %todo_slug,
                            comment_key = %comment.comment_key,
                            reason = ?wait.reason(),
                            "holding GitHub mention while screening endpoint cools down"
                        );
                        return ScreenWindowResult::Held;
                    }
                    Ok(SafeOutcome::Refused(refusal)) => {
                        tracing::warn!(
                            event = "github_mention_screening_held",
                            todo = %todo_slug,
                            comment_key = %comment.comment_key,
                            refusal = %refusal,
                            "holding GitHub mention closed: screening refused entry"
                        );
                        return ScreenWindowResult::Held;
                    }
                    Ok(SafeOutcome::Stopped) => {
                        return ScreenWindowResult::Held;
                    }
                    Err(defect) => {
                        tracing::warn!(
                            event = "github_mention_screening_held",
                            todo = %todo_slug,
                            comment_key = %comment.comment_key,
                            error = %defect,
                            "holding GitHub mention closed: screening call defect"
                        );
                        return ScreenWindowResult::Held;
                    }
                }
            }
        }
    }

    let envelope = if entries.is_empty() && window.omitted_count == 0 {
        None
    } else {
        Some(GitHubContextEnvelope {
            omitted_count: window.omitted_count,
            entries,
        })
    };
    ScreenWindowResult::Ready {
        envelope,
        flagged_escalations,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_dedupe_suppresses_same_tick_repeat_refusals_and_escalations_per_target() {
        let mut dedupe = BatchDedupe::default();

        // Two mentions from the same non-collaborator (different case) on issue #1 in one tick:
        // only the first posts; PR #2 still receives its own refusal (F2-1).
        assert!(dedupe.needs_collaborators_only_post(false, "t1", 1, "Outsider"));
        dedupe.mark_collaborators_only_posted("t1", 1, "Outsider");
        assert!(!dedupe.needs_collaborators_only_post(false, "t1", 1, "outsider"));
        assert!(dedupe.needs_collaborators_only_post(false, "t1", 2, "outsider"));
        assert!(!dedupe.needs_collaborators_only_post(true, "t1", 2, "outsider"));

        // Two collaborator mentions flagging the same outside comment in one tick:
        // only the first posts an escalation notice.
        assert!(dedupe.needs_escalation_post(false, "t1", 1, "issue-comment:55"));
        dedupe.mark_escalation_posted("t1", 1, "issue-comment:55");
        assert!(!dedupe.needs_escalation_post(false, "t1", 1, "issue-comment:55"));
        assert!(dedupe.needs_escalation_post(false, "t1", 1, "issue-comment:56"));
        assert!(!dedupe.needs_escalation_post(true, "t1", 1, "issue-comment:56"));
    }
}
