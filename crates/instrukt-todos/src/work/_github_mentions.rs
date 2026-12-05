//! Lock-free 3-phase GitHub mention observation, context assembly, stateless
//! safety screening, and `EffectIntentStore`-backed bounded project-App writes
//! (`project/instrukt/spec/feature/work/github-record`).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use instrukt_core::config::{LlmAdmission, inspect_global_screening};
use instrukt_core::home::Home;
use instrukt_core::ids::TodoSlug;
use instrukt_outside::CallerWait;
use instrukt_runner::effect_intent::{
    BeginOutcome, DEFAULT_HISTORY_RETENTION, DEFAULT_PRUNE_BATCH, EffectIntentStore, EffectKey,
    NewEffectIntent, Settlement,
};
use instrukt_runner::interfaces::{
    ConfirmedMentionHandover, GitHubContextEntry, GitHubContextEnvelope, MentionStanding,
    MentionStandingMap, PendingGitHubMention,
};
use instrukt_screening::{SafeOutcome, is_safe};
use jiff::Timestamp;
use serde_json::{Value, json};

use super::_error::WorkError;
use super::_github::{GitHub, GitHubError};
use super::_github_surfaces::{
    CollaboratorRole, CommentKey, CommentWriter, ConditionalList, ThreadRef,
    compare_entry_timestamps, entry_timestamp,
};
use super::_mentions::{
    ContextTrust, NonWakingReason, RawContextComment, SelectedContextWindow, StructuralHolderChild,
    WriterClass, classify_context_trust, classify_writers, collaborators_only_marker,
    fixed_reply_marker, format_collaborators_only_reply, format_non_waking_reply,
    format_screening_escalation_notice, mentions_handle, screening_escalation_marker,
    select_context_window, strip_html_comments,
};
use super::_mentions_store::{
    MentionOutcome, MentionsStore, SeenReceipt, SurfaceKey, SurfaceValidator,
};
use super::_reflection_session::{ReflectionSession, Remote};
use super::_store::LocalItem;
use crate::evidence::TodoStatus;

const EFFECT_SYSTEM: &str = "github";
const KIND_FIXED_REPLY: &str = "work.github_mention_fixed_reply";
const KIND_COLLABORATORS_ONLY: &str = "work.github_collaborators_only_refusal";
const KIND_SCREENING_ESCALATION: &str = "work.github_screening_escalation";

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

struct BoundedProjectWrite {
    key: EffectKey,
    scope_key: String,
    reconciliation_marker: String,
    target_surface: String,
    body: String,
    destination: ReplyDestination,
}

enum CandidateAction {
    Wake { context: SelectedContextWindow },
    FixedReply { reason: NonWakingReason },
    CollaboratorsOnly,
    IgnoredBot,
}

struct CollectedCandidate {
    todo_id: String,
    todo_slug: TodoSlug,
    target_label: String,
    surface_kind: &'static str,
    target_number: u64,
    thread_key: String,
    top_level_comment_id: Option<u64>,
    comment_key: String,
    comment_url: String,
    author_login: String,
    writers: Vec<String>,
    owners_only: bool,
    comment_created_at: String,
    stripped_body: String,
    action: CandidateAction,
}

pub(super) struct Phase1Batch {
    candidates: Vec<CollectedCandidate>,
    surfaces: Vec<SurfaceSnapshot>,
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

/// Phase 1: collects unseen mention candidates, verifies writers and
/// collaborator roles, classifies standing, and fetches on-demand thread
/// context. Caller drops `reflection.lock` immediately after this returns so
/// Phase 2 runs with zero locks held.
pub(super) fn collect_mention_candidates(
    pass: &mut ReflectionSession<'_>,
    live_indices: &[usize],
    standing: &MentionStandingMap,
) -> Result<Phase1Batch, WorkError> {
    let mut batch = Phase1Batch {
        candidates: Vec::new(),
        surfaces: Vec::new(),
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
    let mentions_store = MentionsStore::new(pass.session.home().clone());
    let project = pass.session.project.slug.as_str().to_owned();
    let mut role_cache: BTreeMap<String, CollaboratorRole> = BTreeMap::new();

    for &index in live_indices {
        if pass.down_reason().is_some() {
            break;
        }
        if pass.session.uncommitted(index) {
            continue;
        }
        let item = pass.session.items[index].clone();
        let todo_id = item.record.id.as_str().to_owned();
        if pass
            .session
            .store
            .withdrawal_intent(&item.record.id)?
            .is_some()
        {
            continue;
        }
        let Some(issue) = item.reflection.issue else {
            continue;
        };
        let seen_keys = mentions_store.all_seen_keys(&project, &todo_id)?;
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
            let surface_key = SurfaceKey {
                project: &project,
                todo_id: &todo_id,
                surface_kind,
                target_number,
            };
            let current_validator = mentions_store
                .surface_validator(surface_key)?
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
                if seen_keys.contains(&comment_key) {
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
                let Some(Remote::Client { gh, down: None }) = pass.remote.as_ref() else {
                    snapshot.held_back = true;
                    break;
                };
                let writers = match gh.fetch_comment_writers(&raw.node_id) {
                    Ok(writers) => writers,
                    Err(GitHubError::IncompleteOrDeletedEditor { .. }) => Vec::new(),
                    Err(err) => {
                        pass.note(err);
                        snapshot.held_back = true;
                        break;
                    }
                };
                if let Err(err) = ensure_roles(gh, &writers, &mut role_cache) {
                    pass.note(err);
                    snapshot.held_back = true;
                    break;
                }
                let class = classify_writers(&writers, &role_cache, &configured_approvers);
                let (action, owners_only) = match class {
                    WriterClass::Bot => (CandidateAction::IgnoredBot, false),
                    WriterClass::NonCollaborator => (CandidateAction::CollaboratorsOnly, false),
                    WriterClass::TrustedCollaborator { owners_only } => {
                        match classify_todo_standing(&item, &pass.session.items, standing) {
                            StandingDecision::Wake => {
                                let cursor = mentions_store.thread_cursor(
                                    &project,
                                    &todo_id,
                                    &raw.thread_key,
                                )?;
                                match assemble_thread_context(
                                    gh,
                                    &raw,
                                    cursor.as_ref(),
                                    &configured_app_logins,
                                    &mut role_cache,
                                ) {
                                    Ok(context) => (CandidateAction::Wake { context }, owners_only),
                                    Err(err) => {
                                        pass.note(err);
                                        snapshot.held_back = true;
                                        break;
                                    }
                                }
                            }
                            StandingDecision::FixedReply(reason) => {
                                (CandidateAction::FixedReply { reason }, owners_only)
                            }
                            StandingDecision::Defer => {
                                snapshot.held_back = true;
                                continue;
                            }
                        }
                    }
                };
                let writer_logins: Vec<String> = if writers.is_empty() {
                    vec![raw.author_login.clone()]
                } else {
                    writers.iter().map(|w| w.login.clone()).collect()
                };
                batch.candidates.push(CollectedCandidate {
                    todo_id: todo_id.clone(),
                    todo_slug: item.record.slug.clone(),
                    target_label: raw.target_label,
                    surface_kind,
                    target_number,
                    thread_key: raw.thread_key,
                    top_level_comment_id: raw.top_level_comment_id,
                    comment_key,
                    comment_url: raw.html_url,
                    author_login: raw.author_login,
                    writers: writer_logins,
                    owners_only,
                    comment_created_at: raw.created_at,
                    stripped_body,
                    action,
                });
            }
            batch.surfaces.push(snapshot);
        }
    }

    Ok(batch)
}

/// Phase 2 (zero locks held across network/LLM I/O): runs stateless safety
/// screening on `Outside` context comments, executes `EffectIntentStore`
/// bounded project-App writes (fixed replies, collaborators-only refusals,
/// escalation notices), advances watermarks for surfaces with zero pending
/// waking mentions, and returns ready `PendingGitHubMention` items.
pub(super) fn process_mention_candidates(
    pass: &mut ReflectionSession<'_>,
    mut batch: Phase1Batch,
) -> Result<Vec<PendingGitHubMention>, WorkError> {
    if batch.candidates.is_empty() && batch.surfaces.is_empty() {
        return Ok(Vec::new());
    }
    let home = pass.session.home().clone();
    let project = pass.session.project.slug.as_str().to_owned();
    let repository = pass.repository().to_owned();
    let now = pass.session.now;
    let mentions_store = MentionsStore::new(home.clone());
    let screening_gate = pass.session.work.screening_gate.clone();
    let screening_admission = inspect_global_screening(&home)?;
    let project_app_login = match pass.remote.as_ref() {
        Some(Remote::Client { gh, down: None }) => gh.bot().ok().map(|b| b.login),
        _ => None,
    };

    let mut ready: Vec<PendingGitHubMention> = Vec::new();
    let mut held_surfaces: BTreeSet<(String, &'static str, u64)> = BTreeSet::new();

    for candidate in batch.candidates {
        let surface_id = (
            candidate.todo_id.clone(),
            candidate.surface_kind,
            candidate.target_number,
        );
        match candidate.action {
            CandidateAction::IgnoredBot => {
                mentions_store.record_seen_outcome(
                    SeenReceipt {
                        project: &project,
                        todo_id: &candidate.todo_id,
                        comment_key: &candidate.comment_key,
                        target_number: candidate.target_number,
                        thread_key: &candidate.thread_key,
                        comment_created_at: &candidate.comment_created_at,
                        now,
                    },
                    MentionOutcome::IgnoredBot,
                )?;
            }
            CandidateAction::CollaboratorsOnly => {
                let write = build_collaborators_only_write(
                    &repository,
                    &project,
                    &candidate.todo_id,
                    candidate.target_number,
                    &candidate.author_login,
                )?;
                let posted = execute_bounded_project_write(
                    pass,
                    &home,
                    &write,
                    project_app_login.as_deref(),
                    now,
                )?;
                if posted {
                    mentions_store.record_seen_outcome(
                        SeenReceipt {
                            project: &project,
                            todo_id: &candidate.todo_id,
                            comment_key: &candidate.comment_key,
                            target_number: candidate.target_number,
                            thread_key: &candidate.thread_key,
                            comment_created_at: &candidate.comment_created_at,
                            now,
                        },
                        MentionOutcome::CollaboratorsOnly,
                    )?;
                } else {
                    held_surfaces.insert(surface_id);
                }
            }
            CandidateAction::FixedReply { reason } => {
                let write = build_fixed_reply_write(FixedReplyTarget {
                    repository: &repository,
                    project: &project,
                    todo_id: &candidate.todo_id,
                    todo_slug: &candidate.todo_slug,
                    comment_key: &candidate.comment_key,
                    target_number: candidate.target_number,
                    top_level_comment_id: candidate.top_level_comment_id,
                    reason: &reason,
                })?;
                let posted = execute_bounded_project_write(
                    pass,
                    &home,
                    &write,
                    project_app_login.as_deref(),
                    now,
                )?;
                if posted {
                    mentions_store.record_seen_outcome(
                        SeenReceipt {
                            project: &project,
                            todo_id: &candidate.todo_id,
                            comment_key: &candidate.comment_key,
                            target_number: candidate.target_number,
                            thread_key: &candidate.thread_key,
                            comment_created_at: &candidate.comment_created_at,
                            now,
                        },
                        MentionOutcome::FixedReply,
                    )?;
                } else {
                    held_surfaces.insert(surface_id);
                }
            }
            CandidateAction::Wake { context } => {
                match screen_context_window(
                    &screening_admission,
                    &screening_gate,
                    &context,
                    &candidate.todo_slug,
                ) {
                    ScreenWindowResult::Held => {
                        held_surfaces.insert(surface_id);
                    }
                    ScreenWindowResult::Ready {
                        envelope,
                        flagged_escalations,
                    } => {
                        let mut all_escalated = true;
                        for (flagged_key, flagged_url, flagged_author) in flagged_escalations {
                            let write = build_escalation_write(EscalationTarget {
                                repository: &repository,
                                project: &project,
                                todo_id: &candidate.todo_id,
                                target_number: candidate.target_number,
                                flagged_comment_key: &flagged_key,
                                flagged_comment_url: &flagged_url,
                                flagged_author_login: &flagged_author,
                            })?;
                            if !execute_bounded_project_write(
                                pass,
                                &home,
                                &write,
                                project_app_login.as_deref(),
                                now,
                            )? {
                                all_escalated = false;
                            }
                        }
                        if !all_escalated {
                            held_surfaces.insert(surface_id);
                            continue;
                        }
                        if let Some(surface) = batch.surfaces.iter_mut().find(|s| {
                            s.todo_id == candidate.todo_id
                                && s.surface_kind == candidate.surface_kind
                                && s.target_number == candidate.target_number
                        }) {
                            surface.pending_waking.insert(candidate.comment_key.clone());
                        }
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
                            context: envelope,
                            thread_key: candidate.thread_key,
                            target_number: candidate.target_number,
                            surface_kind: candidate.surface_kind.to_owned(),
                        });
                    }
                }
            }
        }
    }

    for surface in batch.surfaces {
        let surface_id = (
            surface.todo_id.clone(),
            surface.surface_kind,
            surface.target_number,
        );
        if surface.incomplete || surface.held_back || held_surfaces.contains(&surface_id) {
            continue;
        }
        if surface.pending_waking.is_empty() {
            mentions_store.update_surface_validator(
                SurfaceKey {
                    project: &project,
                    todo_id: &surface.todo_id,
                    surface_kind: surface.surface_kind,
                    target_number: surface.target_number,
                },
                &surface.validator,
                now,
            )?;
        } else {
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

/// Phase 3: called strictly AFTER runner commits `runtime_inputs` for handed-over
/// mentions (`F2-2`). Records `github_mentions_seen` (`handed_over`), advances
/// `github_mention_cursors`, and advances any surface watermark whose waking
/// mentions are all confirmed.
pub(super) fn confirm_mention_handovers(
    pass: &mut ReflectionSession<'_>,
    confirmed: &[ConfirmedMentionHandover],
) -> Result<(), WorkError> {
    if confirmed.is_empty() {
        return Ok(());
    }
    let home = pass.session.home().clone();
    let project = pass.session.project.slug.as_str().to_owned();
    let now = pass.session.now;
    let mentions_store = MentionsStore::new(home);

    for handover in confirmed {
        mentions_store.record_handed_over_and_cursor(SeenReceipt {
            project: &project,
            todo_id: &handover.todo_id,
            comment_key: &handover.comment_key,
            target_number: handover.target_number,
            thread_key: &handover.thread_key,
            comment_created_at: &handover.comment_created_at,
            now,
        })?;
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
    for pending in std::mem::take(&mut pass.pending_surface_watermarks) {
        if pending.pending_comment_keys.is_empty() {
            mentions_store.update_surface_validator(
                SurfaceKey {
                    project: &project,
                    todo_id: &pending.todo_id,
                    surface_kind: &pending.surface_kind,
                    target_number: pending.target_number,
                },
                &pending.validator,
                now,
            )?;
        } else {
            remaining.push(pending);
        }
    }
    pass.pending_surface_watermarks = remaining;
    Ok(())
}

/// Idempotent split-store cleanup executed outside `writer.lock` when a todo
/// reaches `delivered` or is withdrawn/purged (`F2-2`).
pub(super) fn cleanup_retired_todo(home: &Home, project: &str, todo_id: &str, now: Timestamp) {
    let scope_key = format!("{project}:{todo_id}");
    if home.effect_intents_db_file().exists() {
        match EffectIntentStore::open(home) {
            Ok(mut store) => {
                if let Err(err) = store.retire_scope(EFFECT_SYSTEM, &scope_key, now) {
                    tracing::warn!(
                        event = "effect_intent_retire_scope_failed",
                        scope_key = %scope_key,
                        error = %err,
                        "failed to retire external-effect intents for retired todo"
                    );
                }
                if let Ok(cutoff) = now.checked_sub(DEFAULT_HISTORY_RETENTION) {
                    let _ = store.prune_history(cutoff, DEFAULT_PRUNE_BATCH);
                }
            }
            Err(err) => {
                tracing::warn!(
                    event = "effect_intent_store_open_failed",
                    scope_key = %scope_key,
                    error = %err,
                    "failed to open effect-intents store during todo cleanup"
                );
            }
        }
    }
    if let Err(err) = MentionsStore::new(home.clone()).prune_todo(project, todo_id) {
        tracing::warn!(
            event = "github_mentions_prune_failed",
            project,
            todo_id,
            error = %err,
            "failed to prune github-mentions store for retired todo"
        );
    }
}

/// Clears cached surface `ETag`s in `state/github-mentions.db` outside
/// `writer.lock` when a withdrawal intent is abandoned or a todo is reactivated
/// (`F2-2`).
pub(super) fn clear_mention_etags(home: &Home, project: &str, todo_id: &str, now: Timestamp) {
    if let Err(err) = MentionsStore::new(home.clone()).clear_surface_etags(project, todo_id, now) {
        tracing::warn!(
            event = "github_mentions_clear_etags_failed",
            project,
            todo_id,
            error = %err,
            "failed to clear cached github-mentions surface ETags"
        );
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
    cursor: Option<&super::_mentions_store::ThreadCursor>,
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

struct EscalationTarget<'a> {
    repository: &'a str,
    project: &'a str,
    todo_id: &'a str,
    target_number: u64,
    flagged_comment_key: &'a str,
    flagged_comment_url: &'a str,
    flagged_author_login: &'a str,
}

struct FixedReplyTarget<'a> {
    repository: &'a str,
    project: &'a str,
    todo_id: &'a str,
    todo_slug: &'a TodoSlug,
    comment_key: &'a str,
    target_number: u64,
    top_level_comment_id: Option<u64>,
    reason: &'a NonWakingReason,
}

fn effect_err(err: instrukt_runner::effect_intent::EffectIntentError) -> WorkError {
    WorkError::refused(format!("external-effect intent store failed: {err}"))
}

fn build_collaborators_only_write(
    repository: &str,
    project: &str,
    todo_id: &str,
    target_number: u64,
    author_login: &str,
) -> Result<BoundedProjectWrite, WorkError> {
    let target = format!("{repository}#{target_number}");
    let idempotency_key = author_login.to_ascii_lowercase();
    let key = EffectKey::new(
        EFFECT_SYSTEM,
        &target,
        KIND_COLLABORATORS_ONLY,
        &idempotency_key,
    )
    .map_err(effect_err)?;
    Ok(BoundedProjectWrite {
        key,
        scope_key: format!("{project}:{todo_id}"),
        reconciliation_marker: collaborators_only_marker(author_login),
        target_surface: format!("issue-comments:{repository}#{target_number}"),
        body: format_collaborators_only_reply(author_login),
        destination: ReplyDestination::IssueComment { target_number },
    })
}

fn build_fixed_reply_write(target: FixedReplyTarget<'_>) -> Result<BoundedProjectWrite, WorkError> {
    let effect_target = format!("{}#{}", target.repository, target.target_number);
    let key = EffectKey::new(
        EFFECT_SYSTEM,
        &effect_target,
        KIND_FIXED_REPLY,
        target.comment_key,
    )
    .map_err(effect_err)?;
    let (target_surface, destination) = match target.top_level_comment_id {
        Some(top_level_comment_id) => (
            format!(
                "pr-review-thread:{}#{}:{top_level_comment_id}",
                target.repository, target.target_number
            ),
            ReplyDestination::PrReviewCommentReply {
                pr_number: target.target_number,
                top_level_comment_id,
            },
        ),
        None => (
            format!(
                "issue-comments:{}#{}",
                target.repository, target.target_number
            ),
            ReplyDestination::IssueComment {
                target_number: target.target_number,
            },
        ),
    };
    Ok(BoundedProjectWrite {
        key,
        scope_key: format!("{}:{}", target.project, target.todo_id),
        reconciliation_marker: fixed_reply_marker(target.comment_key),
        target_surface,
        body: format_non_waking_reply(target.todo_slug, target.comment_key, target.reason),
        destination,
    })
}

fn build_escalation_write(target: EscalationTarget<'_>) -> Result<BoundedProjectWrite, WorkError> {
    let effect_target = format!("{}#{}", target.repository, target.target_number);
    let key = EffectKey::new(
        EFFECT_SYSTEM,
        &effect_target,
        KIND_SCREENING_ESCALATION,
        target.flagged_comment_key,
    )
    .map_err(effect_err)?;
    Ok(BoundedProjectWrite {
        key,
        scope_key: format!("{}:{}", target.project, target.todo_id),
        reconciliation_marker: screening_escalation_marker(target.flagged_comment_key),
        target_surface: format!(
            "issue-comments:{}#{}",
            target.repository, target.target_number
        ),
        body: format_screening_escalation_notice(
            target.flagged_comment_key,
            target.flagged_comment_url,
            target.flagged_author_login,
        ),
        destination: ReplyDestination::IssueComment {
            target_number: target.target_number,
        },
    })
}

/// Executes one bounded project-App write through `EffectIntentStore` without
/// ever holding `effect-intents.lock` across GitHub I/O. Returns `Ok(true)`
/// when the effect is settled (already settled, reconciled, or freshly posted),
/// `Ok(false)` when a transient GitHub failure left the intent pending for the
/// next tick.
fn execute_bounded_project_write(
    pass: &mut ReflectionSession<'_>,
    home: &Home,
    write: &BoundedProjectWrite,
    project_app_login: Option<&str>,
    now: Timestamp,
) -> Result<bool, WorkError> {
    let intent = NewEffectIntent::new(
        write.key.clone(),
        &write.reconciliation_marker,
        &write.target_surface,
    )
    .map_err(effect_err)?
    .with_scope_key(&write.scope_key)
    .map_err(effect_err)?;

    let outcome = {
        let mut store = EffectIntentStore::open(home).map_err(effect_err)?;
        store.begin(&intent, now).map_err(effect_err)?
    };

    match outcome {
        BeginOutcome::AlreadySettled(_) => Ok(true),
        BeginOutcome::AlreadyPending(pending) => {
            if pass.down_reason().is_some() {
                return Ok(false);
            }
            let Some(app_login) = project_app_login else {
                return Ok(false);
            };
            let existing_id = {
                let Some(Remote::Client { gh, down: None }) = pass.remote.as_ref() else {
                    return Ok(false);
                };
                reconcile_on_surface(
                    gh,
                    &write.destination,
                    app_login,
                    &pending.reconciliation_marker,
                )
            };
            match existing_id {
                Ok(Some(external_id)) => {
                    let mut store = EffectIntentStore::open(home).map_err(effect_err)?;
                    let settlement =
                        Settlement::reconciled(Some(&external_id), None).map_err(effect_err)?;
                    store
                        .settle(&write.key, &settlement, now)
                        .map_err(effect_err)?;
                    Ok(true)
                }
                Ok(None) => {
                    {
                        let mut store = EffectIntentStore::open(home).map_err(effect_err)?;
                        store.record_retry(&write.key, now).map_err(effect_err)?;
                    }
                    post_and_settle(pass, home, write, now)
                }
                Err(err) => {
                    let summary = err.to_string();
                    pass.note(err);
                    let mut store = EffectIntentStore::open(home).map_err(effect_err)?;
                    let _ = store.record_failure(&write.key, &summary, now);
                    Ok(false)
                }
            }
        }
        BeginOutcome::Recorded(_) => post_and_settle(pass, home, write, now),
    }
}

fn post_and_settle(
    pass: &mut ReflectionSession<'_>,
    home: &Home,
    write: &BoundedProjectWrite,
    now: Timestamp,
) -> Result<bool, WorkError> {
    if pass.down_reason().is_some() {
        return Ok(false);
    }
    let posted = {
        let Some(Remote::Client { gh, down: None }) = pass.remote.as_ref() else {
            return Ok(false);
        };
        match &write.destination {
            ReplyDestination::IssueComment { target_number } => gh.post(
                &format!("/issues/{target_number}/comments"),
                &json!({ "body": write.body }),
            ),
            ReplyDestination::PrReviewCommentReply {
                pr_number,
                top_level_comment_id,
            } => gh.post_pr_review_comment_reply(*pr_number, *top_level_comment_id, &write.body),
        }
    };
    match posted {
        Ok(value) => {
            let external_id = value["id"].as_u64().map(|id| id.to_string());
            let mut store = EffectIntentStore::open(home).map_err(effect_err)?;
            let settlement =
                Settlement::direct(external_id.as_deref(), None).map_err(effect_err)?;
            store
                .settle(&write.key, &settlement, now)
                .map_err(effect_err)?;
            Ok(true)
        }
        Err(err) => {
            let summary = err.to_string();
            pass.note(err);
            let mut store = EffectIntentStore::open(home).map_err(effect_err)?;
            let _ = store.record_failure(&write.key, &summary, now);
            Ok(false)
        }
    }
}

fn reconcile_on_surface(
    gh: &GitHub,
    destination: &ReplyDestination,
    project_app_login: &str,
    marker: &str,
) -> Result<Option<String>, GitHubError> {
    let comments = match destination {
        ReplyDestination::IssueComment { target_number } => {
            gh.list(&format!("/issues/{target_number}/comments"))?
        }
        ReplyDestination::PrReviewCommentReply {
            pr_number,
            top_level_comment_id,
        } => {
            let all = gh.list(&format!("/pulls/{pr_number}/comments"))?;
            all.into_iter()
                .filter(|c| c["in_reply_to_id"].as_u64() == Some(*top_level_comment_id))
                .collect()
        }
    };
    for comment in comments {
        let author_matches = comment["user"]["login"]
            .as_str()
            .is_some_and(|login| login.eq_ignore_ascii_case(project_app_login));
        let marker_matches = comment["body"]
            .as_str()
            .is_some_and(|body| body.contains(marker));
        if author_matches && marker_matches {
            let id = comment["id"]
                .as_u64()
                .map(|id| id.to_string())
                .unwrap_or_else(|| "reconciled".to_owned());
            return Ok(Some(id));
        }
    }
    Ok(None)
}
