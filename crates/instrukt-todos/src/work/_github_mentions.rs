//! Lock-free 3-phase GitHub mention observation, context assembly, stateless
//! safety screening, direct `octocrab` project-App writes, monotonic cursor
//! progression in `github_mention_cursors`, and conditional ETag management
//! through Runner's published `RequestValidators` contract
//! (`project/instrukt/spec/feature/work/github-record`).

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use instrukt_core::config::{LlmAdmission, LlmEndpoints, inspect_global_screening};
use instrukt_core::github::Bot;
use instrukt_core::home::Home;
use instrukt_core::ids::TodoSlug;
use instrukt_outside::CallerWait;
use instrukt_runner::github_mention::is_mention_already_enqueued;
use instrukt_runner::interfaces::{
    ConfirmedMentionHandover, GitHubContextEntry, GitHubContextEnvelope, HandoverDisposition,
    MentionStanding, MentionStandingMap, PendingGitHubMention,
};
use instrukt_runner::state::StateError;
use instrukt_screening::{SafeOutcome, is_safe_metered};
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
    self, CursorAdvance, MentionCursor, ValidatorOp, compare_cursor_tuple, mention_surface_prefix,
    mention_validator_key, surface_scope_key, thread_scope_key,
};
use super::_reflection_session::{ReflectionSession, Remote};
use super::_store::{LocalItem, ReflectionLock};
use crate::evidence::TodoStatus;

/// One ordered post-first-waking item on a surface awaiting Phase 2/3 outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PostWakingItem {
    Completed {
        comment_key: String,
        effective_at: String,
    },
    Waking {
        comment_key: String,
        effective_at: String,
        held: bool,
    },
}

/// Ordered waking-surface state carried from Phase 1 through Phase 2/2b into
/// `confirm_mention_handovers` so `surface:<kind>` advances contiguously and
/// ETags are persisted ONLY once every waking item on the surface terminates
/// cleanly (`plan-review` `F-2`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PendingSurfaceState {
    pub(super) todo_id: String,
    pub(super) surface_kind: &'static str,
    pub(super) target_number: u64,
    pub(super) validator_key: String,
    pub(super) fetched_since: Option<String>,
    pub(super) candidate_etag: Option<String>,
    pub(super) incomplete: bool,
    pub(super) multi_page: bool,
    pub(super) held_back: bool,
    pub(super) post_waking_items: Vec<PostWakingItem>,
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
    effective_at: String,
    stripped_body: String,
    context: SelectedContextWindow,
}

/// Output of Phase 1 carried into lock-free Phase 2 screening.
pub(super) struct Phase1Batch {
    waking_candidates: Vec<WakingCandidate>,
    waking_surfaces: Vec<PendingSurfaceState>,
    posted_in_pass: BTreeSet<(u64, String)>,
    issue_comments_cache: BTreeMap<u64, Vec<Value>>,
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
    waking_surfaces: Vec<PendingSurfaceState>,
    held_candidates: BTreeSet<(String, &'static str, u64, String)>,
    posted_in_pass: BTreeSet<(u64, String)>,
    issue_comments_cache: BTreeMap<u64, Vec<Value>>,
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
    effective_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoticeCheck {
    AlreadyPresent,
    Absent,
    Failed,
}

fn map_runner_state_error(err: StateError) -> WorkError {
    match err {
        StateError::Db(db) => WorkError::StateDb(db),
        StateError::Fs(fs) => WorkError::Fs(fs),
        StateError::Symlink { path } => WorkError::Symlink { path },
        StateError::Read { path, source } => WorkError::Io { path, source },
        StateError::InvalidFile { path, message } => WorkError::refused(format!(
            "cannot read runner state at {}: {message}",
            path.display()
        )),
    }
}

fn notice_key(target_number: u64, expected_body: &str) -> (u64, String) {
    (target_number, expected_body.trim().to_ascii_lowercase())
}

/// Returns true iff `comment` was authored by the verified project App
/// [`Bot`] (checked via [`Bot::matches`] — numeric ID + node ID, never
/// spoofable by outsiders) AND its trimmed body matches `expected_body`
/// case-insensitively with zero hidden HTML markers (`F-2`, `L-2`).
fn notice_matches_project_bot(project_bot: &Bot, comment: &Value, expected_body: &str) -> bool {
    project_bot.matches(&comment["user"])
        && comment["body"]
            .as_str()
            .is_some_and(|body| body.trim().eq_ignore_ascii_case(expected_body.trim()))
}

/// Shared authenticated source-of-truth lookup for deterministic project-App
/// notices (`SC-3` collaborators-only refusals and `SC-10` safety-screening
/// escalation notices) on `/issues/{target_number}/comments`.
fn has_project_bot_notice(
    pass: &mut ReflectionSession<'_>,
    target_number: u64,
    expected_body: &str,
    posted_in_pass: &BTreeSet<(u64, String)>,
    issue_comments_cache: &mut BTreeMap<u64, Vec<Value>>,
) -> NoticeCheck {
    if posted_in_pass.contains(&notice_key(target_number, expected_body)) {
        return NoticeCheck::AlreadyPresent;
    }
    if pass.down_reason().is_some() {
        return NoticeCheck::Failed;
    }
    let project_bot = {
        let Some(Remote::Client { gh, down: None }) = pass.remote.as_ref() else {
            return NoticeCheck::Failed;
        };
        match gh.bot() {
            Ok(bot) => bot,
            Err(err) => {
                pass.note(err);
                return NoticeCheck::Failed;
            }
        }
    };
    if let std::collections::btree_map::Entry::Vacant(slot) =
        issue_comments_cache.entry(target_number)
    {
        let fetched = {
            let Some(Remote::Client { gh, down: None }) = pass.remote.as_ref() else {
                return NoticeCheck::Failed;
            };
            gh.list(&format!("/issues/{target_number}/comments"))
        };
        match fetched {
            Ok(list) => {
                slot.insert(list);
            }
            Err(err) => {
                pass.note(err);
                return NoticeCheck::Failed;
            }
        }
    }
    let present = issue_comments_cache
        .get(&target_number)
        .is_some_and(|comments| {
            comments
                .iter()
                .any(|c| notice_matches_project_bot(&project_bot, c, expected_body))
        });
    if present {
        NoticeCheck::AlreadyPresent
    } else {
        NoticeCheck::Absent
    }
}

fn max_timestamp(a: &str, b: &str) -> String {
    if compare_entry_timestamps(a, b) == Ordering::Less {
        b.to_owned()
    } else {
        a.to_owned()
    }
}

fn cursor_at_changed(fetched_since: &Option<String>, new_at: Option<&str>) -> bool {
    match (fetched_since.as_deref(), new_at) {
        (_, None) => false,
        (None, Some(_)) => true,
        (Some(old), Some(new)) => compare_entry_timestamps(new, old) == Ordering::Greater,
    }
}

/// Phase 1 (holding `reflection.lock`, never `state/writer.lock` across
/// network I/O): fetches conditional per-surface comments/reviews (with
/// pre-sort batched GraphQL `PullRequestReview.updatedAt`), short-circuits
/// already-enqueued waking typo-edits via `runtime_inputs`, posts non-waking
/// fixed replies (`SC-9`) and authenticated collaborators-only refusals
/// (`SC-3`), commits waking-safe Phase 1 surface cursors and
/// `request_validators` updates in one short local `state/writer.lock`
/// transaction before releasing `reflection.lock`, and hands waking candidates
/// to lock-free Phase 2.
pub(super) fn collect_and_handle_phase1(
    pass: &mut ReflectionSession<'_>,
    _lock: &ReflectionLock,
    live_indices: &[usize],
    standing: &MentionStandingMap,
) -> Result<Phase1Batch, WorkError> {
    let mut batch = Phase1Batch {
        waking_candidates: Vec::new(),
        waking_surfaces: Vec::new(),
        posted_in_pass: BTreeSet::new(),
        issue_comments_cache: BTreeMap::new(),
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
    let project_slug = pass.session.project.slug.clone();
    let mut role_cache: BTreeMap<String, CollaboratorRole> = BTreeMap::new();
    let mut phase1_cursors: Vec<CursorAdvance> = Vec::new();
    let mut phase1_validators: Vec<ValidatorOp> = Vec::new();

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
            let scope_key = surface_scope_key(surface_kind);
            let validator_key = mention_validator_key(&todo_id, surface_kind, target_number);
            let stored_cursor = _mentions_db::load_cursor(&home, &todo_id, &scope_key)?;
            let target_changed = stored_cursor
                .as_ref()
                .is_some_and(|c| c.target_number != target_number);
            let active_cursor = if target_changed { None } else { stored_cursor };
            let stale_prefix =
                target_changed.then(|| mention_surface_prefix(&todo_id, surface_kind));
            let stored_etag = if target_changed {
                None
            } else {
                _mentions_db::get_surface_etag(&home, &project_slug, &validator_key)?
            };
            let fetched_since = if surface_kind == "pr_reviews" {
                None
            } else {
                active_cursor.as_ref().map(|c| c.last_comment_at.clone())
            };

            let fetched = {
                let Some(Remote::Client { gh, down: None }) = pass.remote.as_ref() else {
                    break;
                };
                fetch_surface(
                    gh,
                    surface_kind,
                    target_number,
                    stored_etag.as_deref(),
                    fetched_since.as_deref(),
                )
            };
            let SurfaceFetch {
                mut items,
                raw_json,
                etag: candidate_etag,
                multi_page,
                incomplete,
            } = match fetched {
                Ok(None) => continue,
                Ok(Some(res)) => res,
                Err(err) => {
                    pass.note(err);
                    // Fail closed on GraphQL/REST failure: clear any stale ETag
                    // and hold surface cursor without advancing (`F-3`).
                    phase1_validators.push(ValidatorOp {
                        todo_id: todo_id.clone(),
                        key: validator_key,
                        stale_prefix,
                        put_etag: None,
                    });
                    continue;
                }
            };

            if matches!(surface_kind, "issue_comments" | "pr_issue_comments")
                && fetched_since.is_none()
                && !incomplete
            {
                batch.issue_comments_cache.insert(target_number, raw_json);
            }

            // Deterministic total sort strictly AFTER `effective_at` resolution (`F-3`).
            items.sort_by(|a, b| {
                compare_entry_timestamps(&a.effective_at, &b.effective_at)
                    .then_with(|| a.key.cmp(&b.key))
            });
            let new_items: Vec<RawSurfaceItem> = match &active_cursor {
                None => items,
                Some(cursor) => items
                    .into_iter()
                    .filter(|raw| {
                        compare_cursor_tuple(
                            &raw.effective_at,
                            &raw.key.to_string(),
                            &cursor.last_comment_at,
                            &cursor.last_comment_key,
                        ) == Ordering::Greater
                    })
                    .collect(),
            };

            let mut held_back = incomplete;
            let mut saw_waking = false;
            let mut phase1_contiguous: Option<(String, String)> = None;
            let mut post_waking_items: Vec<PostWakingItem> = Vec::new();

            for raw in new_items {
                if pass.down_reason().is_some() {
                    held_back = true;
                    break;
                }
                let comment_key = raw.key.to_string();
                let effective_at = raw.effective_at.clone();

                let mut record_completed = |key: String, at: String| {
                    if !incomplete {
                        if !saw_waking {
                            phase1_contiguous = Some((key, at));
                        } else {
                            post_waking_items.push(PostWakingItem::Completed {
                                comment_key: key,
                                effective_at: at,
                            });
                        }
                    }
                };

                if configured_app_logins
                    .iter()
                    .any(|login| login.eq_ignore_ascii_case(&raw.author_login))
                {
                    record_completed(comment_key, effective_at);
                    continue;
                }
                let stripped_body = strip_html_comments(&raw.body);
                if !mentions_handle(&stripped_body, &author_slug) {
                    record_completed(comment_key, effective_at);
                    continue;
                }

                // Phase 1 lock-free typo-edit short-circuit (`F-4`): an already-enqueued
                // waking mention completes without re-fetching writers/context/screening
                // and without mutating `thread:*`.
                if is_mention_already_enqueued(&home, &todo_id, &comment_key)
                    .map_err(map_runner_state_error)?
                {
                    record_completed(comment_key, effective_at);
                    continue;
                }

                let writers = {
                    let Some(Remote::Client { gh, down: None }) = pass.remote.as_ref() else {
                        held_back = true;
                        break;
                    };
                    match gh.fetch_comment_writers(&raw.node_id) {
                        Ok(writers) => writers,
                        Err(GitHubError::IncompleteOrDeletedEditor { .. }) => Vec::new(),
                        Err(err) => {
                            pass.note(err);
                            held_back = true;
                            break;
                        }
                    }
                };
                {
                    let Some(Remote::Client { gh, down: None }) = pass.remote.as_ref() else {
                        held_back = true;
                        break;
                    };
                    if let Err(err) = ensure_roles(gh, &writers, &mut role_cache) {
                        pass.note(err);
                        held_back = true;
                        break;
                    }
                }

                match classify_writers(&writers, &role_cache, &configured_approvers) {
                    WriterClass::Bot => {
                        record_completed(comment_key, effective_at);
                    }
                    WriterClass::NonCollaborator => {
                        let expected_body = format_collaborators_only_reply(&raw.author_login);
                        match has_project_bot_notice(
                            pass,
                            target_number,
                            &expected_body,
                            &batch.posted_in_pass,
                            &mut batch.issue_comments_cache,
                        ) {
                            NoticeCheck::AlreadyPresent => {
                                record_completed(comment_key, effective_at);
                            }
                            NoticeCheck::Failed => {
                                held_back = true;
                                break;
                            }
                            NoticeCheck::Absent => {
                                let dest = ReplyDestination::IssueComment { target_number };
                                if post_project_reply(pass, &dest, &expected_body) {
                                    batch
                                        .posted_in_pass
                                        .insert(notice_key(target_number, &expected_body));
                                    record_completed(comment_key, effective_at);
                                } else {
                                    held_back = true;
                                    break;
                                }
                            }
                        }
                    }
                    WriterClass::TrustedCollaborator { owners_only } => {
                        match classify_todo_standing(&item, &pass.session.items, standing) {
                            StandingDecision::Wake => {
                                let thread_scope = thread_scope_key(&raw.thread_key);
                                let cursor =
                                    _mentions_db::load_cursor(&home, &todo_id, &thread_scope)?
                                        .filter(|c| c.target_number == target_number);
                                let context = {
                                    let Some(Remote::Client { gh, down: None }) =
                                        pass.remote.as_ref()
                                    else {
                                        held_back = true;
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
                                            held_back = true;
                                            break;
                                        }
                                    }
                                };
                                let writer_logins: Vec<String> = if writers.is_empty() {
                                    vec![raw.author_login.clone()]
                                } else {
                                    writers.iter().map(|w| w.login.clone()).collect()
                                };
                                saw_waking = true;
                                post_waking_items.push(PostWakingItem::Waking {
                                    comment_key: comment_key.clone(),
                                    effective_at: effective_at.clone(),
                                    held: false,
                                });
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
                                    effective_at,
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
                                    record_completed(comment_key, effective_at);
                                } else {
                                    held_back = true;
                                    break;
                                }
                            }
                            StandingDecision::Defer => {
                                held_back = true;
                                break;
                            }
                        }
                    }
                }
            }

            let phase1_last_at = phase1_contiguous.as_ref().map(|(_, at)| at.clone());
            if !incomplete && let Some((last_key, last_at)) = phase1_contiguous {
                phase1_cursors.push(CursorAdvance {
                    todo_id: todo_id.clone(),
                    scope_key,
                    target_number,
                    last_comment_key: last_key,
                    last_comment_at: last_at,
                });
            }

            // Waking-safe ETag discipline (`plan-review` `F-2`):
            // Persist ETag in Phase 1 ONLY when the surface is completely terminal
            // (zero waking candidates pending Phase 2/3, !incomplete, !held_back,
            // !multi_page, and `since` did not advance on a since-capable surface).
            // Otherwise delete any stale ETag now so Phase 2 Waiting, Phase 2b lock
            // busy, or Phase 3 deferral can never leave a cached `304`.
            if !saw_waking && !incomplete && !held_back && !multi_page {
                let since_advanced = surface_kind != "pr_reviews"
                    && cursor_at_changed(&fetched_since, phase1_last_at.as_deref());
                let put_etag = if since_advanced {
                    None
                } else {
                    candidate_etag.clone()
                };
                phase1_validators.push(ValidatorOp {
                    todo_id: todo_id.clone(),
                    key: validator_key,
                    stale_prefix,
                    put_etag,
                });
            } else {
                phase1_validators.push(ValidatorOp {
                    todo_id: todo_id.clone(),
                    key: validator_key.clone(),
                    stale_prefix,
                    put_etag: None,
                });
                if saw_waking {
                    batch.waking_surfaces.push(PendingSurfaceState {
                        todo_id: todo_id.clone(),
                        surface_kind,
                        target_number,
                        validator_key,
                        fetched_since,
                        candidate_etag,
                        incomplete,
                        multi_page,
                        held_back,
                        post_waking_items,
                    });
                }
            }
        }
    }

    _mentions_db::commit_cursors_and_validators(
        &home,
        &project_slug,
        &phase1_cursors,
        &phase1_validators,
    )?;
    Ok(batch)
}

/// Phase 2 (zero locks held — neither `reflection.lock` nor `state/writer.lock`):
/// runs stateless safety screening (`is_safe`) on every `Outside` context comment
/// for every waking candidate collected in Phase 1 before any escalation notice
/// is posted (`architecture` `F-2`).
pub(super) fn screen_waking_candidates(
    home: &Home,
    screening_gate: &instrukt_outside::Gate,
    meter: &instrukt_outside::CallMeter,
    batch: Phase1Batch,
) -> Result<ScreenedBatch, WorkError> {
    let screening_admission = inspect_global_screening(home)?;
    let mut candidates = Vec::new();
    let mut held_candidates: BTreeSet<(String, &'static str, u64, String)> = BTreeSet::new();

    for candidate in batch.waking_candidates {
        match screen_context_window(
            &screening_admission,
            screening_gate,
            meter,
            &candidate.context,
            &candidate.todo_slug,
        ) {
            ScreenWindowResult::Held => {
                held_candidates.insert((
                    candidate.todo_id,
                    candidate.surface_kind,
                    candidate.target_number,
                    candidate.comment_key,
                ));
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
        held_candidates,
        posted_in_pass: batch.posted_in_pass,
        issue_comments_cache: batch.issue_comments_cache,
    })
}

/// Phase 2b & Phase 3 (holding re-acquired `reflection.lock`, never
/// `state/writer.lock` during `octocrab` I/O): re-checks live todo eligibility
/// lock-free, checks authenticated project-App comments on GitHub via
/// `Bot::matches` before posting owed escalation notices (`SC-10`, `F-2`, `L-2`),
/// stores pending waking surface state for post-handover finalization, and
/// returns ready `PendingGitHubMention` items for runner handover.
pub(super) fn finalize_waking_mentions(
    pass: &mut ReflectionSession<'_>,
    _lock: &ReflectionLock,
    screened: ScreenedBatch,
) -> Result<Vec<PendingGitHubMention>, WorkError> {
    let home = pass.session.home().clone();
    let mut held_candidates = screened.held_candidates;
    let mut posted_in_pass = screened.posted_in_pass;
    let mut issue_comments_cache = screened.issue_comments_cache;
    let mut ready: Vec<PendingGitHubMention> = Vec::new();

    for item in screened.candidates {
        let candidate = item.candidate;
        let cand_key = (
            candidate.todo_id.clone(),
            candidate.surface_kind,
            candidate.target_number,
            candidate.comment_key.clone(),
        );
        if !_mentions_db::todo_accepts_waking_mention(&home, &candidate.todo_id)? {
            held_candidates.insert(cand_key);
            continue;
        }
        let mut all_escalated = true;
        for (_, flagged_url, flagged_author) in item.flagged_escalations {
            let expected_body = format_screening_escalation_notice(&flagged_url, &flagged_author);
            match has_project_bot_notice(
                pass,
                candidate.target_number,
                &expected_body,
                &posted_in_pass,
                &mut issue_comments_cache,
            ) {
                NoticeCheck::AlreadyPresent => {}
                NoticeCheck::Failed => {
                    all_escalated = false;
                    break;
                }
                NoticeCheck::Absent => {
                    let dest = ReplyDestination::IssueComment {
                        target_number: candidate.target_number,
                    };
                    if post_project_reply(pass, &dest, &expected_body) {
                        posted_in_pass.insert(notice_key(candidate.target_number, &expected_body));
                    } else {
                        all_escalated = false;
                        break;
                    }
                }
            }
        }
        if !all_escalated {
            held_candidates.insert(cand_key);
            continue;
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
            effective_at: candidate.effective_at,
            stripped_body: candidate.stripped_body,
            context: item.envelope,
            thread_key: candidate.thread_key,
            target_number: candidate.target_number,
            surface_kind: candidate.surface_kind.to_owned(),
        });
    }

    if !ready.is_empty() {
        for mut surface in screened.waking_surfaces {
            for post_item in &mut surface.post_waking_items {
                if let PostWakingItem::Waking {
                    comment_key, held, ..
                } = post_item
                    && held_candidates.contains(&(
                        surface.todo_id.clone(),
                        surface.surface_kind,
                        surface.target_number,
                        comment_key.clone(),
                    ))
                {
                    *held = true;
                }
            }
            pass.pending_surface_watermarks.push(surface);
        }
    }

    Ok(ready)
}

/// Pure contiguous post-Phase-3 surface finalization (`plan-review` `F-2`).
/// Returns the contiguous `surface:<kind>` cursor advance (if any) and the
/// `ValidatorOp` (persisting the candidate ETag ONLY when every item on the
/// surface terminated cleanly and `since` did not advance).
fn finalize_pending_surface(
    surface: &PendingSurfaceState,
    confirmed_keys: &BTreeSet<(String, String, u64, String)>,
) -> (Option<CursorAdvance>, ValidatorOp) {
    if surface.incomplete {
        return (
            None,
            ValidatorOp {
                todo_id: surface.todo_id.clone(),
                key: surface.validator_key.clone(),
                stale_prefix: None,
                put_etag: None,
            },
        );
    }
    let mut last_completed: Option<(String, String)> = None;
    let mut stopped_on_unconfirmed = false;
    for item in &surface.post_waking_items {
        match item {
            PostWakingItem::Completed {
                comment_key,
                effective_at,
            } => {
                last_completed = Some((comment_key.clone(), effective_at.clone()));
            }
            PostWakingItem::Waking {
                comment_key,
                effective_at,
                held,
            } => {
                let confirmed = !held
                    && confirmed_keys.contains(&(
                        surface.todo_id.clone(),
                        surface.surface_kind.to_owned(),
                        surface.target_number,
                        comment_key.clone(),
                    ));
                if confirmed {
                    last_completed = Some((comment_key.clone(), effective_at.clone()));
                } else {
                    stopped_on_unconfirmed = true;
                    break;
                }
            }
        }
    }
    let last_at = last_completed.as_ref().map(|(_, at)| at.clone());
    let cursor = last_completed.map(|(last_comment_key, last_comment_at)| CursorAdvance {
        todo_id: surface.todo_id.clone(),
        scope_key: surface_scope_key(surface.surface_kind),
        target_number: surface.target_number,
        last_comment_key,
        last_comment_at,
    });
    let all_terminal = !surface.held_back && !surface.multi_page && !stopped_on_unconfirmed;
    let since_advanced = surface.surface_kind != "pr_reviews"
        && cursor_at_changed(&surface.fetched_since, last_at.as_deref());
    let put_etag = if all_terminal && !since_advanced {
        surface.candidate_etag.clone()
    } else {
        None
    };
    let validator = ValidatorOp {
        todo_id: surface.todo_id.clone(),
        key: surface.validator_key.clone(),
        stale_prefix: None,
        put_etag,
    };
    (cursor, validator)
}

/// Called strictly AFTER runner processes `pending_mentions` (even when
/// `confirmed.is_empty()` so pending surfaces finalize cleanly, `plan-review`
/// `F-2`). Commits newly enqueued `thread:<thread_key>` cursors, contiguous
/// `surface:<kind>` cursors, and conditional `request_validators` ETags in one
/// short local `state/writer.lock` transaction.
pub(super) fn confirm_mention_handovers(
    pass: &mut ReflectionSession<'_>,
    confirmed: &[ConfirmedMentionHandover],
) -> Result<(), WorkError> {
    if confirmed.is_empty() && pass.pending_surface_watermarks.is_empty() {
        return Ok(());
    }
    let home = pass.session.home().clone();
    let project_slug = pass.session.project.slug.clone();
    let mut cursors: Vec<CursorAdvance> = Vec::new();
    let mut validators: Vec<ValidatorOp> = Vec::new();
    let mut confirmed_keys: BTreeSet<(String, String, u64, String)> = BTreeSet::new();

    for handover in confirmed {
        confirmed_keys.insert((
            handover.todo_id.clone(),
            handover.surface_kind.clone(),
            handover.target_number,
            handover.comment_key.clone(),
        ));
        // Only newly enqueued waking handovers advance `thread:<thread_key>`;
        // deduplicated `AlreadyEnqueued` typo edits never mutate thread context (`F-4`).
        if handover.disposition == HandoverDisposition::Enqueued {
            cursors.push(CursorAdvance {
                todo_id: handover.todo_id.clone(),
                scope_key: thread_scope_key(&handover.thread_key),
                target_number: handover.target_number,
                last_comment_key: handover.comment_key.clone(),
                last_comment_at: handover.comment_created_at.clone(),
            });
        }
    }

    for surface in std::mem::take(&mut pass.pending_surface_watermarks) {
        let (cursor, validator) = finalize_pending_surface(&surface, &confirmed_keys);
        if let Some(advance) = cursor {
            cursors.push(advance);
        }
        validators.push(validator);
    }

    _mentions_db::commit_cursors_and_validators(&home, &project_slug, &cursors, &validators)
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

struct SurfaceFetch {
    items: Vec<RawSurfaceItem>,
    raw_json: Vec<Value>,
    etag: Option<String>,
    multi_page: bool,
    incomplete: bool,
}

fn fetch_surface(
    gh: &GitHub,
    surface_kind: &'static str,
    target_number: u64,
    etag: Option<&str>,
    since: Option<&str>,
) -> Result<Option<SurfaceFetch>, GitHubError> {
    let response = match surface_kind {
        "issue_comments" | "pr_issue_comments" => {
            gh.list_issue_comments_conditional(target_number, etag, since)?
        }
        "pr_reviews" => gh.list_pr_reviews_conditional(target_number, etag)?,
        "pr_review_comments" => {
            gh.list_pr_review_comments_conditional(target_number, etag, since)?
        }
        _ => return Ok(None),
    };
    let ConditionalList::Fresh {
        items,
        etag,
        multi_page,
        incomplete,
    } = response
    else {
        return Ok(None);
    };
    let mut parsed: Vec<RawSurfaceItem> = items
        .iter()
        .filter_map(|item| decode_surface_item(surface_kind, target_number, item))
        .collect();
    // On `surface:pr_reviews` `200 OK`, resolve batched GraphQL `updatedAt`
    // strictly BEFORE cursor filtering and sorting (`F-3`). Fails closed on
    // any GraphQL error or omitted review node.
    if surface_kind == "pr_reviews" && !parsed.is_empty() {
        let node_ids: Vec<String> = parsed.iter().map(|r| r.node_id.clone()).collect();
        let updated_map = gh.fetch_pr_review_updated_at(&node_ids)?;
        for review in &mut parsed {
            let Some(updated_at) = updated_map.get(&review.node_id) else {
                return Err(GitHubError::Decode {
                    path: "/graphql".to_owned(),
                    message: format!(
                        "PullRequestReview GraphQL nodes omitted updatedAt for `{}`",
                        review.node_id
                    ),
                });
            };
            review.effective_at = max_timestamp(&review.created_at, updated_at);
        }
    }
    Ok(Some(SurfaceFetch {
        items: parsed,
        raw_json: items,
        etag,
        multi_page,
        incomplete,
    }))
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
    let effective_at = value["updated_at"]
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
            effective_at,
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
            effective_at,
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
            effective_at,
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
                effective_at,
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
    cursor: Option<&MentionCursor>,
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
    admission: &LlmAdmission<LlmEndpoints>,
    gate: &instrukt_outside::Gate,
    meter: &instrukt_outside::CallMeter,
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
                match is_safe_metered(
                    admission,
                    &comment.stripped_body,
                    gate,
                    meter,
                    "work.github_mentions",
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
    fn notice_matcher_requires_verified_project_bot_identity_and_rejects_spoofs() {
        let project_bot = Bot {
            id: 42,
            login: "instruktai[bot]".into(),
            node_id: "MDM6Qm90NDI=".into(),
        };
        let expected = format_collaborators_only_reply("outsider");
        let legitimate = json!({
            "user": { "id": 42, "node_id": "MDM6Qm90NDI=", "login": "instruktai[bot]", "type": "Bot" },
            "body": expected,
        });
        let spoofed_outsider = json!({
            "user": { "id": 999, "node_id": "MDQ6VXNlcjk5OQ==", "login": "outsider", "type": "User" },
            "body": expected,
        });
        let spoofed_wrong_node = json!({
            "user": { "id": 42, "node_id": "WRONG", "login": "instruktai[bot]", "type": "Bot" },
            "body": expected,
        });

        assert!(notice_matches_project_bot(
            &project_bot,
            &legitimate,
            &expected
        ));
        assert!(
            !notice_matches_project_bot(&project_bot, &spoofed_outsider, &expected),
            "identical notice body from a non-bot user must never suppress project-App notice"
        );
        assert!(
            !notice_matches_project_bot(&project_bot, &spoofed_wrong_node, &expected),
            "Bot::matches requires both numeric id and node_id"
        );
    }

    #[test]
    fn finalize_pending_surface_stops_before_unconfirmed_waking_and_gates_etag_on_completion() {
        let make_surface = |surface_kind: &'static str,
                            fetched_since: Option<&str>,
                            incomplete: bool| PendingSurfaceState {
            todo_id: "t1".into(),
            surface_kind,
            target_number: 7,
            validator_key: mention_validator_key("t1", surface_kind, 7),
            fetched_since: fetched_since.map(str::to_owned),
            candidate_etag: Some("\"etag-new\"".into()),
            incomplete,
            multi_page: false,
            held_back: false,
            post_waking_items: vec![
                PostWakingItem::Waking {
                    comment_key: "pr-review:10".into(),
                    effective_at: "2026-12-05T10:01:00Z".into(),
                    held: false,
                },
                PostWakingItem::Completed {
                    comment_key: "pr-review:11".into(),
                    effective_at: "2026-12-05T10:02:00Z".into(),
                },
            ],
        };

        // 1. When waking C1 defers (confirmed set empty), cursor does NOT advance past C1
        //    (even though trailing non-waking C2 completed) and ETag is deleted (`None`).
        let (cursor_deferred, val_deferred) =
            finalize_pending_surface(&make_surface("pr_reviews", None, false), &BTreeSet::new());
        assert_eq!(cursor_deferred, None);
        assert_eq!(val_deferred.put_etag, None);

        // 2. When waking C1 confirms, cursor advances contiguously past trailing C2,
        //    and `pr_reviews` persists its ETag (`since` is not part of its URL).
        let mut confirmed = BTreeSet::new();
        confirmed.insert(("t1".into(), "pr_reviews".into(), 7, "pr-review:10".into()));
        let (cursor_confirmed, val_confirmed) =
            finalize_pending_surface(&make_surface("pr_reviews", None, false), &confirmed);
        assert_eq!(
            cursor_confirmed
                .as_ref()
                .map(|c| c.last_comment_key.as_str()),
            Some("pr-review:11")
        );
        assert_eq!(val_confirmed.put_etag.as_deref(), Some("\"etag-new\""));

        // 3. On a `since`-capable surface whose `last_comment_at` advanced past `fetched_since`,
        //    ETag is deleted (`None`) so the next tick's new `?since=` URL never reuses an old ETag.
        let mut ic_confirmed = BTreeSet::new();
        ic_confirmed.insert((
            "t1".into(),
            "issue_comments".into(),
            7,
            "pr-review:10".into(),
        ));
        let (ic_cursor, ic_val) = finalize_pending_surface(
            &make_surface("issue_comments", Some("2026-12-05T10:00:00Z"), false),
            &ic_confirmed,
        );
        assert!(ic_cursor.is_some());
        assert_eq!(ic_val.put_etag, None);

        // 4. `incomplete == true` never advances cursor and never persists ETag.
        let (inc_cursor, inc_val) =
            finalize_pending_surface(&make_surface("pr_reviews", None, true), &confirmed);
        assert_eq!(inc_cursor, None);
        assert_eq!(inc_val.put_etag, None);
    }
}
